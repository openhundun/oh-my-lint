//! 修复：只重写违规区间，块内其余字节原样保留。

use crate::sql::parse::Dialect;
use crate::sql::rules::{Changes, TokenMap};
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

use super::case::CaseStrategy;
use super::checker::{self, ClausePlan, QueryEdit, Violation};
use super::clause::Mode;
use super::clause_decision::ClauseChanges;
use super::clause_rule::ClauseRule;
use super::function::FunctionArgRule;
use super::group::ConditionGroupStrategy;
use super::rollup::RollupStrategy;
use super::set_op::SetEdit;
use super::subquery::SubqueryStrategy;
use super::util::collapse_whitespace;
use super::with::WithEdit;

/// 把一段 SQL 修成房规版式；测试用 Postgres 快捷入口。
#[cfg(test)]
pub fn format(sql: &str) -> oh_my_lint_lib_core::error::Result<String> {
    format_with(sql, crate::sql::parse::Dialect::Postgres)
}

/// 按指定方言修复；每轮重算结构。
#[cfg(test)]
pub fn format_with(sql: &str, dialect: crate::sql::parse::Dialect) -> oh_my_lint_lib_core::error::Result<String> {
    format_with_changes(sql, dialect, false).map(|(text, _)| text)
}

pub(crate) fn format_with_trace(sql: &str, dialect: Dialect, changes: &mut Changes) -> oh_my_lint_lib_core::error::Result<String> {
    let (rendered, mut pass) = format_with_changes(sql, dialect, changes.enabled())?;
    changes.extend(pass.confirmed_local(sql, &rendered, dialect), 0);
    for change in pass.confirmed(sql, &rendered) {
        changes.record(change.span, change.rule.doc());
    }
    Ok(rendered)
}

pub(crate) fn format_with_changes(sql: &str, dialect: crate::sql::parse::Dialect, track_rules: bool) -> oh_my_lint_lib_core::error::Result<(String, ClauseChanges)> {
    crate::sql::lexer::with_dialect(dialect, || {
        if crate::sql::lexer::has_comment(sql) {
            return Err(oh_my_lint_lib_core::error::Error::Rejected("comments are not supported in fix mode".to_owned()));
        }
        let mut found = crate::sql::checker::violations_with(sql, dialect);
        let mut current = sql.to_owned();
        let mut changes = ClauseChanges::new(track_rules);
        for _ in 0..256 {
            let Some(violation) = found.iter().min_by_key(|violation| {
                let deferred = matches!(
                    &violation.layout,
                    ClausePlan::Local { doc, edit: QueryEdit::JoinBefore, .. } if doc.code == "inline-simple-query"
                );
                (deferred, violation.span.start, std::cmp::Reverse(violation.span.len()))
            }) else {
                break;
            };
            let mut nested = ClauseChanges::new(track_rules);
            let Some(replacement) = render(&current, violation, dialect, track_rules, &mut nested) else {
                return Err(oh_my_lint_lib_core::error::Error::Rejected(format!(
                    "{} layout cannot be rendered in this context",
                    violation.layout.doc().code
                )));
            };
            if replacement == current[violation.span.start..violation.span.end] {
                break;
            }
            if track_rules {
                match &violation.layout {
                    ClausePlan::Condition(condition) => changes.record(&current, condition.keyword_span, None, ClauseRule::Condition(condition.strategy)),
                    ClausePlan::Select { strategy, keyword_span, .. } => changes.record(&current, *keyword_span, None, ClauseRule::Select(*strategy)),
                    ClausePlan::From { strategy, keyword_span, .. } => changes.record(&current, *keyword_span, None, ClauseRule::From(*strategy)),
                    ClausePlan::Join { strategy, from_span, boundary } => changes.record(&current, *from_span, *boundary, ClauseRule::Join(*strategy)),
                    ClausePlan::Local { doc, anchor, .. } => changes.record_local(sql, &current, *anchor, doc),
                }
                changes.extend_nested(sql, &current, violation.span.start, nested);
            }
            current.replace_range(violation.span.start..violation.span.end, &replacement);
            found = crate::sql::checker::violations_with(&current, dialect);
        }
        Ok((current, changes))
    })
}

