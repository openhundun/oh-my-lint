//! 条件子句：断行时整块加括号，内联时不包；`where`/`having`/`on` 共用。

use crate::sql::core::lexer::{self, Kind};
use crate::sql::core::splitter::{self, Connector, Element};
use crate::sql::postgresql::dql::checker::{ClausePlan, Violation};
use crate::sql::postgresql::dql::clause::{Mode, connector_word};
use crate::sql::postgresql::dql::util::trailing_indent;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(
    input(elements: &[Element]),
    output = Mode,
    applies_to = "WHERE, HAVING, and JOIN ON"
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConditionStrategy {
    #[rule(
        code = "inline-single-condition",
        when = elements.len() <= 1,
        output = Mode::Inline,
        description = "Keep a single condition inline",
        trigger = "Zero or one top-level condition, regardless of complexity. The leading layout anchor does not count.",
        layout = "Keep the condition with the clause keyword without wrapping the whole clause in parentheses or adding an anchor. Nested subqueries are formatted independently.",
        rationale = "A single condition does not need the parentheses or anchor used for a multiline list.",
        before = "select id from orders where (id = 1);",
        after = "select id from orders where id = 1;",
    )]
    SinglePredicate,
    #[rule(
        code = "break-many-conditions",
        when = elements.len() >= 4,
        output = Mode::Break,
        description = "Put four or more conditions on separate lines",
        trigger = "At least four top-level conditions, excluding the leading layout anchor. Complexity is not checked.",
        layout = "Open the parentheses on the keyword line. Indent the anchor and each condition by four spaces on separate lines, then align the closing parenthesis with the keyword line. Nested subqueries are formatted independently.",
        rationale = "Separate lines make each condition and its connector easier to see in a long list.",
        before = "select id\nfrom orders\nwhere a = 1 and b = 2 and c = 3 and d = 4;",
        after = "select id\nfrom orders\nwhere (\n    1 = 1\n    and a = 1\n    and b = 2\n    and c = 3\n    and d = 4\n);",
    )]
    ManyPredicates,
    #[rule(
        code = "break-complex-conditions",
        when = elements.iter().any(|element| crate::sql::decision::is_complex(&element.text, "where")),
        output = Mode::Break,
        description = "Break a short list that contains a complex condition",
        trigger = "Two or three top-level conditions, excluding the leading layout anchor, with at least one complex condition, such as a subquery or Boolean group.",
        layout = "Open the parentheses on the keyword line. Indent the anchor and each condition by four spaces on separate lines, then align the closing parenthesis with the keyword line. Nested subqueries are formatted independently.",
        rationale = "Putting a complex condition on its own line makes it easier to distinguish from its neighbors.",
        before = "select a.id\nfrom t a\njoin u b on a.id = b.id and (b.status = 1 or b.status = 2);",
        after = "select a.id\nfrom t as a\njoin u as b on (\n    1 = 1\n    and a.id = b.id\n    and (b.status = 1 or b.status = 2)\n);",
    )]
    ComplexPredicates,
    #[rule(
        code = "inline-simple-conditions",
        otherwise,
        output = Mode::Inline,
        description = "Keep two or three simple conditions inline",
        trigger = "Two or three top-level conditions, excluding the leading layout anchor, with no complex conditions.",
        layout = "Keep the conditions with the clause keyword, without outer parentheses or a layout anchor.",
        rationale = "A short list of simple conditions is easy to read without line breaks.",
        before = "select city\nfrom visits\ngroup by city\nhaving (\n    1 = 1\n    and count(*) > 1\n    and sum(duration) > 10\n);",
        after = "select city\nfrom visits\ngroup by city\nhaving count(*) > 1 and sum(duration) > 10;",
    )]
    SimplePredicates,
}

/// 条件列表的断行决策及供修复复用的谓词。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ConditionLayout {
    pub(crate) strategy: ConditionStrategy,
    /// 当前检查输入中的关键字区间，不包含待替换的正文。
    pub(crate) keyword_span: Span,
    pub(crate) elements: Vec<Element>,
    source_bases: Vec<usize>,
}

/// 条件正文：去掉一整层结构化外层括号后，再按布尔连接词切分。
#[derive(Clone, Debug)]
pub(crate) struct ConditionBody<'a> {
    pub(crate) elements: Vec<Element>,
    outer: Option<(usize, usize)>,
    pub(crate) inner: &'a str,
}

/// 解析条件正文；只有包住整段正文的括号才算结构，用户写的局部条件组不受影响。
pub(crate) fn parse(body: &str) -> ConditionBody<'_> {
    let outer = outer_span(body);
    let inner = outer.map_or(body, |(open, close)| &body[open + 1..close]);
    ConditionBody { elements: splitter::split_elements("where", inner), outer, inner }
}

