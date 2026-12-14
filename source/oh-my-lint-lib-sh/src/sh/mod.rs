//! 使用 `shfmt` 检查 Shell 结构、打印格式化文本, 并生成局部修复候选;

mod command;
mod rules;
mod syntax;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::{Error, Result};

pub use rules::RuleFamily;
pub use syntax::Dialect;

/// 一次 Shell 分析的方言和文件字节坐标诊断;
#[derive(Debug)]
pub struct Analysis {
    pub dialect: &'static str,
    pub findings: Vec<LocatedFinding>,
}

/// 无需启动宿主工具的规则说明;
pub fn rule_families() -> &'static [RuleFamily] {
    rules::FAMILIES
}

/// 用 shfmt 打印机模式格式化整段 Shell 源码; 源码经 stdin 传入, 不打开或执行目标脚本;
/// `hint` 显式选择方言; `path` 只作为 shfmt 的诊断文件名, 不参与方言选择;
pub fn format(path: &Path, text: &str, hint: Option<Dialect>) -> Result<String> {
    let dialect = dialect_for(path, text, hint)?;
    syntax::format(path, text, dialect)
}

/// 对完整源码做一次只读解析; 工具或解析失败时返回错误;
/// `hint` 显式选择方言; `path` 只作为 shfmt 的诊断文件名, 不参与方言选择;
pub fn analyze(path: &Path, text: &str, hint: Option<Dialect>) -> Result<Analysis> {
    let dialect = dialect_for(path, text, hint)?;
    let parsed = syntax::Parsed::parse(path, text, dialect)?;
    let explicit_bash = hint == Some(Dialect::Bash) || text.lines().next() == Some("#!/usr/bin/env bash");
    let findings = rules::check(parsed.root(), text, dialect, explicit_bash).map_err(|error| Error::Unsupported(format!("{}: {error}", path.display())))?;
    let block_span = oh_my_lint_lib_core::span::Span::new(0, text.len());
    let findings = findings.into_iter().map(|finding| LocatedFinding { block_span, fixable: finding.fix.is_some(), finding }).collect();
    Ok(Analysis { dialect: dialect.name(), findings })
}

/// 修复预览; 未产生安全编辑时借用原文;
#[derive(Debug)]
pub struct FixResult<'a> {
    pub text: Cow<'a, str>,
    pub applied: Vec<String>,
    pub applied_codes: Vec<String>,
    pub remaining: Vec<LocatedFinding>,
}

/// 应用已证明安全的局部编辑; 仅在源码有变更时重新解析候选结果;
/// 候选结果用同一 `hint` 复验; `path` 只作为诊断文件名;
pub fn fix<'a>(path: &Path, text: &'a str, hint: Option<Dialect>) -> Result<FixResult<'a>> {
    let analysis = analyze(path, text, hint)?;
    if !analysis.findings.iter().any(|located| located.fixable) {
        return Ok(FixResult {
            text: Cow::Borrowed(text),
            applied: Vec::new(),
            applied_codes: Vec::new(),
            remaining: analysis.findings,
        });
    }
    let mut edits = Vec::new();
    let mut applied = BTreeSet::new();
    let mut applied_codes = BTreeSet::new();
    for located in analysis.findings {
        if let Some(fix) = located.finding.fix {
            edits.extend(fix.edits);
            applied.insert(located.finding.rule);
            applied_codes.extend(fix.codes);
        }
    }
    edits.sort_unstable_by_key(|edit| edit.span);
    let mut fixed = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut last_start = None;
    for edit in edits {
        let span = edit.span;
        if span.start < cursor || last_start == Some(span.start) || span.start > span.end || !text.is_char_boundary(span.start) || !text.is_char_boundary(span.end) {
            return Err(Error::Rejected(format!("{}: invalid or overlapping shell edit", path.display())));
        }
        fixed.push_str(&text[cursor..span.start]);
        fixed.push_str(&edit.replacement);
        cursor = span.end;
        last_start = Some(span.start);
    }
    fixed.push_str(&text[cursor..]);
    let remaining = analyze(path, &fixed, hint)?.findings;
    if remaining.iter().any(|located| located.fixable) {
        return Err(Error::Rejected(format!("{}: shell fix is not idempotent", path.display())));
    }
    Ok(FixResult {
        text: Cow::Owned(fixed),
        applied: applied.into_iter().collect(),
        applied_codes: applied_codes.into_iter().collect(),
        remaining,
    })
}

