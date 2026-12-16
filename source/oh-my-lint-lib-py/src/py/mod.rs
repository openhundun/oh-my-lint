//! Python 静态检查与 Ruff 格式化入口;

mod comments;
mod context;
mod format;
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

/// 一次 Python 分析的字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 无需启动宿主工具的规则说明;
pub fn rule_families() -> &'static [RuleFamily] {
    rules::FAMILIES
}

/// 用 `ruff format` 格式化整段 Python 源码; 源码只经 stdin 传入, 不打开或执行目标代码;
pub fn format(path: &Path, text: &str) -> Result<String> {
    format::format(path, text)
}

/// 用 Ruff parser 解析并执行 Python 自有规则; 解析失败时返回错误;
pub fn analyze(path: &Path, text: &str) -> Result<Analysis> {
    let parsed = context::ParsedPython::parse(path, text)?;
    let context = context::Context { path, text, module: parsed.module(), tokens: parsed.tokens() };
    let block_span = Span::new(0, text.len());
    let findings = rules::check(&context)
        .into_iter()
        .map(|finding| LocatedFinding { block_span, fixable: finding.fix.is_some(), finding })
        .collect();
    Ok(Analysis { findings })
}

/// 修复预览; 当前 Python 自有规则均为 check-only, 保留原文;
#[derive(Debug)]
pub struct FixResult<'a> {
    pub text: Cow<'a, str>,
    pub applied: Vec<String>,
    pub applied_codes: Vec<String>,
    pub remaining: Vec<LocatedFinding>,
}

pub fn fix<'a>(path: &Path, text: &'a str) -> Result<FixResult<'a>> {
    let analysis = analyze(path, text)?;
    Ok(FixResult {
        text: Cow::Borrowed(text),
        applied: Vec::new(),
        applied_codes: Vec::new(),
        remaining: analysis.findings,
    })
}
