//! 注释与工具指令规则;

use ruff_python_ast::token::TokenKind;
use ruff_text_size::{Ranged, TextRange};

use oh_my_lint_lib_core::model::Finding;

use super::context::Context;
use super::rules::warning;

const COMMENT_MINIMAL: &str = "py-comment-minimal";
const TODO_MARKERS: &str = "py-todo-markers";
const NO_LINT_EXEMPTIONS: &str = "py-no-lint-exemptions";
const TRAILING_EXPLANATION: &str = "tool marker must not carry trailing explanation";
const INLINE_EXPLANATION: &str = "explanatory comments must be on their own line";

enum NoqaStatus {
    Bare,
    Targeted { has_code: bool, complete: bool },
}

struct CodeList {
    has_code: bool,
    complete: bool,
}

pub(crate) fn check(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for token in context.tokens.iter() {
        if token.kind() != TokenKind::Comment {
            continue;
        }
        let range = token.range();
        let comment = context.source(range);
        if is_shebang(comment, range) {
            continue;
        }
        let body = comment.strip_prefix('#').unwrap_or(comment).trim();
        let inline = has_code_before(context.text, range.start().to_usize());
        if let Some(finding) = minimal_finding(body, inline, range) {
            findings.push(finding);
        }
        if let Some(finding) = todo_finding(body, range) {
            findings.push(finding);
        }
        if let Some(finding) = no_lint_finding(body, range) {
            findings.push(finding);
        }
    }
    findings
}

fn is_shebang(comment: &str, range: TextRange) -> bool {
    range.start().to_usize() == 0 && comment.starts_with("#!")
}

fn has_code_before(text: &str, offset: usize) -> bool {
    let line_start = text[..offset].rfind('\n').map_or(0, |index| index + 1);
    text[line_start..offset].chars().any(|ch| !ch.is_whitespace())
}

fn minimal_finding(body: &str, inline: bool, range: TextRange) -> Option<Finding> {
    if let Some(status) = noqa_status(body) {
        return match status {
            NoqaStatus::Bare => None,
            NoqaStatus::Targeted { complete: true, .. } => None,
            NoqaStatus::Targeted { .. } => Some(warning(COMMENT_MINIMAL, TRAILING_EXPLANATION, range)),
        };
    }
    if let Some(valid) = ignore_directive_status(body) {
        if valid {
            return None;
        }
        return Some(warning(COMMENT_MINIMAL, TRAILING_EXPLANATION, range));
    }
    if inline { Some(warning(COMMENT_MINIMAL, INLINE_EXPLANATION, range)) } else { None }
}

fn no_lint_finding(body: &str, range: TextRange) -> Option<Finding> {
    if file_level_noqa(body) {
        return Some(warning(NO_LINT_EXEMPTIONS, "file-level noqa directive is forbidden", range));
    }
    match noqa_status(body) {
        Some(NoqaStatus::Bare) | Some(NoqaStatus::Targeted { has_code: false, .. }) => Some(warning(NO_LINT_EXEMPTIONS, "blanket noqa must name rule codes", range)),
        _ => None,
    }
}

fn noqa_status(body: &str) -> Option<NoqaStatus> {
    let rest = body.strip_prefix("noqa")?;
    if rest.starts_with(is_ascii_word) {
        return None;
    }
    let rest = rest.trim_start_matches(is_ascii_space);
    let Some(after_colon) = rest.strip_prefix(':') else {
        return Some(NoqaStatus::Bare);
    };
    let after_colon = after_colon.trim_matches(is_ascii_space);
    if after_colon.is_empty() {
        return Some(NoqaStatus::Bare);
    }
    let parsed = parse_code_list(after_colon);
    Some(NoqaStatus::Targeted { has_code: parsed.has_code, complete: parsed.complete })
}

fn parse_code_list(text: &str) -> CodeList {
    let bytes = text.as_bytes();
    let mut index = skip_spaces(bytes, 0);
    if !consume_code(bytes, &mut index) {
        return CodeList { has_code: false, complete: false };
    }
    loop {
        index = skip_spaces(bytes, index);
        if index == bytes.len() {
            return CodeList { has_code: true, complete: true };
        }
        if bytes[index] != b',' {
            return CodeList { has_code: true, complete: false };
        }
        index += 1;
        index = skip_spaces(bytes, index);
        if !consume_code(bytes, &mut index) {
            return CodeList { has_code: true, complete: false };
        }
    }
}

