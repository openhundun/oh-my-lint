//! token 规范化：between 括号、大小写、空格、别名、case 括号与 not 改写。

use std::borrow::Cow;
use std::cmp::Reverse;

use crate::sql::lexer::{Kind, Token, tokens};
use crate::sql::rules::{Changes, TokenMap};
use crate::sql::splitter;
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(applies_to = "SQL token normalization")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TokenRule {
    #[rule(
        code = "lowercase-words",
        description = "Lowercase keywords and bare identifiers",
        trigger = "An unquoted SQL word contains uppercase letters.",
        layout = "Lowercase the word without changing quoted identifiers or string literals.",
        rationale = "Consistent casing keeps keywords and unquoted names readable without changing their meaning.",
        before = "select A;",
        after = "select a;"
    )]
    LowercaseWords,
    #[rule(
        code = "use-bang-not-equal",
        description = "Write inequality as !=",
        trigger = "An inequality operator is written as <>.",
        layout = "Replace <> with !=.",
        rationale = "A single spelling makes comparisons easier to scan.",
        before = "select 1 <> 2;",
        after = "select 1 != 2;"
    )]
    BangNotEqual,
    #[rule(
        code = "trim-trailing-whitespace",
        description = "Remove trailing spaces and tabs",
        trigger = "A line ends in spaces or tabs.",
        layout = "Remove the trailing whitespace, keeping the line break.",
        rationale = "Trailing whitespace creates diffs without changing the visible layout.",
        before = "select a  \nfrom t;",
        after = "select a\nfrom t;"
    )]
    TrailingWhitespace,
    #[rule(
        code = "hug-call-parentheses",
        description = "Attach opening parentheses to function and type names",
        trigger = "An opening parenthesis is separated from the preceding function or type name.",
        layout = "Remove the space before the opening parenthesis.",
        rationale = "An attached parenthesis distinguishes a call or type modifier from a keyword construct.",
        before = "select count (*) from t;",
        after = "select count(*) from t;"
    )]
    HugCallParentheses,
    #[rule(
        code = "space-keyword-parentheses",
        description = "Separate keyword constructs and relation names from their parentheses",
        trigger = "A keyword construct or relation column list has an opening parenthesis without exactly one preceding space on the same line.",
        layout = "Place one space before the opening parenthesis.",
        rationale = "The space distinguishes a keyword construct or column list from a function call.",
        before = "create index i on t(a);",
        after = "create index i on t (a);"
    )]
    SpaceKeywordParentheses,
    #[rule(
        code = "space-commas",
        description = "Attach commas to the preceding item",
        trigger = "An inline comma has whitespace before it or does not have one space after it.",
        layout = "Remove whitespace before the comma and use one space after it on the same line.",
        rationale = "Consistent separators make list boundaries easy to see.",
        before = "select a ,b;",
        after = "select a, b;"
    )]
    CommaSpacing,
    #[rule(
        code = "hug-named-argument-equals",
        description = "Attach a named argument's equals sign to its name and value",
        trigger = "A named argument has spaces around its equals sign.",
        layout = "Remove the spaces around the equals sign.",
        rationale = "Tight assignment syntax distinguishes named arguments from equality tests.",
        before = "select f(a = 1);",
        after = "select f(a=1);"
    )]
    NamedArgumentEquals,
    #[rule(
        code = "space-binary-operators",
        description = "Separate binary operators from their operands",
        trigger = "A binary operator does not have exactly one space on each side on the same line.",
        layout = "Use one space on each side of the operator.",
        rationale = "Spaces identify the operator and make both operands easier to read.",
        before = "select 1+2;",
        after = "select 1 + 2;"
    )]
    BinarySpacing,
    #[rule(
        code = "hug-json-operators",
        description = "Attach JSON extraction operators to their operands",
        trigger = "A JSON extraction operator (-> or ->>) has whitespace beside it on the same line.",
        layout = "Remove whitespace between the operator and its operands.",
        rationale = "The extraction chain reads as one path into the JSON value.",
        before = "select data ->> 'name';",
        after = "select data->>'name';"
    )]
    JsonOperator,
    #[rule(
        code = "hug-unary-sign",
        description = "Attach a unary sign to its operand",
        trigger = "A unary plus or minus has whitespace before its operand on the same line.",
        layout = "Remove the whitespace after the sign.",
        rationale = "A tight sign distinguishes a unary operation from a binary operation.",
        before = "select - 1;",
        after = "select -1;"
    )]
    UnarySign,
    #[rule(
        code = "omit-redundant-default",
        description = "Omit syntax that restates a default",
        trigger = "A clause explicitly states its default behavior, such as ASC, OUTER, NULLS DISTINCT, or a default column option.",
        layout = "Remove the redundant words and keep nondefault choices explicit.",
        rationale = "Explicit words should distinguish a choice from the default behavior.",
        before = "create index i on t (a asc);",
        after = "create index i on t (a);"
    )]
    RedundantDefault,
    #[rule(
        code = "order-nulls-after-direction",
        description = "Put explicit NULL ordering after the sort direction",
        trigger = "A sort item places NULLS FIRST or NULLS LAST before its sort direction.",
        layout = "Move the NULL ordering to follow the direction in the token rewrite.",
        rationale = "The direction describes the main ordering; the NULL position is a qualifier.",
        before = "select a from t order by a nulls first desc;",
        after = "select a from t order by a desc nulls first;"
    )]
    NullsAfterDirection,
    #[rule(
        code = "use-distinct-keyword",
        description = "Write DISTINCT as a keyword, not a function call",
        trigger = "SELECT DISTINCT wraps a single simple item in parentheses.",
        layout = "Remove those parentheses and separate DISTINCT from the item with a space.",
        rationale = "DISTINCT qualifies the projection rather than calling a function on the item.",
        before = "select distinct(a) from t;",
        after = "select distinct a from t;"
    )]
    DistinctKeyword,
    #[rule(
        code = "use-native-negation",
        description = "Use the negated predicate spelling",
        trigger = "NOT precedes a simple equality or IS NULL predicate.",
        layout = "Write the predicate with != or IS NOT NULL instead.",
        rationale = "The predicate states the negation directly, without relying on NOT precedence.",
        before = "select a from t where not b is null;",
        after = "select a from t where b is not null;"
    )]
    NativeNegation,
    #[rule(
        code = "cast-typed-literal",
        description = "Write PostgreSQL typed literals as casts",
        trigger = "A PostgreSQL date, time, timestamp, or interval literal uses a type prefix.",
        layout = "Place the type after the literal using ::.",
        rationale = "A uniform cast spelling makes the value and its type easy to identify.",
        before = "select date '2020-01-01';",
        after = "select '2020-01-01'::date;"
    )]
    TypedLiteralCast,
    #[rule(
        code = "normalize-interval-units",
        description = "Write interval units in lowercase singular form",
        trigger = "A PostgreSQL ::interval cast contains a recognized unit that is uppercase, plural, or abbreviated.",
        layout = "Spell the unit in lowercase singular form, preserving the interval value.",
        rationale = "One spelling per unit makes durations easy to compare.",
        before = "select '3S'::interval;",
        after = "select '3 second'::interval;"
    )]
    IntervalUnits,
    #[rule(
        code = "canonical-type-name",
        description = "Use canonical names for equivalent types",
        trigger = "A type position contains an alias with an established canonical name.",
        layout = "Use the canonical type name without changing its modifiers.",
        rationale = "Equivalent columns and casts are easier to recognize when their types use the same names.",
        before = "select 1::integer;",
        after = "select 1::int;"
    )]
    CanonicalType,
    #[rule(
        code = "add-table-alias-as",
        description = "Introduce table aliases with AS",
        trigger = "A FROM source has a bare alias.",
        layout = "Insert AS before the alias.",
        rationale = "AS separates the table source from its alias and matches field alias syntax.",
        before = "select a from t x;",
        after = "select a from t as x;"
    )]
    TableAlias,
    #[rule(
        code = "add-field-alias-as",
        description = "Introduce field aliases with AS",
        trigger = "A SELECT field has a bare alias.",
        layout = "Insert AS before the alias.",
        rationale = "AS distinguishes the projection expression from its output name.",
        before = "select a b;",
        after = "select a as b;"
    )]
    FieldAlias,
    #[rule(
        code = "quote-field-alias",
        description = "Normalize field aliases after AS",
        trigger = "A SELECT field alias after AS contains non-ASCII text, cannot be a bare identifier, is reserved, or is a quoted ASCII alias.",
        layout = "Quote the alias in double quotes for PostgreSQL or backticks for MySQL when it contains non-ASCII text, cannot be a bare identifier, or is reserved; otherwise remove quotes and lowercase it.",
        rationale = "Quote only aliases that require quoting; plain ASCII aliases stay readable without unnecessary quotes.",
        before = "select a as 中文;",
        after = "select a as \"中文\";"
    )]
    QuotedFieldAlias,
    #[rule(
        code = "parenthesize-standalone-case",
        description = "Parenthesize standalone CASE expressions",
        trigger = "A standalone CASE expression outside function arguments is not already parenthesized.",
        layout = "Wrap CASE through END in one pair of parentheses.",
        rationale = "The parentheses mark the boundaries of the expression.",
        before = "select case when a = 1 then 1 else 0 end as f from t;",
        after = "select (case when a = 1 then 1 else 0 end) as f from t;"
    )]
    CaseParentheses,
    #[rule(
        code = "parenthesize-ambiguous-condition",
        description = "Parenthesize conditions with ambiguous keyword boundaries",
        trigger = "An unwrapped condition uses BETWEEN or IS [NOT] DISTINCT FROM.",
        layout = "Wrap the condition in one pair of parentheses.",
        rationale = "The parentheses distinguish the predicate's AND or FROM from the surrounding condition list or clause.",
        before = "select a from t where x between 1 and 2;",
        after = "select a from t where (x between 1 and 2);"
    )]
    ConditionParentheses,
    #[rule(
        code = "trim-parenthesis-padding",
        description = "Remove horizontal padding inside parentheses",
        trigger = "An opening parenthesis is followed, or a closing parenthesis is preceded, by horizontal whitespace on the same line.",
        layout = "Remove whitespace after ( and before ), keeping line breaks and quoted content unchanged.",
        rationale = "Spaces inside parentheses add noise without separating tokens; line breaks keep multi-line layouts intact.",
        before = "select count( * ) from t;",
        after = "select count(*) from t;"
    )]
    ParenthesisPadding,
}

/// A token normalization issue in the original text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Issue {
    pub span: Span,
    pub message: String,
    pub(crate) rule: &'static RuleDoc,
}

/// One candidate replacement in the current text.
struct Edit {
    span: Span,
    replacement: Cow<'static, str>,
    rule: TokenRule,
    message: &'static str,
}

impl Edit {
    fn new(span: Span, replacement: impl Into<Cow<'static, str>>, rule: TokenRule, message: &'static str) -> Self {
        Self { span, replacement: replacement.into(), rule, message }
    }

    fn issue(&self) -> Issue {
        Issue { span: self.span, message: self.message.to_owned(), rule: self.rule.doc() }
    }
}

/// 需要加括号的条件区间。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Wrap {
    start: usize,
    end: usize,
}

/// Report all token normalization issues in producer order.
#[cfg(test)]
pub fn issues(sql: &str) -> Vec<Issue> {
    edits(sql, &tokens(sql)).iter().map(Edit::issue).collect()
}

/// Report the applied subset of the original token issues in producer order.
pub(crate) fn issues_applied(original: &str, rendered: &str) -> Vec<Issue> {
    let mut found = Vec::new();
    visit_applied(original, rendered, |index, edit| found.push((index, edit.issue())));
    found.sort_unstable_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, issue)| issue).collect()
}

