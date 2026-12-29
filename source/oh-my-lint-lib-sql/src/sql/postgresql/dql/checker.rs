//! 断行检查：只产出违规与定位，不做任何文本修改。

use crate::sql::postgresql::dql::from::FromStrategy;
use crate::sql::postgresql::dql::group_by::GroupByStrategy;
use crate::sql::postgresql::dql::join::JoinStrategy;
use crate::sql::postgresql::dql::order_by::OrderByStrategy;
use crate::sql::postgresql::dql::select::SelectStrategy;
use crate::sql::postgresql::dql::util::{block_indent, line_indent};
use crate::sql::postgresql::dql::r#where;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

use super::Mode;
use super::case::CaseStrategy;
use super::clause_rule::ClauseRule;
use super::function::FunctionArgRule;
use super::group::ConditionGroupStrategy;
use super::on::OnClause;
use super::rollup::RollupStrategy;
use super::set_op::SetEdit;
use super::subquery::SubqueryStrategy;
use super::with::WithStrategy;

/// 一条断行违规；`span` 是待替换 / 待检查的正文区间。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Violation {
    pub expected: Mode,
    pub span: oh_my_lint_lib_core::span::Span,
    pub indent: usize,
    pub next_indent: Option<usize>,
    pub(crate) layout: ClausePlan,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum QueryEdit {
    List(Vec<Element>),
    Group,
    Case,
    FunctionArgs,
    Rollup,
    Subquery,
    With(super::with::WithEdit),
    Set(super::set_op::SetEdit),
    BreakBefore,
    JoinBefore,
    Indent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ClausePlan {
    Condition(r#where::ConditionLayout),
    Select { strategy: SelectStrategy, keyword_span: Span, elements: Vec<Element> },
    From { strategy: FromStrategy, keyword_span: Span, elements: Vec<Element> },
    Join { strategy: JoinStrategy, from_span: Span, boundary: Option<usize> },
    Local { doc: &'static RuleDoc, anchor: Span, edit: QueryEdit },
}

impl ClausePlan {
    pub(super) fn doc(&self) -> &'static RuleDoc {
        match self {
            Self::Condition(condition) => ClauseRule::Condition(condition.strategy).doc(),
            Self::Select { strategy, .. } => ClauseRule::Select(*strategy).doc(),
            Self::From { strategy, .. } => ClauseRule::From(*strategy).doc(),
            Self::Join { strategy, .. } => ClauseRule::Join(*strategy).doc(),
            Self::Local { doc, .. } => doc,
        }
    }
}

const BREAK_KINDS: [&str; 6] = ["select", "from", "where", "having", "group by", "order by"];

#[oh_my_lint_macro::clause_rules(applies_to = "Query clause boundaries")]
pub(crate) enum QueryRule {
    #[rule(
        code = "break-query-clause",
        description = "Start a query clause on its own line",
        trigger = "A clause follows other content on the same line or starts at a different indentation from the query, unless the query qualifies as simple.",
        layout = "Start the clause keyword on its own line at the query's indentation.",
        rationale = "Separate clause lines expose the query structure without expanding the contents of each clause.",
        before = "select a\nfrom t where x = 1 and y = 2;",
        after = "select a\nfrom t\nwhere x = 1 and y = 2;"
    )]
    ClauseLine,
    #[rule(
        code = "inline-simple-query",
        description = "Keep a simple root query on one line",
        trigger = "A clause keyword in a simple root query starts on a new line.",
        layout = "Replace the whitespace before the clause keyword with a single space.",
        rationale = "A simple query has one canonical single-line form; accepting both inline and multiline forms makes the style ambiguous.",
        before = "select a\nfrom t\nwhere x = 1;",
        after = "select a from t where x = 1;"
    )]
    InlineSimpleQuery,
}

/// 按指定方言检查；结构优先来自 AST，解析失败时回退到文本扫描。
pub fn violations_with(sql: &str, dialect: crate::sql::parse::Dialect) -> Vec<Violation> {
    crate::sql::lexer::with_dialect(dialect, || violations_inner(sql, dialect, false))
}

pub(super) fn attribution_violations(sql: &str, dialect: crate::sql::parse::Dialect) -> Vec<Violation> {
    crate::sql::lexer::with_dialect(dialect, || violations_inner(sql, dialect, true))
}

