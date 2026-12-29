use std::path::Path;

use oh_my_lint_lib_core::error::Error;
use oh_my_lint_lib_core::model::Severity;
use oh_my_lint_lib_core::span::Span;

use super::*;

const PATH: &str = "Sample.java";

fn codes(analysis: &Analysis) -> Vec<&str> {
    analysis.findings.iter().filter_map(|located| located.finding.code.as_deref()).collect()
}

fn range_options(start: usize, end: usize) -> Options {
    Options { ownership_range: Some(Span::new(start, end)) }
}

fn documented(code: &str) -> bool {
    rule_families().iter().flat_map(|family| family.codes).any(|doc| doc.code == code)
}

#[test]
fn reports_parse_errors_as_unsupported() {
    for source in [
        "class Broken {",
        "class Broken { void run( { }",
        "class Broken { String value = \"unterminated; }",
        "class Broken { String value = \"\"\"unterminated }",
    ] {
        let error = analyze(Path::new(PATH), source, &Options::default()).expect_err("malformed Java must fail");
        assert!(matches!(error, Error::Unsupported(_)), "{source}: {error:?}");
        assert_eq!(error.to_string(), "Sample.java: could not parse Java", "{source}");
        let error = fix(Path::new(PATH), source, &Options::default()).expect_err("fix must reject malformed Java");
        assert_eq!(error.to_string(), "Sample.java: could not parse Java", "{source}");
    }
}

#[test]
fn reports_wildcard_import_at_declaration_span() {
    let source = "package demo;\n\nimport java.util.*;\nimport static org.junit.Assert.*;\nimport java.util.List;\n\nclass Sample {}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(codes(&analysis), vec!["java-imports-qualified", "java-imports-qualified"]);
    let expected = ["import java.util.*;", "import static org.junit.Assert.*;"];
    for (located, expected) in analysis.findings.iter().zip(expected) {
        assert_eq!(located.block_span, Span::new(0, source.len()));
        assert_eq!(located.finding.rule, "java-imports");
        assert_eq!(located.finding.severity, Severity::Warning);
        assert!(!located.fixable);
        assert!(located.finding.fix.is_none());
        assert_eq!(&source[located.finding.span.start..located.finding.span.end], expected);
        assert!(located.finding.message.contains("explicit single-class imports"), "{}", located.finding.message);
        assert!(documented(located.finding.code.as_deref().unwrap_or("")));
    }
    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    assert!(matches!(fixed.text, std::borrow::Cow::Borrowed(_)));
    assert!(fixed.applied.is_empty());
    assert!(fixed.applied_codes.is_empty());
    assert_eq!(codes(&Analysis { findings: fixed.remaining }).len(), 2);
}

#[test]
fn reports_out_of_order_lombok_annotations_on_declarations() {
    let source = "import lombok.AllArgsConstructor;\nimport lombok.Builder;\nimport lombok.Data;\nimport lombok.NoArgsConstructor;\nimport lombok.Slf4j;\n\n@Builder\n@NoArgsConstructor\n@Data\npublic class Sample {}\n\n@Builder\n@Data\nenum Mode { A }\n\n@AllArgsConstructor\n@Data\ninterface Api {}\n\n@Slf4j\n@NoArgsConstructor\nrecord Row(int id) {}\n\n@Data\n@Custom\n@AllArgsConstructor\n@Builder\npublic class Good {}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(
        codes(&analysis),
        vec![
            "java-lombok-annotation-order",
            "java-lombok-annotation-order",
            "java-lombok-annotation-order",
            "java-lombok-annotation-order",
            "java-lombok-annotation-order",
        ]
    );
    let expected = ["@NoArgsConstructor", "@Data", "@Data", "@Data", "@NoArgsConstructor"];
    for (located, expected) in analysis.findings.iter().zip(expected) {
        assert_eq!(located.finding.rule, "java-style");
        assert_eq!(located.finding.severity, Severity::Warning);
        assert!(!located.fixable);
        assert!(located.finding.fix.is_none());
        assert_eq!(&source[located.finding.span.start..located.finding.span.end], expected);
        assert!(located.finding.message.contains(expected), "{}", located.finding.message);
        assert!(documented(located.finding.code.as_deref().unwrap_or("")));
    }
}

