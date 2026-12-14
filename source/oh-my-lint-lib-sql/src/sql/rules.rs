//! Rule attribution in the source coordinates of each rendering stage.

use std::hash::{Hash, Hasher};

use crate::sql::lexer::{self, Kind, Token};
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

pub(crate) struct Change {
    pub(crate) span: Span,
    pub(crate) doc: &'static RuleDoc,
}

pub(crate) struct Changes {
    enabled: bool,
    entries: Vec<Change>,
}

impl Changes {
    pub(crate) const fn new(enabled: bool) -> Self {
        Self { enabled, entries: Vec::new() }
    }

    pub(crate) const fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn record(&mut self, span: Span, doc: &'static RuleDoc) {
        if self.enabled {
            self.entries.push(Change { span, doc });
        }
    }

    pub(crate) fn extend(&mut self, mut other: Self, offset: usize) {
        if !self.enabled || other.is_empty() {
            return;
        }
        if offset != 0 {
            for change in &mut other.entries {
                change.span = change.span.shift(offset);
            }
        }
        if self.entries.is_empty() {
            self.entries = other.entries;
        } else {
            self.entries.append(&mut other.entries);
        }
    }

    pub(crate) fn extend_mapped(&mut self, mut other: Self, from: &str, to: &str) {
        if self.enabled {
            other.remap(from, to);
            self.extend(other, 0);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn contains(&self, code: &str) -> bool {
        self.entries.iter().any(|change| change.doc.code == code)
    }

    pub(crate) fn remap(&mut self, from: &str, to: &str) {
        if self.entries.is_empty() || from == to {
            return;
        }
        let map = TokenMap::new(from, to);
        self.entries.retain_mut(|change| {
            let Some(span) = map.span(change.span) else {
                return false;
            };
            change.span = span;
            true
        });
    }

    pub(crate) fn retain(&mut self, mut predicate: impl FnMut(Span, &'static RuleDoc) -> bool) {
        self.entries.retain(|change| predicate(change.span, change.doc));
    }

    pub(crate) fn into_entries(self) -> impl Iterator<Item = Change> {
        self.entries.into_iter()
    }
}

/// Matches significant tokens, ignoring ASCII case in words but not in data or quoted names.
/// Used only to project diagnostics; it does not affect the text rendered by a rule.
pub(crate) struct TokenMap<'a> {
    from: &'a str,
    to: &'a str,
    before: Vec<Key<'a>>,
    after: Vec<Key<'a>>,
    equal: Vec<EqualRun>,
}

struct EqualRun {
    before: usize,
    after: usize,
    len: usize,
}

#[derive(Clone, Copy)]
struct Key<'a>(Token<'a>);

impl PartialEq for Key<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.kind == other.0.kind
            && if self.0.kind == Kind::Word {
                self.0.text.eq_ignore_ascii_case(other.0.text)
            } else {
                self.0.text == other.0.text
            }
    }
}

impl Eq for Key<'_> {}

impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(&self.0.kind).hash(state);
        if self.0.kind == Kind::Word {
            for byte in self.0.text.bytes() {
                state.write_u8(byte.to_ascii_lowercase());
            }
            state.write_u8(0);
        } else {
            self.0.text.hash(state);
        }
    }
}

impl Key<'_> {
    fn span(self) -> Span {
        Span::new(self.0.start, self.0.start + self.0.text.len())
    }
}

impl<'a> TokenMap<'a> {
    pub(crate) fn new(from: &'a str, to: &'a str) -> Self {
        Self::from_tokens(from, to, lexer::tokens(from))
    }

    pub(crate) fn from_tokens(from: &'a str, to: &'a str, before: Vec<Token<'a>>) -> Self {
        let keys = |tokens: Vec<Token<'a>>| tokens.into_iter().filter(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment)).map(Key).collect::<Vec<_>>();
        let before = keys(before);
        let after = keys(lexer::tokens(to));
        let equal = if before == after {
            if before.is_empty() {
                Vec::new()
            } else {
                vec![EqualRun { before: 0, after: 0, len: before.len() }]
            }
        } else {
            similar::capture_diff_slices(similar::Algorithm::Myers, &before, &after)
                .into_iter()
                .filter_map(|op| match op {
                    similar::DiffOp::Equal { old_index, new_index, len } => Some(EqualRun { before: old_index, after: new_index, len }),
                    _ => None,
                })
                .collect()
        };
        Self { from, to, before, after, equal }
    }