fn violations_inner(sql: &str, dialect: crate::sql::parse::Dialect, inspect_children: bool) -> Vec<Violation> {
    let structure = crate::sql::astmap::structure(sql, dialect);
    let mut found = Vec::new();
    for statement in crate::sql::splitter::statements(sql) {
        let statement_text = &sql[statement.start..statement.end];
        let blocks = structure
            .as_ref()
            .and_then(|structure| structure.blocks(statement, statement_text))
            .unwrap_or_else(|| crate::sql::splitter::all_statements(statement_text));
        // The detached query body still has a margin; only the renderer works at column one.
        let start = if inspect_children {
            let line = sql[..statement.start].rfind('\n').map_or(0, |newline| newline + 1);
            if sql[line..statement.start].bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
                line
            } else {
                statement.start
            }
        } else {
            statement.start
        };
        let statement_text = &sql[start..statement.end];
        for block in blocks {
            let nested = block.start != 0;
            let block = block.shift(statement.start - start);
            if nested && SubqueryStrategy::check(start, statement_text, block, &mut found) && !inspect_children {
                continue;
            }
            check_block(start, statement_text, block, &mut found);
        }
    }
    found
}

/// `from` 正文是否包含 `(values ...)` 派生表；行构造器不参与条件组/函数实参检查。
fn contains_values_derived(text: &str) -> bool {
    let tokens = crate::sql::lexer::tokens(text);
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != crate::sql::lexer::Kind::Punct || token.text != "(" {
            continue;
        }
        let next = tokens[index + 1..].iter().find(|next| next.kind != crate::sql::lexer::Kind::Whitespace);
        if next.is_some_and(|next| next.kind == crate::sql::lexer::Kind::Word && next.text.eq_ignore_ascii_case("values")) {
            return true;
        }
    }
    false
}

fn check_block(statement_start: usize, statement_text: &str, block: oh_my_lint_lib_core::span::Span, found: &mut Vec<Violation>) {
    let text = &statement_text[block.start..block.end];
    let with_header = text
        .trim_start()
        .strip_prefix("with")
        .is_some_and(|rest| rest.chars().next().is_none_or(|character| !(character.is_alphanumeric() || character == '_' || character == '$')));
    if with_header {
        WithStrategy::check(statement_start, statement_text, block, found);
    }
    let clauses = crate::sql::splitter::clause_spans(text);
    if clauses.iter().any(|clause| crate::sql::splitter::SET_OPERATORS.contains(&clause.kind)) {
        SetEdit::check(statement_start, statement_text, block, &clauses, found);
        return;
    }
    check_clauses(statement_start, statement_text, block.start, block.end, found);
}

fn is_with_root(text: &str) -> bool {
    let trimmed = text.trim_start();
    let Some(rest) = trimmed.get(..4).filter(|prefix| prefix.eq_ignore_ascii_case("with")).map(|_| &trimmed[4..]) else {
        return false;
    };
    rest.chars().next().is_none_or(|character| !(character.is_alphanumeric() || character == '_' || character == '$'))
}

/// 当前块是否只是 WITH 主查询集合运算的第一个分支；此时主查询整体仍是非简单查询。
fn followed_by_set_operator(statement_text: &str, end: usize) -> bool {
    let Some(rest) = statement_text.get(end..) else {
        return false;
    };
    let mut depth = 0i32;
    for token in crate::sql::lexer::tokens(rest) {
        match token.kind {
            crate::sql::lexer::Kind::Punct if token.text == "(" => depth += 1,
            crate::sql::lexer::Kind::Punct if token.text == ")" => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            crate::sql::lexer::Kind::Word if depth == 0 => {
                return token.text.eq_ignore_ascii_case("union") || token.text.eq_ignore_ascii_case("intersect") || token.text.eq_ignore_ascii_case("except");
            }
            crate::sql::lexer::Kind::Whitespace | crate::sql::lexer::Kind::Comment => {}
            _ => return false,
        }
    }
    false
}

