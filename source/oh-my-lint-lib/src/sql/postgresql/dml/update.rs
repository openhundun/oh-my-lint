//! `UPDATE`：`set` 按 select 元素规则，其他子句超过 1 个元素即整句分行。

use std::fmt::Write as _;

use super::{Clause, DmlHeaderEdit, Returning, Sources, Word, collapse, format_cte_prefix, leading_gap, render_where, separator, top_words};
use crate::span::Span;
use crate::sql::decision;
use crate::sql::parse::{self, Dialect};
use crate::sql::postgresql::dql::{Mode, r#where};
use crate::sql::rules::{Changes, TokenMap};
use crate::sql::splitter::{self, Element};

#[oh_my_lint_macros::clause_rules(input(shape: &UpdateShape), output = Mode, applies_to = "UPDATE clause boundaries")]
#[derive(Clone, Copy)]
pub(crate) enum UpdateStatementStrategy {
    #[rule(
        code = "inline-simple-update",
        when = !shape.has_cte && shape.set_inline && shape.from_single && shape.where_single && shape.returning_inline,
        output = Mode::Inline,
        description = "Join the main clauses of a simple UPDATE on one line",
        trigger = "No CTEs; an inline SET list; at most one source without a top-level join; at most one condition; and an inline RETURNING list, if present.",
        layout = "Separate clause keywords from the preceding clause with one space. Format individual clause bodies independently.",
        rationale = "Simple updates can be read without a line break between each clause.",
        before = "update t\nset a = 1\nwhere id = 2;",
        after = "update t set a = 1 where id = 2;",
    )]
    Simple,
    #[rule(
        code = "break-update-clauses",
        otherwise,
        output = Mode::Break,
        description = "Put the main clauses of a non-simple UPDATE on separate lines",
        trigger = "The statement has CTEs, an expanded assignment or RETURNING list, multiple sources or an explicit join, or multiple WHERE conditions.",
        layout = "Start SET, FROM, WHERE, and RETURNING on separate unindented lines. Format their bodies independently.",
        rationale = "Clause boundaries distinguish the assignments, sources, conditions, and result list.",
        before = "update t set a = 1 where id = 2 and flag = true;",
        after = "update t\nset a = 1\nwhere id = 2 and flag = true;",
    )]
    Expanded,
}

struct UpdateShape {
    has_cte: bool,
    set_inline: bool,
    from_single: bool,
    where_single: bool,
    returning_inline: bool,
}

#[oh_my_lint_macros::clause_rules(input(elements: &[Element]), output = Mode, applies_to = "UPDATE SET assignments")]
#[derive(Clone, Copy)]
pub(crate) enum UpdateSetStrategy {
    #[rule(
        code = "break-many-update-assignments",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Put four or more UPDATE assignments on separate lines",
        trigger = "At least four top-level assignments, regardless of expression complexity.",
        layout = "Indent each assignment by four spaces on its own line. Align the equals signs when every item has a top-level equals sign.",
        rationale = "Separate rows make the assigned column names and values easier to scan.",
        before = "update t\nset a = 1, longer = 2, b = 3, c = 4;",
        after = "update t\nset\n    a      = 1,\n    longer = 2,\n    b      = 3,\n    c      = 4;",
    )]
    Many,
    #[rule(
        code = "break-complex-update-assignments",
        when = elements.iter().any(|element| decision::is_complex(&element.text, "select")),
        output = Mode::Break,
        description = "Expand a short UPDATE assignment list containing a complex expression",
        trigger = "One to three assignments with a complex item such as a subquery or CASE expression.",
        layout = "Indent each assignment by four spaces on its own line and align the equals signs when possible.",
        rationale = "A complex assignment is easier to distinguish from the next assignment on a line of its own.",
        before = "update t\nset a = (select 1);",
        after = "update t\nset\n    a = (select 1);",
    )]
    Complex,
    #[rule(
        code = "inline-simple-update-assignments",
        otherwise,
        output = Mode::Inline,
        description = "Keep a short list of simple UPDATE assignments inline",
        trigger = "At most three top-level assignments, with no complex expressions.",
        layout = "Keep the assignments with SET, separated by commas and spaces.",
        rationale = "Short, simple assignment lists are readable on a single line.",
        before = "update t\nset\n    a = 1,\n    b = 2\nwhere a = 3 and b = 4;",
        after = "update t\nset a = 1, b = 2\nwhere a = 3 and b = 4;",
    )]
    Inline,
}

