//! Layout for VALUES row constructors and derived-table alias lists.

use std::collections::{BTreeMap, HashSet};
use std::ops::Bound::{Excluded, Included};
use std::ops::ControlFlow;

use sqlparser::ast::{Query, SetExpr, Spanned as _, Statement, TableFactor, Values, Visit, Visitor};
use sqlparser::tokenizer::Span as AstSpan;

use crate::model::RuleDoc;
use crate::span::Span;
use crate::sql::lexer::{self, Kind, Token};
use crate::sql::parse::{Dialect, classify_one};
use crate::sql::rules::{Changes, TokenMap};
use crate::sql::splitter;
use crate::sql::token::TokenRule;
use unicode_width::UnicodeWidthStr;

enum ValuesInput {
    Insert { rows: usize },
    Derived { rows: usize },
    NestedInsertTuple,
}

/// Where a VALUES clause sits in the statement structure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ValuesContext {
    Insert { rows: usize },
    Derived { rows: usize },
    Cte { rows: usize },
    Ctas { rows: usize },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ValuesLayout {
    NestedInline,
    InsertInline,
    InsertAligned,
    DerivedBlock,
    DerivedAligned,
}

#[oh_my_lint_macros::clause_rules(
    input(input: ValuesInput),
    output = ValuesLayout,
    applies_to = "INSERT VALUES sources and parenthesized VALUES queries"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ValuesStrategy {
    #[rule(
        code = "inline-nested-insert-values",
        when = matches!(input, ValuesInput::NestedInsertTuple),
        output = ValuesLayout::NestedInline,
        description = "Keep nested VALUES inline in INSERT tuples",
        trigger = "A parenthesized VALUES query appears inside an INSERT VALUES tuple.",
        layout = "Keep the nested VALUES and its tuples inline, flush with the enclosing parentheses.",
        rationale = "The surrounding INSERT tuple stays on one line.",
        before = "insert into accounts (id) values ((select id from ( values (1) ) seed (id)));",
        after = "insert into accounts (id) values ((select id from (values (1)) as seed (id)));"
    )]
    NestedInsertTuple,
    #[rule(
        code = "inline-single-insert-values",
        when = matches!(input, ValuesInput::Insert { rows: 1 }),
        output = ValuesLayout::InsertInline,
        description = "Keep a single INSERT VALUES tuple inline",
        trigger = "An INSERT VALUES source has one tuple.",
        layout = "Keep VALUES and the tuple on the INSERT header line.",
        rationale = "A single tuple does not need a separate row block.",
        before = "insert into accounts (id)\nvalues\n(1);",
        after = "insert into accounts (id) values (1);",
    )]
    SingleInsertRow,
    #[rule(
        code = "align-multi-row-insert-values",
        when = matches!(input, ValuesInput::Insert { .. }),
        output = ValuesLayout::InsertAligned,
        description = "Align multiple INSERT VALUES rows",
        trigger = "An INSERT VALUES source has two or more tuples.",
        layout = "Start VALUES on its own line and put one tuple per line at the same indentation, padding cells by display width.",
        rationale = "Vertically aligned columns make the inserted rows easy to compare.",
        before = "insert into accounts (id, balance) values (1, 10), (20, 5);",
        after = "insert into accounts (id, balance)\nvalues\n(1,  10),\n(20, 5 );",
    )]
    MultipleInsertRows,
    #[rule(
        code = "break-single-derived-values",
        when = matches!(input, ValuesInput::Derived { rows: 1 }),
        output = ValuesLayout::DerivedBlock,
        description = "Break a derived table with one VALUES tuple",
        trigger = "A parenthesized VALUES query contains one tuple and is not inside an INSERT VALUES tuple.",
        layout = "Indent VALUES and its tuple together by four spaces between the enclosing parentheses.",
        rationale = "The block separates the derived source from the enclosing query without splitting the row.",
        before = "select *\nfrom (values (1)) seed (id);",
        after = "select *\nfrom (\n    values (1)\n) as seed (id);"
    )]
    SingleDerivedRow,
    #[rule(
        code = "align-multi-row-derived-values",
        otherwise,
        output = ValuesLayout::DerivedAligned,
        description = "Align multiple derived VALUES rows",
        trigger = "A parenthesized VALUES query contains two or more tuples and is not inside an INSERT VALUES tuple.",
        layout = "Place VALUES and each aligned tuple on its own line inside the parentheses. Align the closing parenthesis with the opening line.",
        rationale = "The indented block identifies the derived source while the aligned columns make rows easy to compare.",
        before = "select *\nfrom (values (1, 10), (20, 5)) seed (id, balance);",
        after = "select *\nfrom (\n    values\n    (1,  10),\n    (20, 5 )\n) as seed (id, balance);"
    )]
    MultipleDerivedRows,
}

#[oh_my_lint_macros::clause_rules(applies_to = "INSERT VALUES headers")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ValuesRule {
    #[rule(
        code = "inline-insert-values-header",
        description = "Keep the INSERT VALUES header on one line",
        trigger = "The target table or column list of an INSERT VALUES statement is split across lines or spaced irregularly.",
        layout = "Keep the target table and its column list on the INSERT line.",
        rationale = "The target and its columns describe the same destination.",
        before = "insert into\n    accounts (id, balance) values (1, 10);",
        after = "insert into accounts (id, balance) values (1, 10);"
    )]
    InsertHeader,
}

#[derive(Clone, Copy)]
struct EditOwner {
    anchor: Span,
    doc: &'static RuleDoc,
}

#[derive(Clone, Copy)]
struct Claim {
    span: Span,
    owner: EditOwner,
}

struct Edit {
    span: Span,
    replacement: String,
    owner: Option<EditOwner>,
}

impl Edit {
    fn new(start: usize, end: usize, replacement: String, owner: Option<EditOwner>) -> Self {
        Self { span: Span { start, end }, replacement, owner }
    }
}

#[cfg(test)]
pub(crate) fn format(text: &str, dialect: Dialect) -> String {
    format_traced(text, dialect, &mut Changes::new(false))
}

#[cfg(test)]
pub(crate) fn format_traced(text: &str, dialect: Dialect, changes: &mut Changes) -> String {
    format_traced_from(text, dialect, changes, text)
}

