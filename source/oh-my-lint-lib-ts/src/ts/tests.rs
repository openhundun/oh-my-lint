use std::path::Path;

use super::*;
use oh_my_lint_lib_core::error::Error;

const PATH: &str = "sample.ts";

fn codes(analysis: &Analysis) -> Vec<&str> {
    analysis.findings.iter().filter_map(|located| located.finding.code.as_deref()).collect()
}

#[test]
fn reports_top_level_functions_except_main() {
    let source = "async function main(): Promise<void> {}\nfunction helper(): number { return 1; }\nconst arrow = () => 1;\nclass Helpers { static ok(): number { return 1; } }\nconst value = { method: () => 1 };\n";
    let analysis = analyze(Path::new(PATH), source).expect("analyze");
    assert_eq!(codes(&analysis), vec!["ts-no-top-level-functions", "ts-no-top-level-functions"]);
    for located in &analysis.findings {
        assert_eq!(located.finding.rule, "ts-structure");
        assert_eq!(located.finding.severity, Severity::Warning);
        assert!(!located.fixable);
        assert!(located.finding.fix.is_none());
    }
    assert!(analysis.findings[0].finding.message.contains("helper"));
    assert!(analysis.findings[1].finding.message.contains("arrow"));
    assert!(
        analyze(Path::new(PATH), "async function main(): Promise<void> {}\nclass Helpers { static ok(): number { return 1; } }\n")
            .expect("clean")
            .findings
            .is_empty()
    );
}

#[test]
fn reports_mixed_object_keys_and_fixes_all_data_keys() {
    let source = "const headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };\n";
    let analysis = analyze(Path::new(PATH), source).expect("analyze");
    assert_eq!(codes(&analysis), vec!["ts-object-key-consistency", "ts-object-key-consistency"]);
    assert!(analysis.findings.iter().all(|located| located.fixable && located.finding.rule == "ts-object-keys"));
    let fixed = fix(Path::new(PATH), source).expect("fix");
    assert_eq!(fixed.text, "const headers = { [\"content-type\"]: \"application/json\", [\"authorization\"]: \"Bearer token\" };\n");
    assert_eq!(fixed.applied, vec!["ts-object-keys"]);
    assert_eq!(fixed.applied_codes, vec!["ts-object-key-consistency"]);
    assert!(fixed.remaining.is_empty());
    let again = fix(Path::new(PATH), &fixed.text).expect("fix again");
    assert_eq!(again.text, "const headers = { [\"content-type\"]: \"application/json\", [\"authorization\"]: \"Bearer token\" };\n");
    assert!(again.applied.is_empty());
    assert!(again.applied_codes.is_empty());
}

#[test]
fn accepts_already_consistent_and_plain_objects() {
    for source in [
        "const headers = { [\"content-type\"]: \"x\", [\"authorization\"]: \"y\" };\n",
        "const plain = { foo: 1, bar: 2 };\n",
        "const empty = {};\n",
        "const types = { foo: \"a\" } as Record<string, string>;\n",
    ] {
        let analysis = analyze(Path::new(PATH), source).expect("analyze");
        assert!(analysis.findings.is_empty(), "{source}: {:?}", codes(&analysis));
    }
}

#[test]
fn removes_quotes_and_brackets_when_no_key_requires_quotes() {
    let cases = [
        ("const o = { [\"foo\"]: 1, bar: 2 };\n", "const o = { foo: 1, bar: 2 };\n"),
        ("const o = { \"foo\": 1, bar: 2 };\n", "const o = { foo: 1, bar: 2 };\n"),
        ("const o = { ['content-type']: 1 };\n", "const o = { [\"content-type\"]: 1 };\n"),
    ];
    for (source, expected) in cases {
        let fixed = fix(Path::new(PATH), source).expect("fix");
        assert_eq!(fixed.text, expected, "{source}");
        assert!(fixed.remaining.is_empty(), "{source}");
    }
}

#[test]
fn skips_non_plain_or_unsafe_objects() {
    let cases = [
        "const o = { [\"content-type\"]: x, foo };\n",
        "const o = { [\"content-type\"]: x, foo() { return 1; } };\n",
        "const o = { [\"content-type\"]: x, get foo() { return 1; } };\n",
        "const o = { [\"content-type\"]: x, ...rest, bar: 1 };\n",
        "const o = { \"__proto__\": x, foo: 1 };\n",
        "const o = { \"content-type\": 1, 2: 3 };\n",
        "const o = { [key]: 1, foo: 2 };\n",
        "const o = { \"content-type\": 1, \"\\u0061\": 2 };\n",
        "const o = { \"content-type\": 1, \"a\\\\b\": 2 };\n",
    ];
    for source in cases {
        let analysis = analyze(Path::new(PATH), source).expect("analyze");
        assert!(analysis.findings.is_empty(), "{source}: {:?}", codes(&analysis));
    }
}

#[test]
fn visits_nested_objects_and_applies_all_edits() {
    let source = "const o = { \"content-type\": { foo: 1, \"bar-baz\": 2 } };\n";
    let analysis = analyze(Path::new(PATH), source).expect("analyze");
    assert_eq!(codes(&analysis), vec!["ts-object-key-consistency", "ts-object-key-consistency", "ts-object-key-consistency"]);
    let fixed = fix(Path::new(PATH), source).expect("fix");
    assert_eq!(fixed.text, "const o = { [\"content-type\"]: { [\"foo\"]: 1, [\"bar-baz\"]: 2 } };\n");
    assert!(fixed.remaining.is_empty());
}

#[test]
fn parses_tsx_and_reports_parse_errors() {
    let source = "export const o = { \"content-type\": 1, foo: 2 };\n";
    let fixed = fix(Path::new("component.tsx"), source).expect("tsx fix");
    assert_eq!(fixed.text, "export const o = { [\"content-type\"]: 1, [\"foo\"]: 2 };\n");
    let error = analyze(Path::new(PATH), "function broken(").expect_err("parse error");
    assert!(matches!(error, Error::Unsupported(_)), "{error:?}");
}

#[test]
fn publishes_rule_families_and_docs() {
    let families = rule_families();
    assert_eq!(families.iter().map(|family| family.id).collect::<Vec<_>>(), vec!["ts-structure", "ts-object-keys"]);
    assert_eq!(families[0].codes[0].code, "ts-no-top-level-functions");
    assert_eq!(families[1].codes[0].code, "ts-object-key-consistency");
}
