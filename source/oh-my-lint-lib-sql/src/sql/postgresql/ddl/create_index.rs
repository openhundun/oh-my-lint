//! PostgreSQL `CREATE INDEX` 版式（D6）。

use crate::sql::lexer::Token;
use crate::sql::parse::Dialect;
use crate::sql::rules::Changes;
use oh_my_lint_lib_core::span::Span;

use super::{DdlStatement, KeywordParens};

#[oh_my_lint_macro::clause_rules(applies_to = "CREATE INDEX statements")]
pub(crate) enum CreateIndexRule {
    #[rule(
        code = "inline-create-index",
        description = "Keep CREATE INDEX on one line",
        trigger = "A CREATE INDEX statement is split across lines or has noncanonical inline spacing.",
        layout = "Keep the index definition, options, and predicate on one line, with a space before structural parentheses.",
        rationale = "A compact definition makes related indexes easy to scan together.",
        before = "create index orders_customer_idx\n    on orders (customer_id);",
        after = "create index orders_customer_idx on orders (customer_id);"
    )]
    Inline,
}

impl CreateIndexRule {
    /// 渲染 `CREATE INDEX`；不是索引语句或无法渲染时返回 `None`。
    pub(crate) fn layout_traced(sql: &str, _dialect: Dialect, changes: &mut Changes) -> Option<String> {
        let statement = DdlStatement::parse(sql)?;
        let flat = DdlStatement::significant(statement.text());
        let index = Self::index_span(&flat)?;
        let mut local = Changes::new(changes.enabled());
        // D6：整条语句压成一行，关键字括号与访问方法括号补空格。
        let output = KeywordParens::space_parens(&KeywordParens::inline(statement.text()));
        if local.enabled() && statement.text() != output {
            local.record(index, Self::Inline.doc());
        }
        statement.finish(output, local, changes)
    }

    /// `create [unique|fulltext|spatial] index` 中 `index` 的位置。
    fn index_span(flat: &[Token]) -> Option<Span> {
        if !DdlStatement::is_word(flat.first(), "create") {
            return None;
        }
        let mut index = 1;
        if DdlStatement::is_word(flat.get(index), "unique") || DdlStatement::is_word(flat.get(index), "fulltext") || DdlStatement::is_word(flat.get(index), "spatial") {
            index += 1;
        }
        let token = flat.get(index).filter(|token| DdlStatement::is_word(Some(token), "index"))?;
        Some(DdlStatement::span(token))
    }
}

#[cfg(test)]
fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    CreateIndexRule::layout_traced(sql, dialect, &mut Changes::new(false))
}

#[cfg(test)]
mod tests {
    use crate::sql::parse::Dialect;

    fn layout(sql: &str) -> String {
        super::layout(sql, Dialect::Postgres).expect("layout")
    }

    fn assert_idempotent(output: &str) {
        assert_eq!(super::layout(output, Dialect::Postgres).as_deref(), Some(output));
    }

    #[test]
    fn create_index_is_one_line() {
        let sql = "create unique index title_idx\n    on films using btree (title, code)\n    include (director, rating)\n    with (fillfactor=70)\n    where title != ''";
        let expected = "create unique index title_idx on films using btree (title, code) include (director, rating) with (fillfactor=70) where title != ''";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn create_index_hugs_expression_parens() {
        let sql = "create index idx_expr on t using btree ((col::my_type(10)))";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }

    #[test]
    fn create_index_adds_access_method_space() {
        let sql = "create index pointloc on points using gist(box(location, location))";
        assert_eq!(layout(sql), "create index pointloc on points using gist (box(location, location))");
    }

    #[test]
    fn create_index_keeps_tablespace_inline() {
        let sql = "create index code_idx on films (code) tablespace indexspace";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }
}
