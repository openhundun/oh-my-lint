//! Markdown 文件的间距与代码块语言别名检查与修复入口;

mod fence;
mod rules;
mod spacing;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Fix, FixSafety, FixScope, Severity, TextEdit};
use oh_my_lint_lib_core::span::Span;

pub use rules::RuleFamily;
use rules::{CODE_FENCE_LANG, FAMILY_ID, FENCE_FAMILY_ID, MESSAGE_FENCE_LANG};

#[derive(Clone, Debug, Eq, PartialEq)]
struct Edit {
    span: Span,
    replacement: &'static str,
    rule: &'static str,
    code: &'static str,
    message: &'static str,
}

/// 一次 Markdown 分析的字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 整文件间距与代码块语言别名修复结果;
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

/// 分析完整 Markdown 文本中的中英文间距、行内代码边界与围栏代码块语言别名;
pub fn analyze(path: &Path, text: &str) -> Result<Analysis> {
    analyze_range(path, text, None)
}

/// 分析指定字节范围内严格位于区间内部的插入点与完整包含的语言别名替换; `range` 为 `None` 时处理整份文本;
pub fn analyze_range(_path: &Path, text: &str, range: Option<Span>) -> Result<Analysis> {
    let edits = restrict_edits(collect_edits(text)?, range);
    let block_span = Span::new(0, text.len());
    let findings = edits
        .into_iter()
        .map(|edit| LocatedFinding {
            block_span,
            fixable: true,
            finding: Finding {
                rule: edit.rule.to_owned(),
                code: Some(edit.code.to_owned()),
                severity: Severity::Warning,
                message: edit.message.to_owned(),
                span: edit.span,
                fix: Some(Fix {
                    edits: vec![TextEdit { span: edit.span, replacement: edit.replacement.to_owned() }],
                    scope: FixScope::Local,
                    safety: FixSafety::Safe,
                    codes: vec![edit.code.to_owned()],
                }),
            },
        })
        .collect();
    Ok(Analysis { findings })
}

/// 整文件补齐缺失空格并替换围栏代码块语言别名；无改动时借用原文;
pub fn fix<'a>(path: &Path, text: &'a str) -> Result<FixResult<'a>> {
    fix_range(path, text, None)
}

/// 仅在指定字节范围内补齐缺失空格并替换完整包含的语言别名; range 为 None 时修复整份文本;
pub fn fix_range<'a>(path: &Path, text: &'a str, range: Option<Span>) -> Result<FixResult<'a>> {
    let edits = restrict_edits(collect_edits(text)?, range);
    if edits.is_empty() {
        return Ok(FixResult { text: Cow::Borrowed(text), applied: Vec::new(), applied_codes: Vec::new(), remaining: Vec::new() });
    }
    let mut applied_codes: Vec<String> = edits.iter().map(|edit| edit.code.to_owned()).collect();
    applied_codes.sort();
    applied_codes.dedup();
    let mut applied: Vec<String> = edits.iter().map(|edit| edit.rule.to_owned()).collect();
    applied.sort();
    applied.dedup();
    let delta: isize = edits.iter().map(|edit| edit.replacement.len() as isize - edit.span.len() as isize).sum();
    let fixed = apply_edits(text, &edits)?;
    let remaining_range = range.map(|range| Span::new(range.start, map_end(range.end, delta)));
    let remaining = analyze_range(path, &fixed, remaining_range)?.findings;
    let remaining_codes: BTreeSet<&str> = remaining.iter().filter_map(|located| located.finding.code.as_deref()).collect();
    applied_codes.retain(|code| !remaining_codes.contains(code.as_str()));
    let applied = if fixed != text { applied } else { Vec::new() };
    Ok(FixResult { text: Cow::Owned(fixed), applied, applied_codes, remaining })
}

/// 应用间距与代码块语言别名修复并返回完整文本; path 不参与判定;
pub fn format(path: &Path, text: &str) -> Result<String> {
    format_range(path, text, None)
}

/// 仅在指定字节范围内应用间距插入与完整包含的语言别名替换并返回完整文本; range 为 None 时处理整份文本;
pub fn format_range(_path: &Path, text: &str, range: Option<Span>) -> Result<String> {
    let edits = restrict_edits(collect_edits(text)?, range);
    if edits.is_empty() {
        return Ok(text.to_owned());
    }
    apply_edits(text, &edits)
}

fn collect_edits(text: &str) -> Result<Vec<Edit>> {
    let mut edits = Vec::new();
    edits.extend(spacing::insertions(text)?.into_iter().map(|insertion| Edit {
        span: Span::empty(insertion.offset),
        replacement: " ",
        rule: FAMILY_ID,
        code: insertion.code.code(),
        message: insertion.code.message(),
    }));
    edits.extend(fence::replacements(text)?.into_iter().map(|replacement| Edit {
        span: replacement.span,
        replacement: replacement.replacement,
        rule: FENCE_FAMILY_ID,
        code: CODE_FENCE_LANG,
        message: MESSAGE_FENCE_LANG,
    }));
    edits.sort_by(|left, right| left.span.start.cmp(&right.span.start).then(left.span.end.cmp(&right.span.end)).then(left.code.cmp(right.code)));
    Ok(edits)
}

fn restrict_edits(edits: Vec<Edit>, range: Option<Span>) -> Vec<Edit> {
    match range {
        None => edits,
        Some(range) => edits.into_iter().filter(|edit| in_range(edit.span, range)).collect(),
    }
}

fn in_range(span: Span, range: Span) -> bool {
    if span.is_empty() {
        range.start < span.start && span.start < range.end
    } else {
        range.start <= span.start && span.end <= range.end
    }
}

fn apply_edits(text: &str, edits: &[Edit]) -> Result<String> {
    let mut capacity = text.len();
    for edit in edits {
        if edit.span.start > edit.span.end || edit.span.end > text.len() {
            return Err(Error::Unsupported(format!("edit span out of range: {}..{}", edit.span.start, edit.span.end)));
        }
        if !text.is_char_boundary(edit.span.start) || !text.is_char_boundary(edit.span.end) {
            return Err(Error::Unsupported(format!("edit span is not on character boundaries: {}..{}", edit.span.start, edit.span.end)));
        }
        capacity = capacity.saturating_add(edit.replacement.len()).saturating_sub(edit.span.len());
    }
    let mut output = String::with_capacity(capacity);
    let mut cursor = 0;
    for edit in edits {
        if edit.span.start < cursor {
            return Err(Error::Unsupported(format!("edit spans overlap: {}..{}", edit.span.start, edit.span.end)));
        }
        output.push_str(&text[cursor..edit.span.start]);
        output.push_str(edit.replacement);
        cursor = edit.span.end;
    }
    output.push_str(&text[cursor..]);
    Ok(output)
}

fn map_end(end: usize, delta: isize) -> usize {
    if delta >= 0 {
        end.saturating_add(delta as usize)
    } else {
        end.saturating_sub(delta.unsigned_abs())
    }
}

#[cfg(test)]
mod tests;
