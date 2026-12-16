//! Dockerfile 静态检查，不写回文件。

mod rules;

use std::borrow::Cow;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::span::Span;

pub use rules::RuleFamily;

/// 一次 Dockerfile 分析的文件字节坐标诊断。
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 无需启动宿主工具的规则说明。
pub fn rule_families() -> &'static [RuleFamily] {
    rules::FAMILIES
}

/// 对完整 Dockerfile 源码做一次只读解析。
pub fn analyze(path: &Path, text: &str) -> Result<Analysis> {
    let tree = parse(path, text)?;
    let findings = rules::check(tree.root_node(), text);
    let block_span = Span::new(0, text.len());
    let mut located: Vec<LocatedFinding> = findings.into_iter().map(|finding| LocatedFinding { block_span, finding, fixable: false }).collect();
    located.sort_by_key(|located| located.finding.span.start);
    Ok(Analysis { findings: located })
}

/// 修复预览；当前规则全部只检查，始终借用原文。
#[derive(Debug)]
pub struct FixResult<'a> {
    pub text: Cow<'a, str>,
    pub applied: Vec<String>,
    pub applied_codes: Vec<String>,
    pub remaining: Vec<LocatedFinding>,
}

/// 返回原文与未消除的诊断；不执行写回。
pub fn fix<'a>(path: &Path, text: &'a str) -> Result<FixResult<'a>> {
    let analysis = analyze(path, text)?;
    Ok(FixResult {
        text: Cow::Borrowed(text),
        applied: Vec::new(),
        applied_codes: Vec::new(),
        remaining: analysis.findings,
    })
}

fn parse(path: &Path, text: &str) -> Result<tree_sitter::Tree> {
    let mut parser = tree_sitter::Parser::new();
    let language: tree_sitter::Language = tree_sitter_containerfile::LANGUAGE.into();
    parser
        .set_language(&language)
        .map_err(|error| Error::Unsupported(format!("{}: could not parse Dockerfile: {error}", path.display())))?;
    let tree = parser.parse(text, None).ok_or_else(|| Error::Unsupported(format!("{}: could not parse Dockerfile", path.display())))?;
    if tree.root_node().has_error() {
        return Err(Error::Unsupported(format!("{}: could not parse Dockerfile", path.display())));
    }
    Ok(tree)
}

#[cfg(test)]
mod tests;