fn render(text: &str, violation: &Violation, dialect: crate::sql::parse::Dialect, track_rules: bool, nested: &mut ClauseChanges) -> Option<String> {
    match &violation.layout {
        ClausePlan::Condition(condition) => Some(condition.render(text, violation)),
        ClausePlan::Select { strategy, elements, .. } => Some(render_list(text, violation, elements, strategy.mode())),
        ClausePlan::From { strategy, elements, .. } => Some(render_list(text, violation, elements, strategy.mode())),
        ClausePlan::Join { strategy, .. } => strategy.render(text, violation),
        ClausePlan::Local { edit, .. } => match edit {
            QueryEdit::List(elements) => Some(render_list(text, violation, elements, violation.expected)),
            QueryEdit::Group => ConditionGroupStrategy::render(text, violation),
            QueryEdit::Case => CaseStrategy::render(text, violation),
            QueryEdit::FunctionArgs => FunctionArgRule::render(text, violation),
            QueryEdit::Rollup => RollupStrategy::render(text, violation),
            QueryEdit::Subquery => {
                let (replacement, changes) = SubqueryStrategy::render(text, violation, dialect, track_rules)?;
                *nested = changes;
                Some(replacement)
            }
            QueryEdit::With(edit) => WithEdit::render(text, violation, *edit),
            QueryEdit::Set(edit) => SetEdit::render(text, violation, *edit),
            QueryEdit::BreakBefore => Some(format!("\n{}", " ".repeat(violation.indent))),
            QueryEdit::JoinBefore => Some(" ".to_owned()),
            QueryEdit::Indent => Some(" ".repeat(violation.indent)),
        },
    }
}

/// Ignore inner layout rebuilt by a parent unless that rule also applies to the original query.
pub(crate) fn confirm_trace(changes: &mut Changes, original: &str, rendered: &str, dialect: Dialect) {
    if changes.is_empty() {
        return;
    }
    if original == rendered {
        changes.retain(|_, _| false);
        return;
    }
    let before = pending(original, dialect);
    let after = pending(rendered, dialect);
    let map = (!after.is_empty()).then(|| TokenMap::new(original, rendered));
    changes.retain(|anchor, doc| {
        before.binary_search(&(anchor, doc.code)).is_ok() && map.as_ref().and_then(|map| map.span(anchor)).is_none_or(|mapped| after.binary_search(&(mapped, doc.code)).is_err())
    });
}

fn pending(text: &str, dialect: Dialect) -> Vec<(Span, &'static str)> {
    let mut candidates = Vec::new();
    for violation in checker::attribution_violations(text, dialect) {
        let anchor = match &violation.layout {
            ClausePlan::Local { anchor, .. } => *anchor,
            ClausePlan::Condition(condition) => condition.keyword_span,
            ClausePlan::Select { keyword_span, .. } | ClausePlan::From { keyword_span, .. } => *keyword_span,
            ClausePlan::Join { strategy, from_span, boundary } => {
                if boundary.is_some() {
                    let len = if strategy.mode() == super::join::JoinLayout::ExplicitCrossJoin { 1 } else { "join".len() };
                    Span::new(violation.span.end - len, violation.span.end)
                } else {
                    *from_span
                }
            }
        };
        candidates.push((anchor, violation.layout.doc().code));
    }
    candidates.sort_unstable();
    candidates
}

fn render_list(text: &str, violation: &Violation, elements: &[Element], expected: Mode) -> String {
    let has_next = violation.span.end < text.len();
    match expected {
        Mode::Inline => {
            let suffix = if has_next { " " } else { "" };
            let joined = elements.iter().map(|element| collapse_whitespace(&element.text)).collect::<Vec<_>>().join(", ");
            format!(" {joined}{suffix}")
        }
        Mode::Break => {
            let padding = violation.indent + 4;
            let next_indent = violation.next_indent.unwrap_or(violation.indent);
            let mut rendered = String::new();
            for (index, element) in elements.iter().enumerate() {
                rendered.push('\n');
                rendered.extend(std::iter::repeat_n(' ', padding));
                rendered.push_str(&element.text);
                if index + 1 < elements.len() {
                    rendered.push(',');
                }
            }
            if has_next {
                rendered.push('\n');
                rendered.extend(std::iter::repeat_n(' ', next_indent));
            }
            rendered
        }
    }
}

#[cfg(test)]
mod tests {
    /// `fix::format` 只渲染语句，不补块级分号；检查前补上 R26 的终止符。
    fn check_complete(sql: &str) -> bool {
        let text = if sql.trim_end().ends_with(';') { sql.to_owned() } else { format!("{sql};") };
        crate::sql::check(&text).is_empty()
    }

