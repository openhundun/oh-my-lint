//! 归属范围内 JUnit 测试方法的注释与空行检查及修复;

use oh_my_lint_lib_core::model::TextEdit;
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

use super::comments::{CommentKind, collect_comments};
use super::geometry::{horizontal_whitespace, line_content_end, line_end_with_newline, line_start, separator_needed};
use super::rules::is_junit_test_method;

const MESSAGE_COMMENT: &str = "comment inside owned JUnit test method; remove comments from test source";
const MESSAGE_BLANK: &str = "blank line inside owned JUnit test method; keep test source compact";

pub(crate) struct Finding {
    pub(crate) span: Span,
    pub(crate) message: String,
    pub(crate) edit: TextEdit,
}

pub(crate) struct Check {
    pub(crate) findings: Vec<Finding>,
    pub(crate) edits: Vec<TextEdit>,
}

enum PendingEdit {
    Full(TextEdit),
    Inline(Span),
}

struct PendingFinding {
    span: Span,
    message: &'static str,
    edit: PendingEdit,
}

pub(crate) fn check(root: Node<'_>, text: &str, range: Option<Span>) -> Check {
    let Some(range) = range else {
        return Check { findings: Vec::new(), edits: Vec::new() };
    };
    let comments = collect_comments(root);
    let mut owned = Vec::new();
    collect_owned_methods(root, text, range, &mut owned);
    if owned.is_empty() {
        return Check { findings: Vec::new(), edits: Vec::new() };
    }
    owned.sort_unstable_by_key(|span| (span.start, span.end));
    owned.dedup();

    let mut protected: Vec<Span> = comments.iter().map(|comment| comment.span).collect();
    protected.extend(collect_literal_spans(root));

    let mut pending = Vec::new();
    for comment in &comments {
        if !owned.iter().any(|method| method.start <= comment.span.start && comment.span.end <= method.end) {
            continue;
        }
        match comment.kind {
            CommentKind::Line => pending_line_comment(text, comment.span, &mut pending),
            CommentKind::Block => pending_block_comment(text, comment.span, &mut pending),
        }
    }
    pending_blank_lines(text, &owned, &protected, &mut pending);

    let mut inline_entries = Vec::new();
    for (index, finding) in pending.iter().enumerate() {
        if let PendingEdit::Inline(span) = &finding.edit {
            inline_entries.push((index, *span));
        }
    }
    inline_entries.sort_unstable_by_key(|(_, span)| (span.start, span.end));

    let mut merged_inline: Vec<(Span, Vec<usize>)> = Vec::new();
    for (index, span) in inline_entries {
        if let Some((last_span, indices)) = merged_inline.last_mut()
            && span.start <= last_span.end
        {
            last_span.end = last_span.end.max(span.end);
            indices.push(index);
        } else {
            merged_inline.push((span, vec![index]));
        }
    }

    let mut edits = Vec::new();
    let mut inline_edits: Vec<Option<TextEdit>> = vec![None; pending.len()];
    for (span, indices) in merged_inline {
        let left = text.get(..span.start).and_then(|prefix| prefix.chars().next_back());
        let right = text.get(span.end..).and_then(|suffix| suffix.chars().next());
        let replacement = if separator_needed(left, right) { " ".to_owned() } else { String::new() };
        let edit = TextEdit { span, replacement };
        for index in indices {
            inline_edits[index] = Some(edit.clone());
        }
        edits.push(edit);
    }

    let mut findings = Vec::with_capacity(pending.len());
    for (index, item) in pending.into_iter().enumerate() {
        let edit = match item.edit {
            PendingEdit::Full(edit) => {
                edits.push(edit.clone());
                edit
            }
            PendingEdit::Inline(_) => {
                let Some(edit) = inline_edits[index].clone() else {
                    continue;
                };
                edit
            }
        };
        findings.push(Finding { span: item.span, message: item.message.to_owned(), edit });
    }
    findings.sort_by_key(|finding| (finding.span.start, finding.span.end));
    edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
    edits.dedup_by(|left, right| left.span == right.span && left.replacement == right.replacement);
    Check { findings, edits }
}

