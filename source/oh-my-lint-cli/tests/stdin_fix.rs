use std::io::Write as _;
use std::process::{Command, Output, Stdio};

fn fix_stdin(source: &[u8], args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oh-my-lint"))
        .args(["fix", "--stdin"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start oh-my-lint");
    child.stdin.take().expect("piped stdin").write_all(source).expect("write stdin");
    child.wait_with_output().expect("wait for oh-my-lint")
}

#[test]
fn clean_or_unrecognized_source_passes_through_exactly() {
    for source in ["select 1;", "select 1;\n", "\n\nselect 1;\n\n\n", "\n\t \n", ""] {
        let output = fix_stdin(source.as_bytes(), &["--lang", "sql"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(output.stdout, source.as_bytes());
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

#[test]
fn changed_sql_preserves_boundaries_and_exits_successfully() {
    for (source, expected) in [("select 1", "select 1;"), ("select 1\n", "select 1;\n"), ("\n\nselect 1\n\n\n", "\n\nselect 1;\n\n\n")] {
        let output = fix_stdin(source.as_bytes(), &["--lang", "sql"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(output.stdout, expected.as_bytes());
        assert!(String::from_utf8_lossy(&output.stderr).contains("applied_codes=[\"terminate-final-statement\"]"), "{output:?}");
    }
}

#[test]
fn dry_run_prints_the_prospective_document_and_reports_changes() {
    let output = fix_stdin(b"\n\nselect 1", &["--lang", "sql", "--dry-run"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, b"\n\nselect 1;");
    assert_eq!(output.stderr, b"stdin.sql [3:1-3:9] applied_codes=[\"terminate-final-statement\"]\n");

    let clean = fix_stdin(b"select 1;", &["--lang", "sql", "--dry-run"]);
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, b"select 1;");
    assert!(clean.stderr.is_empty(), "{clean:?}");
}

#[test]
fn diff_and_json_remain_block_previews() {
    let patch = oh_my_lint_lib::core::diff::unified("stdin.sql", "select 1", "select 1;");
    let diff = fix_stdin(b"\nselect 1\n", &["--lang", "sql", "--diff"]);
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    assert_eq!(diff.stdout, patch.as_bytes());
    assert_eq!(diff.stderr, b"stdin.sql [2:1-2:9] applied_codes=[\"terminate-final-statement\"]\n");

    let json = fix_stdin(b"\nselect 1\n", &["--lang", "sql", "--json"]);
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert!(json.stderr.is_empty(), "{json:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&json.stdout).expect("fix JSON"),
        serde_json::json!([{
            "file": "stdin.sql",
            "block_range": "2:1-2:9",
            "fixed_text": "select 1;",
            "patch": patch,
            "applied": ["sql-break"],
            "applied_codes": ["terminate-final-statement"],
            "skipped": [],
            "remaining": [],
            "written": false
        }])
    );

    for (flag, expected) in [("--diff", &b""[..]), ("--json", &b"[]\n"[..])] {
        let clean = fix_stdin(b"select 1;\n", &["--lang", "sql", flag]);
        assert_eq!(clean.status.code(), Some(0), "{clean:?}");
        assert_eq!(clean.stdout, expected);
        assert!(clean.stderr.is_empty(), "{clean:?}");
    }
}

#[test]
fn mysql_dialect_formats_keywords_without_lowercasing_identifiers() {
    let output = fix_stdin(b"SELECT SQL_CALC_FOUND_ROWS Foo FROM MyTable WHERE ID = 1;\n", &["--lang", "sql", "--dialect", "mysql"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"select sql_calc_found_rows Foo from MyTable where ID = 1;\n");
}