/// 子句级检查：断行期望、元素内的布尔组与 `case`、`from` 的 join 版式。
pub(super) fn check_clauses(statement_start: usize, statement_text: &str, base: usize, end: usize, found: &mut Vec<Violation>) {
    let text = &statement_text[base..end];
    let clauses = crate::sql::splitter::clause_spans(text);
    if clauses.first().map(|clause| clause.kind) != Some("select") {
        return;
    }
    let block_indent = block_indent(statement_text, base);
    let derived_source = clauses.iter().any(|clause| {
        clause.kind == "from"
            && crate::sql::splitter::split_elements(clause.kind, &text[clause.body_start..clause.body_end])
                .iter()
                .any(|element| crate::sql::decision::is_derived(&element.text))
    });
    let main_query = if is_with_root(text) && !followed_by_set_operator(statement_text, end) {
        &text[clauses[0].keyword_start..]
    } else {
        text
    };
    let simple = !derived_source
        && crate::sql::decision::is_simple(main_query)
        && clauses.iter().all(|clause| {
            let body = text[clause.body_start..clause.body_end].trim_end();
            !body.contains('\n') && !body.contains('\r')
        });
    if simple {
        for clause in clauses.iter().skip(1) {
            let relative = base + clause.keyword_start;
            let mut start = relative;
            let bytes = statement_text.as_bytes();
            while start > 0 && matches!(bytes[start - 1], b' ' | b'\t' | b'\r' | b'\n') {
                start -= 1;
            }
            if !statement_text[start..relative].contains('\n') {
                continue;
            }
            let keyword = clause.kind.split_ascii_whitespace().next().expect("clause keyword");
            found.push(Violation {
                expected: Mode::Inline,
                span: Span::new(statement_start + start, statement_start + relative),
                indent: block_indent,
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: QueryRule::InlineSimpleQuery.doc(),
                    anchor: Span::new(statement_start + relative, statement_start + relative + keyword.len()),
                    edit: QueryEdit::JoinBefore,
                },
            });
        }
    }
    let misplaced: Vec<&crate::sql::splitter::Clause> = clauses
        .iter()
        .skip(1)
        .filter(|clause| {
            let relative = base + clause.keyword_start;
            let line_start = statement_text[..relative].rfind('\n').map_or(0, |index| index + 1);
            !statement_text[line_start..relative].chars().all(|character| character == ' ' || character == '\t')
        })
        .collect();
    if !misplaced.is_empty() && !simple {
        for clause in misplaced {
            let relative = base + clause.keyword_start;
            let mut start = relative;
            let bytes = statement_text.as_bytes();
            while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
                start -= 1;
            }
            let keyword = clause.kind.split_ascii_whitespace().next().expect("clause keyword");
            found.push(Violation {
                expected: Mode::Break,
                span: Span::new(statement_start + start, statement_start + relative),
                indent: block_indent,
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: QueryRule::ClauseLine.doc(),
                    anchor: Span::new(statement_start + relative, statement_start + relative + keyword.len()),
                    edit: QueryEdit::BreakBefore,
                },
            });
        }
    }
    if !simple {
        for clause in clauses.iter().skip(1) {
            let relative = base + clause.keyword_start;
            let line_start = statement_text[..relative].rfind('\n').map_or(0, |index| index + 1);
            let prefix = &statement_text[line_start..relative];
            if !prefix.chars().all(|character| character == ' ' || character == '\t') || prefix.chars().count() == block_indent {
                continue;
            }
            let keyword = clause.kind.split_ascii_whitespace().next().expect("clause keyword");
            found.push(Violation {
                expected: Mode::Break,
                span: Span::new(statement_start + line_start, statement_start + relative),
                indent: block_indent,
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: QueryRule::ClauseLine.doc(),
                    anchor: Span::new(statement_start + relative, statement_start + relative + keyword.len()),
                    edit: QueryEdit::Indent,
                },
            });
        }
    }
    for clause in &clauses {
        if !BREAK_KINDS.contains(&clause.kind) {
            continue;
        }
        let body = &text[clause.body_start..clause.body_end];
        let keyword_start = base + clause.keyword_start;
        let keyword_span = Span::new(statement_start + keyword_start, statement_start + base + clause.body_start);
        let source_indent = line_indent(statement_text, keyword_start);
        let indent = block_indent;
        let has_join = clause.kind == "from" && crate::sql::decision::has_join(body);
        if matches!(clause.kind, "where" | "having") {
            let condition = r#where::parse(body);
            if condition.elements.is_empty() {
                continue;
            }
            found.extend(r#where::ConditionLayout::plan(body, condition, keyword_span, indent, source_indent, None));
        } else if !has_join {
            let elements = crate::sql::splitter::split_elements(clause.kind, body);
            if elements.is_empty() {
                continue;
            }
            match clause.kind {
                "select" => found.extend(SelectStrategy::plan(body, elements, keyword_span, indent)),
                "from" => found.extend(FromStrategy::plan(body, elements, keyword_span, indent)),
                "group by" => found.extend(GroupByStrategy::plan(body, elements, keyword_span, indent)),
                "order by" => found.extend(OrderByStrategy::plan(body, elements, keyword_span, indent)),
                _ => unreachable!("expected list clause"),
            }
        }
        let values_derived = clause.kind == "from" && !has_join && contains_values_derived(body);
        if !values_derived {
            ConditionGroupStrategy::check(statement_start, statement_text, base + clause.body_start, body, found);
            CaseStrategy::check(statement_start, statement_text, base + clause.body_start, body, found);
            FunctionArgRule::check(statement_start, statement_text, base + clause.body_start, body, found);
        }
        if has_join {
            JoinStrategy::check(statement_start, statement_text, body, keyword_span, indent, found);
            OnClause::check(statement_start, base + clause.body_start, indent, body, found);
        }
        if clause.kind == "group by" {
            RollupStrategy::check(statement_start, statement_text, base + clause.body_start, body, found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClausePlan, Mode, QueryEdit, SelectStrategy, Violation};
    use crate::sql::parse::Dialect;
    use crate::sql::postgresql::dql::subquery::SubqueryStrategy;

    fn violations(sql: &str) -> Vec<Violation> {
        crate::sql::checker::violations_with(sql, Dialect::Postgres)
    }

    #[test]
    fn flags_four_field_select() {
        let found = violations("select a, b, c, d from t");
        assert!(
            found
                .iter()
                .any(|violation| { matches!(violation.layout, ClausePlan::Select { strategy: SelectStrategy::ManyProjections, .. }) && violation.expected == Mode::Break })
        );
    }

    #[test]
    fn allows_three_conditions_inline_body() {
        assert!(
            violations("select a\nfrom t\nwhere a = 1 and b = 2 and c = 3")
                .iter()
                .all(|violation| !matches!(violation.layout, ClausePlan::Condition(_)))
        );
    }

    #[test]
    fn flags_inline_subquery() {
        let found = violations("select a from t where x in (select y from u group by y having count(*) > 1 and max(z) > 0 and min(z) < 9 and sum(z) > 1)");
        assert!(
            found
                .iter()
                .any(|violation| { matches!(violation.layout, ClausePlan::Local { doc, edit: QueryEdit::Subquery, .. } if doc == SubqueryStrategy::Expanded.doc()) })
        );
    }

    #[test]
    fn handles_later_statement_after_utf8_comment() {
        let sql = "-- 用户同步修复\nbegin;\nselect a, b, c, d from t;\ncommit;";
        let found = violations(sql);
        assert!(
            found
                .iter()
                .any(|violation| { matches!(violation.layout, ClausePlan::Select { strategy: SelectStrategy::ManyProjections, .. }) && violation.expected == Mode::Break })
        );
    }

    #[test]
    fn flags_breaking_group_inline() {
        let found = violations("select a\nfrom t\nwhere 1 = 1\n    and (x = 1 or y = 2 or z = 3 or w = 4)");
        assert!(found.iter().any(|violation| matches!(violation.layout, ClausePlan::Local { edit: QueryEdit::Group, .. })));
    }

    #[test]
    fn allows_inline_simple_group() {
        let found = violations("select a\nfrom t\nwhere 1 = 1\n    and (x = 1 or y = 2 or z = 3)\n    and b = 2\n    and c = 3");
        assert!(found.iter().all(|violation| !matches!(violation.layout, ClausePlan::Local { edit: QueryEdit::Group, .. })));
    }
}
