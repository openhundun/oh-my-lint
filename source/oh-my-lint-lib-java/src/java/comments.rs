//! Java 注释节点识别、核心折行诊断适配与行注释合并修复;

use oh_my_lint_lib_core::comment::{Options as CommentOptions, Syntax, analyze as analyze_comments};
use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::model::{Fix, FixSafety, FixScope, TextEdit};
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

use super::geometry::{line_content_end, line_end_with_newline, line_newline, line_start};

pub(crate) const FAMILY_ID: &str = "comment-wrap";
pub(crate) const CODE_HARD_WRAP: &str = "comment-hard-wrap";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommentKind {
    Line,
    Block,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CommentNode {
    pub(crate) span: Span,
    pub(crate) kind: CommentKind,
}

/// 收集源码树中的真实 Java 注释节点, 按位置排序;
pub(crate) fn collect_comments(root: Node<'_>) -> Vec<CommentNode> {
    let mut nodes = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "line_comment" => nodes.push(CommentNode { span: Span::new(node.start_byte(), node.end_byte()), kind: CommentKind::Line }),
            "block_comment" => nodes.push(CommentNode { span: Span::new(node.start_byte(), node.end_byte()), kind: CommentKind::Block }),
            _ => {}
        }
        for index in (0..node.named_child_count()).rev() {
            if let Some(child) = node.named_child(index as u32) {
                stack.push(child);
            }
        }
    }
    nodes.sort_by_key(|comment| (comment.span.start, comment.span.end));
    nodes
}

/// 调整核心注释折行诊断的块坐标与可修复性, 过滤掉字符串/文本块里的伪注释;
pub(crate) fn analyze(text: &str, root: Node<'_>) -> Vec<LocatedFinding> {
    let nodes = collect_comments(root);
    let raw = raw_findings(text, &nodes);
    let spans: Vec<Span> = raw.iter().map(|located| located.finding.span).collect();
    let groups = build_groups(text, &nodes, &spans);
    raw.into_iter()
        .map(|mut located| {
            located.block_span = Span::new(0, text.len());
            let edit = edit_for_finding(text, &nodes, &groups, located.finding.span);
            if let Some(edit) = edit {
                located.fixable = true;
                located.finding.fix = Some(Fix {
                    edits: vec![edit],
                    scope: FixScope::Local,
                    safety: FixSafety::Safe,
                    codes: vec![CODE_HARD_WRAP.to_owned()],
                });
            } else {
                located.fixable = false;
                located.finding.fix = None;
            }
            located
        })
        .collect()
}

/// 生成与 `range` 相交的注释折行修复编辑;
pub(crate) fn fix_edits(text: &str, root: Node<'_>, range: Option<Span>) -> Vec<TextEdit> {
    let nodes = collect_comments(root);
    let spans: Vec<Span> = raw_findings(text, &nodes)
        .into_iter()
        .map(|located| located.finding.span)
        .filter(|span| range.is_none_or(|range| span.intersects(range)))
        .collect();
    build_groups(text, &nodes, &spans).into_iter().map(|group| group.edit).collect()
}

fn raw_findings(text: &str, nodes: &[CommentNode]) -> Vec<LocatedFinding> {
    analyze_comments(text, Syntax::Slash, &CommentOptions::default())
        .into_iter()
        .filter(|located| is_actual_finding(text, nodes, located.finding.span))
        .collect()
}

fn node_covering(nodes: &[CommentNode], offset: usize) -> Option<CommentNode> {
    nodes.iter().find(|comment| comment.span.contains(offset)).copied()
}

/// 诊断区间必须完全落在真实注释节点与空白之间, 且两端位于注释节点内;
fn is_actual_finding(text: &str, nodes: &[CommentNode], span: Span) -> bool {
    if span.is_empty() || span.end > text.len() {
        return false;
    }
    if node_covering(nodes, span.start).is_none() || node_covering(nodes, span.end - 1).is_none() {
        return false;
    }
    let mut cursor = span.start;
    for node in nodes {
        if node.span.end <= span.start {
            continue;
        }
        if node.span.start >= span.end {
            break;
        }
        if node.span.start > cursor {
            let Some(gap) = text.get(cursor..node.span.start.min(span.end)) else {
                return false;
            };
            if !gap.chars().all(char::is_whitespace) {
                return false;
            }
            cursor = node.span.start.min(span.end);
        }
        if node.span.end > cursor {
            cursor = node.span.end.min(span.end);
        }
        if cursor >= span.end {
            break;
        }
    }
    if cursor < span.end {
        let Some(gap) = text.get(cursor..span.end) else {
            return false;
        };
        if !gap.chars().all(char::is_whitespace) {
            return false;
        }
    }
    true
}

