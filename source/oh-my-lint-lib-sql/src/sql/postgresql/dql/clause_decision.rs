//! 子句修复的归因记录；只保留最终落地的决定。

use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::join::JoinLayout;
use crate::sql::rules::{Changes, TokenMap};
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

use super::clause_rule::{CLASS_COUNT, ClauseChange, ClauseRule, KeywordClass};
use super::clause_site::ClauseSite;

#[derive(Clone, Copy)]
pub(super) struct ClauseDecision {
    owner: usize,
    pub(super) boundary: Option<usize>,
    pub(super) rule: ClauseRule,
}

/// 只记录被替换过的子句；各类关键字独立编号，JOIN 边界在所属 FROM 内编号。
pub(crate) struct ClauseChanges {
    clauses: [Vec<ClauseDecision>; CLASS_COUNT],
    local: Changes,
}

impl ClauseChanges {
    pub(crate) const fn new(track: bool) -> Self {
        Self { clauses: [const { Vec::new() }; CLASS_COUNT], local: Changes::new(track) }
    }

    pub(super) fn record_local(&mut self, original: &str, current: &str, anchor: Span, doc: &'static RuleDoc) {
        let span = if original == current { Some(anchor) } else { TokenMap::new(current, original).span(anchor) };
        if let Some(span) = span {
            self.local.record(span, doc);
        }
    }

    pub(super) fn remap_local(&mut self, from: &str, to: &str) {
        self.local.remap(from, to);
    }

    pub(crate) fn confirmed_local(&mut self, original: &str, rendered: &str, dialect: Dialect) -> Changes {
        let mut changes = std::mem::replace(&mut self.local, Changes::new(false));
        super::fix::confirm_trace(&mut changes, original, rendered, dialect);
        changes
    }

    pub(super) fn record(&mut self, text: &str, keyword: Span, boundary: Option<usize>, rule: ClauseRule) {
        let mut active = [false; CLASS_COUNT];
        active[rule.class() as usize] = true;
        if let Some(owner) = Self::keywords(text, active).position(|(_, span)| span == keyword) {
            self.insert(ClauseDecision { owner, boundary, rule });
        }
    }

    pub(super) fn extend_nested(&mut self, original: &str, current: &str, start: usize, mut nested: Self) {
        let active = nested.active_classes();
        let mut base = [0; CLASS_COUNT];
        if active.into_iter().any(|enabled| enabled) {
            for (class, _) in Self::keywords(current, active).take_while(|(_, span)| span.start < start) {
                base[class as usize] += 1;
            }
        }
        let mut local = Changes::new(self.local.enabled());
        local.extend(std::mem::replace(&mut nested.local, Changes::new(false)), start);
        self.local.extend_mapped(local, current, original);
        self.extend_at(base, nested);
    }

    pub(crate) fn extend(&mut self, mut pass: Self, from: &str, to: &str) {
        self.local.extend_mapped(std::mem::replace(&mut pass.local, Changes::new(false)), from, to);
        self.extend_at([0; CLASS_COUNT], pass);
    }

    fn extend_at(&mut self, base: [usize; CLASS_COUNT], pass: Self) {
        for (offset, changes) in base.into_iter().zip(pass.clauses) {
            for mut change in changes {
                change.owner += offset;
                self.insert(change);
            }
        }
    }

    fn insert(&mut self, change: ClauseDecision) {
        let changes = &mut self.clauses[change.rule.class() as usize];
        match changes.binary_search_by_key(&(change.owner, change.boundary), |change| (change.owner, change.boundary)) {
            Ok(position) => {
                // 逗号已转成 JOIN 时，后续对齐不应覆盖原来的改写归因。
                if let (ClauseRule::Join(previous), ClauseRule::Join(next)) = (changes[position].rule, change.rule)
                    && matches!(previous.mode(), JoinLayout::ExplicitCrossJoin)
                    && matches!(next.mode(), JoinLayout::JoinLine)
                {
                    return;
                }
                changes[position] = change;
            }
            Err(position) => changes.insert(position, change),
        }
    }

    fn active_classes(&self) -> [bool; CLASS_COUNT] {
        self.clauses.each_ref().map(|changes| !changes.is_empty())
    }

    /// 已合规的子句可能随父级先压平再重建。只报告原来不合规、最终落地的决定。
    pub(crate) fn confirmed(self, original: &str, rendered: &str) -> Vec<ClauseChange> {
        let mut active = self.active_classes();
        if !active.into_iter().any(|enabled| enabled) || original == rendered {
            return Vec::new();
        }
        let original_keywords = Self::keyword_spans(original, active);
        let rendered_keywords = Self::keyword_spans(rendered, active);
        for (class, enabled) in active.iter_mut().enumerate() {
            let left = &original_keywords[class];
            let right = &rendered_keywords[class];
            *enabled = *enabled
                && left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| original[left.start..left.end].eq_ignore_ascii_case(&rendered[right.start..right.end]));
        }
        if !active.into_iter().any(|enabled| enabled) {
            return Vec::new();
        }
        let original_sites = ClauseSite::collect(original, active);
        let rendered_sites = ClauseSite::collect(rendered, active);
        let mut confirmed = Vec::new();
        for (class, changes) in self.clauses.into_iter().enumerate() {
            if !active[class] {
                continue;
            }
            for changes in changes.chunk_by(|left, right| left.owner == right.owner) {
                let owner = changes[0].owner;
                let Some(before) = original_keywords[class].get(owner).and_then(|&keyword| ClauseSite::at(&original_sites, keyword)) else {
                    continue;
                };
                let Some(after) = ClauseSite::at(&rendered_sites, rendered_keywords[class][owner]) else {
                    continue;
                };
                before.confirm(after, original, rendered, changes, &mut confirmed);
            }
        }
        if active[KeywordClass::From as usize] || active.into_iter().filter(|&enabled| enabled).count() > 1 {
            confirmed.sort_unstable_by_key(|change| change.span);
        }
        confirmed
    }

    fn keywords(text: &str, active: [bool; CLASS_COUNT]) -> impl Iterator<Item = (KeywordClass, Span)> + '_ {
        crate::sql::core::lexer::tokens(text).into_iter().filter_map(move |token| {
            if token.kind != crate::sql::core::lexer::Kind::Word {
                return None;
            }
            let class = KeywordClass::ALL.into_iter().find(|&class| active[class as usize] && class.matches(token.text))?;
            Some((class, Span::new(token.start, token.start + token.text.len())))
        })
    }

    fn keyword_spans(text: &str, active: [bool; CLASS_COUNT]) -> [Vec<Span>; CLASS_COUNT] {
        let mut spans = [const { Vec::new() }; CLASS_COUNT];
        for (class, span) in Self::keywords(text, active) {
            spans[class as usize].push(span);
        }
        spans
    }
}
