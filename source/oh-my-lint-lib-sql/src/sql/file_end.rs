//! 写回 SQL 块后, 将非空文件末尾归一为一个 LF;

use std::borrow::Cow;

use oh_my_lint_lib_core::engine::FileFix;

#[oh_my_lint_macro::clause_rules(applies_to = "SQL files written by fix")]
#[derive(Clone, Copy)]
pub(crate) enum FileEndRule {
    #[rule(
        code = "normalize-file-end",
        description = "End a nonempty SQL file with exactly one line feed",
        trigger = "When writing a nonempty file, the end is missing a line feed or has extra line feeds or carriage returns.",
        layout = "Replace trailing carriage returns and line feeds with a single LF, or append it if missing.",
        rationale = "A consistent final newline avoids incidental changes in line-oriented tools.",
        before = "select 1;\n\n",
        after = "select 1;\n"
    )]
    Normalize,
}

impl FileEndRule {
    fn suffix_edit(self, text: &str) -> Option<(usize, &'static str)> {
        let start = text.trim_end_matches(['\n', '\r']).len();
        match self {
            Self::Normalize if !text.is_empty() && &text[start..] != "\n" => Some((start, "\n")),
            Self::Normalize => None,
        }
    }
}

/// 拼接块修复; 仅在文件末尾相对拼接后的文本发生变化时返回归一规则 ID;
pub fn splice_with_file_end<'a>(text: &'a str, fixes: &[FileFix]) -> (Cow<'a, str>, Option<&'static str>) {
    let mut output = Cow::Borrowed(text);
    let mut apply = |fix: &FileFix| {
        if fix.block_span.end <= output.len() {
            output.to_mut().replace_range(fix.block_span.start..fix.block_span.end, &fix.fixed);
        }
    };
    match fixes {
        [] => {}
        [fix] => apply(fix),
        _ => {
            let mut ordered: Vec<_> = fixes.iter().collect();
            ordered.sort_by_key(|fix| std::cmp::Reverse(fix.block_span.start));
            ordered.into_iter().for_each(apply);
        }
    }
    normalize_file_end_with_code(output)
}

fn normalize_file_end_with_code(mut output: Cow<'_, str>) -> (Cow<'_, str>, Option<&'static str>) {
    let rule = FileEndRule::Normalize;
    let Some((start, replacement)) = rule.suffix_edit(&output) else {
        return (output, None);
    };
    match &mut output {
        Cow::Owned(text) => text.replace_range(start.., replacement),
        Cow::Borrowed(text) => {
            let mut normalized = String::with_capacity(start + replacement.len());
            normalized.push_str(&text[..start]);
            normalized.push_str(replacement);
            output = Cow::Owned(normalized);
        }
    }
    (output, Some(rule.code()))
}