/// Confirm actual stage edits against the source before any surrounding statement layout.
pub(crate) fn format_traced_from(text: &str, dialect: Dialect, changes: &mut Changes, original: &str) -> String {
    let track = changes.enabled();
    let mut claims = Vec::new();
    let spaced = map_statements(text, &protected_ranges(text, dialect), track, &mut claims, space_alias_columns_one);
    let header_start = claims.len();
    let header_layout = map_statements(&spaced, &protected_ranges(&spaced, dialect), track, &mut claims, format_insert_headers_one);
    let row_start = claims.len();
    let output = map_statements(&header_layout, &protected_ranges(&header_layout, dialect), track, &mut claims, format_statement_values);

    // A statement or header stage may flatten whitespace that the rows restore.
    if !claims.is_empty() && output != original {
        let result = TokenMap::new(original, &output);
        let mut seen = HashSet::new();
        for (claims, stage) in [
            (&claims[..header_start], text),
            (&claims[header_start..row_start], spaced.as_str()),
            (&claims[row_start..], header_layout.as_str()),
        ] {
            if claims.is_empty() {
                continue;
            }
            let origin = (stage != original).then(|| TokenMap::new(stage, original));
            for &Claim { span, owner } in claims {
                let Some(original_span) = origin.as_ref().map_or(Some(span), |map| map_claim(map, span)) else {
                    continue;
                };
                if !claim_changed(&result, original_span, original, &output) {
                    continue;
                }
                let anchor = if owner.anchor.is_empty() {
                    // Alias spacing owns a space, even if a later row layout replaces the same gap.
                    if !result.gap(original_span).is_some_and(|gap| &output[gap.start..gap.end] == " ") {
                        continue;
                    }
                    original_span
                } else {
                    let Some(anchor) = origin.as_ref().map_or(Some(owner.anchor), |map| map.span(owner.anchor)) else {
                        continue;
                    };
                    anchor
                };
                if seen.insert((anchor.start, anchor.end, owner.doc.code)) {
                    changes.record(anchor, owner.doc);
                }
            }
        }
    }
    output
}

fn map_claim(map: &TokenMap<'_>, span: Span) -> Option<Span> {
    if span.is_empty() { map.gap(span) } else { claim_windows(map, span).map(|(_, target)| target) }
}

fn claim_changed(map: &TokenMap<'_>, span: Span, original: &str, output: &str) -> bool {
    claim_windows(map, span).is_some_and(|(left, right)| original[left.start..left.end] != output[right.start..right.end])
}

fn claim_windows(map: &TokenMap<'_>, span: Span) -> Option<(Span, Span)> {
    map.gap(span)
        .or_else(|| (!span.is_empty()).then(|| map.span(span)).flatten())
        .map(|target| (span, target))
        .or_else(|| map.interior(span))
}

fn format_insert_headers_one(text: &str, track: bool, claims: &mut Vec<Claim>) -> String {
    let tokens = lexer::tokens(text);
    let mut depth = 0usize;
    let mut insert = None;
    let mut values = None;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Punct {
            match token.text {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth != 0 {
            continue;
        }
        if insert.is_none() && word(token, "insert") {
            insert = Some(index);
        } else if insert.is_some() && word(token, "values") {
            values = Some(index);
            break;
        }
    }
    let (Some(insert), Some(values)) = (insert, values) else {
        return text.to_owned();
    };
    let start = tokens[insert].start;
    let end = tokens[values].start;
    let header = collapse_whitespace(&text[start..end]);
    let replacement = format!("{} ", header.trim_end());
    if text[start..end] == replacement {
        text.to_owned()
    } else {
        if track {
            let owner = EditOwner { anchor: token_span(&tokens[insert]), doc: ValuesRule::InsertHeader.doc() };
            let body_end = start + text[start..end].trim_end().len();
            if &text[start..body_end] != header.trim_end() {
                claims.push(Claim { span: Span::new(start, body_end), owner });
            }
            // Attribute the separator to its row layout only if it differs in the final output.
            if text[body_end..end] != *" " {
                let owner = tuple_tokens(&tokens, values + 1).map_or(owner, |tuples| EditOwner {
                    anchor: token_span(&tokens[values]),
                    doc: ValuesStrategy::select(ValuesInput::Insert { rows: tuples.len() }).doc(),
                });
                claims.push(Claim { span: Span::new(body_end, end), owner });
            }
        }
        format!("{}{}{}", &text[..start], replacement, &text[end..])
    }
}

/// Use each statement's own tokens so a lexer failure cannot skip an entire file.
fn map_statements(text: &str, protected: &[Span], track: bool, claims: &mut Vec<Claim>, render: impl Fn(&str, bool, &mut Vec<Claim>) -> String) -> String {
    let spans = splitter::statements(text);
    let mut output = text.to_owned();
    for span in spans.iter().rev() {
        if is_protected(protected, span.start) {
            continue;
        }
        let statement = &text[span.start..span.end];
        let first_claim = claims.len();
        let formatted = render(statement, track, claims);
        if formatted != statement {
            output.replace_range(span.start..span.end, &formatted);
            for claim in &mut claims[first_claim..] {
                claim.span = claim.span.shift(span.start);
                claim.owner.anchor = claim.owner.anchor.shift(span.start);
            }
        } else {
            claims.truncate(first_claim);
        }
    }
    output
}

/// Leave unparseable statements untouched, including their VALUES rows and aliases.
fn protected_ranges(text: &str, dialect: Dialect) -> Vec<Span> {
    splitter::statements(text)
        .into_iter()
        .filter(|span| classify_one(&text[span.start..span.end], dialect).is_err())
        .collect()
}

fn is_protected(protected: &[Span], position: usize) -> bool {
    protected.iter().any(|span| span.start <= position && position < span.end)
}

/// Treat derived-table alias column lists as lists, not function calls.
fn space_alias_columns_one(text: &str, track: bool, claims: &mut Vec<Claim>) -> String {
    let tokens = lexer::tokens(text);
    let mut edits = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Punct || token.text != "(" {
            continue;
        }
        let Some(previous) = previous_non_ws(&tokens, index) else {
            continue;
        };
        if !is_ident(&tokens[previous]) || token_end(&tokens[previous]) != token.start {
            continue;
        }
        if tokens[previous].kind == Kind::Word
            && matches!(
                tokens[previous].text.to_ascii_lowercase().as_str(),
                "over" | "filter" | "within" | "partition" | "group" | "order" | "by" | "using" | "on"
            )
        {
            continue;
        }
        let Some(before) = previous_non_ws(&tokens, previous) else {
            continue;
        };
        let alias_after_paren = punct(&tokens[before], ")");
        let alias_after_as = word(&tokens[before], "as") && previous_non_ws(&tokens, before).is_some_and(|index| punct(&tokens[index], ")"));
        if alias_after_paren || alias_after_as {
            let owner = track.then(|| EditOwner { anchor: Span::empty(token.start), doc: TokenRule::SpaceKeywordParentheses.doc() });
            edits.push(Edit::new(token.start, token.start, " ".to_owned(), owner));
        }
    }
    apply(text, edits, claims)
}

