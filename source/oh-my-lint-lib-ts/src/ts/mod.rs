//! TypeScript 与 TSX 的规则检查与简单修复入口;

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

pub use rules::RuleFamily;

/// 一次 TypeScript 分析的文件字节坐标诊断;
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

/// 分析完整 TypeScript 源码;
pub fn analyze(path: &Path, text: &str) -> Result<Analysis> {
    let tree = parse(path, text)?;
    let candidates = rules::check(tree.root_node(), text);
    let block_span = Span::new(0, text.len());
    let findings = candidates.into_iter().map(|candidate| locate(block_span, candidate)).collect();
    Ok(Analysis { findings })
}

/// 修复可自动处理的对象键并返回剩余诊断;
pub fn fix<'a>(path: &Path, text: &'a str) -> Result<FixResult<'a>> {
    let tree = parse(path, text)?;
    let candidates = rules::check(tree.root_node(), text);
    let edits: Vec<TextEdit> = candidates.iter().filter_map(|candidate| candidate.edit.clone()).collect();
    if edits.is_empty() {
        let block_span = Span::new(0, text.len());
        let remaining = candidates.into_iter().map(|candidate| locate(block_span, candidate)).collect();
        return Ok(FixResult { text: Cow::Borrowed(text), applied: Vec::new(), applied_codes: Vec::new(), remaining });
    }
    let applied_families: BTreeSet<&str> = candidates.iter().filter(|candidate| candidate.edit.is_some()).map(|candidate| candidate.family).collect();
    let applied_codes: BTreeSet<&str> = candidates.iter().filter(|candidate| candidate.edit.is_some()).map(|candidate| candidate.code).collect();
    let fixed = oh_my_lint_lib_core::engine::apply_edits(text, &edits).map_err(|reason| Error::Rejected(format!("{}: failed to apply TypeScript edits: {reason}", path.display())))?;
    let remaining = analyze(path, &fixed)?.findings;
    let remaining_codes: BTreeSet<&str> = remaining.iter().filter_map(|located| located.finding.code.as_deref()).collect();
    let applied_codes: Vec<String> = applied_codes.into_iter().filter(|code| !remaining_codes.contains(code)).map(str::to_owned).collect();
    let applied: Vec<String> = applied_families.into_iter().map(str::to_owned).collect();
    Ok(FixResult { text: Cow::Owned(fixed), applied, applied_codes, remaining })
}

fn locate(block_span: Span, candidate: rules::Candidate) -> LocatedFinding {
    let fixable = candidate.edit.is_some();
    let fix = candidate.edit.map(|edit| Fix {
        edits: vec![edit],
        scope: FixScope::Local,
        safety: FixSafety::Safe,
        codes: vec![candidate.code.to_owned()],
    });
    LocatedFinding {
        block_span,
        fixable,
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
    let tsx = path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("tsx"));
    let language: tree_sitter::Language = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    };
    parser
        .set_language(&language)
        .map_err(|error| Error::Unsupported(format!("{}: could not load TypeScript parser: {error}", path.display())))?;
    let tree = parser.parse(text, None).ok_or_else(|| Error::Unsupported(format!("{}: could not parse TypeScript", path.display())))?;
    if tree.root_node().has_error() {
        return Err(Error::Unsupported(format!("{}: could not parse TypeScript", path.display())));
    }
    Ok(tree)
}