/// Apply token normalization to a fixed point.
pub fn normalize(sql: &str) -> String {
    let mut current = sql.to_owned();
    for _ in 0..32 {
        let mut found = edits(&current, &tokens(&current));
        found.sort_by_key(|edit| Reverse(edit.span));
        let mut changed = false;
        let mut boundary = usize::MAX;
        for edit in &found {
            if edit.span.end > boundary || edit.span.end > current.len() {
                continue;
            }
            boundary = edit.span.start;
            if current.get(edit.span.start..edit.span.end) != Some(edit.replacement.as_ref()) {
                current.replace_range(edit.span.start..edit.span.end, &edit.replacement);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    current
}

/// Record original candidates whose effects are still present after rendering.
pub(crate) fn changes(original: &str, rendered: &str, trace: &mut Changes) {
    if trace.enabled() {
        visit_applied(original, rendered, |_, edit| trace.record(edit.span, edit.rule.doc()));
    }
}

fn visit_applied(original: &str, rendered: &str, mut visit: impl FnMut(usize, &Edit)) {
    if original == rendered {
        return;
    }
    let source = tokens(original);
    let candidates = edits(original, &source);
    if candidates.is_empty() {
        return;
    }
    let map = TokenMap::from_tokens(original, rendered, source);
    let mut order: Vec<_> = (0..candidates.len()).collect();
    order.sort_unstable_by_key(|&index| (Reverse(candidates[index].span), index));
    let mut boundary = original.len();
    for index in order {
        let edit = &candidates[index];
        // A stable word can keep its new casing even when another edit rewrites the
        // surrounding syntax. Removed or renamed words do not qualify.
        if edit.rule == TokenRule::LowercaseWords
            && let Some(span) = map.span(edit.span)
        {
            if &rendered[span.start..span.end] == edit.replacement.as_ref() {
                visit(index, edit);
            }
            continue;
        }
        if edit.span.end <= boundary && edit_persisted(edit, original, rendered, &map) {
            visit(index, edit);
            boundary = edit.span.start;
        }
    }
}

fn edit_persisted(edit: &Edit, original: &str, rendered: &str, map: &TokenMap<'_>) -> bool {
    let old = &original[edit.span.start..edit.span.end];
    let replacement = edit.replacement.as_ref();
    if old == replacement {
        return false;
    }
    if edit.rule == TokenRule::TrailingWhitespace {
        return trailing_space_removed(edit.span, original, rendered, map);
    }
    if old.trim().is_empty() && replacement.trim().is_empty() {
        return map.gap(edit.span).is_some_and(|gap| &rendered[gap.start..gap.end] == replacement);
    }
    let match_case = edit.rule == TokenRule::LowercaseWords;
    let Some((before, after)) = map.interior(edit.span) else {
        return false;
    };
    let left = &original[before.start..edit.span.start];
    let right = &original[edit.span.end..before.end];
    let rendered = &rendered[after.start..after.end];
    if matches_replacement(rendered, left, replacement, right) {
        return true;
    }
    // Layout may change whitespace around a lexical edit. Match complete tokens,
    // preserving quoted content. A neighboring edit may remove context on either side.
    let actual = non_whitespace_tokens(rendered);
    if replacement.is_empty() {
        return actual.clone().next().is_none() || non_whitespace_tokens(old).all(|removed| actual.clone().all(|token| !same_token(removed, token, false)));
    }
    let expected = non_whitespace_tokens(replacement);
    if same_tokens(non_whitespace_tokens(left).chain(expected.clone()).chain(non_whitespace_tokens(right)), actual.clone(), match_case) {
        return true;
    }
    // If nearby tokens were rewritten too, accept only when the replacement occupies
    // the entire anchored window (e.g. INTEGER NULL becomes int).
    !match_case && same_tokens(expected, actual, false)
}

fn matches_replacement(rendered: &str, left: &str, replacement: &str, right: &str) -> bool {
    rendered.strip_prefix(left).and_then(|tail| tail.strip_prefix(replacement)) == Some(right)
}

fn trailing_space_removed(span: Span, original: &str, rendered: &str, map: &TokenMap<'_>) -> bool {
    let whole_gap = Span::new(original[..span.start].trim_end().len(), original.len() - original[span.end..].trim_start().len());
    let Some(after) = map.gap(whole_gap) else {
        // Whitespace inside a comment or literal is not an inter-token gap.
        return map
            .interior(span)
            .is_some_and(|(before, after)| matches_replacement(&rendered[after.start..after.end], &original[before.start..span.start], "", &original[span.end..before.end]));
    };
    let before = &original[whole_gap.start..whole_gap.end];
    let after = &rendered[after.start..after.end];
    let line_breaks = |text: &str| text.bytes().filter(|&byte| byte == b'\n').count();
    if !after.trim().is_empty() || line_breaks(before) != line_breaks(after) {
        return false;
    }
    let line = line_breaks(&original[whole_gap.start..span.start]);
    after.split('\n').nth(line).is_some_and(|text| !matches!(text.as_bytes().last(), Some(b' ' | b'\t')))
}

fn non_whitespace_tokens(text: &str) -> impl Iterator<Item = Token<'_>> + Clone {
    let found = if text.trim().is_empty() { Vec::new() } else { tokens(text) };
    found.into_iter().filter(|token| token.kind != Kind::Whitespace)
}

fn same_tokens<'a, 'b>(mut expected: impl Iterator<Item = Token<'a>>, mut actual: impl Iterator<Item = Token<'b>>, match_case: bool) -> bool {
    expected.all(|expected| actual.next().is_some_and(|actual| same_token(expected, actual, match_case))) && actual.next().is_none()
}

fn same_token(left: Token<'_>, right: Token<'_>, match_case: bool) -> bool {
    left.kind == right.kind
        && if left.kind == Kind::Word && !match_case {
            left.text.eq_ignore_ascii_case(right.text)
        } else {
            left.text == right.text
        }
}

/// Collect the edits currently proposed by each token rule.
fn edits(sql: &str, tokens: &[Token]) -> Vec<Edit> {
    let mut edits = Vec::new();
    for wrap in condition_wraps(sql) {
        edits.push(Edit::new(Span::empty(wrap.start), "(", TokenRule::ConditionParentheses, "ambiguous condition should be parenthesized"));
        edits.push(Edit::new(Span::empty(wrap.end), ")", TokenRule::ConditionParentheses, "ambiguous condition should be parenthesized"));
    }
    lowercase_edits(tokens, sql, &mut edits);
    symbol_edits(tokens, sql, &mut edits);
    spacing_edits(tokens, sql, &mut edits);
    parenthesis_padding_edits(tokens, sql, &mut edits);
    keyword_edits(tokens, sql, &mut edits);
    default_form_edits(tokens, sql, &mut edits);
    if crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Postgres {
        typed_literal_edits(tokens, sql, &mut edits);
        interval_cast_edits(tokens, &mut edits);
    }
    type_alias_edits(tokens, sql, &mut edits);
    alias_edits(sql, &mut edits);
    case_paren_edits(sql, &mut edits);
    edits
}

/// Lowercase unquoted words, preserving quoted text.
fn lowercase_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    let mysql = crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql;
    let flavors = mysql.then(|| statement_flavors(tokens, sql));
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Word || !token.text.bytes().any(|byte| byte.is_ascii_uppercase() || !byte.is_ascii()) {
            continue;
        }
        if mysql && !mysql_lowercase_word(tokens, index, flavors.as_deref().unwrap_or(&[])) {
            continue;
        }
        let lower = token.text.to_lowercase();
        if lower != token.text {
            edits.push(Edit::new(span(token), lower, TokenRule::LowercaseWords, "keywords and bare identifiers should be lowercase"));
        }
    }
}

fn mysql_lowercase_word(tokens: &[Token], index: usize, flavors: &[(Span, StatementFlavor)]) -> bool {
    let lower = tokens[index].text.to_ascii_lowercase();
    let previous = previous_non_ws(tokens, index);
    let next = next_non_ws(tokens, index);
    if lower == "character" && next.is_some_and(|next| word_is(&tokens[next], "set")) {
        return true;
    }
    if crate::sql::mysql::is_type_word(&lower) {
        return false;
    }
    match lower.as_str() {
        "engine" | "charset" => {
            matches!(
                flavor_at(flavors, tokens[index].start),
                StatementFlavor::CreateTable | StatementFlavor::CreateIndex | StatementFlavor::AlterTable
            ) && (next.is_some_and(|next| punct(&tokens[next], "=")) || previous.is_some_and(|previous| word_is(&tokens[previous], "default") || word_is(&tokens[previous], "character")))
        }
        "session" | "global" | "local" => previous.is_some_and(|previous| word_is(&tokens[previous], "set") || punct(&tokens[previous], "@") || punct(&tokens[previous], "@@")),
        "start" => {
            next.is_some_and(|next| ["transaction", "slave", "replica", "group_replication"].iter().any(|word| word_is(&tokens[next], word)))
                || previous.is_none_or(|previous| punct(&tokens[previous], ";"))
        }
        "temporary" => next.is_some_and(|next| word_is(&tokens[next], "table")) && previous.is_some_and(|previous| word_is(&tokens[previous], "create") || word_is(&tokens[previous], "replace")),
        "modify" | "after" | "change" | "rename" => {
            flavor_at(flavors, tokens[index].start) == StatementFlavor::AlterTable
                && !previous.is_some_and(|previous| {
                    matches!(
                        tokens[previous].text.to_ascii_lowercase().as_str(),
                        "column" | "add" | "table" | "modify" | "change" | "rename" | "to" | "after" | "before" | "first"
                    )
                })
        }
        "duplicate" => previous.is_some_and(|previous| word_is(&tokens[previous], "on")),
        _ => crate::sql::mysql::lowercase_word(tokens[index].text),
    }
}

fn symbol_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    for token in tokens {
        if token.kind == Kind::Punct && token.text == "<>" {
            edits.push(Edit::new(span(token), "!=", TokenRule::BangNotEqual, "use != instead of <>"));
        }
    }
    let bytes = sql.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let line_start = index;
        while index < bytes.len() && bytes[index] != b'\n' {
            index += 1;
        }
        let mut end = index;
        while end > line_start && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        if end < index {
            edits.push(Edit::new(Span::new(end, index), "", TokenRule::TrailingWhitespace, "remove trailing whitespace"));
        }
        if index < bytes.len() {
            index += 1;
        }
    }
}

fn spacing_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    let flavors = statement_flavors(tokens, sql);
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => {
                let Some(previous) = previous_non_ws(tokens, index) else {
                    continue;
                };
                let Some(hug) = paren_hugs(tokens, &flavors, previous) else {
                    continue;
                };
                let name = &tokens[previous];
                if word_is(name, "distinct") && previous_non_ws(tokens, previous).is_some_and(|before| word_is(&tokens[before], "select")) {
                    continue;
                }
                let (replacement, rule, message) = if hug {
                    ("", TokenRule::HugCallParentheses, "function call should hug its parentheses")
                } else {
                    (" ", TokenRule::SpaceKeywordParentheses, "keyword construct should keep one space before its parentheses")
                };
                push_gap(edits, sql, token_end(name), token.start, replacement, rule, message);
            }
            "," => {
                if let Some(previous) = previous_non_ws(tokens, index) {
                    push_gap(edits, sql, token_end(&tokens[previous]), token.start, "", TokenRule::CommaSpacing, "no space before comma");
                }
                if let Some(next) = next_non_ws(tokens, index) {
                    push_gap(edits, sql, token_end(token), tokens[next].start, " ", TokenRule::CommaSpacing, "one space after comma");
                }
            }
            "=" => {
                if exclude_operator(tokens, index) || operator_definition(tokens, index) {
                    continue;
                }
                if named_argument(tokens, index) {
                    if let Some(previous) = previous_non_ws(tokens, index) {
                        push_gap(
                            edits,
                            sql,
                            token_end(&tokens[previous]),
                            token.start,
                            "",
                            TokenRule::NamedArgumentEquals,
                            "named argument equals should hug",
                        );
                    }
                    if let Some(next) = next_non_ws(tokens, index) {
                        push_gap(edits, sql, token_end(token), tokens[next].start, "", TokenRule::NamedArgumentEquals, "named argument equals should hug");
                    }
                } else {
                    binary_gap(tokens, index, sql, edits);
                }
            }
            "!=" | "<" | "<=" | ">" | ">=" | "/" => {
                if !operator_definition(tokens, index) {
                    binary_gap(tokens, index, sql, edits);
                }
            }
            "->" | "->>" => {
                if operator_definition(tokens, index) {
                    continue;
                }
                if let Some(previous) = previous_non_ws(tokens, index) {
                    push_gap(
                        edits,
                        sql,
                        token_end(&tokens[previous]),
                        token.start,
                        "",
                        TokenRule::JsonOperator,
                        "JSON operator should hug its left operand",
                    );
                }
                if let Some(next) = next_non_ws(tokens, index) {
                    push_gap(
                        edits,
                        sql,
                        token_end(token),
                        tokens[next].start,
                        "",
                        TokenRule::JsonOperator,
                        "JSON operator should hug its right operand",
                    );
                }
            }
            "+" | "-" => {
                if operator_definition(tokens, index) {
                    continue;
                }
                if is_unary(tokens, index) {
                    if let Some(next) = next_non_ws(tokens, index) {
                        push_gap(edits, sql, token_end(token), tokens[next].start, "", TokenRule::UnarySign, "no space after unary sign");
                    }
                } else {
                    binary_gap(tokens, index, sql, edits);
                }
            }
            "*" => {
                let previous = previous_non_ws(tokens, index);
                if previous.is_some_and(|previous| tokens[previous].kind == Kind::Punct && matches!(tokens[previous].text, "(" | ".")) {
                    continue;
                }
                let next = next_non_ws(tokens, index);
                if next.is_some_and(|next| tokens[next].kind == Kind::Punct && matches!(tokens[next].text, ")" | ",")) {
                    continue;
                }
                binary_gap(tokens, index, sql, edits);
            }
            _ => {}
        }
    }
}

/// 括号内侧只移除同一行上的水平空白，换行与注释边界保持原样。
fn parenthesis_padding_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => {
                let Some(next) = next_non_ws(tokens, index) else {
                    continue;
                };
                if tokens[next].kind == Kind::Comment {
                    continue;
                }
                push_gap(
                    edits,
                    sql,
                    token_end(token),
                    tokens[next].start,
                    "",
                    TokenRule::ParenthesisPadding,
                    "remove horizontal spaces inside parentheses",
                );
            }
            ")" => {
                let Some(previous) = previous_non_ws(tokens, index) else {
                    continue;
                };
                if tokens[previous].kind == Kind::Comment || punct(&tokens[previous], "(") {
                    continue;
                }
                push_gap(
                    edits,
                    sql,
                    token_end(&tokens[previous]),
                    token.start,
                    "",
                    TokenRule::ParenthesisPadding,
                    "remove horizontal spaces inside parentheses",
                );
            }
            _ => {}
        }
    }
}

/// D4：`exclude` 元素里的 `room with =` 是运算符名，不是二元运算。
fn exclude_operator(tokens: &[Token], index: usize) -> bool {
    previous_non_ws(tokens, index).is_some_and(|previous| word_is(&tokens[previous], "with"))
}

/// `OPERATOR 1 <` / `COMMUTATOR =` 里的符号是定义名，不是二元运算。
fn operator_definition(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = previous_non_ws(tokens, index) else {
        return false;
    };
    if word_is(&tokens[previous], "operator")
        || word_is(&tokens[previous], "commutator")
        || word_is(&tokens[previous], "negator")
        || word_is(&tokens[previous], "restrict")
        || word_is(&tokens[previous], "join")
    {
        return true;
    }
    previous_non_ws(tokens, previous).is_some_and(|before| word_is(&tokens[before], "operator"))
}

