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
        let path = std::env::temp_dir().join(format!("oh-my-lint-comments-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
const WRAPPED: &str = "/// Events are classified where they are cheap to classify and then\n/// collapsed by the owner into a quiet window;\n";
const MESSAGE: &str = "comment text is hard-wrapped; keep the whole sentence on one line";
type Detail = (u64, u64, String, String, String, bool);
fn details(output: &Output) -> (Vec<Detail>, serde_json::Value) {
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings").clone();
    let details = findings
        .iter()
        .map(|finding| {
            (
                finding["line"].as_u64().expect("line"),
                finding["column"].as_u64().expect("column"),
                finding["rule"].as_str().expect("rule").to_owned(),
                finding["code"].as_str().expect("code").to_owned(),
                finding["severity"].as_str().expect("severity").to_owned(),
                finding["fixable"].as_bool().expect("fixable"),
            )
        })
        .collect();
    (details, body["summary"].clone())
}
#[test]
fn check_stdin_snippet_reports_hard_wrapped_comment() {
    let output = run(&["check", "--comments", "--stdin", "--stdin-filename", "lib.rs", "--json"], Some(WRAPPED.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let (findings, summary) = details(&output);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0], (1, 5, "comment-wrap".to_owned(), "comment-hard-wrap".to_owned(), "error".to_owned(), false));
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["findings"][0]["message"], MESSAGE);
    assert_eq!(body["findings"][0]["file"], "lib.rs");
    assert_eq!(summary, serde_json::json!({"files": 1, "blocks": 1, "findings": 1}));
}
#[test]
fn check_without_comments_flag_also_reports_comment_findings() {
    let source = "/// Events are classified where they are cheap to classify and then\n/// collapsed by the owner into a quiet window;\nstruct Events;\n";
    let output = run(&["check", "--stdin", "--stdin-filename", "lib.rs", "--json"], Some(source.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let (findings, _) = details(&output);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].3, "comment-hard-wrap");
    let text = run(&["check", "--stdin", "--stdin-filename", "lib.rs"], Some(source.as_bytes()));
    assert_eq!(text.status.code(), Some(1), "{text:?}");
    let report = String::from_utf8(text.stdout).expect("utf-8");
    assert!(report.contains("lib.rs:1:5: comment-wrap comment-hard-wrap error: comment text is hard-wrapped"), "{report}");
}
#[test]
fn check_comments_accepts_snippets_that_no_parser_accepts() {
    let broken = "def broken(:\n    value = (1\n";
    let comments_only = run(&["check", "--comments", "--stdin", "--stdin-filename", "a.py", "--json"], Some(broken.as_bytes()));
    assert_eq!(comments_only.status.code(), Some(0), "{comments_only:?}");
    let (findings, summary) = details(&comments_only);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(summary, serde_json::json!({"files": 1, "blocks": 1, "findings": 0}));
    let full = run(&["check", "--stdin", "--stdin-filename", "a.py", "--json"], Some(broken.as_bytes()));
    assert_eq!(full.status.code(), Some(2), "{full:?}");
}
#[test]
fn check_reports_wrapped_python_docstrings() {
    let source = "def load(path):\n    \"\"\"\n    这一句足够长____________________________________________\n    下一行继续;\n    \"\"\"\n    return path\n";
    let output = run(&["check", "--comments", "--stdin", "--stdin-filename", "a.py", "--json"], Some(source.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let (findings, _) = details(&output);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!((findings[0].0, findings[0].1, findings[0].3.clone()), (3, 5, "comment-hard-wrap".to_owned()));
}
#[test]
fn check_range_keeps_only_findings_touching_the_range() {
    let directory = TempDir::new();
    let path = directory.write("lib.rs", "// This sentence is cut\n// here;\n\n// Another sentence is cut\n// here;\n");
    let path = path.to_str().expect("utf-8 path");
    let later = run(&["check", "--comments", path, "--range", "3:1-5:1", "--json"], None);
    assert_eq!(later.status.code(), Some(1), "{later:?}");
    let (findings, _) = details(&later);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, 4);
    let earlier = run(&["check", "--comments", path, "--range", "1:1-2:1", "--json"], None);
    assert_eq!(earlier.status.code(), Some(1), "{earlier:?}");
    let (findings, _) = details(&earlier);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, 1);
    let outside = run(&["check", "--comments", path, "--range", "3:1-3:1", "--json"], None);
    assert_eq!(outside.status.code(), Some(0), "{outside:?}");
    let (findings, _) = details(&outside);
    assert!(findings.is_empty(), "{findings:?}");
    let source = "// This sentence is cut\n// here;\n\n// Another sentence is cut\n// here;\n";
    let snippet = run(
        &["check", "--comments", "--stdin", "--stdin-filename", "lib.rs", "--range", "4:1-5:1", "--json"],
        Some(source.as_bytes()),
    );
    assert_eq!(snippet.status.code(), Some(1), "{snippet:?}");
    let (findings, _) = details(&snippet);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, 4);
}
#[test]
fn check_range_requires_stdin_or_exactly_one_file() {
    let directory = TempDir::new();
    let first = directory.write("a.rs", WRAPPED);
    let second = directory.write("b.rs", WRAPPED);
    let first = first.to_str().expect("utf-8 path");
    let second = second.to_str().expect("utf-8 path");
    let output = run(&["check", first, second, "--range", "1:1-2:1"], None);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8(output.stderr).expect("utf-8").contains("--range requires --stdin or exactly one file"));
    let directory_path = directory.path().to_str().expect("utf-8 path");
    let output = run(&["check", directory_path, "--range", "1:1-2:1"], None);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let invalid = run(&["check", first, "--range", "9:9-9:9"], None);
    assert_eq!(invalid.status.code(), Some(2), "{invalid:?}");
}
#[test]
fn check_scans_comment_only_file_types() {
    let directory = TempDir::new();
    directory.write("config.yaml", "# 这一行足够长______________________________________________\n# 下一行继续;\n");
    directory.write("App.java", "/**\n * Events are classified where they are cheap to classify and then\n * collapsed by the owner;\n */\n");
    directory.write("data.json", "{\"a\": 1}\n");
    let path = directory.path().to_str().expect("utf-8 path");
    let output = run(&["check", "--comments", path, "--json"], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 2, "blocks": 2, "findings": 2}));
    let files: Vec<&str> = body["findings"].as_array().expect("findings").iter().map(|finding| finding["file"].as_str().expect("file")).collect();
    assert!(files[0].ends_with("App.java"), "{files:?}");
    assert!(files[1].ends_with("config.yaml"), "{files:?}");
    let single = directory.write("notes.md", "<!-- Events are classified where they are cheap to classify and then\ncollapsed by the owner;\n-->\n");
    let single = single.to_str().expect("utf-8 path");
    let output = run(&["check", single, "--json"], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let (findings, _) = details(&output);
    assert_eq!(findings.len(), 1, "{findings:?}");
}
#[test]
fn check_rejects_files_without_a_comment_syntax() {
    let directory = TempDir::new();
    let path = directory.write("data.json", "{}\n");
    let path = path.to_str().expect("utf-8 path");
    let output = run(&["check", "--comments", path], None);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8(output.stderr).expect("utf-8").contains("unsupported source file"));
}
#[test]
fn check_clean_comments_pass() {
    let output = run(
        &["check", "--comments", "--stdin", "--stdin-filename", "lib.rs"],
        Some("/// One sentence per line;\n/// 第二句也不折行;\n".as_bytes()),
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8(output.stdout).expect("utf-8"), "checked 1 files, 1 blocks, 0 findings\n");
}
#[test]
fn rules_and_explain_expose_the_comment_rule() {
    let output = run(&["rules", "--json"], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("rules JSON");
    let family = body.as_array().expect("rules").iter().find(|rule| rule["id"] == "comment-wrap").expect("comment family");
    assert_eq!(family["codes"][0]["code"], "comment-hard-wrap");
    assert_eq!(family["codes"][0]["description"], "Keep each comment sentence on one line");
    let code = run(&["explain", "comment-hard-wrap"], None);
    assert_eq!(code.status.code(), Some(0), "{code:?}");
    let text = String::from_utf8(code.stdout).expect("utf-8");
    assert!(text.starts_with("comment-hard-wrap\nKeep each comment sentence on one line\n"), "{text}");
    assert!(
        text.contains("\nBefore:\n// Events are classified where they are cheap to classify and then\n// collapsed by the owner into a quiet window;"),
        "{text}"
    );
    let family = run(&["explain", "comment-wrap"], None);
    assert_eq!(family.status.code(), Some(0), "{family:?}");
    assert_eq!(
        String::from_utf8(family.stdout).expect("utf-8"),
        "comment-wrap\nComment and docstring text keeps one sentence per line\n"
    );
}
