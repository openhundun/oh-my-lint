//! `with` 框架：CTE 名称、闭括号与主查询的缩进。

use crate::sql::decision;
use crate::sql::lexer::{self, Kind, Token};
use crate::sql::postgresql::dql::checker::{ClausePlan, QueryEdit, Violation};
use crate::sql::postgresql::dql::clause::Mode;
use crate::sql::postgresql::dql::subquery::SubqueryShapeRule;
use crate::sql::postgresql::dql::util::block_indent;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(input(single: bool), output = Mode, applies_to = "WITH headers")]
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
        after = "with x as (select a from t)\nselect * from x;",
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
        after = "with\na as (select 1),\nb as (select 2)\nselect * from a;",
    )]
    Expanded,
}

#[oh_my_lint_macro::clause_rules(applies_to = "WITH definitions and main query")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WithShapeRule {
    #[rule(
        code = "break-cte-after-comma",
        description = "Start each CTE after a comma on a new line",
        trigger = "A comma after a CTE's closing parenthesis is followed by another definition on the same line.",
        layout = "Keep the comma with the preceding CTE and start the next definition at the WITH indentation.",
        rationale = "Separate lines make adjacent CTE definitions easy to distinguish.",
        before = "with\na as (select 1), b as (select 2)\nselect *\nfrom a;",
        after = "with\na as (select 1),\nb as (select 2)\nselect * from a;"
    )]
    Separator,
    #[rule(
        code = "break-main-query",
        description = "Start the main query on a new line after WITH definitions",
        trigger = "The first clause of the main query is on a CTE line or at a different indentation from WITH.",
        layout = "Start the main query at the WITH indentation on a separate line.",
        rationale = "The query is easier to distinguish from the CTEs it uses.",
        before = "with x as (select 1) select *\nfrom x;",
        after = "with x as (select 1)\nselect * from x;"
    )]
    Query,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WithEdit {
    Header(Mode),
    Open,
    Shape(WithShapeRule),
}