fn binary_gap(tokens: &[Token], index: usize, sql: &str, edits: &mut Vec<Edit>) {
    let token = &tokens[index];
    if let Some(previous) = previous_non_ws(tokens, index) {
        push_gap(edits, sql, token_end(&tokens[previous]), token.start, " ", TokenRule::BinarySpacing, "one space around binary operator");
    }
    if let Some(next) = next_non_ws(tokens, index) {
        push_gap(edits, sql, token_end(token), tokens[next].start, " ", TokenRule::BinarySpacing, "one space around binary operator");
    }
}

fn is_unary(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = previous_non_ws(tokens, index) else {
        return true;
    };
    let token = &tokens[previous];
    match token.kind {
        Kind::Punct => !matches!(token.text, ")" | "]"),
        Kind::Word => matches!(
            token.text.to_ascii_lowercase().as_str(),
            "select"
                | "when"
                | "then"
                | "else"
                | "and"
                | "or"
                | "not"
                | "between"
                | "by"
                | "on"
                | "where"
                | "having"
                | "as"
                | "in"
                | "is"
                | "null"
                | "desc"
                | "asc"
                | "limit"
                | "case"
                | "return"
                | "values"
        ),
        _ => false,
    }
}

/// `left outer join`、`asc`、`nulls first` 位置、`distinct(x)`、`not x is null`。
fn keyword_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Word {
            continue;
        }
        let lower = token.text.to_ascii_lowercase();
        match lower.as_str() {
            "outer" => {
                if let Some(previous) = previous_non_ws(tokens, index) {
                    let before = &tokens[previous];
                    if before.kind == Kind::Word && matches!(before.text.to_ascii_lowercase().as_str(), "left" | "right" | "full") {
                        push_gap(edits, sql, token_end(before), token_end(token), "", TokenRule::RedundantDefault, "left outer join should be left join");
                    }
                }
            }
            "inner" if crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql => {
                let Some(join) = next_non_ws(tokens, index) else {
                    continue;
                };
                if word_is(&tokens[join], "join") {
                    edits.push(Edit::new(Span::new(token.start, tokens[join].start), "", TokenRule::RedundantDefault, "inner join should be join"));
                }
            }
            "asc" => {
                let Some(previous) = previous_non_ws(tokens, index) else {
                    continue;
                };
                if matches!(tokens[previous].text, "=" | "=>") {
                    continue;
                }
                push_gap(edits, sql, token_end(&tokens[previous]), token_end(token), "", TokenRule::RedundantDefault, "explicit asc is redundant");
            }
            "nulls" => {
                let Some(which) = next_non_ws(tokens, index) else {
                    continue;
                };
                let candidate = &tokens[which];
                if candidate.kind != Kind::Word {
                    continue;
                }
                let candidate_lower = candidate.text.to_ascii_lowercase();
                if candidate_lower == "distinct" {
                    if let Some(previous) = previous_non_ws(tokens, index)
                        && !word_is(&tokens[previous], "not")
                    {
                        push_gap(
                            edits,
                            sql,
                            token_end(&tokens[previous]),
                            token_end(candidate),
                            "",
                            TokenRule::RedundantDefault,
                            "nulls distinct is the default",
                        );
                    }
                    continue;
                }
                if !matches!(candidate_lower.as_str(), "first" | "last") {
                    continue;
                }
                let previous = previous_non_ws(tokens, index);
                let direction_before = previous.map(|previous| tokens[previous].text.to_ascii_lowercase());
                let default_suffix = match direction_before.as_deref() {
                    Some("desc") => candidate_lower == "first",
                    _ => candidate_lower == "last",
                };
                if default_suffix {
                    if let Some(previous) = previous {
                        push_gap(
                            edits,
                            sql,
                            token_end(&tokens[previous]),
                            token_end(candidate),
                            "",
                            TokenRule::RedundantDefault,
                            "default nulls ordering is redundant",
                        );
                    }
                    continue;
                }
                let Some(direction) = next_non_ws(tokens, which) else {
                    continue;
                };
                let direction_token = &tokens[direction];
                if direction_token.kind != Kind::Word || !matches!(direction_token.text.to_ascii_lowercase().as_str(), "asc" | "desc") {
                    continue;
                }
                let gap = &sql[token.start..token_end(direction_token)];
                if gap.contains('\n') {
                    continue;
                }
                edits.push(Edit::new(
                    Span::new(token.start, token_end(direction_token)),
                    format!("{} nulls {}", direction_token.text.to_ascii_lowercase(), candidate.text.to_ascii_lowercase()),
                    TokenRule::NullsAfterDirection,
                    "nulls first/last goes after the direction",
                ));
            }
            "distinct" => {
                if !previous_non_ws(tokens, index).is_some_and(|previous| word_is(&tokens[previous], "select")) {
                    continue;
                }
                let Some(open) = next_non_ws(tokens, index) else {
                    continue;
                };
                if tokens[open].kind != Kind::Punct || tokens[open].text != "(" {
                    continue;
                }
                let Some(close) = matching_paren(tokens, open) else {
                    continue;
                };
                let inner: Vec<&Token> = tokens[open + 1..close].iter().filter(|token| token.kind != Kind::Whitespace).collect();
                if inner.len() != 1 || !matches!(inner[0].kind, Kind::Word | Kind::QuotedIdent | Kind::Number) {
                    continue;
                }
                let gap = &sql[token_end(token)..tokens[close].start];
                if gap.contains('\n') {
                    continue;
                }
                edits.push(Edit::new(
                    Span::new(token_end(token), token_end(&tokens[close])),
                    format!(" {}", inner[0].text),
                    TokenRule::DistinctKeyword,
                    "distinct is a keyword, not a function",
                ));
            }
            "not" => {
                let Some(first) = next_non_ws(tokens, index) else {
                    continue;
                };
                let Some((next, ident_end)) = simple_identifier(tokens, first) else {
                    continue;
                };
                let Some(after) = next_non_ws(tokens, next.saturating_sub(1)) else {
                    continue;
                };
                if tokens[after].kind == Kind::Word && tokens[after].text.eq_ignore_ascii_case("is") {
                    let Some(null_token) = next_non_ws(tokens, after) else {
                        continue;
                    };
                    if tokens[null_token].kind == Kind::Word && tokens[null_token].text.eq_ignore_ascii_case("null") {
                        edits.push(Edit::new(
                            Span::new(token.start, token_end(&tokens[null_token])),
                            format!("{} is not null", &sql[tokens[first].start..ident_end]),
                            TokenRule::NativeNegation,
                            "use is not null instead of not ... is null",
                        ));
                    }
                } else if tokens[after].kind == Kind::Punct && tokens[after].text == "=" {
                    let Some(rhs) = next_non_ws(tokens, after) else {
                        continue;
                    };
                    let rhs_token = &tokens[rhs];
                    let simple = match rhs_token.kind {
                        Kind::Word => !matches!(rhs_token.text.to_ascii_lowercase().as_str(), "any" | "all" | "some" | "null" | "exists"),
                        Kind::QuotedIdent | Kind::Number | Kind::String => true,
                        _ => false,
                    };
                    let followed_by_call = next_non_ws(tokens, rhs).is_some_and(|next| tokens[next].kind == Kind::Punct && tokens[next].text == "(");
                    if simple && !followed_by_call {
                        edits.push(Edit::new(
                            Span::new(token.start, token_end(rhs_token)),
                            format!("{} != {}", &sql[tokens[first].start..ident_end], &sql[rhs_token.start..token_end(rhs_token)]),
                            TokenRule::NativeNegation,
                            "use != instead of not ... = ...",
                        ));
                    }
                }
            }
            _ => {}
        }
    }
}

/// 语句种类：只区分 token 规则需要上下文的三类 DDL。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StatementFlavor {
    CreateTable,
    CreateIndex,
    AlterTable,
    Other,
}

fn statement_flavors(tokens: &[Token], sql: &str) -> Vec<(Span, StatementFlavor)> {
    let mut flavors = Vec::new();
    for statement in splitter::statements(sql) {
        flavors.push((statement, classify_statement(tokens, statement)));
    }
    flavors
}

fn classify_statement(tokens: &[Token], statement: Span) -> StatementFlavor {
    let mut words = tokens.iter().filter(|token| token.kind == Kind::Word && token.start >= statement.start && token.start < statement.end);
    let Some(first) = words.next() else {
        return StatementFlavor::Other;
    };
    if word_is(first, "alter") {
        return if words.next().is_some_and(|word| word_is(word, "table")) {
            StatementFlavor::AlterTable
        } else {
            StatementFlavor::Other
        };
    }
    if !word_is(first, "create") {
        return StatementFlavor::Other;
    }
    for word in words.take(4) {
        if word_is(word, "table") {
            return StatementFlavor::CreateTable;
        }
        if word_is(word, "index") {
            return StatementFlavor::CreateIndex;
        }
        let lower = word.text.to_ascii_lowercase();
        if !matches!(lower.as_str(), "or" | "replace" | "unique" | "temp" | "temporary" | "unlogged" | "global" | "local" | "materialized") {
            return StatementFlavor::Other;
        }
    }
    StatementFlavor::Other
}

fn flavor_at(flavors: &[(Span, StatementFlavor)], offset: usize) -> StatementFlavor {
    statement_at(flavors, offset)
        .map(|statement| flavors.iter().find(|(span, _)| *span == statement).map_or(StatementFlavor::Other, |(_, flavor)| *flavor))
        .unwrap_or(StatementFlavor::Other)
}

fn statement_at(flavors: &[(Span, StatementFlavor)], offset: usize) -> Option<Span> {
    flavors.iter().find(|(span, _)| span.start <= offset && offset <= span.end).map(|(span, _)| *span)
}

fn depth_before(tokens: &[Token], statement: Span, index: usize) -> i32 {
    let mut depth = 0;
    for token in &tokens[..index.min(tokens.len())] {
        if token.start < statement.start || token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
    }
    depth
}

fn word_is(token: &Token, text: &str) -> bool {
    token.kind == Kind::Word && token.text.eq_ignore_ascii_case(text)
}

fn punct(token: &Token, text: &str) -> bool {
    token.kind == Kind::Punct && token.text == text
}

fn ident(token: &Token) -> bool {
    matches!(token.kind, Kind::Word | Kind::QuotedIdent)
}

/// `(` 前作为关键字构造出现的词；这些词与括号之间保留一个空格。
fn spaced_paren_word(lower: &str) -> bool {
    matches!(
        lower,
        "check"
            | "primary"
            | "unique"
            | "foreign"
            | "key"
            | "references"
            | "include"
            | "exclude"
            | "partition"
            | "inherits"
            | "tablespace"
            | "set"
            | "opclass"
            | "explain"
            | "default"
            | "to"
            | "also"
            | "instead"
            | "conflict"
            | "materialized"
            | "overlaps"
    )
}

/// `(` 前是否是表名/方法名等关系位置，而不是函数调用。
fn relation_paren(tokens: &[Token], flavors: &[(Span, StatementFlavor)], name_index: usize) -> bool {
    let mut probe = name_index;
    loop {
        let Some(dot) = previous_non_ws(tokens, probe) else {
            return false;
        };
        if !punct(&tokens[dot], ".") {
            break;
        }
        let Some(part) = previous_non_ws(tokens, dot) else {
            return false;
        };
        if !ident(&tokens[part]) {
            return false;
        }
        probe = part;
    }
    let Some(before) = previous_non_ws(tokens, probe) else {
        return false;
    };
    if tokens[before].kind != Kind::Word {
        return false;
    }
    let lower = tokens[before].text.to_ascii_lowercase();
    let flavor = flavor_at(flavors, tokens[name_index].start);
    match lower.as_str() {
        "table" | "references" | "using" | "into" => true,
        "exists" | "of" => flavor == StatementFlavor::CreateTable,
        "on" => flavor == StatementFlavor::CreateIndex,
        "by" => flavor == StatementFlavor::CreateTable,
        "as" => {
            let Some(table) = previous_non_ws(tokens, before) else {
                return false;
            };
            ident(&tokens[table]) && previous_non_ws(tokens, table).is_some_and(|word| word_is(&tokens[word], "into"))
        }
        _ => false,
    }
}

/// CTE 名称后的字段列表 `name (a, b) as (` 需要空格。
fn cte_column_paren(tokens: &[Token], index: usize) -> bool {
    if tokens[index].kind != Kind::Word {
        return false;
    }
    if tokens[index].text.eq_ignore_ascii_case("with") || tokens[index].text.eq_ignore_ascii_case("recursive") {
        return false;
    }
    let Some(open) = next_non_ws(tokens, index) else {
        return false;
    };
    if !punct(&tokens[open], "(") {
        return false;
    }
    let Some(close) = matching_paren(tokens, open) else {
        return false;
    };
    let Some(after) = next_non_ws(tokens, close) else {
        return false;
    };
    if !word_is(&tokens[after], "as") {
        return false;
    }
    let Some(after_as) = next_non_ws(tokens, after) else {
        return false;
    };
    if !punct(&tokens[after_as], "(") {
        return false;
    }
    let Some(before) = previous_non_ws(tokens, index) else {
        return false;
    };
    if word_is(&tokens[before], "with") || word_is(&tokens[before], "recursive") {
        return true;
    }
    if !punct(&tokens[before], ",") {
        return false;
    }
    let mut depth = 0i32;
    let mut probe = before;
    while probe > 0 {
        probe -= 1;
        let token = &tokens[probe];
        match token.kind {
            Kind::Punct if token.text == ")" => depth += 1,
            Kind::Punct if token.text == "(" => depth -= 1,
            Kind::Word if depth == 0 && token.text.eq_ignore_ascii_case("with") => return true,
            _ => {}
        }
    }
    false
}

