//! 独立 `case` 表达式：分支复杂时展开；函数实参内的简单 `case` 与窗口内的 `case` 保持单行，复杂 `case` 不展开。

use crate::sql::core::spans::{case_spans, function_paren_spans, outermost, over_paren_spans};
use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::line_indent;
use oh_my_lint_lib_core::span::Span;

struct CaseContext<'a> {
    text: &'a str,
    in_window: bool,
}

#[oh_my_lint_macro::clause_rules(
    input(context: CaseContext<'_>),
    output = Mode,
    applies_to = "CASE expressions in queries"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CaseStrategy {
    #[rule(
        code = "inline-window-case",
        when = context.in_window,
        output = Mode::Inline,
        description = "Keep CASE expressions inside OVER inline",
        trigger = "A CASE expression inside an OVER clause, regardless of branch complexity or whether it is inside a function call.",
        layout = "Keep the CASE keywords and branches together on one line within the window specification.",
        rationale = "An inline CASE leaves the window's partitioning and ordering visible together.",
        before = "select rank() over(partition by (case\n    when grouping(s_state) = 0\n    then s_state\nend) order by sum(x) desc) as r from t;",
        after = "select rank() over(partition by (case when grouping(s_state) = 0 then s_state end) order by sum(x) desc) as r from t;",
    )]
    Window,
    #[rule(
        code = "break-complex-case",
        when = crate::sql::decision::branches_complex(context.text),
        output = Mode::Break,
        description = "Break a standalone CASE with complex branches",
        trigger = "A CASE outside window specifications and function arguments contains a subquery, complex function call, oversized IN list, or Boolean group; simple single-argument functions are not complex.",
        layout = "Start each WHEN, THEN, and ELSE on a separate line indented by four spaces; align END with the line containing CASE.",
        rationale = "Separate lines distinguish each condition from its result.",
        before = "select (case when x > 0 then jsonb_path_exists(y, '$') else null end) as v\nfrom t;",
        after = "select (case\n    when x > 0\n    then jsonb_path_exists(y, '$')\n    else null\nend) as v\nfrom t;",
    )]
    Complex,
    #[rule(
        code = "inline-simple-case",
        otherwise,
        output = Mode::Inline,
        description = "Keep a CASE with simple branches inline",
        trigger = "A CASE outside window specifications has no complex branches, whether standalone or inside a function argument.",
        layout = "Keep CASE, its branch keywords and expressions, and END on the same line; when a function argument ends with the CASE, put the closing parenthesis directly after END.",
        rationale = "Simple branches are short enough to read as a single expression, including as a function argument.",
        before = "select (case\n    when active\n    then 1\n    else 0\nend) as status\nfrom t;",
        after = "select (case when active then 1 else 0 end) as status from t;",
    )]
    Simple,
}

impl CaseStrategy {
    /// 独立 `case`：分支复杂则展开；函数实参内的复杂 `case` 与窗口内的 `case` 不展开。
    pub(super) fn check(statement_start: usize, statement_text: &str, body_base: usize, body: &str, found: &mut Vec<Violation>) {
        let nested: Vec<oh_my_lint_lib_core::span::Span> = crate::sql::splitter::all_statements(body).into_iter().skip(1).collect();
        let functions = function_paren_spans(body);
        let windows = over_paren_spans(body);
        let cases = outermost(case_spans(body));
        for case in cases {
            if nested.iter().any(|block| block.start <= case.start && case.end <= block.end) {
                continue;
            }
            let text = &body[case.start..case.end];
            let in_window = windows.iter().any(|span| span.start <= case.start && case.end <= span.end);
            let in_function = functions.iter().any(|span| span.start <= case.start && case.end <= span.end);
            if !in_window && in_function && crate::sql::decision::branches_complex(text) {
                continue;
            }
            let strategy = CaseStrategy::select(CaseContext { text, in_window });
            let expected = strategy.mode();
            let actual = crate::sql::splitter::has_top_level_newline(text);
            if (expected == Mode::Break) == actual {
                continue;
            }
            let mut end = case.end;
            if strategy == CaseStrategy::Simple && in_function {
                let tail = &body[case.end..];
                let rest = tail.trim_start_matches([' ', '\t', '\r', '\n']);
                let gap = &tail[..tail.len() - rest.len()];
                if rest.starts_with(')') && gap.contains('\n') {
                    end += gap.len();
                }
            }
            let start = statement_start + body_base + case.start;
            found.push(Violation {
                expected,
                span: Span::new(start, statement_start + body_base + end),
                indent: line_indent(statement_text, body_base + case.start),
                next_indent: None,
                layout: ClausePlan::Local { doc: strategy.doc(), anchor: Span::new(start, start + "case".len()), edit: QueryEdit::Case },
            });
        }
    }

