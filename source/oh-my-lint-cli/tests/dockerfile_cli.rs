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
        let path = std::env::temp_dir().join(format!("oh-my-lint-dockerfile-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
const CLEAN: &str = "FROM docker.io/library/ubuntu:24.04 AS base\nARG TARGETARCH\nARG EMPTY=\"\"\nENV NAME=\"value\"\nRUN echo hi\nCOPY --from=base /a /b\n";
#[test]
fn directory_scan_routes_dockerfile_and_dockerfile_extension() {
    let dir = TempDir::new();
    dir.write("Dockerfile", CLEAN);
    dir.write("app.dockerfile", CLEAN);
    let dev = dir.write("Dockerfile.dev", "  from ubuntu\n");
    let containerfile = dir.write("Containerfile", "  from ubuntu\n");
    dir.write("ignored.txt", "  from ubuntu\n");
    let output = run(&["check", dir.path().to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("checked 2 files, 2 blocks, 0 findings"), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    for path in [&dev, &containerfile] {
        let unsupported = run(&["check", path.to_str().expect("path")], None);
        assert_eq!(unsupported.status.code(), Some(2), "{unsupported:?}");
        assert!(unsupported.stdout.is_empty(), "{unsupported:?}");
        assert!(String::from_utf8_lossy(&unsupported.stderr).contains("unsupported source file"), "{unsupported:?}");
    }
}
#[test]
fn check_reports_dockerfile_image_rules() {
    let cases: [(&[u8], &[&str]); 5] = [
        (b"FROM ubuntu:24.04\n", &["dockerfile-image-qualified"]),
        (b"FROM docker.io/library/ubuntu\n", &["dockerfile-image-tag"]),
        (b"FROM docker.io/library/ubuntu@sha256:abc\n", &["dockerfile-image-tag"]),
        (b"FROM ubuntu\n", &["dockerfile-image-qualified", "dockerfile-image-tag"]),
        (b"COPY --from=ubuntu:24.04 /a /b\n", &["dockerfile-image-qualified"]),
    ];
    for (source, expected) in cases {
        let output = run(&["check", "--stdin", "--lang", "dockerfile", "--json"], Some(source));
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
        assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": expected.len()}), "{body}");
        let findings = body["findings"].as_array().expect("findings array");
        let mut codes: Vec<&str> = findings.iter().map(|finding| finding["code"].as_str().expect("code")).collect();
        codes.sort_unstable();
        assert_eq!(codes.as_slice(), expected, "{body}");
        for finding in findings {
            assert_eq!(finding["rule"], "dockerfile-images", "{body}");
            assert_eq!(finding["severity"], "warning", "{body}");
            assert_eq!(finding["fixable"], false, "{body}");
        }
    }
    let local = run(
        &["check", "--stdin", "--lang", "dockerfile", "--json"],
        Some(b"FROM docker.io/library/ubuntu:24.04 AS base\nFROM base\nFROM scratch\nCOPY --from=base /a /b\nCOPY --from=scratch /a /b\n"),
    );
    assert_eq!(local.status.code(), Some(0), "{local:?}");
    assert!(local.stderr.is_empty(), "{local:?}");
    let body: serde_json::Value = serde_json::from_slice(&local.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 0}), "{body}");
    assert_eq!(body["findings"], serde_json::json!([]), "{body}");
}
#[test]
fn check_reports_dockerfile_run_layout_and_accepts_clean_multiline_run_forms() {
    let invalid = b"RUN apt-get update && \\\n    apt-get install -y curl\n";
    let output = run(&["check", "--stdin", "--lang", "dockerfile", "--json"], Some(invalid));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 1}), "{body}");
    let findings = body["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 1, "{body}");
    assert_eq!(findings[0]["rule"], "dockerfile-layout", "{body}");
    assert_eq!(findings[0]["code"], "dockerfile-run-layout", "{body}");
    assert_eq!(findings[0]["severity"], "warning", "{body}");
    assert_eq!(findings[0]["fixable"], false, "{body}");
    let clean_cases: [&[u8]; 2] = [b"RUN --mount=type=secret,id=x \\\n    echo ok\n", b"RUN tee /etc/x <<EOF\nbody\nEOF\n"];
    for source in clean_cases {
        let clean = run(&["check", "--stdin", "--lang", "dockerfile", "--json"], Some(source));
        assert_eq!(clean.status.code(), Some(0), "{clean:?}");
        assert!(clean.stderr.is_empty(), "{clean:?}");
        let clean_body: serde_json::Value = serde_json::from_slice(&clean.stdout).expect("check JSON");
        assert_eq!(clean_body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 0}), "{clean_body}");
        assert_eq!(clean_body["findings"], serde_json::json!([]), "{clean_body}");
    }
}
#[test]
fn stdin_filename_infers_dockerfile_and_reports_layout_and_assignment_codes() {
    let source = b"  FROM docker.io/library/ubuntu:24.04\nENV KEY value\n";
    let output = run(&["check", "--stdin", "--stdin-filename", "Dockerfile", "--json"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 2, "{body}");
    for (finding, expected) in findings.iter().zip(["dockerfile-instruction-layout", "dockerfile-quoted-assignment"]) {
        assert_eq!(finding["rule"], "dockerfile-layout", "{body}");
        assert_eq!(finding["code"], expected, "{body}");
        assert_eq!(finding["severity"], "warning", "{body}");
        assert_eq!(finding["fixable"], false, "{body}");
    }
    let extension = run(&["check", "--stdin", "--stdin-filename", "app.dockerfile", "--json"], Some(b"FROM docker.io/library/ubuntu:24.04\n"));
    assert_eq!(extension.status.code(), Some(0), "{extension:?}");
    let extension_body: serde_json::Value = serde_json::from_slice(&extension.stdout).expect("check JSON");
    assert_eq!(extension_body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 0}), "{extension_body}");
}
#[test]
fn fix_stdin_preserves_check_only_dockerfile_source() {
    let source = b"FROM ubuntu\n";
    let output = run(&["fix", "--stdin", "--lang", "dockerfile"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, source);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("dockerfile-image-qualified"), "{stderr}");
    assert!(stderr.contains("dockerfile-image-tag"), "{stderr}");
    let json = run(&["fix", "--stdin", "--lang", "dockerfile", "--json"], Some(source));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert!(json.stderr.is_empty(), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("fix JSON");
    let outcomes = body.as_array().expect("outcomes");
    assert_eq!(outcomes.len(), 1, "{body}");
    assert_eq!(outcomes[0]["file"], "stdin.dockerfile", "{body}");
    assert_eq!(outcomes[0]["fixed_text"], "FROM ubuntu\n", "{body}");
    assert_eq!(outcomes[0]["applied"], serde_json::json!([]), "{body}");
    assert_eq!(outcomes[0]["written"], false, "{body}");
    let remaining = outcomes[0]["remaining"].as_array().expect("remaining");
    assert_eq!(remaining.len(), 2, "{body}");
    let mut codes: Vec<&str> = remaining.iter().map(|finding| finding["code"].as_str().expect("code")).collect();
    codes.sort_unstable();
    assert_eq!(codes, vec!["dockerfile-image-qualified", "dockerfile-image-tag"], "{body}");
    let clean = run(&["fix", "--stdin", "--lang", "dockerfile"], Some(CLEAN.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, CLEAN.as_bytes());
    assert!(clean.stderr.is_empty(), "{clean:?}");
}
#[test]
fn fix_write_leaves_dockerfile_unchanged_and_clean_exits_zero() {
    let dir = TempDir::new();
    let source = "FROM ubuntu\n";
    let dockerfile = dir.write("Dockerfile", source);
    let output = run(&["fix", "--write", "--file", dockerfile.to_str().expect("path")], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(std::fs::read_to_string(&dockerfile).expect("unchanged"), source);
    assert!(String::from_utf8_lossy(&output.stdout).contains("skipped"), "{output:?}");
    let clean = dir.write("app.dockerfile", CLEAN);
    let clean_output = run(&["fix", "--write", "--file", clean.to_str().expect("path")], None);
    assert_eq!(clean_output.status.code(), Some(0), "{clean_output:?}");
    assert_eq!(std::fs::read_to_string(&clean).expect("unchanged"), CLEAN);
    let paths = run(&["fix", "--write", dir.path().to_str().expect("path")], None);
    assert_eq!(paths.status.code(), Some(1), "{paths:?}");
    assert_eq!(std::fs::read_to_string(&dockerfile).expect("unchanged"), source);
    assert!(String::from_utf8_lossy(&paths.stdout).contains("skipped"), "{paths:?}");
    assert!(String::from_utf8_lossy(&paths.stderr).contains("dockerfile-image-qualified"), "{paths:?}");
}
#[test]
fn fix_rejects_dockerfile_ranges_and_dialects() {
    let source = b"FROM ubuntu\n";
    let range = run(&["fix", "--stdin", "--lang", "dockerfile", "--range", "1:1-1:2"], Some(source));
    assert_eq!(range.status.code(), Some(2), "{range:?}");
    assert!(range.stdout.is_empty(), "{range:?}");
    assert!(String::from_utf8_lossy(&range.stderr).contains("range is not supported for dockerfile files"), "{range:?}");
    let dir = TempDir::new();
    let dockerfile = dir.write("Dockerfile", "FROM ubuntu\n");
    let file_range = run(&["fix", "--file", dockerfile.to_str().expect("path"), "--range", "1:1-1:2"], None);
    assert_eq!(file_range.status.code(), Some(2), "{file_range:?}");
    assert!(file_range.stdout.is_empty(), "{file_range:?}");
    assert!(String::from_utf8_lossy(&file_range.stderr).contains("range is not supported for dockerfile files"), "{file_range:?}");
    let stdin_dialect = run(&["check", "--stdin", "--lang", "dockerfile", "--dialect", "postgres"], Some(source));
    assert_eq!(stdin_dialect.status.code(), Some(2), "{stdin_dialect:?}");
    assert!(stdin_dialect.stdout.is_empty(), "{stdin_dialect:?}");
    let stderr = String::from_utf8_lossy(&stdin_dialect.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("dockerfile"), "{stderr}");
    let fix_dialect = run(&["fix", "--stdin", "--lang", "dockerfile", "--dialect", "bash"], Some(source));
    assert_eq!(fix_dialect.status.code(), Some(2), "{fix_dialect:?}");
    assert!(fix_dialect.stdout.is_empty(), "{fix_dialect:?}");
    let stderr = String::from_utf8_lossy(&fix_dialect.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("dockerfile"), "{stderr}");
    let paths_dialect = run(&["check", "--dialect", "postgres", dir.path().to_str().expect("path")], None);
    assert_eq!(paths_dialect.status.code(), Some(2), "{paths_dialect:?}");
    assert!(paths_dialect.stdout.is_empty(), "{paths_dialect:?}");
    let stderr = String::from_utf8_lossy(&paths_dialect.stderr);
    assert!(stderr.contains("--dialect") && stderr.contains("dockerfile"), "{stderr}");
}
#[test]
fn check_and_fix_report_dockerfile_parse_errors() {
    let source = b"ARG X=\"unterminated\n";
    let checked = run(&["check", "--stdin", "--lang", "dockerfile"], Some(source));
    assert_eq!(checked.status.code(), Some(2), "{checked:?}");
    assert!(checked.stdout.is_empty(), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stderr).contains("could not parse Dockerfile"), "{checked:?}");
    let fixed = run(&["fix", "--stdin", "--lang", "dockerfile"], Some(source));
    assert_eq!(fixed.status.code(), Some(2), "{fixed:?}");
    assert_eq!(fixed.stdout, source);
    assert!(String::from_utf8_lossy(&fixed.stderr).contains("could not parse Dockerfile"), "{fixed:?}");
}
#[test]
fn fmt_rejects_dockerfile_inputs() {
    let output = run(&["fmt", "--stdin", "--lang", "dockerfile"], Some(CLEAN.as_bytes()));
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unsupported") && stderr.contains("Dockerfile"), "{stderr}");
    let inferred = run(&["fmt", "--stdin", "--stdin-filename", "app.dockerfile"], Some(CLEAN.as_bytes()));
    assert_eq!(inferred.status.code(), Some(2), "{inferred:?}");
    assert!(inferred.stdout.is_empty(), "{inferred:?}");
    let stderr = String::from_utf8_lossy(&inferred.stderr);
    assert!(stderr.contains("unsupported") && stderr.contains("Dockerfile"), "{stderr}");
}
#[test]
fn rules_and_explain_show_dockerfile_metadata() {
    let rules = run(&["rules", "--json"], None);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    assert!(rules.stderr.is_empty(), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let families = body.as_array().expect("families");
    let dockerfile_families: Vec<_> = families.iter().filter(|family| family["id"].as_str().is_some_and(|id| id.starts_with("dockerfile-"))).collect();
    assert_eq!(dockerfile_families.len(), 2, "{body}");
    let ids: Vec<&str> = dockerfile_families.iter().map(|family| family["id"].as_str().expect("id")).collect();
    assert_eq!(ids, vec!["dockerfile-layout", "dockerfile-images"], "{body}");
    let codes: Vec<&str> = dockerfile_families
        .iter()
        .flat_map(|family| family["codes"].as_array().expect("codes"))
        .map(|doc| doc["code"].as_str().expect("code"))
        .collect();
    for code in [
        "dockerfile-instruction-layout",
        "dockerfile-quoted-assignment",
        "dockerfile-run-layout",
        "dockerfile-image-qualified",
        "dockerfile-image-tag",
    ] {
        assert!(codes.contains(&code), "{code}: {body}");
    }
    for (name, is_family) in [
        ("dockerfile-layout", true),
        ("dockerfile-images", true),
        ("dockerfile-instruction-layout", false),
        ("dockerfile-quoted-assignment", false),
        ("dockerfile-run-layout", false),
        ("dockerfile-image-qualified", false),
        ("dockerfile-image-tag", false),
    ] {
        let output = run(&["explain", name], None);
        assert_eq!(output.status.code(), Some(0), "{name}: {output:?}");
        assert!(output.stderr.is_empty(), "{name}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(name), "{name}: {stdout}");
        if is_family {
            assert!(stdout.contains("Dockerfile"), "{name}: {stdout}");
        } else {
            assert!(stdout.contains("Applies to:") && stdout.contains("Rationale:"), "{name}: {stdout}");
        }
    }
}