/// 派生表别名后的字段列表 `) t (a, b)` 需要空格，不能当函数调用。
fn alias_column_paren(tokens: &[Token], index: usize) -> bool {
    let token = &tokens[index];
    if !matches!(token.kind, Kind::Word | Kind::QuotedIdent) {
        return false;
    }
    if token.kind == Kind::Word
        && matches!(
            token.text.to_ascii_lowercase().as_str(),
            "over" | "filter" | "within" | "partition" | "group" | "order" | "by" | "using" | "on"
        )
    {
        return false;
    }
    let Some(before) = previous_non_ws(tokens, index) else {
        return false;
    };
    if punct(&tokens[before], ")") {
        return true;
    }
    word_is(&tokens[before], "as") && previous_non_ws(tokens, before).is_some_and(|index| punct(&tokens[index], ")"))
}

/// R39：判断 `(` 应紧贴前一个词（函数/类型调用）还是留一个空格（关键字构造）。
fn paren_hugs(tokens: &[Token], flavors: &[(Span, StatementFlavor)], index: usize) -> Option<bool> {
    let token = &tokens[index];
    if cte_column_paren(tokens, index) || alias_column_paren(tokens, index) {
        return Some(false);
    }
    match token.kind {
        Kind::QuotedIdent => Some(!relation_paren(tokens, flavors, index)),
        Kind::Word => {
            let lower = token.text.to_ascii_lowercase();
            if lower == "over" {
                return Some(true);
            }
            if spaced_paren_word(&lower) || relation_paren(tokens, flavors, index) {
                return Some(false);
            }
            if matches!(lower.as_str(), "left" | "right") {
                return Some(true);
            }
            Some(crate::sql::core::keywords::is_function_name(token.text))
        }
        _ => None,
    }
}

/// R37：`=` 左侧是调用实参开头处的裸名字时，视为命名参数。
fn named_argument(tokens: &[Token], index: usize) -> bool {
    let Some(mut lhs) = previous_non_ws(tokens, index) else {
        return false;
    };
    if !matches!(tokens[lhs].kind, Kind::Word | Kind::QuotedIdent) {
        return false;
    }
    while let Some(dot) = previous_non_ws(tokens, lhs) {
        if !punct(&tokens[dot], ".") {
            break;
        }
        let Some(part) = previous_non_ws(tokens, dot) else {
            break;
        };
        if !matches!(tokens[part].kind, Kind::Word | Kind::QuotedIdent) {
            break;
        }
        lhs = part;
    }
    let Some(before) = previous_non_ws(tokens, lhs) else {
        return false;
    };
    let open = if punct(&tokens[before], "(") {
        before
    } else if punct(&tokens[before], ",") {
        let Some(open) = enclosing_open(tokens, before) else {
            return false;
        };
        open
    } else {
        return false;
    };
    let Some(next) = next_non_ws(tokens, index) else {
        return false;
    };
    if punct(&tokens[next], ")") {
        return false;
    }
    let Some(name) = previous_non_ws(tokens, open) else {
        return false;
    };
    match tokens[name].kind {
        Kind::QuotedIdent => true,
        Kind::Word => {
            let lower = tokens[name].text.to_ascii_lowercase();
            if matches!(lower.as_str(), "with" | "set" | "opclass" | "include") {
                return true;
            }
            if matches!(
                lower.as_str(),
                "check"
                    | "where"
                    | "on"
                    | "having"
                    | "when"
                    | "case"
                    | "and"
                    | "or"
                    | "not"
                    | "select"
                    | "values"
                    | "in"
                    | "exists"
                    | "filter"
                    | "distinct"
                    | "order"
                    | "group"
                    | "primary"
                    | "foreign"
                    | "unique"
                    | "key"
                    | "references"
                    | "exclude"
                    | "partition"
                    | "inherits"
                    | "tablespace"
            ) {
                return false;
            }
            crate::sql::core::keywords::is_function_name(tokens[name].text)
        }
        _ => false,
    }
}

fn enclosing_open(tokens: &[Token], index: usize) -> Option<usize> {
    let mut depth = 0;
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

/// R38：默认形式的省略。
fn default_form_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    let flavors = statement_flavors(tokens, sql);
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Word {
            continue;
        }
        let lower = token.text.to_ascii_lowercase();
        match lower.as_str() {
            "match" => {
                let Some(simple) = next_non_ws(tokens, index) else {
                    continue;
                };
                if word_is(&tokens[simple], "simple") {
                    remove_phrase(tokens, sql, edits, index, simple, "match simple is the default");
                }
            }
            "not" => {
                let Some(deferrable) = next_non_ws(tokens, index) else {
                    continue;
                };
                if !word_is(&tokens[deferrable], "deferrable") {
                    continue;
                }
                let Some(initially) = next_non_ws(tokens, deferrable) else {
                    continue;
                };
                if !word_is(&tokens[initially], "initially") {
                    continue;
                }
                let Some(immediate) = next_non_ws(tokens, initially) else {
                    continue;
                };
                if word_is(&tokens[immediate], "immediate") {
                    remove_phrase(tokens, sql, edits, index, immediate, "not deferrable initially immediate is the default");
                }
            }
            "on" => {
                let Some(commit) = next_non_ws(tokens, index) else {
                    continue;
                };
                if !word_is(&tokens[commit], "commit") {
                    continue;
                }
                let Some(preserve) = next_non_ws(tokens, commit) else {
                    continue;
                };
                if !word_is(&tokens[preserve], "preserve") {
                    continue;
                }
                let Some(rows) = next_non_ws(tokens, preserve) else {
                    continue;
                };
                if word_is(&tokens[rows], "rows") {
                    remove_phrase(tokens, sql, edits, index, rows, "on commit preserve rows is the default");
                }
            }
            "storage" | "compression" => {
                let Some(default) = next_non_ws(tokens, index) else {
                    continue;
                };
                if !word_is(&tokens[default], "default") {
                    continue;
                }
                if previous_non_ws(tokens, index).is_some_and(|previous| word_is(&tokens[previous], "set")) {
                    continue;
                }
                remove_phrase(tokens, sql, edits, index, default, "default column storage is redundant");
            }
            "without" => {
                let Some(oids) = next_non_ws(tokens, index) else {
                    continue;
                };
                if word_is(&tokens[oids], "oids") {
                    remove_phrase(tokens, sql, edits, index, oids, "without oids is the default");
                }
            }
            "with" => {
                let Some(data) = next_non_ws(tokens, index) else {
                    continue;
                };
                if word_is(&tokens[data], "data") && ctas_with_data(tokens, &flavors, index, data) {
                    remove_phrase(tokens, sql, edits, index, data, "with data is the default");
                }
            }
            "null" if column_null_constraint(tokens, &flavors, index) => {
                remove_phrase(tokens, sql, edits, index, index, "explicit null column constraint is redundant");
            }
            _ => {}
        }
    }
}

fn remove_phrase(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>, first: usize, last: usize, message: &'static str) {
    let Some(previous) = previous_non_ws(tokens, first) else {
        return;
    };
    push_gap(edits, sql, token_end(&tokens[previous]), token_end(&tokens[last]), "", TokenRule::RedundantDefault, message);
}

fn ctas_with_data(tokens: &[Token], flavors: &[(Span, StatementFlavor)], with_index: usize, data_index: usize) -> bool {
    let offset = tokens[with_index].start;
    if flavor_at(flavors, offset) != StatementFlavor::CreateTable {
        return false;
    }
    let Some(statement) = statement_at(flavors, offset) else {
        return false;
    };
    if depth_before(tokens, statement, with_index) != 0 {
        return false;
    }
    let has_as = tokens[..with_index]
        .iter()
        .any(|token| token.kind == Kind::Word && token.start >= statement.start && token.text.eq_ignore_ascii_case("as"));
    if !has_as {
        return false;
    }
    match next_non_ws(tokens, data_index) {
        None => true,
        Some(next) => punct(&tokens[next], ";") || tokens[next].start >= statement.end,
    }
}

fn column_null_constraint(tokens: &[Token], flavors: &[(Span, StatementFlavor)], index: usize) -> bool {
    let offset = tokens[index].start;
    let Some(statement) = statement_at(flavors, offset) else {
        return false;
    };
    let depth = depth_before(tokens, statement, index);
    match flavor_at(flavors, offset) {
        StatementFlavor::CreateTable if depth == 1 => {}
        StatementFlavor::AlterTable if depth == 0 => {}
        _ => return false,
    }
    let Some(previous) = previous_non_ws(tokens, index) else {
        return false;
    };
    match tokens[previous].kind {
        Kind::Word => {
            let lower = tokens[previous].text.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "select"
                    | "where"
                    | "and"
                    | "or"
                    | "on"
                    | "having"
                    | "when"
                    | "then"
                    | "else"
                    | "returning"
                    | "values"
                    | "in"
                    | "is"
                    | "not"
                    | "default"
                    | "set"
                    | "as"
                    | "from"
                    | "by"
                    | "order"
                    | "group"
                    | "limit"
                    | "coalesce"
                    | "nullif"
                    | "null"
                    | "constraint"
                    | "cast"
                    | "using"
                    | "into"
                    | "case"
                    | "union"
                    | "intersect"
                    | "except"
            ) {
                return false;
            }
        }
        Kind::QuotedIdent => {}
        Kind::Punct if matches!(tokens[previous].text, ")" | "]") => {}
        _ => return false,
    }
    if let Some(before) = previous_non_ws(tokens, previous)
        && word_is(&tokens[before], "constraint")
    {
        return false;
    }
    match next_non_ws(tokens, index) {
        None => true,
        Some(next) => {
            punct(&tokens[next], ",")
                || punct(&tokens[next], ")")
                || (tokens[next].kind == Kind::Word
                    && matches!(
                        tokens[next].text.to_ascii_lowercase().as_str(),
                        "not" | "default" | "unique" | "primary" | "references" | "check" | "constraint" | "collate" | "storage" | "compression" | "generated"
                    ))
        }
    }
}

/// R35：PostgreSQL 类型字面量改写成强转。
fn typed_literal_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    let mut index = 0;
    while index < tokens.len() {
        if tokens[index].kind != Kind::Word {
            index += 1;
            continue;
        }
        let Some((string_index, type_name)) = typed_literal_at(tokens, sql, index) else {
            index += 1;
            continue;
        };
        if tokens[string_index].start <= token_end(&tokens[index]) {
            index += 1;
            continue;
        }
        if previous_non_ws(tokens, index).is_some_and(|previous| punct(&tokens[previous], ".") || punct(&tokens[previous], "::")) {
            index += 1;
            continue;
        }
        let string = &tokens[string_index];
        let normalized = if type_name.starts_with("interval") { normalize_interval_literal(string.text) } else { None };
        let body = normalized.as_deref().unwrap_or(string.text);
        edits.push(Edit::new(
            Span::new(tokens[index].start, token_end(string)),
            format!("{body}::{type_name}"),
            TokenRule::TypedLiteralCast,
            "postgres typed literal should use a cast",
        ));
        index = string_index + 1;
    }
}

fn typed_literal_at(tokens: &[Token], sql: &str, index: usize) -> Option<(usize, String)> {
    let lower = tokens[index].text.to_ascii_lowercase();
    match lower.as_str() {
        "date" | "timetz" | "timestamptz" | "interval" => literal_after(tokens, index, &lower),
        "time" | "timestamp" => {
            let mut last = index;
            let mut modifier = String::new();
            let next = next_non_ws(tokens, index)?;
            let mut cursor = next;
            if punct(&tokens[next], "(") {
                let close = matching_paren(tokens, next)?;
                modifier = sql[tokens[next].start..token_end(&tokens[close])].to_owned();
                last = close;
                cursor = next_non_ws(tokens, close)?;
            }
            let (name, last) = if word_is(&tokens[cursor], "with") || word_is(&tokens[cursor], "without") {
                let with = word_is(&tokens[cursor], "with");
                let time = next_non_ws(tokens, cursor)?;
                if !word_is(&tokens[time], "time") {
                    return None;
                }
                let zone = next_non_ws(tokens, time)?;
                if !word_is(&tokens[zone], "zone") {
                    return None;
                }
                let name = match (lower.as_str(), with) {
                    ("timestamp", true) => "timestamptz",
                    ("timestamp", false) => "timestamp",
                    (_, true) => "timetz",
                    (_, false) => "time",
                };
                (name, zone)
            } else {
                (lower.as_str(), last)
            };
            let string = next_non_ws(tokens, last)?;
            if tokens[string].kind != Kind::String {
                return None;
            }
            Some((string, format!("{name}{modifier}")))
        }
        _ => None,
    }
}

fn literal_after(tokens: &[Token], type_index: usize, name: &str) -> Option<(usize, String)> {
    let string = next_non_ws(tokens, type_index)?;
    if tokens[string].kind != Kind::String {
        return None;
    }
    Some((string, name.to_owned()))
}

/// R35：`'…'::interval` 里的单位词小写单数。
fn interval_cast_edits(tokens: &[Token], edits: &mut Vec<Edit>) {
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::String {
            continue;
        }
        let Some(cast) = next_non_ws(tokens, index) else {
            continue;
        };
        if !punct(&tokens[cast], "::") {
            continue;
        }
        let Some(ty) = next_non_ws(tokens, cast) else {
            continue;
        };
        if !word_is(&tokens[ty], "interval") {
            continue;
        }
        let Some(normalized) = normalize_interval_literal(token.text) else {
            continue;
        };
        edits.push(Edit::new(span(token), normalized, TokenRule::IntervalUnits, "interval units should be lowercase singular"));
    }
}

fn normalize_interval_literal(text: &str) -> Option<String> {
    let start = text.find('\'')?;
    let end = text.rfind('\'')?;
    if end <= start {
        return None;
    }
    let body = &text[start + 1..end];
    let normalized = normalize_interval_body(body);
    if normalized == body {
        return None;
    }
    Some(format!("{}{}{}", &text[..=start], normalized, &text[end..]))
}

