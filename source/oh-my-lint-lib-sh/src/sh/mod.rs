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
    use oh_my_lint_lib_core::engine::LocatedFinding;
    use std::path::Path;
    fn codes(source: &str) -> Vec<String> {
        analyze(Path::new("script.sh"), source, None)
            .expect("analyze")
            .findings
            .into_iter()
            .map(|located| located.finding.code.expect("rule code"))
            .collect()
    }
    fn var_ref_findings<'a>(text: &'a str, findings: &[LocatedFinding]) -> Vec<(bool, &'a str)> {
        findings
            .iter()
            .filter(|located| located.finding.code.as_deref() == Some("sh-var-ref"))
            .map(|located| {
                assert_eq!(located.finding.rule, "sh-structure");
                (located.fixable, &text[located.finding.span.start..located.finding.span.end])
            })
            .collect()
    }
    fn var_refs(source: &str, hint: Option<Dialect>) -> Vec<(bool, &str)> {
        let analysis = analyze(Path::new("script.sh"), source, hint).expect("analyze");
        var_ref_findings(source, &analysis.findings)
    }
    fn assert_rule_check_only(source: &str, hint: Option<Dialect>, rule: &str, code: &str, expected: usize) {
        let analysis = analyze(Path::new("script.sh"), source, hint).expect("analyze");
        let target: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some(code)).collect();
        assert_eq!(target.len(), expected, "{code}: {:?}", analysis.findings);
        assert!(target.iter().all(|located| located.finding.rule == rule && !located.fixable), "{code}: {:?}", target);
        let result = fix(Path::new("script.sh"), source, hint).expect("fix");
        assert_eq!(result.text, source);
        assert!(result.applied.is_empty(), "{code}: {:?}", result.applied);
        assert!(result.applied_codes.is_empty(), "{code}: {:?}", result.applied_codes);
        let remaining: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some(code)).collect();
        assert_eq!(remaining.len(), expected);
        assert!(remaining.iter().all(|located| located.finding.rule == rule && !located.fixable));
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
        let source = "set -eu\nreadonly ARG_PATH=\"${1:-}\"\nreadonly ARG_P2=\"${2:-}\"\nreadonly ARG_P4=\"${3:-}\"\nfunction show() {\n    local arg_from=\"${1:-}\"\n    echo \"${arg_from}\"\n    local arg_p2=\"${2:-}\"\n    echo \"${10}\"\n}\nshow \"${ARG_PATH}\" \"${2}\"\n";
        assert_eq!(codes(source), ["sh-script-args", "sh-function-args", "sh-function-args", "sh-script-args"]);
    }
    #[test]
    fn flags_variadic_reads_and_positional_replacement() {
        let source = "#!/usr/bin/env bash\nfunction f() {\n    echo \"$@\" \"${*}\"\n    builtin shift\n    command set -e -- a\n    set alpha beta\n}\n";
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
    fn folds_ordinary_command_arguments_from_the_first_option() {
        let message = |source: &str| analyze(Path::new("script.sh"), source, None).expect("analyze").findings[0].finding.message.clone();
        assert!(codes("retry 5 \"${git}\" \"fetch\" \"${progress[@]}\" \"--force\" \"origin\"\n").is_empty());
        assert!(codes("retry 5 \"${git}\" \"fetch\" \"${progress[@]}\" \"--force\" \"--tags\" \"origin\"\n").is_empty());
        assert!(codes("execute \"${git}\" config \"--bool\" \"fetch.prune\" \"true\"\n").is_empty());
        assert!(codes("execute \"${git}\" config \"remote.origin.url\" \"${remote}\"\n").is_empty());
        assert!(codes("sleep 1 \"a\" \"b\" \"c\" \"d\"\n").is_empty());
        assert!(codes("printf '%s\\n' \"${a}\" \"${b}\"\n").is_empty());
        let spaced = "execute \"${git}\" checkout \\\n    \"--quiet\" \\\n    \"--force\" \\\n    \"-B\" \"stable\"\n";
        assert!(codes(spaced).is_empty());
        let packed = "execute \"${git}\" checkout \"--quiet\" \"--force\" \"-B\" \"stable\"\n";
        assert_eq!(codes(packed), ["sh-command-fold"]);
        assert_eq!(message(packed), "keep the call prefix on the first line and each option group on its own line");
        let partial = "execute \"${git}\" checkout \"--quiet\" \\\n    \"--force\" \"-B\" \"stable\"\n";
        assert_eq!(codes(partial), ["sh-command-fold"]);
        let split_prefix = "echo \"a\" \\\n    \"b\"\n";
        assert_eq!(codes(split_prefix), ["sh-command-fold"]);
        assert_eq!(message(split_prefix), "keep up to three argument groups on one line");
        assert!(codes("printf '%s\\n' \"${a}\" \"line1\nline2\" \"${b}\"\n").is_empty());
        assert!(codes("\"${cmd}\" \"a\" \"b\" \"c\" \"d\" \"e\" \"f\"\n").is_empty());
        assert!(codes("\"$(printf a)\" \"x\" \"y\" \"z\" \"w\" \"v\"\n").is_empty());
        let read_packed = "IFS='' read -r -n 1 -d '' \"${path}\"\n";
        assert_eq!(codes(read_packed), ["sh-command-fold"]);
        assert_eq!(message(read_packed), "keep the call prefix on the first line and each option group on its own line");
        assert!(codes("IFS='' read \\\n    -r \\\n    -n 1 \\\n    -d '' \"${path}\"\n").is_empty());
        assert_eq!(codes("IFS='' read -r \\\n    -n 1 \\\n    -d '' \"${path}\"\n"), ["sh-command-fold"]);
        assert!(codes("grep -E \"pattern\" -q \"${file}\"\n").is_empty());
        assert!(codes("echo a b c d\n").is_empty());
        assert!(codes("sleep 1s \"a\" \"b\" \"c\" \"d\"\n").is_empty());
        assert!(codes("echo \"a\" \"b\" \"c\" \"d\" -- \"e\"\n").is_empty());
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
    #[test]
    fn quotes_plain_bash_assignment_data_with_crlf_utf8_and_comment_boundaries() {
        let source = concat!(
            "REQUIRED_RUBY_VERSION=3.4\r\n",
            "local TAG=alpha_1\r\n",
            "readonly DATA=/tmp/数据.txt\r\n",
            "export APP_ENV=prod\r\n",
            "declare MODE=fast\r\n",
            "APP_MODE=prod APP_ENV=fast printf '%s\\n' plain \"${APP_ENV}\" # keep=raw\r\n",
            "MAP[2]=index_val\r\n",
            "APPEND+=tail_val\r\n",
            "LIST=(one \"two\" 3.4)\r\n",
            "LIST+=(x-y)\r\n",
            "EMPTY=\r\n",
            "local NO_VALUE\r\n",
            "readonly QUOTED_ONE='one'\r\n",
            "export QUOTED_TWO=\"two\"\r\n",
            "GLOB=*.txt\r\n",
            "TILDE=~/bin\r\n",
            "BRACE=a{b,c}\r\n",
            "BACKSLASH=foo\\ bar\r\n",
        );
        let expected = concat!(
            "REQUIRED_RUBY_VERSION=\"3.4\"\r\n",
            "local TAG=\"alpha_1\"\r\n",
            "readonly DATA=\"/tmp/数据.txt\"\r\n",
            "export APP_ENV=\"prod\"\r\n",
            "declare MODE=\"fast\"\r\n",
            "APP_MODE=\"prod\" APP_ENV=\"fast\" printf '%s\\n' plain \"${APP_ENV}\" # keep=raw\r\n",
            "MAP[2]=\"index_val\"\r\n",
            "APPEND+=\"tail_val\"\r\n",
            "LIST=(\"one\" \"two\" \"3.4\")\r\n",
            "LIST+=(\"x-y\")\r\n",
            "EMPTY=\"\"\r\n",
            "local NO_VALUE\r\n",
            "readonly QUOTED_ONE='one'\r\n",
            "export QUOTED_TWO=\"two\"\r\n",
            "GLOB=*.txt\r\n",
            "TILDE=~/bin\r\n",
            "BRACE=a{b,c}\r\n",
            "BACKSLASH=foo\\ bar\r\n",
        );
        let analysis = analyze(Path::new("script.sh"), source, None).expect("analyze bash assignments");
        let quote: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(quote.len(), 13);
        assert!(quote.iter().all(|located| located.finding.rule == "sh-structure" && located.fixable));
        let spans: Vec<_> = quote.iter().map(|located| &source[located.finding.span.start..located.finding.span.end]).collect();
        assert_eq!(
            spans,
            ["3.4", "alpha_1", "/tmp/数据.txt", "prod", "fast", "prod", "fast", "index_val", "tail_val", "one", "3.4", "x-y", ""]
        );
        let result = fix(Path::new("script.sh"), source, None).expect("fix bash assignments");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied, ["sh-structure"]);
        assert_eq!(result.applied_codes, ["sh-quote-data"]);
        assert!(result.remaining.iter().all(|located| located.finding.code.as_deref() != Some("sh-quote-data")));
    }
    #[test]
    fn quotes_plain_zsh_scalar_data_and_checks_array_elements() {
        let source = concat!(
            "PLAIN=release-1.2+build,3:4%5@host\n",
            "typeset ZTAG=zsh_1\n",
            "declare ZDECL=zdecl\n",
            "readonly ZDATA=/tmp/数据\n",
            "local ZLOCAL=loc\n",
            "export ZENV=env\n",
            "print plain \"${PLAIN}\" # keep=raw\n",
            "ZMAP[1]=zval\n",
            "ZAPPEND+=ztail\n",
            "ZLIST=(zplain \"zkept\" 3.5)\n",
            "ZLIST+=(z-more)\n",
            "ZEMPTY=\n",
            "typeset NO_Z\n",
            "ZQUOTED='one'\n",
            "ZGLOB=*.zsh\n",
            "ZTILDE=~/zsh\n",
            "ZBRACE={a,b}\n",
            "ZBACK=x\\ y\n",
            "ZEQ==ls\n",
        );
        let expected = concat!(
            "PLAIN=\"release-1.2+build,3:4%5@host\"\n",
            "typeset ZTAG=\"zsh_1\"\n",
            "declare ZDECL=\"zdecl\"\n",
            "readonly ZDATA=\"/tmp/数据\"\n",
            "local ZLOCAL=\"loc\"\n",
            "export ZENV=\"env\"\n",
            "print plain \"${PLAIN}\" # keep=raw\n",
            "ZMAP[1]=\"zval\"\n",
            "ZAPPEND+=\"ztail\"\n",
            "ZLIST=(zplain \"zkept\" 3.5)\n",
            "ZLIST+=(z-more)\n",
            "ZEMPTY=\"\"\n",
            "typeset NO_Z\n",
            "ZQUOTED='one'\n",
            "ZGLOB=*.zsh\n",
            "ZTILDE=~/zsh\n",
            "ZBRACE={a,b}\n",
            "ZBACK=x\\ y\n",
            "ZEQ==ls\n",
        );
        let analysis = analyze(Path::new("script.sh"), source, Some(Dialect::Zsh)).expect("analyze zsh assignments");
        let quote: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(quote.len(), 12);
        assert!(quote.iter().all(|located| located.finding.rule == "sh-structure"));
        let diagnostics: Vec<_> = quote.iter().map(|located| (&source[located.finding.span.start..located.finding.span.end], located.fixable)).collect();
        assert_eq!(
            diagnostics,
            [
                ("release-1.2+build,3:4%5@host", true),
                ("zsh_1", true),
                ("zdecl", true),
                ("/tmp/数据", true),
                ("loc", true),
                ("env", true),
                ("zval", true),
                ("ztail", true),
                ("zplain", false),
                ("3.5", false),
                ("z-more", false),
                ("", true)
            ]
        );
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Zsh)).expect("fix zsh assignments");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied, ["sh-structure"]);
        assert_eq!(result.applied_codes, ["sh-quote-data"]);
        let remaining: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        let remaining_spans: Vec<_> = remaining.iter().map(|located| &result.text[located.finding.span.start..located.finding.span.end]).collect();
        assert_eq!(remaining_spans, ["zplain", "3.5", "z-more"]);
        assert!(remaining.iter().all(|located| located.finding.rule == "sh-structure" && !located.fixable));
    }
    #[test]
    fn quotes_dynamic_assignments_and_keeps_nested_heredoc_and_zsh_values() {
        let dynamic = concat!(
            "PARAM=$value printf ok\n",
            "PARAM_PREFIX=prefix-$value\n",
            "CMD=$(printf ok)\n",
            "CMD_PREFIX=prefix-$(printf ok)\n",
            "ARITH=$((1 + 2))\n",
            "ARITH_PREFIX=prefix-$((1 + 2))\n",
        );
        let expected = concat!(
            "PARAM=\"${value}\" printf ok\n",
            "PARAM_PREFIX=\"prefix-${value}\"\n",
            "CMD=\"$(printf ok)\"\n",
            "CMD_PREFIX=\"prefix-$(printf ok)\"\n",
            "ARITH=\"$((1 + 2))\"\n",
            "ARITH_PREFIX=\"prefix-$((1 + 2))\"\n",
        );
        let analysis = analyze(Path::new("script.sh"), dynamic, None).expect("analyze dynamic assignments");
        let quote: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(quote.len(), 6);
        assert!(quote.iter().all(|located| located.finding.rule == "sh-structure"));
        assert_eq!(quote.iter().filter(|located| located.fixable).count(), 5);
        let spans: Vec<_> = quote.iter().map(|located| &dynamic[located.finding.span.start..located.finding.span.end]).collect();
        assert_eq!(spans, ["$value", "prefix-$value", "$(printf ok)", "prefix-$(printf ok)", "$((1 + 2))", "prefix-$((1 + 2))"]);
        let result = fix(Path::new("script.sh"), dynamic, None).expect("fix dynamic assignments");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied_codes, ["sh-quote-data", "sh-var-ref"]);
        assert!(
            result.remaining.iter().all(|located| located.finding.code.as_deref() != Some("sh-quote-data")),
            "{:?}",
            result.remaining
        );
        let again = fix(Path::new("script.sh"), &result.text, None).expect("second fix");
        assert_eq!(again.text, expected);
        assert!(again.applied_codes.is_empty());
        let zsh = "ZQ=${(q)word}\nZQ_MIXED=prefix-${(q)word}-suffix\n";
        let analysis = analyze(Path::new("script.sh"), zsh, Some(Dialect::Zsh)).expect("analyze zsh dynamic assignments");
        let quote: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(quote.len(), 2);
        assert!(quote.iter().all(|located| located.finding.rule == "sh-structure" && !located.fixable));
        let result = fix(Path::new("script.sh"), zsh, Some(Dialect::Zsh)).expect("check zsh dynamic assignments");
        assert_eq!(result.text, zsh);
        assert!(result.applied_codes.is_empty());
        let remaining: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|located| !located.fixable));
        let nested = concat!(
            "cat <<EOF\n",
            "literal=plain\n",
            "$(INNER=1 echo hi)\n",
            "EOF\n",
            "cat <<'EOF'\n",
            "QUOTED=still_literal\n",
            "EOF\n",
            "printf '%s\\n' `BACK=2`\n",
        );
        let analysis = analyze(Path::new("script.sh"), nested, None).expect("analyze nested assignments");
        let quote: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(quote.len(), 2);
        assert!(quote.iter().all(|located| located.finding.rule == "sh-structure" && !located.fixable));
        let spans: Vec<_> = quote.iter().map(|located| &nested[located.finding.span.start..located.finding.span.end]).collect();
        assert_eq!(spans, ["1", "2"]);
        let result = fix(Path::new("script.sh"), nested, None).expect("check nested assignments");
        assert_eq!(result.text, nested);
        assert!(result.applied.is_empty());
        assert!(result.applied_codes.is_empty());
        let remaining: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some("sh-quote-data")).collect();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|located| !located.fixable));
    }
    #[test]
    fn braces_quoted_variable_references_without_changing_utf8_or_crlf() {
        let source = "printf '%s\\n' \"pré-$name\" \"数据-$value\"\r\n";
        let expected = "printf '%s\\n' \"pré-${name}\" \"数据-${value}\"\r\n";
        for (path, hint) in [("script.sh", None), (".zshrc", Some(Dialect::Zsh))] {
            assert_eq!(var_refs(source, hint), [(true, "$name"), (true, "$value")]);
            let result = fix(Path::new(path), source, hint).expect("fix quoted refs");
            assert_eq!(result.text, expected);
            assert_eq!(result.applied_codes, ["sh-var-ref"]);
            assert!(result.remaining.is_empty(), "{:?}", result.remaining);
            let again = fix(Path::new(path), &result.text, hint).expect("second fix");
            assert_eq!(again.text, result.text);
            assert!(again.applied_codes.is_empty());
        }
    }
    #[test]
    fn resets_quote_context_in_command_and_process_substitution() {
        let source = "printf '%s\\n' '$(echo \"$literal\")' \"$(echo \"$nested\")\" \"$(echo $inner)\" <(printf '%s' \"$proc\")\n";
        let expected = "printf '%s\\n' '$(echo \"$literal\")' \"$(echo \"${nested}\")\" \"$(echo ${inner})\" <(printf '%s' \"${proc}\")\n";
        assert_eq!(var_refs(source, None), vec![(true, "$nested"), (true, "$inner"), (true, "$proc")]);
        let result = fix(Path::new("script.sh"), source, None).expect("fix nested refs");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied, ["sh-structure"]);
        assert_eq!(result.applied_codes, ["sh-var-ref"]);
        assert_eq!(result.remaining.len(), 1, "{:?}", result.remaining);
        assert_eq!(var_ref_findings(&result.text, &result.remaining), vec![(false, "${inner}")]);
        let again = fix(Path::new("script.sh"), &result.text, None).expect("second fix");
        assert_eq!(again.text, result.text);
        assert!(again.applied.is_empty());
        assert!(again.applied_codes.is_empty());
        assert_eq!(var_ref_findings(&again.text, &again.remaining), vec![(false, "${inner}")]);
    }
    #[test]
    fn braces_non_scalar_assignments_and_quotes_bash_scalars() {
        let bash = "copy=prefix-$bare\ncopy_list=($bare ${naked})\nENV=$bare printf %s ${naked}\n";
        assert_eq!(var_refs(bash, Some(Dialect::Bash)), [(true, "$bare"), (false, "${naked}"), (true, "$bare"), (false, "${naked}")]);
        let result = fix(Path::new("script.sh"), bash, Some(Dialect::Bash)).expect("fix bash assignments");
        let fixed = "copy=\"prefix-${bare}\"\ncopy_list=(${bare} ${naked})\nENV=\"${bare}\" printf %s ${naked}\n";
        assert_eq!(result.text, fixed);
        assert_eq!(result.applied_codes, ["sh-quote-data", "sh-var-ref"]);
        assert_eq!(var_ref_findings(&result.text, &result.remaining), [(false, "${bare}"), (false, "${naked}"), (false, "${naked}")]);
        assert!(result.remaining.iter().all(|located| !located.fixable), "{:?}", result.remaining);
        let again = fix(Path::new("script.sh"), fixed, Some(Dialect::Bash)).expect("second fix");
        assert_eq!(again.text, fixed);
        assert!(again.applied_codes.is_empty());
        let zsh = "zcopy=$bare\nzbraced=${naked}\nzmix=prefix-${naked}\nzlist=($bare ${naked})\n";
        assert_eq!(var_refs(zsh, Some(Dialect::Zsh)), [(true, "$bare"), (true, "$bare"), (false, "${naked}")]);
        let result = fix(Path::new(".zshrc"), zsh, Some(Dialect::Zsh)).expect("fix zsh assignments");
        let fixed = "zcopy=${bare}\nzbraced=${naked}\nzmix=prefix-${naked}\nzlist=(${bare} ${naked})\n";
        assert_eq!(result.text, fixed);
        assert_eq!(result.applied_codes, ["sh-var-ref"]);
        assert_eq!(var_ref_findings(&result.text, &result.remaining), [(false, "${bare}"), (false, "${naked}")]);
        assert!(result.remaining.iter().all(|located| !located.fixable), "{:?}", result.remaining);
    }
    #[test]
    fn quotes_test_operands_and_case_selectors_but_only_braces_elsewhere() {
        let source = concat!(
            "[[ -n $group ]]\n",
            "[[ $left == $right ]]\n",
            "[[ $text =~ $regex ]]\n",
            "case $mode in ready) printf '%s\\n' \"${ok}\" ;; esac\n",
            "return $status\n",
            "! $enabled && printf '%s\\n' \"${next}\"\n",
            "code=$?\n",
            "count=$((count - 1))\n",
            "item=$(printf '%s\\n' \"$value\")\n",
        );
        let expected = concat!(
            "[[ -n \"${group}\" ]]\n",
            "[[ \"${left}\" == ${right} ]]\n",
            "[[ \"${text}\" =~ ${regex} ]]\n",
            "case \"${mode}\" in ready) printf '%s\\n' \"${ok}\" ;; esac\n",
            "return ${status}\n",
            "! ${enabled} && printf '%s\\n' \"${next}\"\n",
            "code=$?\n",
            "count=\"$((count - 1))\"\n",
            "item=\"$(printf '%s\\n' \"${value}\")\"\n",
        );
        assert_eq!(var_refs(source, None).len(), 8, "{:?}", var_refs(source, None));
        let result = fix(Path::new("script.sh"), source, None).expect("fix test operands");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied_codes, ["sh-quote-data", "sh-var-ref"]);
        assert_eq!(var_ref_findings(&result.text, &result.remaining), [(false, "${status}"), (false, "${enabled}")]);
        assert!(result.remaining.iter().all(|located| located.finding.code.as_deref() == Some("sh-var-ref")), "{:?}", result.remaining);
        let again = fix(Path::new("script.sh"), &result.text, None).expect("second fix");
        assert_eq!(again.text, expected);
        assert!(again.applied_codes.is_empty());
        let zsh = "[[ -n $group ]]\n";
        assert_eq!(var_refs(zsh, Some(Dialect::Zsh)), [(true, "$group")]);
        let result = fix(Path::new(".zshrc"), zsh, Some(Dialect::Zsh)).expect("fix zsh test operand");
        assert_eq!(result.text, "[[ -n ${group} ]]\n");
        assert_eq!(var_ref_findings(&result.text, &result.remaining), [(false, "${group}")]);
    }
    #[test]
    fn merges_nested_edits_into_one_quoted_value() {
        let source = concat!("out=$(inner=$(printf '%s\\n' \"$raw\"))\n", "pair[1]=$1$2\n");
        let expected = concat!("out=\"$(inner=\"$(printf '%s\\n' \"${raw}\")\")\"\n", "pair[1]=\"${1}${2}\"\n");
        let result = fix(Path::new("script.sh"), source, None).expect("fix nested value");
        assert_eq!(result.text, expected);
        assert_eq!(result.remaining.len(), 2, "{:?}", result.remaining);
        assert!(
            result.remaining.iter().all(|located| located.finding.code.as_deref() == Some("sh-script-args")),
            "{:?}",
            result.remaining
        );
        let again = fix(Path::new("script.sh"), &result.text, None).expect("second fix");
        assert_eq!(again.text, expected);
        assert!(again.applied_codes.is_empty());
    }
    #[test]
    fn quotes_bash_scalar_assignment_values_in_every_assignment_form() {
        let source = "copy=$x\r\ncopy_braced=${x}\ncopy_quoted=\"$x\"\ncopy_arr[1]=$x\ncopy_append+=$x\ncopy_mixed=prefix-$x\n";
        assert_eq!(var_refs(source, Some(Dialect::Bash)), [(true, "$x"), (true, "${x}"), (true, "$x"), (true, "$x"), (true, "$x")]);
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("fix bash scalar assignments");
        let expected = "copy=\"${x}\"\r\ncopy_braced=\"${x}\"\ncopy_quoted=\"${x}\"\ncopy_arr[1]=\"${x}\"\ncopy_append+=\"${x}\"\ncopy_mixed=\"prefix-${x}\"\n";
        assert_eq!(result.text, expected);
        assert_eq!(result.applied, ["sh-structure"]);
        assert_eq!(result.applied_codes, ["sh-quote-data", "sh-var-ref"]);
        assert!(var_ref_findings(&result.text, &result.remaining).is_empty(), "{:?}", result.remaining);
        let again = fix(Path::new("script.sh"), &result.text, Some(Dialect::Bash)).expect("second fix");
        assert_eq!(again.text, expected);
        assert!(again.applied.is_empty());
        assert!(again.applied_codes.is_empty());
        assert!(var_ref_findings(&again.text, &again.remaining).is_empty());
    }
    #[test]
    fn fixes_quoted_numeric_positionals_and_retains_function_argument_diagnostics() {
        let source = concat!(
            "function retry() {\n",
            "    local tries=\"$1\"\n",
            "    local n=\"$1\"\n",
            "    printf '%s\\n' \"$name\" \"$0\"\n",
            "}\n",
        );
        let expected = concat!(
            "function retry() {\n",
            "    local tries=\"${1}\"\n",
            "    local n=\"${1}\"\n",
            "    printf '%s\\n' \"${name}\" \"${0}\"\n",
            "}\n",
        );
        for (path, hint) in [("script.sh", Some(Dialect::Bash)), (".zshrc", Some(Dialect::Zsh))] {
            assert_eq!(var_refs(source, hint), [(true, "$1"), (true, "$1"), (true, "$name"), (true, "$0")]);
            let result = fix(Path::new(path), source, hint).expect("fix quoted positional refs");
            assert_eq!(result.text, expected);
            assert_eq!(result.applied, ["sh-structure"]);
            assert_eq!(result.applied_codes, ["sh-var-ref"]);
            let positional: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some("sh-function-args")).collect();
            assert_eq!(positional.len(), 2);
            assert!(positional.iter().all(|located| located.finding.rule == "sh-args" && !located.fixable));
            let spans: Vec<_> = positional.iter().map(|located| &result.text[located.finding.span.start..located.finding.span.end]).collect();
            assert_eq!(spans, ["${1}", "${1}"]);
            assert!(var_ref_findings(&result.text, &result.remaining).is_empty());
            let again = fix(Path::new(path), &result.text, hint).expect("second fix");
            assert_eq!(again.text, result.text);
            assert!(again.applied.is_empty());
            assert!(again.applied_codes.is_empty());
        }
    }
    #[test]
    fn keeps_positional_diagnostics_across_bash_standalone_numeric_assignment_fixes() {
        let source = "VALUE=$1\nBRACED=${1}\n";
        let expected = "VALUE=\"${1}\"\nBRACED=\"${1}\"\n";
        assert_eq!(var_refs(source, Some(Dialect::Bash)), [(true, "$1"), (true, "${1}")]);
        let analysis = analyze(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("analyze standalone positional assignments");
        let before: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-script-args")).collect();
        assert_eq!(before.len(), 2);
        assert!(before.iter().all(|located| located.finding.rule == "sh-args" && !located.fixable));
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("fix standalone positional assignments");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied, ["sh-structure"]);
        assert_eq!(result.applied_codes, ["sh-var-ref"]);
        let remaining: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some("sh-script-args")).collect();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().all(|located| located.finding.rule == "sh-args" && !located.fixable));
        let spans: Vec<_> = remaining.iter().map(|located| &result.text[located.finding.span.start..located.finding.span.end]).collect();
        assert_eq!(spans, ["${1}", "${1}"]);
        assert!(var_ref_findings(&result.text, &result.remaining).is_empty());
        let again = fix(Path::new("script.sh"), &result.text, Some(Dialect::Bash)).expect("second fix");
        assert_eq!(again.text, result.text);
        assert!(again.applied.is_empty());
        assert!(again.applied_codes.is_empty());
        assert!(var_ref_findings(&again.text, &again.remaining).is_empty());
    }
    #[test]
    fn handles_numeric_digit_suffixes_in_quoted_positional_references() {
        let bash = "printf '%s\\n' \"$10\"\n";
        assert_eq!(var_refs(bash, Some(Dialect::Bash)), [(true, "$1")]);
        let result = fix(Path::new("script.sh"), bash, Some(Dialect::Bash)).expect("fix bash digit suffix");
        assert_eq!(result.text, "printf '%s\\n' \"${1}0\"\n");
        assert_eq!(result.applied_codes, ["sh-var-ref"]);
        assert!(var_ref_findings(&result.text, &result.remaining).is_empty());
        let zsh = "print \"$10\" \"$1\\\n0\"\n";
        assert_eq!(var_refs(zsh, Some(Dialect::Zsh)), [(false, "$1"), (false, "$1")]);
        assert_rule_check_only(zsh, Some(Dialect::Zsh), "sh-structure", "sh-var-ref", 2);
    }
    #[test]
    fn braces_pattern_regex_and_modifier_references_without_quotes() {
        let source = concat!(
            "case \"${subject}\" in\n",
            "    $pattern) printf '%s\\n' \"${ok}\" ;;\n",
            "    ${braced}) printf '%s\\n' \"${done}\" ;;\n",
            "esac\n",
            "[[ \"${subject}\" == $pattern ]]\n",
            "[[ \"${subject}\" != ${braced} ]]\n",
            "[[ \"${subject}\" =~ $regex ]]\n",
            "printf '%s\\n' \"${value#$prefix}\" \"${value%$suffix}\"\n",
            "printf '%s\\n' \"${value/$old/$new}\"\n",
            "printf '%s\\n' \"${value#${prefix}}\" \"${value%${suffix}}\"\n",
            "printf '%s\\n' \"${value/${old}/${new}}\"\n",
        );
        assert_eq!(
            var_refs(source, None),
            [
                (true, "$pattern"),
                (true, "$pattern"),
                (true, "$regex"),
                (true, "$prefix"),
                (true, "$suffix"),
                (true, "$old"),
                (true, "$new")
            ]
        );
        let result = fix(Path::new("script.sh"), source, None).expect("brace patterns and modifiers");
        let expected = concat!(
            "case \"${subject}\" in\n",
            "    ${pattern}) printf '%s\\n' \"${ok}\" ;;\n",
            "    ${braced}) printf '%s\\n' \"${done}\" ;;\n",
            "esac\n",
            "[[ \"${subject}\" == ${pattern} ]]\n",
            "[[ \"${subject}\" != ${braced} ]]\n",
            "[[ \"${subject}\" =~ ${regex} ]]\n",
            "printf '%s\\n' \"${value#${prefix}}\" \"${value%${suffix}}\"\n",
            "printf '%s\\n' \"${value/${old}/${new}}\"\n",
            "printf '%s\\n' \"${value#${prefix}}\" \"${value%${suffix}}\"\n",
            "printf '%s\\n' \"${value/${old}/${new}}\"\n",
        );
        assert_eq!(result.text, expected);
        assert_eq!(result.applied_codes, ["sh-var-ref"]);
        assert!(var_ref_findings(&result.text, &result.remaining).is_empty(), "{:?}", result.remaining);
        let again = fix(Path::new("script.sh"), &result.text, None).expect("second fix");
        assert_eq!(again.text, expected);
        assert!(again.applied_codes.is_empty());
    }
    #[test]
    fn skips_arithmetic_numeric_comparisons_and_non_identifiers() {
        let source = concat!(
            "printf '%s\\n' $(( $x + 1 )) \"${arr[$index]}\" \"${arr[@]:$offset:$slice}\" '${literal}' \\$escaped \"$变量\" \"${0}\" \"$$\" \"$?\" \"$#\" \"$!\" \"$-\"\n",
            "[[ $left -eq $right ]]\n",
        );
        for (path, hint) in [("script.sh", None), (".zshrc", Some(Dialect::Zsh))] {
            let analysis = analyze(Path::new(path), source, hint).expect("analyze arithmetic");
            assert!(analysis.findings.is_empty(), "{:?}", analysis.findings);
            let result = fix(Path::new(path), source, hint).expect("check arithmetic");
            assert_eq!(result.text, source);
            assert!(result.applied.is_empty());
            assert!(result.applied_codes.is_empty());
            assert!(result.remaining.is_empty(), "{:?}", result.remaining);
        }
    }
    #[test]
    fn braces_heredoc_references_and_keeps_backticks_and_translation_strings() {
        let source = concat!(
            "cat <<EOF\n",
            "$plain ${braced}\n",
            "$(printf '%s\\n' \"$nested\")\n",
            "EOF\n",
            "cat <<'EOF'\n",
            "$x $literal\n",
            "EOF\n",
            "printf '%s\\n' `echo \"$legacy\"`\n",
            "printf '%s\\n' $\"$translated\"\n",
        );
        assert_eq!(var_refs(source, None), [(true, "$plain"), (true, "$nested"), (false, "$legacy"), (false, "$translated")]);
        let result = fix(Path::new("script.sh"), source, None).expect("fix heredoc references");
        let expected = concat!(
            "cat <<EOF\n",
            "${plain} ${braced}\n",
            "$(printf '%s\\n' \"${nested}\")\n",
            "EOF\n",
            "cat <<'EOF'\n",
            "$x $literal\n",
            "EOF\n",
            "printf '%s\\n' `echo \"$legacy\"`\n",
            "printf '%s\\n' $\"$translated\"\n",
        );
        assert_eq!(result.text, expected);
        assert_eq!(result.applied_codes, ["sh-var-ref"]);
        assert_eq!(var_ref_findings(&result.text, &result.remaining), [(false, "$legacy"), (false, "$translated")]);
        assert_eq!(result.remaining.len(), 2);
        assert!(result.remaining.iter().all(|located| !located.fixable));
        let again = fix(Path::new("script.sh"), &result.text, None).expect("second fix");
        assert_eq!(again.text, expected);
        assert!(again.applied_codes.is_empty());
    }
    #[test]
    fn keeps_zsh_unbraced_modifiers_and_subscripts_check_only() {
        let source = "print \"$x:h\" \"$x[1]\" \"${x:h}\" \"${x[1]}\" \"$x\\\n:h\"\nprint $x:h $x[1]\n";
        let expected = [(false, "$x"), (false, "$x[1]"), (false, "$x"), (false, "$x"), (false, "$x[1]")];
        assert_eq!(var_refs(source, Some(Dialect::Zsh)), expected);
        let result = fix(Path::new(".zshrc"), source, Some(Dialect::Zsh)).expect("check zsh modifiers");
        assert_eq!(result.text, source);
        assert!(result.applied.is_empty());
        assert!(result.applied_codes.is_empty());
        assert_eq!(var_ref_findings(&result.text, &result.remaining), expected);
        assert_eq!(result.remaining.len(), expected.len());
        assert!(result.remaining.iter().all(|located| !located.fixable));
    }
    #[test]
    fn reports_short_circuit_jumps_but_not_nested_functions_or_substitutions() {
        let source = concat!(
            "function flow() {\n",
            "    true && return\n",
            "    false || exit\n",
            "    while true; do\n",
            "        true && break\n",
            "    done\n",
            "    for item in one two; do\n",
            "        true && continue\n",
            "    done\n",
            "    true && echo \"$(return)\"\n",
            "    false || echo 'return'\n",
            "    true && if true; then\n",
            "        return\n",
            "    fi\n",
            "    true && helper() {\n",
            "        return\n",
            "    }\n",
            "}\n",
        );
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            assert_rule_check_only(source, hint, "sh-structure", "sh-short-circuit-jump", 5);
        }
        let clean = concat!(
            "function flow() {\n",
            "    true && echo ready\n",
            "    false || echo failed\n",
            "    if true; then\n",
            "        return\n",
            "    fi\n",
            "    while false; do\n",
            "        break\n",
            "    done\n",
            "    if false; then\n",
            "        exit\n",
            "    fi\n",
            "    for item in one two; do\n",
            "        continue\n",
            "    done\n",
            "}\n",
        );
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            assert_rule_check_only(clean, hint, "sh-structure", "sh-short-circuit-jump", 0);
        }
        assert!(codes(clean).is_empty());
    }
    #[test]
    fn reports_custom_heredoc_delimiters_and_keeps_clean_heredocs() {
        let custom = concat!("cat <<END\n", "body\n", "END\n", "cat <<'END'\n", "body\n", "END\n",);
        assert_rule_check_only(custom, None, "sh-command", "sh-heredoc-delimiter", 2);
        let clean = concat!(
            "cat <<EOF\n",
            "cat <<END\n",
            "body\n",
            "EOF\n",
            "cat <<-EOF\n",
            "\tcat <<END\n",
            "\tbody\n",
            "\tEOF\n",
            "cat <<< \"inline\"\n",
        );
        assert_rule_check_only(clean, None, "sh-command", "sh-heredoc-delimiter", 0);
        assert!(codes(clean).is_empty());
    }
    #[test]
    fn reports_eval_and_dynamic_source_paths_but_allows_static_paths() {
        let dynamic = concat!("eval \"${command}\"\n", "source \"${path}\"\n", ". \"${path}\"\n",);
        assert_rule_check_only(dynamic, None, "sh-command", "sh-no-eval-source", 3);
        let plain = "source \"$path\"\n";
        let analysis = analyze(Path::new("script.sh"), plain, None).expect("analyze plain source");
        let target: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-no-eval-source")).collect();
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].finding.rule, "sh-command");
        assert!(!target[0].fixable);
        let clean = concat!(
            "source \"/etc/profile\"\n",
            "source '/etc/profile'\n",
            ". /etc/profile\n",
            ". \"/etc/profile\"\n",
            "# eval \"${command}\"\n",
            "echo 'eval \"${command}\"'\n",
            "echo 'source \"$path\"'\n",
            "echo '. \"${path}\"'\n",
        );
        assert_rule_check_only(clean, None, "sh-command", "sh-no-eval-source", 0);
        assert!(codes(clean).is_empty());
    }
    #[test]
    fn reports_sudo_and_argumentless_cat_redirects_only() {
        let source = concat!("sudo install >file\n", "sudo install >>file\n", "cat >file\n",);
        assert_rule_check_only(source, None, "sh-command", "sh-sudo-tee", 3);
        let clean = concat!("cat <<EOF\n", "body\n", "EOF\n", "cat input >file\n",);
        assert_rule_check_only(clean, None, "sh-command", "sh-sudo-tee", 0);
        assert!(codes(clean).is_empty());
    }
    #[test]
    fn reports_unquoted_array_expansions_and_keeps_controls() {
        let source = "printf '%s\\n' $arr[@] ${arr[*]}\nprintf '%s\\n' ${arr[@]}\n";
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            let analysis = analyze(Path::new("script.sh"), source, hint).expect("analyze array refs");
            let findings: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-array-ref")).collect();
            assert_eq!(findings.len(), 4, "{:?}", analysis.findings);
            assert!(findings.iter().all(|located| located.finding.rule == "sh-structure" && !located.fixable));
            let short_offset = source.find("$arr[@]").expect("short array offset");
            assert_eq!(findings.iter().filter(|located| located.finding.span.start == short_offset).count(), 2);
            assert!(findings.iter().any(|located| &source[located.finding.span.start..located.finding.span.end] == "${arr[@]}"));
            let result = fix(Path::new("script.sh"), source, hint).expect("fix array refs");
            assert_eq!(result.text, source);
            assert_eq!(result.remaining.len(), 4);
        }
        let clean = concat!(
            "printf '%s\\n' \"${arr[@]}\" \"${arr[0]}\"\n",
            "printf '%s\\n' ${arr[0]} ${arr[i]} $((arr[0]))\n",
            "# printf '%s\\n' $arr[@] ${arr[@]} ${arr[*]}\n",
            "echo '$arr[@] ${arr[@]} ${arr[*]}'\n",
        );
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            assert_rule_check_only(clean, hint, "sh-structure", "sh-array-ref", 0);
            assert_eq!(var_refs(clean, hint), [(false, "${arr[0]}"), (false, "${arr[i]}")]);
        }
    }
    #[test]
    fn reports_declaration_followed_by_standalone_same_name_assignment() {
        let source = concat!("function configure() {\n", "    local value\n", "    value=\"${path}\"\n", "}\n",);
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            assert_rule_check_only(source, hint, "sh-structure", "sh-declare-assign", 1);
        }
        let controls = concat!(
            "function configure() {\n",
            "    local interrupted\n",
            "    echo ready\n",
            "    interrupted=\"x\"\n",
            "    local renamed\n",
            "    other=\"x\"\n",
            "    local conditional\n",
            "    if true; then\n",
            "        echo ready\n",
            "    fi\n",
            "    conditional=\"x\"\n",
            "    local branch\n",
            "    if true; then\n",
            "        branch=\"x\"\n",
            "    fi\n",
            "    local prefixed\n",
            "    prefixed=\"x\" printf '%s\\n' ok\n",
            "    local items\n",
            "    items=(\"a\")\n",
            "    local appended\n",
            "    appended+=\"x\"\n",
            "}\n",
        );
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            assert_rule_check_only(controls, hint, "sh-structure", "sh-declare-assign", 0);
        }
        assert!(codes(controls).is_empty());
    }
    #[test]
    fn accepts_packed_and_one_per_line_array_layouts_for_bash_and_zsh() {
        let source = concat!(
            "EMPTY=()\n",
            "EMPTY_LINES=(\n",
            ")\n",
            "SINGLE=(\"only\")\n",
            "SINGLE_LINES=(\n",
            "    \"only\"\n",
            ")\n",
            "PACKED=(\"one\" \"two\" \"three\")\n",
            "FOLDED=(\n",
            "    \"one\"\n",
            "    \"two\"\n",
            "    \"three\"\n",
            ")\n",
            "MULTILINE=(\n",
            "    \"line one\n",
            "line two\"\n",
            "    \"tail\"\n",
            ")\n",
        );
        for hint in [Some(Dialect::Bash), Some(Dialect::Zsh)] {
            let analysis = analyze(Path::new("script.sh"), source, hint).expect("analyze clean arrays");
            assert!(analysis.findings.is_empty(), "{hint:?}: {:?}", analysis.findings);
            let result = fix(Path::new("script.sh"), source, hint).expect("fix clean arrays");
            assert_eq!(result.text, source);
            assert!(result.applied.is_empty());
            assert!(result.applied_codes.is_empty());
        }
        let indexed = "INDEXED_PACKED=([1]=\"one\" [2]=\"two\")\nINDEXED_FOLDED=(\n    [1]=\"one\"\n    [2]=\"two\"\n)\n";
        let analysis = analyze(Path::new("script.sh"), indexed, Some(Dialect::Bash)).expect("analyze clean indexed arrays");
        assert!(analysis.findings.is_empty(), "{:?}", analysis.findings);
    }
    #[test]
    fn reports_and_fixes_mixed_bash_arrays_to_one_element_per_line() {
        let source = concat!(
            "directories=(\n",
            "    \"bin\" \"etc\" \"include\"\n",
            "    \"lib\"\n",
            ")\n",
            "packed=(\n",
            "    \"one\" \"two\"\n",
            ")\n",
            "function setup() {\n",
            "    group=(\n",
            "        \"alpha\"\n",
            "        \"beta\" \"gamma\"\n",
            "    )\n",
            "}\n",
        );
        let expected = concat!(
            "directories=(\n",
            "    \"bin\"\n",
            "    \"etc\"\n",
            "    \"include\"\n",
            "    \"lib\"\n",
            ")\n",
            "packed=(\n",
            "    \"one\"\n",
            "    \"two\"\n",
            ")\n",
            "function setup() {\n",
            "    group=(\n",
            "        \"alpha\"\n",
            "        \"beta\"\n",
            "        \"gamma\"\n",
            "    )\n",
            "}\n",
        );
        let analysis = analyze(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("analyze mixed arrays");
        let findings: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-array-fold")).collect();
        assert_eq!(findings.len(), 3, "{:?}", analysis.findings);
        assert!(findings.iter().all(|located| located.finding.rule == "sh-structure" && located.fixable), "{:?}", findings);
        let spans: Vec<_> = findings.iter().map(|located| &source[located.finding.span.start..located.finding.span.end]).collect();
        assert_eq!(
            spans,
            [
                "(\n    \"bin\" \"etc\" \"include\"\n    \"lib\"\n)",
                "(\n    \"one\" \"two\"\n)",
                "(\n        \"alpha\"\n        \"beta\" \"gamma\"\n    )",
            ]
        );
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("fix mixed arrays");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied, ["sh-structure"]);
        assert_eq!(result.applied_codes, ["sh-array-fold"]);
        assert!(result.remaining.is_empty(), "{:?}", result.remaining);
        let second = fix(Path::new("script.sh"), &result.text, Some(Dialect::Bash)).expect("second fix");
        assert_eq!(second.text, result.text);
        assert!(second.applied.is_empty());
        assert!(second.applied_codes.is_empty());
        assert!(second.remaining.is_empty(), "{:?}", second.remaining);
    }
    #[test]
    fn fixes_multiline_element_boundaries_and_preserves_content() {
        let source = concat!(
            "shared=(\n",
            "    \"line one\n",
            "line two\" \"after\"\n",
            "    \"tail\"\n",
            ")\n",
            "values=(\n",
            "    \"alpha\" \"beta\"\n",
            "    \"line one\n",
            "line two\"\n",
            ")\n",
        );
        let expected = concat!(
            "shared=(\n",
            "    \"line one\n",
            "line two\"\n",
            "    \"after\"\n",
            "    \"tail\"\n",
            ")\n",
            "values=(\n",
            "    \"alpha\"\n",
            "    \"beta\"\n",
            "    \"line one\n",
            "line two\"\n",
            ")\n",
        );
        let analysis = analyze(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("analyze multiline arrays");
        let findings: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-array-fold")).collect();
        assert_eq!(findings.len(), 2, "{:?}", analysis.findings);
        assert!(findings.iter().all(|located| located.finding.rule == "sh-structure" && located.fixable), "{:?}", findings);
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Bash)).expect("fix multiline arrays");
        assert_eq!(result.text, expected);
        assert_eq!(result.applied_codes, ["sh-array-fold"]);
        assert!(result.remaining.is_empty(), "{:?}", result.remaining);
        let second = fix(Path::new("script.sh"), &result.text, Some(Dialect::Bash)).expect("second fix");
        assert_eq!(second.text, result.text);
        assert!(second.applied_codes.is_empty());
        assert!(second.remaining.is_empty(), "{:?}", second.remaining);
    }
    #[test]
    fn keeps_zsh_mixed_arrays_check_only() {
        let source = "alias -g HASH='#'\nvalues=(\n    \"one\" HASH \"two\"\n    \"three\"\n)\n";
        let analysis = analyze(Path::new("script.sh"), source, Some(Dialect::Zsh)).expect("analyze zsh mixed arrays");
        let findings: Vec<_> = analysis.findings.iter().filter(|located| located.finding.code.as_deref() == Some("sh-array-fold")).collect();
        assert_eq!(findings.len(), 1, "{:?}", analysis.findings);
        assert_eq!(findings[0].finding.rule, "sh-structure");
        assert!(!findings[0].fixable);
        let result = fix(Path::new("script.sh"), source, Some(Dialect::Zsh)).expect("fix zsh mixed arrays");
        assert_eq!(result.text, source);
        assert!(result.applied.is_empty());
        assert!(result.applied_codes.is_empty());
        let remaining: Vec<_> = result.remaining.iter().filter(|located| located.finding.code.as_deref() == Some("sh-array-fold")).collect();
        assert_eq!(remaining.len(), 1);
        assert!(remaining.iter().all(|located| located.finding.rule == "sh-structure" && !located.fixable));
    }
    #[test]
    fn keeps_indexed_heredoc_and_commented_arrays_check_only() {
        let source = concat!(
            "indexed=(\n",
            "    [1]=\"one\" [2]=\"two\"\n",
            "    [3]=\"three\"\n",
            ")\n",
            "empty_index=(\n",
            "    [1]=\"one\" [2]=\n",
            "    [3]=\"three\"\n",
            ")\n",
            "heredoc=(\"$(cat <<EOF)\" \"after\"\n",
            "payload\n",
            "EOF\n",
            "    \"tail\")\n",
            "commented=(\n",
            "    \"one\" \"two\" # keep together\n",
            "    \"three\"\n",
            ")\n",
        );
        assert_rule_check_only(source, Some(Dialect::Bash), "sh-structure", "sh-array-fold", 4);
        let pending = "cat <<EOF && values=(\"a\" \"b\"\nEOF\n    \"c\")\n";
        assert_rule_check_only(pending, Some(Dialect::Bash), "sh-structure", "sh-array-fold", 1);
    }
    #[test]
    fn keeps_crlf_mixed_bash_arrays_check_only() {
        let source = "directories=(\r\n    \"bin\" \"etc\"\r\n    \"lib\"\r\n)\r\n";
        assert_rule_check_only(source, Some(Dialect::Bash), "sh-structure", "sh-array-fold", 1);
    }
}
