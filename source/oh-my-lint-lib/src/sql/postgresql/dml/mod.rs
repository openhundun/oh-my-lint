//! DML 版式与共享子句：`DELETE`、`EXPLAIN`、`INSERT`、`UPDATE`。

use sqlparser::ast::{SetExpr, Statement};

use crate::model::RuleDoc;
use crate::span::Span;
use crate::sql::decision;
use crate::sql::lexer::{self, Kind};
use crate::sql::parse::{self, Dialect};
use crate::sql::postgresql::dql::with::WithStrategy;
use crate::sql::postgresql::dql::{Mode, r#where};
use crate::sql::rules::{Changes, TokenMap};
use crate::sql::splitter::{self, Element};
use crate::sql::token;

pub(crate) mod delete;
pub(crate) mod explain;
pub(crate) mod insert;
pub(crate) mod on_conflict;
pub(crate) mod update;

#[cfg(test)]
pub(crate) fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    layout_traced(sql, dialect, &mut Changes::new(false))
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
        [Statement::Delete(delete)] => delete::layout_delete(normalized, delete, &mut local)?,
        [Statement::Update(_)] => update::layout_update(normalized, source, dialect, &mut local)?,
        [Statement::Insert(_)] => insert::layout_insert(normalized, dialect, &mut local)?,
        [Statement::Explain { statement, .. }] => explain::layout_explain(normalized, statement, dialect, &mut local)?,
        [Statement::Query(query)] => match query.body.as_ref() {
            SetExpr::Delete(Statement::Delete(delete)) => delete::layout_delete(normalized, delete, &mut local)?,
            SetExpr::Update(_) => update::layout_update(normalized, source, dialect, &mut local)?,
            SetExpr::Insert(_) => insert::layout_insert(normalized, dialect, &mut local)?,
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

#[oh_my_lint_macros::clause_rules(applies_to = "WITH before INSERT, UPDATE, or DELETE")]
pub(crate) enum DmlCteEdit {
    #[rule(
        code = "break-main-dml-after-cte",
        description = "Start the main DML statement on a new line after its CTEs",
        trigger = "A separately rendered WITH prefix and its main INSERT, UPDATE, or DELETE are not separated by a single newline.",
        layout = "Start the main statement at column one on the line after the WITH definitions.",
        rationale = "The line break separates the mutation from the named queries it uses.",
        before = "with x as (select 1) update t\nset a = 1;",
        after = "with x as (select 1)\nupdate t\nset a = 1;"
    )]
    MainStatement,
}

#[oh_my_lint_macros::clause_rules(applies_to = "UPDATE and DELETE headers")]
pub(crate) enum DmlHeaderEdit {
    #[rule(
        code = "inline-dml-target",
        description = "Keep the UPDATE or DELETE FROM target inline",
        trigger = "Rendering the UPDATE or DELETE FROM header changes the target or the whitespace joining it to the keyword.",
        layout = "Keep the target on the keyword line and collapse extra whitespace within the header.",
        rationale = "The action and its target read as a single unit.",
        before = "update  t set a = 1;",
        after = "update t set a = 1;"
    )]
    InlineTarget,
    #[rule(
        code = "inline-delete-cte-prefix",
        description = "Keep a simple DELETE's WITH definitions inline",
        trigger = "A DELETE is eligible for inline CTE rendering and the WITH prefix itself changes.",
        layout = "Keep the WITH definitions on the WITH line, independently of the boundary before DELETE.",
        rationale = "Simple CTE definitions can be read without line breaks.",
        before = "with\nx as (select 1) delete from t;",
        after = "with x as (select 1) delete from t;"
    )]
    InlineDeleteCte,
}