fn normalize_interval_body(body: &str) -> String {
    let trimmed = body.trim_start();
    let bytes = trimmed.as_bytes();
    let iso = matches!(bytes.first(), Some(b'P' | b'p')) && bytes.get(1).is_some_and(u8::is_ascii_digit);
    if iso {
        return body.to_owned();
    }
    let mut out = String::with_capacity(body.len());
    let mut index = 0;
    while index < body.len() {
        let ch = body[index..].chars().next().expect("char boundary");
        if ch.is_ascii_alphabetic() {
            let start = index;
            index += 1;
            while index < body.len() && body.as_bytes()[index].is_ascii_alphabetic() {
                index += 1;
            }
            let word = &body[start..index];
            let lower = word.to_ascii_lowercase();
            let attached = start > 0 && body.as_bytes()[start - 1].is_ascii_digit();
            if attached {
                if let Some(unit) = interval_abbreviation(&lower) {
                    out.push(' ');
                    out.push_str(unit);
                } else if let Some(unit) = interval_unit(&lower) {
                    out.push_str(unit);
                } else {
                    out.push_str(word);
                }
            } else if let Some(unit) = interval_unit(&lower) {
                out.push_str(unit);
            } else {
                out.push_str(word);
            }
        } else {
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    out
}

fn interval_unit(word: &str) -> Option<&'static str> {
    Some(match word {
        "year" | "years" => "year",
        "month" | "months" => "month",
        "week" | "weeks" => "week",
        "day" | "days" => "day",
        "hour" | "hours" | "hr" | "hrs" => "hour",
        "minute" | "minutes" | "min" | "mins" => "minute",
        "second" | "seconds" | "sec" | "secs" => "second",
        "millisecond" | "milliseconds" => "millisecond",
        "microsecond" | "microseconds" => "microsecond",
        "decade" | "decades" => "decade",
        "century" | "centuries" => "century",
        "millennium" | "millenniums" | "millennia" => "millennium",
        "quarter" | "quarters" => "quarter",
        _ => return None,
    })
}

fn interval_abbreviation(word: &str) -> Option<&'static str> {
    Some(match word {
        "y" | "yr" | "yrs" => "year",
        "mon" | "mons" => "month",
        "w" => "week",
        "d" => "day",
        "h" | "hr" | "hrs" => "hour",
        "m" | "min" | "mins" => "minute",
        "s" | "sec" | "secs" => "second",
        "ms" => "millisecond",
        "us" => "microsecond",
        _ => return None,
    })
}

/// R36：类型位置上的类型别名归一。
fn type_alias_edits(tokens: &[Token], sql: &str, edits: &mut Vec<Edit>) {
    let mysql = crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql;
    let flavors = statement_flavors(tokens, sql);
    let mut index = 0;
    while index < tokens.len() {
        if tokens[index].kind != Kind::Word {
            index += 1;
            continue;
        }
        if previous_non_ws(tokens, index).is_some_and(|previous| word_is(&tokens[previous], "collate")) {
            index += 1;
            continue;
        }
        let Some((last, replacement)) = type_alias_at(tokens, sql, index) else {
            index += 1;
            continue;
        };
        if sql[tokens[index].start..token_end(&tokens[last])] == replacement {
            index = last + 1;
            continue;
        }
        if !mysql && next_non_ws(tokens, last).is_some_and(|next| tokens[next].kind == Kind::String) {
            index = last + 1;
            continue;
        }
        if !type_context(tokens, &flavors, index) {
            index += 1;
            continue;
        }
        edits.push(Edit::new(
            Span::new(tokens[index].start, token_end(&tokens[last])),
            replacement,
            TokenRule::CanonicalType,
            "use the canonical type name",
        ));
        index = last + 1;
    }
}

fn type_alias_at(tokens: &[Token], sql: &str, index: usize) -> Option<(usize, String)> {
    let mysql = crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql;
    let lower = tokens[index].text.to_ascii_lowercase();
    if mysql {
        match lower.as_str() {
            "timestamp" | "time" => return mysql_temporal_type_at(tokens, sql, index, &lower),
            "double" => {
                if let Some(next) = next_non_ws(tokens, index)
                    && word_is(&tokens[next], "precision")
                {
                    return Some((next, "double".to_owned()));
                }
                return Some((index, "double".to_owned()));
            }
            "real" | "float" | "boolean" | "int" | "bigint" | "smallint" | "tinyint" | "mediumint" | "bit" | "decimal" | "date" | "datetime" | "year" | "json" | "varchar" | "binary" | "varbinary"
            | "text" | "tinytext" | "mediumtext" | "longtext" | "blob" | "tinyblob" | "mediumblob" | "longblob" | "enum" => return Some((index, lower.clone())),
            "char" => {
                if let Some(next) = next_non_ws(tokens, index)
                    && word_is(&tokens[next], "varying")
                {
                    return Some((next, "varchar".to_owned()));
                }
                return Some((index, "char".to_owned()));
            }
            _ => {}
        }
    }
    match lower.as_str() {
        "int4" | "integer" => Some((index, "int".to_owned())),
        "int8" => Some((index, "bigint".to_owned())),
        "int2" => Some((index, "smallint".to_owned())),
        "bool" => Some((index, "boolean".to_owned())),
        "numeric" => Some((index, "decimal".to_owned())),
        "real" => (!mysql).then(|| (index, "float4".to_owned())),
        "double" => {
            let next = next_non_ws(tokens, index)?;
            word_is(&tokens[next], "precision").then(|| (next, if mysql { "double" } else { "float8" }.to_owned()))
        }
        "character" => {
            let next = next_non_ws(tokens, index);
            if let Some(next) = next {
                if word_is(&tokens[next], "varying") {
                    return Some((next, "varchar".to_owned()));
                }
                if word_is(&tokens[next], "set") || word_is(&tokens[next], "large") {
                    return None;
                }
            }
            character_terminates(tokens, next).then(|| (index, "char".to_owned()))
        }
        "char" => {
            let next = next_non_ws(tokens, index)?;
            word_is(&tokens[next], "varying").then(|| (next, "varchar".to_owned()))
        }
        "timestamp" | "time" => {
            if mysql {
                return None;
            }
            let next = next_non_ws(tokens, index)?;
            let mut modifier = String::new();
            let mut cursor = next;
            if punct(&tokens[next], "(") {
                let close = matching_paren(tokens, next)?;
                let after = next_non_ws(tokens, close)?;
                if !word_is(&tokens[after], "with") && !word_is(&tokens[after], "without") {
                    return None;
                }
                modifier = sql[tokens[next].start..token_end(&tokens[close])].to_owned();
                cursor = after;
            }
            let with = if word_is(&tokens[cursor], "with") {
                true
            } else if word_is(&tokens[cursor], "without") {
                false
            } else {
                return None;
            };
            let time = next_non_ws(tokens, cursor)?;
            if !word_is(&tokens[time], "time") {
                return None;
            }
            let zone = next_non_ws(tokens, time)?;
            if !word_is(&tokens[zone], "zone") {
                return None;
            }
            let name = match (lower.as_str(), with) {
                ("timestamp", true) => "timestamptz",
                ("timestamp", false) => "timestamp",
                (_, true) => "timetz",
                (_, false) => "time",
            };
            Some((zone, format!("{name}{modifier}")))
        }
        _ => None,
    }
}

fn mysql_temporal_type_at(tokens: &[Token], sql: &str, index: usize, lower: &str) -> Option<(usize, String)> {
    let mut last = index;
    let mut modifier = String::new();
    if let Some(next) = next_non_ws(tokens, index)
        && punct(&tokens[next], "(")
    {
        let close = matching_paren(tokens, next)?;
        modifier = sql[tokens[next].start..token_end(&tokens[close])].to_owned();
        last = close;
    }
    if let Some(cursor) = next_non_ws(tokens, last)
        && (word_is(&tokens[cursor], "with") || word_is(&tokens[cursor], "without"))
    {
        let with = word_is(&tokens[cursor], "with");
        if let Some(time) = next_non_ws(tokens, cursor)
            && word_is(&tokens[time], "time")
            && let Some(zone) = next_non_ws(tokens, time)
            && word_is(&tokens[zone], "zone")
        {
            let qualifier = if with { "with" } else { "without" };
            return Some((zone, format!("{lower}{modifier} {qualifier} time zone")));
        }
    }
    Some((last, format!("{lower}{modifier}")))
}

fn character_terminates(tokens: &[Token], next: Option<usize>) -> bool {
    let Some(next) = next else {
        return true;
    };
    let token = &tokens[next];
    if token.kind == Kind::Punct {
        return matches!(token.text, "(" | ")" | "," | "[" | "]" | ";");
    }
    if token.kind != Kind::Word {
        return false;
    }
    matches!(
        token.text.to_ascii_lowercase().as_str(),
        "not" | "null" | "default" | "primary" | "unique" | "references" | "check" | "constraint" | "collate" | "storage" | "compression" | "generated" | "using" | "with" | "array"
    )
}

fn type_context(tokens: &[Token], flavors: &[(Span, StatementFlavor)], index: usize) -> bool {
    if previous_non_ws(tokens, index).is_some_and(|previous| punct(&tokens[previous], "::")) {
        return true;
    }
    if in_cast_type(tokens, index) || in_convert_type(tokens, index) {
        return true;
    }
    if crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql
        && crate::sql::mysql::is_type_word(&tokens[index].text.to_ascii_lowercase())
        && next_non_ws(tokens, index).is_some_and(|next| tokens[next].kind == Kind::String)
    {
        return true;
    }
    match flavor_at(flavors, tokens[index].start) {
        StatementFlavor::CreateTable => in_create_table_column(tokens, flavors, index),
        StatementFlavor::AlterTable => in_alter_type(tokens, index),
        _ => false,
    }
}

fn in_cast_type(tokens: &[Token], index: usize) -> bool {
    let mut depth = 0;
    let mut seen_as = false;
    let mut probe = index;
    while probe > 0 {
        probe -= 1;
        let token = &tokens[probe];
        if token.kind == Kind::Punct {
            if token.text == ")" {
                depth += 1;
            } else if token.text == "(" {
                if depth == 0 {
                    if !seen_as {
                        return false;
                    }
                    let Some(name) = previous_non_ws(tokens, probe) else {
                        return false;
                    };
                    return tokens[name].kind == Kind::Word && (word_is(&tokens[name], "cast") || word_is(&tokens[name], "try_cast"));
                }
                depth -= 1;
            }
        } else if depth == 0 && word_is(token, "as") {
            seen_as = true;
        }
    }
    false
}

fn in_convert_type(tokens: &[Token], index: usize) -> bool {
    let mut depth = 0;
    let mut seen_comma = false;
    let mut probe = index;
    while probe > 0 {
        probe -= 1;
        let token = &tokens[probe];
        if token.kind == Kind::Punct {
            match token.text {
                ")" => depth += 1,
                "(" => {
                    if depth == 0 {
                        if !seen_comma {
                            return false;
                        }
                        let Some(name) = previous_non_ws(tokens, probe) else {
                            return false;
                        };
                        return tokens[name].kind == Kind::Word && word_is(&tokens[name], "convert");
                    }
                    depth -= 1;
                }
                "," if depth == 0 => seen_comma = true,
                _ => {}
            }
        }
    }
    false
}

fn in_create_table_column(tokens: &[Token], flavors: &[(Span, StatementFlavor)], index: usize) -> bool {
    let Some(statement) = statement_at(flavors, tokens[index].start) else {
        return false;
    };
    if depth_before(tokens, statement, index) != 1 {
        return false;
    }
    let Some(name) = previous_non_ws(tokens, index) else {
        return false;
    };
    if !ident(&tokens[name]) {
        return false;
    }
    if tokens[name].kind == Kind::Word && non_type_leader(&tokens[name].text.to_ascii_lowercase()) {
        return false;
    }
    let Some(before) = previous_non_ws(tokens, name) else {
        return false;
    };
    punct(&tokens[before], "(") || punct(&tokens[before], ",")
}

fn in_alter_type(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = previous_non_ws(tokens, index) else {
        return false;
    };
    if word_is(&tokens[previous], "type") {
        return true;
    }
    if !ident(&tokens[previous]) {
        return false;
    }
    if tokens[previous].kind == Kind::Word && matches!(tokens[previous].text.to_ascii_lowercase().as_str(), "column" | "add" | "type" | "rename" | "to" | "set") {
        return false;
    }
    let Some(before) = previous_non_ws(tokens, previous) else {
        return false;
    };
    word_is(&tokens[before], "column") || word_is(&tokens[before], "add") || word_is(&tokens[before], "modify") || word_is(&tokens[before], "change")
}

fn non_type_leader(lower: &str) -> bool {
    matches!(
        lower,
        "all"
            | "and"
            | "as"
            | "between"
            | "by"
            | "case"
            | "cast"
            | "check"
            | "coalesce"
            | "constraint"
            | "cross"
            | "distinct"
            | "else"
            | "except"
            | "exclude"
            | "exists"
            | "foreign"
            | "from"
            | "full"
            | "group"
            | "having"
            | "in"
            | "inner"
            | "intersect"
            | "into"
            | "is"
            | "join"
            | "left"
            | "like"
            | "limit"
            | "not"
            | "null"
            | "nullif"
            | "on"
            | "or"
            | "order"
            | "partition"
            | "primary"
            | "returning"
            | "right"
            | "select"
            | "set"
            | "then"
            | "union"
            | "unique"
            | "using"
            | "values"
            | "when"
            | "where"
            | "with"
    )
}

