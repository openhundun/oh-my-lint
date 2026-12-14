//! `UPDATE` / `DELETE` 的 `RETURNING` 列表与别名。

use crate::sql::decision;
use crate::sql::lexer::{self, Kind};
use crate::sql::postgresql::dql::Mode;
use crate::sql::rules::Changes;
use crate::sql::splitter::{self, Element};
use oh_my_lint_lib_core::span::Span;

use super::Clause;
use super::collapse;

#[oh_my_lint_macro::clause_rules(input(elements: &[Element]), output = Mode, applies_to = "UPDATE and DELETE RETURNING lists")]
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

#[oh_my_lint_macro::clause_rules(applies_to = "UPDATE and DELETE RETURNING aliases")]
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
            element.text = if let Some(alias) = Self::implicit_alias(&element.text) {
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
        if !(bare_pair || ends_expression) || (last.kind == Kind::Word && Self::is_alias_stopword(last.text)) {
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
}

#[cfg(test)]
mod tests {
    use super::super::render;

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
}
