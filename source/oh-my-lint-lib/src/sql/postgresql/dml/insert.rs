//! `INSERT ... SELECT` 与 `INSERT ... VALUES` 的 DML 骨架；values 由 DQL values 模块收尾。

use super::cte::format_cte_prefix;
use super::on_conflict::OnConflictRule;
use super::{Word, collapse, leading_gap};
use crate::sql::lexer::{self, Kind};
use crate::sql::parse::{self, Dialect};
use crate::sql::rules::Changes;
use crate::sql::token;

#[oh_my_lint_macros::clause_rules(applies_to = "INSERT with a SELECT or WITH data source")]
pub(crate) enum InsertEdit {
    #[rule(
        code = "break-insert-query",
        description = "Start the source query of INSERT on the line after its header",
        trigger = "An INSERT source begins with SELECT or WITH and is not separated from the INSERT header by a single newline.",
        layout = "Start the source query at column one on its own line. Format the query itself independently.",
        rationale = "The line break separates the destination table and columns from the source of their values.",
        before = "insert into t (a) select a from s;",
        after = "insert into t (a)\nselect a from s;"
    )]
    Query,
    #[rule(
        code = "inline-insert-query-header",
        description = "Keep an INSERT query's destination header on one line",
        trigger = "The destination header before a SELECT or WITH query contains redundant whitespace or line breaks.",
        layout = "Keep the destination table and column list on a single line.",
        rationale = "The destination stays separate from the query being inserted.",
        before = "insert into t (a,\n    b)\nselect a, b from s;",
        after = "insert into t (a, b)\nselect a, b from s;"
    )]
    Header,
}

impl InsertEdit {
    /// `INSERT ... SELECT`：保留 insert 头，把查询体交给 DQL 版式。
    pub(super) fn layout(text: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
        let words = Word::top_level(text);
        let insert = words.iter().find(|word| word.text == "insert")?;
        let select = words
            .iter()
            .enumerate()
            .skip_while(|(_, word)| word.start <= insert.start)
            .find(|(_, word)| word.text == "select" || word.text == "with")
            .map(|(index, _)| index)?;
        let select = &words[select];
        let original_header = &text[insert.start..select.start];
        let header = collapse(original_header);
        let query = &text[select.start..];
        if query.trim().is_empty() {
            return None;
        }
        let query_words = Word::top_level(query);
        let conflict = query_words
            .iter()
            .enumerate()
            .find(|(index, word)| word.text == "on" && query_words.get(index + 1).is_some_and(|next| next.text == "conflict"))
            .map(|(index, _)| index);
        let (query, suffix) = conflict.map_or((query, ""), |index| {
            let start = query_words[index].start;
            (&query[..start], &query[start..])
        });
        let flat = Self::flatten_query(query)?;
        let mut nested = Changes::new(changes.enabled());
        let formatted = crate::sql::fix::format_with_trace(&flat, dialect, &mut nested).ok()?;
        nested.remap(&flat, query);
        crate::sql::fix::confirm_trace(&mut nested, query, &formatted, dialect);
        changes.extend(nested, select.start);
        if changes.enabled() {
            if original_header.trim_end() != header {
                changes.record(insert.span(), InsertEdit::Header.doc());
            }
            if leading_gap(text, select.start) != "\n" {
                changes.record(select.span(), InsertEdit::Query.doc());
            }
            if let Some(index) = conflict
                && leading_gap(query, query.len()) != "\n"
            {
                changes.record(query_words[index].span().shift(select.start), OnConflictRule::ClauseLine.doc());
            }
        }
        let mut output = if insert.start > 0 {
            let mut cte = format_cte_prefix(&text[..insert.start], insert.span(), dialect, changes)?;
            cte.push('\n');
            cte
        } else {
            String::with_capacity(text.len())
        };
        output.push_str(&header);
        output.push('\n');
        output.push_str(&formatted);
        if !suffix.is_empty() {
            output.push('\n');
            output.push_str(suffix.trim());
        }
        parse::parse(&output, dialect).ok()?;
        Some(output)
    }

    /// 压掉查询里的换行，让 DQL 版式从元素列表重新渲染；字符串与注释原样。
    fn flatten_query(query: &str) -> Option<String> {
        if lexer::has_comment(query) {
            return None;
        }
        let mut flat = String::with_capacity(query.len());
        for token in lexer::tokens(query) {
            if token.kind == Kind::Whitespace {
                if !flat.ends_with(' ') {
                    flat.push(' ');
                }
            } else {
                flat.push_str(token.text);
            }
        }
        let flat = flat.trim();
        (!flat.is_empty()).then(|| token::normalize(flat))
    }
}

#[cfg(test)]
mod tests {
    use super::super::render;

    #[test]
    fn breaks_insert_select_where_before_on_conflict() {
        assert_eq!(
            render("insert into t (a, b) select a, b from s where 1 = 1 and a = 1 and b = 2 and c = 3 and d = 4 on conflict (a) do nothing"),
            "insert into t (a, b)\n\
             select a, b\n\
             from s\n\
             where (\n\
             \u{20}   1 = 1\n\
             \u{20}   and a = 1\n\
             \u{20}   and b = 2\n\
             \u{20}   and c = 3\n\
             \u{20}   and d = 4\n\
             )\n\
             on conflict (a) do nothing"
        );
    }

    #[test]
    fn formats_insert_select_query() {
        assert_eq!(
            render("insert into t (a, b, c, d) select a, b, c, d from s"),
            "insert into t (a, b, c, d)\n\
             select\n\
             \u{20}   a,\n\
             \u{20}   b,\n\
             \u{20}   c,\n\
             \u{20}   d\n\
             from s"
        );
    }
}