/// `from` 里缺 `as` 的表别名补上；`select` 里缺 `as` 的字段别名补上。
fn alias_edits(sql: &str, edits: &mut Vec<Edit>) {
    for statement in splitter::statements(sql) {
        let statement_text = &sql[statement.start..statement.end];
        let mut from_ranges = Vec::new();
        for block in splitter::all_statements(statement_text) {
            let block_text = &statement_text[block.start..block.end];
            let block_base = statement.start + block.start;
            for clause in splitter::clause_spans(block_text) {
                let body = &block_text[clause.body_start..clause.body_end];
                let body_base = block_base + clause.body_start;
                if clause.kind == "from" {
                    from_ranges.push(Span::new(body_base, body_base + body.len()));
                }
                if clause.kind == "select" {
                    field_alias_edits(body, sql, body_base, edits);
                }
            }
        }
        table_alias_edits(statement_text, statement.start, &from_ranges, edits);
    }
}

/// 只给 FROM 源里的裸别名补 `as`；别名位置由 sqlparser 给出。
fn table_alias_edits(statement: &str, base: usize, from_ranges: &[Span], edits: &mut Vec<Edit>) {
    if from_ranges.is_empty() {
        return;
    }
    let Some(starts) = crate::sql::astmap::bare_table_alias_starts(statement, crate::sql::lexer::current_dialect()) else {
        return;
    };
    for start in starts {
        let at = base + start;
        if from_ranges.iter().any(|range| range.start <= at && at < range.end) {
            let tight = statement[..start].chars().next_back().is_some_and(|last| !last.is_whitespace());
            let replacement = if tight { " as " } else { "as " };
            edits.push(Edit::new(Span::empty(at), replacement, TokenRule::TableAlias, "table alias needs as"));
        }
    }
}

fn top_level_as_index(tokens: &[Token<'_>]) -> Option<usize> {
    let mut depth = 0i32;
    let mut found = None;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Punct {
            if token.text == "(" {
                depth += 1;
                continue;
            }
            if token.text == ")" {
                depth -= 1;
                continue;
            }
        }
        if depth == 0 && token.kind == Kind::Word && token.text.eq_ignore_ascii_case("as") {
            found = Some(index);
        }
    }
    found
}

fn normalize_alias(text: &str, mysql_string: bool) -> String {
    let content = if mysql_string { Cow::Owned(mysql_string_alias_content(text)) } else { unquote_alias(text) };
    if !content.is_ascii() || !is_bare_alias(&content) || crate::sql::core::keywords::is_reserved_alias(&content) {
        let mysql = crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql;
        let delimiter = if mysql { '`' } else { '"' };
        let mut output = String::with_capacity(content.len() + 2);
        output.push(delimiter);
        for character in content.chars() {
            if character == delimiter {
                output.push(delimiter);
            }
            output.push(character);
        }
        output.push(delimiter);
        output
    } else {
        content.to_ascii_lowercase()
    }
}

fn unquote_alias(text: &str) -> Cow<'_, str> {
    if text.len() >= 2 {
        let bytes = text.as_bytes();
        let quote = bytes[0];
        if quote == bytes[text.len() - 1] && matches!(quote, b'"' | b'`' | b'\'') {
            let quote_char = quote as char;
            let inner = &text[1..text.len() - 1];
            if inner.contains(&format!("{quote_char}{quote_char}")) {
                let mut output = String::with_capacity(inner.len());
                let mut characters = inner.chars().peekable();
                while let Some(character) = characters.next() {
                    output.push(character);
                    if character == quote_char && characters.peek() == Some(&quote_char) {
                        characters.next();
                    }
                }
                return Cow::Owned(output);
            }
            return Cow::Borrowed(inner);
        }
    }
    Cow::Borrowed(text)
}

fn is_bare_alias(text: &str) -> bool {
    let mut characters = text.chars();
    matches!(characters.next(), Some(character) if character.is_ascii_alphabetic() || character == '_') && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn mysql_string_alias_content(text: &str) -> String {
    let bytes = text.as_bytes();
    if bytes.len() < 2 {
        return text.to_owned();
    }
    let quote = bytes[0];
    if quote != bytes[bytes.len() - 1] || !matches!(quote, b'\'' | b'"') {
        return text.to_owned();
    }
    let inner = &text[1..text.len() - 1];
    let mut output = String::with_capacity(inner.len());
    let mut characters = inner.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' {
            match characters.next() {
                Some('0') => output.push('\0'),
                Some('b') => output.push('\u{0008}'),
                Some('n') => output.push('\n'),
                Some('r') => output.push('\r'),
                Some('t') => output.push('\t'),
                Some('Z') => output.push('\u{001a}'),
                Some('\\') => output.push('\\'),
                Some('\'') => output.push('\''),
                Some('"') => output.push('"'),
                Some(next @ ('%' | '_')) => {
                    output.push('\\');
                    output.push(next);
                }
                Some(other) => output.push(other),
                None => output.push('\\'),
            }
        } else if character == quote as char {
            if characters.peek() == Some(&(quote as char)) {
                characters.next();
            }
            output.push(quote as char);
        } else {
            output.push(character);
        }
    }
    output
}

fn mysql_select_modifier(token: &Token<'_>) -> bool {
    token.kind == Kind::Word
        && matches!(
            token.text.to_ascii_lowercase().as_str(),
            "all" | "distinct" | "distinctrow" | "high_priority" | "straight_join" | "sql_small_result" | "sql_big_result" | "sql_buffer_result" | "sql_no_cache" | "sql_cache" | "sql_calc_found_rows"
        )
}

fn field_alias_edits(body: &str, sql: &str, base: usize, edits: &mut Vec<Edit>) {
    let mysql = crate::sql::lexer::current_dialect() == crate::sql::parse::Dialect::Mysql;
    for element in comma_spans(body) {
        let element_text = &body[element.start..element.end];
        let mut tokens: Vec<Token> = tokens(element_text).into_iter().filter(|token| token.kind != Kind::Whitespace).collect();
        if tokens.is_empty() {
            continue;
        }
        if mysql {
            let modifiers = tokens.iter().take_while(|token| mysql_select_modifier(token)).count();
            tokens.drain(..modifiers);
            if tokens.is_empty() {
                continue;
            }
        }
        if tokens.iter().any(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case("into")) {
            continue;
        }
        // `IS JSON OBJECT` 的 OBJECT 是类型修饰，不是字段别名。
        if tokens.iter().any(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case("is"))
            && tokens.iter().any(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let trailing_ddl = tokens
            .iter()
            .any(|token| token.kind == Kind::Word && matches!(token.text.to_ascii_lowercase().as_str(), "with" | "without" | "tablespace" | "using"))
            || tokens
                .windows(2)
                .any(|pair| pair[0].kind == Kind::Word && pair[0].text.eq_ignore_ascii_case("on") && pair[1].kind == Kind::Word && pair[1].text.eq_ignore_ascii_case("commit"));
        if trailing_ddl {
            continue;
        }
        if let Some(as_index) = top_level_as_index(&tokens) {
            if as_index + 2 == tokens.len() {
                let alias = &tokens[as_index + 1];
                if matches!(alias.kind, Kind::Word | Kind::QuotedIdent) || (mysql && alias.kind == Kind::String && matches!(alias.text.as_bytes().first(), Some(b'"' | b'\''))) {
                    let normalized = normalize_alias(alias.text, mysql && alias.kind == Kind::String);
                    if normalized != alias.text {
                        let start = base + element.start + alias.start;
                        edits.push(Edit::new(
                            Span::new(start, start + alias.text.len()),
                            normalized,
                            TokenRule::QuotedFieldAlias,
                            "field alias should be normalized",
                        ));
                    }
                }
            }
            continue;
        }
        let has_as = tokens.iter().any(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case("as"));
        if has_as {
            continue;
        }
        let Some(last) = tokens.last() else {
            continue;
        };
        if last.kind != Kind::Word {
            continue;
        }
        let lower = last.text.to_ascii_lowercase();
        if matches!(lower.as_str(), "end" | "null" | "true" | "false" | "distinct" | "all" | "unknown") {
            continue;
        }
        let Some(previous) = tokens.len().checked_sub(2).map(|index| &tokens[index]) else {
            continue;
        };
        let value_end = match previous.kind {
            Kind::Word | Kind::Number | Kind::String | Kind::QuotedIdent => true,
            Kind::Punct => previous.text == ")",
            _ => false,
        };
        if !value_end {
            continue;
        }
        if previous.kind == Kind::Word
            && matches!(
                (previous.text.to_ascii_lowercase().as_str(), lower.as_str()),
                ("character", "varying") | ("char", "varying") | ("double", "precision") | ("time", "zone")
            )
        {
            continue;
        }
        if previous.kind == Kind::Word && matches!(previous.text.to_ascii_lowercase().as_str(), "distinct" | "all") {
            continue;
        }
        let _ = sql;
        let start = base + element.start + last.start;
        let replacement = format!("as {}", normalize_alias(last.text, false));
        edits.push(Edit::new(Span::new(start, start + last.text.len()), replacement, TokenRule::FieldAlias, "field alias needs as"));
    }
}

/// 独立 `case` 补括号（函数实参内的不加）。
fn case_paren_edits(sql: &str, edits: &mut Vec<Edit>) {
    let functions = crate::sql::core::spans::function_paren_spans(sql);
    let cases = crate::sql::core::spans::outermost(crate::sql::core::spans::case_spans(sql));
    for case in cases {
        if functions.iter().any(|span| span.start <= case.start && case.end <= span.end) {
            continue;
        }
        let before = sql[..case.start].trim_end();
        let after = sql[case.end..].trim_start();
        if before.ends_with('(') && after.starts_with(')') {
            continue;
        }
        edits.push(Edit::new(Span::empty(case.start), "(", TokenRule::CaseParentheses, "standalone case should be parenthesized"));
        edits.push(Edit::new(Span::empty(case.end), ")", TokenRule::CaseParentheses, "standalone case should be parenthesized"));
    }
}

fn push_gap(edits: &mut Vec<Edit>, sql: &str, start: usize, end: usize, replacement: &'static str, rule: TokenRule, message: &'static str) {
    if start > end || end > sql.len() {
        return;
    }
    let gap = &sql[start..end];
    if gap.contains('\n') || gap == replacement {
        return;
    }
    edits.push(Edit::new(Span::new(start, end), replacement, rule, message));
}

fn span(token: &Token) -> Span {
    Span::new(token.start, token_end(token))
}

fn token_end(token: &Token) -> usize {
    token.start + token.text.len()
}

fn previous_non_ws(tokens: &[Token], index: usize) -> Option<usize> {
    let mut probe = index;
    while probe > 0 {
        probe -= 1;
        if tokens[probe].kind != Kind::Whitespace {
            return Some(probe);
        }
    }
    None
}

fn next_non_ws(tokens: &[Token], index: usize) -> Option<usize> {
    let mut probe = index + 1;
    while probe < tokens.len() {
        if tokens[probe].kind != Kind::Whitespace {
            return Some(probe);
        }
        probe += 1;
    }
    None
}

fn matching_paren(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        if token.kind != Kind::Punct {
            continue;
        }
        if token.text == "(" {
            depth += 1;
        } else if token.text == ")" {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// 简单标识符（可带 `.` 限定）；返回下一个 token 下标与结束字节。
fn simple_identifier(tokens: &[Token], start: usize) -> Option<(usize, usize)> {
    let first = tokens.get(start)?;
    if !matches!(first.kind, Kind::Word | Kind::QuotedIdent) {
        return None;
    }
    let mut end = token_end(first);
    let mut index = start;
    while let Some(dot) = next_non_ws(tokens, index) {
        if tokens[dot].kind != Kind::Punct || tokens[dot].text != "." {
            break;
        }
        let Some(part) = next_non_ws(tokens, dot) else {
            break;
        };
        if !matches!(tokens[part].kind, Kind::Word | Kind::QuotedIdent) {
            break;
        }
        end = token_end(&tokens[part]);
        index = part;
    }
    Some((index + 1, end))
}

/// 深度 0 逗号切出的元素区间。
fn comma_spans(body: &str) -> Vec<Span> {
    let masked = crate::sql::lexer::mask(body);
    let bytes = masked.as_bytes();
    let mut spans = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        match *byte {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                push_trimmed(body, start, index, &mut spans);
                start = index + 1;
            }
            _ => {}
        }
    }
    push_trimmed(body, start, body.len(), &mut spans);
    spans
}

fn push_trimmed(body: &str, start: usize, end: usize, spans: &mut Vec<Span>) {
    let piece = &body[start..end];
    let leading = piece.len() - piece.trim_start().len();
    let trailing = piece.trim_end().len();
    if trailing > leading {
        spans.push(Span::new(start + leading, start + trailing));
    }
}

/// 需要加括号的条件区间。
fn condition_wraps(sql: &str) -> Vec<Wrap> {
    let mut wraps = Vec::new();
    for statement in splitter::statements(sql) {
        let statement_text = &sql[statement.start..statement.end];
        for block in splitter::all_statements(statement_text) {
            let block_text = &statement_text[block.start..block.end];
            let base = statement.start + block.start;
            for clause in splitter::clause_spans(block_text) {
                if !matches!(clause.kind, "where" | "having" | "from") {
                    continue;
                }
                let body = &block_text[clause.body_start..clause.body_end];
                let body_base = base + clause.body_start;
                if clause.kind == "from" {
                    collect_on(body, body_base, &mut wraps);
                } else {
                    collect_list(body, body_base, &mut wraps);
                }
            }
            collect_case_whens(block_text, base, &mut wraps);
        }
    }
    wraps.sort();
    wraps.dedup();
    wraps
}

/// 条件列表：逐个条件处理，嵌套布尔组递归。
fn collect_list(body: &str, base: usize, wraps: &mut Vec<Wrap>) {
    for condition in splitter::condition_spans(body) {
        let text = &body[condition.start..condition.end];
        for group in splitter::boolean_group_spans(text) {
            collect_list(&text[group.start..group.end], base + condition.start + group.start, wraps);
        }
        if (has_top_level_between(text) || has_top_level_distinct_from(text)) && !is_wrapped(text) {
            wraps.push(Wrap { start: base + condition.start, end: base + condition.end });
        }
    }
}

/// `from` 里每个 `on` 的条件列表。
fn collect_on(body: &str, base: usize, wraps: &mut Vec<Wrap>) {
    let tokens = tokens(body);
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        if token.kind != Kind::Word || !token.text.eq_ignore_ascii_case("on") {
            index += 1;
            continue;
        }
        let start = token_end(&token);
        let mut end = body.len();
        let mut depth = 0;
        for next in &tokens[index + 1..] {
            match next.kind {
                Kind::Punct if next.text == "(" => depth += 1,
                Kind::Punct if next.text == ")" => depth -= 1,
                Kind::Punct if next.text == "," && depth == 0 => {
                    end = next.start;
                    break;
                }
                Kind::Word if depth == 0 && matches!(next.text.to_ascii_lowercase().as_str(), "join" | "left" | "right" | "full" | "inner" | "cross" | "natural") => {
                    end = next.start;
                    break;
                }
                _ => {}
            }
        }
        if end > start {
            collect_list(&body[start..end], base + start, wraps);
        }
        index += 1;
    }
}

