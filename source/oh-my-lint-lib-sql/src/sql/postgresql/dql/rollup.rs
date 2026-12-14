//! `group by` 里的 `rollup(...)` 参数列表。

use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::line_indent;
use crate::sql::splitter::Element;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(
    input(args: &[Element]),
    output = Mode,
    applies_to = "ROLLUP argument lists in GROUP BY"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RollupStrategy {
    #[rule(
        code = "break-many-rollup-arguments",
        when = args.len() >= 4,
        output = Mode::Break,
        description = "Put four or more ROLLUP arguments on separate lines",
        trigger = "ROLLUP has at least four top-level arguments, regardless of complexity.",
        layout = "Put each argument on its own line indented by four spaces. Align the closing parenthesis with the line containing ROLLUP.",
        rationale = "Separate lines make the grouping levels easier to scan.",
        before = "select a\nfrom t\ngroup by rollup(a, b, c, d);",
        after = "select a\nfrom t\ngroup by rollup(\n    a,\n    b,\n    c,\n    d\n);",
    )]
    Many,
    #[rule(
        code = "break-complex-rollup-arguments",
        when = args.iter().any(|argument| crate::sql::decision::is_complex(&argument.text, "group by")),
        output = Mode::Break,
        description = "Break a short ROLLUP list that contains a complex argument",
        trigger = "ROLLUP has one to three arguments, including a complex expression such as a CASE expression or complex function call.",
        layout = "Put each argument on its own line indented by four spaces. Align the closing parenthesis with the line containing ROLLUP.",
        rationale = "Giving a complex grouping expression its own line sets it apart from the other grouping levels.",
        before = "select a\nfrom t\ngroup by rollup(a, jsonb_path_exists(b, '$'));",
        after = "select a\nfrom t\ngroup by rollup(\n    a,\n    jsonb_path_exists(b, '$')\n);",
    )]
    Complex,
    #[rule(
        code = "inline-simple-rollup-arguments",
        otherwise,
        output = Mode::Inline,
        description = "Keep a short list of simple ROLLUP arguments inline",
        trigger = "ROLLUP has one to three arguments, all simple.",
        layout = "Keep the arguments within the parentheses on the ROLLUP line, separated by commas and spaces.",
        rationale = "A short list of simple grouping expressions does not need separate lines.",
        before = "select a\nfrom t\ngroup by rollup(\n    a,\n    b\n);",
        after = "select a from t group by rollup(a, b);",
    )]
    Simple,
}

impl RollupStrategy {
    /// `rollup(...)` 参数列表：≥4 或含复杂表达式时逐元素一行。
    pub(super) fn check(statement_start: usize, statement_text: &str, body_base: usize, body: &str, found: &mut Vec<Violation>) {
        let tokens = crate::sql::lexer::tokens(body);
        for (index, token) in tokens.iter().enumerate() {
            if token.kind != crate::sql::lexer::Kind::Word || !token.text.eq_ignore_ascii_case("rollup") {
                continue;
            }
            let mut probe = index + 1;
            while probe < tokens.len() && tokens[probe].kind == crate::sql::lexer::Kind::Whitespace {
                probe += 1;
            }
            if probe >= tokens.len() || tokens[probe].text != "(" {
                continue;
            }
            let open = tokens[probe].start;
            let mut depth = 0;
            let mut close = None;
            for next in &tokens[probe..] {
                if next.kind == crate::sql::lexer::Kind::Punct && next.text == "(" {
                    depth += 1;
                } else if next.kind == crate::sql::lexer::Kind::Punct && next.text == ")" {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(next.start);
                        break;
                    }
                }
            }
            let Some(close) = close else {
                continue;
            };
            let inner = &body[open + 1..close];
            let args = crate::sql::splitter::split_elements("group by", inner);
            if args.is_empty() {
                continue;
            }
            let strategy = RollupStrategy::select(&args);
            let expected = strategy.mode();
            let actual = crate::sql::splitter::has_top_level_newline(inner);
            if (expected == Mode::Break) == actual {
                continue;
            }
            let base = statement_start + body_base;
            found.push(Violation {
                expected,
                span: Span::new(base + open + 1, base + close),
                indent: line_indent(statement_text, body_base + token.start),
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: strategy.doc(),
                    anchor: Span::new(base + token.start, base + token.start + token.text.len()),
                    edit: QueryEdit::Rollup,
                },
            });
        }
    }

    /// `rollup(...)` 的参数列表：展开时一元素一行，`)` 回到 `rollup` 缩进。
    pub(super) fn render(text: &str, violation: &Violation) -> Option<String> {
        let inner = &text[violation.span.start..violation.span.end];
        let args = crate::sql::splitter::split_elements("group by", inner);
        if args.is_empty() {
            return None;
        }
        let texts: Vec<String> = args.into_iter().map(|argument| argument.text).collect();
        Some(match violation.expected {
            Mode::Break => {
                let padding = " ".repeat(violation.indent + 4);
                let pad = " ".repeat(violation.indent);
                let joined = texts.join(&format!(",\n{padding}"));
                format!("\n{padding}{joined}\n{pad}")
            }
            Mode::Inline => texts.join(", "),
        })
    }
}