/// Classify every VALUES clause in one statement from its AST position.
///
/// Returns `None` only when the statement does not parse; an empty list means
/// the statement parses but contains no VALUES query body.
fn values_contexts(text: &str, dialect: Dialect) -> Option<Vec<(Span, ValuesContext)>> {
    let statements = crate::sql::parse::parse(text, dialect).ok()?;
    let index = lexer::LineIndex::new(text);
    let mut collector = ValuesBodyCollector { sql: text, index: &index, bodies: Vec::new() };
    for statement in &statements {
        let _ = statement.visit(&mut collector);
    }
    let tokens = lexer::tokens(text);
    let mut contexts = collector
        .bodies
        .into_iter()
        .filter_map(|(body, context)| Some((values_clause_span(&tokens, body)?, context)))
        .collect::<Vec<_>>();
    contexts.sort_by_key(|(span, _)| span.start);
    contexts.dedup_by(|(span, context), (other, other_context)| span.start == other.start && context == other_context);
    Some(contexts)
}

/// The VALUES clause of a query body, including a parenthesized query body.
fn body_values(body: &SetExpr) -> Option<(&Values, AstSpan)> {
    let mut body = body;
    loop {
        match body {
            SetExpr::Values(values) => return Some((values, values.span())),
            SetExpr::Query(query) => body = &query.body,
            _ => return None,
        }
    }
}

struct ValuesBodyCollector<'a> {
    sql: &'a str,
    index: &'a lexer::LineIndex,
    bodies: Vec<(Span, ValuesContext)>,
}

impl ValuesBodyCollector<'_> {
    fn push(&mut self, body: &SetExpr, context: impl FnOnce(usize) -> ValuesContext) {
        if let Some((values, span)) = body_values(body)
            && let Some(span) = self.index.span(self.sql, span)
        {
            self.bodies.push((span, context(values.rows.len())));
        }
    }
}

impl Visitor for ValuesBodyCollector<'_> {
    type Break = ();

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<()> {
        match statement {
            Statement::Insert(insert) => {
                if let Some(source) = &insert.source {
                    self.push(&source.body, |rows| ValuesContext::Insert { rows });
                }
            }
            Statement::CreateTable(create) => {
                if let Some(query) = &create.query {
                    self.push(&query.body, |rows| ValuesContext::Ctas { rows });
                }
            }
            Statement::Query(query) => self.push(&query.body, |rows| ValuesContext::Derived { rows }),
            _ => {}
        }
        ControlFlow::Continue(())
    }

    /// Handles CTE bodies at any query depth; no parent stack is needed.
    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                self.push(&cte.query.body, |rows| ValuesContext::Cte { rows });
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, factor: &TableFactor) -> ControlFlow<()> {
        if let TableFactor::Derived { subquery, .. } = factor {
            self.push(&subquery.body, |rows| ValuesContext::Derived { rows });
        }
        ControlFlow::Continue(())
    }
}

