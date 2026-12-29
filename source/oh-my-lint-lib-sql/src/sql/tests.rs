//! SQL 规则的对外行为测试：诊断、修复、幂等与语料形态。

#[test]
fn three_aliased_fields_break() {
    use oh_my_lint_lib_core::model::Rule;
    use oh_my_lint_lib_core::span::Span;

    let sql = "select a x, b y, c as \"Z\"\nfrom t;";
    let expected = "select\n    a as x,\n    b as y,\n    c as z\nfrom t;";
    let findings = crate::sql::check(sql);
    let coded: Vec<_> = findings.iter().filter_map(|finding| finding.code.as_deref().map(|code| (finding.span, code))).collect();
    assert!(coded.contains(&(Span::new(0, "select".len()), "break-three-aliased-projections")), "{coded:?}");
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("fix aliased projections");
    assert_eq!(fix.codes, ["add-field-alias-as", "break-three-aliased-projections", "quote-field-alias"]);
    assert_eq!(fix.edits[0].replacement, expected);
    assert!(crate::sql::check(expected).is_empty());
}

#[test]
fn window_function_stays_inline() {
    let sql = "select a, rank() over(order by b) as r from t;";
    assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    assert_eq!(crate::sql::format(sql).expect("format"), sql);
}

#[test]
fn derived_table_breaks_from() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "select x from (select a from t) x, u;";
    let findings = crate::sql::check(sql);
    assert!(findings.iter().any(|finding| finding.code.as_deref() == Some("break-derived-source-list")), "{findings:?}");
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("format derived source list");
    assert!(fix.codes.iter().any(|code| code == "break-derived-source-list"), "{fix:?}");
    let fixed = &fix.edits[0].replacement;
    assert_eq!(fixed, "select x\nfrom\n    (select a from t) as x,\n    u;");
    assert!(crate::sql::check(fixed).is_empty(), "{fixed}");
}

