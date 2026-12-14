//! Layout rules for comma-separated ORDER BY expressions.

use crate::sql::decision;
use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::trailing_indent;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

const KIND: &str = "order by";

#[oh_my_lint_macro::clause_rules(
    input(elements: &[Element]),
    output = Mode,
    applies_to = "ORDER BY lists"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrderByStrategy {
    #[rule(
        code = "inline-single-ordering-item",
        when = elements.len() <= 1,
        output = Mode::Inline,
        description = "Keep a single ORDER BY item inline",
        trigger = "The list has at most one sort key, regardless of its complexity.",
        layout = "Start the sort key on the ORDER BY line.",
        rationale = "A single sort key does not need a separate list line.",
        before = "select a\nfrom t\norder by\n    a desc;",
        after = "select a from t order by a desc;",
    )]
    SingleItem,
    #[rule(
        code = "break-many-ordering-items",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Break long ORDER BY lists",
        trigger = "The list has four or more sort keys.",
        layout = "Place one sort key per line beneath ORDER BY, indented by four spaces.",
        rationale = "Separate lines make sort precedence easier to scan.",
        before = "select a\nfrom t\norder by a, b, c, d;",
        after = "select a\nfrom t\norder by\n    a,\n    b,\n    c,\n    d;",
    )]
    ManyItems,
    #[rule(
        code = "break-complex-ordering-list",
        when = elements.iter().any(|element| decision::is_complex(&element.text, KIND)),
        output = Mode::Break,
        description = "Break short ORDER BY lists that contain a complex expression",
        trigger = "Two or three sort keys include a CASE expression, a subquery, or an IN list with four or more items.",
        layout = "Place one sort key per line beneath ORDER BY, indented by four spaces.",
        rationale = "Separate lines distinguish complex sort keys from neighboring ones.",
        before = "select a\nfrom t\norder by a, case when b > 0 then 1 else 0 end;",
        after = "select a\nfrom t\norder by\n    a,\n    (case when b > 0 then 1 else 0 end);"
    )]
    ComplexList,
    #[rule(
        code = "inline-simple-ordering-list",
        otherwise,
        output = Mode::Inline,
        description = "Keep short, simple ORDER BY lists inline",
        trigger = "The list has two or three sort keys, none complex.",
        layout = "Start the list on the ORDER BY line, separating sort keys with commas and spaces.",
        rationale = "Short, simple lists need no extra lines.",
        before = "select a\nfrom t\norder by\n    a,\n    b desc;",
        after = "select a\nfrom t\norder by a, b desc;",
    )]
    SimpleList,
}

impl OrderByStrategy {
    pub(super) fn clause_mode(elements: &[Element]) -> Mode {
        OrderByStrategy::select(elements).mode()
    }

    pub(super) fn plan(body: &str, elements: Vec<Element>, keyword_span: Span, indent: usize) -> Option<Violation> {
        let strategy = OrderByStrategy::select(&elements);
        let expected = strategy.mode();
        if expected.list_layout_ok(body) {
            return None;
        }
        let anchor = Span::new(keyword_span.start, keyword_span.start + "order".len());
        Some(Violation {
            expected,
            span: Span::new(keyword_span.end, keyword_span.end + body.len()),
            indent,
            next_indent: trailing_indent(body),
            layout: ClausePlan::Local { doc: strategy.doc(), anchor, edit: QueryEdit::List(elements) },
        })
    }
}