/// `with` 框架单独排版后拼回 DML：借用 `select 1` 让 DQL 只处理 CTE 部分。
///
/// DQL 无法稳定渲染的 CTE（例如递归 `values` 体）保留原正文，
/// 但至少把 `with` 与它引领的 CTE 定义分到两行。
pub(super) fn format_cte_prefix(prefix: &str, statement: Span, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    let body = prefix.trim_end();
    let synthetic = format!("{body}\nselect 1");
    let mut nested = Changes::new(changes.enabled());
    let formatted = crate::sql::fix::format_with_trace(&synthetic, dialect, &mut nested).ok();
    let output = if let Some(cte) = formatted.as_deref().and_then(|text| text.trim_end().rsplit_once("\nselect 1")).map(|(cte, _)| cte.trim_end())
        && !cte.is_empty()
        && parse::parse(&format!("{cte}\nselect 1"), dialect).is_ok()
    {
        nested.retain(|span, _| span.end <= body.len());
        changes.extend(nested, 0);
        cte.to_owned()
    } else {
        let trimmed = prefix.trim();
        let rest = trimmed.strip_prefix("with").or_else(|| trimmed.strip_prefix("WITH"))?.trim_start();
        if rest.is_empty() {
            return None;
        }
        let rendered = format!("with\n{rest}");
        if changes.enabled() && body != rendered {
            let start = prefix.len() - prefix.trim_start().len();
            changes.record(Span::new(start, start + "with".len()), WithStrategy::Expanded.doc());
        }
        rendered
    };
    if changes.enabled() && &prefix[body.len()..] != "\n" {
        changes.record(statement, DmlCteEdit::MainStatement.doc());
    }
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

/// Check whether a later VALUES pass restored the source's original layout.
pub(crate) fn inline_source_is_unchanged(original: &str, rendered: &str, anchor: Span, map: &TokenMap<'_>) -> bool {
    let Some(mapped) = map.span(anchor) else {
        return false;
    };
    source_body(&original[anchor.end..]) == source_body(&rendered[mapped.end..])
}

fn source_body(tail: &str) -> &str {
    let mut depth = 0i32;
    for token in lexer::tokens(tail) {
        match token.kind {
            Kind::Punct if token.text == "(" => depth += 1,
            Kind::Punct if token.text == ")" => depth -= 1,
            Kind::Punct if depth == 0 && token.text == ";" => return tail[..token.start].trim_end(),
            Kind::Word if depth == 0 && ["where", "returning"].iter().any(|word| token.text.eq_ignore_ascii_case(word)) => return tail[..token.start].trim_end(),
            _ => {}
        }
    }
    tail.trim_end()
}

pub(super) fn separator(mode: Mode) -> &'static str {
    match mode {
        Mode::Inline => " ",
        Mode::Break => "\n",
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SourceMode {
    JoinLines,
    DerivedTable,
    Inline,
}

#[oh_my_lint_macros::clause_rules(input(source: SourceShape), output = SourceMode, applies_to = "UPDATE FROM and DELETE USING sources")]
#[derive(Clone, Copy)]
pub(crate) enum SourceStrategy {
    #[rule(
        code = "break-dml-source-joins",
        when = source.has_join,
        output = SourceMode::JoinLines,
        description = "Put explicit joins on separate lines in UPDATE FROM or DELETE USING",
        trigger = "A FROM or USING source contains at least one explicit join at the top level.",
        layout = "Keep the first source with FROM or USING. Start each join at the same indentation on its own line.",
        rationale = "Each join and its condition read as a single unit.",
        before = "update t\nset a = s.a\nfrom s left join u on s.id = u.id;",
        after = "update t\nset a = s.a\nfrom s\nleft join u on s.id = u.id;",
    )]
    Joins,
    #[rule(
        code = "break-dml-derived-source",
        when = source.expanded_derived,
        output = SourceMode::DerivedTable,
        description = "Expand a lone derived source with a non-simple query",
        trigger = "There are no top-level joins, and the only source is a parenthesized non-simple SELECT or WITH query that can be formatted.",
        layout = "Keep the opening parenthesis with FROM or USING, indent the query by four spaces, and align the closing parenthesis with the source keyword.",
        rationale = "The parentheses mark the query as one source even when its body needs several lines.",
        before = "update t set a = s.a from (\n    select a\n    from u\n    where x = 1 and y = 2) s;",
        after = "update t set a = s.a from (\n    select a\n    from u\n    where x = 1 and y = 2\n) as s;",
    )]
    Derived,
    #[rule(
        code = "inline-dml-sources",
        otherwise,
        output = SourceMode::Inline,
        description = "Keep the remaining UPDATE FROM or DELETE USING sources inline",
        trigger = "There are no top-level joins and no eligible lone derived query to expand.",
        layout = "Keep the source or comma-separated sources on the keyword line.",
        rationale = "Separate lines are reserved for explicit joins and the bodies of non-simple derived queries.",
        before = "delete from t\nusing\n    u, v;",
        after = "delete from t\nusing u, v;",
    )]
    Inline,
}

