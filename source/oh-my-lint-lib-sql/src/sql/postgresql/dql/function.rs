//! 函数实参：含子查询时逐实参展开，并沿嵌套调用链递归。

use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::{collapse_whitespace, line_indent};
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(applies_to = "Function argument lists in queries")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FunctionArgRule {
    #[rule(
        code = "break-subquery-arguments",
        description = "Break function arguments that contain a subquery",
        trigger = "A function's arguments contain a subquery, directly or through another call, and the argument list does not already start on a new line.",
        layout = "Start each argument on its own line indented by four spaces. Align the closing parenthesis with the line containing the function name.",
        rationale = "Separate lines make a subquery argument easier to distinguish from simpler arguments.",
        before = "select a\nfrom t\nwhere a = coalesce((select 1), 0);",
        after = "select a\nfrom t\nwhere a = coalesce(\n    (select 1),\n    0\n);"
    )]
    BreakSubqueryArguments,
}

impl FunctionArgRule {
    /// 函数实参内出现子查询时，实参逐行展开；已展开的保持原样。
    pub(super) fn check(statement_start: usize, statement_text: &str, body_base: usize, body: &str, found: &mut Vec<Violation>) {
        let nested: Vec<oh_my_lint_lib_core::span::Span> = crate::sql::splitter::all_statements(body).into_iter().skip(1).collect();
        for call in crate::sql::core::spans::function_paren_spans(body) {
            if nested.iter().any(|block| block.start <= call.start && call.end <= block.end) {
                continue;
            }
            let tokens = crate::sql::lexer::tokens(body);
            let Some(name) = tokens.iter().find(|token| token.start == call.start) else {
                continue;
            };
            if name.kind == crate::sql::lexer::Kind::Word
                && matches!(
                    name.text.to_ascii_lowercase().as_str(),
                    "over" | "filter" | "within" | "partition" | "group" | "order" | "by" | "using" | "on" | "rollup"
                )
            {
                continue;
            }
            let Some(open) = tokens
                .iter()
                .find(|token| token.start > call.start && token.kind == crate::sql::lexer::Kind::Punct && token.text == "(")
            else {
                continue;
            };
            let inner_start = open.start + 1;
            let inner_end = call.end.saturating_sub(1);
            if inner_start >= inner_end {
                continue;
            }
            let inner = &body[inner_start..inner_end];
            if inner.trim_start_matches([' ', '\t', '\r']).starts_with('\n') || !crate::sql::decision::has_subquery(inner) {
                continue;
            }
            let base = statement_start + body_base;
            found.push(Violation {
                expected: Mode::Break,
                span: Span::new(base + inner_start, base + inner_end),
                indent: line_indent(statement_text, body_base + call.start),
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: FunctionArgRule::BreakSubqueryArguments.doc(),
                    anchor: Span::new(base + name.start, base + name.start + name.text.len()),
                    edit: QueryEdit::FunctionArgs,
                },
            });
        }
    }

    /// 函数实参列表：含子查询时逐实参一行，闭括号回到函数名缩进。
    pub(super) fn render(text: &str, violation: &Violation) -> Option<String> {
        let inner = &text[violation.span.start..violation.span.end];
        let args = crate::sql::splitter::split_elements("select", inner);
        if args.is_empty() {
            return None;
        }
        let padding = " ".repeat(violation.indent + 4);
        let pad = " ".repeat(violation.indent);
        let rendered = args.iter().map(|argument| collapse_whitespace(&argument.text)).collect::<Vec<_>>().join(&format!(",\n{padding}"));
        Some(format!("\n{padding}{rendered}\n{pad}"))
    }
}
