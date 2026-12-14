//! Layout rules for comma-separated GROUP BY expressions.

use crate::sql::decision;
use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::trailing_indent;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

const KIND: &str = "group by";

#[oh_my_lint_macro::clause_rules(
    input(elements: &[Element]),
    output = Mode,
    applies_to = "GROUP BY lists"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GroupByStrategy {
    #[rule(
        code = "inline-single-grouping-item",
        when = elements.len() <= 1,
        output = Mode::Inline,
        description = "Keep a single GROUP BY item inline",
        trigger = "The list has at most one grouping expression, regardless of its complexity.",
        layout = "Start the expression on the GROUP BY line.",
        rationale = "A single expression does not need a separate list line.",
        before = "select a\nfrom t\ngroup by\n    a;",
        after = "select a from t group by a;",
    )]
    SingleItem,
    #[rule(
        code = "break-many-grouping-items",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Break long GROUP BY lists",
        trigger = "The list has four or more grouping expressions.",
        layout = "Place one expression per line beneath GROUP BY, indented by four spaces.",
        rationale = "Separate lines make long grouping lists easier to scan.",
        before = "select a\nfrom t\ngroup by a, b, c, d;",
        after = "select a\nfrom t\ngroup by\n    a,\n    b,\n    c,\n    d;",
    )]
    ManyItems,
    #[rule(
        code = "break-complex-grouping-list",
        when = elements.iter().any(|element| decision::is_complex(&element.text, KIND)),
        output = Mode::Break,
        description = "Break short GROUP BY lists that contain a complex expression",
        trigger = "Two or three grouping expressions include a CASE expression, a subquery, a complex function call, or an IN list with four or more items.",
        layout = "Place one expression per line beneath GROUP BY, indented by four spaces.",
        rationale = "Separate lines distinguish complex expressions from neighboring grouping items.",
        before = "select a\nfrom t\ngroup by a, jsonb_path_exists(b, '$');",
        after = "select a\nfrom t\ngroup by\n    a,\n    jsonb_path_exists(b, '$');",
    )]
    ComplexList,
    #[rule(
        code = "inline-simple-grouping-list",
        otherwise,
        output = Mode::Inline,
        description = "Keep short, simple GROUP BY lists inline",
        trigger = "The list has two or three grouping expressions, none complex.",
        layout = "Start the list on the GROUP BY line, separating expressions with commas and spaces.",
        rationale = "Short, simple lists need no extra lines.",
        before = "select a\nfrom t\ngroup by\n    a,\n    b;",
        after = "select a\nfrom t\ngroup by a, b;",
    )]
    SimpleList,
}

impl GroupByStrategy {
    pub(super) fn clause_mode(elements: &[Element]) -> Mode {
        GroupByStrategy::select(elements).mode()
    }

    pub(super) fn plan(body: &str, elements: Vec<Element>, keyword_span: Span, indent: usize) -> Option<Violation> {
        let strategy = GroupByStrategy::select(&elements);
        let expected = strategy.mode();
        if expected.list_layout_ok(body) {
            return None;
        }
        let anchor = Span::new(keyword_span.start, keyword_span.start + "group".len());
        Some(Violation {
            expected,
            span: Span::new(keyword_span.end, keyword_span.end + body.len()),
            indent,
            next_indent: trailing_indent(body),
            layout: ClausePlan::Local { doc: strategy.doc(), anchor, edit: QueryEdit::List(elements) },
        })
    }
}
