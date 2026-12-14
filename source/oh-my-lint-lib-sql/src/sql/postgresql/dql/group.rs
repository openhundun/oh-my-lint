//! 布尔组：组内超过 3 个条件或含复杂条件时逐条件断行。

use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::line_indent;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(
    input(conditions: &[Element]),
    output = Mode,
    applies_to = "Parenthesized condition groups in queries"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConditionGroupStrategy {
    #[rule(
        code = "break-many-group-conditions",
        when = conditions.len() > 3,
        output = Mode::Break,
        description = "Break a group of four or more conditions",
        trigger = "A parenthesized condition group has at least four top-level conditions, excluding the leading layout anchor.",
        layout = "Put the anchor and each condition on their own lines, indented by four spaces. Use 1 = 1 for an AND chain or 1 = 0 for an OR chain.",
        rationale = "One condition per line makes a long Boolean expression easier to scan.",
        before = "select true = (x = 1 or y = 2 or z = 3 or w = 4) as accepted\nfrom t;",
        after = "select true = (\n    1 = 0\n    or x = 1\n    or y = 2\n    or z = 3\n    or w = 4\n) as accepted\nfrom t;",
    )]
    Many,
    #[rule(
        code = "break-complex-group-conditions",
        when = conditions.iter().any(|condition| crate::sql::decision::is_complex(&condition.text, "where")),
        output = Mode::Break,
        description = "Break a short group that contains a complex condition",
        trigger = "A group with at most three top-level conditions contains a subquery, CASE expression, complex function call, oversized IN list, or nested Boolean group.",
        layout = "Indent the anchor and each condition by four spaces on separate lines. If the parentheses enclose just one nested condition, indent that condition without adding an anchor.",
        rationale = "Separate lines leave room for a complex condition without obscuring the other conditions.",
        before = "select true = (x = 1 and jsonb_path_exists(y, '$')) as accepted\nfrom t;",
        after = "select true = (\n    1 = 1\n    and x = 1\n    and jsonb_path_exists(y, '$')\n) as accepted\nfrom t;",
    )]
    Complex,
    #[rule(
        code = "inline-simple-group-conditions",
        otherwise,
        output = Mode::Inline,
        description = "Keep a short group of simple conditions inline",
        trigger = "A parenthesized condition group has at most three top-level conditions, all simple.",
        layout = "Keep the conditions and their connectors together between the existing parentheses, without a layout anchor.",
        rationale = "A short group of simple conditions is easy to read without extra lines.",
        before = "select true = (\n    1 = 0\n    or x = 1\n    or y = 2\n) as accepted\nfrom t;",
        after = "select true = (x = 1 or y = 2) as accepted from t;",
    )]
    Simple,
}

impl ConditionGroupStrategy {
    /// 布尔组：>3 个条件或含复杂条件则逐条件断行。
    pub(super) fn check(statement_start: usize, statement_text: &str, body_base: usize, body: &str, found: &mut Vec<Violation>) {
        let nested: Vec<oh_my_lint_lib_core::span::Span> = crate::sql::splitter::all_statements(body).into_iter().skip(1).collect();
        for group in crate::sql::splitter::condition_group_spans(body) {
            if nested.iter().any(|block| block.start <= group.start && group.end <= block.end) {
                continue;
            }
            let inner = &body[group.start..group.end];
            let conditions = crate::sql::splitter::split_elements("where", inner);
            if conditions.is_empty() {
                continue;
            }
            let strategy = ConditionGroupStrategy::select(&conditions);
            let expected = strategy.mode();
            let actual = crate::sql::splitter::has_top_level_newline(inner);
            if (expected == Mode::Break) == actual {
                continue;
            }
            let start = statement_start + body_base + group.start;
            found.push(Violation {
                expected,
                span: Span::new(start, statement_start + body_base + group.end),
                indent: line_indent(statement_text, body_base + group.start.saturating_sub(1)),
                next_indent: None,
                layout: ClausePlan::Local { doc: strategy.doc(), anchor: Span::new(start - 1, start), edit: QueryEdit::Group },
            });
        }
    }

    /// 布尔组：断行时补锚点与连接词，内联时丢锚点。
    pub(super) fn render(text: &str, violation: &Violation) -> Option<String> {
        let inner = &text[violation.span.start..violation.span.end];
        let elements = crate::sql::splitter::split_elements("where", inner);
        if elements.is_empty() {
            return None;
        }
        if elements.len() == 1 {
            let body = elements[0].text.trim();
            return Some(match violation.expected {
                Mode::Break => {
                    let padding = " ".repeat(violation.indent + 4);
                    let mut lines = body.lines();
                    let first = lines.next().unwrap_or("").trim_end();
                    let mut rendered = format!("\n{padding}{first}");
                    for line in lines {
                        rendered.push('\n');
                        if !line.trim().is_empty() {
                            rendered.push_str("    ");
                            rendered.push_str(line.trim_end());
                        }
                    }
                    rendered.push('\n');
                    rendered.push_str(&" ".repeat(violation.indent));
                    rendered
                }
                Mode::Inline => body.to_owned(),
            });
        }
        let connective = elements
            .iter()
            .skip(1)
            .map(|element| element.connector)
            .next()
            .or_else(|| elements.first().map(|element| element.connector))
            .unwrap_or(crate::sql::splitter::Connector::And);
        match violation.expected {
            Mode::Break => {
                let pad = " ".repeat(violation.indent);
                let padding = " ".repeat(violation.indent + 4);
                let anchor = if connective == crate::sql::splitter::Connector::Or { "1 = 0" } else { "1 = 1" };
                let mut lines = vec![anchor.to_owned()];
                for (index, element) in elements.iter().enumerate() {
                    let connector = if index == 0 { connective } else { element.connector };
                    lines.push(format!("{} {}", crate::sql::decision::connector_word(connector), element.text));
                }
                let content = lines.iter().map(|line| format!("{padding}{line}")).collect::<Vec<_>>().join("\n");
                Some(format!("\n{content}\n{pad}"))
            }
            Mode::Inline => {
                let mut joined = String::new();
                for (index, element) in elements.iter().enumerate() {
                    if index == 0 {
                        joined.push_str(&element.text);
                        continue;
                    }
                    joined.push(' ');
                    joined.push_str(crate::sql::decision::connector_word(element.connector));
                    joined.push(' ');
                    joined.push_str(&element.text);
                }
                Some(joined)
            }
        }
    }
}