/// `UPDATE`：`set` 按 select 元素规则，其他子句超过 1 个元素即整句分行。
pub(super) fn layout_update(text: &str, source: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    let words = top_words(text);
    let update = words.iter().position(|word| word.text == "update")?;
    let set = words.iter().enumerate().skip(update + 1).find(|(_, word)| word.text == "set").map(|(index, _)| index)?;
    let from = words
        .iter()
        .enumerate()
        .skip(set + 1)
        .find(|(index, word)| word.text == "from" && !is_distinct_from(&words, *index))
        .map(|(index, _)| index);
    let after_from = from.map_or(set + 1, |index| index + 1);
    let where_clause = words.iter().enumerate().skip(after_from).find(|(_, word)| word.text == "where").map(|(index, _)| index);
    let after_where = where_clause.map_or(after_from, |index| index + 1);
    let returning = words.iter().enumerate().skip(after_where).find(|(_, word)| word.text == "returning").map(|(index, _)| index);

    let set_end = [from, where_clause, returning].into_iter().flatten().map(|index| words[index].start).min().unwrap_or(text.len());
    let clause = |index: usize, end: usize| Clause { keyword: words[index].span(), body: &text[words[index].end..end] };
    let set = clause(set, set_end);
    let from = from.map(|index| {
        let end = [where_clause, returning].into_iter().flatten().map(|next| words[next].start).min().unwrap_or(text.len());
        Sources::parse(clause(index, end))
    });
    let condition = where_clause.map(|index| {
        let end = returning.map_or(text.len(), |next| words[next].start);
        let clause = clause(index, end);
        (clause, r#where::parse(clause.body))
    });
    let returning = returning.map(|index| Returning::parse(clause(index, text.len()), changes));

    let update = &words[update];
    let has_cte = update.start > 0;
    let set_elements = splitter::split_elements("select", set.body);
    let set_strategy = UpdateSetStrategy::select(&set_elements);
    let shape = UpdateShape {
        has_cte,
        set_inline: set_strategy.mode() == Mode::Inline,
        from_single: from.as_ref().is_none_or(Sources::is_single),
        where_single: condition.as_ref().is_none_or(|(_, body)| body.elements.len() <= 1),
        returning_inline: returning.as_ref().is_none_or(|list| list.strategy.mode() == Mode::Inline),
    };
    let strategy = UpdateStatementStrategy::select(&shape);
    let gap = separator(strategy.mode());
    if changes.enabled()
        && [
            Some(set.keyword.start),
            from.as_ref().map(|sources| sources.clause.keyword.start),
            condition.as_ref().map(|(clause, _)| clause.keyword.start),
            returning.as_ref().map(|items| items.clause.keyword.start),
        ]
        .into_iter()
        .flatten()
        .any(|start| leading_gap(text, start) != gap)
    {
        changes.record(update.span(), strategy.doc());
    }

    let mut output = if has_cte {
        let mut cte = format_cte_prefix(&text[..update.start], update.span(), dialect, changes)?;
        cte.push('\n');
        cte
    } else {
        String::with_capacity(text.len())
    };
    let header = &text[update.start..set.keyword.start];
    let rendered = collapse(header);
    if changes.enabled() && header.trim_end() != rendered {
        changes.record(update.span(), DmlHeaderEdit::InlineTarget.doc());
    }
    output.push_str(&rendered);
    output.push_str(gap);
    output.push_str("set");
    let start = output.len();
    render_assignments(&set_elements, set_strategy.mode(), &mut output);
    let rendered = &output[start..];
    if changes.enabled() && set.body.trim_end() != rendered && (set_strategy.mode() != Mode::Break || !original_alignment_matches(set, rendered, text, source)) {
        changes.record(set.keyword, set_strategy.doc());
    }
    if let Some(from) = from {
        output.push_str(gap);
        from.render("from", &mut output, changes);
    }
    if let Some((clause, condition)) = condition {
        output.push_str(gap);
        render_where(clause, condition, &mut output, changes);
    }
    if let Some(returning) = returning {
        output.push_str(gap);
        returning.render(gap, &mut output, changes);
    }
    parse::parse(&output, dialect).ok()?;
    Some(output)
}

/// `is [not] distinct from` 里的 `from` 不是 FROM 子句。
fn is_distinct_from(words: &[Word], index: usize) -> bool {
    index > 0 && words[index - 1].text == "distinct"
}

/// `set` 赋值：≤3 个简单表达式同行，否则 `set` 独占一行、每项一行，并按 `=` 对齐。
fn render_assignments(elements: &[Element], mode: Mode, output: &mut String) {
    if elements.is_empty() {
        return;
    }
    if mode == Mode::Inline {
        output.push(' ');
        for (index, element) in elements.iter().enumerate() {
            if index > 0 {
                output.push_str(", ");
            }
            output.push_str(&collapse(&element.text));
        }
        return;
    }
    let mut assignments = Vec::with_capacity(elements.len());
    for element in elements {
        let Some((left, right)) = split_assignment(&element.text) else {
            for (index, element) in elements.iter().enumerate() {
                let comma = if index + 1 < elements.len() { "," } else { "" };
                write!(output, "\n    {}{comma}", collapse(&element.text)).expect("writing to String cannot fail");
            }
            return;
        };
        assignments.push((collapse(left), collapse(right)));
    }
    let width = assignments.iter().map(|(left, _)| left.chars().count()).max().unwrap_or(0);
    for (index, (left, right)) in assignments.iter().enumerate() {
        let comma = if index + 1 < assignments.len() { "," } else { "" };
        write!(output, "\n    {left:<width$} = {right}{comma}").expect("writing to String cannot fail");
    }
}

/// token 规范化去掉的对齐空格，用原始等号前的间隔核对。
fn original_alignment_matches(set: Clause<'_>, rendered: &str, normalized: &str, source: &str) -> bool {
    let mut input = set.body.trim_end();
    let mut output = rendered;
    let mut original = None;
    while let Some(first_diff) = input.bytes().zip(output.bytes()).position(|(before, after)| before != after) {
        let before_suffix = &input.as_bytes()[first_diff..];
        let after_suffix = &output.as_bytes()[first_diff..];
        let after_spaces = after_suffix.iter().take_while(|&&byte| byte == b' ').count();
        if !before_suffix.starts_with(b"=") || after_spaces == 0 || after_suffix.get(after_spaces) != Some(&b'=') {
            return false;
        }
        let offset = set.keyword.end + set.body.trim_end().len() - input.len() + first_diff;
        let gap = leading_gap(normalized, offset);
        let map = original.get_or_insert_with(|| TokenMap::new(normalized, source));
        let Some(mapped) = map.gap(Span::new(offset - gap.len(), offset)) else {
            return false;
        };
        let Some(start) = first_diff.checked_sub(gap.len()) else {
            return false;
        };
        let padded = &output.as_bytes()[start..first_diff + after_spaces];
        if &source.as_bytes()[mapped.start..mapped.end] != padded {
            return false;
        }
        input = &input[first_diff + 1..];
        output = &output[first_diff + after_spaces + 1..];
    }
    input == output
}

/// 在深度 0 的 `=` 处切分赋值。
fn split_assignment(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    for token in crate::sql::lexer::tokens(text) {
        match token.kind {
            crate::sql::lexer::Kind::Punct if token.text == "(" => depth += 1,
            crate::sql::lexer::Kind::Punct if token.text == ")" => depth -= 1,
            crate::sql::lexer::Kind::Punct if token.text == "=" && depth == 0 => {
                let left = text[..token.start].trim();
                let right = text[token.start + token.text.len()..].trim();
                return (!left.is_empty() && !right.is_empty()).then_some((left, right));
            }
            _ => {}
        }
    }
    None
}
