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
        let path = std::env::temp_dir().join(format!("oh-my-lint-py-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
const CLEAN: &str = "from __future__ import annotations\n\nVALUE = \"ok\"\n";
#[test]
fn directory_scan_routes_py_and_pyi_files() {
    let dir = TempDir::new();
    dir.write("clean.py", CLEAN);
    dir.write("clean.pyi", CLEAN);
    dir.write("ignored.txt", "not python");
    dir.write("ignored.pyw", "x = 1\n");
    let output = run(&["check", dir.path().to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("checked 2 files, 2 blocks, 0 findings"), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}
#[test]
fn check_reports_python_rule_codes_and_metadata() {
    let source = b"import os as operating_system\n\ndef helper() -> None:\n    x = 1\n";
    let output = run(&["check", "--stdin", "--lang", "py", "--json"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings array");
    for code in ["py-future-annotations", "py-no-import-aliases", "py-namespace-classes"] {
        let matched: Vec<_> = findings.iter().filter(|finding| finding["code"] == code).collect();
        assert_eq!(matched.len(), 1, "{code}: {body}");
        assert_eq!(matched[0]["severity"], "warning", "{code}: {body}");
        assert_eq!(matched[0]["fixable"], false, "{code}: {body}");
    }
    let alias = findings.iter().find(|finding| finding["code"] == "py-no-import-aliases").expect("alias finding");
    assert_eq!(alias["rule"], "py-style", "{body}");
    assert_eq!(alias["line"], 1, "{body}");
}
#[test]
fn check_reports_multiline_boundary_as_check_only() {
    let source = b"from __future__ import annotations\n\nTEXT = \"\"\"first\nsecond\n\"\"\"\n";
    let output = run(&["check", "--stdin", "--lang", "py", "--json"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings array");
    let matched: Vec<_> = findings.iter().filter(|finding| finding["code"] == "py-multiline-boundary").collect();
    assert_eq!(matched.len(), 1, "{body}");
    assert_eq!(matched[0]["rule"], "py-strings", "{body}");
    assert_eq!(matched[0]["fixable"], false, "{body}");
    assert_eq!(matched[0]["line"], 3, "{body}");
}
#[test]
fn chained_comparison_is_an_error_severity_finding() {
    let source = b"from __future__ import annotations\n\n\ndef main() -> None:\n    index = 0\n    if 0 <= index < 3:\n        pass\n";
    let output = run(&["check", "--stdin", "--lang", "py", "--json"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings array");
    let matched: Vec<_> = findings.iter().filter(|finding| finding["code"] == "py-no-chained-comparison").collect();
    assert_eq!(matched.len(), 1, "{body}");
    assert_eq!(matched[0]["severity"], "error", "{body}");
    assert_eq!(matched[0]["fixable"], false, "{body}");
}
#[test]
fn fmt_routes_python_stdin_through_ruff() {
    let source = b"x=1\n";
    let output = run(&["fmt", "--stdin", "--lang", "py"], Some(source));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"x = 1\n");
    assert!(output.stderr.is_empty(), "{output:?}");
    let broken = run(&["fmt", "--stdin", "--lang", "py"], Some(b"def broken(:\n"));
    assert_eq!(broken.status.code(), Some(2), "{broken:?}");
    assert!(broken.stdout.is_empty(), "{broken:?}");
    assert!(!broken.stderr.is_empty(), "{broken:?}");
}
#[test]
fn missing_ruff_is_a_visible_format_failure() {
    let dir = TempDir::new();
    let output = run_with_path(&["fmt", "--stdin", "--lang", "py"], Some(b"x=1\n"), Some(dir.path().as_os_str()));
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("ruff is required"), "{output:?}");
}
#[test]
fn check_and_fix_report_python_parse_errors() {
    let source = b"def broken(:\n";
    let checked = run(&["check", "--stdin", "--lang", "py"], Some(source));
    assert_eq!(checked.status.code(), Some(2), "{checked:?}");
    assert!(checked.stdout.is_empty(), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stderr).contains("could not parse"), "{checked:?}");
    let fixed = run(&["fix", "--stdin", "--lang", "py"], Some(source));
    assert_eq!(fixed.status.code(), Some(2), "{fixed:?}");
    assert_eq!(fixed.stdout, source);
    assert!(String::from_utf8_lossy(&fixed.stderr).contains("could not parse"), "{fixed:?}");
}
#[test]
fn fix_stdin_preserves_check_only_python_source_and_exits_one() {
    let source = b"from __future__ import annotations\n\nTEXT = \"\"\"first\nsecond\n\"\"\"\n";
    let output = run(&["fix", "--stdin", "--lang", "py"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, source);
    assert!(String::from_utf8_lossy(&output.stderr).contains("py-multiline-boundary"), "{output:?}");
    let json = run(&["fix", "--stdin", "--lang", "py", "--json"], Some(source));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert!(json.stderr.is_empty(), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("fix JSON");
    assert_eq!(body[0]["fixed_text"], String::from_utf8_lossy(source).as_ref(), "{body}");
    assert_eq!(body[0]["applied"], serde_json::json!([]), "{body}");
    assert!(
        body[0]["remaining"].as_array().expect("remaining").iter().any(|finding| finding["code"] == "py-multiline-boundary"),
        "{body}"
    );
}
#[test]
fn fix_rejects_python_ranges_and_wrong_dialects() {
    let source = b"from __future__ import annotations\n\nVALUE = 1\n";
    let range = run(&["fix", "--stdin", "--lang", "py", "--range", "1:1-1:2"], Some(source));
    assert_eq!(range.status.code(), Some(2), "{range:?}");
    assert!(range.stdout.is_empty(), "{range:?}");
    assert!(String::from_utf8_lossy(&range.stderr).contains("range is not supported for python files"), "{range:?}");
    let dialect = run(&["check", "--stdin", "--lang", "py", "--dialect", "postgres"], Some(source));
    assert_eq!(dialect.status.code(), Some(2), "{dialect:?}");
    assert!(dialect.stdout.is_empty(), "{dialect:?}");
    let stderr = String::from_utf8_lossy(&dialect.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("python"), "{stderr}");
}
#[test]
fn rules_and_explain_show_python_metadata_without_ruff() {
    let dir = TempDir::new();
    let path = Some(dir.path().as_os_str());
    let rules = run_with_path(&["rules", "--json"], None, path);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    assert!(rules.stderr.is_empty(), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let families = body.as_array().expect("families");
    let python_families: Vec<_> = families.iter().filter(|family| family["id"].as_str().is_some_and(|id| id.starts_with("py-"))).collect();
    assert_eq!(python_families.len(), 5, "{body}");
    let codes: Vec<_> = python_families
        .iter()
        .flat_map(|family| family["codes"].as_array().expect("codes"))
        .map(|doc| doc["code"].as_str().expect("code"))
        .collect();
    for code in [
        "py-multiline-boundary",
        "py-docstring-shape",
        "py-file-header",
        "py-module-shape",
        "py-comment-minimal",
        "py-no-chained-comparison",
        "py-call-style",
        "py-project-format",
        "py-project-dependency-format",
        "py-project-requires-python-format",
        "py-project-version-normalize",
    ] {
        assert!(codes.contains(&code), "{code}: {body}");
    }
    let explain = run_with_path(&["explain", "py-multiline-boundary"], None, path);
    assert_eq!(explain.status.code(), Some(0), "{explain:?}");
    let stdout = String::from_utf8_lossy(&explain.stdout);
    assert!(stdout.contains("Applies to:") && stdout.contains("Rationale:"), "{stdout}");
    assert!(explain.stderr.is_empty(), "{explain:?}");
    let family = run_with_path(&["explain", "py-strings"], None, path);
    assert_eq!(family.status.code(), Some(0), "{family:?}");
    assert!(String::from_utf8_lossy(&family.stdout).contains("Python multiline string and docstring rules"), "{family:?}");
    let project_family = run_with_path(&["explain", "py-project"], None, path);
    assert_eq!(project_family.status.code(), Some(0), "{project_family:?}");
    assert!(String::from_utf8_lossy(&project_family.stdout).contains("pyproject.toml"), "{project_family:?}");
}
#[test]
fn directory_scan_and_fix_route_pyproject_without_ruff() {
    let dir = TempDir::new();
    let manifest = dir.write(
        "pyproject.toml",
        "[project]\nversion = \"0.1.0\"\nname = \"demo\"\nrequires-python = \">= 3.11.0\"\ndependencies = [\"Requests >= 2.0.0\"]\n",
    );
    let no_ruff_path = Some(dir.path().as_os_str());
    let checked = run_with_path(&["check", "--normalize-versions", "--json", dir.path().to_str().expect("path")], None, no_ruff_path);
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["summary"]["files"], 1, "{body}");
    let findings = body["findings"].as_array().expect("findings");
    for code in ["py-project-format", "py-project-dependency-format", "py-project-requires-python-format", "py-project-version-normalize"] {
        assert!(
            findings.iter().any(|finding| finding["code"] == code && finding["rule"] == "py-project" && finding["fixable"] == true),
            "missing {code}: {body}"
        );
    }
    let fixed = run_with_path(&["fix", "--write", "--normalize-versions", dir.path().to_str().expect("path")], None, no_ruff_path);
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    let text = std::fs::read_to_string(&manifest).expect("read manifest");
    assert!(text.contains("dependencies    = [\"requests>=2\"]"), "{text}");
    assert!(text.contains("requires-python = \">=3.11\""), "{text}");
    assert!(text.contains("\"0.1.0\""), "{text}");
    let second = run_with_path(&["fix", "--write", "--normalize-versions", dir.path().to_str().expect("path")], None, no_ruff_path);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(std::fs::read_to_string(&manifest).expect("read manifest"), text);
}
#[test]
fn pyproject_stdin_format_and_check_without_ruff() {
    let dir = TempDir::new();
    let input = "[project]\nversion = \"0.1.0\"\nname = \"demo\"\ndependencies = [\"Requests >= 2.0.0\"]\n";
    let no_ruff_path = Some(dir.path().as_os_str());
    let formatted = run_with_path(&["fmt", "--stdin", "--stdin-filename", "pyproject.toml", "--normalize-versions"], Some(input.as_bytes()), no_ruff_path);
    assert_eq!(formatted.status.code(), Some(0), "{formatted:?}");
    assert!(formatted.stderr.is_empty(), "{formatted:?}");
    let output = String::from_utf8(formatted.stdout.clone()).expect("formatted");
    assert!(output.contains("dependencies = [\"requests>=2\"]"), "{output}");
    let checked = run_with_path(
        &["check", "--stdin", "--stdin-filename", "pyproject.toml", "--normalize-versions"],
        Some(formatted.stdout.as_slice()),
        no_ruff_path,
    );
    assert_eq!(checked.status.code(), Some(0), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stdout).contains("checked 1 files, 1 blocks, 0 findings"), "{checked:?}");
}
#[test]
fn check_and_fix_pyproject_report_parse_errors_and_reject_ranges() {
    let invalid = b"[project\nname = \"demo\"\n";
    let checked = run(&["check", "--stdin", "--stdin-filename", "pyproject.toml"], Some(invalid));
    assert_eq!(checked.status.code(), Some(2), "{checked:?}");
    assert!(checked.stdout.is_empty(), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stderr).contains("could not parse pyproject.toml"), "{checked:?}");
    let fixed = run(&["fix", "--stdin", "--stdin-filename", "pyproject.toml"], Some(invalid));
    assert_eq!(fixed.status.code(), Some(2), "{fixed:?}");
    assert_eq!(fixed.stdout, invalid, "{fixed:?}");
    assert!(String::from_utf8_lossy(&fixed.stderr).contains("could not parse pyproject.toml"), "{fixed:?}");
    let range = run(&["fix", "--stdin", "--stdin-filename", "pyproject.toml", "--range", "1:1-1:2"], Some(b"[project]\nname = \"demo\"\n"));
    assert_eq!(range.status.code(), Some(2), "{range:?}");
    assert!(range.stdout.is_empty(), "{range:?}");
    assert!(String::from_utf8_lossy(&range.stderr).contains("range is not supported for python files"), "{range:?}");
}