struct SourceShape {
    has_join: bool,
    expanded_derived: bool,
}

pub(super) struct Sources<'a> {
    pub(super) clause: Clause<'a>,
    joins: Vec<usize>,
    elements: Vec<Element>,
}

impl<'a> Sources<'a> {
    pub(super) fn parse(clause: Clause<'a>) -> Self {
        let joins = join_starts(clause.body);
        let elements = if joins.is_empty() { splitter::split_elements("from", clause.body) } else { Vec::new() };
        Self { clause, joins, elements }
    }

    pub(super) fn is_single(&self) -> bool {
        self.joins.is_empty() && self.elements.len() <= 1
    }

    pub(super) fn render(self, keyword: &str, output: &mut String, changes: &mut Changes) {
        let Self { clause, joins, elements } = self;
        let derived = match elements.as_slice() {
            [element] => render_derived_source(clause, &element.text, changes),
            _ => None,
        };
        let strategy = SourceStrategy::select(SourceShape { has_join: !joins.is_empty(), expanded_derived: derived.is_some() });
        output.push_str(keyword);
        let start = output.len();
        match strategy.mode() {
            SourceMode::JoinLines => {
                let first = collapse(&clause.body[..joins[0]]);
                if !first.is_empty() {
                    output.push(' ');
                    output.push_str(&first);
                }
                for (index, &join) in joins.iter().enumerate() {
                    let end = joins.get(index + 1).copied().unwrap_or(clause.body.len());
                    output.push('\n');
                    output.push_str(&collapse(&clause.body[join..end]));
                }
                clause.record_body(&output[start..], strategy.doc(), changes);
            }
            SourceMode::DerivedTable => {
                let (body, frame_changed) = derived.expect("selected a rendered derived source");
                output.push_str(&body);
                if frame_changed {
                    changes.record(clause.keyword, strategy.doc());
                }
            }
            SourceMode::Inline => {
                output.push(' ');
                output.push_str(&collapse(clause.body));
                clause.record_body(&output[start..], strategy.doc(), changes);
            }
        }
    }
}