#[derive(Clone, Debug)]
struct JoinGroup {
    start: usize,
    end: usize,
    edit: TextEdit,
}

fn edit_for_finding(text: &str, nodes: &[CommentNode], groups: &[JoinGroup], span: Span) -> Option<TextEdit> {
    if span.is_empty() {
        return None;
    }
    let first = node_covering(nodes, span.start)?;
    let last = node_covering(nodes, span.end - 1)?;
    if first.kind != CommentKind::Line || last.kind != CommentKind::Line {
        return None;
    }
    let start = line_start(text, span.start);
    let end = line_end_with_newline(text, span.end);
    groups.iter().find(|group| group.start <= start && end <= group.end).map(|group| group.edit.clone())
}

fn build_groups(text: &str, nodes: &[CommentNode], spans: &[Span]) -> Vec<JoinGroup> {
    let mut ranges: Vec<(usize, usize)> = spans.iter().filter_map(|&span| joinable_range(text, nodes, span)).collect();
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start < last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged.into_iter().filter_map(|(start, end)| make_group(text, start, end)).collect()
}

fn joinable_range(text: &str, nodes: &[CommentNode], span: Span) -> Option<(usize, usize)> {
    if span.is_empty() {
        return None;
    }
    let first = node_covering(nodes, span.start)?;
    let last = node_covering(nodes, span.end - 1)?;
    if first.kind != CommentKind::Line || last.kind != CommentKind::Line {
        return None;
    }
    let start = line_start(text, span.start);
    let end = line_end_with_newline(text, span.end);
    let mut cursor = start;
    let mut count = 0usize;
    while cursor < end {
        let content_end = line_content_end(text, cursor);
        let line = text.get(cursor..content_end)?;
        if !is_standalone_line_comment(nodes, cursor, content_end, line) {
            return None;
        }
        count += 1;
        let next = line_end_with_newline(text, cursor);
        if next <= cursor {
            return None;
        }
        cursor = next;
    }
    (cursor == end && count >= 2).then_some((start, end))
}

fn is_standalone_line_comment(nodes: &[CommentNode], line_start_byte: usize, content_end: usize, line: &str) -> bool {
    let indent_len = line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
    let Some(rest) = line.get(indent_len..) else {
        return false;
    };
    if !rest.starts_with("//") || rest.starts_with("//!") {
        return false;
    }
    let comment_start = line_start_byte + indent_len;
    nodes
        .iter()
        .any(|node| node.kind == CommentKind::Line && node.span.start == comment_start && node.span.start < content_end && node.span.end >= content_end)
}

struct LineParts<'a> {
    indent: &'a str,
    prefix: &'a str,
    body: &'a str,
    newline: &'a str,
}

fn line_parts<'a>(text: &'a str, line_start_byte: usize) -> Option<LineParts<'a>> {
    let content_end = line_content_end(text, line_start_byte);
    let line = text.get(line_start_byte..content_end)?;
    let indent_len = line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
    let rest = line.get(indent_len..)?;
    if !rest.starts_with("//") || rest.starts_with("//!") {
        return None;
    }
    let prefix_len = if rest.starts_with("///") { 3 } else { 2 };
    let prefix = rest.get(..prefix_len)?;
    let body = rest.get(prefix_len..)?.trim();
    Some(LineParts { indent: line.get(..indent_len)?, prefix, body, newline: line_newline(text, line_start_byte) })
}

fn make_group(text: &str, start: usize, end: usize) -> Option<JoinGroup> {
    let first = line_parts(text, start)?;
    let mut bodies = Vec::new();
    let mut newline = "";
    let mut cursor = start;
    while cursor < end {
        let parts = line_parts(text, cursor)?;
        if !parts.body.is_empty() {
            bodies.push(parts.body);
        }
        newline = parts.newline;
        let next = line_end_with_newline(text, cursor);
        if next <= cursor {
            return None;
        }
        cursor = next;
    }
    if bodies.is_empty() {
        return None;
    }
    let replacement = format!("{}{} {}{}", first.indent, first.prefix, bodies.join(" "), newline);
    if text.get(start..end)? == replacement {
        return None;
    }
    let span = Span::new(start, end);
    Some(JoinGroup { start, end, edit: TextEdit { span, replacement } })
}
