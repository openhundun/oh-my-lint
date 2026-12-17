//! MySQL `GROUP_CONCAT` 参数内空白收敛，避免外层 `SELECT` 内联时保留旧缩进。

use crate::sql::lexer::{Kind, Token, tokens};
use oh_my_lint_lib_core::span::Span;

use super::collapse_tokens;

pub(crate) fn collapse(sql: &str) -> String {
    let token_list = tokens(sql);
    let mut calls = Vec::new();
    for (index, token) in token_list.iter().enumerate() {
        if token.kind != Kind::Word || !token.text.eq_ignore_ascii_case("group_concat") {
            continue;
        }
        let Some(open_index) = next_non_whitespace(&token_list, index) else {
            continue;
        };
        let open = &token_list[open_index];
        if open.kind != Kind::Punct || open.text != "(" {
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
            continue;
        };
        let inner = &token_list[open_index + 1..close_index];
        if inner.iter().any(|token| token.kind == Kind::Comment) {
            continue;
        }
        let start = open.start + open.text.len();
        let end = token_list[close_index].start;
        let collapsed = collapse_tokens(inner);
        if sql[start..end] != collapsed {
            calls.push((Span::new(start, end), collapsed));
        }
    }
    if calls.is_empty() {
        return sql.to_owned();
    }
    calls.sort_by_key(|(span, _)| (span.start, std::cmp::Reverse(span.end)));
    let mut selected: Vec<(Span, String)> = Vec::new();
    for call in calls {
        if selected.last().is_some_and(|(outer, _)| outer.start <= call.0.start && call.0.end <= outer.end) {
            continue;
        }
        selected.push(call);
    }
    let mut output = sql.to_owned();
    for (span, replacement) in selected.into_iter().rev() {
        output.replace_range(span.start..span.end, &replacement);
    }
    output
}

fn next_non_whitespace(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    let mut probe = index + 1;
    while probe < tokens.len() {
        if tokens[probe].kind != Kind::Whitespace {
            return Some(probe);
        }
        probe += 1;
    }
    None
}
