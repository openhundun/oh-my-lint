//! 子查询：括号定位、递归重排与闭合缩进。

use crate::sql::lexer::{self, Kind, Token};
use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause_decision::ClauseChanges;
use crate::sql::postgresql::dql::util::line_indent;
use crate::sql::rules::Changes;
use crate::sql::splitter;
use oh_my_lint_lib_core::span::Span;

use super::Mode;

#[oh_my_lint_macro::clause_rules(input(text: &str), output = Mode, applies_to = "Nested queries")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SubqueryStrategy {
    #[rule(
        code = "inline-simple-subquery",
        when = crate::sql::decision::is_simple(text),
        output = Mode::Inline,
        description = "Keep a simple subquery on one line",
        trigger = "A simple nested SELECT spans multiple lines outside its inner parentheses.",
        layout = "Keep the subquery body on the same line between its parentheses.",
        rationale = "A simple nested query fits alongside the expression or source that uses it.",
        before = "select a\nfrom (\n    select a\n    from t\n) s;",
        after = "select a\nfrom (select a from t) as s;",
    )]
    Simple,
    #[rule(
        code = "break-nonsimple-subquery",
        otherwise,
        output = Mode::Break,
        description = "Expand a non-simple subquery onto separate lines",
        trigger = "A nested query is not simple and has no top-level line break.",
        layout = "Format the nested query on separate lines, indented four spaces inside its parentheses.",
        rationale = "The extra indentation distinguishes the nested clauses from those of the outer query.",
        before = "select a\nfrom (select a from t where a = 1 and b = 2) s;",
        after = "select a\nfrom (\n    select a\n    from t\n    where a = 1 and b = 2\n) as s;",
    )]
    Expanded,
}

#[oh_my_lint_macro::clause_rules(applies_to = "Multiline nested queries")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SubqueryShapeRule {
    #[rule(
        code = "align-subquery-body",
        description = "Align the parentheses and body of a multiline subquery",
        trigger = "A multiline non-simple nested query has a misaligned body or closing parenthesis, or a CTE opening parenthesis is on a different line from AS.",
        layout = "Keep the opening parenthesis on the CTE header line. Start the body four spaces in on its own line and align the closing parenthesis with the opening line.",
        rationale = "Consistent body and closing indentation marks the limits of the nested query.",
        before = "select a\nfrom (select a\n    from t\n    where a = 1 and b = 2) s;",
        after = "select a\nfrom (\n    select a\n    from t\n    where a = 1 and b = 2\n) as s;"
    )]
    AlignBody,
}

impl SubqueryStrategy {
    /// Returns true when a replacement will rebuild this block before its clauses are checked.
    pub(super) fn check(statement_start: usize, statement_text: &str, block: Span, found: &mut Vec<Violation>) -> bool {
        let text = &statement_text[block.start..block.end];
        let Some(keyword) = Self::query_keyword(text) else {
            return false;
        };
        let start = statement_start + block.start;
        let anchor = Span::new(start + keyword.start, start + keyword.start + keyword.text.len());
        let strategy = SubqueryStrategy::select(text);
        let expected = strategy.mode();
        match (expected, splitter::has_top_level_newline(text)) {
            (Mode::Break, false) => {
                found.push(Violation {
                    expected,
                    span: Span::new(start, statement_start + block.end),
                    indent: line_indent(statement_text, block.start),
                    next_indent: None,
                    layout: ClausePlan::Local { doc: strategy.doc(), anchor, edit: QueryEdit::Subquery },
                });
                true
            }
            (Mode::Break, true) => {
                let Some((open, close)) = Self::query_parens(statement_text, block) else {
                    return false;
                };
                let indent = line_indent(statement_text, open);
                let actual = &statement_text[open + 1..close];
                let starts = statement_text[open + 1..block.start]
                    .strip_prefix('\n')
                    .is_some_and(|padding| padding.len() == indent + 4 && padding.bytes().all(|byte| byte == b' '));
                let ends = actual.rsplit_once('\n').is_some_and(|(_, suffix)| suffix.len() == indent && suffix.bytes().all(|byte| byte == b' '));
                if starts && ends {
                    return false;
                }
                found.push(Violation {
                    expected,
                    span: Span::new(statement_start + open + 1, statement_start + close),
                    indent,
                    next_indent: None,
                    layout: ClausePlan::Local { doc: SubqueryShapeRule::AlignBody.doc(), anchor, edit: QueryEdit::Subquery },
                });
                true
            }
            (Mode::Inline, true) => {
                let span = Self::query_parens(statement_text, block).map_or(Span::new(start, statement_start + block.end), |(open, close)| {
                    Span::new(statement_start + open + 1, statement_start + close)
                });
                found.push(Violation {
                    expected,
                    span,
                    indent: line_indent(statement_text, block.start),
                    next_indent: None,
                    layout: ClausePlan::Local { doc: strategy.doc(), anchor, edit: QueryEdit::Subquery },
                });
                false
            }
            (Mode::Inline, false) => false,
        }
    }

