//! `EXPLAIN`：头部选项一行，被执行语句按 DQL/DML 渲染。

use sqlparser::ast::{SetExpr, Spanned as _, Statement};

use super::delete::DeleteStatementStrategy;
use super::{collapse, leading_gap};
use crate::sql::lexer;
use crate::sql::parse::Dialect;
use crate::sql::rules::Changes;
use crate::sql::token;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(applies_to = "EXPLAIN headers and options")]
pub(crate) enum ExplainEdit {
    #[rule(
        code = "break-explain-statement",
        description = "Start the explained statement on a new line",
        trigger = "The EXPLAIN header and explained statement are not separated by a single newline.",
        layout = "Start the explained statement at column one on the line after the header.",
        rationale = "The line break separates planning options from the statement they apply to.",
        before = "explain (analyze true) select 1;",
        after = "explain (analyze true)\nselect 1;"
    )]
    Statement,
    #[rule(
        code = "normalize-explain-options",
        description = "Keep the EXPLAIN header and its options on one line",
        trigger = "The header spans several lines, its whitespace differs, or a Boolean option uses ON, OFF, 1, or 0.",
        layout = "Separate options by a comma and a space. Write Boolean values as true or false; leave bare options and other values unchanged.",
        rationale = "A one-line header keeps the option list separate from the explained statement.",
        before = "explain (analyze on, verbose off, format json)\nselect 1;",
        after = "explain (analyze true, verbose false, format json)\nselect 1;"
    )]
    Options,
}

/// `EXPLAIN` 里只接受布尔值的选项；其余选项原样保留。
const BOOLEAN_OPTIONS: [&str; 11] = ["analyze", "analyse", "verbose", "costs", "settings", "buffers", "wal", "timing", "summary", "generic_plan", "memory"];

impl ExplainEdit {
    pub(super) fn layout(text: &str, statement: &Statement, dialect: Dialect, changes: &mut Changes) -> Option<String> {
        let start = lexer::LineIndex::new(text).span(text, statement.span())?.start;
        let original_header = &text[..start];
        let header = Self::header(original_header)?;
        let query_slice = &text[start..];
        let query_text = query_slice.trim();
        let query_start = start + query_slice.len() - query_slice.trim_start().len();
        if query_text.is_empty() {
            return None;
        }
        let normalized = token::normalize(query_text);
        let mut nested = Changes::new(changes.enabled());
        let rendered = match statement {
            Statement::Query(query) => match query.body.as_ref() {
                SetExpr::Delete(Statement::Delete(delete)) => DeleteStatementStrategy::layout(&normalized, delete, &mut nested),
                _ if Self::starts_with_word(query_text, "select") || Self::starts_with_word(query_text, "with") => crate::sql::fix::format_with_trace(&normalized, dialect, &mut nested).ok(),
                _ => None,
            },
            Statement::Delete(delete) => DeleteStatementStrategy::layout(&normalized, delete, &mut nested),
            _ => None,
        };
        let rendered = if let Some(rendered) = rendered {
            nested.remap(&normalized, query_text);
            changes.extend(nested, query_start);
            rendered
        } else {
            normalized
        };
        if changes.enabled() {
            let anchor = Span::new(0, "explain".len());
            if original_header.trim_end() != header {
                changes.record(anchor, ExplainEdit::Options.doc());
            }
            if leading_gap(text, query_start) != "\n" {
                changes.record(anchor, ExplainEdit::Statement.doc());
            }
        }
        Some(format!("{header}\n{rendered}"))
    }

    /// `explain` 头一行：选项以 `, ` 连接，布尔值统一 `true`/`false`。
    fn header(header: &str) -> Option<String> {
        let collapsed = collapse(header);
        if !collapsed.starts_with("explain") {
            return None;
        }
        let collapsed = if let Some(rest) = collapsed.strip_prefix("explain(") {
            format!("explain ({rest}")
        } else {
            collapsed
        };
        let Some(open) = collapsed.find('(') else {
            return Some(collapsed);
        };
        if !collapsed.ends_with(')') {
            return Some(collapsed);
        }
        let inner = &collapsed[open + 1..collapsed.len() - 1];
        let options = crate::sql::splitter::split_elements("select", inner);
        if options.is_empty() {
            return Some(collapsed);
        }
        let rendered: Vec<String> = options.iter().map(|option| Self::canonical_option(&option.text)).collect();
        Some(format!("{} ({})", collapsed[..open].trim_end(), rendered.join(", ")))
    }

    fn canonical_option(option: &str) -> String {
        let collapsed = collapse(option);
        let Some(index) = collapsed.find(|character: char| character.is_whitespace()) else {
            return collapsed;
        };
        let (name, rest) = collapsed.split_at(index);
        let value = rest.trim();
        if !BOOLEAN_OPTIONS.iter().any(|candidate| candidate.eq_ignore_ascii_case(name)) {
            return collapsed;
        }
        let normalized = match value.to_ascii_lowercase().as_str() {
            "on" | "true" | "1" => "true",
            "off" | "false" | "0" => "false",
            _ => return collapsed,
        };
        format!("{name} {normalized}")
    }

    fn starts_with_word(text: &str, word: &str) -> bool {
        let Some(rest) = text.trim_start().strip_prefix(word) else {
            return false;
        };
        rest.chars().next().is_none_or(|character| !(character.is_alphanumeric() || character == '_' || character == '$'))
    }
}

#[cfg(test)]
mod tests {
    use super::super::render;

    #[test]
    fn keeps_values_keyword_with_the_explained_query() {
        let source = "explain values (1);";
        let expected = "explain\nvalues (1);";
        let findings = crate::sql::check(source);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].code.as_deref(), Some("break-explain-statement"));
        assert_eq!(&source[findings[0].span.start..findings[0].span.end], "explain");
        assert_eq!(crate::sql::format(source).unwrap(), expected);
        assert!(crate::sql::check(expected).is_empty());
        assert_eq!(crate::sql::format(expected).unwrap(), expected);
    }

    #[test]
    fn splits_explain_header_and_formats_query() {
        assert_eq!(
            render("explain (analyze true, format json) select a, b, c, d from t"),
            "explain (analyze true, format json)\n\
             select\n\
             \u{20}   a,\n\
             \u{20}   b,\n\
             \u{20}   c,\n\
             \u{20}   d\n\
             from t"
        );
    }

    #[test]
    fn normalizes_boolean_option_values() {
        assert_eq!(
            render("explain (analyze on, verbose off, costs 1, generic_plan 0, format xml) select 1"),
            "explain (analyze true, verbose false, costs true, generic_plan false, format xml)\nselect 1"
        );
    }

    #[test]
    fn keeps_bare_options_and_enums() {
        assert_eq!(render("explain (analyze, serialize binary, memory) select 1"), "explain (analyze, serialize binary, memory)\nselect 1");
    }

    #[test]
    fn explains_delete_with_delete_layout() {
        assert_eq!(
            render("explain (analyze true) delete from t where a = 1 and b = 2"),
            "explain (analyze true)\ndelete from t\nwhere a = 1 and b = 2"
        );
    }

    #[test]
    fn explains_with_delete() {
        assert_eq!(
            render("explain with test as (select foo from bar) delete from films"),
            "explain\nwith test as (select foo from bar) delete from films"
        );
    }

    #[test]
    fn formats_with_query_after_explain() {
        assert_eq!(
            render("explain (analyze true) with x as (select a from t) select a from x"),
            "explain (analyze true)\n\
             with x as (select a from t)\n\
             select a\n\
             from x"
        );
    }
}