#[test]
fn from_table_aliases_gain_as() {
    let sql = "select a from t x;";
    let findings = crate::sql::check(sql);
    assert_eq!(findings.iter().map(|finding| finding.code.as_deref()).collect::<Vec<_>>(), [Some("add-table-alias-as")]);
    assert_eq!(findings[0].span, oh_my_lint_lib_core::span::Span::empty(sql.find(" x;").expect("bare alias") + 1));
    let fixed = crate::sql::format(sql).expect("format table alias");
    assert_eq!(fixed, "select a from t as x;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn explicit_table_alias_as_is_unchanged() {
    let sql = "select a from t as x;";
    assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    assert_eq!(crate::sql::format(sql).expect("format"), sql);
}

#[test]
fn derived_table_alias_keeps_its_column_list() {
    let sql = "select * from (values (1)) seed(id);";
    let findings = crate::sql::check(sql);
    assert!(findings.iter().any(|finding| finding.code.as_deref() == Some("add-table-alias-as")), "{findings:?}");
    let fixed = crate::sql::format(sql).expect("format derived alias");
    assert_eq!(fixed, "select *\nfrom (\n    values (1)\n) as seed (id);");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn tight_table_aliases_keep_a_space_before_as() {
    let sql = "select * from (select 1)x;";
    let fixed = crate::sql::format(sql).expect("format tight alias");
    assert!(fixed.contains(") as x;"), "{fixed}");
    assert!(!fixed.contains(")as"), "{fixed}");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn tight_derived_values_alias_keeps_a_space_before_as() {
    let sql = "select * from (values (1))x;";
    let fixed = crate::sql::format(sql).expect("format tight values alias");
    assert!(fixed.contains(") as x;"), "{fixed}");
    assert!(!fixed.contains(")as"), "{fixed}");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn tight_quoted_alias_keeps_a_space_before_as() {
    let sql = "select a from (select 1)\"X\";";
    let fixed = crate::sql::format(sql).expect("format tight quoted alias");
    assert!(fixed.contains(") as \"X\";"), "{fixed}");
    assert!(!fixed.contains(")as"), "{fixed}");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn comma_and_join_sources_gain_as() {
    let sql = "select a from t x, u y join v z on y.id = z.id;";
    let fixed = crate::sql::format(sql).expect("format sources");
    assert_eq!(fixed, "select a\nfrom t as x\ncross join u as y\njoin v as z on y.id = z.id;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn cte_aliases_do_not_gain_as() {
    let sql = "with c (x) as (values (1)) select * from c;";
    let fixed = crate::sql::format(sql).expect("format cte");
    assert!(fixed.contains("from c;"), "{fixed}");
    assert!(!fixed.contains("as c"), "{fixed}");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second fix"), fixed);
}

#[test]
fn update_target_alias_stays_without_as() {
    let sql = "update t x set a = 1 from u y where x.id = y.id;";
    let fixed = crate::sql::format(sql).expect("format update");
    assert_eq!(fixed, "update t x set a = 1 from u as y where x.id = y.id;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");

    let sql = "update t x set a = 1;";
    assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    assert_eq!(crate::sql::format(sql).expect("format"), sql);
}

#[test]
fn unparseable_statement_gains_no_table_alias_as() {
    let sql = "select a from t x where (";
    let findings = crate::sql::check(sql);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(crate::sql::format(sql).expect("format"), sql);
}

#[test]
fn wraps_break_on_condition() {
    let sql = "select a from t join u on t.id = u.id and t.kind = u.kind and t.deleted = 0 and u.deleted = 0;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(
        fixed,
        "select a\nfrom t\njoin u on (\n    1 = 1\n    and t.id = u.id\n    and t.kind = u.kind\n    and t.deleted = 0\n    and u.deleted = 0\n);"
    );
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
}

#[test]
fn inline_on_and_where_are_not_wrapped() {
    let on = "select a from t join u on t.id = u.id and t.deleted = 0;";
    let fixed = crate::sql::format(on).expect("format");
    assert_eq!(fixed, "select a\nfrom t\njoin u on t.id = u.id and t.deleted = 0;");

    let where_sql = "select a from t where a = 1 and b = 2 and c = 3;";
    let fixed = crate::sql::format(where_sql).expect("format");
    assert_eq!(fixed, "select a\nfrom t\nwhere a = 1 and b = 2 and c = 3;");
}

#[test]
fn single_subquery_condition_stays_unwrapped() {
    let sql = "select a from t where exists (select 1 from u where a = 1 and b = 2 and c = 3 and d = 4);";
    let fixed = crate::sql::format(sql).expect("format");
    assert!(fixed.starts_with("select a\nfrom t\nwhere exists ("), "{fixed}");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn unwraps_inline_condition_bodies() {
    let where_sql = "select a\nfrom t\nwhere (\n    1 = 1\n    and a = 1\n    and b = 2\n);";
    assert_eq!(crate::sql::format(where_sql).expect("format"), "select a\nfrom t\nwhere a = 1 and b = 2;");

    let on_sql = "select a from t join u on (t.id = u.id and t.deleted = 0);";
    assert_eq!(crate::sql::format(on_sql).expect("format"), "select a\nfrom t\njoin u on t.id = u.id and t.deleted = 0;");
}

#[test]
fn wraps_each_break_on_condition_in_multi_join() {
    let sql =
        "select a from t join u on t.id = u.id and t.kind = u.kind and t.deleted = 0 and u.deleted = 0 join v on v.id = u.id and v.kind = u.kind and v.deleted = 0 and v.status = 1 where t.a = 1;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(
        fixed,
        "select a\n\
         from t\n\
         join u on (\n\
         \u{20}   1 = 1\n\
         \u{20}   and t.id = u.id\n\
         \u{20}   and t.kind = u.kind\n\
         \u{20}   and t.deleted = 0\n\
         \u{20}   and u.deleted = 0\n\
         )\n\
         join v on (\n\
         \u{20}   1 = 1\n\
         \u{20}   and v.id = u.id\n\
         \u{20}   and v.kind = u.kind\n\
         \u{20}   and v.deleted = 0\n\
         \u{20}   and v.status = 1\n\
         )\n\
         where t.a = 1;"
    );
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
}

#[test]
fn ctas_keeps_break_where_block() {
    let sql = "create temp table t as (select id from u where a = 1 and b = 2 and c = 3 and d = 4);";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(
        fixed,
        "create temp table t as (\n    select id\n    from u\n    where (\n        1 = 1\n        and a = 1\n        and b = 2\n        and c = 3\n        and d = 4\n    )\n);"
    );
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn condition_block_before_set_op_has_no_blank_line() {
    let sql = "with recursive t (n) as (select 1 where a = 1 and b = 2 and c = 3 and d = 4 union all select 2) select * from t;";
    let expected = "with\n\
                    recursive t (n) as (\n\
                    \u{20}   select 1\n\
                    \u{20}   where (\n\
                    \u{20}       1 = 1\n\
                    \u{20}       and a = 1\n\
                    \u{20}       and b = 2\n\
                    \u{20}       and c = 3\n\
                    \u{20}       and d = 4\n\
                    \u{20}   )\n\
                    \u{20}   union all\n\
                    \u{20}   select 2\n\
                    )\n\
                    select * from t;";
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
    assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    let blank = expected.replace(")\n    union all", ")\n\n    union all");
    assert_eq!(crate::sql::format(&blank).expect("format blank"), expected);
    assert!(!crate::sql::check(&blank).is_empty(), "check should report the blank line");
}

#[test]
fn wraps_break_where_and_having_before_next_clauses() {
    let sql = "select a, count(*) from t where a = 1 and b = 2 and c = 3 and d = 4 group by a having count(*) > 1 and sum(b) > 2 and min(c) > 3 and max(d) > 4 order by a;";
    let fixed = crate::sql::format(sql).expect("format");
    assert!(
        fixed.contains("where (\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and d = 4\n)\ngroup by a\n"),
        "{fixed}"
    );
    assert!(
        fixed.contains("having (\n    1 = 1\n    and count(*) > 1\n    and sum(b) > 2\n    and min(c) > 3\n    and max(d) > 4\n)\norder by a;"),
        "{fixed}"
    );
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
}

#[test]
fn single_subquery_on_stays_unwrapped() {
    let sql = "select a from t join u on exists (select 1 from v where a = 1 and b = 2 and c = 3 and d = 4);";
    let fixed = crate::sql::format(sql).expect("format");
    assert!(fixed.contains("join u on exists ("), "{fixed}");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn on_condition_stops_before_cross_join_comma() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "select a from t join u on t.id = u.id and t.kind = u.kind and t.deleted = 0 and u.deleted = 0, v;";
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("format join and condition");
    assert_eq!(fix.codes, ["align-join-clause", "break-many-conditions", "break-query-clause", "explicit-cross-join"]);
    let fixed = &fix.edits[0].replacement;
    assert_eq!(
        fixed,
        "select a\nfrom t\njoin u on (\n    1 = 1\n    and t.id = u.id\n    and t.kind = u.kind\n    and t.deleted = 0\n    and u.deleted = 0\n)\ncross join v;"
    );
    assert!(crate::sql::check(fixed).is_empty(), "{fixed}");
}

#[test]
fn simple_three_clause_subquery_stays_inline() {
    let sql = "select a from t where b < (\n    select 0.2 * avg(c)\n    from u\n    where u.id = t.id\n);";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select a\nfrom t\nwhere b < (select 0.2 * avg(c) from u where u.id = t.id);");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn window_case_stays_inline() {
    let sql = "select rank() over(partition by (case when grouping(s_state) = 0 then s_state end) order by sum(x) desc) as r from t;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(
        fixed,
        "select rank() over(partition by (case when grouping(s_state) = 0 then s_state end) order by sum(x) desc) as r from t;"
    );
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");

    let expanded = "select rank() over(partition by (case\n    when grouping(s_state) = 0\n    then s_state\nend) order by sum(x) desc) as r from t;";
    assert_eq!(crate::sql::format(expanded).expect("format"), fixed);
}

#[test]
fn inline_where_keeps_simple_query_inline() {
    let sql = "select a from t where ((a = 1)) order by a;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select a from t where a = 1 order by a;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn inlines_simple_root_query_clauses() {
    let sql = "select id, title\nfrom public.job\nwhere done = false;";
    let findings = crate::sql::check(sql);
    assert!(findings.iter().any(|finding| finding.code.as_deref() == Some("inline-simple-query")), "{findings:?}");
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select id, title from public.job where done = false;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
}

#[test]
fn inlines_simple_query_with_order_and_limit() {
    let sql = "select id\nfrom public.job\nwhere done = false\norder by id\nlimit 1;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select id from public.job where done = false order by id limit 1;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(&fixed).expect("second"), fixed);
}

#[test]
fn wraps_break_on_or_chain() {
    let sql = "select a from t join u on t.id = u.id or t.kind = u.kind or t.deleted = 0 or u.deleted = 0;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(
        fixed,
        "select a\nfrom t\njoin u on (\n    1 = 0\n    or t.id = u.id\n    or t.kind = u.kind\n    or t.deleted = 0\n    or u.deleted = 0\n);"
    );
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn sentinel_shape_matches_corpus() {
    let sql = "select a\nfrom t\nwhere (\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and d = 4\n);";
    assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    assert_eq!(crate::sql::format(sql).expect("format"), sql);
}

/// 阶段 3 语料：DDL/DML 夹具的 `check` 必须干净。
///
/// 夹具已经过 formatter 处理；仍不断言 `format == fixture`，因为
/// 不支持的语句会按 R34 保留原始字节，只断言检查通过。
#[test]
fn ddl_dml_corpus_is_clean() {
    const FIXTURES: [(&str, &str); 7] = [
        ("alter_table.sql", include_str!("../../../../public/sqlfluff/postgres/alter_table.sql")),
        ("create_index.sql", include_str!("../../../../public/sqlfluff/postgres/create_index.sql")),
        ("create_table.sql", include_str!("../../../../public/sqlfluff/postgres/create_table.sql")),
        ("create_table_as.sql", include_str!("../../../../public/sqlfluff/postgres/create_table_as.sql")),
        (
            "create_table_column_storage_compression.sql",
            include_str!("../../../../public/sqlfluff/postgres/create_table_column_storage_compression.sql"),
        ),
        ("delete.sql", include_str!("../../../../public/sqlfluff/postgres/delete.sql")),
        ("explain.sql", include_str!("../../../../public/sqlfluff/postgres/explain.sql")),
    ];
    for (name, sql) in FIXTURES {
        let findings = crate::sql::check(sql);
        assert!(findings.is_empty(), "{name}: {findings:?}");
    }
}

#[test]
fn inline_subquery_is_expanded() {
    let sql = "select a from t where x in (select y from u group by y having count(*) > 1 and max(z) > 0 and min(z) < 9 and sum(z) > 1)";
    assert!(crate::sql::check(sql).iter().any(|finding| finding.rule == "sql-break"));
    let fixed = crate::sql::format(sql).expect("format");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

const BROKEN: &str = "select a from t where (x between (select 1 from u)) and (select 2 from u)";

fn block(text: &str) -> oh_my_lint_lib_core::model::Block {
    oh_my_lint_lib_core::model::Block {
        span: oh_my_lint_lib_core::span::Span::default(),
        text: text.to_owned(),
        language: oh_my_lint_lib_core::model::Language::Sql,
    }
}

#[test]
fn skips_unparseable_statement() {
    let findings = crate::sql::check(BROKEN);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(crate::sql::format(BROKEN).expect("format"), BROKEN);
}

#[test]
fn dialect_controls_statement_handling() {
    let sql = "select a from t distribute by a";
    for dialect in [crate::sql::Dialect::Postgres, crate::sql::Dialect::Hive] {
        let findings = crate::sql::check_with(sql, dialect);
        assert!(findings.iter().all(|finding| !finding.message.contains("does not parse")), "{dialect:?}: {findings:?}");
    }
    assert_eq!(crate::sql::format_with(sql, crate::sql::Dialect::Postgres).expect("format"), sql);
}

#[test]
fn mysql_formats_company_query_shapes() {
    let sql = "SET @STORE_ID = NULL;\nSET SESSION group_concat_max_len = 102400;\nWITH\nshape_size AS (\n    SELECT '圆' AS rug_type, 1 AS sort_no\n    UNION ALL SELECT '方', 2\n),\nshape_dim AS (\n    SELECT DISTINCT rug_type, sort_no\n    FROM shape_size\n)\n\nSELECT\n    sd.rug_type,\n    group_concat(DISTINCT ss.rug_type ORDER BY ss.rug_type SEPARATOR ' | ') AS rug_types,\n    CASE WHEN COUNT(*) = 0 THEN '0%' ELSE concat(round(100.0 / COUNT(*), 2), '%') END AS rate_pct\nFROM shape_dim AS sd\nINNER JOIN shape_size AS ss ON ss.rug_type = sd.rug_type\nWHERE\n    (sd.sort_no <=> 1)\n    AND COALESCE(sd.sort_no, 0) > 0\n    AND CAST(sd.sort_no AS CHAR) <> ''\nGROUP BY sd.rug_type\nORDER BY sd.sort_no;\n";
    let formatted = crate::sql::format_with(sql, crate::sql::Dialect::Mysql).expect("format mysql query");
    assert!(formatted.contains("set @store_id = null;"), "{formatted}");
    assert!(formatted.contains("set session group_concat_max_len = 102400;"), "{formatted}");
    assert!(formatted.contains("group_concat(distinct ss.rug_type order by ss.rug_type separator ' | ')"), "{formatted}");
    assert!(!formatted.contains("group_concat(\n"), "{formatted}");
    assert!(formatted.contains("sd.sort_no <=> 1"), "{formatted}");
    assert!(formatted.contains("cast(sd.sort_no as char)"), "{formatted}");
    assert!(crate::sql::parse::parse(&formatted, crate::sql::Dialect::Mysql).is_ok(), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat mysql query"), formatted);
}

#[test]
fn mysql_layout_folds_join_on_and_anchors_groups() {
    let sql = "select coalesce(a.qty, 0) * 100.0\n    / b.total as rate, a.pid\nfrom t as a\ninner join u as b\n    on b.id = a.id\nwhere (\n    a.pid is not null\n    and a.status = 1\n    and a.kind = 2\n    and (\n        a.start_date is null\n        or a.created_at >= convert_tz(\n            a.start_date,\n            a.tz,\n            'UTC'\n        )\n        or ( a.asin is null and a.sku <=> b.sku )\n    )\n);";
    let formatted = crate::sql::format_with(sql, crate::sql::Dialect::Mysql).expect("format mysql join and groups");
    assert!(formatted.contains("join u as b on b.id = a.id"), "{formatted}");
    assert!(!formatted.contains("inner join"), "{formatted}");
    assert!(formatted.contains("1 = 0"), "{formatted}");
    assert!(formatted.contains("or a.start_date is null"), "{formatted}");
    assert!(formatted.contains("convert_tz(a.start_date, a.tz, 'UTC')"), "{formatted}");
    assert!(formatted.contains("(a.asin is null and a.sku <=> b.sku)"), "{formatted}");
    assert!(formatted.contains("\n    )\n);"), "{formatted}");
    assert!(formatted.contains("* 100.0 / b.total"), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat mysql join and groups"), formatted);
}

#[test]
fn field_aliases_are_normalized_by_dialect() {
    let sql = "select a as Foo, b y, c as 中文 from t;";
    let pg = crate::sql::format_with(sql, crate::sql::Dialect::Postgres).expect("format postgres alias");
    assert!(pg.contains("as foo") && pg.contains("as y") && pg.contains("as \"中文\""), "{pg}");
    assert!(!pg.contains("\"foo\"") && !pg.contains("\"y\""), "{pg}");
    assert!(crate::sql::check_with(&pg, crate::sql::Dialect::Postgres).is_empty(), "{pg}");
    let mysql = crate::sql::format_with(sql, crate::sql::Dialect::Mysql).expect("format mysql alias");
    assert!(mysql.contains("as foo") && mysql.contains("as y") && mysql.contains("as `中文`"), "{mysql}");
    assert!(!mysql.contains("`foo`") && !mysql.contains("`y`"), "{mysql}");
    assert!(crate::sql::check_with(&mysql, crate::sql::Dialect::Mysql).is_empty(), "{mysql}");
    assert_eq!(crate::sql::format_with(&mysql, crate::sql::Dialect::Mysql).expect("reformat mysql alias"), mysql);
}

#[test]
fn mysql_select_modifier_is_not_rewritten_as_alias() {
    let sql = "SELECT SQL_CALC_FOUND_ROWS a, b FROM t WHERE id = 1;";
    let formatted = crate::sql::format_with(sql, crate::sql::Dialect::Mysql).expect("format mysql select modifier");
    assert!(formatted.contains("sql_calc_found_rows a, b"), "{formatted}");
    assert!(!formatted.contains("sql_calc_found_rows as a"), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat mysql select modifier"), formatted);
    let aliased = crate::sql::format_with("SELECT SQL_CALC_FOUND_ROWS a b FROM t;", crate::sql::Dialect::Mysql).expect("format mysql modifier alias");
    assert!(aliased.contains("sql_calc_found_rows a as b"), "{aliased}");
    let distinct = crate::sql::format_with("SELECT DISTINCT a b FROM t;", crate::sql::Dialect::Mysql).expect("format mysql distinct alias");
    assert!(distinct.contains("distinct a as b"), "{distinct}");
}

#[test]
fn reserved_field_aliases_keep_quotes() {
    let pg = crate::sql::format_with("select 1 as \"select\";", crate::sql::Dialect::Postgres).expect("format postgres reserved alias");
    assert_eq!(pg, "select 1 as \"select\";");
    let mysql = crate::sql::format_with("select 1 as `select`;", crate::sql::Dialect::Mysql).expect("format mysql reserved alias");
    assert_eq!(mysql, "select 1 as `select`;");
}

#[test]
fn mysql_keeps_subquery_calls_multiline() {
    let sql = "select coalesce(\n    (select max(a) from t),\n    0\n) from t;";
    let formatted = crate::sql::format_with(sql, crate::sql::Dialect::Mysql).expect("format mysql subquery call");
    assert!(formatted.contains("coalesce(\n"), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat mysql subquery call"), formatted);
}

#[test]
fn mysql_formats_ddl_and_upsert() {
    let create = "CREATE TABLE t (a INTEGER, b REAL, c DOUBLE PRECISION, d NUMERIC(10, 2), ts TIMESTAMP NULL) ENGINE=InnoDB;";
    let formatted = crate::sql::format_with(create, crate::sql::Dialect::Mysql).expect("format mysql ddl");
    assert!(formatted.contains("a int"), "{formatted}");
    assert!(formatted.contains("b real"), "{formatted}");
    assert!(formatted.contains("c double"), "{formatted}");
    assert!(formatted.contains("d decimal(10, 2)"), "{formatted}");
    assert!(formatted.contains("ts timestamp"), "{formatted}");
    assert!(!formatted.contains("ts timestamp null"), "{formatted}");
    assert!(!formatted.contains("float4") && !formatted.contains("float8"), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat mysql ddl"), formatted);
    let upsert = "INSERT INTO t (a, b) VALUES (1, 2) ON DUPLICATE KEY UPDATE b = VALUES(b);";
    let formatted = crate::sql::format_with(upsert, crate::sql::Dialect::Mysql).expect("format mysql upsert");
    assert!(formatted.contains("on duplicate key update"), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat mysql upsert"), formatted);
    let ddls = "CREATE TABLE t (a INT);\n\nCREATE INDEX i ON t (a);";
    let formatted = crate::sql::format_with(ddls, crate::sql::Dialect::Mysql).expect("format mysql ddls");
    assert!(
        formatted.find("create table").is_some_and(|table| formatted.find("create index").is_some_and(|index| table < index)),
        "{formatted}"
    );
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    let plain = "CREATE TABLE t (a REAL, b DOUBLE PRECISION);";
    let formatted = crate::sql::format_with(plain, crate::sql::Dialect::Mysql).expect("format plain mysql ddl");
    assert!(formatted.contains("a real"), "{formatted}");
    assert!(formatted.contains("b double"), "{formatted}");
    assert!(!formatted.contains("float4") && !formatted.contains("float8"), "{formatted}");
    assert!(crate::sql::check_with(&formatted, crate::sql::Dialect::Mysql).is_empty(), "{formatted}");
    assert_eq!(crate::sql::format_with(&formatted, crate::sql::Dialect::Mysql).expect("reformat plain mysql ddl"), formatted);
}

#[test]
fn mixed_file_keeps_unparseable_statement() {
    let prefix = "select a as x, b as y, c as z from t;\n";
    let sql = format!("{prefix}{BROKEN};\nselect a from u;");
    let findings = crate::sql::check(&sql);
    assert!(!findings.is_empty(), "{findings:?}");
    assert!(findings.iter().all(|finding| !finding.message.contains("does not parse")), "{findings:?}");
    let bad = oh_my_lint_lib_core::span::Span::new(prefix.len(), prefix.len() + BROKEN.len());
    assert!(findings.iter().all(|finding| !finding.span.intersects(bad)), "{findings:?}");
    let formatted = crate::sql::format(&sql).expect("format");
    assert!(formatted.contains(BROKEN), "{formatted}");
    assert!(!formatted.contains("select a as x, b as y, c as z"), "{formatted}");
    assert!(formatted.ends_with("select a from u;"), "{formatted}");
    assert_eq!(crate::sql::format(&formatted).expect("format"), formatted);
}

#[test]
fn separates_cte_definitions() {
    let sql = "with\na as (select 1), b as (select 2)\nselect *\nfrom a;";
    let expected = "with\na as (select 1),\nb as (select 2)\nselect * from a;";
    assert!(!crate::sql::check(sql).is_empty());
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
    assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
}

#[test]
fn inlines_single_simple_cte() {
    let sql = "with\nx as (select a from t)\nselect * from x";
    let expected = "with x as (select a from t)\nselect * from x;";
    assert!(!crate::sql::check(sql).is_empty());
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
    assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
}

#[test]
fn keeps_multiple_or_complex_cte_broken() {
    let sql = "with\na as (select 1), b as (select 2)\nselect * from a";
    let expected = "with\na as (select 1),\nb as (select 2)\nselect * from a;";
    assert_eq!(crate::sql::format(sql).expect("format"), expected);

    let sql = "with x as (select a from t where a = 1 and b = 2) select * from x";
    let expected = "with\nx as (\n    select a\n    from t\n    where a = 1 and b = 2\n)\nselect * from x;";
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
}

#[test]
fn inlines_simple_dml_cte_bodies() {
    for body in ["delete from a returning *", "update a set b = 5 returning *", "insert into a values (5) returning *"] {
        let sql = format!("with\ntbl as (\n    {body}\n)\nselect *\nfrom tbl;");
        let expected = format!("with tbl as ({body})\nselect * from tbl;");
        assert!(!crate::sql::check(&sql).is_empty());
        assert_eq!(crate::sql::format(&sql).expect("format"), expected);
        assert!(crate::sql::check(&expected).is_empty(), "{:?}", crate::sql::check(&expected));
        assert_eq!(crate::sql::format(&expected).expect("reformat"), expected);
    }
}

#[test]
fn keeps_complex_main_query_broken_after_cte() {
    let sql = "with x as (select 1) select a, b, c, d from x";
    let expected = "with x as (select 1)\nselect\n    a,\n    b,\n    c,\n    d\nfrom x;";
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
    assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    assert_eq!(crate::sql::format(expected).expect("reformat"), expected);
}

#[test]
fn ctas_realigns_aligned_select_to_block() {
    let sql = "create table t as (\n    select m.id as main_meta_id,\n           m.version,\n           m.namespace,\n           m.callable_types,\n           m.gmt_create,\n           m.gmt_modified\n    from t\n);";
    let expected = "create table t as (\n    select\n        m.id as main_meta_id,\n        m.version,\n        m.namespace,\n        m.callable_types,\n        m.gmt_create,\n        m.gmt_modified\n    from t\n);";
    assert!(!crate::sql::check(sql).is_empty());
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
    assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
}

#[test]
fn distinct_from_condition_is_parenthesized_in_block() {
    let sql = "select * from t where 1 = 1 and a = 1 and b = 2 and c = 3 and d is distinct from 'x';";
    let expected = "select *\nfrom t\nwhere (\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and (d is distinct from 'x')\n);";
    assert_eq!(crate::sql::format(sql).expect("format"), expected);
    assert!(!crate::sql::check(sql).is_empty());
    assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
}

#[test]
fn values_derived_table_is_not_a_subquery() {
    let sql = "select *\nfrom (\n    values (1)\n) as a (x);";
    let findings = crate::sql::check(sql);
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn update_with_values_derived_is_clean() {
    let sql = "update sys_permission p\n\
               set resource_path = spec.resource_path, http_method = 'POST'\n\
               from (\n\
               \u{20}   values\n\
               \u{20}   ('dlp:read:21', '/api/a'),\n\
               \u{20}   ('dlp:read:22', '/api/b')\n\
               ) as spec (permission_code, resource_path)\n\
               where p.permission_code = spec.permission_code and p.deleted = 0;";
    assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    assert_eq!(crate::sql::format(sql).expect("format"), sql);
}

#[test]
fn unsupported_layout_still_normalizes_tokens() {
    let sql = "ALTER FOREIGN TABLE t ADD COLUMN c INT;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "alter foreign table t add column c int;");
    assert!(crate::sql::check(&fixed).is_empty());
    assert_eq!(crate::sql::format(&fixed).expect("format"), fixed);
}

#[test]
fn conservative_skips_unsupported_layout() {
    let sql = "ALTER FOREIGN TABLE t ADD COLUMN c INT;";
    let formatted = crate::sql::format_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).expect("format conservative");
    assert_eq!(formatted, sql);
    assert!(
        crate::sql::check_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).is_empty(),
        "conservative check should skip unsupported layout"
    );
    let best_effort = crate::sql::format_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::BestEffort).expect("format best effort");
    assert_eq!(best_effort, "alter foreign table t add column c int;");
    assert!(!crate::sql::check_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::BestEffort).is_empty());
}

#[test]
fn conservative_skips_other_statements() {
    let sql = "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DO NOTHING;";
    let formatted = crate::sql::format_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).expect("format conservative");
    assert_eq!(formatted, sql);
    assert!(crate::sql::check_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).is_empty());
}

#[test]
fn conservative_formats_query_layout() {
    let sql = "SELECT A FROM T WHERE X=1;";
    let expected = "select a from t where x = 1;";
    let formatted = crate::sql::format_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).expect("format query");
    assert_eq!(formatted, expected);
    assert!(
        crate::sql::check_with_mode(&formatted, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).is_empty(),
        "{formatted}"
    );
    assert_eq!(
        crate::sql::format_with_mode(&formatted, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).expect("reformat query"),
        formatted
    );
}

#[test]
fn conservative_formats_insert_values() {
    let sql = "INSERT INTO t (a) VALUES (1);";
    let formatted = crate::sql::format_with_mode(sql, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).expect("format insert");
    assert_eq!(formatted, "insert into t (a) values (1);");
    assert!(
        crate::sql::check_with_mode(&formatted, crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative).is_empty(),
        "{formatted}"
    );
}

#[test]
fn conservative_rule_skips_unsupported_fix() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "ALTER FOREIGN TABLE t ADD COLUMN c INT;";
    let rule = crate::sql::SqlRule::with_mode(crate::sql::Dialect::Postgres, crate::sql::FormatMode::Conservative);
    assert!(rule.fix(&block(sql)).is_none());
}

#[test]
fn options_keyword_keeps_space() {
    let sql = "ALTER FOREIGN TABLE t OPTIONS (ADD a 'b');";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "alter foreign table t options (add a 'b');");
}

#[test]
fn other_statements_are_token_normalized() {
    let sql = "INSERT INTO t (a) VALUES (1)";
    assert!(!crate::sql::check(sql).is_empty());
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "insert into t (a) values (1);");
    assert!(crate::sql::check(&fixed).is_empty());
}

#[test]
fn final_semicolon_tracks_last_statement() {
    let all_processed = "select a from t;\nselect b from u;";
    assert_eq!(crate::sql::format(all_processed).expect("format"), all_processed);
    let last_skipped = "select a from t;\ninsert into t (a) values (1);";
    assert_eq!(crate::sql::format(last_skipped).expect("format"), last_skipped);
    let missing_last = "select a from t;\nselect b from u";
    assert_eq!(crate::sql::format(missing_last).expect("format"), "select a from t;\nselect b from u;");
}

#[test]
fn comments_are_removed_from_parseable_statements() {
    let sql = "-- head\nSELECT A FROM t;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select a from t;");
    assert!(crate::sql::check(&fixed).is_empty());
}

#[test]
fn comments_before_unparseable_statements_are_removed() {
    let sql = "-- drop\nselect a from t where (x between (select 1 from u)) and (select 2 from u);";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select a from t where (x between (select 1 from u)) and (select 2 from u);");
}

#[test]
fn comments_inside_unparseable_statements_are_kept() {
    let sql = "select a -- keep\nfrom t where (x between (select 1 from u)) and (select 2 from u);";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select a -- keep\nfrom t where (x between (select 1 from u)) and (select 2 from u);");
}

#[test]
fn missing_final_semicolon_is_reported_and_fixed() {
    let sql = "select a from t";
    let findings = crate::sql::check(sql);
    assert!(findings.iter().any(|finding| finding.code.as_deref() == Some("terminate-final-statement")), "{findings:?}");
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "select a from t;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn alter_table_name_starting_with_select_is_formatted() {
    let sql = "ALTER TABLE selected_table DROP COLUMN IF EXISTS datasource_id;";
    let fixed = crate::sql::format(sql).expect("format");
    assert_eq!(fixed, "alter table selected_table drop column if exists datasource_id;");
    assert!(crate::sql::check(&fixed).is_empty(), "{fixed}");
}

#[test]
fn fix_mode_accepts_unparseable_block() {
    use oh_my_lint_lib_core::model::Rule;

    let rule = crate::sql::SqlRule::default();
    let broken = block(BROKEN);
    assert!(rule.can_fix(&broken).is_ok());
    assert!(rule.fix(&broken).is_none());
    assert!(rule.can_fix(&block("select a from t -- note")).is_ok());

    let mixed = block(&format!("select a as x, b as y, c as z from t;\n{BROKEN};"));
    let fix = rule.fix(&mixed).expect("fix");
    let replacement = &fix.edits[0].replacement;
    assert!(replacement.contains(BROKEN), "{replacement}");
    assert!(replacement.ends_with(&format!("{BROKEN};")), "{replacement}");
}

#[test]
fn layout_rule_documentation_examples_round_trip() {
    use oh_my_lint_lib_core::model::Rule;

    let rule = crate::sql::SqlRule::default();
    let write_only = crate::sql::FileEndRule::Normalize.code();
    for doc in rule.codes() {
        if doc.code == write_only || crate::sql::token::TokenRule::DOCS.iter().any(|token| token.code == doc.code) {
            continue;
        }
        let fix = rule.fix(&block(doc.before)).unwrap_or_else(|| panic!("{}: example produces no fix", doc.code));
        let final_text = crate::sql::format(doc.before).expect("format example");
        assert_eq!(final_text, doc.after, "{}", doc.code);
        assert!(fix.codes.iter().any(|code| code == doc.code), "{}: {:?}", doc.code, fix.codes);
        let findings = crate::sql::check(doc.before);
        assert!(
            findings.iter().all(|finding| finding.code.as_ref().is_some_and(|code| fix.codes.contains(code))),
            "{}: {findings:?}",
            doc.code
        );
        assert!(crate::sql::check(doc.after).is_empty(), "{}", doc.code);
        assert_eq!(crate::sql::format(doc.after).expect("format example"), doc.after, "{}", doc.code);
    }
}

#[test]
fn condition_rule_codes_follow_nested_original_keywords() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "select '中文 where';\nSELECT 'ON' AS tag FROM t WHERE EXISTS (SELECT 1 FROM u WHERE a=1 AND b=2 AND c=3 AND abs(d)=4) AND t.flag=1;";
    let findings = crate::sql::check(sql);
    let coded: Vec<_> = findings
        .iter()
        .filter_map(|finding| {
            let code = finding.code.as_deref()?.strip_suffix("-conditions")?;
            Some((finding.span.start, &sql[finding.span.start..finding.span.end], code))
        })
        .collect();
    let first = sql.find("WHERE EXISTS").expect("outer condition");
    let second = sql.find("WHERE a=1").expect("inner condition");
    assert_eq!(coded, [(first, "WHERE", "break-complex"), (second, "WHERE", "break-many")]);
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("fix nested query");
    assert_eq!(
        fix.codes.iter().map(String::as_str).filter(|code| code.ends_with("-conditions")).collect::<Vec<_>>(),
        ["break-complex-conditions", "break-many-conditions"]
    );
    let fixed = &fix.edits[0].replacement;
    assert!(crate::sql::check(fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(fixed).expect("second fix"), *fixed);
}

#[test]
fn clause_rule_codes_follow_original_projection_and_condition_keywords() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "SELECT '中文 SELECT', CASE WHEN x=1 THEN 0 ELSE 1 END, y, z FROM (SELECT a x, b y, c z FROM u) t WHERE x=1 AND y=2 AND z=3 AND x<5;";
    let findings = crate::sql::check(sql);
    let coded: Vec<_> = findings
        .iter()
        .filter_map(|finding| {
            let code = finding.code.as_deref()?;
            (code.ends_with("-projections") || code.ends_with("-conditions")).then(|| (finding.span.start, &sql[finding.span.start..finding.span.end], code))
        })
        .collect();
    let inner = sql.find("SELECT a x").expect("inner projection");
    let condition = sql.find("WHERE x=1").expect("condition");
    assert_eq!(
        coded,
        [
            (0, "SELECT", "break-many-projections"),
            (inner, "SELECT", "break-three-aliased-projections"),
            (condition, "WHERE", "break-many-conditions")
        ]
    );
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("fix nested query");
    assert_eq!(
        fix.codes
            .iter()
            .map(String::as_str)
            .filter(|code| code.ends_with("-conditions") || code.ends_with("-projections"))
            .collect::<Vec<_>>(),
        ["break-many-conditions", "break-many-projections", "break-three-aliased-projections"]
    );
    let fixed = &fix.edits[0].replacement;
    assert!(fixed.contains("'中文 SELECT'"), "{fixed}");
    assert!(crate::sql::check(fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(fixed).expect("second fix"), *fixed);
}

#[test]
fn source_rule_codes_follow_nested_original_from_and_join_boundaries() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "select '前置 FROM JOIN ,';\nSELECT '中文 FROM JOIN ,' AS tag, a IS DISTINCT FROM b AS differs FROM (SELECT 1 FROM t, \
               u LEFT OUTER JOIN v ON u.tag='内 JOIN , FROM', w CROSS JOIN z) q, r;";
    let findings = crate::sql::check(sql);
    let coded: Vec<_> = findings
        .iter()
        .filter_map(|finding| {
            let code = finding.code.as_deref()?;
            matches!(code, "break-derived-source-list" | "explicit-cross-join" | "align-join-clause").then(|| (finding.span.start, &sql[finding.span.start..finding.span.end], code))
        })
        .collect();
    assert_eq!(
        coded,
        [
            (sql.find("FROM (SELECT").expect("source list"), "FROM", "break-derived-source-list"),
            (sql.find(", u LEFT").expect("first comma"), ",", "explicit-cross-join"),
            (sql.find("JOIN v ON").expect("left join"), "JOIN", "align-join-clause"),
            (sql.find(", w CROSS").expect("second comma"), ",", "explicit-cross-join"),
            (sql.find("JOIN z)").expect("cross join"), "JOIN", "align-join-clause")
        ]
    );
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("format nested sources");
    assert_eq!(
        fix.codes
            .iter()
            .map(String::as_str)
            .filter(|code| matches!(*code, "break-derived-source-list" | "explicit-cross-join" | "align-join-clause"))
            .collect::<Vec<_>>(),
        ["align-join-clause", "break-derived-source-list", "explicit-cross-join"]
    );
    let fixed = &fix.edits[0].replacement;
    assert_eq!(
        fixed,
        "select '前置 FROM JOIN ,';\nselect '中文 FROM JOIN ,' as tag, a is distinct from b as differs\nfrom\n    (\n        select 1\n        from t\n        cross join u\n        left join v on u.tag = '内 JOIN , FROM'\n        cross join w\n        cross join z\n    ) as q,\n    r;"
    );
    assert!(crate::sql::check(fixed).is_empty(), "{fixed}");
    assert_eq!(crate::sql::format(fixed).expect("second fix"), *fixed);
}

#[test]
fn condition_rule_ignores_nested_block_rebuilt_by_parent() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "select a\nfrom t\nwhere exists (\n    select 1\n    from u\n    where (\n        1 = 1\n        and a = 1\n        and b = 2\n        and c = 3\n        and d = 4\n    )\n );";
    let findings = crate::sql::check(sql);
    assert_eq!(findings.iter().filter_map(|finding| finding.code.as_deref()).collect::<Vec<_>>(), ["align-subquery-body"]);
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("align subquery closer");
    assert_eq!(fix.codes, ["align-subquery-body"]);
    assert_eq!(fix.edits[0].replacement, sql.replace("\n );", "\n);"));
}

