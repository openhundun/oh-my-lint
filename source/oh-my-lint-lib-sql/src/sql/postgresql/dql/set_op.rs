//! 集合运算：`union` / `intersect` / `except` 的运算符、分支与括号。

use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::util::block_indent;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(applies_to = "Set operations")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SetEdit {
    #[rule(
        code = "break-set-operator",
        description = "Start each set operator on its own line",
        trigger = "A set operator follows the preceding branch on the same line, is misaligned, or has an extra blank line before it.",
        layout = "Start UNION, UNION ALL, INTERSECT, or EXCEPT at the statement indentation on the immediately following line.",
        rationale = "A dedicated line makes the relation between neighboring branches visible.",
        before = "select a from t union all\nselect b from u;",
        after = "select a from t\nunion all\nselect b from u;"
    )]
    Operator,
    #[rule(
        code = "break-set-branch",
        description = "Start the next branch on a new line after a set operator",
        trigger = "A branch after a set operator starts on the operator's line or at a different indentation from the statement.",
        layout = "Start the branch on a separate line at the statement indentation.",
        rationale = "Each branch reads as an independent query block.",
        before = "select a from t\nunion all select b from u;",
        after = "select a from t\nunion all\nselect b from u;"
    )]
    Branch,
    #[rule(
        code = "strip-set-branch-parens",
        description = "Remove surrounding parentheses from a set operation branch",
        trigger = "An opening parenthesis and its matching closing parenthesis surround the entire branch.",
        layout = "Write the branch directly without that outer pair of parentheses.",
        rationale = "The set operator already separates the branches.",
        before = "select a from t\nexcept\n(select a from u);",
        after = "select a from t\nexcept\nselect a from u;"
    )]
    Parens,
}

impl SetEdit {
    /// 集合运算：运算符独占一行、分支按独立语句块判定、分支不加括号。
    pub(super) fn check(statement_start: usize, statement_text: &str, block: Span, clauses: &[crate::sql::splitter::Clause], found: &mut Vec<Violation>) {
        let text = &statement_text[block.start..block.end];
        let block_indent = block_indent(statement_text, block.start);
        let operators: Vec<&crate::sql::splitter::Clause> = clauses.iter().filter(|clause| crate::sql::splitter::SET_OPERATORS.contains(&clause.kind)).collect();
        for operator in &operators {
            let relative = block.start + operator.keyword_start;
            let line_start = statement_text[..relative].rfind('\n').map_or(0, |index| index + 1);
            let prefix = &statement_text[line_start..relative];
            let bytes = statement_text.as_bytes();
            let start = if prefix.chars().all(|character| character == ' ' || character == '\t') {
                let mut start = line_start;
                while start > 0 && matches!(bytes[start - 1], b' ' | b'\t' | b'\r' | b'\n') {
                    start -= 1;
                }
                let blank = statement_text[start..line_start].matches('\n').count() > 1;
                if prefix.len() == block_indent && !blank {
                    continue;
                }
                start
            } else {
                let mut start = relative;
                while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
                    start -= 1;
                }
                start
            };
            let anchor_start = statement_start + relative;
            let keyword = operator.kind.split_once(' ').map_or(operator.kind, |(first, _)| first);
            let edit = SetEdit::Operator;
            found.push(Violation {
                expected: Mode::Break,
                span: Span::new(statement_start + start, anchor_start + operator.kind.len()),
                indent: block_indent,
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: edit.doc(),
                    anchor: Span::new(anchor_start, anchor_start + keyword.len()),
                    edit: QueryEdit::Set(edit),
                },
            });
        }
        let mut bounds: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        for operator in &operators {
            bounds.push((start, operator.keyword_start));
            start = operator.body_start;
        }
        bounds.push((start, text.len()));
        for (index, (branch_start, branch_end)) in bounds.into_iter().enumerate() {
            let branch = &text[branch_start..branch_end];
            let trimmed = branch.trim();
            if trimmed.is_empty() {
                continue;
            }
            let leading = branch.len() - branch.trim_start().len();
            let trailing = branch.trim_end().len();
            let absolute_start = block.start + branch_start + leading;
            if index > 0 {
                let line_start = statement_text[..absolute_start].rfind('\n').map_or(0, |position| position + 1);
                let prefix = &statement_text[line_start..absolute_start];
                if !(prefix.chars().all(|character| character == ' ' || character == '\t') && prefix.len() == block_indent) {
                    let bytes = statement_text.as_bytes();
                    let mut start = absolute_start;
                    while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
                        start -= 1;
                    }
                    let edit = SetEdit::Branch;
                    let anchor_start = statement_start + absolute_start;
                    let anchor_len = if trimmed.starts_with('(') { 1 } else { crate::sql::lexer::tokens(trimmed)[0].text.len() };
                    found.push(Violation {
                        expected: Mode::Break,
                        span: Span::new(statement_start + start, anchor_start),
                        indent: block_indent,
                        next_indent: None,
                        layout: ClausePlan::Local {
                            doc: edit.doc(),
                            anchor: Span::new(anchor_start, anchor_start + anchor_len),
                            edit: QueryEdit::Set(edit),
                        },
                    });
                }
            }
            if trimmed.starts_with('(') && trimmed.ends_with(')') {
                let edit = SetEdit::Parens;
                let anchor_start = statement_start + absolute_start;
                found.push(Violation {
                    expected: Mode::Inline,
                    span: Span::new(anchor_start, statement_start + block.start + branch_start + trailing),
                    indent: block_indent,
                    next_indent: None,
                    layout: ClausePlan::Local { doc: edit.doc(), anchor: Span::new(anchor_start, anchor_start + 1), edit: QueryEdit::Set(edit) },
                });
                continue;
            }
            super::checker::check_clauses(statement_start, statement_text, absolute_start, block.start + branch_start + trailing, found);
        }
    }

    pub(super) fn render(text: &str, violation: &Violation, edit: SetEdit) -> Option<String> {
        match edit {
            SetEdit::Operator => {
                let operator = text[violation.span.start..violation.span.end].trim();
                Some(format!("\n{}{operator}", " ".repeat(violation.indent)))
            }
            SetEdit::Branch => Some(format!("\n{}", " ".repeat(violation.indent))),
            SetEdit::Parens => {
                let branch = text[violation.span.start..violation.span.end].trim();
                let masked = crate::sql::lexer::mask(branch);
                let mut depth = 0;
                let mut close = None;
                for (index, character) in masked.char_indices() {
                    if character == '(' {
                        depth += 1;
                    } else if character == ')' {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(index);
                            break;
                        }
                    }
                }
                if close != Some(branch.len() - 1) {
                    return None;
                }
                Some(branch[1..branch.len() - 1].trim().to_owned())
            }
        }
    }
}