/// 单元素派生表且子查询非简单时按 DQL 子查询版式展开。
fn render_derived_source(clause: Clause<'_>, element: &str, changes: &mut Changes) -> Option<(String, bool)> {
    let tokens = lexer::tokens(element);
    let open = tokens.iter().find(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment))?;
    if open.kind != Kind::Punct || open.text != "(" {
        return None;
    }
    let mut depth = 0i32;
    let mut close = None;
    for token in &tokens {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    close = Some(token);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let first = tokens.iter().find(|token| token.start > open.start && !matches!(token.kind, Kind::Whitespace | Kind::Comment))?;
    if first.kind != Kind::Word || !(first.text.eq_ignore_ascii_case("select") || first.text.eq_ignore_ascii_case("with")) {
        return None;
    }
    let inner_start = open.start + 1;
    let inner = &element[inner_start..close.start];
    if decision::is_simple(inner) {
        return None;
    }
    let alias = element[close.start + 1..].trim();
    let mut local = Changes::new(changes.enabled());
    let nested = crate::sql::postgresql::dql::subquery::format_nested_traced(inner, 0, lexer::current_dialect(), &mut local)?;
    let frame_changed = if changes.enabled() {
        let start = clause.body.len() - clause.body.trim_start().len();
        changes.extend(local, clause.keyword.end + start + inner_start);
        let alias_gap = if alias.is_empty() { "" } else { " " };
        &clause.body[..start + open.start] != " "
            || leading_gap(inner, inner.len()) != "\n"
            || &inner[..inner.len() - inner.trim_start().len()] != "\n    "
            || leading_gap(&element[close.start..], element.len() - close.start - alias.len()) != alias_gap
    } else {
        false
    };
    let rendered = if alias.is_empty() { format!(" ({nested})") } else { format!(" ({nested}) {alias}") };
    Some((rendered, frame_changed))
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
}

/// `where`：与 DQL 共用条件块；内联不包，断行时整块加括号。
pub(super) fn render_where(clause: Clause<'_>, mut condition: r#where::ConditionBody<'_>, output: &mut String, changes: &mut Changes) {
    output.push_str("where");
    let start = output.len();
    let inner = condition.inner;
    if is_current_of(inner) {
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

fn is_current_of(body: &str) -> bool {
    let mut words = lexer::tokens(body).into_iter().filter(|token| token.kind == Kind::Word).map(|token| token.text.to_ascii_lowercase());
    words.next().as_deref() == Some("current") && words.next().as_deref() == Some("of")
}

#[oh_my_lint_macros::clause_rules(input(elements: &[Element]), output = Mode, applies_to = "UPDATE and DELETE RETURNING lists")]
#[derive(Clone, Copy)]
pub(crate) enum ReturningStrategy {
    #[rule(
        code = "break-many-returning-items",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Put four or more RETURNING items on separate lines",
        trigger = "At least four top-level RETURNING items, regardless of complexity or aliases.",
        layout = "Start each item on its own line indented by four spaces, with commas between items.",
        rationale = "One item per line makes a long result list easier to scan.",
        before = "delete from t\nreturning a, b, c, d;",
        after = "delete from t\nreturning\n    a,\n    b,\n    c,\n    d;",
    )]
    Many,
    #[rule(
        code = "break-complex-returning-items",
        when = elements.iter().any(|element| decision::is_complex(&element.text, "select")),
        output = Mode::Break,
        description = "Expand a short RETURNING list that contains a complex expression",
        trigger = "One to three items, with at least one complex expression such as a subquery or CASE expression.",
        layout = "Indent the items by four spaces and keep each item separate from its neighbors.",
        rationale = "A complex return expression is easier to find when it does not run into the rest of the list.",
        before = "delete from t\nreturning (select 1) as n;",
        after = "delete from t\nreturning\n    (select 1) as n;",
    )]
    Complex,
    #[rule(
        code = "break-three-aliased-returning-items",
        when = elements.len() == 3 && elements.iter().all(|element| decision::has_alias(&element.text)),
        output = Mode::Break,
        description = "Put three aliased RETURNING items on separate lines",
        trigger = "Exactly three simple items, all with AS aliases after alias normalization.",
        layout = "Put each expression and its alias on a line indented by four spaces.",
        rationale = "It is easier to match each output name to its expression on a separate line.",
        before = "delete from t\nreturning a as x, b as y, c as z;",
        after = "delete from t\nreturning\n    a as x,\n    b as y,\n    c as z;",
    )]
    ThreeAliased,
    #[rule(
        code = "inline-simple-returning-items",
        otherwise,
        output = Mode::Inline,
        description = "Keep other short RETURNING lists inline",
        trigger = "At most three simple items, and not exactly three items that all have aliases.",
        layout = "Keep the items with RETURNING, separated by commas and spaces.",
        rationale = "A short list does not need separate lines.",
        before = "delete from t\nwhere x = 1 and y = 2\nreturning\n    a,\n    b;",
        after = "delete from t\nwhere x = 1 and y = 2\nreturning a, b;",
    )]
    Inline,
}

