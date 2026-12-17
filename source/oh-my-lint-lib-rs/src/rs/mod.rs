//! Rust 语言入口: `.rs` 源码, `Cargo.toml` 清单与工具链配置文件;

mod format;
mod manifest;
mod rules;
mod source;

use std::borrow::Cow;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::Result;

pub use rules::RuleFamily;

/// Cargo 清单可选规则开关; 默认关闭, 不改变未启用项目的清单;
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Options {
    pub features: bool,
    pub default_features: bool,
    pub normalize_versions: bool,
}

/// 一次 Rust 文件分析的字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub findings: Vec<LocatedFinding>,
}

/// 整文件修复结果;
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

/// 解析 Cargo workspace 成员清单路径;
pub fn workspace_manifest_paths(path: &Path) -> Result<Vec<std::path::PathBuf>> {
    manifest::workspace_manifest_paths(path)
}

/// 判定路径是否属于 Rust 语言插件接管的配置文件;
pub fn is_toolchain_config(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    matches!(name, "rustfmt.toml" | ".rustfmt.toml" | "clippy.toml" | ".clippy.toml" | "rust-toolchain.toml" | "rust-toolchain")
        || name == "config.toml" && path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()) == Some(".cargo")
}

pub fn analyze(path: &Path, text: &str, options: &Options) -> Result<Analysis> {
    let findings = if is_manifest(path) {
        manifest::analyze_manifest(path, text, options)?
    } else if is_toolchain_config(path) {
        manifest::analyze_config(path, text)?
    } else {
        source::analyze(path, text)?
    };
    Ok(Analysis { findings })
}

pub fn fix<'a>(path: &Path, text: &'a str, options: &Options) -> Result<FixResult<'a>> {
    if is_manifest(path) {
        let fixed = manifest::fix_manifest(path, text, options)?;
        return Ok(fix_result(text, fixed.text, fixed.applied, fixed.applied_codes, fixed.remaining));
    }
    if is_toolchain_config(path) {
        let fixed = manifest::fix_config(path, text)?;
        return Ok(fix_result(text, fixed.text, fixed.applied, fixed.applied_codes, fixed.remaining));
    }
    let fixed = source::fix(path, text)?;
    Ok(fix_result(text, fixed.text, fixed.applied, fixed.applied_codes, fixed.remaining))
}

pub fn format(path: &Path, text: &str, options: &Options) -> Result<String> {
    if is_manifest(path) {
        manifest::format_manifest(path, text, options)
    } else if is_toolchain_config(path) {
        manifest::format_config(path, text)
    } else {
        format::format(path, text)
    }
}

fn fix_result<'a>(original: &'a str, fixed: String, applied: Vec<String>, applied_codes: Vec<String>, remaining: Vec<LocatedFinding>) -> FixResult<'a> {
    let text = if fixed == original { Cow::Borrowed(original) } else { Cow::Owned(fixed) };
    FixResult { text, applied, applied_codes, remaining }
}

fn is_manifest(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some("Cargo.toml")
}
