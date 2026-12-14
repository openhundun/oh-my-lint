//! PostgreSQL DDL：建表与索引/ALTER/CTAS 分文件。

pub(crate) mod alter_table;
pub(crate) mod create_index;
pub(crate) mod create_table;
pub(crate) mod create_table_as;

use crate::sql::lexer::{Kind, Token, tokens};
use crate::sql::rules::Changes;
use oh_my_lint_lib_core::span::Span;

/// 一条待重排的 DDL 语句：词法归一化后的文本与原文本。
struct DdlStatement<'a> {
    source: &'a str,
    normalized: String,
}

impl<'a> DdlStatement<'a> {
    /// 归一化并去掉末尾分号；含注释或为空时返回 `None`。
    fn parse(source: &'a str) -> Option<Self> {
        if crate::sql::lexer::has_comment(source) {
            return None;
        }
        let normalized = crate::sql::token::normalize(source);
        let text = normalized.trim();
        let text = text.strip_suffix(';').unwrap_or(text).trim_end();
        if text.is_empty() {
            return None;
        }
        Some(Self { source, normalized })
    }

    /// 去掉首尾空白与末尾分号后的语句文本。
    fn text(&self) -> &str {
        let text = self.normalized.trim();
        text.strip_suffix(';').unwrap_or(text).trim_end()
    }

    /// 记录相对于原语句的规则命中，并回收首尾空白。
    fn finish(&self, output: String, local: Changes, changes: &mut Changes) -> Option<String> {
        let trimmed = output.trim();
        if trimmed.is_empty() {
            return None;
        }
        if !local.is_empty() && trimmed != self.text() {
            changes.extend_mapped(local, self.text(), self.source);
        }
        Some(if trimmed.len() == output.len() { output } else { trimmed.to_owned() })
    }

    /// 去掉空白 token 的词法结果。
    fn significant(text: &str) -> Vec<Token<'_>> {
        let mut flat = tokens(text);
        flat.retain(|token| token.kind != Kind::Whitespace);
        flat
    }

    /// token 的字节 span。
    fn span(token: &Token) -> Span {
        Span::new(token.start, token.start + token.text.len())
    }

    /// token 是否是不区分大小写的某个词。
    fn is_word(token: Option<&Token>, word: &str) -> bool {
        token.is_some_and(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case(word))
    }

    /// 深度 0 处第一次出现的词。
    fn depth_zero_word(tokens: &[Token], word: &str) -> Option<usize> {
        let mut depth: i32 = 0;
        for (index, token) in tokens.iter().enumerate() {
            if token.kind == Kind::Punct && token.text == "(" {
                depth += 1;
                continue;
            }
            if token.kind == Kind::Punct && token.text == ")" {
                depth -= 1;
                continue;
            }
            if depth == 0 && token.kind == Kind::Word && token.text.eq_ignore_ascii_case(word) {
                return Some(index);
            }
        }
        None
    }

    /// 与 `open` 处括号配对的闭括号。
    fn matching_paren(tokens: &[Token], open: usize) -> Option<usize> {
        let mut depth: i32 = 0;
        for (index, token) in tokens.iter().enumerate().skip(open) {
            if token.kind == Kind::Punct && token.text == "(" {
                depth += 1;
            } else if token.kind == Kind::Punct && token.text == ")" {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
        }
        None
    }
}

/// 关键字与结构括号之间的空格（R39 的关键字一侧），三条 DDL 语句共用。
struct KeywordParens;

impl KeywordParens {
    /// 关键字后括号保留一个空格。
    const KEYWORD_PARENS: [&str; 31] = [
        "and",
        "as",
        "attach",
        "between",
        "by",
        "check",
        "constraint",
        "default",
        "exclude",
        "for",
        "foreign",
        "from",
        "identity",
        "in",
        "include",
        "not",
        "on",
        "opclass",
        "or",
        "partition",
        "primary",
        "references",
        "reset",
        "select",
        "set",
        "unique",
        "using",
        "values",
        "where",
        "with",
        "without",
    ];

