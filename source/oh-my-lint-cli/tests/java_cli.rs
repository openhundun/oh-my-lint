use std::io::Write as _;
use std::process::{Command, Output, Stdio};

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

fn codes(output: &Output) -> Vec<String> {
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    body["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|finding| finding["code"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn check_reports_java_style_import_and_annotation_rules() {
    let source = b"import java.util.*;\nimport lombok.Data;\nimport lombok.extern.slf4j.Slf4j;\n@Slf4j\n@Data\npublic class Demo {\n    public void run() {\n        val name = \"x\";\n    }\n}\n";
    let output = run(&["check", "--stdin", "--lang", "java", "--json"], Some(source));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let mut found = codes(&output);
    found.sort();
    assert_eq!(found, vec!["java-imports-qualified", "java-lombok-annotation-order", "java-var-keyword"], "{output:?}");
}

#[test]
fn check_and_fix_java_hard_wrapped_comments_without_text_block_false_positives() {
    let source = b"class Demo {\n    // Events are classified where they are cheap to classify and then\n    // collapsed by the owner into a quiet window;\n}\n";
    let check = run(&["check", "--stdin", "--lang", "java", "--json"], Some(source));
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    assert_eq!(codes(&check), vec!["comment-hard-wrap"], "{check:?}");
    let fixed = run(&["fix", "--stdin", "--lang", "java"], Some(source));
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert_eq!(
        fixed.stdout,
        b"class Demo {\n    // Events are classified where they are cheap to classify and then collapsed by the owner into a quiet window;\n}\n"
    );
    let stderr = String::from_utf8_lossy(&fixed.stderr);
    assert!(stderr.contains("applied_codes=[\"comment-hard-wrap\"]"), "{stderr}");
    let block_source = b"class Demo {\n    String sql = \"\"\"\n        // Events are classified where they are cheap to classify and then\n        // collapsed by the owner into a quiet window;\n        \"\"\";\n}\n";
    let block = run(&["check", "--stdin", "--lang", "java", "--json"], Some(block_source));
    assert_eq!(block.status.code(), Some(0), "{block:?}");
    assert!(codes(&block).is_empty(), "{block:?}");
}

#[test]
fn check_and_fix_java_test_layout_only_with_ownership_range() {
    let source = b"class AccountTest {\n    @Test\n    void owned() {\n        // prepare\n        int value = 1;\n\n        assertEquals(1, value);\n    }\n\n    @Test\n    void legacy() {\n        // keep\n        int value = 2;\n\n        assertEquals(2, value);\n    }\n}\n";
    let whole = run(&["check", "--stdin", "--lang", "java", "--json"], Some(source));
    assert_eq!(whole.status.code(), Some(0), "{whole:?}");
    let ranged = run(&["check", "--stdin", "--lang", "java", "--range", "2:1-8:1", "--json"], Some(source));
    assert_eq!(ranged.status.code(), Some(1), "{ranged:?}");
    let found = codes(&ranged);
    assert!(!found.is_empty(), "{ranged:?}");
    assert!(found.iter().all(|code| code == "java-test-source-layout"), "{ranged:?}");
    let fixed = run(&["fix", "--stdin", "--lang", "java", "--range", "2:1-8:1"], Some(source));
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    assert_eq!(
        fixed.stdout,
        b"class AccountTest {\n    @Test\n    void owned() {\n        int value = 1;\n        assertEquals(1, value);\n    }\n\n    @Test\n    void legacy() {\n        // keep\n        int value = 2;\n\n        assertEquals(2, value);\n    }\n}\n"
    );
    let stderr = String::from_utf8_lossy(&fixed.stderr);
    assert!(stderr.contains("applied_codes=[\"java-test-source-layout\"]"), "{stderr}");
}

#[test]
fn dialect_and_fmt_reject_java_as_expected() {
    let dialect = run(&["check", "--stdin", "--stdin-filename", "Demo.java", "--dialect", "postgres"], Some(b"class Demo {}\n"));
    assert_eq!(dialect.status.code(), Some(2), "{dialect:?}");
    assert!(String::from_utf8_lossy(&dialect.stderr).contains("--dialect is not supported for java inputs"));
    let fmt = run(&["fmt", "--stdin", "--lang", "java"], Some(b"class Demo {}\n"));
    assert_eq!(fmt.status.code(), Some(2), "{fmt:?}");
    assert!(String::from_utf8_lossy(&fmt.stderr).contains("unsupported Java formatting"));
    let broken = run(&["check", "--stdin", "--lang", "java"], Some(b"class Demo {"));
    assert_eq!(broken.status.code(), Some(2), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stderr).contains("could not parse Java"));
}

#[test]
fn rules_and_explain_expose_java_families() {
    let rules = run(&["rules", "--json"], None);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let ids: Vec<&str> = body.as_array().expect("array").iter().map(|item| item["id"].as_str().expect("id")).collect();
    assert!(ids.contains(&"java-imports"), "{ids:?}");
    assert!(ids.contains(&"java-style"), "{ids:?}");
    assert!(ids.contains(&"java-test-layout"), "{ids:?}");
    let explain = run(&["explain", "java-test-source-layout"], None);
    assert_eq!(explain.status.code(), Some(0), "{explain:?}");
    assert!(String::from_utf8_lossy(&explain.stdout).contains("Keep owned JUnit test methods free of comments and blank lines"));
}