fn skip_spaces(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    index
}

fn consume_code(bytes: &[u8], index: &mut usize) -> bool {
    let start = *index;
    while *index < bytes.len() && is_code_byte(bytes[*index]) {
        *index += 1;
    }
    *index > start
}

fn is_code_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn ignore_directive_status(body: &str) -> Option<bool> {
    let rest = body.strip_prefix("type:").or_else(|| body.strip_prefix("pyright:"))?;
    let rest = rest.trim_start_matches(is_ascii_space);
    let rest = rest.strip_prefix("ignore")?;
    if rest.starts_with(is_ascii_word) {
        return None;
    }
    let rest = rest.trim_start_matches(is_ascii_space);
    if rest.is_empty() {
        return Some(true);
    }
    let Some(inside) = rest.strip_prefix('[') else {
        return Some(false);
    };
    let Some(close) = inside.find(']') else {
        return Some(false);
    };
    let after = &inside[close + 1..];
    Some(after.trim_matches(is_ascii_space).is_empty())
}

fn file_level_noqa(body: &str) -> bool {
    for tool in ["ruff", "flake8"] {
        let Some(rest) = body.strip_prefix(tool) else {
            continue;
        };
        if rest.starts_with(is_ascii_word) {
            continue;
        }
        let rest = rest.trim_start_matches(is_ascii_space);
        let rest = rest.strip_prefix(':').map_or(rest, |rest| rest.trim_start_matches(is_ascii_space));
        if rest == "noqa" || (rest.starts_with("noqa") && !rest[4..].starts_with(is_ascii_word)) {
            return true;
        }
    }
    false
}

