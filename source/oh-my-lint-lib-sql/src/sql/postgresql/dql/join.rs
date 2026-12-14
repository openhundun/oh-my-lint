//! `from` 的 join 版式与隐式 cross join 改写。

use crate::sql::lexer::{self, Kind, Token};
use crate::sql::postgresql::dql::checker::{ClausePlan, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(
    input(boundary: Option<Token<'_>>),
    output = JoinLayout,
    applies_to = "FROM clauses with explicit joins"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum JoinStrategy {
    #[rule(
        code = "inline-first-joined-source",
        when = boundary.is_none(),
        output = JoinLayout::FirstSourceInline,
        description = "Keep the first joined source on the FROM line",
        trigger = "The leading source in a FROM clause with a top-level JOIN.",
        layout = "Start the first source on the same line as FROM.",
        rationale = "Keeping the leading source beside FROM makes it easy to distinguish from the joins that follow.",
        before = "select orders.id\nfrom\n    orders\njoin items on orders.id = items.order_id;",
        after = "select orders.id\nfrom orders\njoin items on orders.id = items.order_id;",
    )]
    FirstSource,
    #[rule(
        code = "align-join-clause",
        when = matches!(boundary, Some(Token { kind: Kind::Word, .. })),
        output = JoinLayout::JoinLine,
        description = "Start each explicit JOIN on its own line",
        trigger = "A top-level JOIN keyword in a FROM clause.",
        layout = "Start the JOIN, including any modifiers on its line, on a new line at the same indentation as FROM.",
        rationale = "Aligning joins makes each added source easy to scan.",
        before = "select orders.id\nfrom orders left join items on orders.id = items.order_id;",
        after = "select orders.id\nfrom orders\nleft join items on orders.id = items.order_id;",
    )]
    ExplicitJoin,
    #[rule(
        code = "explicit-cross-join",
        otherwise,
        output = JoinLayout::ExplicitCrossJoin,
        description = "Replace an implicit cross join with CROSS JOIN",
        trigger = "A top-level comma in a FROM clause that also has an explicit JOIN.",
        layout = "Replace the comma with CROSS JOIN on a new line aligned with FROM.",
        rationale = "Spelling out the cross join makes the relationship between the sources explicit.",
        before = "select orders.id\nfrom orders\nleft join items on orders.id = items.order_id, regions;",
        after = "select orders.id\nfrom orders\nleft join items on orders.id = items.order_id\ncross join regions;",
    )]
    ImplicitCrossJoin,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum JoinLayout {
    FirstSourceInline,
    JoinLine,
    ExplicitCrossJoin,
}

impl JoinLayout {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::FirstSourceInline => "from should keep the first table on the keyword line",
            Self::JoinLine => "join should start a new line",
            Self::ExplicitCrossJoin => "implicit cross join should be written as cross join",
        }
    }

    pub(super) fn owns(self, boundary: Option<Token<'_>>) -> bool {
        matches!(
            (self, boundary),
            (Self::FirstSourceInline, None) | (Self::JoinLine, Some(Token { kind: Kind::Word, .. })) | (Self::ExplicitCrossJoin, Some(Token { kind: Kind::Punct, text: ",", .. }))
        )
    }

    pub(super) fn matches(self, text: &str, body: Span, indent: usize, boundary: Option<Token<'_>>) -> bool {
        match self {
            Self::FirstSourceInline | Self::JoinLine => self.owns(boundary) && self.violation_span(text, body, indent, boundary).is_none(),
            Self::ExplicitCrossJoin => boundary.is_some_and(|token| {
                token.kind == Kind::Word
                    && lexer::tokens(&text[body.start..body.start + token.start])
                        .into_iter()
                        .rev()
                        .find(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment))
                        .is_some_and(|modifier| modifier.kind == Kind::Word && modifier.text.eq_ignore_ascii_case("cross"))
            }),
        }
    }

    fn violation_span(self, text: &str, body: Span, indent: usize, boundary: Option<Token<'_>>) -> Option<Span> {
        match self {
            Self::FirstSourceInline => text[body.start..body.end].trim_start_matches([' ', '\t']).starts_with('\n').then_some(body),
            Self::JoinLine => {
                let token = boundary?;
                let join_start = body.start + token.start;
                let start = Self::join_line_fix_start(text, join_start, indent)?;
                Some(Span::new(start, join_start + token.text.len()))
            }
            Self::ExplicitCrossJoin => {
                let token = boundary?;
                let start = body.start + token.start;
                Some(Span::new(start, start + token.text.len()))
            }
        }
    }

    /// 违规 join 的替换起点；同一行的修饰词一起移动，行首缩进不合规时一起替换。
    fn join_line_fix_start(text: &str, join_start: usize, indent: usize) -> Option<usize> {
        let line_start = text[..join_start].rfind('\n').map_or(0, |index| index + 1);
        let prefix = &text[line_start..join_start];
        let mut clause_start = prefix.len();
        for word in prefix.split_whitespace().rev() {
            if !crate::sql::splitter::is_join_modifier(word) {
                break;
            }
            clause_start = prefix[..clause_start].trim_end().len() - word.len();
        }
        if prefix[..clause_start].trim().is_empty() {
            let leading = prefix.len() - prefix.trim_start().len();
            (leading != indent).then_some(line_start)
        } else {
            Some(line_start + clause_start)
        }
    }
}