/// The `values` clause span: its keyword through the last row.
///
/// The AST body span starts at the first row's parenthesis, so walk back over
/// whitespace and comments to the keyword and pin the lookup to its start.
fn values_clause_span(tokens: &[Token<'_>], body: Span) -> Option<Span> {
    let open = tokens.iter().position(|token| token.start == body.start)?;
    let mut keyword = previous_non_ws(tokens, open)?;
    if word(&tokens[keyword], "row") {
        keyword = previous_non_ws(tokens, keyword)?;
    }
    (word(&tokens[keyword], "values") || word(&tokens[keyword], "value")).then(|| Span::new(tokens[keyword].start, body.end))
}

/// Plan VALUES layouts independently inside each statement.
fn format_statement_values(text: &str, track: bool, claims: &mut Vec<Claim>) -> String {
    let Some(contexts) = values_contexts(text, lexer::current_dialect()) else {
        // The caller protects unparseable statements; leave this one byte for byte.
        return text.to_owned();
    };
    let tokens = lexer::tokens(text).into_iter().filter(|token| token.kind != Kind::Whitespace).collect::<Vec<_>>();
    let mut gaps = RowGaps { text, tokens: &tokens, edits: BTreeMap::new() };
    let mut keywords = Vec::new();
    let mut alignments = Vec::new();
    let mut row_indents = Vec::<String>::new();
    let mut pending_rows = BTreeMap::new();
    let mut enclosing_rows = Vec::<(usize, usize)>::new();
    for (index, token) in tokens.iter().enumerate() {
        if enclosing_rows.last().is_some_and(|&(close, _)| close < index) {
            enclosing_rows.pop();
        }
        if let Some(row) = pending_rows.remove(&index) {
            enclosing_rows.push(row);
        }
        if token.kind != Kind::Word || !token.text.eq_ignore_ascii_case("values") {
            continue;
        }
        let Some((_, context)) = contexts.iter().find(|(span, _)| span.start == token.start) else {
            continue;
        };
        let Some(previous) = previous_non_ws(&tokens, index) else {
            continue;
        };
        let Some(tuples) = tuple_tokens(&tokens, index + 1) else {
            continue;
        };
        // Ownership: the WITH frame owns each CTE header and its opening
        // parenthesis; a multi-row CTE VALUES block owns its body and closing
        // parenthesis. This stage runs after the frame, so the row layout wins.
        let insert = matches!(*context, ValuesContext::Insert { .. });
        let nested = inside_insert_values_tuple(&tokens, index);
        let row_input = |rows| if nested { ValuesInput::NestedInsertTuple } else { ValuesInput::Derived { rows } };
        let input = match *context {
            ValuesContext::Insert { rows } => ValuesInput::Insert { rows },
            ValuesContext::Derived { rows } => row_input(rows),
            ValuesContext::Cte { rows } if rows > 1 => row_input(rows),
            ValuesContext::Cte { .. } | ValuesContext::Ctas { .. } => continue,
        };
        let strategy = ValuesStrategy::select(input);
        let layout = strategy.mode();
        let owner = track.then(|| EditOwner { anchor: token_span(token), doc: strategy.doc() });
        let enclosing_indent = enclosing_rows.last().map(|&(_, indent)| row_indents[indent].as_str());
        let (first, _) = tuples[0];
        let (_, last) = tuples[tuples.len() - 1];
        if matches!(layout, ValuesLayout::NestedInline | ValuesLayout::DerivedBlock) {
            let Some(close) = matching_paren(&tokens, previous) else {
                continue;
            };
            if next_non_ws(&tokens, last + 1) != Some(close) {
                continue;
            }
            let close_indent = enclosing_indent.unwrap_or_else(|| line_indent_of(text, tokens[previous].start));
            if layout == ValuesLayout::NestedInline {
                gaps.set(previous, index, "", owner);
                gaps.set(last, close, "", owner);
                gaps.separate_rows(&tuples, " ", owner);
            } else {
                let row_indent = format!("{close_indent}    ");
                gaps.set(previous, index, &format!("\n{row_indent}"), owner);
                gaps.set(last, close, &format!("\n{close_indent}"), owner);
                pending_rows.insert(first, (last, row_indents.len()));
                row_indents.push(row_indent);
            }
            gaps.set(index, first, " ", owner);
            for &(open, close) in &tuples {
                gaps.collapse(open, close, owner);
            }
            if token.text != "values" {
                keywords.push(Edit::new(token.start, token_end(token), "values".to_owned(), owner));
            }
            continue;
        }

        let line_start = text[..token.start].rfind('\n').map_or(0, |offset| offset + 1);
        let line_prefix = &text[line_start..token.start];
        let inline = !line_prefix.trim().is_empty();
        let line_indent = leading_whitespace(line_prefix);
        let header_indent = if inline { line_indent } else { line_indent_of(text, tokens[previous].start) };
        let derived_indent;
        let indent = if insert {
            header_indent
        } else if inline || enclosing_indent.is_some() {
            derived_indent = format!("{}    ", enclosing_indent.unwrap_or(line_indent));
            &derived_indent
        } else {
            line_prefix
        };

        match layout {
            ValuesLayout::InsertAligned => gaps.set(previous, index, &format!("\n{header_indent}"), owner),
            ValuesLayout::InsertInline if !inline => gaps.set(previous, index, " ", owner),
            ValuesLayout::DerivedAligned if inline || enclosing_indent.is_some() => gaps.set(previous, index, &format!("\n{indent}"), owner),
            _ => {}
        }

        for &(open, close) in &tuples {
            gaps.collapse(open, close, owner);
        }
        if layout == ValuesLayout::InsertInline {
            if text[token_end(token)..tokens[first].start].contains('\n') {
                gaps.set(index, first, " ", owner);
            }
        } else {
            let row_gap = format!("\n{indent}");
            gaps.set(index, first, &row_gap, owner);
            gaps.separate_rows(&tuples, &row_gap, owner);
            let suffix = next_non_ws(&tokens, last + 1);
            if let Some(suffix) = suffix {
                if punct(&tokens[suffix], ")") {
                    if let Some(open) = previous_open(&tokens, index) {
                        let close_indent = enclosing_indent.unwrap_or_else(|| line_indent_of(text, tokens[open].start));
                        gaps.set(last, suffix, &format!("\n{close_indent}"), owner);
                    }
                } else if !punct(&tokens[suffix], ";") {
                    // The conflict pass owns this gap even though VALUES temporarily inlines it.
                    let owner =
                        owner.filter(|_| !(insert && word(&tokens[suffix], "on") && next_non_ws(&tokens, suffix + 1).is_some_and(|next| word(&tokens[next], "conflict")) && last + 1 == suffix));
                    gaps.set(last, suffix, " ", owner);
                }
            }
            for &(open, close) in &tuples {
                pending_rows.insert(open, (close, row_indents.len()));
            }
            row_indents.push(indent.to_owned());
            alignments.push((tuples, owner));
        }
    }
    // Size the enclosing cells after all nested layout and padding are known.
    for (tuples, owner) in alignments.into_iter().rev() {
        gaps.align(&tuples, owner);
    }
    keywords.extend(gaps.edits.into_values());
    apply(text, keywords, claims)
}

/// Each key is the right token of a single gap in the input. The outer tuple
/// supplies default spacing. A nested layout can refine it, while an identical
/// replacement keeps the first owner and a restoration removes the edit.
struct RowGaps<'a> {
    text: &'a str,
    tokens: &'a [Token<'a>],
    edits: BTreeMap<usize, Edit>,
}

impl RowGaps<'_> {
    fn set(&mut self, left: usize, right: usize, replacement: &str, owner: Option<EditOwner>) {
        if left + 1 != right {
            return;
        }
        let start = token_end(&self.tokens[left]);
        let end = self.tokens[right].start;
        let old = &self.text[start..end];
        // Keep a line comment's separator even when it is also a cell boundary.
        if self.tokens[left].kind == Kind::Comment && old.contains(['\r', '\n']) {
            return;
        }
        if old == replacement {
            self.edits.remove(&right);
        } else if self.edits.get(&right).is_none_or(|edit| edit.replacement != replacement) {
            self.edits.insert(right, Edit::new(start, end, replacement.to_owned(), owner));
        }
    }

    fn collapse(&mut self, open: usize, close: usize, owner: Option<EditOwner>) {
        for right in open + 1..=close {
            let left = &self.tokens[right - 1];
            let next = &self.tokens[right];
            let gap = &self.text[token_end(left)..next.start];
            // PostgreSQL uses a newline between adjacent strings for concatenation.
            if !gap.is_empty() && !(gap.contains(['\r', '\n']) && left.kind == Kind::String && next.kind == Kind::String) {
                self.set(right - 1, right, " ", owner);
            }
        }
    }

    fn separate_rows(&mut self, tuples: &[(usize, usize)], separator: &str, owner: Option<EditOwner>) {
        for pair in tuples.windows(2) {
            let (_, left) = pair[0];
            let (right, _) = pair[1];
            let comma = next_non_ws(self.tokens, left + 1).expect("comma between VALUES rows");
            self.set(left, comma, "", owner);
            self.set(comma, right, separator, owner);
        }
    }

    fn align(&mut self, tuples: &[(usize, usize)], owner: Option<EditOwner>) {
        for &(open, close) in tuples {
            if open + 1 == close {
                self.set(open, close, "", owner);
            }
        }
        let rows = tuples.iter().map(|&(open, close)| tuple_cells(self.tokens, open, close)).collect::<Vec<_>>();
        let mut widths = vec![0; rows.iter().map(Vec::len).max().unwrap_or(0)];
        let cell_widths = rows
            .iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(column, &(start, end))| {
                        let width = self.width(start, end);
                        widths[column] = widths[column].max(width);
                        width
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        for (row, cell_widths) in rows.into_iter().zip(cell_widths) {
            for (column, ((start, end), width)) in row.into_iter().zip(cell_widths).enumerate() {
                let padding = widths[column] - width;
                if punct(&self.tokens[end + 1], ",") {
                    self.set(end, end + 1, "", owner);
                    self.set(end + 1, end + 2, &" ".repeat(padding + 1), owner);
                } else {
                    self.set(end, end + 1, &" ".repeat(padding), owner);
                }
                if column == 0 {
                    self.set(start - 1, start, "", owner);
                }
            }
        }
    }

    fn width(&self, start: usize, end: usize) -> usize {
        let mut edits = self.edits.range((Excluded(start), Included(end))).peekable();
        let start = self.tokens[start].start;
        let end = token_end(&self.tokens[end]);
        if edits.peek().is_none() {
            return display_width(&self.text[start..end]);
        }
        let mut cell = String::new();
        let mut cursor = start;
        for (_, edit) in edits {
            cell.push_str(&self.text[cursor..edit.span.start]);
            cell.push_str(&edit.replacement);
            cursor = edit.span.end;
        }
        cell.push_str(&self.text[cursor..end]);
        display_width(&cell)
    }
}