    /// Maps unchanged token interiors and the gaps bounded by consecutive matched tokens.
    pub(crate) fn span(&self, span: Span) -> Option<Span> {
        if span.end > self.from.len() {
            return None;
        }
        if self.from == self.to {
            return Some(span);
        }
        if span.is_empty() {
            let at = self.point(span.start, true).or_else(|| self.point(span.start, false))?;
            return Some(Span::empty(at));
        }
        let start = self.point(span.start, true)?;
        let end = self.point(span.end, false)?;
        (start <= end).then_some(Span { start, end })
    }

    /// Maps a complete gap between neighboring significant tokens, including an empty gap.
    pub(crate) fn gap(&self, span: Span) -> Option<Span> {
        let right = self.before.partition_point(|token| token.span().end <= span.start);
        let left_end = right.checked_sub(1).map_or(0, |i| self.before[i].span().end);
        let right_start = self.before.get(right).map_or(self.from.len(), |token| token.0.start);
        if span != Span::new(left_end, right_start) {
            return None;
        }
        let left = if right == 0 { None } else { Some(self.corresponding(right - 1)?) };
        let right = if right == self.before.len() { self.after.len() } else { self.corresponding(right)? };
        if left.map_or(0, |i| i + 1) != right {
            return None;
        }
        Some(Span::new(
            left.map_or(0, |i| self.after[i].span().end),
            self.after.get(right).map_or(self.to.len(), |token| token.0.start),
        ))
    }

    fn point(&self, at: usize, right: bool) -> Option<usize> {
        let index = self.before.partition_point(|token| if right { token.span().end <= at } else { token.span().end < at });
        if let Some(token) = self.before.get(index).filter(|token| token.0.start <= at) {
            let other = self.after[self.corresponding(index)?];
            let offset = at - token.0.start;
            return self.to.is_char_boundary(other.0.start + offset).then_some(other.0.start + offset);
        }
        let before_start = index.checked_sub(1).map_or(0, |left| self.before[left].span().end);
        let before_end = self.before.get(index).map_or(self.from.len(), |token| token.0.start);
        let left = if index == 0 { None } else { Some(self.corresponding(index - 1)?) };
        let right_token = if index == self.before.len() { self.after.len() } else { self.corresponding(index)? };
        if left.map_or(0, |i| i + 1) != right_token {
            return None;
        }
        let start = left.map_or(0, |i| self.after[i].span().end);
        let end = self.after.get(right_token).map_or(self.to.len(), |token| token.0.start);
        if at == before_start {
            Some(start)
        } else if at == before_end {
            Some(end)
        } else if self.from[before_start..before_end] == self.to[start..end] {
            Some(start + at - before_start)
        } else {
            Some(if right { end } else { start })
        }
    }

    fn corresponding(&self, before: usize) -> Option<usize> {
        let index = self.equal.partition_point(|run| run.before + run.len <= before);
        let run = self.equal.get(index)?;
        (run.before <= before).then(|| run.after + before - run.before)
    }

    /// Returns regions between the nearest matched tokens on either side of the edit.
    pub(crate) fn interior(&self, span: Span) -> Option<(Span, Span)> {
        let left = self.before.partition_point(|token| token.span().end <= span.start);
        let right = self.before.partition_point(|token| token.0.start < span.end);
        let previous = self.equal.partition_point(|run| run.before < left).checked_sub(1).map(|i| &self.equal[i]);
        let next = self.equal.get(self.equal.partition_point(|run| run.before + run.len <= right));
        let (before_start, after_start) = previous.map_or((0, 0), |run| {
            let index = left.min(run.before + run.len) - 1;
            let before = self.before[index];
            let after = self.after[run.after + index - run.before];
            (before.span().end, after.span().end)
        });
        let (before_end, after_end) = next.map_or((self.from.len(), self.to.len()), |run| {
            let index = right.max(run.before);
            let before = self.before[index];
            let after = self.after[run.after + index - run.before];
            (before.0.start, after.0.start)
        });
        (before_start <= span.start && span.end <= before_end && after_start <= after_end).then_some((Span::new(before_start, before_end), Span::new(after_start, after_end)))
    }

    /// Compare the whitespace immediately before a stable keyword, across rendering stages.
    pub(crate) fn leading_gap_changed(&self, span: Span) -> bool {
        let Some(after) = self.span(span) else {
            return false;
        };
        self.from[whitespace_start(self.from, span.start)..span.start] != self.to[whitespace_start(self.to, after.start)..after.start]
    }
}

fn whitespace_start(text: &str, end: usize) -> usize {
    text[..end].trim_end().len()
}
