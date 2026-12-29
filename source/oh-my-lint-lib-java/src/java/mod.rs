//! Java 源码的静态检查、注释折行修复与归属范围测试布局清理入口;

mod comments;
mod geometry;
mod layout;
mod rules;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Fix, FixSafety, FixScope, Severity, TextEdit};
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

pub use rules::RuleFamily;

use rules::TEST_LAYOUT_FAMILY;

/// Java 分析选项; 仅设置 `ownership_range` 时启用测试方法布局规则;
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub ownership_range: Option<Span>,
}

/// 一次 Java 分析的文件字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 整文件修复结果; 无改动时借用原文;
#[derive(Debug)]
pub struct FixResult<'a> {
    pub text: Cow<'a, str>,
    pub applied: Vec<String>,
    pub applied_codes: Vec<String>,
    pub remaining: Vec<LocatedFinding>,
}

/// 规则说明; 与 `rules` / `explain` 共用;
pub fn rule_families() -> &'static [RuleFamily] {
    rules::FAMILIES
}

/// 分析完整 Java 源码;
pub fn analyze(path: &Path, text: &str, options: &Options) -> Result<Analysis> {
    let tree = parse(path, text)?;
    Ok(analyze_tree(tree.root_node(), text, options))
}

/// 修复安全注释折行与归属范围内的测试方法布局, 返回剩余诊断;
pub fn fix<'a>(path: &Path, text: &'a str, options: &Options) -> Result<FixResult<'a>> {
    let tree = parse(path, text)?;
    let root = tree.root_node();
    let range = options.ownership_range.map(|span| Span::new(span.start, span.end));

    let layout = layout::check(root, text, range);
    let mut edits_with_targets: Vec<(TextEdit, &'static str, &'static str)> = layout.edits.into_iter().map(|edit| (edit, TEST_LAYOUT_FAMILY, rules::CODE_TEST_LAYOUT)).collect();
    for edit in comments::fix_edits(text, root, range) {
        if edits_with_targets.iter().any(|(existing, _, _)| edit.span.intersects(existing.span)) {
            continue;
        }
        edits_with_targets.push((edit, comments::FAMILY_ID, comments::CODE_HARD_WRAP));
    }

    if edits_with_targets.is_empty() {
        let remaining = filter_findings(analyze_tree(root, text, options).findings, range);
        return Ok(FixResult { text: Cow::Borrowed(text), applied: Vec::new(), applied_codes: Vec::new(), remaining });
    }

    let text_edits: Vec<TextEdit> = edits_with_targets.iter().map(|(edit, _, _)| edit.clone()).collect();
    validate_edits(path, text, &text_edits)?;
    let fixed = oh_my_lint_lib_core::engine::apply_edits(text, &text_edits).map_err(|reason| Error::Rejected(format!("{}: failed to apply Java edits: {reason}", path.display())))?;
    if fixed == text {
        let remaining = filter_findings(analyze_tree(root, text, options).findings, range);
        return Ok(FixResult { text: Cow::Borrowed(text), applied: Vec::new(), applied_codes: Vec::new(), remaining });
    }

    let mapped_range = range.map(|range| map_range(range, &text_edits));
    let remaining = filter_findings(analyze(path, &fixed, &Options { ownership_range: mapped_range })?.findings, mapped_range);
    let remaining_codes: BTreeSet<&str> = remaining.iter().filter_map(|located| located.finding.code.as_deref()).collect();
    let mut applied_families: BTreeSet<&'static str> = BTreeSet::new();
    let mut applied_codes: BTreeSet<&'static str> = BTreeSet::new();
    for (_, family, code) in &edits_with_targets {
        applied_families.insert(family);
        if !remaining_codes.contains(code) {
            applied_codes.insert(code);
        }
    }
    Ok(FixResult {
        text: Cow::Owned(fixed),
        applied: applied_families.into_iter().map(str::to_owned).collect(),
        applied_codes: applied_codes.into_iter().map(str::to_owned).collect(),
        remaining,
    })
}