/// 外层括号的字节区间；必须包住整段正文，且只包一层。
fn outer_span(body: &str) -> Option<(usize, usize)> {
    let tokens = lexer::tokens(body);
    let first = tokens.iter().find(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment))?;
    let last = tokens.iter().rev().find(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment))?;
    if first.text != "(" || last.text != ")" {
        return None;
    }
    let mut depth = 0i32;
    for token in tokens.iter().filter(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment)) {
        match token.text {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 && token.start != last.start {
                    return None;
                }
            }
            _ => {}
        }
    }
    (depth == 0).then_some((first.start, last.start))
}

impl ConditionBody<'_> {
    pub(crate) fn strategy(&self) -> ConditionStrategy {
        strategy(&self.elements)
    }

    /// 用指定版式检查已解析的条件，不重新选择策略。
    pub(crate) fn layout_ok(&self, body: &str, expected: Mode, indent: usize, source_indent: usize) -> bool {
        match expected {
            Mode::Inline => {
                if self.outer.is_some() || splitter::has_top_level_newline(body.trim_end()) {
                    return false;
                }
                let sources = condition_source_bases(body, source_indent, &self.elements);
                continuation_layout_matches(body.trim_end(), &normalized_inline(&self.elements, &sources, indent))
            }
            Mode::Break => self.outer.is_some_and(|(open, close)| self.block_layout_ok(body, open, close, indent, source_indent)),
        }
    }

    /// 左括号与关键字同行，锚点缩进四格，右括号回到关键字所在行的缩进。
    fn block_layout_ok(&self, body: &str, open: usize, close: usize, indent: usize, source_indent: usize) -> bool {
        if body[..open].contains('\n') {
            return false;
        }
        let Some(first_break) = self.inner.find('\n') else {
            return false;
        };
        if !self.inner[..first_break].trim().is_empty() {
            return false;
        }
        let Some(first_line) = self.inner[first_break + 1..].lines().find(|line| !line.trim().is_empty()) else {
            return false;
        };
        let first_indent = first_line.len() - first_line.trim_start().len();
        if first_indent != indent + 4 {
            return false;
        }
        let anchor = first_line.trim_start();
        if anchor != "1 = 1" && anchor != "1 = 0" {
            return false;
        }
        let close_line_start = body[..close].rfind('\n').map_or(0, |index| index + 1);
        let close_prefix = &body[close_line_start..close];
        if !close_prefix.chars().all(|character| character == ' ' || character == '\t') || close_prefix.chars().count() != indent || !splitter::has_top_level_newline(self.inner) {
            return false;
        }
        let sources = condition_source_bases(body, source_indent, &self.elements);
        let expected = render_block_body(&self.elements, &sources, indent);
        continuation_layout_matches(&body[..=close], &expected)
    }
}

impl ConditionLayout {
    /// 判定非空的条件列表；正文从关键字末尾开始，`next_indent` 可覆盖正文尾部缩进。
    pub(super) fn plan(body: &str, condition: ConditionBody<'_>, keyword_span: Span, indent: usize, source_indent: usize, next_indent: Option<usize>) -> Option<Violation> {
        let strategy = condition.strategy();
        let expected = strategy.mode();
        if condition.layout_ok(body, expected, indent, source_indent) {
            return None;
        }
        let source_bases = condition_source_bases(body, source_indent, &condition.elements);
        Some(Violation {
            expected,
            span: Span::new(keyword_span.end, keyword_span.end + body.len()),
            indent,
            next_indent: next_indent.or_else(|| trailing_indent(body)),
            layout: ClausePlan::Condition(Self { strategy, keyword_span, elements: condition.elements, source_bases }),
        })
    }

    /// 渲染已经选定的策略；只处理版式与相邻子句之间的边界。
    pub(super) fn render(&self, text: &str, violation: &Violation) -> String {
        let tail = &text[violation.span.end..];
        let next_indent = violation.next_indent.unwrap_or(violation.indent);
        let next = tail.trim_start().chars().next();
        let next_starts_newline = tail.chars().take_while(|character| character.is_whitespace()).any(|character| character == '\n');
        match self.strategy.mode() {
            Mode::Inline => {
                let suffix = if tail.is_empty() || matches!(next, Some(',' | ';')) || next_starts_newline {
                    String::new()
                } else if next != Some(')') && !crate::sql::decision::is_simple(text) {
                    format!("\n{}", " ".repeat(next_indent))
                } else {
                    " ".to_owned()
                };
                format!(" {}{suffix}", normalized_inline(&self.elements, &self.source_bases, violation.indent))
            }
            Mode::Break => self.render_block(violation.indent, !tail.is_empty() && next != Some(',') && !next_starts_newline, next_indent),
        }
    }