#[test]
fn projection_and_join_rules_ignore_nested_layout_rebuilt_by_parent() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "select a\nfrom t\nwhere exists (\n    select\n        a,\n        b,\n        c,\n        d\n    from t\n    join u on t.id = u.id\n );";
    let findings = crate::sql::check(sql);
    assert_eq!(findings.iter().filter_map(|finding| finding.code.as_deref()).collect::<Vec<_>>(), ["align-subquery-body"]);
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("align subquery closer");
    assert_eq!(fix.codes, ["align-subquery-body"]);
    assert_eq!(fix.edits[0].replacement, sql.replace("\n );", "\n);"));
}

#[test]
fn token_rule_does_not_label_invalid_sql() {
    use oh_my_lint_lib_core::model::Rule;

    let valid = "select a\nfrom t\nwhere a=1 and b=2;";
    let invalid = "SELECT a, b, c, d FROM t WHERE a = 1 AND b = ;";
    let sql = format!("{valid}\n{invalid}");
    let findings = crate::sql::check(&sql);
    assert!(!findings.is_empty());
    assert!(
        findings
            .iter()
            .all(|finding| finding.code.as_deref() == Some("space-binary-operators") && finding.span.end <= valid.len()),
        "{findings:?}"
    );
    let fix = crate::sql::SqlRule::default().fix(&block(&sql)).expect("fix token spacing");
    assert_eq!(fix.codes, ["space-binary-operators"]);
    assert_eq!(fix.edits[0].replacement, format!("select a\nfrom t\nwhere a = 1 and b = 2;\n{invalid}"));
}