fn tuple_cells(tokens: &[Token<'_>], open: usize, close: usize) -> Vec<(usize, usize)> {
    let mut cells = Vec::new();
    let mut start = open + 1;
    let mut depth = 0;
    for (index, token) in tokens.iter().enumerate().take(close).skip(start) {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" | "[" => depth += 1,
            ")" | "]" => depth -= 1,
            "," if depth == 0 => {
                cells.push((start, index - 1));
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < close {
        cells.push((start, close - 1));
    }
    cells
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn tuple_tokens(tokens: &[Token<'_>], start: usize) -> Option<Vec<(usize, usize)>> {
    let mut tuples = Vec::new();
    let mut index = next_non_ws(tokens, start)?;
    loop {
        if !punct(&tokens[index], "(") {
            break;
        }
        let close = matching_paren(tokens, index)?;
        tuples.push((index, close));
        let next = next_non_ws(tokens, close + 1);
        if let Some(next) = next
            && punct(&tokens[next], ",")
        {
            let Some(after) = next_non_ws(tokens, next + 1) else {
                break;
            };
            if punct(&tokens[after], "(") {
                index = after;
                continue;
            }
        }
        break;
    }
    (!tuples.is_empty()).then_some(tuples)
}

/// The enclosing INSERT tuple stays inline, so its nested VALUES must not expand.
fn inside_insert_values_tuple(tokens: &[Token<'_>], index: usize) -> bool {
    let mut depth = 0usize;
    let mut insert = false;
    let mut values = false;
    for token in tokens.iter().take(index) {
        if token.kind == Kind::Punct {
            match token.text {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth == 0 {
            if word(token, "insert") {
                insert = true;
            } else if insert && word(token, "values") {
                values = true;
            }
        }
    }
    insert && values && depth > 0
}

fn previous_open(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut probe = index;
    while probe > 0 {
        probe -= 1;
        let token = &tokens[probe];
        if token.kind != Kind::Punct {
            continue;
        }
        if token.text == ")" {
            depth += 1;
        } else if token.text == "(" {
            if depth == 0 {
                return Some(probe);
            }
            depth -= 1;
        }
    }
    None
}

fn matching_paren(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => depth += 1,
            ")" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn collapse_whitespace(text: &str) -> String {
    let mut output = String::new();
    let mut pending = false;
    for token in lexer::tokens(text) {
        if token.kind == Kind::Whitespace {
            pending = true;
            continue;
        }
        if pending && !output.is_empty() {
            output.push(' ');
        }
        output.push_str(token.text);
        pending = false;
    }
    output
}

fn line_indent_of(text: &str, position: usize) -> &str {
    let line_start = text[..position].rfind('\n').map_or(0, |offset| offset + 1);
    leading_whitespace(&text[line_start..position])
}

fn leading_whitespace(text: &str) -> &str {
    &text[..text.len() - text.trim_start().len()]
}

fn previous_non_ws(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    (0..index).rev().find(|index| !matches!(tokens[*index].kind, Kind::Whitespace | Kind::Comment))
}

fn next_non_ws(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    (index..tokens.len()).find(|index| !matches!(tokens[*index].kind, Kind::Whitespace | Kind::Comment))
}

fn token_end(token: &Token<'_>) -> usize {
    token.start + token.text.len()
}

fn token_span(token: &Token<'_>) -> Span {
    Span::new(token.start, token_end(token))
}

fn word(token: &Token<'_>, expected: &str) -> bool {
    token.kind == Kind::Word && token.text.eq_ignore_ascii_case(expected)
}

fn is_ident(token: &Token<'_>) -> bool {
    matches!(token.kind, Kind::Word | Kind::QuotedIdent)
}

fn punct(token: &Token<'_>, expected: &str) -> bool {
    token.kind == Kind::Punct && token.text == expected
}

fn apply(text: &str, mut edits: Vec<Edit>, claims: &mut Vec<Claim>) -> String {
    // The edit producers partition the original text into tokens and gaps.
    edits.sort_by_key(|edit| edit.span);
    if edits.is_empty() {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    let first_claim = claims.len();
    for Edit { span, replacement, owner } in edits {
        if text[span.start..span.end] == replacement {
            continue;
        }
        if let Some(owner) = owner {
            claims.push(Claim { span, owner });
        }
        output.push_str(&text[cursor..span.start]);
        output.push_str(&replacement);
        cursor = span.end;
    }
    output.push_str(&text[cursor..]);
    claims[first_claim..].reverse();
    output
}

#[cfg(test)]
mod tests {
    fn format(sql: &str) -> String {
        crate::sql::format(sql).expect("format")
    }

    #[test]
    fn stage_traces_only_lasting_values_edits() {
        use super::{Changes, Dialect, ValuesRule, ValuesStrategy, format_traced};

        let source = "insert into accounts (id,\n    balance)\nvalues\n(1, 10),\n(2, 20);";
        let expected = "insert into accounts (id, balance)\nvalues\n(1, 10),\n(2, 20);";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), expected);
        let records = changes.into_entries().map(|change| (&source[change.span.start..change.span.end], change.doc.code)).collect::<Vec<_>>();
        assert_eq!(records, vec![("insert", ValuesRule::InsertHeader.code())]);

        let mut changes = Changes::new(true);
        assert_eq!(super::format(expected, Dialect::Postgres), expected);
        assert_eq!(format_traced(expected, Dialect::Postgres, &mut changes), expected);
        assert!(changes.is_empty());

        let source = "insert into accounts (id)\nvalues (1);";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), "insert into accounts (id) values (1);");
        let records = changes.into_entries().map(|change| (&source[change.span.start..change.span.end], change.doc.code)).collect::<Vec<_>>();
        assert_eq!(records, vec![("values", ValuesStrategy::SingleInsertRow.code())]);
    }

    #[test]
    fn stage_does_not_claim_restored_boundary_layout() {
        use super::{Changes, Dialect, format_traced, format_traced_from};

        let source = "insert into accounts (id)\nvalues\n(1),\n(2)\non conflict (id) do nothing;";
        let mut changes = Changes::new(true);
        assert_eq!(
            format_traced(source, Dialect::Postgres, &mut changes),
            "insert into accounts (id)\nvalues\n(1),\n(2) on conflict (id) do nothing;"
        );
        assert!(changes.is_empty());

        let source = "update accounts\nset balance = seed.balance\nfrom (\n    values (10)\n) as seed (balance);";
        let intermediate = "update accounts\nset balance = seed.balance + 1\nfrom ( values (10) ) as seed (balance);";
        let expected = "update accounts\nset balance = seed.balance + 1\nfrom (\n    values (10)\n) as seed (balance);";
        assert_eq!(format_traced_from(intermediate, Dialect::Postgres, &mut changes, source), expected);
        assert!(changes.is_empty());
    }

    #[test]
    fn stage_keeps_restored_row_layout_separate_from_conflict_placement() {
        use super::{Changes, Dialect, format_traced_from};

        let source = "insert into accounts (id)\nvalues\n(1),\n(2)\non conflict (id) do nothing;";
        let intermediate = "insert into accounts (id) values (1), (2)\non conflict (id) do nothing;";
        let expected = "insert into accounts (id)\nvalues\n(1),\n(2) on conflict (id) do nothing;";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced_from(intermediate, Dialect::Postgres, &mut changes, source), expected);
        assert!(changes.is_empty());
    }

    #[test]
    fn stage_preserves_ctas_with_and_parse_gates() {
        use super::{Changes, Dialect, format_traced};

        let source = "create table accounts as (values (1), (2));\nwith seed (id) as (values (1)) select * from seed;\ninsert into accounts (id) values (1), (2) returning +;";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), source);
        assert!(changes.is_empty());
    }

    #[test]
    fn stage_does_not_claim_overwritten_nested_tuple_edits() {
        use super::{Changes, Dialect, ValuesStrategy, format_traced};

        let source = "insert into accounts (id) values ((select id from (values\n(1)) seed (id)));";
        let expected = "insert into accounts (id) values ((select id from (values (1)) seed (id)));";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), expected);
        let records = changes.into_entries().map(|change| (change.span.start, change.doc.code)).collect::<Vec<_>>();
        assert_eq!(records, vec![(source.find("values").unwrap(), ValuesStrategy::SingleInsertRow.code())]);

        let source = "insert into accounts (id) values ((select id from ( values (1) ) seed (id)));";
        let expected = "insert into accounts (id) values ((select id from (values (1)) seed (id)));";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), expected);
        let records = changes.into_entries().map(|change| (change.span.start, change.doc.code)).collect::<Vec<_>>();
        assert_eq!(records, vec![(source.rfind("values").unwrap(), ValuesStrategy::NestedInsertTuple.code())]);
    }

    #[test]
    fn stage_uses_the_shared_spacing_rule_for_alias_columns() {
        use super::{Changes, Dialect, TokenRule, format_traced};

        let source = "select * from (\n    values (1)\n) /* seed rows */ as seed(id);";
        let expected = "select * from (\n    values (1)\n) /* seed rows */ as seed (id);";
        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), expected);
        let records = changes.into_entries().map(|change| (change.span.start, change.span.end, change.doc.code)).collect::<Vec<_>>();
        let gap = source.find("(id)").unwrap();
        assert_eq!(records, vec![(gap, gap, TokenRule::SpaceKeywordParentheses.code())]);
    }

    #[test]
    fn breaks_multi_row_insert_values_after_the_header() {
        let sql = "insert into t (a, b) values (1, 2), (3, 4);";
        let expected = "insert into t (a, b)\nvalues\n(1, 2),\n(3, 4);";
        assert!(!crate::sql::check(sql).is_empty(), "check should report values on the header line");
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn aligns_multi_row_insert_values_by_display_width() {
        let sql = "insert into t (a, b, c) values (1, 'a', '中'), (100, 'bb', 'x');";
        let expected = "insert into t (a, b, c)\nvalues\n(1,   'a',  '中'),\n(100, 'bb', 'x' );";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn aligns_multi_row_derived_values_by_display_width() {
        let sql = "select * from (values (1, '中'), (100, 'x')) t(a, b);";
        let expected = "select *\nfrom (\n    values\n    (1,   '中'),\n    (100, 'x' )\n) as t (a, b);";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn breaks_single_row_derived_values() {
        let sql = "select * from (values (1) ) t(c1);";
        let expected = "select *\nfrom (\n    values (1)\n) as t (c1);";
        assert!(!crate::sql::check(sql).is_empty(), "check should report inline derived values");
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty());
    }

    #[test]
    fn breaks_multi_row_derived_values_without_indenting_rows() {
        let sql = "select * from (values (1, 2), (3, 4)) t(a, b);";
        let expected = "select *\nfrom (\n    values\n    (1, 2),\n    (3, 4)\n) as t (a, b);";
        assert_eq!(format(sql), expected);
    }

    #[test]
    fn keeps_nested_values_in_insert_tuple_inline() {
        let sql = "insert into t values (1, (select i from ( values (3) ) as foo (i)));";
        let expected = "insert into t values (1, (select i from (values (3)) as foo (i)));";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
    }

    #[test]
    fn formats_values_with_a_newline_before_the_nested_keyword() {
        use super::{Changes, Dialect, Span, ValuesStrategy, format_traced};

        let source = "insert into accounts (id) values ((select id from (\nvalues (1)) as seed (id)));";
        let expected = "insert into accounts (id) values ((select id from (values (1)) as seed (id)));";
        assert_eq!(format(source), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));

        let mut changes = Changes::new(true);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), expected);
        let nested = source.rfind("values").unwrap();
        let records = changes.into_entries().map(|change| (change.span, change.doc.code)).collect::<Vec<_>>();
        assert_eq!(records, vec![(Span::new(nested, nested + "values".len()), ValuesStrategy::NestedInsertTuple.code())]);
        let findings = crate::sql::check(source);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].span, Span::new(nested, nested + "values".len()));
        assert_eq!(findings[0].code.as_deref(), Some(ValuesStrategy::NestedInsertTuple.code()));
    }

    #[test]
    fn composes_multiple_nested_values_edits_at_original_tokens() {
        use super::{Changes, Dialect, Span, ValuesStrategy, format_traced};

        let source = "insert into accounts (id) values ((select  id from ( values ((select id from (\n    values(1)  ) as leaf (id)))) as seed (id)));";
        let expected = "insert into accounts (id) values ((select id from (values ((select id from (values (1)) as leaf (id)))) as seed (id)));";
        let mut changes = Changes::new(true);
        assert_eq!(format(source), expected);
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));

        let mut records = changes.into_entries().map(|change| (change.span, change.doc.code)).collect::<Vec<_>>();
        records.sort_unstable();
        let expected_records = source
            .match_indices("values")
            .zip([ValuesStrategy::SingleInsertRow, ValuesStrategy::NestedInsertTuple, ValuesStrategy::NestedInsertTuple])
            .map(|((start, keyword), strategy)| (Span::new(start, start + keyword.len()), strategy.code()))
            .collect::<Vec<_>>();
        assert_eq!(records, expected_records);
    }

    #[test]
    fn aligns_insert_rows_after_nested_values_and_preserves_the_conflict_clause() {
        use super::{Changes, Dialect, Span, TokenRule, ValuesStrategy, format_traced};

        let source = "insert into accounts (id, balance) values (1, (select id from (\nvalues(10)  ) as seed(id))), (20, (select id from (values (20)) as seed (id)))on conflict (id) do nothing;";
        let expected =
            "insert into accounts (id, balance)\nvalues\n(1,  (select id from (values (10)) as seed (id))),\n(20, (select id from (values (20)) as seed (id)))\non conflict (id) do nothing;";
        assert_eq!(format(source), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
        let parse = |sql| {
            crate::sql::parse::parse(sql, super::Dialect::Postgres)
                .expect("valid SQL")
                .into_iter()
                .map(|stmt| stmt.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(parse(source), parse(expected));

        let mut changes = Changes::new(true);
        let stage_expected = expected.replace("\non conflict", " on conflict");
        assert_eq!(format_traced(source, Dialect::Postgres, &mut changes), stage_expected);
        let mut records = changes.into_entries().map(|change| (change.span, change.doc.code)).collect::<Vec<_>>();
        records.sort_unstable();
        let mut values = source.match_indices("values").map(|(start, word)| Span::new(start, start + word.len()));
        let alias_gap = source.find("seed(id)").unwrap() + "seed".len();
        assert_eq!(
            records,
            vec![
                (values.next().unwrap(), ValuesStrategy::MultipleInsertRows.code()),
                (values.next().unwrap(), ValuesStrategy::NestedInsertTuple.code()),
                (Span::empty(alias_gap), TokenRule::SpaceKeywordParentheses.code()),
            ]
        );
    }

    #[test]
    fn keeps_string_contents_in_a_rewritten_tuple() {
        let source = "insert into accounts (id) values ((select id from (\nvalues ('a, (中)\n b')) as seed (id)));";
        let expected = "insert into accounts (id) values ((select id from (values ('a, (中)\n b')) as seed (id)));";
        assert_eq!(super::format(source, super::Dialect::Postgres), expected);
        assert_eq!(format(source), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn composes_insertions_on_both_sides_of_a_rewritten_keyword() {
        let source = "select * from (VALUES(1)) seed (id);";
        let expected = "select * from (\n    values (1)\n) seed (id);";
        assert_eq!(super::format(source, super::Dialect::Postgres), expected);
        assert_eq!(super::format(expected, super::Dialect::Postgres), expected);
    }

    #[test]
    fn aligns_arrays_as_single_cells() {
        let source = "insert into t (a, b) values (array[1, 2], 10), (array[100, 2], 1);";
        let expected = "insert into t (a, b)\nvalues\n(array[1, 2],   10),\n(array[100, 2], 1 );";
        assert_eq!(super::format(source, super::Dialect::Postgres), expected);
        assert_eq!(super::format(expected, super::Dialect::Postgres), expected);
    }

    #[test]
    fn preserves_comments_while_rewriting_nested_values() {
        let source = "insert into t (a) values ((select id from (\nvalues (1 -- one\n)) seed (id)));";
        let expected = "insert into t (a) values ((select id from (values (1 -- one\n)) seed (id)));";
        assert_eq!(super::format(source, super::Dialect::Postgres), expected);
        assert_eq!(super::format(expected, super::Dialect::Postgres), expected);
        let parse = |sql| crate::sql::parse::parse(sql, super::Dialect::Postgres).expect("valid SQL")[0].to_string();
        assert_eq!(parse(source), parse(expected));
    }

    #[test]
    fn keeps_single_row_values_inline() {
        let sql = "insert into t (a) values (1);";
        assert_eq!(format(sql), sql);
    }

    #[test]
    fn joins_single_row_values_to_insert_header() {
        let sql = "insert into t (a)\nvalues (1);";
        assert_eq!(format(sql), "insert into t (a) values (1);");
    }

    #[test]
    fn joins_single_row_tuple_to_values_line() {
        let sql = "insert into t (a)\nvalues\n(1);";
        assert_eq!(format(sql), "insert into t (a) values (1);");
    }

    #[test]
    fn keeps_insert_column_list_on_the_header() {
        let sql = "insert into t\n    (a, b) values (1, 2);";
        assert_eq!(format(sql), "insert into t (a, b) values (1, 2);");
    }

    #[test]
    fn collapses_a_multiline_values_tuple() {
        let sql = "insert into t (a, b) values (1,\n2);";
        assert_eq!(format(sql), "insert into t (a, b) values (1, 2);");
    }

    #[test]
    fn starts_on_conflict_on_its_own_line() {
        let sql = "insert into t (a, b) values (1, 2) on conflict (a) do nothing;";
        assert_eq!(format(sql), "insert into t (a, b) values (1, 2)\non conflict (a) do nothing;");
    }

    #[test]
    fn starts_on_conflict_after_select_on_its_own_line() {
        let sql = "insert into t (a) select x from s where y = 1 on conflict (a) do nothing;";
        assert_eq!(format(sql), "insert into t (a)\nselect x from s where y = 1\non conflict (a) do nothing;");
    }

    #[test]
    fn formats_multiple_insert_statements_independently() {
        let sql = "insert into a (x)\nvalues (1);\ninsert into b (y)\nvalues (2);";
        assert_eq!(format(sql), "insert into a (x) values (1);\ninsert into b (y) values (2);");
    }

    #[test]
    fn aligns_multi_row_cte_values() {
        use super::ValuesStrategy;

        let sql = "with api (a, b, c) as (values\n    ('short', 'c1', '/a'),\n    ('a much longer name', 'c2', '/a/longer/path'))\nselect * from api;";
        let expected = "with\napi (a, b, c) as (\n    values\n    ('short',              'c1', '/a'            ),\n    ('a much longer name', 'c2', '/a/longer/path')\n)\nselect *\nfrom api;";
        let findings = crate::sql::check(sql);
        assert!(
            findings.iter().any(|finding| finding.code.as_deref() == Some(ValuesStrategy::MultipleDerivedRows.code())),
            "{findings:?}"
        );
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn aligns_compact_multi_row_cte_values() {
        let sql = "with v (a, b) as (values (1, 'x'), (22, 'y')) select * from v;";
        let expected = "with\nv (a, b) as (\n    values\n    (1,  'x'),\n    (22, 'y')\n)\nselect *\nfrom v;";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn keeps_single_row_cte_values_inline() {
        let sql = "with c (x) as (values (1)) select * from c;";
        let expected = "with\nc (x) as (values (1))\nselect *\nfrom c;";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn keeps_ctas_values_inline() {
        let sql = "create table t as (\n    values\n    (1),\n    (2)\n);";
        let inline = "create table t as (values (1), (2));";
        assert_eq!(format(sql), inline);
        assert_eq!(format(inline), inline);
        assert!(crate::sql::check(inline).is_empty(), "{:?}", crate::sql::check(inline));
    }

    fn classified(sql: &str) -> Vec<(&str, super::ValuesContext)> {
        super::values_contexts(sql, super::Dialect::Postgres)
            .expect("parse")
            .into_iter()
            .map(|(span, context)| (&sql[span.start..span.end], context))
            .collect()
    }

    #[test]
    fn classifies_values_from_ast_context() {
        use super::ValuesContext;

        assert_eq!(classified("insert into t (a) values (1), (2)"), vec![("values (1), (2)", ValuesContext::Insert { rows: 2 })]);
        assert_eq!(classified("select * from (values (1)) as seed (id)"), vec![("values (1)", ValuesContext::Derived { rows: 1 })]);
        assert_eq!(classified("create table t as (values (1), (2))"), vec![("values (1), (2)", ValuesContext::Ctas { rows: 2 })]);
        assert_eq!(
            classified("with c (a, b) as (values (1, 'x'), (22, 'y')) select * from c"),
            vec![("values (1, 'x'), (22, 'y')", ValuesContext::Cte { rows: 2 })]
        );
        assert_eq!(
            classified("select * from (with c (a) as (values (1), (2)) select * from c) as seed"),
            vec![("values (1), (2)", ValuesContext::Cte { rows: 2 })]
        );
        assert_eq!(
            classified("create table t as with c (a) as (values (1), (2)) select * from c"),
            vec![("values (1), (2)", ValuesContext::Cte { rows: 2 })]
        );
        assert_eq!(
            classified("insert into t (a) values ((select i from (values (1)) as seed (i)))"),
            vec![
                ("values ((select i from (values (1)) as seed (i)))", ValuesContext::Insert { rows: 1 }),
                ("values (1)", ValuesContext::Derived { rows: 1 }),
            ]
        );
        assert_eq!(classified("select a from t"), Vec::new());
    }

    #[test]
    fn locates_the_values_keyword_without_matching_surrounding_text() {
        use super::ValuesContext;

        let sql = "/* values (1), (2) */ with \"values\" (id) as (/* seed */ values (1), (2)) select * from \"values\"";
        let contexts = super::values_contexts(sql, super::Dialect::Postgres).expect("parse");
        assert_eq!(contexts.len(), 1, "{contexts:?}");
        let (span, context) = contexts[0];
        assert_eq!(context, ValuesContext::Cte { rows: 2 });
        assert_eq!(&sql[span.start..span.end], "values (1), (2)");

        let sql = "insert into t (a) /* values (9) */ values (1), (2)";
        let contexts = super::values_contexts(sql, super::Dialect::Postgres).expect("parse");
        assert_eq!(contexts.len(), 1, "{contexts:?}");
        let (span, context) = contexts[0];
        assert_eq!(context, ValuesContext::Insert { rows: 2 });
        assert_eq!(span.start, sql.rfind("values").unwrap());

        assert_eq!(super::values_contexts("select \"values\", 'values (1)' from t", super::Dialect::Postgres), Some(Vec::new()));
    }

    #[test]
    fn aligns_multi_row_cte_values_inside_a_derived_subquery() {
        let sql = "select * from (with c (a, b) as (values (1, 'x'), (22, 'y')) select * from c) as seed;";
        let expected = "select *\nfrom (\n    with\n    c (a, b) as (\n        values\n        (1,  'x'),\n        (22, 'y')\n    )\n    select *\n    from c\n) as seed;";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn aligns_multi_row_cte_values_after_ctas() {
        let sql = "create table t as with c (a, b) as (values (1, 'x'), (22, 'y')) select * from c;";
        let formatted = format(sql);
        let (_, rows) = formatted.split_once("values\n").expect("aligned values block");
        let rows = rows.lines().take(2).map(str::trim_start).collect::<Vec<_>>();
        assert_eq!(rows, ["(1,  'x'),", "(22, 'y')"]);
        assert_eq!(format(&formatted), formatted);
        assert!(crate::sql::check(&formatted).is_empty(), "{:?}", crate::sql::check(&formatted));
    }

    #[test]
    fn keeps_cte_values_nested_in_insert_tuple_inline() {
        let sql = "insert into t (a) values ((select x from (with c (a) as (values (1), (2)) select * from c) as s));";
        assert_eq!(format(sql), sql);
        assert_eq!(format(sql), format(&format(sql)));
        assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    }

    #[test]
    fn keeps_multi_row_values_nested_in_insert_tuple_inline() {
        let sql = "insert into t (a) values ((select i from (values (1, 2), (3, 4)) as seed (i)));";
        assert_eq!(format(sql), sql);
        assert!(crate::sql::check(sql).is_empty(), "{:?}", crate::sql::check(sql));
    }
}
