use std::borrow::Cow;
use std::path::Path;

use oh_my_lint_lib_core::error::Error;
use oh_my_lint_lib_core::model::{FixSafety, FixScope, Language, Severity};
use oh_my_lint_lib_core::source::Document;
use oh_my_lint_lib_core::span::Span;

use super::spacing;
use super::{analyze, analyze_range, fix, fix_range, format, format_range, rule_families};

const PATH: &str = "notes.md";

fn format_text(text: &str) -> String {
    format(Path::new(PATH), text).expect("format markdown")
}

fn findings_count(text: &str) -> usize {
    analyze(Path::new(PATH), text).expect("analyze markdown").findings.len()
}
#[test]
fn plain_mixed_text_inserts_spaces_between_cjk_and_latin() {
    assert_eq!(format_text("中文English 123混排;"), "中文 English 123 混排;");
    assert_eq!(format_text("# 中文English\n"), "# 中文 English\n");
    assert_eq!(format_text("- 中文English\n"), "- 中文 English\n");
    assert_eq!(format_text("> 中文English\n"), "> 中文 English\n");
    let table = "| 中文English | 123混排 |\n| --- | --- |\n| 中文English | 123混排 |\n";
    let expected = "| 中文 English | 123 混排 |\n| --- | --- |\n| 中文 English | 123 混排 |\n";
    assert_eq!(format_text(table), expected);
    let cells = "| 中文 | English |\n| --- | --- |\n| 中文 | English |\n";
    assert_eq!(format_text(cells), cells);
}
#[test]
fn inline_code_keeps_content_and_spaces_outer_boundaries() {
    assert_eq!(format_text("使用`oh-my-lint`格式化SQL文件;"), "使用 `oh-my-lint` 格式化 SQL 文件;");
    assert_eq!(format_text("使用`--flag`命令"), "使用 `--flag` 命令");
    assert_eq!(format_text("`中文English`"), "`中文English`");
    assert_eq!(format_text("中文`code`English"), "中文 `code` English");
    assert_eq!(format_text("run`cmd`arg"), "run `cmd` arg");
    assert_eq!(format_text("中文`中文`英文"), "中文 `中文` 英文");
    assert_eq!(format_text("中文[`code`](https://example.com)English"), "中文 [`code`](https://example.com) English");
    assert_eq!(format_text("```\n中文English\n```\n"), "```\n中文English\n```\n");
    assert_eq!(format_text("    中文English\n"), "    中文English\n");
}
#[test]
fn emphasis_strong_and_links_space_outside_markup() {
    assert_eq!(format_text("中文**English**中文"), "中文 **English** 中文");
    assert_eq!(format_text("中文*English*中文"), "中文 *English* 中文");
    assert_eq!(
        format_text("中文[English](https://example.com/中文English)中文"),
        "中文 [English](https://example.com/中文English) 中文"
    );
    let reference = "中文[English][ref]中文\n\n[ref]: https://example.com/中文English\n";
    let expected = "中文 [English][ref] 中文\n\n[ref]: https://example.com/中文English\n";
    assert_eq!(format_text(reference), expected);
    assert_eq!(format_text("中文[中文English](https://example.com)中文"), "中文[中文 English](https://example.com) 中文");
    assert_eq!(format_text("中文<https://example.com/中文English>中文"), "中文 <https://example.com/中文English> 中文");
    assert_eq!(format_text("中文~~English~~中文"), "中文 ~~English~~ 中文");
    assert_eq!(format_text("中文***English***中文"), "中文 ***English*** 中文");
    assert_eq!(format_text("中文**中文English**中文"), "中文**中文 English** 中文");
    assert_eq!(
        format_text("中文[English][]中文\n\n[English]: https://example.com\n"),
        "中文 [English][] 中文\n\n[English]: https://example.com\n"
    );
    assert_eq!(
        format_text("中文[English]中文\n\n[English]: https://example.com\n"),
        "中文 [English] 中文\n\n[English]: https://example.com\n"
    );
}
#[test]
fn clean_input_and_idempotence_hold() {
    let clean = "中文 English 123 混排;\n使用 `oh-my-lint` 格式化 SQL 文件;\n";
    assert_eq!(findings_count(clean), 0);
    let result = fix(Path::new(PATH), clean).expect("fix clean markdown");
    assert!(matches!(result.text, Cow::Borrowed(_)));
    assert!(result.applied.is_empty());
    assert!(result.applied_codes.is_empty());
    assert!(result.remaining.is_empty());
    let changed = "中文English\n";
    let result = fix(Path::new(PATH), changed).expect("fix changed markdown");
    assert!(matches!(result.text, Cow::Owned(_)));
    assert_eq!(result.text.as_ref(), "中文 English\n");
    assert_eq!(result.applied, ["md-spacing"]);
    assert_eq!(result.applied_codes, ["md-cjk-latin-spacing"]);
    assert!(result.remaining.is_empty());
    let mixed = fix(Path::new(PATH), "使用`oh-my-lint`格式化SQL文件;").expect("fix mixed markdown");
    assert_eq!(mixed.applied, ["md-spacing"]);
    assert_eq!(mixed.applied_codes, ["md-cjk-latin-spacing", "md-inline-code-spacing"]);
    assert!(mixed.remaining.is_empty());
    for fixture in [
        "中文English 123混排;",
        "使用`oh-my-lint`格式化SQL文件;",
        "中文`code`English",
        "中文**English**中文",
        "中文[English](https://example.com/中文English)中文",
        "| 中文English | 123混排 |\n| --- | --- |\n| 中文English | 123混排 |\n",
        "---\ntitle: 中文English\n---\n\n正文中文English\n",
        "+++\ntitle = \"中文English\"\n+++\n\n正文中文English\n",
        "<span>中文English</span>\n\n<div>\n中文English\n</div>\n",
    ] {
        let once = format_text(fixture);
        assert_eq!(format_text(&once), once);
        assert_eq!(findings_count(&once), 0);
    }
}
#[test]
fn front_matter_and_html_are_preserved() {
    let yaml = "---\ntitle: 中文English\n---\n\n中文English\n";
    assert_eq!(format_text(yaml), "---\ntitle: 中文English\n---\n\n中文 English\n");
    let toml = "+++\ntitle = \"中文English\"\n+++\n\n中文English\n";
    assert_eq!(format_text(toml), "+++\ntitle = \"中文English\"\n+++\n\n中文 English\n");
    let html_block = "<div>\n中文English\n</div>\n\n中文English\n";
    assert_eq!(format_text(html_block), "<div>\n中文English\n</div>\n\n中文 English\n");
    assert_eq!(format_text("<code>中文English</code>"), "<code>中文English</code>");
    assert_eq!(format_text("<pre>中文English</pre>"), "<pre>中文English</pre>");
    assert_eq!(format_text("<kbd>中文English</kbd>"), "<kbd>中文English</kbd>");
    assert_eq!(format_text("<span>中文English</span>"), "<span>中文 English</span>");
    assert_eq!(format_text("中文<span>English</span>中文"), "中文<span>English</span>中文");
}
#[test]
fn entities_escapes_punctuation_breaks_and_urls_stay_unchanged() {
    for unchanged in [
        "中文&amp;English",
        "中文-English",
        "中文.English",
        "中文、English",
        "中文\\-English",
        "中文\nEnglish",
        "中文  \nEnglish",
        "中文https://example.com/中文English",
        "中文https://example.com",
        "中文 www.example.com中文English",
        "mailto:中文English",
    ] {
        assert_eq!(format_text(unchanged), unchanged);
        assert_eq!(findings_count(unchanged), 0);
    }
}
#[test]
fn images_footnotes_task_lists_and_astral_cjk_are_safe() {
    assert_eq!(format_text("![中文English](https://example.com/中文English)"), "![中文English](https://example.com/中文English)");
    let footnotes = "中文[^1]English\n\n[^1]: 中文English\n";
    assert_eq!(format_text(footnotes), "中文[^1]English\n\n[^1]: 中文 English\n");
    let tasks = "- [ ] 中文English\n- [x] 中文English\n";
    assert_eq!(format_text(tasks), "- [ ] 中文 English\n- [x] 中文 English\n");
    assert_eq!(format_text("𠀀English"), "𠀀 English");
    assert_eq!(format_text("English𠀀"), "English 𠀀");
    assert_eq!(format_text("〇English"), "〇 English");
    assert_eq!(format_text("かなEnglish"), "かな English");
    assert_eq!(format_text("カナEnglish"), "カナ English");
    assert_eq!(format_text("한글English"), "한글 English");
    assert_eq!(format_text("ㄅEnglish"), "ㄅ English");
}
#[test]
fn findings_carry_offsets_metadata_and_rule_docs() {
    let text = "中文English";
    let analysis = analyze(Path::new(PATH), text).expect("analyze mixed text");
    assert_eq!(analysis.findings.len(), 1);
    let located = &analysis.findings[0];
    assert_eq!(located.block_span, Span::new(0, text.len()));
    assert!(located.fixable);
    let finding = &located.finding;
    assert_eq!(finding.rule, "md-spacing");
    assert_eq!(finding.code.as_deref(), Some("md-cjk-latin-spacing"));
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.message, "insert a space between CJK and Latin text");
    assert_eq!(finding.span, Span::empty(6));
    let fix = finding.fix.as_ref().expect("fix metadata");
    assert_eq!(fix.scope, FixScope::Local);
    assert_eq!(fix.safety, FixSafety::Safe);
    assert_eq!(fix.codes, ["md-cjk-latin-spacing"]);
    assert_eq!(fix.edits.len(), 1);
    assert_eq!(fix.edits[0].span, Span::empty(6));
    assert_eq!(fix.edits[0].replacement, " ");
    let document = Document::from_text(std::path::PathBuf::from(PATH), text.to_owned(), Language::Markdown).expect("document");
    assert_eq!(document.line_col(6), (1, 3));
    let families = rule_families();
    assert_eq!(families.len(), 1);
    assert_eq!(families[0].id, "md-spacing");
    assert_eq!(families[0].description, "Markdown spacing rules for CJK/Latin text and inline code");
    assert_eq!(families[0].codes.len(), 2);
    assert_eq!(families[0].codes[0].code, "md-cjk-latin-spacing");
    assert_eq!(families[0].codes[1].code, "md-inline-code-spacing");
    for doc in families[0].codes {
        for field in [doc.description, doc.applies_to, doc.when, doc.layout, doc.rationale, doc.before, doc.after] {
            assert!(!field.is_empty());
        }
        assert_eq!(format_text(doc.before), doc.after);
    }
    let code_findings = analyze(Path::new(PATH), "使用`oh-my-lint`格式化").expect("analyze inline code boundaries").findings;
    let codes: Vec<&str> = code_findings.iter().filter_map(|located| located.finding.code.as_deref()).collect();
    assert_eq!(codes, ["md-inline-code-spacing", "md-inline-code-spacing"]);
    assert!(code_findings.iter().all(|located| located.finding.message == "insert a space around inline code"));
}
#[test]
fn range_fixes_only_insertions_strictly_inside_range() {
    let text = "中文English\n中文English\n";
    let first_line = Span::new(0, 14);
    let analysis = analyze_range(Path::new(PATH), text, Some(first_line)).expect("analyze first range");
    assert_eq!(analysis.findings.len(), 1);
    assert_eq!(analysis.findings[0].finding.span, Span::empty(6));
    let first = fix_range(Path::new(PATH), text, Some(first_line)).expect("fix first range");
    assert!(matches!(first.text, Cow::Owned(_)));
    assert_eq!(first.text.as_ref(), "中文 English\n中文English\n");
    assert_eq!(first.applied, ["md-spacing"]);
    assert_eq!(first.applied_codes, ["md-cjk-latin-spacing"]);
    assert!(first.remaining.is_empty());
    assert_eq!(format_range(Path::new(PATH), text, Some(first_line)).expect("format first range"), "中文 English\n中文English\n");
    let second_line = Span::new(14, text.len());
    let second = fix_range(Path::new(PATH), text, Some(second_line)).expect("fix second range");
    assert_eq!(second.text.as_ref(), "中文English\n中文 English\n");
    let all = fix_range(Path::new(PATH), text, None).expect("fix all");
    assert_eq!(all.text.as_ref(), "中文 English\n中文 English\n");
    let latin_only = Span::new(6, 13);
    assert_eq!(analyze_range(Path::new(PATH), text, Some(latin_only)).expect("analyze latin only").findings.len(), 0);
    let untouched = fix_range(Path::new(PATH), text, Some(latin_only)).expect("fix latin only");
    assert!(matches!(untouched.text, Cow::Borrowed(_)));
    assert!(untouched.applied.is_empty());
    assert!(untouched.remaining.is_empty());
    assert_eq!(format_range(Path::new(PATH), text, Some(latin_only)).expect("format latin only"), text);
}
#[test]
fn apply_rejects_invalid_offsets_and_offsets_sort_by_byte() {
    let insertion = spacing::Insertion { offset: 3, code: spacing::RuleCode::CjkLatin };
    assert_eq!(spacing::apply("中文", &[insertion]).expect("valid boundary"), "中 文");
    let invalid = spacing::Insertion { offset: 1, code: spacing::RuleCode::CjkLatin };
    assert!(matches!(spacing::apply("中文", &[invalid]), Err(Error::Unsupported(_))));
    let out_of_range = spacing::Insertion { offset: 7, code: spacing::RuleCode::CjkLatin };
    assert!(matches!(spacing::apply("中文", &[out_of_range]), Err(Error::Unsupported(_))));
    let text = "中文English 123混排";
    let offsets: Vec<usize> = analyze(Path::new(PATH), text).expect("analyze").findings.iter().map(|located| located.finding.span.start).collect();
    assert_eq!(offsets, [6, 17]);
    let mut sorted = offsets.clone();
    sorted.sort_unstable();
    assert_eq!(offsets, sorted);
}
