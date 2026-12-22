use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
fn run(args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oh-my-lint"))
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
        let path = std::env::temp_dir().join(format!("oh-my-lint-ts-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&path).expect("create temp dir");
        Self(path)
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
#[test]
fn check_reports_typescript_structure_and_object_key_rules() {
    let source = b"function helper(): number { return 1; }\nconst headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };\n";
    let output = run(&["check", "--stdin", "--lang", "ts", "--json"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 3}), "{body}");
    let findings = body["findings"].as_array().expect("findings array");
    let mut codes: Vec<&str> = findings.iter().map(|finding| finding["code"].as_str().expect("code")).collect();
    codes.sort_unstable();
    assert_eq!(codes, vec!["ts-no-top-level-functions", "ts-object-key-consistency", "ts-object-key-consistency"], "{body}");
    for finding in findings {
        assert_eq!(finding["severity"], "warning", "{body}");
        if finding["code"] == "ts-object-key-consistency" {
            assert_eq!(finding["rule"], "ts-object-keys", "{body}");
            assert_eq!(finding["fixable"], true, "{body}");
        } else {
            assert_eq!(finding["rule"], "ts-structure", "{body}");
            assert_eq!(finding["fixable"], false, "{body}");
        }
    }
}
#[test]
fn stdin_filename_infers_typescript_and_tsx() {
    let ts = run(&["check", "--stdin", "--stdin-filename", "app.ts", "--json"], Some(b"const o = { \"content-type\": 1, foo: 2 };\n"));
    assert_eq!(ts.status.code(), Some(1), "{ts:?}");
    let ts_body: serde_json::Value = serde_json::from_slice(&ts.stdout).expect("check JSON");
    assert_eq!(ts_body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 2}), "{ts_body}");
    let tsx = run(
        &["check", "--stdin", "--stdin-filename", "component.tsx", "--json"],
        Some(b"export const view = <div data-x={1} />;\nconst o = { \"content-type\": 1, foo: 2 };\n"),
    );
    assert_eq!(tsx.status.code(), Some(1), "{tsx:?}");
    let tsx_body: serde_json::Value = serde_json::from_slice(&tsx.stdout).expect("check JSON");
    assert_eq!(tsx_body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 2}), "{tsx_body}");
    let declaration = run(&["check", "--stdin", "--stdin-filename", "types.d.ts", "--json"], Some(b"const o = { \"content-type\": 1, foo: 2 };\n"));
    assert_eq!(declaration.status.code(), Some(0), "{declaration:?}");
    let declaration_body: serde_json::Value = serde_json::from_slice(&declaration.stdout).expect("check JSON");
    assert_eq!(declaration_body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 0}), "{declaration_body}");
}
#[test]
fn fix_stdin_applies_object_edits_and_reports_remaining_structure_findings() {
    let source = b"function helper(): number { return 1; }\nconst headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };\n";
    let output = run(&["fix", "--stdin", "--lang", "ts"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        output.stdout,
        b"function helper(): number { return 1; }\nconst headers = { [\"content-type\"]: \"application/json\", [\"authorization\"]: \"Bearer token\" };\n"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ts-structure ts-no-top-level-functions"), "{stderr}");
    assert!(!stderr.contains("ts-object-keys"), "{stderr}");
    assert!(stderr.contains("applied_codes=[\"ts-object-key-consistency\"]"), "{stderr}");
    let json = run(&["fix", "--stdin", "--lang", "ts", "--json"], Some(source));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert!(json.stderr.is_empty(), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("fix JSON");
    let outcomes = body.as_array().expect("outcomes");
    assert_eq!(outcomes.len(), 1, "{body}");
    assert_eq!(outcomes[0]["file"], "stdin.ts", "{body}");
    assert_eq!(
        outcomes[0]["fixed_text"],
        String::from_utf8_lossy(source)
            .replacen("authorization", "[\"authorization\"]", 1)
            .replacen("\"content-type\"", "[\"content-type\"]", 1),
        "{body}"
    );
    assert_eq!(outcomes[0]["applied"], serde_json::json!(["ts-object-keys"]), "{body}");
    assert_eq!(outcomes[0]["applied_codes"], serde_json::json!(["ts-object-key-consistency"]), "{body}");
    assert_eq!(outcomes[0]["written"], false, "{body}");
    let remaining = outcomes[0]["remaining"].as_array().expect("remaining");
    assert_eq!(remaining.len(), 1, "{body}");
    assert_eq!(remaining[0]["code"], "ts-no-top-level-functions", "{body}");
}
#[test]
fn fix_stdin_accepts_clean_typescript_object_only() {
    let source = b"const headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };\n";
    let output = run(&["fix", "--stdin", "--lang", "ts"], Some(source));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"const headers = { [\"content-type\"]: \"application/json\", [\"authorization\"]: \"Bearer token\" };\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("applied_codes=[\"ts-object-key-consistency\"]"), "{output:?}");
}
#[test]
fn fix_file_writes_object_edits_and_respects_range_rejection() {
    let dir = TempDir::new();
    let path = dir.write("app.ts", "const headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };\n");
    let preview = run(&["fix", "--file", path.to_str().expect("path")], None);
    assert_eq!(preview.status.code(), Some(1), "{preview:?}");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "const headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };\n"
    );
    let written = run(&["fix", "--file", path.to_str().expect("path"), "--write"], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        "const headers = { [\"content-type\"]: \"application/json\", [\"authorization\"]: \"Bearer token\" };\n"
    );
    let range = run(&["fix", "--file", path.to_str().expect("path"), "--range", "1:1-1:20"], None);
    assert_eq!(range.status.code(), Some(2), "{range:?}");
    assert!(String::from_utf8_lossy(&range.stderr).contains("--range is not supported for typescript files"), "{range:?}");
}
#[test]
fn rules_and_explain_expose_typescript_families() {
    let rules = run(&["rules", "--json"], None);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let ids: Vec<&str> = body.as_array().expect("array").iter().map(|item| item["id"].as_str().expect("id")).collect();
    assert!(ids.contains(&"ts-structure"), "{ids:?}");
    assert!(ids.contains(&"ts-object-keys"), "{ids:?}");
    let family = run(&["explain", "ts-object-keys"], None);
    assert_eq!(family.status.code(), Some(0), "{family:?}");
    assert!(String::from_utf8_lossy(&family.stdout).contains("TypeScript object key style rules"));
    let code = run(&["explain", "ts-object-key-consistency"], None);
    assert_eq!(code.status.code(), Some(0), "{code:?}");
    assert!(String::from_utf8_lossy(&code.stdout).contains("Enforce bracket-quoted object keys"));
    let structure = run(&["explain", "ts-no-top-level-functions"], None);
    assert_eq!(structure.status.code(), Some(0), "{structure:?}");
    assert!(String::from_utf8_lossy(&structure.stdout).contains("Report top-level functions other than main"));
}
#[test]
fn lookup_and_dialect_reject_unsupported_ts_paths() {
    let dir = TempDir::new();
    let path = dir.write("app.ts", "const headers = { \"content-type\": 1, foo: 2 };\n");
    let dialect = run(&["check", "--dialect", "postgres", path.to_str().expect("path")], None);
    assert_eq!(dialect.status.code(), Some(2), "{dialect:?}");
    assert!(String::from_utf8_lossy(&dialect.stderr).contains("--dialect is not supported for typescript inputs"), "{dialect:?}");
    let fmt = run(&["fmt", "--stdin", "--lang", "ts"], Some(b"const x = 1;\n"));
    assert_eq!(fmt.status.code(), Some(2), "{fmt:?}");
    assert!(String::from_utf8_lossy(&fmt.stderr).contains("unsupported TypeScript formatting"), "{fmt:?}");
    let broken = run(&["check", "--stdin", "--lang", "ts"], Some(b"function broken("));
    assert_eq!(broken.status.code(), Some(2), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stderr).contains("could not parse TypeScript"), "{broken:?}");
}
