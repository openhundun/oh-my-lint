//! MySQL 方言入口：MySQL 专属归一化、语句版式分发与文件层策略。

mod group_concat;
mod layout;

use crate::sql::lexer::{Kind, Token};
use crate::sql::parse::{Dialect, StatementKind};
use crate::sql::postgresql::dql::clause_decision::ClauseChanges;
use crate::sql::postgresql::{ddl, dml, dql};
use crate::sql::rules::Changes;

const LOWERCASE_WORDS: &[&str] = &[
    "add",
    "all",
    "alter",
    "and",
    "as",
    "asc",
    "auto_increment",
    "between",
    "by",
    "case",
    "cast",
    "check",
    "collate",
    "column",
    "commit",
    "constraint",
    "convert",
    "create",
    "cross",
    "current_date",
    "current_time",
    "current_timestamp",
    "database",
    "default",
    "delete",
    "desc",
    "distinct",
    "distinctrow",
    "div",
    "drop",
    "else",
    "end",
    "except",
    "exists",
    "explain",
    "false",
    "for",
    "foreign",
    "from",
    "full",
    "fulltext",
    "group",
    "having",
    "high_priority",
    "if",
    "ignore",
    "in",
    "index",
    "inner",
    "insert",
    "intersect",
    "interval",
    "into",
    "is",
    "join",
    "key",
    "lateral",
    "left",
    "like",
    "limit",
    "natural",
    "not",
    "null",
    "offset",
    "on",
    "or",
    "order",
    "outer",
    "over",
    "partition",
    "primary",
    "recursive",
    "references",
    "regexp",
    "replace",
    "rlike",
    "rollback",
    "rollup",
    "schema",
    "select",
    "separator",
    "set",
    "signed",
    "spatial",
    "sql_big_result",
    "sql_buffer_result",
    "sql_cache",
    "sql_calc_found_rows",
    "sql_no_cache",
    "sql_small_result",
    "straight_join",
    "table",
    "then",
    "to",
    "transaction",
    "true",
    "union",
    "unique",
    "unsigned",
    "update",
    "use",
    "using",
    "values",
    "when",
    "where",
    "window",
    "with",
    "xor",
    "zerofill",
];

const TYPE_WORDS: &[&str] = &[
    "bigint",
    "binary",
    "bit",
    "blob",
    "bool",
    "boolean",
    "char",
    "character",
    "date",
    "datetime",
    "decimal",
    "double",
    "enum",
    "float",
    "int",
    "int2",
    "int4",
    "int8",
    "integer",
    "json",
    "longblob",
    "longtext",
    "mediumblob",
    "mediumint",
    "mediumtext",
    "numeric",
    "precision",
    "real",
    "smallint",
    "text",
    "time",
    "timestamp",
    "tinyblob",
    "tinyint",
    "tinytext",
    "varbinary",
    "varchar",
    "varying",
    "year",
    "zone",
];

/// MySQL 标识符可能区分大小写，只将明确的 SQL 关键字和 `@` 变量转为小写。
pub(crate) fn lowercase_word(text: &str) -> bool {
    if text.starts_with('@') {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    LOWERCASE_WORDS.contains(&lower.as_str())
}

pub(crate) fn is_type_word(word: &str) -> bool {
    TYPE_WORDS.iter().any(|candidate| word.eq_ignore_ascii_case(candidate))
}

/// MySQL 词法归一化：共用 token 规则后收敛 `GROUP_CONCAT` 的多行参数。
pub(crate) fn normalize(sql: &str) -> String {
    let normalized = crate::sql::token::normalize(sql);
    let normalized = group_concat::collapse(&normalized);
    layout::normalize(&normalized)
}

/// MySQL 查询版式：重算共享查询布局，并在每轮后回到 MySQL 归一化。
pub(crate) fn format_query(statement: &str, clauses: &mut ClauseChanges, track_rules: bool) -> String {
    let mut current = normalize(statement);
    for _ in 0..4 {
        let Ok((formatted, pass)) = dql::fix::format_with_changes(&current, Dialect::Mysql, track_rules) else {
            break;
        };
        let next = normalize(&formatted);
        if next != current {
            clauses.extend(pass, &current, statement);
        }
        if next == current {
            break;
        }
        current = next;
    }
    current
}

/// MySQL DML/DDL 版式入口；查询与 token-only 由调用方处理。
pub(crate) fn layout_traced(kind: StatementKind, sql: &str, changes: &mut Changes) -> Option<String> {
    match kind {
        StatementKind::Delete | StatementKind::Explain | StatementKind::Update | StatementKind::Insert => dml::layout_traced(sql, Dialect::Mysql, changes),
        StatementKind::CreateTable => ddl::create_table::layout_traced(sql, Dialect::Mysql, changes).or_else(|| ddl::create_table_as::CtasBodyStrategy::layout_traced(sql, Dialect::Mysql, changes)),
        StatementKind::CreateIndex => ddl::create_index::CreateIndexRule::layout_traced(sql, Dialect::Mysql, changes),
        StatementKind::AlterTable => ddl::alter_table::AlterActionStrategy::layout_traced(sql, Dialect::Mysql, changes),
        StatementKind::Query | StatementKind::Other => None,
    }
}

/// MySQL 不执行 PostgreSQL 的同表 DDL 重排；保持原始语句顺序。
pub(crate) fn group_ddl_traced(text: &str) -> String {
    text.to_owned()
}

pub(super) fn collapse_tokens(tokens: &[Token<'_>]) -> String {
    let mut output = String::new();
    let mut pending_space = false;
    for token in tokens {
        if token.kind == Kind::Whitespace {
            if !output.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            output.push(' ');
            pending_space = false;
        }
        output.push_str(token.text);
    }
    output
}
