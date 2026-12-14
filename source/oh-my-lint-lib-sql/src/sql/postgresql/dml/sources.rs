//! `UPDATE ... FROM` 与 `DELETE ... USING` 的源列表。

use crate::sql::decision;
use crate::sql::lexer::{self, Kind};
use crate::sql::rules::{Changes, TokenMap};
use crate::sql::splitter::{self, Element};
use oh_my_lint_lib_core::span::Span;

use super::Clause;
use super::collapse;
use super::leading_gap;

#[derive(Clone, Copy)]
pub(crate) enum SourceMode {
    JoinLines,
    DerivedTable,
    Inline,
}

#[oh_my_lint_macro::clause_rules(input(source: SourceShape), output = SourceMode, applies_to = "UPDATE FROM and DELETE USING sources")]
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

impl SourceStrategy {
    /// Check whether a later VALUES pass restored the source's original layout.
    pub(crate) fn inline_source_is_unchanged(original: &str, rendered: &str, anchor: Span, map: &TokenMap<'_>) -> bool {
        let Some(mapped) = map.span(anchor) else {
            return false;
        };
        Self::source_body(&original[anchor.end..]) == Self::source_body(&rendered[mapped.end..])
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
}

pub(super) struct Sources<'a> {
    pub(super) clause: Clause<'a>,
    joins: Vec<usize>,
    elements: Vec<Element>,
}

impl<'a> Sources<'a> {
    pub(super) fn parse(clause: Clause<'a>) -> Self {
        let joins = Self::join_starts(clause.body);
        let elements = if joins.is_empty() { splitter::split_elements("from", clause.body) } else { Vec::new() };
        Self { clause, joins, elements }
    }

    pub(super) fn is_single(&self) -> bool {
        self.joins.is_empty() && self.elements.len() <= 1
    }

    pub(super) fn render(self, keyword: &str, output: &mut String, changes: &mut Changes) {
        let Self { clause, joins, elements } = self;
        let derived = match elements.as_slice() {
            [element] => Self::render_derived_source(clause, &element.text, changes),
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
        let nested = crate::sql::postgresql::dql::subquery::SubqueryStrategy::format_nested_traced(inner, 0, lexer::current_dialect(), &mut local)?;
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
}
