//! AST 结构映射：把 sqlparser 的 1-based 行列位置换成字节区间。
//!
//! sqlparser 的 `Location` 以字符计数，`Span` 的 end 是排他位置；这里一次性建行索引。

use std::ops::ControlFlow;

use sqlparser::ast::{Query, Spanned as _, TableAlias, TableFactor, Visit, Visitor};

use crate::sql::parse::Dialect;
use oh_my_lint_lib_core::span::Span;

/// 一段 SQL 的结构：全部 `Query` 节点（文档序）。
///
/// `Query::span()` 提供查询正文的结构锚点，外层括号属于调用方的语法。
/// 布局使用词法边界补齐正文，避免依赖 AST span 覆盖所有 token 和空白。
pub struct Structure {
    pub queries: Vec<Span>,
    dialect: Dialect,
}

/// 解析并映射；解析失败返回 `None`，调用方回退到文本扫描。
pub fn structure(sql: &str, dialect: Dialect) -> Option<Structure> {
    let statements = crate::sql::parse::parse(sql, dialect).ok()?;
    let index = crate::sql::lexer::LineIndex::new(sql);
    let mut collector = QueryCollector { sql, index: &index, spans: Vec::new() };
    for statement in &statements {
        let _ = statement.visit(&mut collector);
    }
    let mut queries = collector.spans;
    queries.sort();
    queries.dedup();
    Some(Structure { queries, dialect })
}

/// 语句中表源的裸别名（没有显式 `AS`）起始字节位置，按文档序去重。
///
/// 解析失败返回 `None`，调用方据此不产生任何表别名编辑。
pub fn bare_table_alias_starts(sql: &str, dialect: Dialect) -> Option<Vec<usize>> {
    let statements = crate::sql::parse::parse(sql, dialect).ok()?;
    let index = crate::sql::lexer::LineIndex::new(sql);
    let mut collector = AliasCollector { sql, index: &index, starts: Vec::new() };
    for statement in &statements {
        let _ = statement.visit(&mut collector);
    }
    let mut starts = collector.starts;
    starts.sort_unstable();
    starts.dedup();
    Some(starts)
}

/// 表源的别名；没有别名的表源返回 `None`。
fn table_alias(factor: &TableFactor) -> Option<&TableAlias> {
    match factor {
        TableFactor::Table { alias, .. }
        | TableFactor::Derived { alias, .. }
        | TableFactor::TableFunction { alias, .. }
        | TableFactor::Function { alias, .. }
        | TableFactor::UNNEST { alias, .. }
        | TableFactor::JsonTable { alias, .. }
        | TableFactor::OpenJsonTable { alias, .. }
        | TableFactor::NestedJoin { alias, .. }
        | TableFactor::Pivot { alias, .. }
        | TableFactor::Unpivot { alias, .. }
        | TableFactor::MatchRecognize { alias, .. }
        | TableFactor::XmlTable { alias, .. }
        | TableFactor::SemanticView { alias, .. } => alias.as_ref(),
        _ => None,
    }
}

struct AliasCollector<'a> {
    sql: &'a str,
    index: &'a crate::sql::lexer::LineIndex,
    starts: Vec<usize>,
}

impl Visitor for AliasCollector<'_> {
    type Break = ();

    fn pre_visit_table_factor(&mut self, factor: &TableFactor) -> ControlFlow<()> {
        if let Some(alias) = table_alias(factor)
            && !alias.explicit
            && let Some(span) = self.index.span(self.sql, alias.name.span)
        {
            self.starts.push(span.start);
        }
        ControlFlow::Continue(())
    }
}

impl Structure {
    /// 语句的块列表（相对语句起点）：根块 + 嵌套查询。
    ///
    /// 根查询必须从语句起点开始，否则返回 `None`，由调用方回退到文本扫描。
    pub fn blocks(&self, statement: Span, statement_text: &str) -> Option<Vec<Span>> {
        let mut queries: Vec<Span> = self.queries.iter().filter(|query| statement.start <= query.start && query.end <= statement.end).copied().collect();
        queries.sort();
        let root = *queries.first()?;
        if root.start != statement.start {
            return None;
        }
        let lexical = crate::sql::lexer::with_dialect(self.dialect, || crate::sql::splitter::all_statements(statement_text));
        let mut blocks: Vec<Span> = queries
            .into_iter()
            .filter(|query| query.start > root.start)
            .map(|query| {
                let start = query.start - statement.start;
                let end = lexical
                    .iter()
                    .find(|block| block.start == start)
                    .map_or_else(|| trailing_paren(statement_text, query.end - statement.start), |block| block.end);
                Span::new(start, end)
            })
            .collect();
        blocks.push(Span::new(0, statement_text.len()));
        blocks.sort();
        blocks.dedup();
        Some(blocks)
    }
}

/// 查询正文之后若只剩空白再遇 `)`，把区间扩到 `)` 之前，和文本扫描器的块边界一致。
fn trailing_paren(text: &str, end: usize) -> usize {
    let bytes = text.as_bytes();
    let mut index = end;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    if index < bytes.len() && bytes[index] == b')' { index } else { end }
}

struct QueryCollector<'a> {
    sql: &'a str,
    index: &'a crate::sql::lexer::LineIndex,
    spans: Vec<Span>,
}

impl Visitor for QueryCollector<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if let Some(span) = self.index.span(self.sql, query.span()) {
            self.spans.push(span);
        }
        ControlFlow::Continue(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure_of(sql: &str) -> Structure {
        structure(sql, Dialect::Postgres).expect("structure")
    }

    #[test]
    fn maps_statement_and_nested_queries() {
        let sql = "with c as (select a from t) select * from c where x in (select y from u)";
        let structure = structure_of(sql);
        assert_eq!(structure.queries.len(), 3);
        let texts: Vec<&str> = structure.queries.iter().map(|span| &sql[span.start..span.end]).collect();
        assert!(texts.iter().any(|text| text.starts_with("with c as")));
        assert!(texts.iter().any(|text| text.starts_with("select a")));
        assert!(texts.iter().any(|text| text.starts_with("select y")));
    }

    #[test]
    fn maps_multibyte_text() {
        let sql = "select '中文' from t";
        let structure = structure_of(sql);
        assert_eq!(structure.queries.len(), 1);
        assert_eq!(&sql[structure.queries[0].start..structure.queries[0].end], sql);
    }

    #[test]
    fn blocks_are_relative_to_statement() {
        let sql = "select a from (select b from t) x";
        let structure = structure_of(sql);
        let statement = crate::sql::splitter::statements(sql)[0];
        let blocks = structure.blocks(statement, &sql[statement.start..statement.end]).expect("blocks");
        assert_eq!(blocks.len(), 2);
        assert_eq!(&sql[statement.start + blocks[1].start..statement.start + blocks[1].end], "select b from t");
    }

    #[test]
    fn ddl_has_no_query_blocks() {
        let sql = "create table t (a int)";
        let structure = structure_of(sql);
        assert!(structure.queries.is_empty());
        assert!(structure.blocks(Span::new(0, sql.len()), sql).is_none());
    }
}