    /// 关键字后跟限定名再跟括号时仍需留空格的引导词。
    const QUALIFIED_KEYWORDS: [&str; 5] = ["by", "on", "references", "table", "using"];

    /// 把任意空白压成单行；是否存在空白与是否保留空格分开决策。
    fn inline(text: &str) -> String {
        let mut output = String::with_capacity(text.len());
        let mut seen: Vec<Token> = Vec::new();
        let mut gap = false;
        for token in tokens(text) {
            if token.kind == Kind::Whitespace {
                if !seen.is_empty() {
                    gap = true;
                }
                continue;
            }
            if gap && Self::keep_space(&seen, token) {
                output.push(' ');
            }
            gap = false;
            output.push_str(token.text);
            seen.push(token);
        }
        output
    }

    /// 跨行空白处是否需要保留一个空格。
    fn keep_space(seen: &[Token], next: Token) -> bool {
        let Some(previous) = seen.last() else {
            return false;
        };
        if next.kind == Kind::Punct {
            return match next.text {
                ")" | "]" | "," | ";" | "." | "::" | "[" => false,
                "(" => {
                    if previous.kind == Kind::Word {
                        Self::space_before_paren(seen)
                    } else {
                        previous.kind == Kind::Punct && previous.text != ")"
                    }
                }
                _ => true,
            };
        }
        if previous.kind == Kind::Punct {
            return !matches!(previous.text, "(" | "[" | "." | "::");
        }
        true
    }

    /// R39：结构性关键字与访问方法/表名后的括号补一个空格；函数调用保持紧贴。
    fn space_parens(text: &str) -> String {
        let mut output = String::with_capacity(text.len() + 8);
        let mut seen: Vec<Token> = Vec::new();
        for token in tokens(text) {
            if token.kind == Kind::Whitespace {
                output.push_str(token.text);
                continue;
            }
            if token.kind == Kind::Punct && token.text == "(" && Self::space_before_paren(&seen) && !output.ends_with(' ') {
                output.push(' ');
            }
            output.push_str(token.text);
            seen.push(token);
        }
        output
    }

    /// 括号前是否是关键字、`primary key`/`foreign key`、`set null` 或限定名引导词。
    fn space_before_paren(seen: &[Token]) -> bool {
        let Some(previous) = seen.last() else {
            return false;
        };
        if previous.kind != Kind::Word {
            return false;
        }
        let lower = previous.text.to_ascii_lowercase();
        if Self::KEYWORD_PARENS.contains(&lower.as_str()) {
            return true;
        }
        let before = seen.len().checked_sub(2).and_then(|index| seen.get(index));
        if lower == "key"
            && let Some(before) = before
            && before.kind == Kind::Word
            && matches!(before.text.to_ascii_lowercase().as_str(), "primary" | "foreign")
        {
            return true;
        }
        if lower == "null"
            && let Some(before) = before
            && before.kind == Kind::Word
            && before.text.eq_ignore_ascii_case("set")
        {
            return true;
        }
        // 表达式后的 opclass 名（`myfunc(a, b) fop (opt=1)`）参数列表留空格。
        if let Some(before) = before
            && before.kind == Kind::Punct
            && before.text == ")"
        {
            return true;
        }
        if let Some(before) = Self::word_before_qualified(seen)
            && before.kind == Kind::Word
        {
            let lower = before.text.to_ascii_lowercase();
            return Self::QUALIFIED_KEYWORDS.contains(&lower.as_str());
        }
        false
    }

    /// `seen` 末尾的限定名（如 `schema.table`）之前的词。
    fn word_before_qualified<'a>(seen: &'a [Token<'a>]) -> Option<&'a Token<'a>> {
        let mut index = seen.len().checked_sub(1)?;
        while index >= 2 {
            let dot = &seen[index - 1];
            if dot.kind != Kind::Punct || dot.text != "." {
                break;
            }
            index -= 2;
        }
        seen.get(index.checked_sub(1)?)
    }
}