fn dialect_for(path: &Path, text: &str, hint: Option<Dialect>) -> Result<Dialect> {
    let shebang = shebang_dialect(path, text)?;
    match (hint, shebang) {
        (Some(hint), Some(found)) if hint != found => Err(oh_my_lint_lib_core::error::Error::Unsupported(format!(
            "shell dialect conflict for {}: hint selects {} but shebang selects {}",
            path.display(),
            hint.name(),
            found.name()
        ))),
        (Some(hint), _) => Ok(hint),
        (None, Some(found)) => Ok(found),
        (None, None) => Ok(Dialect::Bash),
    }
}

fn shebang_dialect(path: &Path, text: &str) -> Result<Option<Dialect>> {
    let Some(shebang) = text.lines().next().and_then(|line| line.strip_prefix("#!")) else {
        return Ok(None);
    };
    let mut words = shebang.split_ascii_whitespace();
    let program = words.next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
    let interpreter = if program == "env" {
        match words.next() {
            Some("-S") => words.next().and_then(|word| word.rsplit('/').next()),
            word => word.filter(|_| words.next().is_none()),
        }
    } else {
        Some(program)
    };
    match interpreter {
        Some("bash") => Ok(Some(Dialect::Bash)),
        Some("zsh") => Ok(Some(Dialect::Zsh)),
        _ => Err(oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: unsupported shell shebang: #!{shebang}", path.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::{Dialect, analyze, fix, format};
    use std::path::Path;
    fn codes(source: &str) -> Vec<String> {
        analyze(Path::new("script.sh"), source, None)
            .expect("analyze")
            .findings
            .into_iter()
            .map(|located| located.finding.code.expect("rule code"))
            .collect()
    }
    #[test]
    fn resolves_dialect_from_hint_and_shebang() {
        for (path, source, hint, dialect) in [
            ("script.sh", " \r\n", None, "bash"),
            (".bashrc", "echo hi\n", Some(Dialect::Bash), "bash"),
            (".bash_profile", "echo hi\n", Some(Dialect::Bash), "bash"),
            ("/home/u/.zshrc", "print hi\n", Some(Dialect::Zsh), "zsh"),
            ("dir/.zprofile", "print hi\n", Some(Dialect::Zsh), "zsh"),
            ("script.sh", "#!/usr/bin/env zsh\nprint hi\n", None, "zsh"),
            (".bash_profile", "#!/usr/bin/env zsh\nprint hi\n", None, "zsh"),
            (".zprofile", "#!/usr/bin/env bash\n", None, "bash"),
            (".bashrc", "#!/usr/bin/env bash\n", None, "bash"),
            (".zshrc", "#!/usr/bin/env zsh\n", None, "zsh"),
            ("script.sh", "#!/usr/bin/env bash\n", Some(Dialect::Bash), "bash"),
        ] {
            let analysis = analyze(Path::new(path), source, hint).expect("parse");
            assert_eq!(analysis.dialect, dialect);
            assert!(analysis.findings.is_empty(), "{analysis:?}");
        }
    }
    #[test]
    fn rejects_dialect_conflicts_and_unsupported_shebangs() {
        for (path, source, hint) in [
            ("script.sh", "#!/usr/bin/env bash\n", Some(Dialect::Zsh)),
            ("script.sh", "#!/usr/bin/env zsh\n", Some(Dialect::Bash)),
            (".bashrc", "#!/usr/bin/env zsh\n", Some(Dialect::Bash)),
            (".zshrc", "#!/usr/bin/env bash\n", Some(Dialect::Zsh)),
        ] {
            let error = analyze(Path::new(path), source, hint).expect_err("dialect conflict");
            let message = error.to_string();
            assert!(message.contains("dialect conflict"), "{message}");
            assert!(message.contains("bash") && message.contains("zsh"), "{message}");
        }
        assert!(format(Path::new("script.sh"), "#!/usr/bin/env bash\n", Some(Dialect::Zsh)).is_err());
        for (path, source) in [
            ("script.sh", "#!/bin/sh\n"),
            (".bashrc", "#!/bin/sh\n"),
            ("script.sh", "#!/usr/bin/env python3\n"),
            (".zshrc", "#!/usr/bin/env python3\n"),
        ] {
            assert!(analyze(Path::new(path), source, None).is_err(), "{path}: {source}");
        }
        assert!(analyze(Path::new("script.sh"), "#!/bin/sh\n", Some(Dialect::Bash)).is_err());
        assert_eq!(codes("#!/bin/bash\n"), ["sh-shebang"]);
    }
    #[test]
    fn misleading_diagnostic_path_cannot_switch_dialect_or_grant_fixability() {
        let source = "function show {\n    :\n}\n";
        assert_eq!(analyze(Path::new(".zshrc"), "echo hi\n", None).expect("default bash").dialect, "bash");
        assert_eq!(analyze(Path::new(".bashrc"), "#!/usr/bin/env zsh\nprint hi\n", None).expect("shebang zsh").dialect, "zsh");
        assert_eq!(analyze(Path::new(".bashrc"), "print hi\n", Some(Dialect::Zsh)).expect("hint zsh").dialect, "zsh");
        let result = fix(Path::new(".bashrc"), source, None).expect("check only");
        assert_eq!(result.text, source);
        assert!(result.applied_codes.is_empty());
        assert!(!result.remaining[0].fixable);
        assert_eq!(fix(Path::new(".zshrc"), source, Some(Dialect::Bash)).expect("hint wins").applied_codes, ["sh-function-def"]);
        let result = fix(Path::new(".bashrc"), source, Some(Dialect::Zsh)).expect("check zsh");
        assert!(result.applied_codes.is_empty());
        assert!(!result.remaining[0].fixable);
    }
    #[test]
    fn accepts_fixed_arguments_with_case_routing_and_cd() {
        let source = "#!/usr/bin/env bash\nset -euo pipefail\nreadonly ARG_CMD=\"${1:-}\"\nreadonly ARG_P2=\"${2:-.}\"\nfunction show() {\n    local arg_p1=\"${1:-.}\"\n    cd \"${arg_p1}\"\n    (cd \"${arg_p1}\" && echo \"build\")\n    printf \"%s\\n\" \"${arg_p1}\"\n}\ncase \"${ARG_CMD}\" in\nshow) show \"${ARG_P2}\" ;;\n*) echo \"USAGE: ${0} <command> [path]\" ;;\nesac\n";
        assert!(codes(source).is_empty());
    }
    #[test]
    fn rejects_positional_reads_outside_their_own_leading_capture() {
        let source = "set -eu\nreadonly ARG_PATH=\"${1:-}\"\nreadonly ARG_P2=\"${2:-}\"\nreadonly ARG_P4=\"${3:-}\"\nfunction show() {\n    local arg_from=\"${1:-}\"\n    echo \"${arg_from}\"\n    local arg_p2=\"${2:-}\"\n    echo \"${10}\"\n}\nshow \"${ARG_PATH}\" \"$2\"\n";
        assert_eq!(codes(source), ["sh-script-args", "sh-function-args", "sh-function-args", "sh-script-args"]);
    }
    #[test]
    fn flags_variadic_reads_and_positional_replacement() {
        let source = "#!/usr/bin/env bash\nfunction f() {\n    echo \"$@\" \"${*}\"\n    builtin shift\n    command set -e \"--\" a b\n    set alpha beta\n}\n";
        let analysis = analyze(Path::new("script.sh"), source, None).expect("analyze");
        let codes: Vec<_> = analysis.findings.iter().filter_map(|located| located.finding.code.as_deref()).collect();
        assert_eq!(codes, ["sh-no-variadic-args", "sh-no-variadic-args", "sh-no-shift", "sh-no-set-positional", "sh-no-set-positional"]);
        assert!(analysis.findings.iter().all(|located| !located.fixable));
        let span = analysis.findings[0].finding.span;
        assert_eq!(&source[span.start..span.end], "$@");
    }
    #[test]
    fn distinguishes_nested_syntax_from_quoted_data() {
        let source =
            "function f() {\n    echo '$@' '$*' '${1}'\n    cat << 'EOF'\n$@ shift set --\n# shellcheck disable=SC2155\nEOF\n    printf \"%s\\n\" \"${arr[@]}\"\n    cat << EOF\n展开: $@\nEOF\n}\n";
        assert_eq!(codes(source), ["sh-no-variadic-args"]);
    }
    #[test]
    fn reports_xtrace_multiple_declarations_and_bash_suppression() {
        let source = "# shellcheck shell=bash disable=SC2155\nreadonly A=\"a\" B=\"b\"\nA=\"x\" B=\"y\"\nA=\"x\" B=\"y\" echo hi\nset -ex\nset +o xtrace\nset -euo pipefail\n";
        assert_eq!(
            codes(source),
            ["sh-no-shellcheck-disable", "sh-one-var-per-line", "sh-one-var-per-line", "sh-no-xtrace", "sh-no-xtrace"]
        );
    }
    #[test]
    fn fixes_only_plain_top_level_bash_function_headers() {
        let source = "function top {\n    function nested {\n        :\n    }\n}\nother() {\n    :\n}\nfunction split\n{\n    :\n}\n";
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("fix");
        assert_eq!(result.text, source.replacen("function top {", "function top() {", 1));
        assert_eq!(result.applied_codes, ["sh-function-def"]);
        assert_eq!(result.remaining.len(), 3);
        assert!(result.remaining.iter().all(|finding| !finding.fixable));
        for (path, hint) in [("script.sh", None), (".zshrc", Some(Dialect::Zsh))] {
            let source = "function show {\n    :\n}\n";
            let result = fix(Path::new(path), source, hint).expect("check only");
            assert_eq!(result.text, source);
            assert!(result.applied_codes.is_empty());
            assert!(!result.remaining[0].fixable);
        }
        let shebang = "#!/usr/bin/env bash\nfunction show {\n    :\n}\n";
        assert_eq!(fix(Path::new("script.sh"), shebang, None).expect("fix shebang").applied_codes, ["sh-function-def"]);
    }
    #[test]
    fn checks_only_known_command_shapes() {
        assert_eq!(codes("rsync -a src dst\nrsync src dst -z -a\n"), ["sh-command-order", "sh-command-option-order"]);
        assert!(codes("rsync src dst --unknown --archive\nrsync src dst -- -a\nrsync *.txt dst -z -a\nrsync src dst -z --exclude \"*.log\" -a\nrsync src dst -z -a -z\n").is_empty());
        assert_eq!(
            codes("curl -fsSL \"https://example.com\" --header \"Content-Type: application/json\"\n"),
            ["sh-curl", "sh-curl", "sh-curl"]
        );
        assert_eq!(codes("curl \"https://example.com\"\n"), ["sh-curl"]);
        assert!(codes("curl \"https://example.com\" -fsSL -X POST -d '{}'\nunknown --z --a file\n").is_empty());
    }
    #[test]
    fn counts_option_value_groups_and_enforces_their_line_boundaries() {
        let newline = "\\\n    ";
        assert!(codes("rsync src dst\nrsync src dst -avz\nrsync src dst -a -h -v\n").is_empty());
        assert!(codes(&format!("rsync src dst {newline}--archive {newline}--exclude '*.log' {newline}--human-readable {newline}--verbose\n")).is_empty());
        assert_eq!(codes("rsync src dst -a -h -v -z\n"), ["sh-command-fold"]);
        assert_eq!(codes(&format!("rsync src dst {newline}-a -h {newline}-v -z\n")), ["sh-command-fold"]);
        assert_eq!(codes(&format!("rsync src dst {newline}-a {newline}-v\n")), ["sh-command-fold"]);
        assert_eq!(
            codes(&format!(
                "rsync src dst {newline}--archive {newline}--exclude {newline}'*.log' {newline}--human-readable {newline}--verbose\n"
            )),
            ["sh-command-fold"]
        );
    }
    #[test]
    fn formats_bash_text_through_stdin() {
        let source = "if true;then\necho  hi\nfi\n";
        let formatted = format(Path::new("script.sh"), source, None).expect("format");
        assert_eq!(formatted, "if true; then\n    echo hi\nfi\n");
        assert_eq!(format(Path::new("script.sh"), &formatted, None).expect("reformat"), formatted);
    }
    #[test]
    fn formats_zsh_text_selected_by_hint() {
        let source = "if true;then\nprint hi\nfi\n";
        assert_eq!(format(Path::new("script.sh"), source, Some(Dialect::Zsh)).expect("format"), "if true; then\n    print hi\nfi\n");
        assert_eq!(format(Path::new(".zshrc"), source, None).expect("default bash format"), "if true; then\n    print hi\nfi\n");
    }
    #[test]
    fn invalid_syntax_is_a_visible_error() {
        let error = analyze(Path::new("script.sh"), "if then\n", None).expect_err("parse failure");
        assert!(error.to_string().contains("could not parse"), "{error}");
        let error = format(Path::new("script.sh"), "if then\n", None).expect_err("format failure");
        assert!(error.to_string().contains("could not format"), "{error}");
        assert!(format(Path::new("script.sh"), "#!/usr/bin/env python3\n", None).is_err());
    }
}
