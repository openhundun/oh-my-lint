use std::borrow::Cow;
use std::path::Path;

use oh_my_lint_lib_core::error::Error;
use oh_my_lint_lib_core::model::{FixSafety, FixScope, Language, Severity};
use oh_my_lint_lib_core::source::Document;
use oh_my_lint_lib_core::span::Span;

use super::{Edit, analyze, analyze_range, apply_edits, fix, fix_range, format, format_range, rule_families};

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
    assert_eq!(families.len(), 2);
    assert_eq!(families[0].id, "md-spacing");
    assert_eq!(families[0].description, "Markdown spacing rules for CJK/Latin text and inline code");
    assert_eq!(families[0].codes.len(), 2);
    assert_eq!(families[0].codes[0].code, "md-cjk-latin-spacing");
    assert_eq!(families[0].codes[1].code, "md-inline-code-spacing");
    assert_eq!(families[1].id, "md-code-fence");
    assert_eq!(families[1].description, "Markdown fenced code block language rules");
    assert_eq!(families[1].codes.len(), 1);
    assert_eq!(families[1].codes[0].code, "md-code-fence-lang");
    for doc in families.iter().flat_map(|family| family.codes) {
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
fn fence_language_aliases_replace_only_the_token() {
    for (language, alias) in [
        ("markdown", "md"),
        ("bash", "sh"),
        ("shell", "sh"),
        ("javascript", "js"),
        ("python", "py"),
        ("rust", "rs"),
        ("typescript", "ts"),
    ] {
        for fence in ["```", "~~~"] {
            let source = format!("{fence}{language} title=\"demo\" {{.numberLines}}\nlet value = 1;\n{fence}\n");
            let expected = format!("{fence}{alias} title=\"demo\" {{.numberLines}}\nlet value = 1;\n{fence}\n");
            let analysis = analyze(Path::new(PATH), &source).expect("analyze fenced code");
            assert_eq!(analysis.findings.len(), 1, "{source}");
            let located = &analysis.findings[0];
            assert_eq!(located.block_span, Span::new(0, source.len()));
            assert!(located.fixable);
            let finding = &located.finding;
            assert_eq!(finding.rule, "md-code-fence");
            assert_eq!(finding.code.as_deref(), Some("md-code-fence-lang"));
            assert_eq!(finding.severity, Severity::Warning);
            assert_eq!(finding.message, "use short alias for fenced code block language");
            let start = fence.len();
            assert_eq!(finding.span, Span::new(start, start + language.len()));
            let fix_meta = finding.fix.as_ref().expect("fix metadata");
            assert_eq!(fix_meta.scope, FixScope::Local);
            assert_eq!(fix_meta.safety, FixSafety::Safe);
            assert_eq!(fix_meta.codes, ["md-code-fence-lang"]);
            assert_eq!(fix_meta.edits.len(), 1);
            assert_eq!(fix_meta.edits[0].span, Span::new(start, start + language.len()));
            assert_eq!(fix_meta.edits[0].replacement, alias);
            assert_eq!(format_text(&source), expected);
            let fixed = fix(Path::new(PATH), &source).expect("fix fenced code");
            assert!(matches!(fixed.text, Cow::Owned(_)));
            assert_eq!(fixed.text.as_ref(), expected);
            assert_eq!(fixed.applied, ["md-code-fence"]);
            assert_eq!(fixed.applied_codes, ["md-code-fence-lang"]);
            assert!(fixed.remaining.is_empty());
            assert_eq!(format_text(&expected), expected);
            assert_eq!(findings_count(&expected), 0);
            let clean = fix(Path::new(PATH), &expected).expect("fix clean fenced code");
            assert!(matches!(clean.text, Cow::Borrowed(_)));
            assert!(clean.applied.is_empty());
            assert!(clean.applied_codes.is_empty());
            assert!(clean.remaining.is_empty());
        }
    }
}

#[test]
fn fence_language_aliases_match_case_insensitively_and_preserve_layout() {
    for (language, alias) in [
        ("Markdown", "md"),
        ("BASH", "sh"),
        ("Shell", "sh"),
        ("JavaScript", "js"),
        ("PYTHON", "py"),
        ("Rust", "rs"),
        ("TypeScript", "ts"),
    ] {
        let source = format!("  ~~~{language}\t{{.x}}  \nbody\n  ~~~\n");
        let expected = format!("  ~~~{alias}\t{{.x}}  \nbody\n  ~~~\n");
        assert_eq!(format_text(&source), expected);
    }
    assert_eq!(format_text("```python{title=\"x\"}  \nprint(1)\n```\n"), "```py{title=\"x\"}  \nprint(1)\n```\n");
    let crlf = "```python title=\"x\"\r\nprint(1)\r\n```\r\n";
    assert_eq!(format_text(crlf), "```py title=\"x\"\r\nprint(1)\r\n```\r\n");
    let blockquote = "> ```javascript\n> const x = 1;\n> ```\n";
    assert_eq!(format_text(blockquote), "> ```js\n> const x = 1;\n> ```\n");
    let indented_three = "   ```bash\n   echo 1\n   ```\n";
    assert_eq!(format_text(indented_three), "   ```sh\n   echo 1\n   ```\n");
}

#[test]
fn fence_language_aliases_skip_unknown_attributes_empty_and_indented_blocks() {
    for unchanged in [
        "```\ncode\n```\n",
        "```   \ncode\n```\n",
        "~~~\ncode\n~~~\n",
        "```{.python}\ncode\n```\n",
        "~~~{ .python .numberLines }\ncode\n~~~\n",
        "```md\ncode\n```\n",
        "~~~JS\ncode\n~~~\n",
        "```sh\ncode\n```\n",
        "```unknown\ncode\n```\n",
        "~~~go\ncode\n~~~\n",
        "```tsx\ncode\n```\n",
        "    ```javascript\n    code\n    ```\n",
        "    ~~~python\n    code\n    ~~~\n",
        "```md\n```python\n```\n",
    ] {
        assert_eq!(format_text(unchanged), unchanged);
        assert_eq!(findings_count(unchanged), 0);
        let fixed = fix(Path::new(PATH), unchanged).expect("fix untouched fenced code");
        assert!(matches!(fixed.text, Cow::Borrowed(_)));
        assert!(fixed.applied.is_empty());
        assert!(fixed.applied_codes.is_empty());
        assert!(fixed.remaining.is_empty());
    }
}

#[test]
fn fence_fixes_combine_with_spacing_and_are_idempotent() {
    let source = "中文English\n\n```javascript title=\"a\"\n中文English\n```\n\n~~~python\nbody\n~~~\n";
    let expected = "中文 English\n\n```js title=\"a\"\n中文English\n```\n\n~~~py\nbody\n~~~\n";
    let analysis = analyze(Path::new(PATH), source).expect("analyze mixed markdown");
    let codes: Vec<&str> = analysis.findings.iter().filter_map(|located| located.finding.code.as_deref()).collect();
    assert_eq!(codes, ["md-cjk-latin-spacing", "md-code-fence-lang", "md-code-fence-lang"]);
    let fixed = fix(Path::new(PATH), source).expect("fix mixed markdown");
    assert_eq!(fixed.text.as_ref(), expected);
    assert_eq!(fixed.applied, ["md-code-fence", "md-spacing"]);
    assert_eq!(fixed.applied_codes, ["md-cjk-latin-spacing", "md-code-fence-lang"]);
    assert!(fixed.remaining.is_empty());
    assert_eq!(format_text(source), expected);
    assert_eq!(format_text(expected), expected);
    assert_eq!(findings_count(expected), 0);
    let clean = fix(Path::new(PATH), expected).expect("fix clean mixed markdown");
    assert!(matches!(clean.text, Cow::Borrowed(_)));
    assert!(clean.applied.is_empty());
    assert!(clean.applied_codes.is_empty());
    assert!(clean.remaining.is_empty());
}

#[test]
fn range_fixes_handle_fence_replacements_and_spacing_offsets() {
    let text = "中文English\n\n```javascript title=\"a\"\ncode\n```\n\n中文English\n\n~~~python\nbody\n~~~\n";
    let first_fence_start = text.find("```javascript").expect("first fence");
    let first_fence_end = first_fence_start + "```javascript title=\"a\"\n".len();
    let first_line = Span::new(first_fence_start, first_fence_end);
    let js_start = first_fence_start + 3;
    let js_end = js_start + "javascript".len();
    let first_expected = "中文English\n\n```js title=\"a\"\ncode\n```\n\n中文English\n\n~~~python\nbody\n~~~\n";
    let first = fix_range(Path::new(PATH), text, Some(first_line)).expect("fix first fence line");
    assert!(matches!(first.text, Cow::Owned(_)));
    assert_eq!(first.text.as_ref(), first_expected);
    assert_eq!(first.applied, ["md-code-fence"]);
    assert_eq!(first.applied_codes, ["md-code-fence-lang"]);
    assert!(first.remaining.is_empty());
    assert_eq!(format_range(Path::new(PATH), text, Some(first_line)).expect("format first fence line"), first_expected);
    let token = Span::new(js_start, js_end);
    assert_eq!(format_range(Path::new(PATH), text, Some(token)).expect("format token"), first_expected);
    let partial = Span::new(js_start, js_end - 1);
    assert_eq!(format_range(Path::new(PATH), text, Some(partial)).expect("format partial token"), text);
    let partial_fix = fix_range(Path::new(PATH), text, Some(partial)).expect("fix partial token");
    assert!(matches!(partial_fix.text, Cow::Borrowed(_)));
    assert!(partial_fix.applied.is_empty());
    assert!(partial_fix.applied_codes.is_empty());
    assert!(partial_fix.remaining.is_empty());
    assert_eq!(analyze_range(Path::new(PATH), text, Some(partial)).expect("analyze partial token").findings.len(), 0);
    let prose_start = text.rfind("中文English").expect("second prose line");
    let prose_line = Span::new(prose_start, prose_start + "中文English\n".len());
    let spacing_only = fix_range(Path::new(PATH), text, Some(prose_line)).expect("fix spacing line");
    let spacing_expected = "中文English\n\n```javascript title=\"a\"\ncode\n```\n\n中文 English\n\n~~~python\nbody\n~~~\n";
    assert_eq!(spacing_only.text.as_ref(), spacing_expected);
    assert_eq!(spacing_only.applied, ["md-spacing"]);
    assert_eq!(spacing_only.applied_codes, ["md-cjk-latin-spacing"]);
    assert!(spacing_only.remaining.is_empty());
    let second_fence_start = text.find("~~~python").expect("second fence");
    let second_line = Span::new(second_fence_start, second_fence_start + "~~~python\n".len());
    let second = fix_range(Path::new(PATH), text, Some(second_line)).expect("fix second fence line");
    assert_eq!(second.text.as_ref(), "中文English\n\n```javascript title=\"a\"\ncode\n```\n\n中文English\n\n~~~py\nbody\n~~~\n");
    assert_eq!(second.applied, ["md-code-fence"]);
    assert_eq!(second.applied_codes, ["md-code-fence-lang"]);
    let all_after_first_line = Span::new(first_fence_start, text.len());
    let combined = fix_range(Path::new(PATH), text, Some(all_after_first_line)).expect("fix range with both edits");
    let combined_expected = "中文English\n\n```js title=\"a\"\ncode\n```\n\n中文 English\n\n~~~py\nbody\n~~~\n";
    assert_eq!(combined.text.as_ref(), combined_expected);
    assert_eq!(combined.applied, ["md-code-fence", "md-spacing"]);
    assert_eq!(combined.applied_codes, ["md-cjk-latin-spacing", "md-code-fence-lang"]);
    assert!(combined.remaining.is_empty());
    assert_eq!(format_range(Path::new(PATH), text, Some(all_after_first_line)).expect("format combined range"), combined_expected);
}

#[test]
fn apply_rejects_invalid_offsets_and_offsets_sort_by_byte() {
    let insertion = |span: Span| Edit {
        span,
        replacement: " ",
        rule: "md-spacing",
        code: "md-cjk-latin-spacing",
        message: "insert a space between CJK and Latin text",
    };
    assert_eq!(apply_edits("中文", &[insertion(Span::empty(3))]).expect("valid boundary"), "中 文");
    assert!(matches!(apply_edits("中文", &[insertion(Span::empty(1))]), Err(Error::Unsupported(_))));
    assert!(matches!(apply_edits("中文", &[insertion(Span::empty(7))]), Err(Error::Unsupported(_))));
    assert!(matches!(apply_edits("中文", &[insertion(Span::new(4, 6))]), Err(Error::Unsupported(_))));
    let text = "中文English 123混排";
    let offsets: Vec<usize> = analyze(Path::new(PATH), text).expect("analyze").findings.iter().map(|located| located.finding.span.start).collect();
    assert_eq!(offsets, [6, 17]);
    let mut sorted = offsets.clone();
    sorted.sort_unstable();
    assert_eq!(offsets, sorted);
}
