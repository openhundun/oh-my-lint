//! Layout rules for comma-separated FROM sources.

use crate::sql::decision;
use crate::sql::postgresql::dql::checker::{ClausePlan, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::trailing_indent;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(
    input(elements: &[Element]),
    output = Mode,
    applies_to = "FROM lists without explicit joins"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FromStrategy {
    #[rule(
        code = "break-many-sources",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Break long FROM source lists",
        trigger = "The list has four or more sources.",
        layout = "Place one source per line beneath FROM, indented by four spaces.",
        rationale = "Separate lines make long source lists easier to scan.",
        before = "select a.id\nfrom a, b, c, d;",
        after = "select a.id\nfrom\n    a,\n    b,\n    c,\n    d;",
    )]
    ManySources,
    #[rule(
        code = "break-derived-source-list",
        when = elements.len() >= 2 && elements.iter().any(|element| decision::is_derived(&element.text)),
        output = Mode::Break,
        description = "Break short FROM lists that contain a derived source",
        trigger = "The list has two or three sources, including a parenthesized SELECT, WITH, or VALUES source.",
        layout = "Place one source per line beneath FROM, indented by four spaces.",
        rationale = "Separate lines distinguish derived sources from their neighbors.",
        before = "select a.id\nfrom a, (select 1) b;",
        after = "select a.id\nfrom\n    a,\n    (select 1) as b;",
    )]
    DerivedSourceList,
    #[rule(
        code = "inline-source-list",
        otherwise,
        output = Mode::Inline,
        description = "Keep other short FROM lists inline",
        trigger = "The list has one source, or two or three sources with none derived.",
        layout = "Start the source list on the FROM line, separating sources with commas and spaces.",
        rationale = "Short lists without competing derived sources need no extra lines.",
        before = "select a.id\nfrom\n    a,\n    b;",
        after = "select a.id\nfrom a, b;",
    )]
    InlineSourceList,
}

impl FromStrategy {
    /// Plans a nonempty source list without explicit joins, retaining parsed elements for rendering.
    pub(super) fn plan(body: &str, elements: Vec<Element>, keyword_span: Span, indent: usize) -> Option<Violation> {
        let strategy = Self::select(&elements);
        let expected = strategy.mode();
        if expected.list_layout_ok(body) {
            return None;
        }
        Some(Violation {
            expected,
            span: Span::new(keyword_span.end, keyword_span.end + body.len()),
            indent,
            next_indent: trailing_indent(body),
            layout: ClausePlan::From { strategy, keyword_span, elements },
        })
    }

    pub(super) fn clause_mode(elements: &[Element]) -> Mode {
        if elements.iter().any(|element| decision::has_join(&element.text)) {
            Mode::Break
        } else {
            FromStrategy::select(elements).mode()
        }
    }
}
