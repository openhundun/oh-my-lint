//! Layout for INSERT conflict clauses and their update actions.

use crate::sql::decision;
use crate::sql::lexer::{self, Kind, Token};
use crate::sql::parse::Dialect;
use crate::sql::rules::Changes;
use crate::sql::splitter;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(applies_to = "INSERT statements with ON CONFLICT")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OnConflictRule {
    #[rule(
        code = "break-on-conflict",
        description = "Start ON CONFLICT on its own line",
        trigger = "An INSERT has a top-level ON CONFLICT clause.",
        layout = "Start ON CONFLICT on a new line at the statement indentation.",
        rationale = "Separate the conflict action from the source rows or query.",
        before = "insert into accounts (id) values (1) on conflict (id) do nothing;",
        after = "insert into accounts (id) values (1)\non conflict (id) do nothing;"
    )]
    ClauseLine,
    #[rule(
        code = "layout-on-conflict-update-set",
        description = "Lay out ON CONFLICT update assignments",
        trigger = "An ON CONFLICT clause has a DO UPDATE SET action.",
        layout = "Keep SET beside DO UPDATE. Keep a single simple assignment beside SET; otherwise indent each assignment by four spaces. Return WHERE or RETURNING to the statement indentation.",
        rationale = "A single simple assignment stays inline like a simple UPDATE, while multiple or complex assignments need separate lines without obscuring the start of the action.",
        before = "insert into accounts (id, balance) values (1, 10)\non conflict (id) do update set\n    balance = excluded.balance;",
        after = "insert into accounts (id, balance) values (1, 10)\non conflict (id) do update set balance = excluded.balance;"
    )]
    UpdateSet,
}

#[cfg(test)]
pub(crate) fn format(text: &str, dialect: Dialect) -> String {
    OnConflictRule::format_traced(text, dialect, &mut Changes::new(false))
}

impl OnConflictRule {
    pub(crate) fn format_traced(text: &str, dialect: Dialect, changes: &mut Changes) -> String {
        let protected = splitter::statements(text)
            .into_iter()
            .filter(|span| crate::sql::parse::classify_one(&text[span.start..span.end], dialect).is_err())
            .collect::<Vec<Span>>();
        let spans = splitter::statements(text);
        let mut output = text.to_owned();
        for span in spans.iter().rev() {
            if protected.iter().any(|range| range.start <= span.start && span.start < range.end) {
                continue;
            }
            let statement = &text[span.start..span.end];
            let line_start = text[..span.start].rfind('\n').map_or(0, |offset| offset + 1);
            let prefix = &text[line_start..span.start];
            let indent = prefix[..prefix.len() - prefix.trim_start().len()].to_owned();
            let mut statement_changes = Changes::new(changes.enabled());
            let formatted = Self::format_statement(statement, &indent, &mut statement_changes);
            if formatted != statement {
                output.replace_range(span.start..span.end, &formatted);
                changes.extend(statement_changes, span.start);
            }
        }
        output
    }

