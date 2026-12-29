//! Markdown 围栏代码块语言别名检测;

use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::span::Span;
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};

use super::spacing::parser_options;

const ALIASES: &[(&str, &str)] = &[
    ("markdown", "md"),
    ("bash", "sh"),
    ("shell", "sh"),
    ("javascript", "js"),
    ("python", "py"),
    ("rust", "rs"),
    ("typescript", "ts"),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Replacement {
    pub(crate) span: Span,
    pub(crate) replacement: &'static str,
}

pub(crate) fn replacements(text: &str) -> Result<Vec<Replacement>> {
    let parser = Parser::new_ext(text, parser_options()).into_offset_iter();
    let mut replacements = Vec::new();
    for (event, range) in parser {
        if matches!(event, Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))))
            && let Some(replacement) = opening_fence_replacement(text, range.start)?
        {
            replacements.push(replacement);
        }
    }
    replacements.sort_by_key(|replacement| (replacement.span.start, replacement.span.end));
    replacements.dedup();
    Ok(replacements)
}

fn opening_fence_replacement(text: &str, start: usize) -> Result<Option<Replacement>> {
    let rest = text.get(start..).ok_or_else(|| Error::Unsupported("markdown fence start is not on a character boundary".to_owned()))?;
    let bytes = rest.as_bytes();
    let Some(&fence) = bytes.first() else {
        return Ok(None);
    };
    if fence != b'`' && fence != b'~' {
        return Ok(None);
    }
    let mut cursor = 1;
    while bytes.get(cursor) == Some(&fence) {
        cursor += 1;
    }
    while matches!(bytes.get(cursor), Some(b' ' | b'\t')) {
        cursor += 1;
    }
    let line_end = bytes.iter().position(|&byte| byte == b'\n' || byte == b'\r').unwrap_or(bytes.len());
    if cursor >= line_end {
        return Ok(None);
    }
    let token_start = cursor;
    while cursor < line_end && !bytes[cursor].is_ascii_whitespace() && bytes[cursor] != b'{' {
        cursor += 1;
    }
    let token_end = cursor;
    let token = &rest[token_start..token_end];
    if token.is_empty() {
        return Ok(None);
    }
    let Some(replacement) = alias(token) else {
        return Ok(None);
    };
    Ok(Some(Replacement { span: Span::new(start + token_start, start + token_end), replacement }))
}

fn alias(token: &str) -> Option<&'static str> {
    ALIASES.iter().find_map(|&(long, short)| token.eq_ignore_ascii_case(long).then_some(short))
}
