//! Markdown 规则族元数据;

use oh_my_lint_lib_core::model::RuleDoc;

pub(crate) const FAMILY_ID: &str = "md-spacing";
pub(crate) const CODE_CJK_LATIN: &str = "md-cjk-latin-spacing";
pub(crate) const CODE_INLINE_CODE: &str = "md-inline-code-spacing";
pub(crate) const MESSAGE_CJK_LATIN: &str = "insert a space between CJK and Latin text";
pub(crate) const MESSAGE_INLINE_CODE: &str = "insert a space around inline code";

/// `rules` 与 `explain` 共享的规则说明;
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static SPACING_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: CODE_CJK_LATIN,
        description: "Insert a space between adjacent CJK and Latin text",
        applies_to: "Markdown prose, headings, lists, block quotes, table cells, emphasis, and link labels",
        when: "A CJK character and a non-CJK alphanumeric character are directly adjacent without whitespace in rendered Markdown text.",
        layout: "Insert one ASCII space between the CJK and Latin sides outside inline markup; leave code blocks, HTML, front matter, images, URLs, and link destinations byte-identical.",
        rationale: "CJK and Latin text stays readable when script transitions have a visible space; Prettier preserves Markdown prose and does not add this spacing.",
        before: "中文English混排;",
        after: "中文 English 混排;",
    },
    RuleDoc {
        code: CODE_INLINE_CODE,
        description: "Insert spaces around inline code spans adjacent to text",
        applies_to: "Markdown inline code spans and their surrounding prose text",
        when: "An inline code span is directly adjacent to CJK text, Latin alphanumeric text, or another inline code span without whitespace.",
        layout: "Insert one ASCII space outside the code span delimiters; keep inline code content byte-identical and leave code blocks, HTML, front matter, images, URLs, and link destinations unchanged.",
        rationale: "Separating inline code from adjacent prose prevents code tokens from merging with CJK or Latin words; Prettier preserves the original adjacency.",
        before: "使用`oh-my-lint`格式化",
        after: "使用 `oh-my-lint` 格式化",
    },
];

pub(crate) static FAMILIES: &[RuleFamily] = &[RuleFamily {
    id: FAMILY_ID,
    description: "Markdown spacing rules for CJK/Latin text and inline code",
    codes: SPACING_CODES,
}];
