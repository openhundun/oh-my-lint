use std::io::Write as _;
use std::path::{Path, PathBuf};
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
        let path = std::env::temp_dir().join(format!("oh-my-lint-md-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
const MIXED: &str = "使用`oh-my-lint`格式化SQL文件;\n";
const FIXED: &str = "使用 `oh-my-lint` 格式化 SQL 文件;\n";
const CLEAN: &str = "使用 `oh-my-lint` 格式化 SQL 文件;\n";
const FENCE_MIXED: &str = "```javascript title=\"a\"\nconst value = 1;\n```\n\n~~~python {.numberLines}\nprint(1)\n~~~\n";
const FENCE_FIXED: &str = "```js title=\"a\"\nconst value = 1;\n```\n\n~~~py {.numberLines}\nprint(1)\n~~~\n";
#[test]
fn check_stdin_reports_markdown_spacing_findings() {
    let output = run(&["check", "--stdin", "--lang", "md", "--json"], Some(MIXED.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 4}), "{body}");
    let findings = body["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 4, "{body}");
    let details: Vec<(u64, u64, &str, &str)> = findings
        .iter()
        .map(|finding| {
            (
                finding["line"].as_u64().expect("line"),
                finding["column"].as_u64().expect("column"),
                finding["code"].as_str().expect("code"),
                finding["message"].as_str().expect("message"),
            )
        })
        .collect();
    assert_eq!(
        details,
        vec![
            (1, 3, "md-inline-code-spacing", "insert a space around inline code"),
            (1, 15, "md-inline-code-spacing", "insert a space around inline code"),
            (1, 18, "md-cjk-latin-spacing", "insert a space between CJK and Latin text"),
            (1, 21, "md-cjk-latin-spacing", "insert a space between CJK and Latin text"),
        ],
        "{body}"
    );
    for finding in findings {
        assert_eq!(finding["file"], "stdin.md", "{body}");
        assert_eq!(finding["rule"], "md-spacing", "{body}");
        assert_eq!(finding["severity"], "warning", "{body}");
        assert_eq!(finding["fixable"], true, "{body}");
    }
    let clean = run(&["check", "--stdin", "--lang", "md", "--json"], Some(CLEAN.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert!(clean.stderr.is_empty(), "{clean:?}");
    let clean_body: serde_json::Value = serde_json::from_slice(&clean.stdout).expect("clean check JSON");
    assert_eq!(clean_body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 0}), "{clean_body}");
    assert_eq!(clean_body["findings"], serde_json::json!([]), "{clean_body}");
}
#[test]
fn fix_stdin_writes_markdown_spacing_and_is_idempotent() {
    let output = run(&["fix", "--stdin", "--lang", "md"], Some(MIXED.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, FIXED.as_bytes(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stdin.md [1:1-2:1] applied_codes=[\"md-cjk-latin-spacing\", \"md-inline-code-spacing\"]"), "{stderr}");
    let clean = run(&["fix", "--stdin", "--lang", "md"], Some(FIXED.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, FIXED.as_bytes(), "{clean:?}");
    assert!(clean.stderr.is_empty(), "{clean:?}");
    let json = run(&["fix", "--stdin", "--lang", "md", "--json"], Some(MIXED.as_bytes()));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert!(json.stderr.is_empty(), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("fix JSON");
    let outcomes = body.as_array().expect("outcomes");
    assert_eq!(outcomes.len(), 1, "{body}");
    assert_eq!(outcomes[0]["file"], "stdin.md", "{body}");
    assert_eq!(outcomes[0]["block_range"], "1:1-2:1", "{body}");
    assert_eq!(outcomes[0]["fixed_text"], FIXED, "{body}");
    assert_eq!(outcomes[0]["applied"], serde_json::json!(["md-spacing"]), "{body}");
    assert_eq!(outcomes[0]["applied_codes"], serde_json::json!(["md-cjk-latin-spacing", "md-inline-code-spacing"]), "{body}");
    assert_eq!(outcomes[0]["remaining"], serde_json::json!([]), "{body}");
    assert_eq!(outcomes[0]["written"], false, "{body}");
}
#[test]
fn fmt_stdin_formats_markdown_text() {
    let output = run(&["fmt", "--stdin", "--lang", "md"], Some(MIXED.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, FIXED.as_bytes(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let by_name = run(&["fmt", "--stdin", "--stdin-filename", "guide.md"], Some(MIXED.as_bytes()));
    assert_eq!(by_name.status.code(), Some(0), "{by_name:?}");
    assert_eq!(by_name.stdout, FIXED.as_bytes(), "{by_name:?}");
    assert!(by_name.stderr.is_empty(), "{by_name:?}");
}
#[test]
fn check_stdin_reports_markdown_fence_language_findings() {
    let output = run(&["check", "--stdin", "--lang", "md", "--json"], Some(FENCE_MIXED.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 2}), "{body}");
    let findings = body["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 2, "{body}");
    let details: Vec<(u64, u64, &str, &str)> = findings
        .iter()
        .map(|finding| {
            (
                finding["line"].as_u64().expect("line"),
                finding["column"].as_u64().expect("column"),
                finding["code"].as_str().expect("code"),
                finding["message"].as_str().expect("message"),
            )
        })
        .collect();
    assert_eq!(
        details,
        vec![
            (1, 4, "md-code-fence-lang", "use short alias for fenced code block language"),
            (5, 4, "md-code-fence-lang", "use short alias for fenced code block language"),
        ],
        "{body}"
    );
    for finding in findings {
        assert_eq!(finding["file"], "stdin.md", "{body}");
        assert_eq!(finding["rule"], "md-code-fence", "{body}");
        assert_eq!(finding["severity"], "warning", "{body}");
        assert_eq!(finding["fixable"], true, "{body}");
    }
}

#[test]
fn fix_stdin_rewrites_markdown_fence_languages_and_is_idempotent() {
    let output = run(&["fix", "--stdin", "--lang", "md"], Some(FENCE_MIXED.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, FENCE_FIXED.as_bytes(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("applied_codes=[\"md-code-fence-lang\"]"), "{stderr}");
    let clean = run(&["fix", "--stdin", "--lang", "md"], Some(FENCE_FIXED.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, FENCE_FIXED.as_bytes(), "{clean:?}");
    assert!(clean.stderr.is_empty(), "{clean:?}");
    let json = run(&["fix", "--stdin", "--lang", "md", "--json"], Some(FENCE_MIXED.as_bytes()));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert!(json.stderr.is_empty(), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("fix JSON");
    let outcomes = body.as_array().expect("outcomes");
    assert_eq!(outcomes.len(), 1, "{body}");
    assert_eq!(outcomes[0]["fixed_text"], FENCE_FIXED, "{body}");
    assert_eq!(outcomes[0]["applied"], serde_json::json!(["md-code-fence"]), "{body}");
    assert_eq!(outcomes[0]["applied_codes"], serde_json::json!(["md-code-fence-lang"]), "{body}");
    assert_eq!(outcomes[0]["remaining"], serde_json::json!([]), "{body}");
}

#[test]
fn fmt_stdin_rewrites_markdown_fence_languages() {
    let output = run(&["fmt", "--stdin", "--lang", "md"], Some(FENCE_MIXED.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, FENCE_FIXED.as_bytes(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let by_name = run(&["fmt", "--stdin", "--stdin-filename", "guide.md"], Some(FENCE_MIXED.as_bytes()));
    assert_eq!(by_name.status.code(), Some(0), "{by_name:?}");
    assert_eq!(by_name.stdout, FENCE_FIXED.as_bytes(), "{by_name:?}");
    assert!(by_name.stderr.is_empty(), "{by_name:?}");
}

#[test]
fn fix_applies_markdown_fence_ranges_without_touching_outside() {
    let source = "```javascript\nx\n```\n\n```python\ny\n```\n";
    let first = run(&["fix", "--stdin", "--lang", "md", "--range", "1:1-4:1"], Some(source.as_bytes()));
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, "```js\nx\n```\n\n```python\ny\n```\n".as_bytes(), "{first:?}");
    assert!(String::from_utf8_lossy(&first.stderr).contains("applied_codes=[\"md-code-fence-lang\"]"), "{first:?}");
    let second = run(&["fix", "--stdin", "--lang", "md", "--range", "5:1-6:1"], Some(source.as_bytes()));
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(second.stdout, "```javascript\nx\n```\n\n```py\ny\n```\n".as_bytes(), "{second:?}");
    assert!(String::from_utf8_lossy(&second.stderr).contains("applied_codes=[\"md-code-fence-lang\"]"), "{second:?}");
}

#[test]
fn stdin_filename_infers_markdown_and_rejects_unknown_extensions() {
    let checked = run(&["check", "--stdin", "--stdin-filename", "guide.md", "--json"], Some(MIXED.as_bytes()));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 4, "{body}");
    assert!(findings.iter().all(|finding| finding["file"] == "guide.md"), "{body}");
    let fixed = run(&["fix", "--stdin", "--stdin-filename", "guide.md"], Some(MIXED.as_bytes()));
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert_eq!(fixed.stdout, FIXED.as_bytes(), "{fixed:?}");
    assert!(String::from_utf8_lossy(&fixed.stderr).contains("guide.md"), "{fixed:?}");
    let unknown = run(&["check", "--stdin", "--stdin-filename", "notes.txt"], Some(MIXED.as_bytes()));
    assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unsupported source file"), "{unknown:?}");
}
#[test]
fn directory_scan_discovers_markdown_and_write_fixes_files() {
    let dir = TempDir::new();
    let doc = dir.write("guide.md", MIXED);
    dir.write("clean.md", CLEAN);
    dir.write("notes.txt", MIXED);
    let checked = run(&["check", "--json", dir.path().to_str().expect("path")], None);
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 2, "blocks": 2, "findings": 4}), "{body}");
    let findings = body["findings"].as_array().expect("findings");
    assert!(findings.iter().all(|finding| finding["file"].as_str().is_some_and(|file| file.ends_with("guide.md"))), "{body}");
    let dry = run(&["fix", dir.path().to_str().expect("path")], None);
    assert_eq!(dry.status.code(), Some(1), "{dry:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("unchanged"), MIXED);
    assert!(String::from_utf8_lossy(&dry.stdout).contains("would change"), "{dry:?}");
    let written = run(&["fix", "--write", dir.path().to_str().expect("path")], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("fixed"), FIXED);
    assert_eq!(std::fs::read_to_string(dir.path().join("clean.md")).expect("clean"), CLEAN);
    assert!(String::from_utf8_lossy(&written.stdout).contains("wrote"), "{written:?}");
    let clean = run(&["check", "--json", dir.path().to_str().expect("path")], None);
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    let clean_body: serde_json::Value = serde_json::from_slice(&clean.stdout).expect("clean JSON");
    assert_eq!(clean_body["summary"]["findings"], 0, "{clean_body}");
}
#[test]
fn fix_file_writes_markdown_document() {
    let dir = TempDir::new();
    let doc = dir.write("guide.md", MIXED);
    let preview = run(&["fix", "--file", doc.to_str().expect("path")], None);
    assert_eq!(preview.status.code(), Some(1), "{preview:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("unchanged"), MIXED);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("would change"), "{preview:?}");
    let written = run(&["fix", "--file", doc.to_str().expect("path"), "--write"], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("fixed"), FIXED);
    assert!(String::from_utf8_lossy(&written.stdout).contains("wrote"), "{written:?}");
    let clean = run(&["fix", "--file", doc.to_str().expect("path")], None);
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, b"no changes\n", "{clean:?}");
    assert!(clean.stderr.is_empty(), "{clean:?}");
}
#[test]
fn fix_applies_markdown_ranges_without_touching_outside() {
    let source = "中文English\n中文English\n";
    let first = run(&["fix", "--stdin", "--lang", "md", "--range", "1:1-2:1"], Some(source.as_bytes()));
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(first.stdout, "中文 English\n中文English\n".as_bytes(), "{first:?}");
    assert!(String::from_utf8_lossy(&first.stderr).contains("applied_codes=[\"md-cjk-latin-spacing\"]"), "{first:?}");
    let second = run(&["fix", "--stdin", "--lang", "md", "--range", "2:1-3:1"], Some(source.as_bytes()));
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(second.stdout, "中文English\n中文 English\n".as_bytes(), "{second:?}");
    assert!(String::from_utf8_lossy(&second.stderr).contains("applied_codes=[\"md-cjk-latin-spacing\"]"), "{second:?}");
    let none = run(&["fix", "--stdin", "--lang", "md", "--range", "1:3-1:9"], Some(source.as_bytes()));
    assert_eq!(none.status.code(), Some(0), "{none:?}");
    assert_eq!(none.stdout, source.as_bytes(), "{none:?}");
    assert!(none.stderr.is_empty(), "{none:?}");
    let dir = TempDir::new();
    let doc = dir.write("guide.md", source);
    let preview = run(&["fix", "--file", doc.to_str().expect("path"), "--range", "1:1-2:1"], None);
    assert_eq!(preview.status.code(), Some(1), "{preview:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("unchanged"), source);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("would change"), "{preview:?}");
    let written = run(&["fix", "--file", doc.to_str().expect("path"), "--range", "1:1-2:1", "--write"], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("first range fixed"), "中文 English\n中文English\n");
    let rest = run(&["fix", "--file", doc.to_str().expect("path"), "--range", "2:1-3:1", "--write"], None);
    assert_eq!(rest.status.code(), Some(0), "{rest:?}");
    assert_eq!(std::fs::read_to_string(&doc).expect("second range fixed"), "中文 English\n中文 English\n");
    let clean = run(&["fix", "--file", doc.to_str().expect("path"), "--range", "1:1-2:1"], None);
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, b"no changes\n", "{clean:?}");
    let invalid = run(&["fix", "--stdin", "--lang", "md", "--range", "9:1-9:2"], Some(source.as_bytes()));
    assert_eq!(invalid.status.code(), Some(2), "{invalid:?}");
    assert!(invalid.stdout.is_empty(), "{invalid:?}");
}
#[test]
fn markdown_rejects_dialects() {
    let checked = run(&["check", "--stdin", "--lang", "md", "--dialect", "postgres"], Some(MIXED.as_bytes()));
    assert_eq!(checked.status.code(), Some(2), "{checked:?}");
    assert!(checked.stdout.is_empty(), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stderr).contains("--dialect is not supported for markdown inputs"), "{checked:?}");
    let fixed = run(&["fix", "--stdin", "--lang", "md", "--dialect", "bash"], Some(MIXED.as_bytes()));
    assert_eq!(fixed.status.code(), Some(2), "{fixed:?}");
    assert!(fixed.stdout.is_empty(), "{fixed:?}");
    assert!(String::from_utf8_lossy(&fixed.stderr).contains("--dialect is not supported for markdown inputs"), "{fixed:?}");
    let formatted = run(&["fmt", "--stdin", "--stdin-filename", "guide.md", "--dialect", "zsh"], Some(MIXED.as_bytes()));
    assert_eq!(formatted.status.code(), Some(2), "{formatted:?}");
    assert!(formatted.stdout.is_empty(), "{formatted:?}");
    assert!(String::from_utf8_lossy(&formatted.stderr).contains("--dialect is not supported for markdown inputs"), "{formatted:?}");
    let dir = TempDir::new();
    let doc = dir.write("guide.md", MIXED);
    let paths = run(&["check", "--dialect", "postgres", doc.to_str().expect("path")], None);
    assert_eq!(paths.status.code(), Some(2), "{paths:?}");
    assert!(paths.stdout.is_empty(), "{paths:?}");
    assert!(String::from_utf8_lossy(&paths.stderr).contains("--dialect is not supported for markdown inputs"), "{paths:?}");
}
#[test]
fn rules_and_explain_show_markdown_metadata() {
    let rules = run(&["rules", "--json"], None);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    assert!(rules.stderr.is_empty(), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let families = body.as_array().expect("families");
    let markdown: Vec<_> = families.iter().filter(|family| family["id"] == "md-spacing").collect();
    assert_eq!(markdown.len(), 1, "{body}");
    assert_eq!(markdown[0]["description"], "Markdown spacing rules for CJK/Latin text and inline code", "{body}");
    let docs = markdown[0]["codes"].as_array().expect("codes");
    assert_eq!(docs.len(), 2, "{body}");
    let codes: Vec<&str> = docs.iter().map(|doc| doc["code"].as_str().expect("code")).collect();
    assert_eq!(codes, ["md-cjk-latin-spacing", "md-inline-code-spacing"], "{body}");
    assert!(docs.iter().all(|doc| doc["description"].as_str().is_some_and(|description| !description.is_empty())), "{body}");
    let family = run(&["explain", "md-spacing"], None);
    assert_eq!(family.status.code(), Some(0), "{family:?}");
    assert!(family.stderr.is_empty(), "{family:?}");
    let stdout = String::from_utf8_lossy(&family.stdout);
    assert!(stdout.contains("md-spacing"), "{stdout}");
    assert!(stdout.contains("Markdown spacing rules for CJK/Latin text and inline code"), "{stdout}");
    for code in ["md-cjk-latin-spacing", "md-inline-code-spacing"] {
        let doc = run(&["explain", code], None);
        assert_eq!(doc.status.code(), Some(0), "{doc:?}");
        assert!(doc.stderr.is_empty(), "{doc:?}");
        let stdout = String::from_utf8_lossy(&doc.stdout);
        assert!(stdout.contains(code), "{stdout}");
        assert!(stdout.contains("Applies to:") && stdout.contains("Rationale:"), "{stdout}");
        assert!(stdout.contains("Before:") && stdout.contains("After:"), "{stdout}");
    }
    let code_fence: Vec<_> = families.iter().filter(|family| family["id"] == "md-code-fence").collect();
    assert_eq!(code_fence.len(), 1, "{body}");
    assert_eq!(code_fence[0]["description"], "Markdown fenced code block language rules", "{body}");
    let fence_docs = code_fence[0]["codes"].as_array().expect("codes");
    assert_eq!(fence_docs.len(), 1, "{body}");
    assert_eq!(fence_docs[0]["code"], "md-code-fence-lang", "{body}");
    assert!(fence_docs.iter().all(|doc| doc["description"].as_str().is_some_and(|description| !description.is_empty())), "{body}");
    let fence_family = run(&["explain", "md-code-fence"], None);
    assert_eq!(fence_family.status.code(), Some(0), "{fence_family:?}");
    assert!(fence_family.stderr.is_empty(), "{fence_family:?}");
    let stdout = String::from_utf8_lossy(&fence_family.stdout);
    assert!(stdout.contains("md-code-fence"), "{stdout}");
    assert!(stdout.contains("Markdown fenced code block language rules"), "{stdout}");
    let fence_doc = run(&["explain", "md-code-fence-lang"], None);
    assert_eq!(fence_doc.status.code(), Some(0), "{fence_doc:?}");
    assert!(fence_doc.stderr.is_empty(), "{fence_doc:?}");
    let stdout = String::from_utf8_lossy(&fence_doc.stdout);
    assert!(stdout.contains("md-code-fence-lang"), "{stdout}");
    assert!(stdout.contains("Applies to:") && stdout.contains("Rationale:"), "{stdout}");
    assert!(stdout.contains("Before:") && stdout.contains("After:"), "{stdout}");
}