    /// 子查询块两侧的括号；块内部用于统一重排。
    fn query_parens(text: &str, block: Span) -> Option<(usize, usize)> {
        let bytes = text.as_bytes();
        let mut open = block.start;
        while open > 0 && bytes[open - 1].is_ascii_whitespace() {
            open -= 1;
        }
        if open == 0 || bytes[open - 1] != b'(' {
            return None;
        }
        let mut close = block.end;
        while close < bytes.len() && bytes[close].is_ascii_whitespace() {
            close += 1;
        }
        if close >= bytes.len() || bytes[close] != b')' {
            return None;
        }
        Some((open - 1, close))
    }

    /// Ignore non-query blocks such as VALUES row constructors; a VALUES branch of a set operation is a query.
    fn query_keyword(text: &str) -> Option<Token<'_>> {
        let mut tokens = lexer::tokens(text).into_iter().filter(|token| token.kind != Kind::Whitespace);
        let mut first = tokens.next();
        if first.is_some_and(|token| token.kind == Kind::Punct && token.text == "(") {
            first = tokens.next();
        }
        let set_operation = splitter::clause_spans(text).iter().any(|clause| splitter::SET_OPERATORS.contains(&clause.kind));
        first.filter(|token| {
            token.kind == Kind::Word
                && (token.text.eq_ignore_ascii_case("select") || token.text.eq_ignore_ascii_case("with") || (set_operation && matches!(token.text.to_ascii_lowercase().as_str(), "values" | "value")))
        })
    }

    /// 子查询渲染：复杂块展开，简单块压回一行。
    pub(super) fn render(text: &str, violation: &Violation, dialect: Dialect, track_rules: bool) -> Option<(String, ClauseChanges)> {
        let block = &text[violation.span.start..violation.span.end];
        let flat = crate::sql::postgresql::dql::util::collapse_whitespace(block);
        if flat.trim().is_empty() {
            return None;
        }
        let (body, mut changes) = crate::sql::postgresql::dql::fix::format_with_changes(&flat, dialect, track_rules).ok()?;
        changes.remap_local(&flat, block);
        let rendered = match violation.expected {
            super::Mode::Break => Self::indent_block(&body, violation.indent),
            super::Mode::Inline => crate::sql::postgresql::dql::util::collapse_whitespace(&body),
        };
        Some((rendered, changes))
    }

    /// 把子查询体压平后按 DQL 重排，并统一加一级缩进；检查与修复共用。
    pub(crate) fn format_nested_traced(block: &str, indent: usize, dialect: Dialect, changes: &mut Changes) -> Option<String> {
        let flat = crate::sql::postgresql::dql::util::collapse_whitespace(block);
        if flat.trim().is_empty() {
            return None;
        }
        let mut local = Changes::new(changes.enabled());
        let body = crate::sql::fix::format_with_trace(&flat, dialect, &mut local).ok()?;
        local.remap(&flat, block);
        crate::sql::fix::confirm_trace(&mut local, block, &body, dialect);
        changes.extend(local, 0);
        Some(Self::indent_block(&body, indent))
    }

    /// 子查询/函数实参展开后的缩进：正文 +4，闭括号回到起始缩进。
    fn indent_block(body: &str, indent: usize) -> String {
        let padding = " ".repeat(indent + 4);
        let pad = " ".repeat(indent);
        let body = body.trim();
        let mut rendered = String::new();
        let mut start = 0;
        // Only indent at whitespace token boundaries. A literal or quoted name can span lines.
        for token in lexer::tokens(body).into_iter().filter(|token| token.kind == Kind::Whitespace) {
            for (offset, _) in token.text.match_indices('\n') {
                let end = token.start + offset;
                let line = body[start..end].trim_end();
                rendered.push('\n');
                if !line.is_empty() {
                    rendered.push_str(&padding);
                    rendered.push_str(line);
                }
                start = end + 1;
            }
        }
        if start < body.len() {
            rendered.push('\n');
            rendered.push_str(&padding);
            rendered.push_str(&body[start..]);
        }
        if rendered.is_empty() {
            return rendered;
        }
        rendered.push('\n');
        rendered.push_str(&pad);
        rendered
    }
}