impl WithStrategy {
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
        let ctes = cte_list(text, &tokens);
        let single = SimpleCte::parse(text, &tokens, &ctes);
        let strategy = WithStrategy::select(single.is_some());
        let expected = strategy.mode();
        match expected {
            Mode::Break => {
                let with_end = first.text.len();
                let end = text.len() - text[with_end..].trim_start().len();
                let aligned = text[with_end..end]
                    .rsplit_once('\n')
                    .is_some_and(|(_, padding)| padding.len() == indent && padding.bytes().all(|byte| byte == b' '));
                if !aligned {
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
            for cte in &ctes {
                let previous = tokens.partition_point(|token| token.start < cte.open);
                if let Some(as_token) = tokens[..previous].iter().rfind(|token| token.kind != Kind::Whitespace)
                    && as_token.kind == Kind::Word
                    && as_token.text.eq_ignore_ascii_case("as")
                {
                    let as_end = as_token.start + as_token.text.len();
                    if text[as_end..cte.open].contains('\n') {
                        // Place the opener before the subquery decides the body's and closer's indentation.
                        found.push(Violation {
                            expected: Mode::Inline,
                            span: Span::new(base + as_end, base + cte.open),
                            indent,
                            next_indent: None,
                            layout: ClausePlan::Local {
                                doc: SubqueryShapeRule::AlignBody.doc(),
                                anchor: Span::new(base + cte.open, base + cte.open + 1),
                                edit: QueryEdit::With(WithEdit::Open),
                            },
                        });
                    }
                }
                let close = cte.close;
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
}

struct Cte<'a> {
    open: usize,
    close: usize,
    close_index: usize,
    body: &'a str,
}

struct SimpleCte<'a> {
    close: usize,
    header: &'a str,
    body: &'a str,
}

impl<'a> SimpleCte<'a> {
    fn parse(text: &'a str, tokens: &[Token<'_>], ctes: &[Cte<'a>]) -> Option<Self> {
        let first = tokens.iter().find(|token| !is_trivia(token))?;
        if !word_is(first, "with") {
            return None;
        }
        let [cte] = ctes else {
            return None;
        };
        let after = tokens.get(cte.close_index + 1..)?.iter().find(|token| !is_trivia(token))?;
        if after.kind != Kind::Word || !is_main_query_word(after.text) {
            return None;
        }
        let body = cte.body.trim();
        if body.is_empty() || !(decision::is_simple(body) || simple_delete(body) || simple_update(body) || simple_insert(body)) {
            return None;
        }
        let header = &text[first.start + first.text.len()..cte.open];
        lexer::tokens(header)
            .iter()
            .any(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment))
            .then_some(Self { close: cte.close, header, body: cte.body })
    }
}

fn is_trivia(token: &Token<'_>) -> bool {
    matches!(token.kind, Kind::Whitespace | Kind::Comment)
}

fn word_is(token: &Token<'_>, word: &str) -> bool {
    token.kind == Kind::Word && token.text.eq_ignore_ascii_case(word)
}

fn next_significant(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    (start..tokens.len()).find(|&index| !is_trivia(&tokens[index]))
}

fn is_main_query_word(text: &str) -> bool {
    ["select", "insert", "update", "delete", "merge", "values", "table"].iter().any(|word| text.eq_ignore_ascii_case(word))
}

/// 扫描根 `with` 的 CTE 列表：每个 CTE 的括号区间与正文。
fn cte_list<'a>(text: &'a str, tokens: &[Token<'_>]) -> Vec<Cte<'a>> {
    let mut ctes = Vec::new();
    let Some(first) = next_significant(tokens, 0) else {
        return ctes;
    };
    if !word_is(&tokens[first], "with") {
        return ctes;
    }
    let mut cursor = first + 1;
    if let Some(recursive) = next_significant(tokens, cursor)
        && word_is(&tokens[recursive], "recursive")
    {
        cursor = recursive + 1;
    }
    loop {
        let mut depth = 0i32;
        let mut as_index = None;
        let mut index = cursor;
        while let Some(current) = next_significant(tokens, index) {
            let token = &tokens[current];
            match token.kind {
                Kind::Punct if token.text == "(" => depth += 1,
                Kind::Punct if token.text == ")" => {
                    depth -= 1;
                    if depth < 0 {
                        break;
                    }
                }
                Kind::Word if depth == 0 && token.text.eq_ignore_ascii_case("as") => {
                    as_index = Some(current);
                    break;
                }
                Kind::Word if depth == 0 && is_main_query_word(token.text) => break,
                _ => {}
            }
            index = current + 1;
        }
        let Some(as_index) = as_index else {
            break;
        };
        let Some(mut open_index) = next_significant(tokens, as_index + 1) else {
            break;
        };
        if word_is(&tokens[open_index], "materialized") {
            let Some(next) = next_significant(tokens, open_index + 1) else {
                break;
            };
            open_index = next;
        } else if word_is(&tokens[open_index], "not") {
            let Some(next) = next_significant(tokens, open_index + 1) else {
                break;
            };
            if !word_is(&tokens[next], "materialized") {
                break;
            }
            let Some(next) = next_significant(tokens, next + 1) else {
                break;
            };
            open_index = next;
        }
        let open = &tokens[open_index];
        if open.kind != Kind::Punct || open.text != "(" {
            break;
        }
        let mut depth = 0i32;
        let mut close_index = None;
        for (offset, token) in tokens.iter().enumerate().skip(open_index) {
            if token.kind != Kind::Punct {
                continue;
            }
            match token.text {
                "(" => depth += 1,
                ")" => {
                    depth -= 1;
                    if depth == 0 {
                        close_index = Some(offset);
                        break;
                    }
                    if depth < 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close_index) = close_index else {
            break;
        };
        let close = &tokens[close_index];
        ctes.push(Cte {
            open: open.start,
            close: close.start,
            close_index,
            body: &text[open.start + open.text.len()..close.start],
        });
        let Some(after) = next_significant(tokens, close_index + 1) else {
            break;
        };
        if tokens[after].kind == Kind::Punct && tokens[after].text == "," {
            cursor = after + 1;
        } else {
            break;
        }
    }
    ctes
}

struct TopWord<'a> {
    start: usize,
    end: usize,
    text: &'a str,
}

fn top_level_words<'a>(text: &'a str) -> Vec<TopWord<'a>> {
    let mut depth = 0i32;
    let mut words = Vec::new();
    for token in lexer::tokens(text) {
        match token.kind {
            Kind::Punct if token.text == "(" => depth += 1,
            Kind::Punct if token.text == ")" => depth -= 1,
            Kind::Word if depth == 0 => words.push(TopWord { start: token.start, end: token.start + token.text.len(), text: token.text }),
            _ => {}
        }
    }
    words
}

fn word_eq(word: &TopWord<'_>, expected: &str) -> bool {
    word.text.eq_ignore_ascii_case(expected)
}

fn find_top_word(words: &[TopWord<'_>], start: usize, expected: &str) -> Option<usize> {
    words.iter().enumerate().skip(start).find(|(_, word)| word_eq(word, expected)).map(|(index, _)| index)
}

fn simple_returning(body: &str) -> bool {
    let elements = crate::sql::splitter::split_elements("select", body);
    !(elements.len() >= 4 || elements.iter().any(|element| decision::is_complex(&element.text, "select")) || (elements.len() == 3 && elements.iter().all(|element| decision::has_alias(&element.text))))
}

fn simple_delete(text: &str) -> bool {
    let words = top_level_words(text);
    if words.first().is_none_or(|word| !word_eq(word, "delete")) || words.get(1).is_none_or(|word| !word_eq(word, "from")) {
        return false;
    }
    let from_index = 1;
    let mut cursor = from_index + 1;
    let using = find_top_word(&words, cursor, "using");
    if let Some(index) = using {
        cursor = index + 1;
    }
    let where_index = find_top_word(&words, cursor, "where");
    if let Some(index) = where_index {
        cursor = index + 1;
    }
    let returning = find_top_word(&words, cursor, "returning");
    let target_end = [using, where_index, returning].into_iter().flatten().map(|index| words[index].start).min().unwrap_or(text.len());
    let target = &text[words[from_index].end..target_end];
    if target.trim().is_empty() || decision::has_join(target) || crate::sql::splitter::split_elements("from", target).len() > 1 {
        return false;
    }
    if let Some(index) = using {
        let end = where_index.or(returning).map_or(text.len(), |next| words[next].start);
        let body = &text[words[index].end..end];
        if decision::has_join(body) || crate::sql::splitter::split_elements("from", body).len() > 1 {
            return false;
        }
    }
    if let Some(index) = where_index {
        let end = returning.map_or(text.len(), |next| words[next].start);
        let body = &text[words[index].end..end];
        if super::r#where::parse(body).elements.len() > 1 {
            return false;
        }
    }
    simple_returning_of(text, &words, returning)
}

fn simple_update(text: &str) -> bool {
    let words = top_level_words(text);
    if words.first().is_none_or(|word| !word_eq(word, "update")) {
        return false;
    }
    let Some(set_index) = find_top_word(&words, 1, "set") else {
        return false;
    };
    if text[words[0].end..words[set_index].start].trim().is_empty() {
        return false;
    }
    let from_index = words
        .iter()
        .enumerate()
        .skip(set_index + 1)
        .find(|(index, word)| word_eq(word, "from") && !(*index > 0 && word_eq(&words[*index - 1], "distinct")))
        .map(|(index, _)| index);
    let mut cursor = from_index.map_or(set_index + 1, |index| index + 1);
    let where_index = find_top_word(&words, cursor, "where");
    if let Some(index) = where_index {
        cursor = index + 1;
    }
    let returning = find_top_word(&words, cursor, "returning");
    let set_end = [from_index, where_index, returning].into_iter().flatten().map(|index| words[index].start).min().unwrap_or(text.len());
    let set_elements = crate::sql::splitter::split_elements("select", &text[words[set_index].end..set_end]);
    if set_elements.len() > 3 || set_elements.iter().any(|element| decision::is_complex(&element.text, "select")) {
        return false;
    }
    if let Some(index) = from_index {
        let end = where_index.or(returning).map_or(text.len(), |next| words[next].start);
        let body = &text[words[index].end..end];
        if decision::has_join(body) || crate::sql::splitter::split_elements("from", body).len() > 1 {
            return false;
        }
    }
    if let Some(index) = where_index {
        let end = returning.map_or(text.len(), |next| words[next].start);
        let body = &text[words[index].end..end];
        if super::r#where::parse(body).elements.len() > 1 {
            return false;
        }
    }
    simple_returning_of(text, &words, returning)
}

