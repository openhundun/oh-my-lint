//! Layout for VALUES row constructors and derived-table alias lists.

use std::collections::HashSet;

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
        after = "insert into accounts (id) values ((select id from (values (1)) seed (id)));"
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
        after = "select *\nfrom (\n    values (1)\n) seed (id);"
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
        after = "select *\nfrom (\n    values\n    (1,  10),\n    (20, 5 )\n) seed (id, balance);"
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
    include_frame: bool,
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
                let Some(original_span) = origin.as_ref().map_or(Some(span), |map| map_claim(map, span, owner.include_frame)) else {
                    continue;
                };
                if !claim_changed(&result, original_span, original, &output, owner.include_frame) {
                    continue;
                }
                let anchor = if owner.anchor.is_empty() {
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

fn map_claim(map: &TokenMap<'_>, span: Span, include_frame: bool) -> Option<Span> {
    if span.is_empty() {
        map.gap(span)
    } else {
        claim_windows(map, span, include_frame).map(|(_, target)| target)
    }
}

fn claim_changed(map: &TokenMap<'_>, span: Span, original: &str, output: &str, include_frame: bool) -> bool {
    claim_windows(map, span, include_frame).is_some_and(|(left, right)| original[left.start..left.end] != output[right.start..right.end])
}

fn claim_windows(map: &TokenMap<'_>, span: Span, include_frame: bool) -> Option<(Span, Span)> {
    // Wrapped VALUES owns both margins, even when there is no gap before formatting.
    // An INSERT row ends at its tuple; the following ON CONFLICT gap is not part of it.
    map.gap(span)
        .or_else(|| (!include_frame && !span.is_empty()).then(|| map.span(span)).flatten())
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
            let owner = EditOwner { anchor: token_span(&tokens[insert]), doc: ValuesRule::InsertHeader.doc(), include_frame: false };
            let body_end = start + text[start..end].trim_end().len();
            if &text[start..body_end] != header.trim_end() {
                claims.push(Claim { span: Span::new(start, body_end), owner });
            }
            // Attribute the separator to its row layout only if it differs in the final output.
            if text[body_end..end] != *" " {
                let owner = tuple_spans(&tokens, values + 1).map_or(owner, |tuples| EditOwner {
                    anchor: token_span(&tokens[values]),
                    doc: ValuesStrategy::select(ValuesInput::Insert { rows: tuples.len() }).doc(),
                    include_frame: false,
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
            let owner = track.then(|| EditOwner {
                anchor: Span::empty(token.start),
                doc: TokenRule::SpaceKeywordParentheses.doc(),
                include_frame: false,
            });
            edits.push(Edit::new(token.start, token.start, " ".to_owned(), owner));
        }
    }
    apply(text, edits, claims)
}

/// Plan VALUES layouts independently inside each statement.
fn format_statement_values(text: &str, track: bool, claims: &mut Vec<Claim>) -> String {
    let tokens = lexer::tokens(text);
    let mut edits = Vec::new();
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Punct {
            match token.text {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if token.kind != Kind::Word || !token.text.eq_ignore_ascii_case("values") {
            continue;
        }
        let Some(previous) = previous_non_ws(&tokens, index) else {
            continue;
        };
        if word(&tokens[previous], "for") {
            continue;
        }
        let insert = depth == 0 && has_insert(&tokens, 0, index);
        let derived = depth > 0 && punct(&tokens[previous], "(");
        if derived
            && previous_open(&tokens, index)
                .and_then(|open| previous_non_ws(&tokens, open))
                .is_some_and(|before| word(&tokens[before], "as"))
        {
            // Leave AS (VALUES ...) to the surrounding CTAS or WITH layout.
            continue;
        }
        if !insert && !derived {
            continue;
        }
        let Some(tuples) = tuple_spans(&tokens, index + 1) else {
            continue;
        };
        let input = if insert {
            ValuesInput::Insert { rows: tuples.len() }
        } else if inside_insert_values_tuple(&tokens, index) {
            ValuesInput::NestedInsertTuple
        } else {
            ValuesInput::Derived { rows: tuples.len() }
        };
        let strategy = ValuesStrategy::select(input);
        let layout = strategy.mode();
        let include_frame = matches!(layout, ValuesLayout::NestedInline | ValuesLayout::DerivedBlock);
        let owner = track.then(|| EditOwner { anchor: token_span(token), doc: strategy.doc(), include_frame });
        if include_frame {
            let Some(close) = matching_paren(&tokens, previous) else {
                continue;
            };
            let last_end = tuples[tuples.len() - 1].1;
            if next_non_ws(&tokens, tuple_end_index(&tokens, last_end) + 1) != Some(close) {
                continue;
            }
            let replacement = if layout == ValuesLayout::NestedInline {
                let rows = tuples.iter().map(|(start, end)| collapse_whitespace(&text[*start..*end])).collect::<Vec<_>>().join(", ");
                format!("values {rows}")
            } else {
                let (start, end) = tuples[0];
                let close_indent = line_indent_of(text, tokens[previous].start);
                let values_indent = format!("{close_indent}    ");
                format!("\n{values_indent}values {}\n{close_indent}", collapse_whitespace(&text[start..end]))
            };
            edits.push(Edit::new(token_end(&tokens[previous]), tokens[close].start, replacement, owner));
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
        } else if inline {
            derived_indent = format!("{line_indent}    ");
            &derived_indent
        } else {
            line_prefix
        };

        match layout {
            ValuesLayout::InsertAligned => edits.push(Edit::new(token_end(&tokens[previous]), token.start, format!("\n{header_indent}"), owner)),
            ValuesLayout::InsertInline if !inline => edits.push(Edit::new(token_end(&tokens[previous]), token.start, " ".to_owned(), owner)),
            ValuesLayout::DerivedAligned if inline => edits.push(Edit::new(token_end(&tokens[previous]), token.start, format!("\n{indent}"), owner)),
            _ => {}
        }

        let values_end = token_end(token);
        if layout == ValuesLayout::InsertInline {
            let (start, end) = tuples[0];
            let replacement = collapse_whitespace(&text[start..end]);
            if text[start..end] != replacement {
                edits.push(Edit::new(start, end, replacement, owner));
            }
            if text[values_end..start].contains('\n') {
                edits.push(Edit::new(values_end, start, " ".to_owned(), owner));
            }
        } else {
            let last_end = tuples[tuples.len() - 1].1;
            let replacement = align_rows(text, &tuples, indent);
            if text[values_end..last_end] != replacement {
                edits.push(Edit::new(values_end, last_end, replacement, owner));
            }
            let suffix = next_non_ws(&tokens, tuple_end_index(&tokens, last_end) + 1);
            if let Some(suffix) = suffix {
                if punct(&tokens[suffix], ")") {
                    if let Some(open) = previous_open(&tokens, index) {
                        let close_indent = line_indent_of(text, tokens[open].start);
                        edits.push(Edit::new(last_end, tokens[suffix].start, format!("\n{close_indent}"), owner));
                    }
                } else if !punct(&tokens[suffix], ";") {
                    // The conflict pass owns this gap even though VALUES temporarily inlines it.
                    let owner = owner.filter(|_| {
                        !(insert
                            && word(&tokens[suffix], "on")
                            && next_non_ws(&tokens, suffix + 1).is_some_and(|next| word(&tokens[next], "conflict"))
                            && text[last_end..tokens[suffix].start].bytes().all(|byte| byte.is_ascii_whitespace()))
                    });
                    edits.push(Edit::new(last_end, tokens[suffix].start, " ".to_owned(), owner));
                }
            }
        }
    }
    apply(text, edits, claims)
}

/// Align cells by display width, including padding at the right edge of each row.
fn align_rows(text: &str, tuples: &[(usize, usize)], indent: &str) -> String {
    let rows = tuples
        .iter()
        .map(|(start, end)| {
            let tuple = &text[*start..*end];
            let inner = tuple.strip_prefix('(').and_then(|tuple| tuple.strip_suffix(')')).unwrap_or(tuple);
            splitter::split_elements("values", inner)
                .into_iter()
                .map(|element| collapse_whitespace(&element.text))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths = (0..columns)
        .map(|column| rows.iter().filter_map(|row| row.get(column)).map(|cell| display_width(cell)).max().unwrap_or(0))
        .collect::<Vec<_>>();
    let mut replacement = String::new();
    for (position, row) in rows.iter().enumerate() {
        if position > 0 {
            replacement.push(',');
        }
        replacement.push('\n');
        replacement.push_str(indent);
        replacement.push('(');
        for (column, cell) in row.iter().enumerate() {
            replacement.push_str(cell);
            let padding = widths.get(column).copied().unwrap_or(0).saturating_sub(display_width(cell));
            if column + 1 < row.len() {
                replacement.push(',');
                replacement.push(' ');
            }
            replacement.extend(std::iter::repeat_n(' ', padding));
        }
        replacement.push(')');
    }
    replacement
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn tuple_spans(tokens: &[Token<'_>], start: usize) -> Option<Vec<(usize, usize)>> {
    let mut tuples = Vec::new();
    let mut index = next_non_ws(tokens, start)?;
    loop {
        if !punct(&tokens[index], "(") {
            break;
        }
        let close = matching_paren(tokens, index)?;
        tuples.push((tokens[index].start, token_end(&tokens[close])));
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

fn has_insert(tokens: &[Token<'_>], start: usize, end: usize) -> bool {
    let mut depth = 0usize;
    for token in tokens.iter().take(end).skip_while(|token| token.start < start) {
        if token.kind == Kind::Punct {
            match token.text {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth == 0 && word(token, "insert") {
            return true;
        }
    }
    false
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

fn tuple_end_index(tokens: &[Token<'_>], end: usize) -> usize {
    tokens.iter().position(|token| token_end(token) == end).unwrap_or(tokens.len().saturating_sub(1))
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
    edits.sort_by_key(|edit| edit.span);
    let mut output = text.to_owned();
    let first_claim = claims.len();
    let mut boundary = text.len();
    for Edit { span, replacement, owner } in edits.into_iter().rev() {
        // Keep the legacy patch order. A later enclosing patch can erase an earlier one.
        if span.end > boundary && claims.len() > first_claim {
            let mut last = claims.len();
            while last > first_claim && claims[last - 1].span.start < span.end {
                last -= 1;
            }
            let mut kept = last;
            for index in last..claims.len() {
                let claim = claims[index];
                if claim.span.end > span.end {
                    claims[kept] = claim;
                    kept += 1;
                }
            }
            claims.truncate(kept);
        }
        if let Some(owner) = owner
            && (text[span.start..span.end] != replacement || span.end > boundary)
        {
            claims.push(Claim { span, owner });
        }
        output.replace_range(span.start..span.end, &replacement);
        boundary = span.start;
    }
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
        let expected = "select * from (\n    values\n    (1,   '中'),\n    (100, 'x' )\n) t (a, b);";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty(), "{:?}", crate::sql::check(expected));
    }

    #[test]
    fn breaks_single_row_derived_values() {
        let sql = "select * from (values (1) ) t(c1);";
        let expected = "select * from (\n    values (1)\n) t (c1);";
        assert!(!crate::sql::check(sql).is_empty(), "check should report inline derived values");
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
        assert!(crate::sql::check(expected).is_empty());
    }

    #[test]
    fn breaks_multi_row_derived_values_without_indenting_rows() {
        let sql = "select * from (values (1, 2), (3, 4)) t(a, b);";
        let expected = "select * from (\n    values\n    (1, 2),\n    (3, 4)\n) t (a, b);";
        assert_eq!(format(sql), expected);
    }

    #[test]
    fn keeps_nested_values_in_insert_tuple_inline() {
        let sql = "insert into t values (1, (select i from ( values (3) ) foo (i)));";
        let expected = "insert into t values (1, (select i from (values (3)) foo (i)));";
        assert_eq!(format(sql), expected);
        assert_eq!(format(expected), expected);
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
    fn keeps_ctas_values_inline() {
        let sql = "create table t as (\n    values\n    (1),\n    (2)\n);";
        assert_eq!(format(sql), "create table t as (values (1), (2));");
    }
}