fn analyze_tree(root: Node<'_>, text: &str, options: &Options) -> Analysis {
    let block_span = Span::new(0, text.len());
    let range = options.ownership_range.map(|span| Span::new(span.start, span.end));
    let mut findings: Vec<LocatedFinding> = rules::check(root, text).into_iter().map(|candidate| locate_rule(block_span, candidate)).collect();
    for finding in layout::check(root, text, range).findings {
        findings.push(locate_layout(block_span, finding));
    }
    findings.extend(comments::analyze(text, root));
    findings.sort_by(|left, right| {
        left.finding
            .span
            .start
            .cmp(&right.finding.span.start)
            .then(left.finding.span.end.cmp(&right.finding.span.end))
            .then(left.finding.code.as_deref().cmp(&right.finding.code.as_deref()))
    });
    Analysis { findings }
}

fn locate_rule(block_span: Span, candidate: rules::Candidate) -> LocatedFinding {
    LocatedFinding {
        block_span,
        fixable: false,
        finding: Finding {
            rule: candidate.family.to_owned(),
            code: Some(candidate.code.to_owned()),
            severity: Severity::Warning,
            message: candidate.message,
            span: candidate.span,
            fix: None,
        },
    }
}

fn locate_layout(block_span: Span, finding: layout::Finding) -> LocatedFinding {
    LocatedFinding {
        block_span,
        fixable: true,
        finding: Finding {
            rule: TEST_LAYOUT_FAMILY.to_owned(),
            code: Some(rules::CODE_TEST_LAYOUT.to_owned()),
            severity: Severity::Warning,
            message: finding.message,
            span: finding.span,
            fix: Some(Fix {
                edits: vec![finding.edit],
                scope: FixScope::Local,
                safety: FixSafety::Safe,
                codes: vec![rules::CODE_TEST_LAYOUT.to_owned()],
            }),
        },
    }
}

fn filter_findings(findings: Vec<LocatedFinding>, range: Option<Span>) -> Vec<LocatedFinding> {
    match range {
        Some(range) => findings.into_iter().filter(|located| located.finding.span.intersects(range)).collect(),
        None => findings,
    }
}

fn map_range(range: Span, edits: &[TextEdit]) -> Span {
    let mut ordered: Vec<&TextEdit> = edits.iter().collect();
    ordered.sort_by_key(|edit| (edit.span.start, edit.span.end));
    Span::new(map_offset(range.start, &ordered), map_offset(range.end, &ordered))
}

fn map_offset(offset: usize, ordered: &[&TextEdit]) -> usize {
    let mut mapped = 0usize;
    let mut cursor = 0usize;
    for edit in ordered {
        if offset <= edit.span.start {
            break;
        }
        mapped += edit.span.start - cursor;
        if offset < edit.span.end {
            mapped += (offset - edit.span.start).min(edit.replacement.len());
            return mapped;
        }
        mapped += edit.replacement.len();
        cursor = edit.span.end;
    }
    mapped + offset.saturating_sub(cursor)
}

fn validate_edits(path: &Path, text: &str, edits: &[TextEdit]) -> Result<()> {
    let mut ordered: Vec<&TextEdit> = edits.iter().collect();
    ordered.sort_by_key(|edit| (edit.span.start, edit.span.end));
    let mut previous_end = 0usize;
    for edit in ordered {
        if edit.span.start > edit.span.end || edit.span.end > text.len() || !text.is_char_boundary(edit.span.start) || !text.is_char_boundary(edit.span.end) {
            return Err(Error::Rejected(format!("{}: invalid Java edit span", path.display())));
        }
        if edit.span.start < previous_end {
            return Err(Error::Rejected(format!("{}: overlapping Java edits", path.display())));
        }
        previous_end = edit.span.end;
    }
    Ok(())
}

fn parse(path: &Path, text: &str) -> Result<tree_sitter::Tree> {
    let mut parser = tree_sitter::Parser::new();
    let language: tree_sitter::Language = tree_sitter_java::LANGUAGE.into();
    parser.set_language(&language).map_err(|_| Error::Unsupported(format!("{}: could not parse Java", path.display())))?;
    let tree = parser.parse(text, None).ok_or_else(|| Error::Unsupported(format!("{}: could not parse Java", path.display())))?;
    if tree.root_node().has_error() {
        return Err(Error::Unsupported(format!("{}: could not parse Java", path.display())));
    }
    Ok(tree)
}