    /// 独立 `case`：展开时每个分支关键字独占一行。
    pub(super) fn render(text: &str, violation: &Violation) -> Option<String> {
        let case_text = &text[violation.span.start..violation.span.end];
        let parts = Self::case_parts(case_text)?;
        match violation.expected {
            Mode::Break => {
                let padding = " ".repeat(violation.indent + 4);
                let pad = " ".repeat(violation.indent);
                let mut lines = vec!["case".to_owned()];
                for (keyword, content) in parts {
                    lines.push(format!("{padding}{keyword} {content}"));
                }
                lines.push(format!("{pad}end"));
                Some(lines.join("\n"))
            }
            Mode::Inline => {
                let mut joined = String::from("case");
                for (keyword, content) in parts {
                    joined.push(' ');
                    joined.push_str(keyword);
                    joined.push(' ');
                    joined.push_str(&content);
                }
                joined.push_str(" end");
                Some(joined)
            }
        }
    }

    /// 把 `case … end` 拆成 `(when|then|else, 正文)` 序列；嵌套 `case` 不拆。
    fn case_parts(text: &str) -> Option<Vec<(&'static str, String)>> {
        let tokens = crate::sql::lexer::tokens(text);
        let mut parts: Vec<(&'static str, String)> = Vec::new();
        let mut current: Option<(&'static str, usize)> = None;
        let mut depth = 0;
        for token in &tokens {
            if token.kind != crate::sql::lexer::Kind::Word {
                continue;
            }
            let lower = token.text.to_ascii_lowercase();
            if lower == "case" {
                depth += 1;
                continue;
            }
            if lower == "end" {
                depth -= 1;
                if depth == 0 {
                    if let Some((keyword, start)) = current.take() {
                        parts.push((keyword, text[start..token.start].trim().to_owned()));
                    }
                    return Some(parts);
                }
                continue;
            }
            if depth == 1 && matches!(lower.as_str(), "when" | "then" | "else") {
                if let Some((keyword, start)) = current.take() {
                    parts.push((keyword, text[start..token.start].trim().to_owned()));
                }
                let keyword = match lower.as_str() {
                    "when" => "when",
                    "then" => "then",
                    _ => "else",
                };
                current = Some((keyword, token.start + token.text.len()));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    fn format(sql: &str) -> String {
        crate::sql::format(sql).expect("format")
    }

    #[test]
    fn folds_multiline_simple_case_inside_function_argument() {
        let sql = "select sum(case\n        when direction = 'forward' then unit\n        else 0\n        end\n    ) * (max(array[id, vertical]))[2]\nfrom direction_with_vertical_change;";
        let expected = "select sum(case when direction = 'forward' then unit else 0 end) * (max(array[id, vertical]))[2] from direction_with_vertical_change;";
        assert_eq!(format(sql), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
        assert_eq!(format(expected), expected);
    }

    #[test]
    fn leaves_complex_case_inside_function_argument_unchanged() {
        let sql = "select sum(case when x > 0 then jsonb_path_exists(y, '$') else null end) as v from t;";
        assert_eq!(format(sql), sql);
        assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    }
}