    fn format_statement(text: &str, base_indent: &str, changes: &mut Changes) -> String {
        let tokens = lexer::tokens(text);
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut depth = 0usize;
        for (index, token) in tokens.iter().enumerate() {
            if token.kind == Kind::Punct {
                match token.text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if depth != 0 || !Self::word(token, "on") {
                continue;
            }
            let Some(next) = (index + 1..tokens.len()).find(|probe| !matches!(tokens[*probe].kind, Kind::Whitespace | Kind::Comment)) else {
                continue;
            };
            if !Self::word(&tokens[next], "conflict") || !Self::has_insert(&tokens, 0, index) {
                continue;
            }
            let mut start = token.start;
            while start > 0 && text.as_bytes()[start - 1].is_ascii_whitespace() {
                start -= 1;
            }
            let replacement = format!("\n{base_indent}");
            if text[start..token.start] != replacement {
                edits.push((start, token.start, replacement));
                changes.record(Span::new(token.start, Self::token_end(token)), OnConflictRule::ClauseLine.doc());
            }
        }
        let formatted = Self::apply(text, edits);
        let mut action_changes = Changes::new(changes.enabled());
        let output = Self::format_update_action(&formatted, base_indent, &mut action_changes);
        changes.extend_mapped(action_changes, &formatted, text);
        output
    }

    /// Keep SET beside DO UPDATE and indent the assignments beneath it.
    fn format_update_action(text: &str, base_indent: &str, changes: &mut Changes) -> String {
        let tokens = lexer::tokens(text);
        let mut depth = 0usize;
        let mut set = None;
        let mut update_end = None;
        for (index, token) in tokens.iter().enumerate() {
            if token.kind == Kind::Punct {
                match token.text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if depth != 0 || set.is_some() || !Self::word(token, "do") {
                continue;
            }
            let Some(update) = Self::next_word(&tokens, index + 1, "update") else {
                continue;
            };
            let Some(set_index) = Self::next_word(&tokens, update + 1, "set") else {
                continue;
            };
            update_end = Some(Self::token_end(&tokens[update]));
            set = Some(set_index);
        }
        let (Some(set), Some(update_end)) = (set, update_end) else {
            return text.to_owned();
        };
        let set_start = tokens[set].start;
        let set_end = Self::token_end(&tokens[set]);
        let mut depth = 0usize;
        let mut body_end = text.len();
        for token in tokens.iter().skip(set + 1) {
            if token.kind == Kind::Punct {
                match token.text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    ";" if depth == 0 => {
                        body_end = token.start;
                        break;
                    }
                    _ => {}
                }
            }
            if depth == 0 && (Self::word(token, "where") || Self::word(token, "returning")) {
                body_end = token.start;
                break;
            }
        }
        let assignments = splitter::split_elements("set", &text[set_end..body_end]);
        if assignments.is_empty() {
            return text.to_owned();
        }
        let mut edits = Vec::new();
        if text[update_end..set_start] != *" " {
            edits.push((update_end, set_start, " ".to_owned()));
        }
        let suffix = text.get(body_end..).map(str::trim_start).unwrap_or_default().to_ascii_lowercase();
        let first = suffix.split_whitespace().next().unwrap_or_default();
        let separator = if matches!(first, "where" | "returning") { format!("\n{base_indent}") } else { String::new() };
        let replacement = if assignments.len() == 1 && !decision::is_complex(&assignments[0].text, "select") {
            format!(" {}{separator}", super::collapse(&assignments[0].text))
        } else {
            let indent = format!("{base_indent}    ");
            let body = assignments
                .iter()
                .map(|assignment| format!("{indent}{}", super::collapse(&assignment.text)))
                .collect::<Vec<_>>()
                .join(",\n");
            format!("\n{body}{separator}")
        };
        if text[set_end..body_end] != replacement {
            edits.push((set_end, body_end, replacement));
        }
        if !edits.is_empty() {
            changes.record(Span::new(set_start, set_end), OnConflictRule::UpdateSet.doc());
        }
        Self::apply(text, edits)
    }

    fn next_word(tokens: &[Token<'_>], start: usize, expected: &str) -> Option<usize> {
        let mut depth = 0usize;
        for (index, token) in tokens.iter().enumerate().skip(start) {
            if token.kind == Kind::Punct {
                match token.text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if depth == 0 && Self::word(token, expected) {
                return Some(index);
            }
        }
        None
    }

    fn token_end(token: &Token<'_>) -> usize {
        token.start + token.text.len()
    }

    fn has_insert(tokens: &[Token<'_>], start: usize, end: usize) -> bool {
        let mut depth = 0usize;
        for token in tokens.iter().take(end).skip_while(|token| token.start < start) {
            if token.kind == Kind::Punct {
                match token.text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if depth == 0 && Self::word(token, "insert") {
                return true;
            }
        }
        false
    }

    fn word(token: &Token<'_>, expected: &str) -> bool {
        token.kind == Kind::Word && token.text.eq_ignore_ascii_case(expected)
    }

    fn apply(text: &str, mut edits: Vec<(usize, usize, String)>) -> String {
        if edits.is_empty() {
            return text.to_owned();
        }
        edits.sort_by_key(|(start, end, _)| (*start, *end));
        let mut output = text.to_owned();
        for (start, end, replacement) in edits.into_iter().rev() {
            output.replace_range(start..end, &replacement);
        }
        output
    }
}

#[cfg(test)]
mod tests {
    fn format(sql: &str) -> String {
        crate::sql::format(sql).expect("format")
    }

    #[test]
    fn stage_traces_conflict_line_and_update_set_independently() {
        use super::{Changes, Dialect, OnConflictRule};

        let source = "insert into accounts (id, balance) values (1, 10) on conflict (id) do update\nset balance = excluded.balance;";
        let expected = "insert into accounts (id, balance) values (1, 10)\non conflict (id) do update set balance = excluded.balance;";
        let mut changes = Changes::new(true);
        assert_eq!(OnConflictRule::format_traced(source, Dialect::Postgres, &mut changes), expected);
        let records = changes.into_entries().map(|change| (&source[change.span.start..change.span.end], change.doc.code)).collect::<Vec<_>>();
        assert_eq!(records, vec![("on", OnConflictRule::ClauseLine.code()), ("set", OnConflictRule::UpdateSet.code())]);

        let mut changes = Changes::new(true);
        assert_eq!(super::format(expected, Dialect::Postgres), expected);
        assert_eq!(OnConflictRule::format_traced(expected, Dialect::Postgres, &mut changes), expected);
        assert!(changes.is_empty());
    }

    #[test]
    fn keeps_do_update_set_on_the_conflict_line_and_indents_assignments() {
        let sql = "insert into t (a, b, c) values (1, 2, 3) on conflict (a) do update set b = excluded.b, c = excluded.c;";
        let expected = "insert into t (a, b, c) values (1, 2, 3)\non conflict (a) do update set\n    b = excluded.b,\n    c = excluded.c;";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn joins_do_update_set_when_split() {
        let sql = "insert into t (a, b) values (1, 2)\non conflict (a) do update\nset\n  b = excluded.b;";
        let expected = "insert into t (a, b) values (1, 2)\non conflict (a) do update set b = excluded.b;";
        assert_eq!(format(sql), expected);
    }

    #[test]
    fn keeps_where_after_do_update_assignments() {
        let sql = "insert into t (a, b) values (1, 2) on conflict (a) do update set b = excluded.b where t.a = 1;";
        let expected = "insert into t (a, b) values (1, 2)\non conflict (a) do update set b = excluded.b\nwhere t.a = 1;";
        assert_eq!(format(sql), expected);
    }

    #[test]
    fn inlines_single_simple_expression_do_update_assignment() {
        let sql = "insert into t (a, b) values (1, 2)\non conflict (a) do update set b = excluded.b || 'x' where t.a = 1;";
        let expected = "insert into t (a, b) values (1, 2)\non conflict (a) do update set b = excluded.b || 'x'\nwhere t.a = 1;";
        assert_eq!(format(sql), expected);
    }

    #[test]
    fn keeps_single_complex_do_update_assignment_on_its_own_line() {
        let sql = "insert into t (a, b) values (1, 2)\non conflict (a) do update set\n    (b) = (select b from other where other.a = 1);";
        assert_eq!(format(sql), sql);
    }
}
