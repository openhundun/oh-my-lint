//! Markdown 分析的 pulldown-cmark 事件遍历与间距插值;

use std::ops::Range;

use oh_my_lint_lib_core::error::{Error, Result};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

use super::rules::{CODE_CJK_LATIN, CODE_INLINE_CODE, MESSAGE_CJK_LATIN, MESSAGE_INLINE_CODE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Class {
    Cjk,
    Latin,
    Code,
    Other,
    Barrier,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum RuleCode {
    CjkLatin,
    InlineCode,
}

impl RuleCode {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::CjkLatin => CODE_CJK_LATIN,
            Self::InlineCode => CODE_INLINE_CODE,
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::CjkLatin => MESSAGE_CJK_LATIN,
            Self::InlineCode => MESSAGE_INLINE_CODE,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Insertion {
    pub(crate) offset: usize,
    pub(crate) code: RuleCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScopeKind {
    Block,
    Inline,
}

#[derive(Debug)]
struct Scope {
    kind: ScopeKind,
    first: Option<Class>,
    last: Option<Class>,
    start: usize,
}

impl Scope {
    fn block() -> Self {
        Self { kind: ScopeKind::Block, first: None, last: None, start: 0 }
    }

    fn inline(start: usize) -> Self {
        Self { kind: ScopeKind::Inline, first: None, last: None, start }
    }

    fn barrier(&mut self) {
        if self.first.is_none() {
            self.first = Some(Class::Barrier);
        }
        self.last = Some(Class::Barrier);
    }
}

struct Atom {
    before: usize,
    first: Class,
    last: Class,
}

enum SkipOutcome {
    Barrier,
    Autolink { before: usize, first: Class, last: Class },
}

enum RawTagChange {
    None,
    Open,
    Close,
}

struct Walker<'a> {
    text: &'a str,
    insertions: Vec<Insertion>,
    stack: Vec<Scope>,
    skip_depth: usize,
    skip_outcome: Option<SkipOutcome>,
    raw_html_depth: usize,
}

impl<'a> Walker<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            insertions: Vec::new(),
            stack: vec![Scope::block()],
            skip_depth: 0,
            skip_outcome: None,
            raw_html_depth: 0,
        }
    }

    fn event(&mut self, event: Event<'a>, range: Range<usize>) -> Result<()> {
        if self.skip_depth > 0 {
            match event {
                Event::Start(_) => self.skip_depth += 1,
                Event::End(_) => {
                    self.skip_depth -= 1;
                    if self.skip_depth == 0 {
                        self.finish_skip()?;
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        match event {
            Event::Start(tag) => self.start(tag, range.start)?,
            Event::End(_) => self.end()?,
            Event::Text(content) => self.text(content.as_ref(), range)?,
            Event::Code(content) => self.code(content.as_ref(), range.start)?,
            Event::InlineHtml(raw) => {
                self.barrier()?;
                match raw_tag_change(raw.as_ref()) {
                    RawTagChange::Open => self.raw_html_depth = self.raw_html_depth.saturating_add(1),
                    RawTagChange::Close => self.raw_html_depth = self.raw_html_depth.saturating_sub(1),
                    RawTagChange::None => {}
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::TaskListMarker(_) | Event::FootnoteReference(_) | Event::Rule | Event::Html(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {
                self.barrier()?
            }
        }
        Ok(())
    }

    fn start(&mut self, tag: Tag<'a>, start: usize) -> Result<()> {
        match tag {
            Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::MetadataBlock(_) | Tag::Image { .. } => self.begin_skip(SkipOutcome::Barrier),
            Tag::Link { link_type, dest_url, .. } => {
                if matches!(link_type, LinkType::Autolink | LinkType::Email) {
                    let outcome = match text_edges(dest_url.as_ref()) {
                        Some((first, last)) => SkipOutcome::Autolink { before: start, first, last },
                        None => SkipOutcome::Barrier,
                    };
                    self.begin_skip(outcome);
                } else {
                    self.stack.push(Scope::inline(start));
                }
            }
            Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::BlockQuote(_)
            | Tag::List(_)
            | Tag::Item
            | Tag::FootnoteDefinition(_)
            | Tag::Table(_)
            | Tag::TableHead
            | Tag::TableRow
            | Tag::TableCell
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => self.stack.push(Scope::block()),
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Superscript | Tag::Subscript => self.stack.push(Scope::inline(start)),
        }
        Ok(())
    }

    fn begin_skip(&mut self, outcome: SkipOutcome) {
        self.skip_depth = 1;
        self.skip_outcome = Some(outcome);
    }

    fn finish_skip(&mut self) -> Result<()> {
        let outcome = self.skip_outcome.take().unwrap_or(SkipOutcome::Barrier);
        match outcome {
            SkipOutcome::Barrier => self.barrier(),
            SkipOutcome::Autolink { before, first, last } => self.add_to_top(Atom { before, first, last }),
        }
    }

    fn end(&mut self) -> Result<()> {
        let scope = self.stack.pop().ok_or_else(|| Error::Unsupported("unbalanced markdown inline tags".to_owned()))?;
        match scope.kind {
            ScopeKind::Block => {
                let parent = self.stack.last_mut().ok_or_else(|| Error::Unsupported("unbalanced markdown block tags".to_owned()))?;
                parent.barrier();
            }
            ScopeKind::Inline => match (scope.first, scope.last) {
                (Some(first), Some(last)) if first != Class::Barrier && last != Class::Barrier => {
                    let parent = self.stack.last_mut().ok_or_else(|| Error::Unsupported("unbalanced markdown inline tags".to_owned()))?;
                    add_atom(parent, &mut self.insertions, Atom { before: scope.start, first, last });
                }
                _ => {
                    let parent = self.stack.last_mut().ok_or_else(|| Error::Unsupported("unbalanced markdown inline tags".to_owned()))?;
                    parent.barrier();
                }
            },
        }
        Ok(())
    }

    fn text(&mut self, content: &str, range: Range<usize>) -> Result<()> {
        if self.raw_html_depth > 0 {
            return Ok(());
        }
        if content.is_empty() {
            return self.barrier();
        }
        let raw = self
            .text
            .get(range.start..range.end)
            .ok_or_else(|| Error::Unsupported("markdown text range is not on character boundaries".to_owned()))?;
        scan_raw(raw, range.start, &mut self.insertions);
        let first = char_class(content.chars().next().unwrap_or_default());
        let last = char_class(content.chars().next_back().unwrap_or_default());
        self.add_to_top(Atom { before: range.start, first, last })
    }

    fn code(&mut self, content: &str, start: usize) -> Result<()> {
        if self.raw_html_depth > 0 {
            return Ok(());
        }
        if content.trim().is_empty() {
            return self.barrier();
        }
        self.add_to_top(Atom { before: start, first: Class::Code, last: Class::Code })
    }

    fn barrier(&mut self) -> Result<()> {
        let scope = self.stack.last_mut().ok_or_else(|| Error::Unsupported("missing markdown root scope".to_owned()))?;
        scope.barrier();
        Ok(())
    }

    fn add_to_top(&mut self, atom: Atom) -> Result<()> {
        let scope = self.stack.last_mut().ok_or_else(|| Error::Unsupported("missing markdown root scope".to_owned()))?;
        add_atom(scope, &mut self.insertions, atom);
        Ok(())
    }
}

fn add_atom(scope: &mut Scope, insertions: &mut Vec<Insertion>, atom: Atom) {
    if let Some(previous) = scope.last
        && let Some(code) = spacing_code(previous, atom.first)
    {
        insertions.push(Insertion { offset: atom.before, code });
    }
    if scope.first.is_none() {
        scope.first = Some(atom.first);
    }
    scope.last = Some(atom.last);
}

fn spacing_code(left: Class, right: Class) -> Option<RuleCode> {
    match (left, right) {
        (Class::Cjk, Class::Latin) | (Class::Latin, Class::Cjk) => Some(RuleCode::CjkLatin),
        (Class::Cjk, Class::Code) | (Class::Code, Class::Cjk) | (Class::Latin, Class::Code) | (Class::Code, Class::Latin) | (Class::Code, Class::Code) => Some(RuleCode::InlineCode),
        _ => None,
    }
}

fn text_edges(text: &str) -> Option<(Class, Class)> {
    let first = text.chars().next()?;
    let last = text.chars().next_back()?;
    Some((char_class(first), char_class(last)))
}

fn scan_raw(raw: &str, base: usize, insertions: &mut Vec<Insertion>) {
    let mut token_start = None;
    for (index, character) in raw.char_indices() {
        if character.is_whitespace() {
            if let Some(start) = token_start.take() {
                scan_token(&raw[start..index], base + start, insertions);
            }
        } else if token_start.is_none() {
            token_start = Some(index);
        }
    }
    if let Some(start) = token_start {
        scan_token(&raw[start..], base + start, insertions);
    }
}

fn scan_token(token: &str, base: usize, insertions: &mut Vec<Insertion>) {
    if token.contains("://") || token.starts_with("www.") || token.starts_with("mailto:") {
        return;
    }
    let mut previous = None;
    for (offset, character) in token.char_indices() {
        let class = char_class(character);
        if let Some(previous) = previous
            && let Some(code) = spacing_code(previous, class)
        {
            insertions.push(Insertion { offset: base + offset, code });
        }
        previous = Some(class);
    }
}

fn char_class(character: char) -> Class {
    if is_cjk(character) {
        Class::Cjk
    } else if character.is_alphanumeric() {
        Class::Latin
    } else {
        Class::Other
    }
}

pub(crate) fn is_cjk(character: char) -> bool {
    matches!(
        character,
        '\u{1100}'..='\u{11FF}'
            | '\u{3007}'
            | '\u{3040}'..='\u{309F}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{3100}'..='\u{312F}'
            | '\u{3130}'..='\u{318F}'
            | '\u{31A0}'..='\u{31BF}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{A960}'..='\u{A97F}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{D7B0}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2A6DF}'
            | '\u{2A700}'..='\u{2B73F}'
            | '\u{2B740}'..='\u{2B81F}'
            | '\u{2B820}'..='\u{2CEAF}'
            | '\u{2CEB0}'..='\u{2EBEF}'
            | '\u{2F800}'..='\u{2FA1F}'
            | '\u{30000}'..='\u{323AF}'
    )
}

fn raw_tag_change(raw: &str) -> RawTagChange {
    let trimmed = raw.trim();
    let Some(body) = trimmed.strip_prefix('<').and_then(|rest| rest.strip_suffix('>')) else {
        return RawTagChange::None;
    };
    if body.starts_with('!') || body.starts_with('?') {
        return RawTagChange::None;
    }
    let (closing, body) = match body.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let name_end = body.find(|character: char| character.is_whitespace() || character == '/').unwrap_or(body.len());
    let name = &body[..name_end];
    let special = ["code", "pre", "kbd", "samp", "script", "style"].iter().any(|tag| name.eq_ignore_ascii_case(tag));
    if !special {
        return RawTagChange::None;
    }
    if closing {
        return RawTagChange::Close;
    }
    if body.trim_end().ends_with('/') {
        return RawTagChange::None;
    }
    RawTagChange::Open
}

pub(crate) fn insertions(text: &str) -> Result<Vec<Insertion>> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS);
    options.insert(Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS);
    let parser = Parser::new_ext(text, options).into_offset_iter();
    let mut walker = Walker::new(text);
    for (event, range) in parser {
        walker.event(event, range)?;
    }
    walker.insertions.sort_by_key(|insertion| (insertion.offset, insertion.code));
    walker.insertions.dedup_by_key(|insertion| insertion.offset);
    Ok(walker.insertions)
}

pub(crate) fn apply(text: &str, insertions: &[Insertion]) -> Result<String> {
    let mut output = String::with_capacity(text.len() + insertions.len());
    let mut cursor = 0;
    for insertion in insertions {
        let offset = insertion.offset;
        if offset > text.len() {
            return Err(Error::Unsupported(format!("insertion offset out of range: {offset}")));
        }
        if !text.is_char_boundary(offset) {
            return Err(Error::Unsupported(format!("insertion offset is not a character boundary: {offset}")));
        }
        if offset < cursor {
            return Err(Error::Unsupported(format!("insertion offsets are not sorted: {offset}")));
        }
        output.push_str(&text[cursor..offset]);
        output.push(' ');
        cursor = offset;
    }
    output.push_str(&text[cursor..]);
    Ok(output)
}
