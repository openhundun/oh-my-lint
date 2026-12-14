//! `DELETE`：`with`、`delete from`、`using`、`where`、`returning` 的子句版式。

use sqlparser::ast::{Delete, FromTable};

use super::cte::format_cte_prefix;
use super::header::DmlHeaderEdit;
use super::returning::Returning;
use super::sources::Sources;
use super::{Clause, Word, collapse, leading_gap, render_where, separator};
use crate::sql::decision;
use crate::sql::lexer::{self, Kind};
use crate::sql::postgresql::dql::{Mode, r#where};
use crate::sql::rules::Changes;
use crate::sql::splitter;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(input(simple: bool), output = Mode, applies_to = "DELETE clause boundaries")]
#[derive(Clone, Copy)]
pub(crate) enum DeleteStatementStrategy {
    #[rule(
        code = "inline-simple-delete",
        when = simple,
        output = Mode::Inline,
        description = "Join the clauses of a simple DELETE on one line",
        trigger = "At most one target and one USING source, no top-level join, at most one WHERE condition, a simple RETURNING list, and only simple CTE bodies if the WITH prefix is kept inline.",
        layout = "Separate each clause from the preceding clause with one space. Format the clause bodies independently.",
        rationale = "Simple deletes can be read without a line break between each clause.",
        before = "delete from t\nwhere id = 2;",
        after = "delete from t where id = 2;",
    )]
    Simple,
    #[rule(
        code = "break-delete-clauses",
        otherwise,
        output = Mode::Break,
        description = "Put the main clauses of a non-simple DELETE on separate lines",
        trigger = "The main statement has multiple targets or sources, a top-level join, multiple conditions, or a RETURNING list that requires separate lines under the projection rules.",
        layout = "Start USING, WHERE, and RETURNING on separate unindented lines. Format individual clause bodies independently.",
        rationale = "Separate clause boundaries distinguish the tables, conditions, and result list.",
        before = "delete from t where id = 2 and flag = true;",
        after = "delete from t\nwhere id = 2 and flag = true;",
    )]
    Expanded,
}

/// `DELETE` 的顶层子句，顺序固定。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeletePart {
    With,
    DeleteFrom,
    Using,
    Where,
    Returning,
}

/// 一个子句的字节区间：关键字起点、正文起点、正文终点（下一个子句起点）。
#[derive(Clone, Copy, Debug)]
struct Part {
    kind: DeletePart,
    keyword: usize,
    body: usize,
    end: usize,
}

impl Part {
    fn clause(self, text: &str, len: usize) -> Clause<'_> {
        Clause { keyword: Span::new(self.keyword, self.keyword + len), body: &text[self.body..self.end] }
    }
}