#[test]
fn correctly_broken_conflict_clause_is_not_attributed_to_a_transient_edit() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "insert into t (id, value)\nvalues\n(1, 2),\n(3, 4)\non conflict (id) do update set value = excluded.value, id = excluded.id;";
    let rule = crate::sql::SqlRule::default();
    let fix = rule.fix(&block(sql)).expect("split conflict assignments");
    assert_eq!(fix.codes, ["layout-on-conflict-update-set"]);
    assert_eq!(
        fix.edits[0].replacement,
        sql.replace("set value = excluded.value, id = excluded.id", "set\n    value = excluded.value,\n    id = excluded.id",)
    );
    let findings = crate::sql::check(sql);
    let set = sql.find("set value").expect("conflict SET");
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].code.as_deref(), Some("layout-on-conflict-update-set"));
    assert_eq!(findings[0].span, oh_my_lint_lib_core::span::Span::new(set, set + 3));
}

#[test]
fn aligned_index_not_re_attributed_when_another_statement_changes() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "create table t (a int);\ncreate index i         on t (a);\ncreate index long_name on t (a);\nSELECT 1;";
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("lowercase SELECT");
    assert_eq!(fix.codes, ["lowercase-words"]);
    assert_eq!(fix.edits[0].replacement, sql.replace("SELECT", "select"));
}

