//! Python 源码静态检查、Ruff 格式化与 `pyproject.toml` 规范入口;

mod comments;
mod context;
mod format;
mod manifest;
mod rules;
mod strings;
mod structure;
mod style;

use std::borrow::Cow;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::Result;
use oh_my_lint_lib_core::span::Span;

pub use rules::RuleFamily;

/// Python 清单可选规则开关;
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Options {
    pub normalize_versions: bool,
}

/// 一次 Python 分析的字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 无需启动宿主工具的规则说明;
pub fn rule_families() -> &'static [RuleFamily] {
    rules::FAMILIES
}

/// 格式化 Python 源码或 `pyproject.toml`; Python 源码只经 stdin 调用 Ruff;
pub fn format(path: &Path, text: &str, options: &Options) -> Result<String> {
    if manifest::is_pyproject(path) {
        manifest::format_pyproject(path, text, options)
    } else {
        format::format(path, text)
    }
}

/// 解析 Python 源码或 `pyproject.toml` 并执行对应规则; 解析失败时返回错误;
pub fn analyze(path: &Path, text: &str, options: &Options) -> Result<Analysis> {
    if manifest::is_pyproject(path) {
        let findings = manifest::analyze_pyproject(path, text, options)?;
        return Ok(Analysis { findings });
    }
    let parsed = context::ParsedPython::parse(path, text)?;
    let context = context::Context { path, text, module: parsed.module(), tokens: parsed.tokens() };
    let block_span = Span::new(0, text.len());
    let findings = rules::check(&context)
        .into_iter()
        .map(|finding| LocatedFinding { block_span, fixable: finding.fix.is_some(), finding })
        .collect();
    Ok(Analysis { findings })
}

/// 修复预览; Python 源码自有规则仍 check-only, `pyproject.toml` 支持整文件修复;
#[derive(Debug)]
pub struct FixResult<'a> {
    pub text: Cow<'a, str>,
    pub applied: Vec<String>,
    pub applied_codes: Vec<String>,
    pub remaining: Vec<LocatedFinding>,
}

pub fn fix<'a>(path: &Path, text: &'a str, options: &Options) -> Result<FixResult<'a>> {
    if manifest::is_pyproject(path) {
        let fixed = manifest::fix_pyproject(path, text, options)?;
        let fixed_text = if fixed.text == text { Cow::Borrowed(text) } else { Cow::Owned(fixed.text) };
        return Ok(FixResult {
            text: fixed_text,
            applied: fixed.applied,
            applied_codes: fixed.applied_codes,
            remaining: fixed.remaining,
        });
    }
    let analysis = analyze(path, text, options)?;
    Ok(FixResult {
        text: Cow::Borrowed(text),
        applied: Vec::new(),
        applied_codes: Vec::new(),
        remaining: analysis.findings,
    })
}