    #[test]
    fn breaks_four_fields_and_is_idempotent() {
        let sql = "select a, b, c, d from t";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("select\n    a,"));
        assert!(check_complete(&fixed), "{fixed}");
        assert_eq!(crate::sql::fix::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn inlines_three_conditions() {
        let sql = "select a from t where\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n";
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(fixed.trim(), "select a\nfrom t\nwhere a = 1 and b = 2 and c = 3;");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn breaks_wrapped_single_condition_with_subqueries() {
        let sql = "select a from t where a = 1 and (x between (select 1 from u where p = 1 and q = 2) and (select 2 from u))";
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(
            fixed,
            "select a\nfrom t\nwhere (\n    1 = 1\n    and a = 1\n    and (\n        x between (\n            select 1\n            from u\n            where p = 1 and q = 2\n        ) and (select 2 from u)\n    )\n);"
        );
        assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn wraps_break_where_and_stays_idempotent() {
        let sql = "select a, b\nfrom t\nwhere 1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and d = 4";
        let expected = "select a, b\nfrom t\nwhere (\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and d = 4\n)";
        assert_eq!(crate::sql::fix::format(sql).expect("format"), expected);
        assert_eq!(crate::sql::fix::format(expected).expect("second"), expected);
    }

    #[test]
    fn keeps_canonical_break_where_untouched() {
        let sql = "select a, b\nfrom t\nwhere (\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and d = 4\n)";
        assert_eq!(crate::sql::fix::format(sql).expect("format"), sql);
    }

    #[test]
    fn expands_function_args_with_a_subquery() {
        let sql = "select setval('seq', greatest(999999, (select coalesce(max(id), 999999) from t)))";
        let expected = "select\n\
                        \u{20}   setval(\n\
                        \u{20}       'seq',\n\
                        \u{20}       greatest(\n\
                        \u{20}           999999,\n\
                        \u{20}           (select coalesce(max(id), 999999) from t)\n\
                        \u{20}       )\n\
                        \u{20}   )";
        assert_eq!(crate::sql::fix::format(sql).expect("format"), expected);
        assert_eq!(crate::sql::fix::format(expected).expect("second"), expected);
    }

    #[test]
    fn rejects_comments() {
        assert!(crate::sql::fix::format("select a -- x\nfrom t").is_err());
    }

    #[test]
    fn breaks_inline_join() {
        let sql = "select a from t left join u on t.id = u.id";
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(fixed, "select a\nfrom t\nleft join u on t.id = u.id;");
        assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn breaks_join_after_from_newline() {
        let sql = "select a\nfrom\n    t left join u on t.id = u.id";
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(fixed, "select a\nfrom t\nleft join u on t.id = u.id;");
    }

    #[test]
    fn reindents_join() {
        let sql = "select a\nfrom t\n        left join u on t.id = u.id";
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(fixed, "select a\nfrom t\nleft join u on t.id = u.id;");
    }

    #[test]
    fn expands_breaking_group() {
        let sql = "select a\nfrom t\nwhere 1 = 1\n    and (x = 1 or y = 2 or z = 3 or w = 4)";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("where (\n    1 = 0\n"), "{fixed}");
        assert!(!fixed.contains("1 = 1"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn breaks_where_with_nested_group() {
        let sql = "select a\nfrom t\nwhere 1 = 1\n    and (\n        1 = 0\n        or x = 1\n        or y = 2\n    )\n    and b = 2\n    and c = 3";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("where (\n    1 = 1\n    and (x = 1 or y = 2)\n    and b = 2\n    and c = 3\n)"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn expands_branch_complex_case() {
        let sql = "select (case when x > 0 then jsonb_path_exists(y, '$') else null end) as v\nfrom t";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("(case\n"), "{fixed}");
        assert!(fixed.contains("\nend) as v"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn expands_inline_subquery() {
        let sql = "select a from t where x in (select y from u where a = 1 and b = 2)";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("x in (\n    select y\n"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
        assert_eq!(crate::sql::fix::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn breaks_set_operation_lines() {
        let sql = "select a from t1 union all select b from t2";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("select a from t1\nunion all\nselect b from t2"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
        assert_eq!(crate::sql::fix::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn strips_set_operation_branch_parens() {
        let sql = "select a from t1 except (select a from t2)";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("select a from t1\nexcept\nselect a from t2"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn expands_rollup_arguments() {
        let sql = "select a from t group by rollup(a, b, c, d)";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("rollup(\n    a,\n    b,\n    c,\n    d\n)"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn lays_out_with_frame() {
        let sql = "with x as (select a from t) select a from x";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("with x as (select a from t)\nselect a from x"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
        assert_eq!(crate::sql::fix::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn aligns_cte_with_a_displaced_opening_parenthesis() {
        use oh_my_lint_lib_core::model::{Block, Language, Rule};
        use oh_my_lint_lib_core::span::Span;

        let sql = "select '前置';\n\nwith\nrecursive x (n) as\n   (\n       select 1\n       union all\n       select n + 1 from x where n < 2\n   )\nselect *\nfrom x;";
        let expected = "select '前置';\n\nwith\nrecursive x (n) as (\n    select 1\n    union all\n    select n + 1 from x where n < 2\n)\nselect * from x;";
        let block = Block { span: Span::new(0, sql.len()), text: sql.to_owned(), language: Language::Sql };
        let open = sql.find("(\n       select").expect("displaced CTE opener");

        let rule = crate::sql::SqlRule::default();
        let findings = rule.check(&block);
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert_eq!(findings[0].code.as_deref(), Some("align-subquery-body"));
        assert_eq!(findings[0].span, Span::new(open, open + 1));
        assert_eq!(findings[1].code.as_deref(), Some("inline-simple-query"));

        let fix = rule.fix(&block).expect("fix the CTE frame");
        assert_eq!(fix.codes, ["align-subquery-body", "inline-simple-query"]);
        assert_eq!(fix.edits[0].replacement, expected);
        assert!(crate::sql::check(expected).is_empty());
        assert_eq!(crate::sql::format(expected).expect("second fix"), expected);
    }

    #[test]
    fn aligns_cte_around_derived_values_and_preserves_literal_newlines() {
        let sql = "with\nrecursive x (n) as\n   (\n       select n from (\n           values\n           (1 ),\n           (20)\n       ) v (n)\n       union all\n       select n + 1 from x where n < 2 and 'a\nb' = 'a\nb'\n   )\nselect *\nfrom x;";
        let expected = "with\nrecursive x (n) as (\n    select n\n    from (\n        values\n        (1 ),\n        (20)\n    ) as v (n)\n    union all\n    select n + 1\n    from x\n    where n < 2 and 'a\nb' = 'a\nb'\n)\nselect * from x;";
        let fixed = crate::sql::format(sql).expect("align CTE and format its branches");
        assert_eq!(fixed, expected);
        assert!(crate::sql::check(&fixed).is_empty());
        assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
    }

    #[test]
    fn aligns_cte_closing_paren() {
        let sql = "with\nx as (\n    select a\n    from t\n    where a = 1 and b = 2 and c = 3 and d = 4\n    )\nselect a from x";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("\n)\nselect a"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn rewrites_implicit_cross_join() {
        let sql = "select a\nfrom t1\nleft join t2 on t1.id = t2.id, t3";
        let fixed = crate::sql::fix::format(sql).expect("format");
        assert!(fixed.contains("cross join t3"), "{fixed}");
        assert!(check_complete(&fixed), "{fixed}");
    }

    #[test]
    fn reindents_multiline_in_list_inside_condition_block() {
        let sql = "select 'perm_cnt|' || count(distinct p.resource_path)\nfrom sys_permission as p\nwhere 1 = 1 and p.deleted = 0 and p.status = 1 and p.http_method = 'POST' and p.resource_path in (\n    '/sys/api/security/resource/change/page',\n    '/sys/api/security/resource/change/stats',\n    '/dss/api/security/resource/change/page',\n    '/dss/api/security/resource/change/stats'\n);";
        let expected = "select 'perm_cnt|' || count(distinct p.resource_path)\nfrom sys_permission as p\nwhere (\n    1 = 1\n    and p.deleted = 0\n    and p.status = 1\n    and p.http_method = 'POST'\n    and p.resource_path in (\n        '/sys/api/security/resource/change/page',\n        '/sys/api/security/resource/change/stats',\n        '/dss/api/security/resource/change/page',\n        '/dss/api/security/resource/change/stats'\n    )\n);";
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(fixed, expected);
        assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
        assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
    }

    #[test]
    fn keeps_array_literals_on_one_line_and_collapses_old_breaks() {
        let sql = "select array[['meeting', 'lunch'], ['training', 'presentation']];";
        let findings = crate::sql::check(sql);
        assert!(findings.is_empty(), "{findings:?}");
        assert_eq!(crate::sql::format(sql).expect("format array"), sql);

        let broken = "select\n    array[['meeting',\n    'lunch'],\n    ['training',\n    'presentation']];";
        assert_eq!(crate::sql::format(broken).expect("reformat broken array"), sql);
        assert_eq!(crate::sql::format(sql).expect("second"), sql);

        let literal = "select array['a\nb', 'c'];";
        let broken_literal = "select\n    array['a\nb',\n    'c'];";
        assert_eq!(crate::sql::format(broken_literal).expect("preserve string newline"), literal);
    }

    #[test]
    fn keeps_array_concatenation_on_one_line() {
        let sql = "select array[1, 2] || array[3, 4];";
        let findings = crate::sql::check(sql);
        assert!(findings.is_empty(), "{findings:?}");
        assert_eq!(crate::sql::format(sql).expect("format array concat"), sql);
    }

    #[test]
    fn keeps_array_literals_in_insert_values() {
        let sql = "insert into sal_emp values ('Bill', array[10000, 10000, 10000, 10000], array[['meeting', 'lunch'], ['training', 'presentation']]);";
        let findings = crate::sql::check(sql);
        assert!(findings.is_empty(), "{findings:?}");
        assert_eq!(crate::sql::format(sql).expect("format insert array"), sql);

        let broken = "insert into sal_emp values ('Bill', array[10000, 10000, 10000, 10000], array[['meeting', 'lunch'],\n    ['training', 'presentation']]);";
        assert_eq!(crate::sql::format(broken).expect("reformat insert array"), sql);
    }

    #[test]
    fn normalizes_leading_clause_and_nested_in_indentation() {
        let sql = "select 'perm_cnt|' || count(distinct p.resource_path)\nfrom sys_permission as p\n where (\n     1 = 1\n     and p.deleted = 0\n     and p.status = 1\n     and p.http_method = 'POST'\n     and p.resource_path in (\n       '/sys/api/security/resource/change/page',\n       '/sys/api/security/resource/change/stats',\n       '/dss/api/security/resource/change/page',\n       '/dss/api/security/resource/change/stats'\n   )\n );\nselect 'bind_cnt|' || count(distinct p.resource_path)\nfrom sys_menu_permission as mp\njoin sys_menu as m on m.id = mp.menu_id and m.perms = 'system-data-security' and m.deleted = 0\njoin sys_permission as p on (\n    1 = 1\n    and p.id = mp.permission_id\n    and p.deleted = 0\n    and p.status = 1\n    and p.http_method = 'POST'\n)\nwhere p.resource_path in (\n     '/sys/api/security/resource/change/page',\n     '/sys/api/security/resource/change/stats',\n     '/dss/api/security/resource/change/page',\n     '/dss/api/security/resource/change/stats'\n );";
        let expected = "select 'perm_cnt|' || count(distinct p.resource_path)\nfrom sys_permission as p\nwhere (\n    1 = 1\n    and p.deleted = 0\n    and p.status = 1\n    and p.http_method = 'POST'\n    and p.resource_path in (\n        '/sys/api/security/resource/change/page',\n        '/sys/api/security/resource/change/stats',\n        '/dss/api/security/resource/change/page',\n        '/dss/api/security/resource/change/stats'\n    )\n);\nselect 'bind_cnt|' || count(distinct p.resource_path)\nfrom sys_menu_permission as mp\njoin sys_menu as m on m.id = mp.menu_id and m.perms = 'system-data-security' and m.deleted = 0\njoin sys_permission as p on (\n    1 = 1\n    and p.id = mp.permission_id\n    and p.deleted = 0\n    and p.status = 1\n    and p.http_method = 'POST'\n)\nwhere p.resource_path in (\n    '/sys/api/security/resource/change/page',\n    '/sys/api/security/resource/change/stats',\n    '/dss/api/security/resource/change/page',\n    '/dss/api/security/resource/change/stats'\n);";
        let findings = crate::sql::check(sql);
        assert!(findings.iter().any(|finding| finding.code.as_deref() == Some("break-query-clause")), "{findings:?}");
        let fixed = crate::sql::format(sql).expect("format");
        assert_eq!(fixed, expected);
        assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
        assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
    }
}
