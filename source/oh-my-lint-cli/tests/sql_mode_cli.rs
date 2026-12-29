use std::io::Write as _;
use std::process::{Command, Output, Stdio};

fn run(args: &[&str], source: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oh-my-lint"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start oh-my-lint");
    child.stdin.take().expect("piped stdin").write_all(source).expect("write stdin");
    child.wait_with_output().expect("wait for oh-my-lint")
}

const UNSUPPORTED_STATEMENT: &[u8] = b"ALTER FOREIGN TABLE t ADD COLUMN c INT;";

#[test]
fn fix_conservative_skips_unsupported_statement_while_best_effort_normalizes_tokens() {
    let conservative = run(&["fix", "--stdin", "--lang", "sql", "--format-mode", "conservative"], UNSUPPORTED_STATEMENT);
    assert_eq!(conservative.status.code(), Some(0), "{conservative:?}");
    assert_eq!(conservative.stdout, UNSUPPORTED_STATEMENT);
    assert!(!String::from_utf8_lossy(&conservative.stderr).contains("applied_codes"), "{conservative:?}");

    for args in [&["fix", "--stdin", "--lang", "sql", "--format-mode", "best-effort"][..], &["fix", "--stdin", "--lang", "sql"][..]] {
        let best_effort = run(args, UNSUPPORTED_STATEMENT);
        assert_eq!(best_effort.status.code(), Some(0), "{best_effort:?}");
        assert_eq!(best_effort.stdout, b"alter foreign table t add column c int;");
    }
}

#[test]
fn fmt_conservative_keeps_unsupported_statements_and_formats_supported_queries() {
    let unsupported = run(&["fmt", "--stdin", "--lang", "sql", "--format-mode", "conservative"], UNSUPPORTED_STATEMENT);
    assert_eq!(unsupported.status.code(), Some(0), "{unsupported:?}");
    assert_eq!(unsupported.stdout, UNSUPPORTED_STATEMENT);
    assert!(unsupported.stderr.is_empty(), "{unsupported:?}");

    let supported = run(&["fmt", "--stdin", "--lang", "sql", "--format-mode", "conservative"], b"SELECT A FROM T WHERE X=1;");
    assert_eq!(supported.status.code(), Some(0), "{supported:?}");
    assert_eq!(supported.stdout, b"select a from t where x = 1;");
    assert!(supported.stderr.is_empty(), "{supported:?}");
}

#[test]
fn check_conservative_silences_unsupported_statements_that_best_effort_reports() {
    let conservative = run(&["check", "--stdin", "--lang", "sql", "--format-mode", "conservative", "--json"], UNSUPPORTED_STATEMENT);
    assert_eq!(conservative.status.code(), Some(0), "{conservative:?}");
    let output: serde_json::Value = serde_json::from_slice(&conservative.stdout).expect("check JSON");
    assert_eq!(output["findings"], serde_json::json!([]), "{output}");
    assert!(conservative.stderr.is_empty(), "{conservative:?}");

    let best_effort = run(&["check", "--stdin", "--lang", "sql", "--format-mode", "best-effort", "--json"], UNSUPPORTED_STATEMENT);
    assert_eq!(best_effort.status.code(), Some(1), "{best_effort:?}");
    let output: serde_json::Value = serde_json::from_slice(&best_effort.stdout).expect("check JSON");
    assert!(!output["findings"].as_array().expect("findings array").is_empty(), "{output}");
    assert!(best_effort.stderr.is_empty(), "{best_effort:?}");
}
