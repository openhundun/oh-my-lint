//! `WITH` 前缀：先单独排版 CTE 部分，再拼回 DML 主语句。

use crate::sql::parse::{self, Dialect};
use crate::sql::postgresql::dql::with::WithStrategy;
use crate::sql::rules::Changes;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(applies_to = "WITH before INSERT, UPDATE, or DELETE")]
pub(crate) enum DmlCteEdit {
    #[rule(
        code = "break-main-dml-after-cte",
        description = "Start the main DML statement on a new line after its CTEs",
        trigger = "A separately rendered WITH prefix and its main INSERT, UPDATE, or DELETE are not separated by a single newline.",
        layout = "Start the main statement at column one on the line after the WITH definitions.",
        rationale = "The line break separates the mutation from the named queries it uses.",
        before = "with x as (select 1) update t\nset a = 1;",
        after = "with x as (select 1)\nupdate t\nset a = 1;"
    )]
    MainStatement,
}

/// `with` 框架单独排版后拼回 DML：借用 `select 1` 让 DQL 只处理 CTE 部分。
///
/// DQL 无法稳定渲染的 CTE（例如递归 `values` 体）保留原正文，
/// 但至少把 `with` 与它引领的 CTE 定义分到两行。
pub(super) fn format_cte_prefix(prefix: &str, statement: Span, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    let body = prefix.trim_end();
    let synthetic = format!("{body}\nselect 1");
    let mut nested = Changes::new(changes.enabled());
    let formatted = crate::sql::fix::format_with_trace(&synthetic, dialect, &mut nested).ok();
    let output = if let Some(cte) = formatted.as_deref().and_then(|text| text.trim_end().rsplit_once("\nselect 1")).map(|(cte, _)| cte.trim_end())
        && !cte.is_empty()
        && parse::parse(&format!("{cte}\nselect 1"), dialect).is_ok()
    {
        nested.retain(|span, _| span.end <= body.len());
        changes.extend(nested, 0);
        cte.to_owned()
    } else {
        let trimmed = prefix.trim();
        let rest = trimmed.strip_prefix("with").or_else(|| trimmed.strip_prefix("WITH"))?.trim_start();
        if rest.is_empty() {
            return None;
        }
        let rendered = format!("with\n{rest}");
        if changes.enabled() && body != rendered {
            let start = prefix.len() - prefix.trim_start().len();
            changes.record(Span::new(start, start + "with".len()), WithStrategy::Expanded.doc());
        }
        rendered
    };
    if changes.enabled() && &prefix[body.len()..] != "\n" {
        changes.record(statement, DmlCteEdit::MainStatement.doc());
    }
    Some(output)
}
