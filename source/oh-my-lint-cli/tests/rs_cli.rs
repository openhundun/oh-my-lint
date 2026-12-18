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
        let path = std::env::temp_dir().join(format!("oh-my-lint-rust-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
#[test]
fn check_and_fix_rust_match_arm_order_via_stdin() {
    let source = b"fn main() {\n    let value = match Some(1) {\n        None => 0,\n        Some(value) => value,\n    };\n    println!(\"{value}\");\n}\n";
    let checked = run(&["check", "--stdin", "--lang", "rs", "--json"], Some(source));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["summary"]["files"], 1, "{body}");
    assert_eq!(body["summary"]["blocks"], 1, "{body}");
    let findings = body["findings"].as_array().expect("findings");
    assert!(
        findings
            .iter()
            .any(|finding| finding["code"] == "rs-match-arm-order" && finding["rule"] == "rs-source" && finding["fixable"] == true),
        "{body}"
    );
    let fixed = run(&["fix", "--stdin", "--lang", "rs"], Some(source));
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert!(String::from_utf8_lossy(&fixed.stderr).contains("applied_codes"), "{fixed:?}");
    let expected = "fn main() {\n    let value = match Some(1) {\n        Some(value) => value,\n        None => 0,\n    };\n    println!(\"{value}\");\n}\n";
    assert_eq!(String::from_utf8(fixed.stdout.clone()).expect("fixed text"), expected);
    let clean = run(&["check", "--stdin", "--lang", "rs", "--json"], Some(&fixed.stdout));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    let clean_body: serde_json::Value = serde_json::from_slice(&clean.stdout).expect("clean JSON");
    assert_eq!(clean_body["summary"]["findings"], 0, "{clean_body}");
}
#[test]
fn check_reports_all_custom_rust_source_rules() {
    let source = "use std::collections::HashMap;\n\n#[derive(serde::Serialize)]\nstruct Profile {\n    user_name: String,\n}\n\nfn helper<T>(value: T) -> T\nwhere\n    T: Clone,\n{\n    return value;\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}\n\nfn main() {\n    let message = \"加载失败\";\n    println!(\"{message}\");\n    let _ = HashMap::<i32, i32>::new();\n    let value = match Some(1) {\n        None => 0,\n        Some(value) => value,\n    };\n    let _ = helper(value);\n    println!(\"{value}\");\n}\n";
    let output = run(&["check", "--stdin", "--lang", "rs", "--json"], Some(source.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings");
    let mut codes: Vec<&str> = findings.iter().map(|finding| finding["code"].as_str().expect("code")).collect();
    codes.sort_unstable();
    codes.dedup();
    let expected = [
        "rs-absolute-paths",
        "rs-english-source",
        "rs-function-organization",
        "rs-inline-generic-bounds",
        "rs-linear-control-flow",
        "rs-match-arm-order",
        "rs-serde-camel-case",
        "rs-zero-source-tests",
    ];
    for code in expected {
        assert!(codes.contains(&code), "missing {code} in {codes:?}");
    }
    for finding in findings {
        assert_eq!(finding["rule"], "rs-source", "{finding}");
        assert_eq!(finding["severity"], "warning", "{finding}");
        assert_eq!(finding["fixable"], finding["code"] == "rs-match-arm-order", "{finding}");
    }
}
#[test]
fn fmt_rust_source_via_stdin() {
    let source = b"fn main(){println!(\"hi\");}";
    let output = run(&["fmt", "--stdin", "--lang", "rs", "--stdin-filename", "main.rs"], Some(source));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let formatted = String::from_utf8(output.stdout).expect("formatted text");
    assert!(formatted.contains("fn main() {\n"), "{formatted}");
    assert!(formatted.contains("    println!(\"hi\");\n"), "{formatted}");
}
#[test]
fn rust_rejects_dialect_and_reports_parse_errors() {
    let dialect = run(&["check", "--stdin", "--lang", "rs", "--dialect", "postgres"], Some(b"fn main() {}\n"));
    assert_eq!(dialect.status.code(), Some(2), "{dialect:?}");
    assert!(dialect.stdout.is_empty(), "{dialect:?}");
    assert!(String::from_utf8_lossy(&dialect.stderr).contains("--dialect is not supported for rust inputs"), "{dialect:?}");
    let parse = run(&["check", "--stdin", "--lang", "rs"], Some(b"fn main( {\n"));
    assert_eq!(parse.status.code(), Some(2), "{parse:?}");
    assert!(parse.stdout.is_empty(), "{parse:?}");
    assert!(String::from_utf8_lossy(&parse.stderr).contains("could not parse rust source"), "{parse:?}");
}
#[test]
fn rules_and_explain_include_rust_families() {
    let rules = run(&["rules", "--json"], None);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    assert!(rules.stderr.is_empty(), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let families = body.as_array().expect("families");
    for (family, code) in [
        ("rs-source", "rs-absolute-paths"),
        ("rs-source", "rs-match-arm-order"),
        ("rs-cargo", "rs-cargo-manifest-format"),
        ("rs-cargo", "rs-cargo-dotted-keys"),
        ("rs-toolchain", "rs-toolchain-config-format"),
    ] {
        let entry = families.iter().find(|entry| entry["id"] == family).expect("family");
        let codes = entry["codes"].as_array().expect("codes");
        assert!(codes.iter().any(|doc| doc["code"] == code), "{family} missing {code}");
    }
    let explain = run(&["explain", "rs-match-arm-order"], None);
    assert_eq!(explain.status.code(), Some(0), "{explain:?}");
    assert!(String::from_utf8_lossy(&explain.stdout).contains("rs-match-arm-order"), "{explain:?}");
    let family = run(&["explain", "rs-cargo"], None);
    assert_eq!(family.status.code(), Some(0), "{family:?}");
    assert!(String::from_utf8_lossy(&family.stdout).contains("rs-cargo"), "{family:?}");
}
#[test]
fn directory_scan_discovers_rust_sources_and_manifests() {
    let dir = TempDir::new();
    let source_dir = dir.path().join("src");
    std::fs::create_dir(&source_dir).expect("create src");
    std::fs::write(source_dir.join("main.rs"), "use std::collections::HashMap;\nfn main() {\n    let _ = HashMap::<i32, i32>::new();\n}\n").expect("write main.rs");
    let manifest = dir.write("Cargo.toml", "[package]\nversion = \"0.1.0\"\nname = \"demo\"\n");
    let checked = run(&["check", "--json", dir.path().to_str().expect("path")], None);
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(body["summary"]["files"], 2, "{body}");
    let findings = body["findings"].as_array().expect("findings");
    assert!(findings.iter().any(|finding| finding["code"] == "rs-absolute-paths"), "{body}");
    assert!(findings.iter().any(|finding| finding["code"] == "rs-cargo-manifest-format"), "{body}");
    let fixed = run(&["fix", "--write", dir.path().to_str().expect("path")], None);
    assert_eq!(fixed.status.code(), Some(1), "{fixed:?}");
    let manifest_text = std::fs::read_to_string(&manifest).expect("read manifest");
    assert_eq!(manifest_text, "[package]\nname    = \"demo\"\nversion = \"0.1.0\"\n");
}
#[test]
fn check_fix_and_format_cargo_manifest_via_stdin() {
    let source = "[package]\nname = \"smoke\"\nversion = \"0.1.0\"\nedition.workspace = true\n\n[dependencies]\nalpha.workspace = true # relocated comment\nbeta = \"1.0.0\"\ngamma = \"0.0.4\"\ndelta = \"=1.2.3\"\n\n[workspace.dependencies]\nepsilon = \"2.3.0\"\n";
    let checked = run(&["check", "--stdin", "--lang", "rs", "--stdin-filename", "Cargo.toml", "--json"], Some(source.as_bytes()));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings");
    for code in ["rs-cargo-manifest-format", "rs-cargo-dotted-keys", "rs-cargo-dependency-inline-table"] {
        assert!(findings.iter().any(|finding| finding["code"] == code), "missing {code}: {body}");
    }
    for code in ["rs-cargo-features-fill", "rs-cargo-version-normalize"] {
        assert!(!findings.iter().any(|finding| finding["code"] == code), "unexpected {code}: {body}");
    }
    let expected = "[package]\nedition = { workspace = true }\nname    = \"smoke\"\nversion = \"0.1.0\"\n\n[workspace.dependencies]\nepsilon = { version = \"2.3\" }\n\n[dependencies]\n# relocated comment\nalpha = { workspace = true, features = [] }\nbeta  = { version = \"1\", features = [] }\ndelta = { version = \"=1.2.3\", features = [] }\ngamma = { version = \"0.0.4\", features = [] }\n";
    let fixed = run(
        &["fix", "--stdin", "--lang", "rs", "--stdin-filename", "Cargo.toml", "--features", "--normalize-versions"],
        Some(source.as_bytes()),
    );
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert_eq!(String::from_utf8(fixed.stdout).expect("fixed"), expected);
    let formatted = run(
        &["fmt", "--stdin", "--lang", "rs", "--stdin-filename", "Cargo.toml", "--features", "--normalize-versions"],
        Some(source.as_bytes()),
    );
    assert_eq!(formatted.status.code(), Some(0), "{formatted:?}");
    assert!(formatted.stderr.is_empty(), "{formatted:?}");
    assert_eq!(String::from_utf8(formatted.stdout).expect("formatted"), expected);
    let second = run(
        &["fix", "--stdin", "--lang", "rs", "--stdin-filename", "Cargo.toml", "--features", "--normalize-versions"],
        Some(expected.as_bytes()),
    );
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(String::from_utf8(second.stdout.clone()).expect("second"), expected);
    assert!(!String::from_utf8_lossy(&second.stderr).contains("applied_codes"), "{second:?}");
}
#[test]
fn rust_toolchain_config_format_and_workspace_expansion() {
    let input = "max_width=100\nedition = \"2024\"\n";
    let expected = "edition   = \"2024\"\nmax_width = 100\n";
    let checked = run(&["check", "--stdin", "--stdin-filename", "rustfmt.toml", "--json"], Some(input.as_bytes()));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 1, "{body}");
    assert_eq!(findings[0]["rule"], "rs-toolchain", "{body}");
    assert_eq!(findings[0]["code"], "rs-toolchain-config-format", "{body}");
    assert_eq!(findings[0]["fixable"], true, "{body}");
    let formatted = run(&["fmt", "--stdin", "--stdin-filename", "rustfmt.toml"], Some(input.as_bytes()));
    assert_eq!(formatted.status.code(), Some(0), "{formatted:?}");
    assert_eq!(String::from_utf8(formatted.stdout).expect("formatted"), expected);
    let fixed = run(&["fix", "--stdin", "--stdin-filename", "rustfmt.toml"], Some(input.as_bytes()));
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert_eq!(String::from_utf8(fixed.stdout).expect("fixed"), expected);
    let dir = TempDir::new();
    let member_dir = dir.path().join("member").join("src");
    std::fs::create_dir_all(&member_dir).expect("create member");
    std::fs::write(member_dir.join("lib.rs"), "pub fn value() -> i32 { 1 }\n").expect("write lib");
    let root = dir.write("Cargo.toml", "[workspace]\nmembers = [\"member\"]\nresolver = \"3\"\n");
    let member = dir.path().join("member").join("Cargo.toml");
    std::fs::write(&member, "[package]\nversion=\"0.1.0\"\nname = \"member\"\n").expect("write member manifest");
    let checked = run(&["check", "--workspace", "--json", root.to_str().expect("path")], None);
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(checked.stderr.is_empty(), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("workspace JSON");
    assert_eq!(body["summary"]["files"], 2, "{body}");
    assert!(
        body["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|finding| finding["file"].as_str().is_some_and(|file| file.ends_with("member/Cargo.toml")) && finding["code"] == "rs-cargo-manifest-format"),
        "{body}"
    );
}
#[test]
fn cargo_manifest_stdin_sorts_entries_and_reports_cargo_sort() {
    let source = "[dependencies]\nzeta = \"1\"\nalpha = \"1\"\n\n[workspace]\nmembers = [\"crate-b\", \"crate-a\"]\n";
    let checked = run(&["check", "--stdin", "--stdin-filename", "Cargo.toml", "--json"], Some(source.as_bytes()));
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    let body: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings");
    assert!(findings.iter().any(|finding| finding["code"] == "rs-cargo-sort" && finding["rule"] == "rs-cargo"), "{body}");
    let expected = "[workspace]\nmembers = [\"crate-a\", \"crate-b\"]\n\n[dependencies]\nalpha = { version = \"1\" }\nzeta  = { version = \"1\" }\n";
    let formatted = run(&["fmt", "--stdin", "--stdin-filename", "Cargo.toml"], Some(source.as_bytes()));
    assert_eq!(formatted.status.code(), Some(0), "{formatted:?}");
    assert_eq!(String::from_utf8(formatted.stdout).expect("formatted"), expected);
    let second = run(&["fix", "--stdin", "--stdin-filename", "Cargo.toml"], Some(expected.as_bytes()));
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(String::from_utf8(second.stdout).expect("second"), expected);
}
