use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
fn run(args: &[&str], stdin: Option<&[u8]>) -> Output {
    run_with_path(args, stdin, None)
}
fn run_with_path(args: &[&str], stdin: Option<&[u8]>, path: Option<&OsStr>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oh-my-lint"));
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = command
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start oh-my-lint");
    if let Some(input) = stdin {
        child.stdin.take().expect("piped stdin").write_all(input).expect("write stdin");
    }
    child.wait_with_output().expect("wait for oh-my-lint")
}
struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("oh-my-lint-sh-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&path).expect("create temp dir");
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("write fixture");
        path
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
const CLEAN: &str =
    "#!/usr/bin/env bash\nset -euo pipefail\nreadonly ARG_P1=\"${1:-}\"\nfunction show() {\n    local arg_name=\"${1:-}\"\n    printf \"%s\\n\" \"${arg_name}\"\n}\nshow \"${ARG_P1}\"\n";
const VARIADIC: &str = "#!/usr/bin/env bash\necho \"$@\"\n";
#[test]
fn check_accepts_compliant_shell_and_sql_files_in_a_directory() {
    let dir = TempDir::new();
    dir.write("clean.sh", CLEAN);
    dir.write("query.sql", "select 1;\n");
    let output = run(&["check", "--dialect", "postgres", dir.path().to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("checked 2 files, 2 blocks, 0 findings"), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}
#[test]
fn directory_scan_routes_only_the_agreed_shell_filenames() {
    let dir = TempDir::new();
    for path in [".bashrc", ".bash_profile", "main.sh"] {
        dir.write(path, CLEAN);
    }
    for path in [".zshrc", ".zprofile"] {
        dir.write(path, "print hi\n");
    }
    dir.write("ignored.bash", "if then\n");
    dir.write("ignored.zsh", "if then\n");
    dir.write("query.sql", "select 1;\n");
    let output = run(&["check", dir.path().to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("checked 6 files, 6 blocks, 0 findings"), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}
#[test]
fn check_reports_shell_findings_with_shell_metadata() {
    let dir = TempDir::new();
    let script = dir.write("bad.sh", VARIADIC);
    let output = run(&["check", script.to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("sh-args sh-no-variadic-args warning:"), "{stdout}");
    assert!(stdout.contains("2:7:"), "{stdout}");
    assert!(output.stderr.is_empty(), "{output:?}");
}
#[test]
fn check_stdin_routes_shell_and_keeps_parse_errors_visible() {
    let clean = run(&["check", "--stdin", "--lang", "sh"], Some(CLEAN.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert!(String::from_utf8_lossy(&clean.stdout).contains("checked 1 files, 1 blocks, 0 findings"), "{clean:?}");
    let invalid = run(&["check", "--stdin", "--stdin-filename", "bad.sh"], Some(b"if then\n"));
    assert_eq!(invalid.status.code(), Some(2), "{invalid:?}");
    assert!(invalid.stdout.is_empty(), "{invalid:?}");
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("could not parse"), "{invalid:?}");
    assert!(!String::from_utf8_lossy(&invalid.stdout).contains("0 findings"), "{invalid:?}");
}
#[test]
fn fmt_routes_raw_sql_and_shell_stdin_text() {
    let sql = run(&["fmt", "--stdin", "--lang", "sql"], Some(b"select a from t"));
    assert_eq!(sql.status.code(), Some(0), "{sql:?}");
    assert_eq!(sql.stdout, b"select a from t;");
    let shell = run(&["fmt", "--stdin", "--lang", "sh"], Some(b"if true;then\necho  hi\nfi\n"));
    assert_eq!(shell.status.code(), Some(0), "{shell:?}");
    assert_eq!(shell.stdout, b"if true; then\n    echo hi\nfi\n");
    assert!(shell.stderr.is_empty(), "{shell:?}");
    let broken = run(&["fmt", "--stdin", "--lang", "sh"], Some(b"if then\n"));
    assert_eq!(broken.status.code(), Some(2), "{broken:?}");
    assert!(broken.stdout.is_empty(), "{broken:?}");
}
#[test]
fn fmt_applies_the_zsh_dialect_to_parameter_expansion_syntax() {
    let source = b"if true;then\nx=${(q)value}\nfi\n";
    let zsh = run(&["fmt", "--stdin", "--lang", "sh", "--dialect", "zsh"], Some(source));
    assert_eq!(zsh.status.code(), Some(0), "{zsh:?}");
    assert_eq!(zsh.stdout, b"if true; then\n    x=${(q)value}\nfi\n");
    assert!(zsh.stderr.is_empty(), "{zsh:?}");
    let bash = run(&["fmt", "--stdin", "--lang", "sh", "--dialect", "bash"], Some(source));
    assert_eq!(bash.status.code(), Some(2), "{bash:?}");
    assert!(bash.stdout.is_empty(), "{bash:?}");
    assert!(!bash.stderr.is_empty(), "{bash:?}");
}
#[test]
fn missing_shfmt_is_a_visible_tool_failure() {
    let dir = TempDir::new();
    let output = run_with_path(&["check", "--stdin", "--lang", "sh"], Some(CLEAN.as_bytes()), Some(dir.path().as_os_str()));
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("shfmt is required"), "{output:?}");
}
#[test]
fn check_reports_shebang_conflicts_instead_of_guessing() {
    let dir = TempDir::new();
    let script = dir.write(".zshrc", "#!/usr/bin/env bash\necho \"$1\"\n");
    let output = run(&["check", script.to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("dialect conflict"), "{stderr}");
}
#[test]
fn check_stdin_honors_explicit_shell_dialects_over_diagnostic_filenames() {
    let bash = run(&["check", "--stdin", "--lang", "sh", "--dialect", "bash", "--stdin-filename", ".zshrc"], Some(b"set -x\n"));
    assert_eq!(bash.status.code(), Some(1), "{bash:?}");
    let stdout = String::from_utf8_lossy(&bash.stdout);
    assert!(stdout.contains(".zshrc:1:1: sh-structure sh-no-xtrace warning:"), "{stdout}");
    assert!(bash.stderr.is_empty(), "{bash:?}");
    let zsh = run(
        &["check", "--stdin", "--lang", "sh", "--dialect", "zsh", "--stdin-filename", ".bashrc"],
        Some(b"set -x\nprint -r -- \"${(q)value}\"\n"),
    );
    assert_eq!(zsh.status.code(), Some(0), "{zsh:?}");
    assert!(String::from_utf8_lossy(&zsh.stdout).contains("checked 1 files, 1 blocks, 0 findings"), "{zsh:?}");
    assert!(zsh.stderr.is_empty(), "{zsh:?}");
}
#[test]
fn fix_stdin_honors_explicit_bash_for_a_function_header_without_a_shebang() {
    let source = "function show {\n    :\n}\n";
    let output = run(&["fix", "--stdin", "--lang", "sh", "--dialect", "bash", "--stdin-filename", "notes.txt"], Some(source.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"function show() {\n    :\n}\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("applied_codes=[\"sh-function-def\"]"), "{stderr}");
}
#[test]
fn check_stdin_reports_a_shebang_conflict_with_explicit_dialect() {
    let output = run(
        &["check", "--stdin", "--lang", "sh", "--dialect", "zsh", "--stdin-filename", "notes.txt"],
        Some(b"#!/usr/bin/env bash\nprint hi\n"),
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("dialect conflict"), "{output:?}");
}
#[test]
fn removed_shell_lang_aliases_are_rejected() {
    for lang in ["bash", "zsh", "shell"] {
        let output = run(&["check", "--stdin", "--lang", lang], None);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(!output.stderr.is_empty(), "{output:?}");
    }
}
#[test]
fn explicit_dialect_requires_a_matching_source_language() {
    let shell = run(&["check", "--stdin", "--lang", "sh", "--dialect", "postgres"], None);
    assert_eq!(shell.status.code(), Some(2), "{shell:?}");
    assert!(shell.stdout.is_empty(), "{shell:?}");
    let stderr = String::from_utf8_lossy(&shell.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("sql"), "{stderr}");
    let sql = run(&["fmt", "--stdin", "--lang", "sql", "--dialect", "zsh"], None);
    assert_eq!(sql.status.code(), Some(2), "{sql:?}");
    assert!(sql.stdout.is_empty(), "{sql:?}");
    let stderr = String::from_utf8_lossy(&sql.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("sh"), "{stderr}");
    let dir = TempDir::new();
    dir.write("clean.sh", CLEAN);
    let batch = run(&["check", "--dialect", "mysql", dir.path().to_str().expect("path")], None);
    assert_eq!(batch.status.code(), Some(2), "{batch:?}");
    assert!(batch.stdout.is_empty(), "{batch:?}");
    let stderr = String::from_utf8_lossy(&batch.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("sql"), "{stderr}");
}
#[test]
fn explicit_bash_and_zsh_files_are_rejected_as_unsupported() {
    let dir = TempDir::new();
    for name in ["bad.bash", "bad.zsh"] {
        let script = dir.write(name, VARIADIC);
        let output = run(&["check", script.to_str().expect("path")], None);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported source file"), "{output:?}");
    }
}
#[test]
fn explicit_shell_dialects_apply_to_file_inputs() {
    let dir = TempDir::new();
    let script = dir.write("zsh-only.sh", "x=\"${(q)value}\"\nprint -r -- \"${x}\"\n");
    let zsh = run(&["check", "--dialect", "zsh", script.to_str().expect("path")], None);
    assert_eq!(zsh.status.code(), Some(0), "{zsh:?}");
    assert!(String::from_utf8_lossy(&zsh.stdout).contains("checked 1 files, 1 blocks, 0 findings"), "{zsh:?}");
    assert!(zsh.stderr.is_empty(), "{zsh:?}");
    let bash = run(&["check", "--dialect", "bash", script.to_str().expect("path")], None);
    assert_eq!(bash.status.code(), Some(2), "{bash:?}");
    assert!(bash.stdout.is_empty(), "{bash:?}");
    assert!(String::from_utf8_lossy(&bash.stderr).contains("could not parse"), "{bash:?}");
}
#[test]
fn rules_and_explain_show_shell_metadata_without_running_parser() {
    let dir = TempDir::new();
    let path = Some(dir.path().as_os_str());
    let rules = run_with_path(&["rules"], None, path);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    let stdout = String::from_utf8_lossy(&rules.stdout);
    assert!(stdout.contains("sh-args"), "{stdout}");
    assert!(stdout.contains("sh-no-variadic-args"), "{stdout}");
    assert!(stdout.contains("sh-quote-data"), "{stdout}");
    assert!(stdout.contains("sh-var-ref"), "{stdout}");
    for code in [
        "sh-short-circuit-jump",
        "sh-array-ref",
        "sh-declare-assign",
        "sh-array-fold",
        "sh-heredoc-delimiter",
        "sh-no-eval-source",
        "sh-sudo-tee",
    ] {
        assert!(stdout.contains(code), "{stdout}");
    }
    let explain = run_with_path(&["explain", "sh-no-variadic-args"], None, path);
    assert_eq!(explain.status.code(), Some(0), "{explain:?}");
    let stdout = String::from_utf8_lossy(&explain.stdout);
    assert!(stdout.contains("Applies to:"), "{stdout}");
    assert!(stdout.contains("$@"), "{stdout}");
    assert!(explain.stderr.is_empty(), "{explain:?}");
    let explain_quote = run_with_path(&["explain", "sh-quote-data"], None, path);
    assert_eq!(explain_quote.status.code(), Some(0), "{explain_quote:?}");
    let stdout = String::from_utf8_lossy(&explain_quote.stdout);
    assert!(stdout.contains("sh-quote-data") && stdout.contains("Applies to:"), "{stdout}");
    assert!(explain_quote.stderr.is_empty(), "{explain_quote:?}");
    let explain_var = run_with_path(&["explain", "sh-var-ref"], None, path);
    assert_eq!(explain_var.status.code(), Some(0), "{explain_var:?}");
    let stdout = String::from_utf8_lossy(&explain_var.stdout);
    assert!(stdout.contains("sh-var-ref") && stdout.contains("Applies to:"), "{stdout}");
    assert!(explain_var.stderr.is_empty(), "{explain_var:?}");
    let explain_eval = run_with_path(&["explain", "sh-no-eval-source"], None, path);
    assert_eq!(explain_eval.status.code(), Some(0), "{explain_eval:?}");
    let stdout = String::from_utf8_lossy(&explain_eval.stdout);
    assert!(stdout.contains("sh-no-eval-source") && stdout.contains("Applies to:"), "{stdout}");
    assert!(explain_eval.stderr.is_empty(), "{explain_eval:?}");
    let explain_array = run_with_path(&["explain", "sh-array-fold"], None, path);
    assert_eq!(explain_array.status.code(), Some(0), "{explain_array:?}");
    let stdout = String::from_utf8_lossy(&explain_array.stdout);
    assert!(stdout.contains("sh-array-fold") && stdout.contains("Applies to:"), "{stdout}");
    assert!(explain_array.stderr.is_empty(), "{explain_array:?}");
}
#[test]
fn check_stdin_reports_check_only_structure_and_command_rules() {
    let source = b"function setup() {\n    local out\n    out=\"value\"\n    false || return 1\n    printf '%s\\n' ${items[@]}\n}\ncat <<END\nliteral\nEND\neval \"${payload}\"\ncat > /etc/app.conf\n";
    let checked = run(&["check", "--stdin", "--lang", "sh", "--json"], Some(source));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings array");
    let expected = [
        ("sh-declare-assign", "sh-structure"),
        ("sh-short-circuit-jump", "sh-structure"),
        ("sh-array-ref", "sh-structure"),
        ("sh-heredoc-delimiter", "sh-command"),
        ("sh-no-eval-source", "sh-command"),
        ("sh-sudo-tee", "sh-command"),
    ];
    assert_eq!(findings.len(), expected.len(), "{body}");
    for (code, rule) in expected {
        let matched: Vec<_> = findings.iter().filter(|finding| finding["code"] == code).collect();
        assert_eq!(matched.len(), 1, "{body}");
        assert_eq!(matched[0]["rule"], rule, "{body}");
        assert_eq!(matched[0]["fixable"], false, "{body}");
    }
    let fixed = run(&["fix", "--stdin", "--lang", "sh"], Some(source));
    assert_eq!(fixed.status.code(), Some(1), "{fixed:?}");
    assert_eq!(fixed.stdout, source);
    let stderr = String::from_utf8_lossy(&fixed.stderr);
    for (code, _) in expected {
        assert!(stderr.contains(code), "{stderr}");
    }
}
#[test]
fn fix_stdin_preserves_nonfixable_and_clean_shell_source() {
    let output = run(&["fix", "--stdin", "--stdin-filename", "stdin.sh"], Some(VARIADIC.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, VARIADIC.as_bytes());
    assert!(String::from_utf8_lossy(&output.stderr).contains("sh-no-variadic-args"), "{output:?}");
    let clean = run(&["fix", "--stdin", "--lang", "sh"], Some(CLEAN.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, CLEAN.as_bytes());
    assert!(clean.stderr.is_empty(), "{clean:?}");
}
#[test]
fn fix_stdin_keeps_original_source_when_parsing_fails() {
    let output = run(&["fix", "--stdin", "--stdin-filename", "bad.sh"], Some(b"if then\n"));
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(output.stdout, b"if then\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("could not parse"), "{output:?}");
}
#[test]
fn fix_rejects_shell_ranges_and_does_not_write_files() {
    let range = run(&["fix", "--stdin", "--stdin-filename", "stdin.sh", "--range", "1:1-1:2"], Some(VARIADIC.as_bytes()));
    assert_eq!(range.status.code(), Some(2), "{range:?}");
    assert!(range.stdout.is_empty(), "{range:?}");
    assert!(String::from_utf8_lossy(&range.stderr).contains("range is not supported"), "{range:?}");
    let dir = TempDir::new();
    let script = dir.write("bad.sh", VARIADIC);
    let output = run(&["fix", "--file", script.to_str().expect("path"), "--write"], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(std::fs::read_to_string(&script).expect("read fixture"), VARIADIC);
    assert!(String::from_utf8_lossy(&output.stdout).contains("skipped"), "{output:?}");
}
#[test]
fn fix_previews_and_rechecks_only_the_function_header_edit() {
    let source = "#!/usr/bin/env bash\nfunction show {\r\n    cat << 'EOF'\r\n✓ $@ function nope {\r\nEOF\r\n}\r\n\n";
    let fixed = source.replacen("function show {", "function show() {", 1);
    let json = run(&["fix", "--stdin", "--lang", "sh", "--dialect", "bash", "--json"], Some(source.as_bytes()));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON preview");
    assert_eq!(body[0]["fixed_text"], fixed);
    assert_eq!(body[0]["applied_codes"], serde_json::json!(["sh-function-def"]));
    assert_eq!(body[0]["remaining"], serde_json::json!([]));
    let diff = run(&["fix", "--stdin", "--lang", "sh", "--dialect", "bash", "--diff"], Some(source.as_bytes()));
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    assert!(String::from_utf8_lossy(&diff.stdout).contains("+function show() {"));
    let dry = run(&["fix", "--stdin", "--lang", "sh", "--dialect", "bash", "--dry-run"], Some(source.as_bytes()));
    assert_eq!(dry.status.code(), Some(1), "{dry:?}");
    assert_eq!(dry.stdout, fixed.as_bytes());
    let first = run(&["fix", "--stdin", "--lang", "sh", "--dialect", "bash"], Some(source.as_bytes()));
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, fixed.as_bytes());
    let second = run(&["fix", "--stdin", "--lang", "sh", "--dialect", "bash"], Some(&first.stdout));
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(second.stdout, first.stdout);
    assert!(second.stderr.is_empty(), "{second:?}");
}
#[test]
fn fix_stdin_folds_bash_array_elements_to_one_per_line() {
    let source = b"#!/usr/bin/env bash\ndirectories=(bin \"etc\"\n    \"lib\")\n";
    let fixed = b"#!/usr/bin/env bash\ndirectories=(\n    \"bin\"\n    \"etc\"\n    \"lib\"\n)\n";
    let checked = run(&["check", "--stdin", "--lang", "sh", "--json"], Some(source));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 2, "{body}");
    assert_eq!(findings[0]["rule"], "sh-structure", "{body}");
    assert_eq!(findings[0]["code"], "sh-array-fold", "{body}");
    assert_eq!(findings[0]["line"], 2, "{body}");
    assert_eq!(findings[0]["column"], 13, "{body}");
    assert_eq!(findings[0]["fixable"], true, "{body}");
    assert_eq!(findings[1]["code"], "sh-quote-data", "{body}");
    assert_eq!(findings[1]["fixable"], true, "{body}");
    let first = run(&["fix", "--stdin", "--lang", "sh"], Some(source));
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, fixed);
    assert!(String::from_utf8_lossy(&first.stderr).contains("applied_codes=[\"sh-array-fold\", \"sh-quote-data\"]"), "{first:?}");
    let second = run(&["fix", "--stdin", "--lang", "sh"], Some(&first.stdout));
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(second.stdout, fixed);
    assert!(second.stderr.is_empty(), "{second:?}");
}
#[test]
fn fix_quotes_plain_assignment_data_without_losing_trailing_comments() {
    let dir = TempDir::new();
    let source = "#!/usr/bin/env bash\nREQUIRED_RUBY_VERSION=3.4 # Homebrew formula requires Ruby 3.4\n";
    let fixed = "#!/usr/bin/env bash\nREQUIRED_RUBY_VERSION=\"3.4\" # Homebrew formula requires Ruby 3.4\n";
    let script = dir.write("formula.sh", source);
    let path = script.to_str().expect("path");
    let checked = run(&["check", "--json", path], None);
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 1}), "{body}");
    let findings = body["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 1, "{body}");
    assert_eq!(findings[0]["rule"], "sh-structure", "{body}");
    assert_eq!(findings[0]["code"], "sh-quote-data", "{body}");
    assert_eq!(findings[0]["line"], 2, "{body}");
    assert_eq!(findings[0]["fixable"], true, "{body}");
    let dry = run(&["fix", "--dry-run", "--diff", "--file", path], None);
    assert_eq!(dry.status.code(), Some(1), "{dry:?}");
    let patch = String::from_utf8_lossy(&dry.stdout);
    assert!(patch.contains("-REQUIRED_RUBY_VERSION=3.4 # Homebrew formula requires Ruby 3.4\n"), "{patch}");
    assert!(patch.contains("+REQUIRED_RUBY_VERSION=\"3.4\" # Homebrew formula requires Ruby 3.4\n"), "{patch}");
    assert!(String::from_utf8_lossy(&dry.stderr).contains("applied_codes=[\"sh-quote-data\"]"), "{dry:?}");
    assert_eq!(std::fs::read_to_string(&script).expect("unchanged file"), source);
    let written = run(&["fix", "--write", "--file", path], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert!(String::from_utf8_lossy(&written.stdout).contains("applied_codes=[\"sh-quote-data\"]"), "{written:?}");
    assert!(written.stderr.is_empty(), "{written:?}");
    assert_eq!(std::fs::read_to_string(&script).expect("fixed file"), fixed);
    let rechecked = run(&["check", "--json", path], None);
    assert_eq!(rechecked.status.code(), Some(0), "{rechecked:?}");
    let after: serde_json::Value = serde_json::from_slice(&rechecked.stdout).expect("check JSON");
    assert_eq!(after["summary"]["findings"], 0, "{after}");
    assert_eq!(after["findings"], serde_json::json!([]), "{after}");
}
#[test]
fn quotes_dynamic_assignment_rhs() {
    let source = b"#!/usr/bin/env bash\nREQUIRED_RUBY_VERSION=${RUBY_VERSION:-3.4}\n";
    let expected = b"#!/usr/bin/env bash\nREQUIRED_RUBY_VERSION=\"${RUBY_VERSION:-3.4}\"\n";
    let checked = run(&["check", "--stdin", "--lang", "sh", "--json"], Some(source));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["findings"].as_array().expect("findings array").len(), 1, "{body}");
    assert_eq!(body["findings"][0]["code"], "sh-quote-data", "{body}");
    assert_eq!(body["findings"][0]["fixable"], true, "{body}");
    let fixed = run(&["fix", "--stdin", "--lang", "sh"], Some(source));
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert_eq!(fixed.stdout, expected);
    let rechecked = run(&["check", "--stdin", "--lang", "sh", "--json"], Some(expected));
    assert_eq!(rechecked.status.code(), Some(0), "{rechecked:?}");
}
#[test]
fn fix_stdin_braces_every_reference_and_keeps_bare_argument_quotes() {
    let source = b"readonly ARG_P1=\"$1\"\nreadonly ARG_P2=\"${2}\"\nprintf '%s\\n' \"$x\" $x\nprintf '%s\\n' \"$0\" $0\n";
    let checked = run(&["check", "--stdin", "--lang", "sh", "--json"], Some(source));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 5}), "{body}");
    let findings = body["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 5, "{body}");
    let expected = [(1, 18, true), (3, 16, true), (3, 20, true), (4, 16, true), (4, 20, true)];
    for (finding, (line, column, fixable)) in findings.iter().zip(expected) {
        assert_eq!(finding["rule"], "sh-structure", "{body}");
        assert_eq!(finding["code"], "sh-var-ref", "{body}");
        assert_eq!(finding["line"], line, "{body}");
        assert_eq!(finding["column"], column, "{body}");
        assert_eq!(finding["fixable"], fixable, "{body}");
    }
    let fixed = run(&["fix", "--stdin", "--lang", "sh"], Some(source));
    assert_eq!(fixed.status.code(), Some(1), "{fixed:?}");
    assert_eq!(
        fixed.stdout,
        b"readonly ARG_P1=\"${1}\"\nreadonly ARG_P2=\"${2}\"\nprintf '%s\\n' \"${x}\" ${x}\nprintf '%s\\n' \"${0}\" ${0}\n"
    );
    let stderr = String::from_utf8_lossy(&fixed.stderr);
    assert!(stderr.contains("applied_codes=[\"sh-var-ref\"]"), "{stderr}");
    assert!(stderr.contains("stdin.sh:3:22: sh-structure sh-var-ref warning:"), "{stderr}");
    assert!(stderr.contains("stdin.sh:4:22: sh-structure sh-var-ref warning:"), "{stderr}");
    let rechecked = run(&["check", "--stdin", "--lang", "sh", "--json"], Some(&fixed.stdout));
    assert_eq!(rechecked.status.code(), Some(1), "{rechecked:?}");
    assert!(rechecked.stderr.is_empty(), "{rechecked:?}");
    let after: serde_json::Value = serde_json::from_slice(&rechecked.stdout).expect("check JSON");
    assert_eq!(after["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 2}), "{after}");
    let remaining = after["findings"].as_array().expect("findings array");
    assert_eq!(remaining.len(), 2, "{after}");
    for (finding, (line, column)) in remaining.iter().zip([(3, 22), (4, 22)]) {
        assert_eq!(finding["rule"], "sh-structure", "{after}");
        assert_eq!(finding["code"], "sh-var-ref", "{after}");
        assert_eq!(finding["line"], line, "{after}");
        assert_eq!(finding["column"], column, "{after}");
        assert_eq!(finding["fixable"], false, "{after}");
    }
}
#[cfg(unix)]
#[test]
fn fix_write_preserves_execute_permissions_and_refuses_symlinks() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let dir = TempDir::new();
    let source = "#!/usr/bin/env bash\nfunction show {\n    :\n}";
    let script = dir.write("real.sh", source);
    let link = dir.path().join("link.sh");
    symlink(&script, &link).expect("link fixture");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o751)).expect("executable fixture");
    let rejected = run(&["fix", "--write", "--file", link.to_str().expect("link path")], None);
    assert_eq!(rejected.status.code(), Some(2), "{rejected:?}");
    assert_eq!(std::fs::read_to_string(&script).expect("unchanged target"), source);
    let written = run(&["fix", "--write", script.to_str().expect("script path")], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert_eq!(std::fs::metadata(&script).expect("output metadata").permissions().mode() & 0o777, 0o751);
    assert_eq!(std::fs::read_to_string(&script).expect("output"), source.replacen("show {", "show() {", 1));
}
#[test]
fn fix_write_rejects_a_wrong_language_dialect_before_writing() {
    let dir = TempDir::new();
    let source = "function show {\n    :\n}\n";
    let script = dir.write("script.sh", source);
    let output = run(&["fix", "--write", "--file", script.to_str().expect("path"), "--dialect", "hive"], None);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(std::fs::read_to_string(&script).expect("unchanged script"), source);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("sql"), "{stderr}");
}
#[test]
fn invalid_shell_in_a_directory_aborts_before_any_writes() {
    let dir = TempDir::new();
    let shell = "function show {\n    :\n}\n";
    let good_shell = dir.write(".bash_profile", shell);
    let sql = dir.write("b.sql", "select 1");
    let bad_shell = dir.write("z.sh", "if then\n");
    let output = run(&["fix", "--write", dir.path().to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(std::fs::read_to_string(good_shell).expect("valid shell"), shell);
    assert_eq!(std::fs::read_to_string(sql).expect("SQL input"), "select 1");
    assert_eq!(std::fs::read_to_string(bad_shell).expect("invalid shell"), "if then\n");
}
#[cfg(unix)]
#[test]
fn rejects_invalid_json_and_incomplete_parser_output() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new();
    let path = Some(dir.path().as_os_str());
    for (response, message) in [("not-json", "invalid JSON"), (r#"{"Type":"File","Pos":{"Offset":0},"End":{"Offset":4}}"#, "invalid shfmt AST")] {
        let parser = dir.write("shfmt", &format!("#!/bin/sh\nIFS= read -r line\nprintf '%s' '{response}'\n"));
        std::fs::set_permissions(parser, std::fs::Permissions::from_mode(0o700)).expect("executable stub");
        let output = run_with_path(&["check", "--stdin", "--lang", "sh", "--json"], Some(b"echo hi\n"), path);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(message), "{output:?}");
    }
}