#[oh_my_lint_macros::clause_rules(applies_to = "UPDATE and DELETE RETURNING aliases")]
pub(crate) enum ReturningEdit {
    #[rule(
        code = "explicit-returning-alias",
        description = "Write AS before an implicit RETURNING alias",
        trigger = "A RETURNING item ends in a recognized implicit alias.",
        layout = "Insert AS before the alias, leaving explicit aliases unchanged.",
        rationale = "AS distinguishes an output name from the expression that precedes it.",
        before = "delete from t returning a b;",
        after = "delete from t returning a as b;"
    )]
    Alias,
}

pub(super) struct Returning<'a> {
    pub(super) clause: Clause<'a>,
    pub(super) elements: Vec<Element>,
    pub(super) strategy: ReturningStrategy,
    /// 新增 AS 的元素序号与渲染偏移；补别名不算列表断行。
    aliases: Vec<(usize, usize)>,
}

impl<'a> Returning<'a> {
    pub(super) fn parse(clause: Clause<'a>, changes: &mut Changes) -> Self {
        let mut elements = splitter::split_elements("select", clause.body);
        let mut aliases = Vec::new();
        let mut tail = clause.body;
        for (index, element) in elements.iter_mut().enumerate() {
            let source_start = changes.enabled().then(|| {
                let start = clause.body.len() - tail.len() + tail.find(element.text.as_str()).expect("split item belongs to the RETURNING body");
                tail = &clause.body[start + element.text.len()..];
                clause.keyword.end + start
            });
            element.text = if let Some(alias) = implicit_alias(&element.text) {
                let prefix = collapse(&element.text[..alias.start]);
                if let Some(start) = source_start {
                    changes.record(alias.shift(start), ReturningEdit::Alias.doc());
                    aliases.push((index, prefix.len() + 1));
                }
                format!("{prefix} as {}", &element.text[alias.start..alias.end])
            } else {
                collapse(&element.text)
            };
        }
        let strategy = ReturningStrategy::select(&elements);
        Self { clause, elements, strategy, aliases }
    }

    pub(super) fn render(self, separator: &str, output: &mut String, changes: &mut Changes) {
        output.push_str("returning");
        if self.elements.is_empty() {
            output.push(' ');
            output.push_str(&collapse(self.clause.body));
            return;
        }
        let mode = self.strategy.mode();
        let mut before = changes.enabled().then(|| self.clause.body.trim_end());
        let mut aliases = self.aliases.into_iter().peekable();
        for (index, element) in self.elements.into_iter().enumerate() {
            let start = output.len();
            if index > 0 {
                output.push(',');
            }
            match mode {
                Mode::Inline => output.push(' '),
                Mode::Break => {
                    output.push_str(separator);
                    output.push_str("    ");
                }
            }
            before = before.and_then(|tail| {
                let tail = tail.strip_prefix(&output[start..])?;
                if let Some((_, alias)) = aliases.next_if(|(item, _)| *item == index) {
                    tail.strip_prefix(&element.text[..alias])?.strip_prefix(&element.text[alias + "as ".len()..])
                } else {
                    tail.strip_prefix(element.text.as_str())
                }
            });
            output.push_str(&element.text);
        }
        if changes.enabled() && before != Some("") {
            changes.record(self.clause.keyword, self.strategy.doc());
        }
    }
}

