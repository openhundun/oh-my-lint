//! `with` 框架：CTE 名称、闭括号与主查询的缩进。

use crate::span::Span;
use crate::sql::decision;
use crate::sql::lexer::{self, Kind, Token};
use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::subquery::SubqueryShapeRule;
use crate::sql::postgresql::dql::util::block_indent;

#[oh_my_lint_macros::clause_rules(input(single: bool), output = Mode, applies_to = "WITH headers")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WithStrategy {
    #[rule(
        code = "inline-single-simple-cte",
        when = single,
        output = Mode::Inline,
        description = "Keep one simple CTE on the WITH line",
        trigger = "The WITH header has one CTE with a simple query body.",
        layout = "Keep WITH, the CTE header, and its parenthesized body on one line.",
        rationale = "A short named query does not need a separate header line.",
        before = "with\nx as (select a from t)\nselect *\nfrom x;",
        after = "with x as (select a from t)\nselect *\nfrom x;",
    )]
    SingleSimple,
    #[rule(
        code = "break-with-header",
        otherwise,
        output = Mode::Break,
        description = "Put WITH on its own line before multiple or non-simple CTEs",
        trigger = "The WITH header does not have exactly one named CTE with a simple query body.",
        layout = "Put WITH on its own line. Start the first CTE on the next line at the same indentation.",
        rationale = "An independent header distinguishes the WITH keyword from a longer list of definitions.",
        before = "with a as (select 1),\nb as (select 2)\nselect *\nfrom a;",
        after = "with\na as (select 1),\nb as (select 2)\nselect *\nfrom a;",
    )]
    Expanded,
}

#[oh_my_lint_macros::clause_rules(applies_to = "WITH definitions and main query")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WithShapeRule {
    #[rule(
        code = "break-cte-after-comma",
        description = "Start each CTE after a comma on a new line",
        trigger = "A comma after a CTE's closing parenthesis is followed by another definition on the same line.",
        layout = "Keep the comma with the preceding CTE and start the next definition at the WITH indentation.",
        rationale = "Separate lines make adjacent CTE definitions easy to distinguish.",
        before = "with\na as (select 1), b as (select 2)\nselect *\nfrom a;",
        after = "with\na as (select 1),\nb as (select 2)\nselect *\nfrom a;"
    )]
    Separator,
    #[rule(
        code = "break-main-query",
        description = "Start the main query on a new line after WITH definitions",
        trigger = "The first clause of the main query is on a CTE line or at a different indentation from WITH.",
        layout = "Start the main query at the WITH indentation on a separate line.",
        rationale = "The query is easier to distinguish from the CTEs it uses.",
        before = "with x as (select 1) select *\nfrom x;",
        after = "with x as (select 1)\nselect *\nfrom x;"
    )]
    Query,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WithEdit {
    Header(Mode),
    Close,
    Shape(WithShapeRule),
}

