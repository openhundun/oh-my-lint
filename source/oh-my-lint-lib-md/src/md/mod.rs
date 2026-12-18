//! Markdown 文件的间距检查与修复入口;

mod rules;
mod spacing;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::Result;
use oh_my_lint_lib_core::model::{Finding, Fix, FixSafety, FixScope, Severity, TextEdit};
use oh_my_lint_lib_core::span::Span;

use rules::FAMILY_ID;
pub use rules::RuleFamily;

/// 一次 Markdown 分析的字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 整文件间距修复结果;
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

/// 分析完整 Markdown 文本中的中英文间距与行内代码边界;
pub fn analyze(path: &Path, text: &str) -> Result<Analysis> {
    analyze_range(path, text, None)
}

/// 分析指定字节范围内严格位于区间内部的插入点; `range` 为 `None` 时处理整份文本;
pub fn analyze_range(_path: &Path, text: &str, range: Option<Span>) -> Result<Analysis> {
    let insertions = restrict_insertions(spacing::insertions(text)?, range);
    let block_span = Span::new(0, text.len());
    let findings = insertions
        .into_iter()
        .map(|insertion| {
            let code = insertion.code.code();
            LocatedFinding {
                block_span,
                fixable: true,
                finding: Finding {
                    rule: FAMILY_ID.to_owned(),
                    code: Some(code.to_owned()),
                    severity: Severity::Warning,
                    message: insertion.code.message().to_owned(),
                    span: Span::empty(insertion.offset),
                    fix: Some(Fix {
                        edits: vec![TextEdit { span: Span::empty(insertion.offset), replacement: " ".to_owned() }],
                        scope: FixScope::Local,
                        safety: FixSafety::Safe,
                        codes: vec![code.to_owned()],
                    }),
                },
            }
        })
        .collect();
    Ok(Analysis { findings })
}

/// 整文件插入缺失空格；无改动时借用原文;
pub fn fix<'a>(path: &Path, text: &'a str) -> Result<FixResult<'a>> {
    fix_range(path, text, None)
}

/// 仅在指定字节范围内严格位于区间内部的插入点补空格; range 为 None 时修复整份文本;
pub fn fix_range<'a>(path: &Path, text: &'a str, range: Option<Span>) -> Result<FixResult<'a>> {
    let insertions = restrict_insertions(spacing::insertions(text)?, range);
    if insertions.is_empty() {
        return Ok(FixResult { text: Cow::Borrowed(text), applied: Vec::new(), applied_codes: Vec::new(), remaining: Vec::new() });
    }
    let mut applied_codes: Vec<String> = insertions.iter().map(|insertion| insertion.code.code().to_owned()).collect();
    applied_codes.sort();
    applied_codes.dedup();
    let fixed = spacing::apply(text, &insertions)?;
    let remaining_range = range.map(|range| Span::new(range.start, range.end.saturating_add(insertions.len())));
    let remaining = analyze_range(path, &fixed, remaining_range)?.findings;
    let remaining_codes: BTreeSet<&str> = remaining.iter().filter_map(|located| located.finding.code.as_deref()).collect();
    applied_codes.retain(|code| !remaining_codes.contains(code.as_str()));
    let applied = if fixed != text { vec![FAMILY_ID.to_owned()] } else { Vec::new() };
    Ok(FixResult { text: Cow::Owned(fixed), applied, applied_codes, remaining })
}

/// 应用间距修复并返回完整文本; path 不参与判定;
pub fn format(path: &Path, text: &str) -> Result<String> {
    format_range(path, text, None)
}

/// 仅在指定字节范围内应用间距插入并返回完整文本; range 为 None 时处理整份文本;
pub fn format_range(_path: &Path, text: &str, range: Option<Span>) -> Result<String> {
    let insertions = restrict_insertions(spacing::insertions(text)?, range);
    if insertions.is_empty() {
        return Ok(text.to_owned());
    }
    spacing::apply(text, &insertions)
}

fn restrict_insertions(insertions: Vec<spacing::Insertion>, range: Option<Span>) -> Vec<spacing::Insertion> {
    match range {
        None => insertions,
        Some(range) => insertions.into_iter().filter(|insertion| range.start < insertion.offset && insertion.offset < range.end).collect(),
    }
}

#[cfg(test)]
mod tests;