#[test]
fn reports_lombok_val_and_recommends_var() {
    let source = "import java.util.List;\n\nclass Sample {\n    void load() {\n        val items = List.of(1);\n        lombok.val first = items.get(0);\n        var other = first;\n        String value = \"val\";\n    }\n}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(codes(&analysis), vec!["java-var-keyword", "java-var-keyword"]);
    let expected = ["val", "lombok.val"];
    for (located, expected) in analysis.findings.iter().zip(expected) {
        assert_eq!(located.finding.rule, "java-style");
        assert_eq!(located.finding.severity, Severity::Warning);
        assert!(!located.fixable);
        assert!(located.finding.fix.is_none());
        assert!(located.finding.message.contains("var"), "{}", located.finding.message);
        assert_eq!(&source[located.finding.span.start..located.finding.span.end], expected);
        assert!(documented(located.finding.code.as_deref().unwrap_or("")));
    }
    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    assert!(matches!(fixed.text, std::borrow::Cow::Borrowed(_)));
    assert!(fixed.applied.is_empty());
    assert_eq!(fixed.remaining.len(), 2);
}

#[test]
fn joins_chinese_doc_comment_hard_wrap_without_panicking() {
    let source = "class Sample {\n    void run() {\n        /// 同一张元信息表的所有非空加密选择必须使用同一密钥实例；请求可覆盖已有密钥或解绑,\n        /// 任一最终状态不一致则整批拒绝，不修改分级、等级或脱敏字段。\n    }\n}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(codes(&analysis), vec!["comment-hard-wrap"]);
    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    let expected = "class Sample {\n    void run() {\n        /// 同一张元信息表的所有非空加密选择必须使用同一密钥实例；请求可覆盖已有密钥或解绑, 任一最终状态不一致则整批拒绝，不修改分级、等级或脱敏字段。\n    }\n}\n";
    assert_eq!(fixed.text, expected);
    assert_eq!(fixed.applied, vec!["comment-wrap"]);
    assert_eq!(fixed.applied_codes, vec!["comment-hard-wrap"]);
    assert!(fixed.remaining.is_empty());
    let again = fix(Path::new(PATH), &fixed.text, &Options::default()).expect("fix again");
    assert!(matches!(again.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(again.text, expected);
    assert!(again.remaining.is_empty());
}

#[test]
fn joins_two_line_doc_comment_hard_wrap_and_is_idempotent() {
    let source = "class Sample {\n    void run() {\n        /// Events are classified where they are cheap to classify and then\n        /// collapsed by the owner into a quiet window;\n    }\n}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(codes(&analysis), vec!["comment-hard-wrap"]);
    let located = &analysis.findings[0];
    assert_eq!(located.block_span, Span::new(0, source.len()));
    assert_eq!(located.finding.rule, "comment-wrap");
    assert_eq!(located.finding.severity, Severity::Error);
    assert_eq!(located.finding.message, "comment text is hard-wrapped; keep the whole sentence on one line");
    assert!(!documented("comment-hard-wrap"));
    assert!(!rule_families().iter().any(|family| family.id == "comment-wrap"));
    assert!(located.fixable);
    assert!(located.finding.fix.is_some());

    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    let expected = "class Sample {\n    void run() {\n        /// Events are classified where they are cheap to classify and then collapsed by the owner into a quiet window;\n    }\n}\n";
    assert_eq!(fixed.text, expected);
    assert_eq!(fixed.applied, vec!["comment-wrap"]);
    assert_eq!(fixed.applied_codes, vec!["comment-hard-wrap"]);
    assert!(fixed.remaining.is_empty());
    analyze(Path::new(PATH), &fixed.text, &Options::default()).expect("fixed source parses");

    let again = fix(Path::new(PATH), &fixed.text, &Options::default()).expect("fix again");
    assert!(matches!(again.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(again.text, expected);
    assert!(again.applied.is_empty());
    assert!(again.applied_codes.is_empty());
    assert!(again.remaining.is_empty());
}

#[test]
fn joins_three_line_comment_group_into_single_edit_and_is_idempotent() {
    let source = "class Sample {\n    void run() {\n        // Events are classified where they are cheap to classify and then\n        // collapsed by the owner into a quiet window and kept ready for drain\n        // before the next batch starts;\n    }\n}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(codes(&analysis), vec!["comment-hard-wrap", "comment-hard-wrap"]);
    assert!(analysis.findings.iter().all(|located| located.fixable && located.finding.rule == "comment-wrap"));

    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    let expected = "class Sample {\n    void run() {\n        // Events are classified where they are cheap to classify and then collapsed by the owner into a quiet window and kept ready for drain before the next batch starts;\n    }\n}\n";
    assert_eq!(fixed.text, expected);
    assert_eq!(fixed.applied, vec!["comment-wrap"]);
    assert_eq!(fixed.applied_codes, vec!["comment-hard-wrap"]);
    assert!(fixed.remaining.is_empty());
    analyze(Path::new(PATH), &fixed.text, &Options::default()).expect("fixed source parses");

    let again = fix(Path::new(PATH), &fixed.text, &Options::default()).expect("fix again");
    assert!(matches!(again.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(again.text, expected);
    assert!(again.applied.is_empty());
    assert!(again.remaining.is_empty());
}

#[test]
fn leaves_block_comments_unfixable() {
    let source = "class Sample {\n    /*\n     * Events are classified where they are cheap to classify and then\n     * collapsed by the owner into a quiet window;\n     */\n}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert_eq!(codes(&analysis), vec!["comment-hard-wrap"]);
    let located = &analysis.findings[0];
    assert_eq!(located.finding.rule, "comment-wrap");
    assert_eq!(located.finding.severity, Severity::Error);
    assert!(!located.fixable);
    assert!(located.finding.fix.is_none());
    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    assert!(matches!(fixed.text, std::borrow::Cow::Borrowed(_)));
    assert!(fixed.applied.is_empty());
    assert!(fixed.applied_codes.is_empty());
    assert_eq!(fixed.remaining.len(), 1);
}

#[test]
fn ignores_comment_like_lines_inside_text_blocks() {
    let source = "class Sample {\n    void run() {\n        String text = \"\"\"\n            // Events are classified where they are cheap to classify and then\n            // collapsed by the owner into a quiet window;\n            \"\"\";\n    }\n}\n";
    let analysis = analyze(Path::new(PATH), source, &Options::default()).expect("analyze");
    assert!(analysis.findings.is_empty(), "{:?}", codes(&analysis));
    let fixed = fix(Path::new(PATH), source, &Options::default()).expect("fix");
    assert!(matches!(fixed.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(fixed.text, source);
    assert!(fixed.applied.is_empty());
    assert!(fixed.remaining.is_empty());
}

#[test]
fn applies_comment_wrap_only_to_findings_intersecting_ownership_range() {
    let source = "class Sample {\n    // Events are classified where they are cheap to classify and then\n    // collapsed by the owner into a quiet window;\n    void run() {\n        // Events are classified where they are cheap to classify and then\n        // collapsed by the owner into a quiet window;\n    }\n}\n";
    let start = source.find("// Events").expect("first marker");
    let second = source[start + 2..].find("// Events").expect("second marker") + start + 2;
    let end = source[second..].find("quiet window;").expect("second target") + second + "quiet window;".len();
    let options = range_options(second, end);
    let fixed = fix(Path::new(PATH), source, &options).expect("fix");
    let expected = "class Sample {\n    // Events are classified where they are cheap to classify and then\n    // collapsed by the owner into a quiet window;\n    void run() {\n        // Events are classified where they are cheap to classify and then collapsed by the owner into a quiet window;\n    }\n}\n";
    assert_eq!(fixed.text, expected);
    assert_eq!(fixed.applied, vec!["comment-wrap"]);
    assert_eq!(fixed.applied_codes, vec!["comment-hard-wrap"]);
    assert!(fixed.remaining.is_empty());
    let remaining = analyze(Path::new(PATH), &fixed.text, &Options::default()).expect("analyze fixed").findings;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].finding.code.as_deref(), Some("comment-hard-wrap"));
}

const LAYOUT_SOURCE: &str = "import org.junit.jupiter.api.Test;\n\nclass SampleTest {\n    @Test\n    void owned() {\n        // standalone note\n        String text = \"\"\"\n            // wrapped inside text block line one keeps going without punctuation\n            // continuation inside text block stays untouched;\n            \n            \"\"\";\n        int value = 1; // trailing note\n        /* block note */\n        int other = /* inline */ 2;\n\n\n        assertEquals(value, other);\n    }\n\n    @Test\n    void other() {\n        // keep this comment\n        int x = 1;\n\n        assertEquals(1, x);\n    }\n}\n";

#[test]
fn test_layout_requires_ownership_range_and_removes_only_owned_method_noise() {
    let source = LAYOUT_SOURCE;
    let no_range = analyze(Path::new(PATH), source, &Options::default()).expect("analyze without range");
    assert!(!codes(&no_range).contains(&"java-test-source-layout"), "{:?}", codes(&no_range));
    assert!(no_range.findings.is_empty(), "{:?}", no_range.findings.iter().map(|f| &f.finding.code).collect::<Vec<_>>());
    let unchanged = fix(Path::new(PATH), source, &Options::default()).expect("fix without range");
    assert!(matches!(unchanged.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(unchanged.text, source);

    let start = source.find("@Test\n    void owned").expect("owned method");
    let end = source.find("@Test\n    void other").expect("other method");
    let options = range_options(start, end);
    let analysis = analyze(Path::new(PATH), source, &options).expect("analyze with range");
    assert_eq!(analysis.findings.len(), 6, "{:?}", analysis.findings.iter().map(|f| &f.finding).collect::<Vec<_>>());
    assert!(analysis.findings.iter().all(|located| {
        let finding = &located.finding;
        finding.rule == "java-test-layout"
            && finding.code.as_deref() == Some("java-test-source-layout")
            && finding.severity == Severity::Warning
            && located.fixable
            && located.block_span == Span::new(0, source.len())
            && documented(finding.code.as_deref().unwrap_or(""))
    }));
    assert!(
        analysis
            .findings
            .iter()
            .any(|located| &source[located.finding.span.start..located.finding.span.end] == "// standalone note")
    );
    assert!(
        analysis
            .findings
            .iter()
            .any(|located| &source[located.finding.span.start..located.finding.span.end] == "// trailing note")
    );
    assert!(
        analysis
            .findings
            .iter()
            .any(|located| &source[located.finding.span.start..located.finding.span.end] == "/* block note */")
    );
    assert!(analysis.findings.iter().any(|located| &source[located.finding.span.start..located.finding.span.end] == "/* inline */"));
    assert!(
        analysis
            .findings
            .iter()
            .filter(|located| source[located.finding.span.start..located.finding.span.end].trim().is_empty())
            .count()
            == 2
    );

    let fixed = fix(Path::new(PATH), source, &options).expect("fix with range");
    let expected = "import org.junit.jupiter.api.Test;\n\nclass SampleTest {\n    @Test\n    void owned() {\n        String text = \"\"\"\n            // wrapped inside text block line one keeps going without punctuation\n            // continuation inside text block stays untouched;\n            \n            \"\"\";\n        int value = 1;\n        int other = 2;\n        assertEquals(value, other);\n    }\n\n    @Test\n    void other() {\n        // keep this comment\n        int x = 1;\n\n        assertEquals(1, x);\n    }\n}\n";
    assert_eq!(fixed.text, expected);
    assert_eq!(fixed.applied, vec!["java-test-layout"]);
    assert_eq!(fixed.applied_codes, vec!["java-test-source-layout"]);
    assert!(fixed.remaining.is_empty(), "{:?}", fixed.remaining.iter().map(|f| &f.finding.code).collect::<Vec<_>>());
    analyze(Path::new(PATH), &fixed.text, &Options::default()).expect("fixed source parses");

    let again_start = fixed.text.find("@Test\n    void owned").expect("fixed owned method");
    let again_end = fixed.text.find("@Test\n    void other").expect("fixed other method");
    let again = fix(Path::new(PATH), &fixed.text, &range_options(again_start, again_end)).expect("fix again");
    assert!(matches!(again.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(again.text, expected);
    assert!(again.applied.is_empty());
    assert!(again.applied_codes.is_empty());
    assert!(again.remaining.is_empty());
}

#[test]
fn preserves_other_methods_inside_ownership_range_if_not_junit_tests() {
    let source = "class SampleTest {\n    @Test\n    void owned() {\n        int value = 1;\n    }\n\n    void helper() {\n        // helper comment stays\n        int x = 1;\n\n        x += value();\n    }\n}\n";
    let start = source.find("void owned").expect("owned");
    let end = source.find("void helper").expect("helper");
    let fixed = fix(Path::new(PATH), source, &range_options(start, end)).expect("fix");
    assert!(matches!(fixed.text, std::borrow::Cow::Borrowed(_)));
    assert_eq!(fixed.text, source);
}

#[test]
fn range_fix_filters_unrelated_remaining_findings() {
    let source = "import java.util.*;\n\nclass SampleTest {\n    @Test\n    void owned() {\n        // remove me\n        int value = 1;\n    }\n}\n";
    let start = source.find("void owned").expect("owned");
    let end = start + source[start..].find("\n}").expect("end");
    let options = range_options(start, end);
    let fixed = fix(Path::new(PATH), source, &options).expect("fix");
    assert_eq!(
        fixed.text,
        "import java.util.*;\n\nclass SampleTest {\n    @Test\n    void owned() {\n        int value = 1;\n    }\n}\n"
    );
    assert_eq!(fixed.applied, vec!["java-test-layout"]);
    assert_eq!(fixed.applied_codes, vec!["java-test-source-layout"]);
    assert!(fixed.remaining.is_empty(), "{:?}", fixed.remaining.iter().map(|f| &f.finding.code).collect::<Vec<_>>());
}

#[test]
fn publishes_every_rule_code_once_without_comment_wrap_duplicate() {
    let families = rule_families();
    assert_eq!(families.iter().map(|family| family.id).collect::<Vec<_>>(), vec!["java-imports", "java-style", "java-test-layout"]);
    let codes: Vec<&str> = families.iter().flat_map(|family| family.codes.iter().map(|doc| doc.code)).collect();
    assert_eq!(codes.len(), 4);
    for expected in ["java-imports-qualified", "java-lombok-annotation-order", "java-var-keyword", "java-test-source-layout"] {
        assert_eq!(codes.iter().filter(|code| **code == expected).count(), 1, "{expected}: {codes:?}");
    }
    assert!(!codes.contains(&"comment-hard-wrap"));
    assert!(!families.iter().any(|family| family.id == "comment-wrap"));
    for family in families {
        assert!(!family.description.is_empty());
        for doc in family.codes {
            for field in [doc.description, doc.applies_to, doc.when, doc.layout, doc.rationale, doc.before, doc.after] {
                assert!(!field.is_empty(), "{}", doc.code);
            }
        }
    }
    let layout_doc = families.iter().flat_map(|family| family.codes).find(|doc| doc.code == "java-test-source-layout").expect("layout doc");
    assert!(layout_doc.applies_to.contains("ownership_range"));
    assert!(layout_doc.when.contains("ownership_range"));
    assert!(layout_doc.layout.contains("ownership_range"));
}