/// 已有 AS 的别名不参与改写。
fn implicit_alias(text: &str) -> Option<Span> {
    let tokens = lexer::tokens(text);
    let mut significant = tokens.iter().filter(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment));
    let last = significant.next_back()?;
    let previous = significant.next_back()?;
    if !matches!(last.kind, Kind::Word | Kind::QuotedIdent) || (previous.kind == Kind::Word && previous.text.eq_ignore_ascii_case("as")) {
        return None;
    }
    let bare_pair = significant.next().is_none() && matches!(previous.kind, Kind::Word | Kind::QuotedIdent);
    let ends_expression = matches!(previous.kind, Kind::String | Kind::Number) || (previous.kind == Kind::Punct && previous.text == ")");
    if !(bare_pair || ends_expression) || (last.kind == Kind::Word && is_alias_stopword(last.text)) {
        return None;
    }
    Some(Span::new(last.start, last.start + last.text.len()))
}

fn is_alias_stopword(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "null"
            | "true"
            | "false"
            | "end"
            | "when"
            | "then"
            | "else"
            | "and"
            | "or"
            | "not"
            | "is"
            | "in"
            | "between"
            | "like"
            | "ilike"
            | "asc"
            | "desc"
            | "distinct"
            | "all"
            | "any"
            | "some"
            | "case"
            | "exists"
    )
}

pub(super) fn top_words(text: &str) -> Vec<Word> {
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

/// 深度 0 的 join 起点，连同 `left`/`full` 等修饰词。
fn join_starts(text: &str) -> Vec<usize> {
    let tokens = lexer::tokens(text);
    let mut depth = 0i32;
    let mut starts = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Punct if token.text == "(" => {
                depth += 1;
                continue;
            }
            Kind::Punct if token.text == ")" => {
                depth -= 1;
                continue;
            }
            Kind::Word if depth == 0 && token.text.eq_ignore_ascii_case("join") => {
                let mut start = token.start;
                let mut probe = index;
                while probe > 0 {
                    probe -= 1;
                    let previous = &tokens[probe];
                    if previous.kind == Kind::Whitespace {
                        continue;
                    }
                    if previous.kind == Kind::Word && splitter::is_join_modifier(previous.text) {
                        start = previous.start;
                        continue;
                    }
                    break;
                }
                starts.push(start);
            }
            _ => {}
        }
    }
    starts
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

#[cfg(test)]
mod tests {
    use super::*;

    fn render(sql: &str) -> String {
        let output = layout(sql, Dialect::Postgres).expect("layout");
        assert_eq!(layout(&output, Dialect::Postgres), Some(output.clone()));
        output
    }

    #[test]
    fn keeps_single_line_delete() {
        assert_eq!(render("delete from films where kind != 'Musical'"), "delete from films where kind != 'Musical'");
    }

    #[test]
    fn breaks_non_simple_delete_but_keeps_where_inline() {
        assert_eq!(
            render("delete from films f using producers p where f.producer_id = p.id and p.name = 'foo'"),
            "delete from films as f\nusing producers as p\nwhere f.producer_id = p.id and p.name = 'foo'"
        );
    }

    #[test]
    fn breaks_four_where_conditions_with_anchor() {
        let sql = "delete from films f using producers p, actors a where 1 = 1 and f.producer_id = p.id and p.name = 'foo' and f.actor_id = a.id and a.name = 'joe cool'";
        assert_eq!(
            render(sql),
            "delete from films as f\n\
             using producers as p, actors as a\n\
             where (\n\
             \u{20}   1 = 1\n\
             \u{20}   and f.producer_id = p.id\n\
             \u{20}   and p.name = 'foo'\n\
             \u{20}   and f.actor_id = a.id\n\
             \u{20}   and a.name = 'joe cool'\n\
             )"
        );
    }

    #[test]
    fn or_conditions_use_zero_anchor() {
        let sql = "delete from t where a = 1 or b = 2 or c = 3 or d = 4";
        assert_eq!(render(sql), "delete from t\nwhere (\n    1 = 0\n    or a = 1\n    or b = 2\n    or c = 3\n    or d = 4\n)");
    }