    /// ` (` 与关键字同行，内容 +4，闭括号回关键字缩进。
    fn render_block(&self, indent: usize, has_next: bool, next_indent: usize) -> String {
        let mut output = render_block_body(&self.elements, &self.source_bases, indent);
        if has_next {
            output.push('\n');
            output.extend(std::iter::repeat_n(' ', next_indent));
        }
        output
    }
}

pub(crate) fn mode(elements: &[Element]) -> Mode {
    strategy(elements).mode()
}

pub(crate) fn strategy(elements: &[Element]) -> ConditionStrategy {
    ConditionStrategy::select(elements)
}

/// 条件列表的锚点与逐条件行；首条件沿用整条链的连接词，避免 `1 = 0 and a or b`。
pub(crate) fn block_lines(elements: &[Element]) -> Vec<String> {
    let connective = elements.get(1).or_else(|| elements.first()).map_or(Connector::And, |element| element.connector);
    let anchor = if connective == Connector::Or { "1 = 0" } else { "1 = 1" };
    let mut lines = vec![anchor.to_owned()];
    for (index, element) in elements.iter().enumerate() {
        let connector = if index == 0 { connective } else { element.connector };
        lines.push(format!("{} {}", connector_word(connector), element.text));
    }
    lines
}

/// 内联条件；不添加锚点，也不保留结构化外层括号。
pub(crate) fn inline_text(elements: &[Element]) -> String {
    let mut joined = String::new();
    for (index, element) in elements.iter().enumerate() {
        if index == 0 {
            joined.push_str(&element.text);
            continue;
        }
        joined.push(' ');
        joined.push_str(connector_word(element.connector));
        joined.push(' ');
        joined.push_str(&element.text);
    }
    joined
}

fn normalized_inline(elements: &[Element], source_bases: &[usize], indent: usize) -> String {
    let mut joined = String::new();
    for (index, element) in elements.iter().enumerate() {
        let source = source_bases.get(index).copied().unwrap_or(indent);
        let text = reindent_text(&element.text, source, indent);
        if index == 0 {
            joined.push_str(&text);
            continue;
        }
        joined.push(' ');
        joined.push_str(connector_word(element.connector));
        joined.push(' ');
        joined.push_str(&text);
    }
    joined
}

fn normalized_block_lines(elements: &[Element], source_bases: &[usize], indent: usize) -> Vec<String> {
    let base = indent + 4;
    let connective = elements.get(1).or_else(|| elements.first()).map_or(Connector::And, |element| element.connector);
    let anchor = if connective == Connector::Or { "1 = 0" } else { "1 = 1" };
    let mut lines = vec![anchor.to_owned()];
    for (index, element) in elements.iter().enumerate() {
        let connector = if index == 0 { connective } else { element.connector };
        let source = source_bases.get(index).copied().unwrap_or(base);
        lines.push(reindent_text(&format!("{} {}", connector_word(connector), element.text), source, base));
    }
    lines
}

fn render_block_body(elements: &[Element], source_bases: &[usize], indent: usize) -> String {
    let padding = " ".repeat(indent + 4);
    let mut output = String::from(" (");
    for line in normalized_block_lines(elements, source_bases, indent) {
        output.push('\n');
        output.push_str(&padding);
        output.push_str(&line);
    }
    output.push('\n');
    output.extend(std::iter::repeat_n(' ', indent));
    output.push(')');
    output
}

fn condition_source_bases(body: &str, source_indent: usize, elements: &[Element]) -> Vec<usize> {
    let mut bases = Vec::with_capacity(elements.len());
    let mut cursor = 0usize;
    for element in elements {
        let exact = body.get(cursor..).and_then(|tail| tail.find(&element.text)).map(|index| (cursor + index, element.text.len()));
        let (offset, step) = if let Some(found) = exact {
            found
        } else {
            let token = lexer::tokens(&element.text).into_iter().find(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment));
            if let Some(token) = token
                && let Some(index) = body.get(cursor..).and_then(|tail| tail.find(token.text))
            {
                (cursor + index, token.text.len())
            } else {
                (cursor, 0)
            }
        };
        let line_start = body[..offset].rfind('\n').map_or(0, |index| index + 1);
        let base = if line_start == 0 {
            source_indent
        } else {
            body.as_bytes()[line_start..].iter().take_while(|byte| matches!(**byte, b' ' | b'\t')).count()
        };
        bases.push(base);
        cursor = (offset + step).min(body.len());
    }
    bases
}