/// `case … end` 里每个 `when` 的条件列表。
fn collect_case_whens(block: &str, base: usize, wraps: &mut Vec<Wrap>) {
    let tokens = tokens(block);
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Word || !token.text.eq_ignore_ascii_case("case") {
            continue;
        }
        let mut nesting = 1;
        let mut end = None;
        for next in &tokens[index + 1..] {
            if next.kind == Kind::Word && next.text.eq_ignore_ascii_case("case") {
                nesting += 1;
            } else if next.kind == Kind::Word && next.text.eq_ignore_ascii_case("end") {
                nesting -= 1;
                if nesting == 0 {
                    end = Some(token_end(next));
                    break;
                }
            }
        }
        let Some(end) = end else {
            continue;
        };
        let mut nesting = 0;
        let mut when_start = None;
        for next in &tokens[index..] {
            if next.start >= end {
                break;
            }
            if next.kind != Kind::Word {
                continue;
            }
            let lower = next.text.to_ascii_lowercase();
            if lower == "case" {
                nesting += 1;
            } else if lower == "end" {
                nesting -= 1;
            } else if nesting == 1 && lower == "when" {
                when_start = Some(token_end(next));
            } else if nesting == 1
                && lower == "then"
                && let Some(start) = when_start.take()
                && next.start > start
            {
                collect_list(&block[start..next.start], base + start, wraps);
            }
        }
    }
}

/// 条件里是否有深度 0 的 `between`。
fn has_top_level_between(condition: &str) -> bool {
    let masked = crate::sql::lexer::mask(condition);
    let bytes = masked.as_bytes();
    let lower = masked.to_ascii_lowercase();
    let mut depth = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth == 0 && (index == 0 || !is_word(bytes[index - 1])) && lower.get(index..).is_some_and(|rest| rest.starts_with("between")) {
            return true;
        }
        index += 1;
    }
    false
}