/// `with` 框架：单个简单 CTE 与 `with` 同行；多个或非简单 CTE 分行。
pub(super) fn check(statement_start: usize, statement_text: &str, block: Span, found: &mut Vec<Violation>) {
    let text = &statement_text[block.start..block.end];
    let indent = block_indent(statement_text, block.start);
    let tokens = lexer::tokens(text);
    let Some(first) = tokens.first() else {
        return;
    };
    let base = statement_start + block.start;
    let anchor = Span::new(base + first.start, base + first.start + first.text.len());
    let blocks = crate::sql::splitter::all_statements(text);
    let bodies = &blocks[1..];
    let single = single_simple_cte(text, &tokens, bodies);
    let strategy = WithStrategy::select(single.is_some());
    let expected = strategy.mode();
    match expected {
        Mode::Break => {
            let multiline = matches!(tokens.get(1), Some(token) if token.kind == Kind::Whitespace && token.text.contains('\n'));
            if !multiline {
                let mut end = first.text.len();
                let bytes = text.as_bytes();
                while end < bytes.len() && matches!(bytes[end], b' ' | b'\t') {
                    end += 1;
                }
                found.push(Violation {
                    expected,
                    span: Span::new(base, base + end),
                    indent,
                    next_indent: None,
                    layout: ClausePlan::Local { doc: strategy.doc(), anchor, edit: QueryEdit::With(WithEdit::Header(expected)) },
                });
            }
        }
        Mode::Inline => {
            if let Some(cte) = &single
                && text[..=cte.close].contains('\n')
            {
                found.push(Violation {
                    expected,
                    span: Span::new(base, base + cte.close + 1),
                    indent,
                    next_indent: None,
                    layout: ClausePlan::Local { doc: strategy.doc(), anchor, edit: QueryEdit::With(WithEdit::Header(expected)) },
                });
            }
        }
    }
    if expected == Mode::Break {
        for inner in bodies {
            let before = &text[..inner.start];
            let trimmed = before.trim_end();
            if !trimmed.ends_with('(') {
                continue;
            }
            let before_paren = trimmed[..trimmed.len() - 1].trim_end();
            if !before_paren.to_ascii_lowercase().ends_with("as") {
                continue;
            }
            let close = inner.end;
            if close >= text.len() {
                continue;
            }
            if text.as_bytes().get(close) == Some(&b')') {
                let mut comma = close + 1;
                while text.as_bytes().get(comma).is_some_and(|byte| *byte == b' ' || *byte == b'\t') {
                    comma += 1;
                }
                if text.as_bytes().get(comma) == Some(&b',') {
                    let mut next = comma + 1;
                    let mut same_line = true;
                    while let Some(byte) = text.as_bytes().get(next) {
                        if *byte == b'\n' {
                            same_line = false;
                            break;
                        }
                        if *byte != b' ' && *byte != b'\t' {
                            break;
                        }
                        next += 1;
                    }
                    if same_line {
                        let rule = WithShapeRule::Separator;
                        found.push(Violation {
                            expected: Mode::Break,
                            span: Span::new(base + comma + 1, base + next),
                            indent,
                            next_indent: None,
                            layout: ClausePlan::Local {
                                doc: rule.doc(),
                                anchor: Span::new(base + comma, base + comma + 1),
                                edit: QueryEdit::With(WithEdit::Shape(rule)),
                            },
                        });
                    }
                }
            }
            if !crate::sql::splitter::has_top_level_newline(&text[inner.start..inner.end]) {
                continue;
            }
            let line_start = text[..close].rfind('\n').map_or(0, |index| index + 1);
            let prefix = &text[line_start..close];
            let aligned = prefix.chars().all(|character| character == ' ' || character == '\t') && prefix.len() == indent;
            if aligned {
                continue;
            }
            let same_line = !prefix.chars().all(|character| character == ' ' || character == '\t');
            let span_start = if same_line { close } else { line_start };
            found.push(Violation {
                expected: Mode::Break,
                span: Span::new(base + span_start, base + close + 1),
                indent,
                next_indent: None,
                layout: ClausePlan::Local {
                    doc: SubqueryShapeRule::AlignBody.doc(),
                    anchor: Span::new(base + close, base + close + 1),
                    edit: QueryEdit::With(WithEdit::Close),
                },
            });
        }
    }
    let clauses = crate::sql::splitter::clause_spans(text);
    if let Some(clause) = clauses.first() {
        let relative = block.start + clause.keyword_start;
        let line_start = statement_text[..relative].rfind('\n').map_or(0, |index| index + 1);
        let prefix = &statement_text[line_start..relative];
        if prefix.chars().all(|character| character == ' ' || character == '\t') && prefix.len() == indent {
            return;
        }
        let mut start = relative;
        let bytes = statement_text.as_bytes();
        while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
            start -= 1;
        }
        let rule = WithShapeRule::Query;
        let anchor_start = statement_start + relative;
        let keyword = clause.kind.split_once(' ').map_or(clause.kind, |(first, _)| first);
        found.push(Violation {
            expected: Mode::Break,
            span: Span::new(statement_start + start, anchor_start + clause.kind.len()),
            indent,
            next_indent: None,
            layout: ClausePlan::Local {
                doc: rule.doc(),
                anchor: Span::new(anchor_start, anchor_start + keyword.len()),
                edit: QueryEdit::With(WithEdit::Shape(rule)),
            },
        });
    }
}

struct SimpleCte<'a> {
    close: usize,
    header: &'a str,
    body: &'a str,
}

fn single_simple_cte<'a>(text: &'a str, tokens: &[Token<'_>], bodies: &[Span]) -> Option<SimpleCte<'a>> {
    let [span] = bodies else {
        return None;
    };
    let body = &text[span.start..span.end];
    if !decision::is_simple(body) {
        return None;
    }
    let open = text[..span.start].rfind('(')?;
    let close = span.end + text[span.end..].find(')')?;
    let with = tokens.iter().find(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case("with"))?;
    let header = &text[with.start + with.text.len()..open];
    lexer::tokens(header)
        .iter()
        .any(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment))
        .then_some(SimpleCte { close, header, body })
}

/// 折叠空白；字符串与引号标识符逐字节保留。
fn collapse(text: &str) -> String {
    let mut output = String::new();
    let mut pending = false;
    for token in crate::sql::lexer::tokens(text) {
        match token.kind {
            crate::sql::lexer::Kind::Whitespace | crate::sql::lexer::Kind::Comment => {
                if !output.is_empty() {
                    pending = true;
                }
            }
            _ => {
                if pending {
                    output.push(' ');
                    pending = false;
                }
                output.push_str(token.text);
            }
        }
    }
    output
}

pub(super) fn render(text: &str, violation: &Violation, edit: WithEdit) -> Option<String> {
    match edit {
        WithEdit::Header(Mode::Inline) => {
            let blocks = crate::sql::splitter::all_statements(text);
            let cte = single_simple_cte(text, &lexer::tokens(text), &blocks[1..])?;
            Some(format!("with {} ({})", collapse(cte.header), collapse(cte.body)))
        }
        WithEdit::Header(Mode::Break) => Some(format!("with\n{}", " ".repeat(violation.indent))),
        WithEdit::Close => {
            let pad = " ".repeat(violation.indent);
            let original = &text[violation.span.start..violation.span.end];
            Some(if original.starts_with(' ') || original.starts_with('\t') {
                format!("{pad})")
            } else {
                format!("\n{pad})")
            })
        }
        WithEdit::Shape(WithShapeRule::Separator) => Some(format!("\n{}", " ".repeat(violation.indent))),
        WithEdit::Shape(WithShapeRule::Query) => {
            let keyword = text[violation.span.start..violation.span.end].trim();
            Some(format!("\n{}{keyword}", " ".repeat(violation.indent)))
        }
    }
}