fn simple_insert(text: &str) -> bool {
    let words = top_level_words(text);
    if words.first().is_none_or(|word| !word_eq(word, "insert"))
        || !words.iter().any(|word| word_eq(word, "into"))
        || words.iter().any(|word| ["select", "with", "on", "conflict", "do"].iter().any(|expected| word_eq(word, expected)))
    {
        return false;
    }
    let Some(values_index) = find_top_word(&words, 1, "values") else {
        return false;
    };
    let returning = find_top_word(&words, values_index + 1, "returning");
    let values_end = returning.map_or(text.len(), |index| words[index].start);
    let values_body = text[words[values_index].end..values_end].trim();
    if !is_single_simple_tuple(values_body) {
        return false;
    }
    simple_returning_of(text, &words, returning)
}

fn simple_returning_of(text: &str, words: &[TopWord<'_>], returning: Option<usize>) -> bool {
    let Some(index) = returning else {
        return true;
    };
    simple_returning(&text[words[index].end..])
}

fn is_single_simple_tuple(text: &str) -> bool {
    let tokens: Vec<Token<'_>> = lexer::tokens(text).into_iter().filter(|token| !is_trivia(token)).collect();
    let Some(first) = tokens.first() else {
        return false;
    };
    let Some(last) = tokens.last() else {
        return false;
    };
    if first.kind != Kind::Punct || first.text != "(" || last.kind != Kind::Punct || last.text != ")" {
        return false;
    }
    let mut depth = 0i32;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth < 0 || (depth == 0 && index + 1 != tokens.len()) {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0 && !decision::has_subquery(text) && !decision::is_complex(text, "select")
}

impl WithEdit {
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
                let tokens = lexer::tokens(text);
                let ctes = cte_list(text, &tokens);
                let cte = SimpleCte::parse(text, &tokens, &ctes)?;
                Some(format!("with {} ({})", Self::collapse(cte.header), Self::collapse(cte.body)))
            }
            WithEdit::Header(Mode::Break) => Some(format!("with\n{}", " ".repeat(violation.indent))),
            WithEdit::Open => Some(" ".to_owned()),
            WithEdit::Shape(WithShapeRule::Separator) => Some(format!("\n{}", " ".repeat(violation.indent))),
            WithEdit::Shape(WithShapeRule::Query) => {
                let keyword = text[violation.span.start..violation.span.end].trim();
                Some(format!("\n{}{keyword}", " ".repeat(violation.indent)))
            }
        }
    }
}