impl DeleteStatementStrategy {
    pub(super) fn layout(text: &str, delete: &Delete, changes: &mut Changes) -> Option<String> {
        if !Self::delete_supported(delete) {
            return None;
        }
        let parts = Self::delete_parts(text)?;
        let part = |kind| parts.iter().find(|part| part.kind == kind).copied();
        let with = part(DeletePart::With).map(|part| part.clause(text, "with".len()));
        let target_part = part(DeletePart::DeleteFrom)?;
        let target = target_part.clause(text, "delete".len());
        let using = part(DeletePart::Using).map(|part| Sources::parse(part.clause(text, "using".len())));
        let condition = part(DeletePart::Where).map(|part| {
            let clause = part.clause(text, "where".len());
            (clause, r#where::parse(clause.body))
        });
        let returning = part(DeletePart::Returning).map(|part| Returning::parse(part.clause(text, "returning".len()), changes));
        let simple = splitter::split_elements("from", target.body).len() <= 1
            && !decision::has_join(target.body)
            && using.as_ref().is_none_or(Sources::is_single)
            && condition.as_ref().is_none_or(|(_, body)| body.elements.len() <= 1)
            && returning.as_ref().is_none_or(|list| list.elements.len() <= 3 && !decision::needs_break("select", &list.elements));
        let strategy = DeleteStatementStrategy::select(simple);
        let gap = separator(strategy.mode());
        let mut output = String::with_capacity(text.len());
        let mut inline_cte = false;
        if let Some(with) = with {
            if !Self::cte_bodies_simple(with.body) || !simple {
                output = format_cte_prefix(&text[..target.keyword.start], target.keyword, lexer::current_dialect(), changes)?;
                output.push('\n');
            } else {
                output.push_str("with ");
                output.push_str(&collapse(with.body));
                if changes.enabled() && text[with.keyword.start..target.keyword.start].trim_end() != output.as_str() {
                    changes.record(with.keyword, DmlHeaderEdit::InlineDeleteCte.doc());
                }
                output.push_str(gap);
                inline_cte = true;
            }
        }
        if changes.enabled()
            && [
                inline_cte.then_some(target.keyword.start),
                using.as_ref().map(|sources| sources.clause.keyword.start),
                condition.as_ref().map(|(clause, _)| clause.keyword.start),
                returning.as_ref().map(|items| items.clause.keyword.start),
            ]
            .into_iter()
            .flatten()
            .any(|start| leading_gap(text, start) != gap)
        {
            changes.record(target.keyword, strategy.doc());
        }
        let start = output.len();
        output.push_str("delete from ");
        output.push_str(&collapse(target.body));
        if changes.enabled() && text[target.keyword.start..target_part.end].trim_end() != &output[start..] {
            changes.record(target.keyword, DmlHeaderEdit::InlineTarget.doc());
        }
        if let Some(using) = using {
            output.push_str(gap);
            using.render("using", &mut output, changes);
        }
        if let Some((clause, condition)) = condition {
            output.push_str(gap);
            render_where(clause, condition, &mut output, changes);
        }
        if let Some(returning) = returning {
            output.push_str(gap);
            returning.render(gap, &mut output, changes);
        }
        Some(output)
    }

    /// 只渲染 M1 列出的形态；其他方言扩展（多表、order by、limit 等）交给上层跳过。
    fn delete_supported(delete: &Delete) -> bool {
        if !delete.tables.is_empty()
            || !delete.optimizer_hints.is_empty()
            || delete.on_cluster.is_some()
            || delete.output.is_some()
            || !delete.order_by.is_empty()
            || delete.limit.is_some()
            || delete.settings.is_some()
        {
            return false;
        }
        let FromTable::WithFromKeyword(from) = &delete.from else {
            return false;
        };
        !from.is_empty() && from.iter().all(|table| table.joins.is_empty())
    }

    /// 切出 `with`、`delete from`、`using`、`where`、`returning`。
    fn delete_parts(text: &str) -> Option<Vec<Part>> {
        let words = Word::top_level(text);
        let delete_index = words.iter().position(|word| word.text == "delete")?;
        let from_word = words.get(delete_index + 1)?;
        if from_word.text != "from" {
            return None;
        }
        let using_index = words.iter().enumerate().skip(delete_index + 2).find(|(_, word)| word.text == "using").map(|(index, _)| index);
        let after_using = using_index.map_or(delete_index + 2, |index| index + 1);
        let where_index = words.iter().enumerate().skip(after_using).find(|(_, word)| word.text == "where").map(|(index, _)| index);
        let after_where = where_index.map_or(after_using, |index| index + 1);
        let returning_index = words.iter().enumerate().skip(after_where).find(|(_, word)| word.text == "returning").map(|(index, _)| index);

        let mut parts: Vec<Part> = Vec::new();
        if words.first().is_some_and(|word| word.start == 0 && word.text == "with") {
            parts.push(Part { kind: DeletePart::With, keyword: 0, body: words[0].end, end: 0 });
        }
        parts.push(Part { kind: DeletePart::DeleteFrom, keyword: words[delete_index].start, body: from_word.end, end: 0 });
        for (index, kind) in [(using_index, DeletePart::Using), (where_index, DeletePart::Where), (returning_index, DeletePart::Returning)] {
            if let Some(index) = index {
                parts.push(Part { kind, keyword: words[index].start, body: words[index].end, end: 0 });
            }
        }
        for index in 0..parts.len() {
            parts[index].end = parts.get(index + 1).map_or(text.len(), |next| next.keyword);
        }
        Some(parts)
    }

    /// CTE 正文是否都简单；`as materialized` 等未支持的写法返回 `false`。
    fn cte_bodies_simple(body: &str) -> bool {
        let tokens = lexer::tokens(body);
        let mut depth = 0i32;
        let mut bodies = 0usize;
        let mut index = 0usize;
        while index < tokens.len() {
            let token = &tokens[index];
            match token.kind {
                Kind::Punct if token.text == "(" => {
                    depth += 1;
                }
                Kind::Punct if token.text == ")" => {
                    depth -= 1;
                }
                Kind::Word if depth == 0 && token.text.eq_ignore_ascii_case("as") => {
                    let open = (index + 1..tokens.len()).find(|probe| tokens[*probe].kind != Kind::Whitespace);
                    let Some(open) = open else {
                        return false;
                    };
                    if tokens[open].kind != Kind::Punct || tokens[open].text != "(" {
                        return false;
                    }
                    let Some(close) = Self::matching_close(&tokens, open) else {
                        return false;
                    };
                    let inner = &body[tokens[open].start + 1..tokens[close].start];
                    if !decision::is_simple(inner) {
                        return false;
                    }
                    bodies += 1;
                    index = close;
                }
                _ => {}
            }
            index += 1;
        }
        bodies > 0
    }

    fn matching_close(tokens: &[lexer::Token<'_>], open: usize) -> Option<usize> {
        let mut depth = 0i32;
        for (index, token) in tokens.iter().enumerate().skip(open) {
            if token.kind != Kind::Punct {
                continue;
            }
            match token.text {
                "(" => depth += 1,
                ")" => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::render;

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
}