impl JoinStrategy {
    /// `from` 含显式 join 时，先检查首表，再依次检查一级 join 和逗号。
    pub(super) fn check(statement_start: usize, statement_text: &str, body: &str, from_span: Span, from_indent: usize, found: &mut Vec<Violation>) {
        let body_start = from_span.end - statement_start;
        let body_span = Span::new(body_start, body_start + body.len());
        for boundary in std::iter::once(None).chain(Self::boundaries(body).enumerate().map(Some)) {
            let token = boundary.map(|(_, token)| token);
            let strategy = Self::select(token);
            let layout = strategy.mode();
            let Some(span) = layout.violation_span(statement_text, body_span, from_indent, token) else {
                continue;
            };
            found.push(Violation {
                expected: Mode::Break,
                span: span.shift(statement_start),
                indent: from_indent,
                next_indent: None,
                layout: ClausePlan::Join { strategy, from_span, boundary: boundary.map(|(index, _)| index) },
            });
        }
    }

    pub(super) fn render(self, text: &str, violation: &Violation) -> Option<String> {
        let width = violation.indent;
        match self.mode() {
            JoinLayout::FirstSourceInline => Self::render_from_body(&text[violation.span.start..violation.span.end], width),
            JoinLayout::JoinLine => {
                let clause = text[violation.span.start..violation.span.end].trim();
                let newline = if violation.span.start == 0 || text[..violation.span.start].ends_with('\n') { "" } else { "\n" };
                Some(format!("{newline}{:width$}{clause}", ""))
            }
            JoinLayout::ExplicitCrossJoin => Some(format!("\n{:width$}cross join", "")),
        }
    }

    /// 深度 0 的 join 关键字和逗号；偏移相对于 `from` 正文。
    pub(super) fn boundaries(body: &str) -> impl Iterator<Item = Token<'_>> {
        let mut depth = 0i32;
        lexer::tokens(body).into_iter().filter(move |token| match token.kind {
            Kind::Punct if token.text == "(" => {
                depth += 1;
                false
            }
            Kind::Punct if token.text == ")" => {
                depth -= 1;
                false
            }
            Kind::Punct => depth == 0 && token.text == ",",
            Kind::Word => depth == 0 && token.text.eq_ignore_ascii_case("join"),
            _ => false,
        })
    }

    /// 深度 0 的 join 起点；包含 `left`/`outer` 等修饰词。
    pub(super) fn join_starts(body: &str) -> Vec<usize> {
        let tokens = crate::sql::lexer::tokens(body);
        let mut depth = 0i32;
        let mut starts = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            match token.kind {
                crate::sql::lexer::Kind::Punct if token.text == "(" => depth += 1,
                crate::sql::lexer::Kind::Punct if token.text == ")" => depth -= 1,
                crate::sql::lexer::Kind::Word if depth == 0 && token.text.eq_ignore_ascii_case("join") => {
                    let mut start = token.start;
                    let mut probe = index;
                    while probe > 0 {
                        probe -= 1;
                        let previous = &tokens[probe];
                        if previous.kind == crate::sql::lexer::Kind::Whitespace {
                            continue;
                        }
                        if previous.kind == crate::sql::lexer::Kind::Word && crate::sql::splitter::is_join_modifier(previous.text) {
                            start = previous.start;
                            continue;
                        }
                        break;
                    }
                    starts.push(start);
                }
                _ => {}
            }
        }
        starts
    }

    /// 首表原在下一行时，重排整个 `from` 正文。
    fn render_from_body(body: &str, indent: usize) -> Option<String> {
        let starts = Self::join_starts(body);
        if starts.is_empty() {
            return None;
        }
        let first = body[..starts[0]].trim();
        let mut rendered = String::new();
        if !first.is_empty() {
            rendered.push(' ');
            rendered.push_str(first);
        }
        for (index, &start) in starts.iter().enumerate() {
            let end = starts.get(index + 1).copied().unwrap_or(body.len());
            rendered.push('\n');
            rendered.push_str(&" ".repeat(indent));
            rendered.push_str(body[start..end].trim());
        }
        let trailing = body.trim_end().len();
        rendered.push_str(&body[trailing..]);
        Some(rendered)
    }
}