#[test]
fn rebuilt_values_source_is_not_attributed_when_another_clause_changes() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "update t\nset value = s.value\nfrom (\n    values\n    (1, 2),\n    (3, 4)\n) as s (id, value)\nwhere t.id=s.id and t.enabled;";
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("space equality");
    assert_eq!(fix.codes, ["space-binary-operators"]);
    assert_eq!(fix.edits[0].replacement, sql.replace("t.id=s.id", "t.id = s.id"));
    let findings = crate::sql::check(sql);
    assert!(findings.iter().all(|finding| finding.code.as_deref() == Some("space-binary-operators")), "{findings:?}");
}

#[test]
fn rebuilt_dml_source_keeps_nested_query_attribution_relative_to_its_margin() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "update t\nset value = s.value\nfrom (\n    with\n    a as (select 1),\n    b as (select 2)\n    select id\n    from a\n    union all\n    select id from b\n) as s\nwhere t.id = s.id and t.enabled;";
    let rule = crate::sql::SqlRule::default();
    let operator = sql.replace("t.id = s.id", "t.id=s.id");
    let fix = rule.fix(&block(&operator)).expect("space equality");
    assert_eq!(fix.edits[0].replacement, sql);
    assert_eq!(fix.codes, ["space-binary-operators"]);

    let branch = sql.replace("union all\n    select", "union all select");
    let fix = rule.fix(&block(&branch)).expect("break the set branch");
    assert_eq!(fix.edits[0].replacement, sql);
    assert_eq!(fix.codes, ["break-set-branch"]);
    let findings = crate::sql::check(&branch);
    let select = branch.find("select id from b").expect("last branch SELECT");
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].code.as_deref(), Some("break-set-branch"));
    assert_eq!(findings[0].span, oh_my_lint_lib_core::span::Span::new(select, select + "select".len()));
}

#[test]
fn dml_header_edits_anchor_to_the_original_statement() {
    use oh_my_lint_lib_core::model::Rule;

    let sql = "update  t set a = 1;\ndelete  from t;\ndelete from  t;\nwith\nx as (select 1) delete from t;";
    let expected = "update t set a = 1;\ndelete from t;\ndelete from t;\nwith x as (select 1) delete from t;";
    let fix = crate::sql::SqlRule::default().fix(&block(sql)).expect("format DML headers");
    assert_eq!(fix.edits[0].replacement, expected);
    assert_eq!(fix.codes, ["inline-delete-cte-prefix", "inline-dml-target"]);
    let findings = crate::sql::check(sql);
    let codes: Vec<_> = findings.iter().map(|finding| (finding.code.as_deref(), &sql[finding.span.start..finding.span.end])).collect();
    assert_eq!(
        codes,
        [
            (Some("inline-dml-target"), "update"),
            (Some("inline-dml-target"), "delete"),
            (Some("inline-dml-target"), "delete"),
            (Some("inline-delete-cte-prefix"), "with"),
        ]
    );
    assert!(crate::sql::check(expected).is_empty());
}