    #[test]
    fn puts_using_join_on_its_own_line() {
        assert_eq!(
            render("delete from foo using baz left join bar on baz.bar_id = bar.id where foo.id = bar.foo_id and baz.id = 'c'"),
            "delete from foo\n\
             using baz\n\
             left join bar on baz.bar_id = bar.id\n\
             where foo.id = bar.foo_id and baz.id = 'c'"
        );
    }

    #[test]
    fn returning_alias_gets_as() {
        assert_eq!(
            render("delete from tasks where status = 'DONE' returning actor_id a_id"),
            "delete from tasks where status = 'DONE' returning actor_id as a_id"
        );
    }

    #[test]
    fn breaks_three_aliased_returning_items() {
        assert_eq!(
            render("delete from tasks where status = 'DONE' returning actor_id a_id, producer_id p_id, x y"),
            "delete from tasks\n\
             where status = 'DONE'\n\
             returning\n\
             \u{20}   actor_id as a_id,\n\
             \u{20}   producer_id as p_id,\n\
             \u{20}   x as y"
        );
    }

    #[test]
    fn inlines_simple_cte() {
        assert_eq!(render("with test as (select foo from bar) delete from films"), "with test as (select foo from bar) delete from films");
    }

    #[test]
    fn splits_with_from_complex_cte() {
        let sql = "with recursive t(n) as (values (1) union all select n + 1 from t where n < 100) delete from films";
        assert_eq!(
            render(sql),
            "with\n\
             recursive t (n) as (\n\
             \u{20}   values (1)\n\
             \u{20}   union all\n\
             \u{20}   select n + 1 from t where n < 100\n\
             )\n\
             delete from films"
        );
    }

    #[test]
    fn splits_with_from_non_simple_delete() {
        assert_eq!(
            render("with test as (select foo from bar) delete from films where a = 1 and b = 2"),
            "with test as (select foo from bar)\ndelete from films\nwhere a = 1 and b = 2"
        );
    }

    #[test]
    fn breaks_insert_select_where_before_on_conflict() {
        assert_eq!(
            render("insert into t (a, b) select a, b from s where 1 = 1 and a = 1 and b = 2 and c = 3 and d = 4 on conflict (a) do nothing"),
            "insert into t (a, b)\n\
             select a, b\n\
             from s\n\
             where (\n\
             \u{20}   1 = 1\n\
             \u{20}   and a = 1\n\
             \u{20}   and b = 2\n\
             \u{20}   and c = 3\n\
             \u{20}   and d = 4\n\
             )\n\
             on conflict (a) do nothing"
        );
    }

    #[test]
    fn formats_insert_select_query() {
        assert_eq!(
            render("insert into t (a, b, c, d) select a, b, c, d from s"),
            "insert into t (a, b, c, d)\n\
             select\n\
             \u{20}   a,\n\
             \u{20}   b,\n\
             \u{20}   c,\n\
             \u{20}   d\n\
             from s"
        );
    }

    #[test]
    fn splits_explain_header_and_formats_query() {
        assert_eq!(
            render("explain (analyze true, format json) select a, b, c, d from t"),
            "explain (analyze true, format json)\n\
             select\n\
             \u{20}   a,\n\
             \u{20}   b,\n\
             \u{20}   c,\n\
             \u{20}   d\n\
             from t"
        );
    }

    #[test]
    fn normalizes_boolean_option_values() {
        assert_eq!(
            render("explain (analyze on, verbose off, costs 1, generic_plan 0, format xml) select 1"),
            "explain (analyze true, verbose false, costs true, generic_plan false, format xml)\nselect 1"
        );
    }

    #[test]
    fn keeps_bare_options_and_enums() {
        assert_eq!(render("explain (analyze, serialize binary, memory) select 1"), "explain (analyze, serialize binary, memory)\nselect 1");
    }