fn continuation_layout_matches(actual: &str, expected: &str) -> bool {
    let mut actual = actual.split('\n').skip(1);
    let mut expected = expected.split('\n').skip(1);
    loop {
        match (actual.next(), expected.next()) {
            (None, None) => return true,
            (Some(actual), Some(expected)) => {
                if leading_whitespace(actual) != leading_whitespace(expected) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn leading_whitespace(line: &str) -> &str {
    let length = line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
    &line[..length]
}

fn reindent_text(text: &str, source_base: usize, target_base: usize) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }
    let ranges = line_ranges(text);
    if ranges.len() <= 1 {
        return text.to_owned();
    }
    let tokens = lexer::tokens(text);
    let mut protected = vec![false; ranges.len()];
    for token in &tokens {
        if matches!(token.kind, Kind::String | Kind::QuotedIdent | Kind::Comment) && token.text.contains('\n') {
            let end = token.start + token.text.len();
            for (index, &(start, _)) in ranges.iter().enumerate().skip(1) {
                if start > token.start && start < end {
                    protected[index] = true;
                }
            }
        }
    }
    let mut groups: Vec<SimpleGroup> = simple_group_spans(&tokens)
        .into_iter()
        .filter_map(|(open, close)| {
            let open_line = line_of(&ranges, open);
            let close_line = line_of(&ranges, close);
            (open_line < close_line).then_some(SimpleGroup { open_line, close_line, close, target_base: 0 })
        })
        .collect();
    let mut opens = vec![Vec::new(); ranges.len()];
    let mut closes = vec![Vec::new(); ranges.len()];
    for (index, group) in groups.iter().enumerate() {
        opens[group.open_line].push(index);
        closes[group.close_line].push(index);
    }
    let delta = target_base as isize - source_base as isize;
    let mut active: Vec<usize> = Vec::new();
    let mut output = String::new();
    for (line_index, &(start, end)) in ranges.iter().enumerate() {
        let line = &text[start..end];
        let leading = line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
        let content = &line[leading..];
        let content_start = start + leading;
        let blank = content.trim().is_empty();
        let target_indent = if line_index == 0 {
            target_base
        } else if protected[line_index] || blank {
            leading
        } else if let Some(group) = active.iter().rev().map(|index| &groups[*index]).find(|group| group.close == content_start) {
            group.target_base
        } else if let Some(group) = active.last().map(|index| &groups[*index]) {
            group.target_base + 4
        } else {
            (leading as isize + delta).max(0) as usize
        };
        if line_index > 0 {
            output.push('\n');
        }
        if line_index > 0 && !protected[line_index] && !blank {
            output.extend(std::iter::repeat_n(' ', target_indent));
            output.push_str(content);
        } else {
            output.push_str(line);
        }
        active.retain(|index| !closes[line_index].contains(index));
        for &index in &opens[line_index] {
            groups[index].target_base = target_indent;
            active.push(index);
        }
    }
    output
}

struct SimpleGroup {
    open_line: usize,
    close_line: usize,
    close: usize,
    target_base: usize,
}

fn line_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            ranges.push((start, index));
            start = index + 1;
        }
    }
    ranges.push((start, text.len()));
    ranges
}

fn line_of(ranges: &[(usize, usize)], offset: usize) -> usize {
    ranges.partition_point(|&(start, _)| start <= offset).saturating_sub(1)
}

fn simple_group_spans(tokens: &[lexer::Token<'_>]) -> Vec<(usize, usize)> {
    let significant: Vec<&lexer::Token<'_>> = tokens.iter().filter(|token| !matches!(token.kind, Kind::Whitespace)).collect();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut spans = Vec::new();
    for (index, token) in significant.iter().enumerate() {
        match token.text {
            "(" => stack.push((index, token.start)),
            ")" => {
                if let Some((open_index, open_start)) = stack.pop()
                    && is_simple_group(&significant[open_index + 1..index])
                {
                    spans.push((open_start, token.start));
                }
            }
            _ => {}
        }
    }
    spans
}

fn is_simple_group(inner: &[&lexer::Token<'_>]) -> bool {
    if inner.is_empty() {
        return false;
    }
    let mut has_value = false;
    let mut sign = false;
    for token in inner {
        match token.kind {
            Kind::Whitespace => {}
            Kind::String | Kind::Number => {
                if has_value {
                    return false;
                }
                has_value = true;
                sign = false;
            }
            Kind::Word => {
                if has_value {
                    return false;
                }
                let lower = token.text.to_ascii_lowercase();
                if matches!(lower.as_str(), "select" | "with" | "case" | "when" | "then" | "else" | "end" | "and" | "or" | "not" | "exists" | "in") {
                    return false;
                }
                has_value = true;
                sign = false;
            }
            Kind::Punct if token.text == "," => {
                if !has_value {
                    return false;
                }
                has_value = false;
                sign = false;
            }
            Kind::Punct if matches!(token.text, "+" | "-") && !has_value && !sign => {
                sign = true;
            }
            _ => return false,
        }
    }
    has_value && !sign
}