/// 条件里是否有深度 0 的 `is [not] distinct from`。
fn has_top_level_distinct_from(condition: &str) -> bool {
    let tokens = tokens(condition);
    let mut depth = 0i32;
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Punct if token.text == "(" => depth += 1,
            Kind::Punct if token.text == ")" => depth -= 1,
            Kind::Word if depth == 0 && token.text.eq_ignore_ascii_case("from") => {
                let previous = tokens[..index].iter().rev().find(|previous| !matches!(previous.kind, Kind::Whitespace | Kind::Comment));
                if previous.is_some_and(|previous| previous.kind == Kind::Word && previous.text.eq_ignore_ascii_case("distinct")) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// 条件是否已经被一对完整括号包住。
fn is_wrapped(condition: &str) -> bool {
    let trimmed = condition.trim();
    if !(trimmed.starts_with('(') && trimmed.ends_with(')')) {
        return false;
    }
    let masked = crate::sql::lexer::mask(trimmed);
    let bytes = masked.as_bytes();
    let mut depth = 0;
    for (index, byte) in bytes.iter().enumerate() {
        match *byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 && index + 1 != bytes.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::{TokenRule, changes};
    use crate::sql::rules::Changes;
    use oh_my_lint_lib_core::span::Span;

    fn normalized(sql: &str) -> String {
        crate::sql::token::normalize(sql)
    }

    fn assert_fixed(sql: &str, expected: &str) {
        let fixed = normalized(sql);
        assert_eq!(fixed, expected);
        assert_eq!(normalized(&fixed), fixed);
    }

    fn traced(original: &str, rendered: &str) -> Vec<(&'static str, Span)> {
        let mut trace = Changes::new(true);
        changes(original, rendered, &mut trace);
        trace.into_entries().map(|change| (change.doc.code, change.span)).collect()
    }

    #[test]
    fn token_catalog_examples_match_the_edit_producers() {
        for doc in TokenRule::DOCS {
            assert!(super::issues(doc.before).iter().any(|issue| issue.rule == doc), "{}", doc.code);
            if doc == TokenRule::NullsAfterDirection.doc() {
                // This describes the edit itself; an overlapping default omission takes precedence.
                assert!(
                    super::edits(doc.before, &super::tokens(doc.before))
                        .iter()
                        .any(|edit| { edit.rule.doc() == doc && format!("{}{}{}", &doc.before[..edit.span.start], edit.replacement, &doc.before[edit.span.end..]) == doc.after })
                );
            } else {
                assert_fixed(doc.before, doc.after);
                assert!(traced(doc.before, doc.after).iter().any(|&(code, _)| code == doc.code), "{}", doc.code);
            }
        }
    }

    #[test]
    fn token_trace_keeps_only_lasting_gaps() {
        let original = "UPDATE t SET a    =1, wider =2;";
        let rendered = "update t\nset\n    a    = 1,\n    wider = 2;";
        let fixed_gaps: Vec<_> = traced(original, rendered)
            .into_iter()
            .filter_map(|(code, span)| (code == TokenRule::BinarySpacing.code()).then_some(span))
            .collect();
        let first = original.find("=1").unwrap() + 1;
        let last = original.find("=2").unwrap() + 1;
        assert_eq!(fixed_gaps, [Span::empty(last), Span::empty(first)]);

        let original = "SELECT f  (1);";
        let rendered = "select f  (1);";
        assert_eq!(traced(original, rendered), [(TokenRule::LowercaseWords.code(), Span::new(0, 6))]);
    }

    #[test]
    fn token_trace_prefers_lasting_semantic_edits_to_shadowed_edits() {
        let original = "create table t (a INTEGER NULL);";
        let rendered = "create table t (a int);";
        let start = original.find("INTEGER").unwrap();
        let end = original.find(')').unwrap();
        assert_eq!(
            traced(original, rendered),
            [
                (TokenRule::RedundantDefault.code(), Span::new(start + "INTEGER".len(), end)),
                (TokenRule::CanonicalType.code(), Span::new(start, start + "INTEGER".len()))
            ]
        );

        let original = "select 1 where not a=1;";
        let rendered = "select 1 where a != 1;";
        assert_eq!(
            traced(original, rendered),
            [(TokenRule::NativeNegation.code(), Span::new(original.find("not").unwrap(), original.len() - 1))]
        );

        let original = "select 1 where not A=1;";
        let rendered = "select 1 where a != 1;";
        let messages: Vec<_> = super::issues_applied(original, rendered).into_iter().map(|issue| issue.message).collect();
        assert_eq!(messages, ["keywords and bare identifiers should be lowercase", "use != instead of not ... = ..."]);
    }

    #[test]
    fn token_trace_is_empty_for_disabled_or_unchanged_edits() {
        let mut trace = Changes::new(false);
        changes("SELECT 1;", "select 1;", &mut trace);
        assert!(trace.into_entries().next().is_none());
        assert!(traced("SELECT 1;", "SELECT 1;").is_empty());
    }

    #[test]
    fn skips_into_targets_and_unknown_predicates() {
        assert_fixed("SELECT foo, bar INTO baz FROM qux;", "select foo, bar into baz from qux;");
        assert_fixed("SELECT TRUE IS NOT UNKNOWN;", "select true is not unknown;");
    }

    #[test]
    fn wraps_between_condition() {
        assert_fixed("select a from t where x between 1 and 2", "select a from t where (x between 1 and 2)");
    }

    #[test]
    fn wraps_between_with_nested_and_in_subqueries() {
        assert_fixed(
            "select a from t where d between (select x from u where p = 1 and q = 2) and (select y from u)",
            "select a from t where (d between (select x from u where p = 1 and q = 2) and (select y from u))",
        );
    }

    #[test]
    fn wraps_distinct_from_condition() {
        assert_fixed("select a from t where a = 1 and b is distinct from 'x'", "select a from t where a = 1 and (b is distinct from 'x')");
        assert_fixed("select a from t where b is not distinct from 'x'", "select a from t where (b is not distinct from 'x')");
    }

    #[test]
    fn leaves_wrapped_condition_alone() {
        let sql = "select a from t where (x between 1 and 2)";
        assert_eq!(normalized(sql), sql);
    }

    #[test]
    fn wraps_only_the_between_condition_inline() {
        assert_fixed("select a from t where a = 1 and b between 2 and 3", "select a from t where a = 1 and (b between 2 and 3)");
    }

    #[test]
    fn wraps_inside_boolean_group() {
        assert_fixed("select a from t where (a = 1 or b between 2 and 3)", "select a from t where (a = 1 or (b between 2 and 3))");
    }

    #[test]
    fn wraps_case_when_condition() {
        assert_fixed(
            "select (case when x between 1 and 2 then 1 else 0 end) as f from t",
            "select (case when (x between 1 and 2) then 1 else 0 end) as f from t",
        );
    }

    #[test]
    fn wraps_on_condition() {
        assert_fixed(
            "select a from t left join u on a between 1 and 2 and b = 3",
            "select a from t left join u on (a between 1 and 2) and b = 3",
        );
    }

    #[test]
    fn ignores_select_value() {
        let sql = "select x between 1 and 2 as f from t";
        assert_eq!(normalized(sql), sql);
    }

    #[test]
    fn reports_issues_once() {
        let issues = crate::sql::token::issues("select a from t where x between 1 and 2");
        assert_eq!(issues.len(), 2);
        assert!(
            issues
                .iter()
                .all(|issue| issue.rule == TokenRule::ConditionParentheses.doc() && issue.message == "ambiguous condition should be parenthesized")
        );
    }

    #[test]
    fn lowercases_words_and_keeps_literals() {
        assert_fixed("SELECT A, 'Keep Me' AS B FROM T", "select a, 'Keep Me' as b from t");
    }

    #[test]
    fn rewrites_symbols_and_spacing() {
        assert_fixed("select a,b from t where x<>y", "select a, b from t where x != y");
        assert_fixed("select a from t;", "select a from t;");
        assert_fixed("select a from t;   ", "select a from t;");
    }

    #[test]
    fn hugs_json_operators() {
        assert_fixed("select a -> 'x' ->> 'y' from t", "select a->'x'->>'y' from t");
        assert_fixed("select menu_config -> 'custom' -> 0 ->> 'router' from t", "select menu_config->'custom'->0->>'router' from t");
    }

    #[test]
    fn spaces_insert_target_and_conflict() {
        assert_fixed(
            "INSERT INTO t AS d(did, name) VALUES(1, 'x') ON CONFLICT(did) DO NOTHING",
            "insert into t as d (did, name) values (1, 'x') on conflict (did) do nothing",
        );
    }

    #[test]
    fn spaces_cte_column_lists() {
        assert_fixed("WITH RECURSIVE t(n) AS (SELECT 1) SELECT * FROM t", "with recursive t (n) as (select 1) select * from t");
    }

    #[test]
    fn keeps_function_name_hugging_after_cte() {
        assert_fixed("with x as (select 1) select a, round(b, 2) as r from t", "with x as (select 1) select a, round(b, 2) as r from t");
    }

    #[test]
    fn hugs_function_parentheses() {
        assert_fixed("select count (*) from t group by rollup (a, b)", "select count(*) from t group by rollup(a, b)");
    }

    #[test]
    fn trims_parenthesis_padding() {
        assert_fixed("select count( * ) from t;", "select count(*) from t;");
        assert_fixed("select ( 1 + 2 ) from t;", "select (1 + 2) from t;");
        assert_fixed("select f( ) from t;", "select f() from t;");
        assert_fixed("select a from t where a in( 1, 2 );", "select a from t where a in (1, 2);");
        let multiline = "select (\n    1 + 2\n) from t;";
        assert_eq!(normalized(multiline), multiline);
        assert_eq!(normalized("select '( x )' from t"), "select '( x )' from t");
        assert_eq!(normalized("select \"( x )\" from t"), "select \"( x )\" from t");
        assert!(
            traced("select count( * ) from t;", "select count(*) from t;")
                .iter()
                .any(|&(code, _)| code == TokenRule::ParenthesisPadding.code())
        );
    }

    #[test]
    fn removes_outer_and_asc() {
        assert_fixed(
            "select a from t left outer join u on t.id = u.id order by a asc",
            "select a from t left join u on t.id = u.id order by a",
        );
    }

    #[test]
    fn rewrites_distinct_call() {
        assert_fixed("select distinct(a) from t", "select distinct a from t");
    }

    #[test]
    fn rewrites_not_equals() {
        assert_fixed("select a from t where not b = 1", "select a from t where b != 1");
        assert_fixed("select a from t where not b = any(select c from u)", "select a from t where not b = any(select c from u)");
    }

    #[test]
    fn rewrites_not_is_null() {
        assert_fixed("select a from t where not b is null", "select a from t where b is not null");
    }

    #[test]
    fn adds_field_alias_as() {
        assert_fixed("select sum(a) total from t", "select sum(a) as total from t");
        assert_fixed("select a b from t", "select a as b from t");
        assert_fixed("select distinct a from t", "select distinct a from t");
    }

    #[test]
    fn quotes_field_aliases() {
        assert_fixed("select a as \"Foo\" from t", "select a as foo from t");
        assert_fixed("select a as Foo from t", "select a as foo from t");
        assert_fixed("select a as 中文 from t", "select a as \"中文\" from t");
        assert_fixed("select a as \"中文\" from t", "select a as \"中文\" from t");
        assert_fixed("select a as \"上架SKU总数\" from t", "select a as \"上架SKU总数\" from t");
        assert_fixed("select a as \"select\" from t", "select a as \"select\" from t");
        assert_fixed("select a as \"update\" from t", "select a as \"update\" from t");
        assert_fixed("select a as \"create\" from t", "select a as \"create\" from t");
        assert_fixed("select a as \"table\" from t", "select a as \"table\" from t");
        assert_fixed("select a as size from t", "select a as size from t");
        use crate::sql::lexer::with_dialect;
        use crate::sql::parse::Dialect;
        with_dialect(Dialect::Mysql, || {
            assert_eq!(normalized("select a as `Foo` from t"), "select a as foo from t");
            assert_eq!(normalized("select a as \"Foo\" from t"), "select a as foo from t");
            assert_eq!(normalized("select a as 'Foo' from t"), "select a as foo from t");
            assert_eq!(normalized("select a as 中文 from t"), "select a as `中文` from t");
            assert_eq!(normalized("select a as \"中文\" from t"), "select a as `中文` from t");
            assert_eq!(normalized("select distinct a b from t"), "select distinct a as b from t");
            assert_eq!(normalized("select sql_calc_found_rows a b from t"), "select sql_calc_found_rows a as b from t");
            assert_eq!(normalized("select a as `select` from t"), "select a as `select` from t");
            assert_eq!(normalized("select a as `update` from t"), "select a as `update` from t");
            assert_eq!(normalized("select a as `create` from t"), "select a as `create` from t");
            assert_eq!(normalized("select a as `table` from t"), "select a as `table` from t");
            assert_eq!(normalized("select a as 'it\\'s' from t"), "select a as `it's` from t");
            assert_eq!(normalized("select a as size from t"), "select a as size from t");
            assert_eq!(
                normalized("SELECT Date, Time, Year, Json, Engine, Charset, Session, Start, Modify, After, Temporary FROM Date"),
                "select Date, Time, Year, Json, Engine, Charset, Session, Start, Modify, After, Temporary from Date"
            );
            assert_eq!(normalized("CREATE TABLE Date (Time Date)"), "create table Date (Time date)");
            assert_eq!(normalized("SELECT a FROM t LIMIT 1 OFFSET 2"), "select a from t limit 1 offset 2");
            assert_eq!(normalized("SELECT 1 DIV 2, 1 XOR 2, 1 REGEXP 'x', 1 RLIKE 'y'"), "select 1 div 2, 1 xor 2, 1 regexp 'x', 1 rlike 'y'");
            assert_eq!(normalized("SELECT ROLLUP, WINDOW, LATERAL FROM t"), "select rollup, window, lateral from t");
            assert_eq!(normalized("SELECT 1 INTERSECT SELECT 2 EXCEPT SELECT 3"), "select 1 intersect select 2 except select 3");
            assert_eq!(normalized("SELECT CONVERT(1, CHAR) FROM t"), "select convert(1, char) from t");
            assert_eq!(normalized("SET SESSION group_concat_max_len = 102400"), "set session group_concat_max_len = 102400");
            assert_eq!(
                normalized("CREATE TEMPORARY TABLE Temporary (Engine INT) ENGINE=InnoDB"),
                "create temporary table Temporary (Engine int) engine = InnoDB"
            );
        });
    }

    #[test]
    fn adds_table_alias_as() {
        assert_fixed("select a from t x, (select 1) y", "select a from t as x, (select 1) as y");
        assert_fixed("select a from t as x, (select 1) as y", "select a from t as x, (select 1) as y");
        assert_fixed("select a from (select 1)x", "select a from (select 1) as x");
    }

    #[test]
    fn parenthesizes_standalone_case() {
        assert_fixed("select case when a = 1 then 1 else 0 end as f from t", "select (case when a = 1 then 1 else 0 end) as f from t");
        assert_fixed("select sum(case when a = 1 then 1 else 0 end) as f from t", "select sum(case when a = 1 then 1 else 0 end) as f from t");
    }

    #[test]
    fn rewrites_pg_typed_literals() {
        assert_fixed(
            "SELECT DATE '2020-01-01' AS d, TIME '12:30' AS t, TIMESTAMP WITH TIME ZONE '2020-01-01 00:00' AS z",
            "select '2020-01-01'::date as d, '12:30'::time as t, '2020-01-01 00:00'::timestamptz as z",
        );
        assert_fixed(
            "select timestamptz '2020-01-01 00:00', interval '8 HOURS'",
            "select '2020-01-01 00:00'::timestamptz, '8 hour'::interval",
        );
        assert_fixed("select timestamp(3) with time zone '2020-01-01'", "select '2020-01-01'::timestamptz(3)");
    }

    #[test]
    fn typed_literals_are_postgres_only() {
        use crate::sql::lexer::with_dialect;
        use crate::sql::parse::Dialect;

        with_dialect(Dialect::Mysql, || {
            assert_eq!(normalized("SELECT DATE '2020-01-01'"), "select date '2020-01-01'");
            assert_eq!(normalized("select interval '8 HOURS'"), "select interval '8 HOURS'");
            assert_eq!(normalized("select '3S'::interval"), "select '3S'::interval");
        });
        with_dialect(Dialect::Postgres, || {
            assert_eq!(normalized("SELECT DATE '2020-01-01'"), "select '2020-01-01'::date");
            assert_eq!(normalized("select interval '8 HOURS'"), "select '8 hour'::interval");
        });
    }

    #[test]
    fn mysql_keeps_pg_only_type_names_and_null_constraint() {
        use crate::sql::lexer::with_dialect;
        use crate::sql::parse::Dialect;

        with_dialect(Dialect::Mysql, || {
            assert_eq!(
                normalized("create table t (a INTEGER, b REAL, c DOUBLE PRECISION, d NUMERIC(10, 2), e BOOL, f TIMESTAMP WITH TIME ZONE)"),
                "create table t (a int, b real, c double, d decimal(10, 2), e boolean, f timestamp with time zone)"
            );
            assert_eq!(normalized("create table t (a timestamp null, b int null)"), "create table t (a timestamp, b int)");
            assert_eq!(normalized("SELECT SQL_CALC_FOUND_ROWS a FROM t"), "select sql_calc_found_rows a from t");
            assert_eq!(normalized("SELECT Foo AS Bar FROM MyTable"), "select Foo as bar from MyTable");
            assert_eq!(normalized("SET @STORE_ID = NULL"), "set @store_id = null");
            assert_eq!(normalized("select a from t inner join u on t.id = u.id"), "select a from t join u on t.id = u.id");
        });
        with_dialect(Dialect::Postgres, || {
            assert_eq!(
                normalized("create table t (a real, b double precision, c timestamp with time zone, d int null)"),
                "create table t (a float4, b float8, c timestamptz, d int)"
            );
        });
    }

    #[test]
    fn normalizes_interval_units() {
        assert_fixed("select interval '1 HOUR 2 MINUTES'", "select '1 hour 2 minute'::interval");
        assert_fixed("select '3S'::interval", "select '3 second'::interval");
        assert_fixed("select interval '1 day 2 HOURS'", "select '1 day 2 hour'::interval");
        assert_fixed("select interval 'P1D'", "select 'P1D'::interval");
    }

    #[test]
    fn preserves_literals_and_quoted_identifiers() {
        let sql = "select 'Luso Films' as title, \"C\" as c from films";
        assert_eq!(normalized(sql), sql);
        assert_eq!(normalized("select '8 HOURS' as x"), "select '8 HOURS' as x");
    }

    #[test]
    fn canonicalizes_type_aliases() {
        assert_fixed(
            "create table t (a integer primary key, b int8, c bool, d numeric(10, 2), e real, f double precision, g timestamp with time zone, h character varying(20), i character)",
            "create table t (a int primary key, b bigint, c boolean, d decimal(10, 2), e float4, f float8, g timestamptz, h varchar(20), i char)",
        );
        assert_fixed("create table t (a timestamp(3), b numeric (10, 2))", "create table t (a timestamp(3), b decimal(10, 2))");
        assert_fixed(
            "select a::int4, cast(b as double precision), c::character varying, d::timestamp without time zone, e::time with time zone from t",
            "select a::int, cast(b as float8), c::varchar, d::timestamp, e::timetz from t",
        );
    }

    #[test]
    fn keeps_collation_names() {
        assert_fixed("create table t (a text collate numeric, b numeric)", "create table t (a text collate numeric, b decimal)");
        assert_fixed("select a from t order by a collate numeric", "select a from t order by a collate numeric");
    }

    #[test]
    fn keeps_calls_named_like_types() {
        assert_fixed("select varchar(a), numeric(b), int4(c) from t", "select varchar(a), numeric(b), int4(c) from t");
    }

    #[test]
    fn keeps_distinct_constraint_parens() {
        assert_fixed("create table t (fld int, unique nulls not distinct (fld))", "create table t (fld int, unique nulls not distinct (fld))");
        assert_fixed("create unique index i on t (fld) nulls not distinct", "create unique index i on t (fld) nulls not distinct");
        assert_fixed("select distinct(a) from t", "select distinct a from t");
    }

    #[test]
    fn hugs_named_arguments() {
        assert_fixed("create table t (a int) with (fillfactor = 70)", "create table t (a int) with (fillfactor=70)");
        assert_fixed("alter table t set (parameter_1 = 'value')", "alter table t set (parameter_1='value')");
        assert_fixed("select foo(a = 1, b = 2) from t", "select foo(a=1, b=2) from t");
        assert_fixed("alter table t set (opt1, opt2=5, ns.opt5=6, opt7=asc)", "alter table t set (opt1, opt2=5, ns.opt5=6, opt7=asc)");
        assert_fixed("alter table t set (opt1, opt2 = 5, ns.opt5 = 6, opt7 = asc)", "alter table t set (opt1, opt2=5, ns.opt5=6, opt7=asc)");
        assert_fixed("create table t (a int) with (arg1=3, arg5='str')", "create table t (a int) with (arg1=3, arg5='str')");
        assert_fixed("select a from t where t.a = 1", "select a from t where t.a = 1");
        assert_fixed("select a from t where a = 1 and b = 2", "select a from t where a = 1 and b = 2");
    }

    #[test]
    fn spaces_keyword_parentheses_and_hugs_calls() {
        assert_fixed("select count ( * ) from t;", "select count(*) from t;");
        assert_fixed("select a from t where a in( 1, 2, 3 );", "select a from t where a in (1, 2, 3);");
        assert_fixed("select a from t where a in(1, 2, 3)", "select a from t where a in (1, 2, 3)");
        assert_fixed(
            "create table t (a int check(a > 0), unique(a), b varchar (10))",
            "create table t (a int check (a > 0), unique (a), b varchar(10))",
        );
        assert_fixed(
            "create table t (a int, primary key(a), foreign key(a) references u(a))",
            "create table t (a int, primary key (a), foreign key (a) references u (a))",
        );
        assert_fixed("create index i on t using gin(a) include(b)", "create index i on t using gin (a) include (b)");
        assert_fixed("explain(analyze true, buffers false) select 1", "explain (analyze true, buffers false) select 1");
        assert_fixed("select left(lower(name), 1), right(code, 2) from t", "select left(lower(name), 1), right(code, 2) from t");
        assert_fixed("create table t (a int default (1 + 2))", "create table t (a int default (1 + 2))");
        assert_fixed(
            "create table t (a int generated always as identity (increment 4))",
            "create table t (a int generated always as identity (increment 4))",
        );
        assert_fixed(
            "create table t (during tsrange, exclude using gist (during with =, room with &&))",
            "create table t (during tsrange, exclude using gist (during with =, room with &&))",
        );
    }

    #[test]
    fn omits_default_forms() {
        assert_fixed(
            "create table t (a int null, b int not null, c int default null)",
            "create table t (a int, b int not null, c int default null)",
        );
        assert_fixed("select a from t order by a asc nulls last", "select a from t order by a");
        assert_fixed("select a from t order by a desc nulls first", "select a from t order by a desc");
        assert_fixed("create index i on t (a asc)", "create index i on t (a)");
        assert_fixed(
            "create table t (a int references u (b) match simple not deferrable initially immediate)",
            "create table t (a int references u (b))",
        );
        assert_fixed("create table t (a int) on commit preserve rows", "create table t (a int)");
        assert_fixed("create table t (a text storage default, b text compression default)", "create table t (a text, b text)");
        assert_fixed("create table t (a int) without oids", "create table t (a int)");
        assert_fixed("create table t as select 1 with data", "create table t as select 1");
    }

    #[test]
    fn keeps_non_default_forms() {
        for sql in [
            "select a from t order by a nulls first",
            "select a from t order by a desc nulls last",
            "create table t (a int references u (b) match full)",
            "create table t (a int references u (b) deferrable initially deferred)",
            "create table t (a int) on commit delete rows",
            "create table t as select 1 with no data",
            "alter table t alter column a set storage default",
            "create unique index i on t (a) nulls not distinct",
        ] {
            assert_eq!(normalized(sql), sql);
        }
    }

    #[test]
    fn keeps_null_outside_column_defaults() {
        for sql in [
            "select null as x from t",
            "select a from t where a is null",
            "update t set a = null where b = 1",
            "create table t (a int default null)",
            "create table t (a int not null)",
        ] {
            assert_eq!(normalized(sql), sql);
        }
    }
}