    #[test]
    fn explains_delete_with_delete_layout() {
        assert_eq!(
            render("explain (analyze true) delete from t where a = 1 and b = 2"),
            "explain (analyze true)\ndelete from t\nwhere a = 1 and b = 2"
        );
    }

    #[test]
    fn explains_with_delete() {
        assert_eq!(
            render("explain with test as (select foo from bar) delete from films"),
            "explain\nwith test as (select foo from bar) delete from films"
        );
    }

    #[test]
    fn formats_with_query_after_explain() {
        assert_eq!(
            render("explain (analyze true) with x as (select a from t) select a from x"),
            "explain (analyze true)\n\
             with x as (select a from t)\n\
             select a\n\
             from x"
        );
    }

    #[test]
    fn keeps_a_simple_update_on_one_line() {
        assert_eq!(render("update t set a = 1 where b = 2"), "update t set a = 1 where b = 2");
    }

    #[test]
    fn breaks_non_simple_derived_table_in_update_from() {
        let sql = "update ontology_meta om set data_mapping = latest_mapping.mappings, updated_at = current_timestamp from (select distinct on (ontology_meta_id) as ontology_meta_id, mappings from data_source_mapping where mappings is not null order by ontology_meta_id, created_at desc nulls last, id desc) latest_mapping where om.id = latest_mapping.ontology_meta_id and om.data_mapping is null";
        assert_eq!(
            render(sql),
            "update ontology_meta om\n\
             set data_mapping = latest_mapping.mappings, updated_at = current_timestamp\n\
             from (\n\
             \u{20}   select distinct on (ontology_meta_id) as ontology_meta_id, mappings\n\
             \u{20}   from data_source_mapping\n\
             \u{20}   where mappings is not null\n\
             \u{20}   order by ontology_meta_id, created_at desc nulls last, id desc\n\
             ) as latest_mapping\n\
             where om.id = latest_mapping.ontology_meta_id and om.data_mapping is null"
        );
    }

    #[test]
    fn treats_distinct_from_as_expression_not_from_clause() {
        assert_eq!(
            render("update sys_menu set menu_name = 'x', update_time = now() where deleted = 0 and menu_name is distinct from 'x'"),
            "update sys_menu\n\
             set menu_name = 'x', update_time = now()\n\
             where deleted = 0 and (menu_name is distinct from 'x')"
        );
    }

    #[test]
    fn breaks_update_clauses_but_keeps_three_where_conditions_inline() {
        assert_eq!(
            render("update sys_permission set resource_path = '/x' where permission_code = 'p' and deleted = 0 and resource_path = '/y'"),
            "update sys_permission\n\
             set resource_path = '/x'\n\
             where permission_code = 'p' and deleted = 0 and resource_path = '/y'"
        );
    }

    #[test]
    fn breaks_four_update_assignments() {
        assert_eq!(
            render("update t set a = 1, b = 2, c = 3, d = 4 where id = 1"),
            "update t\n\
             set\n\
             \u{20}   a = 1,\n\
             \u{20}   b = 2,\n\
             \u{20}   c = 3,\n\
             \u{20}   d = 4\n\
             where id = 1"
        );
    }

    #[test]
    fn aligns_broken_update_set_at_equals() {
        assert_eq!(
            render("update t set a = 1, long_name = 2, c = 3, d = 4 where id = 1"),
            "update t\n\
             set\n\
             \u{20}   a         = 1,\n\
             \u{20}   long_name = 2,\n\
             \u{20}   c         = 3,\n\
             \u{20}   d         = 4\n\
             where id = 1"
        );
    }

    #[test]
    fn formats_with_update_and_cte() {
        assert_eq!(
            render("with ranked as (select id from t where status = 'RUNNING') update t set status = 'FAILED' where id in (select id from ranked)"),
            "with ranked as (select id from t where status = 'RUNNING')\n\
             update t\n\
             set status = 'FAILED'\n\
             where id in (select id from ranked)"
        );
    }
}
