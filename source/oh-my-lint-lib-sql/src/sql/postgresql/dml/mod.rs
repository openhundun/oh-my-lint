//! DML 版式与共享子句：`DELETE`、`EXPLAIN`、`INSERT`、`UPDATE`。

use sqlparser::ast::{SetExpr, Statement};

use crate::sql::lexer::{self, Kind};
use crate::sql::parse::{self, Dialect};
use crate::sql::postgresql::dql::{Mode, r#where};
use crate::sql::rules::Changes;
use crate::sql::token;
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

pub(crate) mod cte;
pub(crate) mod delete;
pub(crate) mod explain;
pub(crate) mod header;
pub(crate) mod insert;
pub(crate) mod on_conflict;
pub(crate) mod returning;
pub(crate) mod sources;
pub(crate) mod update;

#[cfg(test)]
pub(crate) fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    layout_traced(sql, dialect, &mut Changes::new(false))
}

#[cfg(test)]
fn render(sql: &str) -> String {
    let output = layout(sql, Dialect::Postgres).expect("layout");
    assert_eq!(layout(&output, Dialect::Postgres), Some(output.clone()));
    output
}

/// 渲染 DML；解析或重解析失败时不保留任何布局归因。
pub(crate) fn layout_traced(sql: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    lexer::with_dialect(dialect, || layout_inner(sql, dialect, changes))
}

fn layout_inner(sql: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    let source = sql.trim();
    let normalized = token::normalize(source);
    let normalized = normalized.trim_end_matches(';').trim_end();
    if normalized.is_empty() {
        return None;
    }
    let statements = parse::parse(normalized, dialect).ok()?;
    let mut local = Changes::new(changes.enabled());
    let output = match statements.as_slice() {
        [Statement::Delete(delete)] => delete::DeleteStatementStrategy::layout(normalized, delete, &mut local)?,
        [Statement::Update(_)] => update::UpdateStatementStrategy::layout(normalized, source, dialect, &mut local)?,
        [Statement::Insert(_)] => insert::InsertEdit::layout(normalized, dialect, &mut local)?,
        [Statement::Explain { statement, .. }] => explain::ExplainEdit::layout(normalized, statement, dialect, &mut local)?,
        [Statement::Query(query)] => match query.body.as_ref() {
            SetExpr::Delete(Statement::Delete(delete)) => delete::DeleteStatementStrategy::layout(normalized, delete, &mut local)?,
            SetExpr::Update(_) => update::UpdateStatementStrategy::layout(normalized, source, dialect, &mut local)?,
            SetExpr::Insert(_) => insert::InsertEdit::layout(normalized, dialect, &mut local)?,
            _ => return None,
        },
        _ => return None,
    };
    if parse::parse(&output, dialect).is_err() {
        return None;
    }
    local.remap(normalized, source);
    changes.extend(local, sql.len() - sql.trim_start().len());
    Some(output)
}

/// 已切出的子句；正文包含关键字后的间隔，不包含下一个关键字。
#[derive(Clone, Copy)]
pub(super) struct Clause<'a> {
    pub(super) keyword: Span,
    pub(super) body: &'a str,
}

impl Clause<'_> {
    fn record_body(self, rendered: &str, doc: &'static RuleDoc, changes: &mut Changes) {
        if changes.enabled() && self.body.trim_end() != rendered {
            changes.record(self.keyword, doc);
        }
    }
}

pub(super) fn leading_gap(text: &str, start: usize) -> &str {
    let prefix = &text[..start];
    &prefix[prefix.trim_end().len()..]
}

pub(super) fn separator(mode: Mode) -> &'static str {
    match mode {
        Mode::Inline => " ",
        Mode::Break => "\n",
    }
}

/// 一个深度 0 的单词。
pub(super) struct Word {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) text: String,
}

impl Word {
    pub(super) fn span(&self) -> Span {
        Span::new(self.start, self.end)
    }

    pub(super) fn top_level(text: &str) -> Vec<Word> {
        let mut depth = 0i32;
        let mut words = Vec::new();
        for token in lexer::tokens(text) {
            match token.kind {
                Kind::Punct if token.text == "(" => depth += 1,
                Kind::Punct if token.text == ")" => depth -= 1,
                Kind::Word if depth == 0 => words.push(Word { start: token.start, end: token.start + token.text.len(), text: token.text.to_ascii_lowercase() }),
                _ => {}
            }
        }
        words
    }
}

/// `where`：与 DQL 共用条件块；内联不包，断行时整块加括号。
pub(super) fn render_where(clause: Clause<'_>, mut condition: r#where::ConditionBody<'_>, output: &mut String, changes: &mut Changes) {
    output.push_str("where");
    let start = output.len();
    let inner = condition.inner;
    let mut words = lexer::tokens(inner).into_iter().filter(|token| token.kind == Kind::Word).map(|token| token.text.to_ascii_lowercase());
    if words.next().as_deref() == Some("current") && words.next().as_deref() == Some("of") {
        output.push(' ');
        output.push_str(&collapse(inner));
        return;
    }
    if condition.elements.len() > 1 {
        for element in &mut condition.elements {
            element.text = collapse(&element.text);
        }
    }
    let strategy = condition.strategy();
    if condition.elements.len() <= 1 {
        output.push(' ');
        output.push_str(&collapse(inner));
    } else {
        match strategy.mode() {
            Mode::Inline => {
                output.push(' ');
                output.push_str(&r#where::inline_text(&condition.elements));
            }
            Mode::Break => {
                output.push_str(" (");
                for line in r#where::block_lines(&condition.elements) {
                    output.push_str("\n    ");
                    output.push_str(&line);
                }
                output.push_str("\n)");
            }
        }
    }
    clause.record_body(&output[start..], strategy.doc(), changes);
}

/// 把任意空白折叠成一个空格；字符串、引号标识符逐字节保留。
pub(super) fn collapse(text: &str) -> String {
    let mut output = String::new();
    let mut pending = false;
    for token in lexer::tokens(text) {
        match token.kind {
            Kind::Whitespace | Kind::Comment => {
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
