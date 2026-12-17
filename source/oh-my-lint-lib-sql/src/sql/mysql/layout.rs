//! MySQL 查询文本的布局收尾：JOIN ON 折叠、条件组锚点、括号内空白与运算符续行。

use crate::sql::lexer::{self, Kind, Token};
use crate::sql::splitter::{self, Connector};
use oh_my_lint_lib_core::span::Span;

use super::collapse_tokens;

pub(crate) fn normalize(sql: &str) -> String {
    if lexer::has_comment(sql) {
        return sql.to_owned();
    }
    let mut current = sql.to_owned();
    for _ in 0..16 {
        let next = normalize_once(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn normalize_once(sql: &str) -> String {
    let sql = trim_parenthesis_padding(sql);
    let sql = fold_join_on(&sql);
    let sql = join_leading_operators(&sql);
    let sql = normalize_groups(&sql);
    collapse_calls(&sql)
}

fn trim_parenthesis_padding(sql: &str) -> String {
    let token_list = lexer::tokens(sql);
    let mut edits = Vec::new();
    for (index, token) in token_list.iter().enumerate() {
        if token.kind != Kind::Punct {
            continue;
        }
        if token.text == "(" {
            let Some(next) = next_significant(&token_list, index) else {
                continue;
            };
            let start = token.start + token.text.len();
            let end = token_list[next].start;
            if start < end && !sql[start..end].contains('\n') {
                edits.push((Span::new(start, end), String::new()));
            }
        } else if token.text == ")" {
            let Some(previous) = previous_significant(&token_list, index) else {
                continue;
            };
            let start = token_list[previous].start + token_list[previous].text.len();
            let end = token.start;
            if start < end && !sql[start..end].contains('\n') {
                edits.push((Span::new(start, end), String::new()));
            }
        }
    }
    apply_edits(sql, edits)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum JoinContext {
    Other,
    Join,
    On,
}

fn fold_join_on(sql: &str) -> String {
    let mut edits = Vec::new();
    for statement in splitter::statements(sql) {
        let statement_text = &sql[statement.start..statement.end];
        for block in splitter::all_statements(statement_text) {
            let base = statement.start + block.start;
            let block_text = &sql[base..statement.start + block.end];
            let token_list = lexer::tokens(block_text);
            let mut depth = 0i32;
            let mut context = JoinContext::Other;
            for (index, token) in token_list.iter().enumerate() {
                if token.kind == Kind::Punct {
                    match token.text {
                        "(" => {
                            depth += 1;
                            continue;
                        }
                        ")" => {
                            depth -= 1;
                            continue;
                        }
                        "," if depth == 0 => {
                            context = JoinContext::Other;
                            continue;
                        }
                        _ => {}
                    }
                }
                if depth != 0 || token.kind != Kind::Word {
                    continue;
                }
                let lower = token.text.to_ascii_lowercase();
                match lower.as_str() {
                    "join" | "straight_join" => context = JoinContext::Join,
                    "on" if context == JoinContext::Join => {
                        if let Some(previous) = previous_significant(&token_list, index) {
                            let start = token_list[previous].start + token_list[previous].text.len();
                            if start < token.start && block_text[start..token.start].contains('\n') {
                                edits.push((Span::new(base + start, base + token.start), " ".to_owned()));
                            }
                        }
                        context = JoinContext::On;
                    }
                    "using" | "where" | "group" | "having" | "order" | "limit" | "union" | "intersect" | "except" | "select" | "from" | "set" | "values" | "update" | "delete" | "insert"
                    | "returning" => {
                        context = JoinContext::Other;
                    }
                    _ => {}
                }
            }
        }
    }
    apply_edits(sql, edits)
}

fn join_leading_operators(sql: &str) -> String {
    let token_list = lexer::tokens(sql);
    let mut edits = Vec::new();
    for (index, token) in token_list.iter().enumerate() {
        if token.kind != Kind::Punct || !matches!(token.text, "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>") {
            continue;
        }
        let Some(previous) = previous_significant(&token_list, index) else {
            continue;
        };
        let previous_token = &token_list[previous];
        let operand = match previous_token.kind {
            Kind::Number | Kind::String | Kind::QuotedIdent | Kind::Word => true,
            Kind::Punct => matches!(previous_token.text, ")" | "]"),
            _ => false,
        };
        if !operand {
            continue;
        }
        if previous_token.kind == Kind::Word
            && matches!(
                previous_token.text.to_ascii_lowercase().as_str(),
                "select" | "from" | "where" | "and" | "or" | "by" | "on" | "join" | "distinct" | "all" | "having" | "union" | "as" | "when" | "then" | "else" | "case"
            )
        {
            continue;
        }
        let start = previous_token.start + previous_token.text.len();
        if start >= token.start {
            continue;
        }
        let gap = &sql[start..token.start];
        if gap.contains('\n') && gap.trim().is_empty() {
            edits.push((Span::new(start, token.start), " ".to_owned()));
        }
    }
    apply_edits(sql, edits)
}

const INLINE_CALLS: [&str; 5] = ["cast", "convert", "convert_tz", "coalesce", "nullif"];

fn collapse_calls(sql: &str) -> String {
    let token_list = lexer::tokens(sql);
    let mut edits = Vec::new();
    let mut index = 0;
    while index < token_list.len() {
        let token = &token_list[index];
        if token.kind != Kind::Word || !INLINE_CALLS.iter().any(|name| token.text.eq_ignore_ascii_case(name)) {
            index += 1;
            continue;
        }
        let Some(open_index) = next_significant(&token_list, index) else {
            index += 1;
            continue;
        };
        let open = &token_list[open_index];
        if open.kind != Kind::Punct || open.text != "(" {
            index += 1;
            continue;
        }
        let mut depth = 0i32;
        let mut close_index = None;
        for (probe, next) in token_list.iter().enumerate().skip(open_index) {
            if next.kind == Kind::Punct && next.text == "(" {
                depth += 1;
            } else if next.kind == Kind::Punct && next.text == ")" {
                depth -= 1;
                if depth == 0 {
                    close_index = Some(probe);
                    break;
                }
            }
        }
        let Some(close_index) = close_index else {
            index += 1;
            continue;
        };
        let start = open.start + open.text.len();
        let end = token_list[close_index].start;
        let inner = &sql[start..end];
        if inner.contains('\n') && !crate::sql::decision::has_subquery(inner) {
            let collapsed = collapse_tokens(&token_list[open_index + 1..close_index]);
            if collapsed != inner {
                edits.push((Span::new(start, end), collapsed));
            }
        }
        index = close_index + 1;
    }
    apply_edits(sql, edits)
}

fn normalize_groups(sql: &str) -> String {
    let mut current = sql.to_owned();
    for _ in 0..256 {
        let mut changed = false;
        for group in splitter::condition_group_spans(&current) {
            let inner = &current[group.start..group.end];
            if !splitter::has_top_level_newline(inner) {
                continue;
            }
            let elements = splitter::split_elements("where", inner);
            if elements.len() < 2 {
                continue;
            }
            let trimmed = inner.trim_start();
            if splitter::SENTINELS.iter().any(|sentinel| {
                trimmed
                    .strip_prefix(sentinel)
                    .is_some_and(|rest| rest.is_empty() || rest.as_bytes().first().is_some_and(|byte| byte.is_ascii_whitespace()))
            }) {
                continue;
            }
            let open = group.start.saturating_sub(1);
            let line_start = current[..open].rfind('\n').map_or(0, |index| index + 1);
            let indent = current[line_start..open].bytes().take_while(|byte| *byte == b' ' || *byte == b'\t').count();
            let connective = elements
                .iter()
                .skip(1)
                .map(|element| element.connector)
                .find(|connector| *connector != Connector::None)
                .unwrap_or(Connector::And);
            let anchor = if connective == Connector::Or { "1 = 0" } else { "1 = 1" };
            let padding = " ".repeat(indent + 4);
            let mut lines = Vec::with_capacity(elements.len() + 1);
            lines.push(format!("{padding}{anchor}"));
            for (index, element) in elements.iter().enumerate() {
                let connector = if index == 0 { connective } else { element.connector };
                lines.push(format!("{padding}{} {}", crate::sql::decision::connector_word(connector), element.text.trim()));
            }
            let replacement = format!("\n{}\n{}", lines.join("\n"), " ".repeat(indent));
            current.replace_range(group.start..group.end, &replacement);
            changed = true;
            break;
        }
        if !changed {
            break;
        }
    }
    current
}

fn previous_significant(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    let mut probe = index;
    while probe > 0 {
        probe -= 1;
        if tokens[probe].kind == Kind::Whitespace {
            continue;
        }
        if tokens[probe].kind == Kind::Comment {
            return None;
        }
        return Some(probe);
    }
    None
}

fn next_significant(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    let mut probe = index + 1;
    while probe < tokens.len() {
        if tokens[probe].kind == Kind::Whitespace {
            probe += 1;
            continue;
        }
        if tokens[probe].kind == Kind::Comment {
            return None;
        }
        return Some(probe);
    }
    None
}

fn apply_edits(sql: &str, mut edits: Vec<(Span, String)>) -> String {
    if edits.is_empty() {
        return sql.to_owned();
    }
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let mut output = sql.to_owned();
    let mut boundary = usize::MAX;
    for (span, replacement) in edits.into_iter().rev() {
        if span.end > boundary || span.end > output.len() {
            continue;
        }
        output.replace_range(span.start..span.end, &replacement);
        boundary = span.start;
    }
    output
}
