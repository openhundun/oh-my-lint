//! `select` 子句：元素数量、别名完整度与复杂表达式决定断行。

use crate::sql::decision;
use crate::sql::postgresql::dql::checker::{ClausePlan, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::trailing_indent;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(
    input(elements: &[Element]),
    output = Mode,
    applies_to = "SELECT projection lists"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SelectStrategy {
    #[rule(
        code = "break-single-subquery-projection",
        when = matches!(elements, [element] if decision::has_subquery(&element.text) || decision::function_contains_subquery(&element.text)),
        output = Mode::Break,
        description = "Break a single projection that contains a subquery",
        trigger = "Exactly one projection contains a subquery, including one in a function argument.",
        layout = "Start the projection on a new line indented by four spaces. Format the subquery independently.",
        rationale = "A separate line distinguishes the projected expression from the outer SELECT keyword.",
        before = "select (select 1) as n;",
        after = "select\n    (select 1) as n;",
    )]
    SingleSubquery,
    #[rule(
        code = "inline-single-projection",
        when = elements.len() <= 1,
        output = Mode::Inline,
        description = "Keep a single projection inline",
        trigger = "Zero or one projection, with no subquery. Empty lists are not reported.",
        layout = "Keep the projection on the same line as SELECT.",
        rationale = "A single projection without a nested query does not need a separate list line.",
        before = "select\n    a\nfrom t;",
        after = "select a from t;",
    )]
    SingleProjection,
    #[rule(
        code = "break-many-projections",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Put four or more projections on separate lines",
        trigger = "At least four top-level projections, regardless of complexity or aliases.",
        layout = "Put each projection on its own line indented by four spaces, with a comma after each projection except the last.",
        rationale = "Separate lines make longer lists easier to scan and edit.",
        before = "select distinct a, b, c, d\nfrom t;",
        after = "select\n    distinct a,\n    b,\n    c,\n    d\nfrom t;",
    )]
    ManyProjections,
    #[rule(
        code = "break-complex-projections",
        when = elements.iter().any(|element| decision::is_complex(&element.text, "select")),
        output = Mode::Break,
        description = "Break a short list that contains a complex projection",
        trigger = "Two or three projections with at least one complex expression, such as a subquery, a CASE expression, or an oversized IN list.",
        layout = "Put each projection on its own line indented by four spaces. Format any nested queries independently.",
        rationale = "Separate lines make a complex expression easier to distinguish from adjacent projections.",
        before = "select (select 1) as n, a\nfrom t;",
        after = "select\n    (select 1) as n,\n    a\nfrom t;",
    )]
    ComplexProjections,
    #[rule(
        code = "break-three-aliased-projections",
        when = elements.len() == 3 && elements.iter().all(|element| decision::has_alias(&element.text)),
        output = Mode::Break,
        description = "Break three projections that all have aliases",
        trigger = "Exactly three projections, all simple and all ending in an AS alias after token normalization.",
        layout = "Put each projection and its alias on a separate line indented by four spaces.",
        rationale = "One pair per line makes it easier to match each expression to its output name.",
        before = "select a as x, b as y, c as z\nfrom t;",
        after = "select\n    a as x,\n    b as y,\n    c as z\nfrom t;",
    )]
    ThreeAliasedProjections,
    #[rule(
        code = "inline-simple-projections",
        otherwise,
        output = Mode::Inline,
        description = "Keep other short lists of simple projections inline",
        trigger = "Two or three simple projections, except when all three have aliases.",
        layout = "Keep the projections on the same line as SELECT, separated by commas and spaces.",
        rationale = "A short list of simple projections is easy to read without line breaks.",
        before = "select\n    a,\n    b\nfrom t;",
        after = "select a, b from t;",
    )]
    SimpleProjections,
}

impl SelectStrategy {
    /// 判定非空的投影列表；保留已解析元素供修复复用。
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
            layout: ClausePlan::Select { strategy, keyword_span, elements },
        })
    }

    pub(super) fn clause_mode(elements: &[Element]) -> Mode {
        SelectStrategy::select(elements).mode()
    }
}