fn is_ascii_space(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

fn is_ascii_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn todo_finding(body: &str, range: TextRange) -> Option<Finding> {
    let bytes = body.as_bytes();
    for marker in ["FIXME", "XXX", "HACK"] {
        for (start, _) in body.match_indices(marker) {
            let end = start + marker.len();
            if ascii_word_boundary_at(bytes, start, end) {
                return Some(warning(TODO_MARKERS, format!("forbidden marker {marker}"), range));
            }
        }
    }
    for (start, _) in body.match_indices("TODO") {
        if ascii_word_boundary_at(bytes, start, start + 4) && !todo_conforms(body, start) {
            return Some(warning(TODO_MARKERS, "TODO marker must use TODO(YYYY-MM-DD): description", range));
        }
    }
    None
}

fn ascii_word_boundary_at(bytes: &[u8], start: usize, end: usize) -> bool {
    let before = start == 0 || !is_ascii_word_byte(bytes[start - 1]);
    let after = end >= bytes.len() || !is_ascii_word_byte(bytes[end]);
    before && after
}

fn is_ascii_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn todo_conforms(text: &str, start: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < start + 17 {
        return false;
    }
    if bytes[start + 4] != b'(' || bytes[start + 15] != b')' || bytes[start + 16] != b':' {
        return false;
    }
    let date = &bytes[start + 5..start + 15];
    if !date[0..4].iter().all(|byte| byte.is_ascii_digit()) || date[4] != b'-' || date[7] != b'-' {
        return false;
    }
    let Some(month) = two_digits(&date[5..7]) else {
        return false;
    };
    let Some(day) = two_digits(&date[8..10]) else {
        return false;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    let Some(description) = text.get(start + 17..) else {
        return false;
    };
    description.chars().any(|ch| !ch.is_whitespace())
}

fn two_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.len() != 2 || !bytes[0].is_ascii_digit() || !bytes[1].is_ascii_digit() {
        return None;
    }
    Some(u32::from(bytes[0] - b'0') * 10 + u32::from(bytes[1] - b'0'))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oh_my_lint_lib_core::model::Finding;

    use super::{COMMENT_MINIMAL, NO_LINT_EXEMPTIONS, TODO_MARKERS};

    const COMMENT_CODES: [&str; 3] = [COMMENT_MINIMAL, TODO_MARKERS, NO_LINT_EXEMPTIONS];

    fn findings(source: &str, code: &str) -> Vec<Finding> {
        let analysis = crate::py::analyze(Path::new("sample.py"), source, &crate::py::Options::default()).expect("sample parses");
        analysis
            .findings
            .into_iter()
            .filter(|located| located.finding.code.as_deref() == Some(code))
            .map(|located| located.finding)
            .collect()
    }

    fn comment_findings(source: &str) -> Vec<Finding> {
        let analysis = crate::py::analyze(Path::new("sample.py"), source, &crate::py::Options::default()).expect("sample parses");
        analysis
            .findings
            .into_iter()
            .filter(|located| located.finding.code.as_deref().is_some_and(|code| COMMENT_CODES.contains(&code)))
            .map(|located| located.finding)
            .collect()
    }

    #[test]
    fn inline_explanation_warns() {
        let warnings = findings("value = 1  # explain the constant\n", COMMENT_MINIMAL);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].message, "explanatory comments must be on their own line");
    }

    #[test]
    fn own_line_explanation_is_allowed() {
        assert!(findings("# explain the constant\nvalue = 1\n", COMMENT_MINIMAL).is_empty());
    }

    #[test]
    fn shebang_is_allowed() {
        assert!(comment_findings("#!/usr/bin/env python3\nvalue = 1\n").is_empty());
    }

    #[test]
    fn bare_inline_noqa_warns_while_targeted_is_allowed() {
        let source = "first = 1  # noqa\nsecond = 2  # noqa: F841\n";
        let warnings = findings(source, NO_LINT_EXEMPTIONS);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].message, "blanket noqa must name rule codes");
        assert!(findings(source, COMMENT_MINIMAL).is_empty());
    }

    #[test]
    fn directive_trailing_explanations_warn() {
        let source = "first = 1  # noqa: F841 because old path\n# pyright: ignore[reportX] why\nvalue = 2\n";
        let warnings = findings(source, COMMENT_MINIMAL);
        assert_eq!(warnings.len(), 2);
        assert!(warnings.iter().all(|warning| warning.message == "tool marker must not carry trailing explanation"));
        assert!(findings(source, NO_LINT_EXEMPTIONS).is_empty());
    }

    #[test]
    fn type_ignore_directives_are_allowed() {
        let source = "value = load()  # type: ignore[attr-defined]\nother = load()  # pyright: ignore\n";
        assert!(comment_findings(source).is_empty());
    }

    #[test]
    fn file_level_noqa_warns() {
        let source = "# ruff: noqa\n# flake8: noqa: E501\nvalue = 1\n";
        let warnings = findings(source, NO_LINT_EXEMPTIONS);
        assert_eq!(warnings.len(), 2);
        assert!(warnings.iter().all(|warning| warning.message == "file-level noqa directive is forbidden"));
    }

    #[test]
    fn dated_todo_is_allowed() {
        assert!(findings("# TODO(2026-12-16): handle empty input\nvalue = 1\n", TODO_MARKERS).is_empty());
    }

    #[test]
    fn bare_todo_warns() {
        let warnings = findings("# TODO: handle empty input\nvalue = 1\n", TODO_MARKERS);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.contains("TODO"));
    }

    #[test]
    fn invalid_todo_date_warns() {
        let warnings = findings("# TODO(2026-13-40): handle empty input\nvalue = 1\n", TODO_MARKERS);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn forbidden_markers_warn() {
        let source = "# FIXME: repair\na = 1\n# XXX: suspicious\nb = 2\n# HACK: workaround\nc = 3\n";
        let warnings = findings(source, TODO_MARKERS);
        assert_eq!(warnings.len(), 3);
        assert!(warnings.iter().any(|warning| warning.message.contains("FIXME")));
        assert!(warnings.iter().any(|warning| warning.message.contains("XXX")));
        assert!(warnings.iter().any(|warning| warning.message.contains("HACK")));
    }

    #[test]
    fn noop_is_allowed() {
        assert!(comment_findings("# NOOP\nvalue = 1\n").is_empty());
    }

    #[test]
    fn at_most_one_todo_warning_per_comment() {
        let warnings = findings("# TODO fix this and TODO(2026-12-16): done\nvalue = 1\n", TODO_MARKERS);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn hash_inside_string_is_not_comment() {
        let source = "value = \"text # FIXME TODO # noqa\"\n";
        assert!(comment_findings(source).is_empty());
    }
}