fn collect_owned_methods(root: Node<'_>, text: &str, range: Span, owned: &mut Vec<Span>) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if is_junit_test_method(node, text) {
            let span = Span::new(node.start_byte(), node.end_byte());
            if span.intersects(range) {
                owned.push(span);
            }
        }
        for index in (0..node.named_child_count()).rev() {
            if let Some(child) = node.named_child(index as u32) {
                stack.push(child);
            }
        }
    }
}

fn collect_literal_spans(root: Node<'_>) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if matches!(node.kind(), "string_literal" | "text_block" | "character_literal") {
            spans.push(Span::new(node.start_byte(), node.end_byte()));
        }
        for index in (0..node.named_child_count()).rev() {
            if let Some(child) = node.named_child(index as u32) {
                stack.push(child);
            }
        }
    }
    spans
}

fn pending_line_comment(text: &str, span: Span, pending: &mut Vec<PendingFinding>) {
    let start_line = line_start(text, span.start);
    let Some(before) = text.get(start_line..span.start) else {
        return;
    };
    if horizontal_whitespace(before) {
        let edit_span = Span::new(start_line, line_end_with_newline(text, start_line));
        if edit_span.is_empty() {
            return;
        }
        let edit = TextEdit { span: edit_span, replacement: String::new() };
        pending.push(PendingFinding { span, message: MESSAGE_COMMENT, edit: PendingEdit::Full(edit) });
        return;
    }
    let trimmed = before.trim_end_matches([' ', '\t']);
    let start = start_line + trimmed.len();
    let end = line_content_end(text, span.start);
    if end <= start {
        return;
    }
    pending.push(PendingFinding { span, message: MESSAGE_COMMENT, edit: PendingEdit::Inline(Span::new(start, end)) });
}

fn pending_block_comment(text: &str, span: Span, pending: &mut Vec<PendingFinding>) {
    let start_line = line_start(text, span.start);
    let end_probe = span.end.saturating_sub(1).max(span.start);
    let Some(before) = text.get(start_line..span.start) else {
        return;
    };
    let end_content = line_content_end(text, end_probe);
    let after = if span.end <= end_content { text.get(span.end..end_content) } else { Some("") };
    let Some(after) = after else {
        return;
    };
    if horizontal_whitespace(before) && horizontal_whitespace(after) {
        let edit_span = Span::new(start_line, line_end_with_newline(text, end_probe));
        if edit_span.is_empty() {
            return;
        }
        let edit = TextEdit { span: edit_span, replacement: String::new() };
        pending.push(PendingFinding { span, message: MESSAGE_COMMENT, edit: PendingEdit::Full(edit) });
        return;
    }
    let mut end = span.end.min(end_content);
    let bytes = text.as_bytes();
    while end < end_content && matches!(bytes[end], b' ' | b'\t') {
        end += 1;
    }
    if end <= span.start {
        return;
    }
    pending.push(PendingFinding { span, message: MESSAGE_COMMENT, edit: PendingEdit::Inline(Span::new(span.start, end)) });
}

fn pending_blank_lines(text: &str, owned: &[Span], protected: &[Span], pending: &mut Vec<PendingFinding>) {
    let mut cursor = 0usize;
    while cursor < text.len() {
        let content_end = line_content_end(text, cursor);
        let next = line_end_with_newline(text, cursor);
        let span = Span::new(cursor, next);
        let Some(content) = text.get(cursor..content_end) else {
            break;
        };
        let blank = content.trim().is_empty();
        if blank && owned.iter().any(|method| method.intersects(span)) && !protected.iter().any(|protected| protected.intersects(span)) {
            let edit = TextEdit { span, replacement: String::new() };
            pending.push(PendingFinding { span, message: MESSAGE_BLANK, edit: PendingEdit::Full(edit) });
        }
        if next <= cursor {
            break;
        }
        cursor = next;
    }
}
