//! Kubernetes YAML 的 flow, 字段顺序, quantity, 默认字段与镜像规则入口;

mod mapping;
mod quantity;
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

/// 一次 Kubernetes YAML 分析的字节坐标诊断;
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

/// 分析完整 Kubernetes YAML;
pub fn analyze(path: &Path, text: &str) -> Result<Analysis> {
    let tree = parse(path, text)?;
    let candidates = rules::check_all(tree.root_node(), text);
    let block_span = Span::new(0, text.len());
    let findings = candidates.into_iter().map(|candidate| locate(block_span, candidate)).collect();
    Ok(Analysis { findings })
}

/// 按阶段修复所有可修复规则并返回剩余诊断;
pub fn fix<'a>(path: &Path, text: &'a str) -> Result<FixResult<'a>> {
    let mut current = text.to_owned();
    let mut applied_codes: BTreeSet<String> = BTreeSet::new();
    let mut applied_families: BTreeSet<String> = BTreeSet::new();
    run_stage(path, &mut current, rules::check_quantity, false, &mut applied_codes, &mut applied_families)?;
    run_stage(path, &mut current, rules::check_image_reference, false, &mut applied_codes, &mut applied_families)?;
    run_stage(path, &mut current, rules::check_port_protocol, false, &mut applied_codes, &mut applied_families)?;
    run_stage(path, &mut current, rules::check_service_target_port, false, &mut applied_codes, &mut applied_families)?;
    run_stage(path, &mut current, rules::check_image_pull_policy, false, &mut applied_codes, &mut applied_families)?;
    run_stage(path, &mut current, rules::check_flow, false, &mut applied_codes, &mut applied_families)?;
    run_stage(path, &mut current, rules::check_order, true, &mut applied_codes, &mut applied_families)?;
    let remaining = analyze(path, &current)?.findings;
    let changed = current != text;
    Ok(FixResult {
        text: if changed { Cow::Owned(current) } else { Cow::Borrowed(text) },
        applied: applied_families.into_iter().collect(),
        applied_codes: applied_codes.into_iter().collect(),
        remaining,
    })
}

/// 应用规则修复并返回完整文本; path 只用于错误定位;
pub fn format(path: &Path, text: &str) -> Result<String> {
    Ok(fix(path, text)?.text.into_owned())
}

fn run_stage(
    path: &Path,
    text: &mut String,
    stage: fn(Node<'_>, &str) -> Vec<rules::Candidate>,
    repeat: bool,
    applied_codes: &mut BTreeSet<String>,
    applied_families: &mut BTreeSet<String>,
) -> Result<()> {
    let mut iterations = 0_usize;
    loop {
        let tree = parse(path, text)?;
        let candidates: Vec<(TextEdit, &'static str, &'static str)> = stage(tree.root_node(), text)
            .into_iter()
            .filter_map(|candidate| candidate.edit.map(|edit| (edit, candidate.code, candidate.family)))
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }
        let mut sorted = candidates;
        sorted.sort_by_key(|(edit, _, _)| (edit.span.start, edit.span.end));
        let mut selected: Vec<(TextEdit, &'static str, &'static str)> = Vec::new();
        let mut last_end = 0_usize;
        for (edit, code, family) in sorted {
            if !selected.is_empty() && edit.span.start < last_end {
                continue;
            }
            last_end = edit.span.end;
            selected.push((edit, code, family));
        }
        if selected.is_empty() {
            return Ok(());
        }
        let edits: Vec<TextEdit> = selected.iter().map(|(edit, _, _)| edit.clone()).collect();
        let next = oh_my_lint_lib_core::engine::apply_edits(text, &edits).map_err(|reason| Error::Rejected(format!("{}: failed to apply kubectl edits: {reason}", path.display())))?;
        if next == *text {
            return Ok(());
        }
        for (_, code, family) in &selected {
            applied_codes.insert((*code).to_owned());
            applied_families.insert((*family).to_owned());
        }
        *text = next;
        if !repeat {
            return Ok(());
        }
        iterations += 1;
        if iterations > 256 {
            return Err(Error::Rejected(format!("{}: kubectl field ordering did not stabilize", path.display())));
        }
    }
}

fn locate(block_span: Span, candidate: rules::Candidate) -> LocatedFinding {
    let fix = candidate.edit.map(|edit| Fix {
        edits: vec![edit],
        scope: FixScope::Local,
        safety: FixSafety::Safe,
        codes: vec![candidate.code.to_owned()],
    });
    LocatedFinding {
        block_span,
        fixable: fix.is_some(),
        finding: Finding {
            rule: candidate.family.to_owned(),
            code: Some(candidate.code.to_owned()),
            severity: Severity::Warning,
            message: candidate.message,
            span: candidate.span,
            fix,
        },
    }
}

fn parse(path: &Path, text: &str) -> Result<tree_sitter::Tree> {
    let mut parser = tree_sitter::Parser::new();
    let language: tree_sitter::Language = tree_sitter_yaml::LANGUAGE.into();
    parser
        .set_language(&language)
        .map_err(|error| Error::Unsupported(format!("{}: could not load YAML parser: {error}", path.display())))?;
    let tree = parser
        .parse(text, None)
        .ok_or_else(|| Error::Unsupported(format!("{}: could not parse Kubernetes YAML", path.display())))?;
    if tree.root_node().has_error() {
        return Err(Error::Unsupported(format!("{}: could not parse Kubernetes YAML", path.display())));
    }
    Ok(tree)
}
