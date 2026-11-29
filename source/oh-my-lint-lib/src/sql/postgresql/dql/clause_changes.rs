//! 子句布局修复的归因；用关键字的词法顺序穿过现有的 token 和嵌套重排。

use crate::model::RuleDoc;
use crate::span::Span;
use crate::sql::core::{lexer, splitter};
use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::from::FromStrategy;
use crate::sql::postgresql::dql::join::{self, JoinLayout, JoinStrategy};
use crate::sql::postgresql::dql::select::SelectStrategy;
use crate::sql::postgresql::dql::r#where::{self, ConditionStrategy};
use crate::sql::rules::{Changes, TokenMap};

pub(crate) struct ClauseChange {
    pub(crate) span: Span,
    pub(crate) rule: ClauseRule,
}

#[derive(Clone, Copy)]
pub(crate) enum ClauseRule {
    Condition(ConditionStrategy),
    Select(SelectStrategy),
    From(FromStrategy),
    Join(JoinStrategy),
}

impl ClauseRule {
    pub(crate) fn doc(self) -> &'static RuleDoc {
        match self {
            Self::Condition(strategy) => strategy.doc(),
            Self::Select(strategy) => strategy.doc(),
            Self::From(strategy) => strategy.doc(),
            Self::Join(strategy) => strategy.doc(),
        }
    }

    pub(crate) fn message(self, anchor: &str) -> String {
        let (layout, mode) = match self {
            Self::Condition(strategy) => ("condition layout", strategy.mode()),
            Self::Select(strategy) => ("projection layout", strategy.mode()),
            Self::From(strategy) => return format!("from source layout should be {}", strategy.mode().as_str()),
            Self::Join(strategy) => return strategy.mode().message().to_owned(),
        };
        format!("{} {layout} should be {}", anchor.to_ascii_lowercase(), mode.as_str())
    }

    fn class(self) -> KeywordClass {
        match self {
            Self::Condition(_) => KeywordClass::Condition,
            Self::Select(_) => KeywordClass::Select,
            Self::From(_) | Self::Join(_) => KeywordClass::From,
        }
    }
}

#[derive(Clone, Copy)]
enum KeywordClass {
    Condition,
    Select,
    From,
}

impl KeywordClass {
    const ALL: [Self; CLASS_COUNT] = [Self::Condition, Self::Select, Self::From];

    fn matches(self, word: &str) -> bool {
        match self {
            Self::Condition => ["where", "having", "on"].iter().any(|keyword| word.eq_ignore_ascii_case(keyword)),
            Self::Select => word.eq_ignore_ascii_case("select"),
            Self::From => word.eq_ignore_ascii_case("from"),
        }
    }
}

const CLASS_COUNT: usize = KeywordClass::From as usize + 1;

#[derive(Clone, Copy)]
struct ClauseDecision {
    owner: usize,
    boundary: Option<usize>,
    rule: ClauseRule,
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
        lexer::tokens(text).into_iter().filter_map(move |token| {
            if token.kind != lexer::Kind::Word {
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

struct ClauseSite {
    keyword: Span,
    body: Span,
    indent: usize,
}

impl ClauseSite {
    fn collect(text: &str, active: [bool; CLASS_COUNT]) -> Vec<Self> {
        let conditions = active[KeywordClass::Condition as usize];
        let selects = active[KeywordClass::Select as usize];
        let sources = active[KeywordClass::From as usize];
        let mut sites = Vec::new();
        for query in splitter::all_statements(text) {
            let query_text = &text[query.start..query.end];
            for clause in splitter::clause_spans(query_text) {
                let start = query.start + clause.keyword_start;
                let body = Span::new(query.start + clause.body_start, query.start + clause.body_end);
                match clause.kind {
                    "select" if selects => sites.push(Self { keyword: Span::new(start, body.start), body, indent: 0 }),
                    "where" | "having" if conditions => {
                        let indent = super::util::line_indent(text, start);
                        sites.push(Self { keyword: Span::new(start, body.start), body, indent });
                    }
                    "from" if sources || conditions => {
                        let indent = super::util::line_indent(text, start);
                        if sources {
                            sites.push(Self { keyword: Span::new(start, body.start), body, indent });
                        }
                        if conditions {
                            for on in super::on::clauses(&text[body.start..body.end]) {
                                let start = body.start + on.body_start;
                                sites.push(Self {
                                    keyword: Span::new(body.start + on.keyword_start, start),
                                    body: Span::new(start, body.start + on.body_end),
                                    indent,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        sites.sort_unstable_by_key(|site| site.keyword);
        sites.dedup_by_key(|site| site.keyword);
        sites
    }

    fn at(sites: &[Self], keyword: Span) -> Option<&Self> {
        sites.binary_search_by_key(&keyword, |site| site.keyword).ok().map(|index| &sites[index])
    }

    fn confirm(&self, after: &Self, original: &str, rendered: &str, mut changes: &[ClauseDecision], confirmed: &mut Vec<ClauseChange>) {
        if let [head, tail @ ..] = changes
            && head.boundary.is_none()
        {
            confirmed.extend(self.confirm_one(after, original, rendered, head.rule, None));
            changes = tail;
        }
        if changes.is_empty() {
            return;
        }

        let mut before_boundaries = join::boundaries(&original[self.body.start..self.body.end]);
        let mut after_boundaries = join::boundaries(&rendered[after.body.start..after.body.end]);
        let base = confirmed.len();
        // 两边共用逗号和 JOIN 的顺序编号；计数变化时不能归因到原边界。
        for ordinal in 0.. {
            match (before_boundaries.next(), after_boundaries.next()) {
                (Some(before), Some(rendered_boundary)) => {
                    if let [head, tail @ ..] = changes
                        && head.boundary == Some(ordinal)
                    {
                        confirmed.extend(self.confirm_one(after, original, rendered, head.rule, Some((before, rendered_boundary))));
                        changes = tail;
                    }
                }
                (None, None) => break,
                _ => {
                    confirmed.truncate(base);
                    break;
                }
            }
        }
    }

    fn confirm_one(&self, after: &Self, original: &str, rendered: &str, rule: ClauseRule, boundaries: Option<(lexer::Token<'_>, lexer::Token<'_>)>) -> Option<ClauseChange> {
        let (before, rendered_boundary) = boundaries.unzip();
        let changed = match rule {
            ClauseRule::Join(strategy) => {
                let layout = strategy.mode();
                layout.owns(before) && !layout.matches(original, self.body, self.indent, before) && layout.matches(rendered, after.body, after.indent, rendered_boundary)
            }
            _ => !self.matches(original, rule) && after.matches(rendered, rule),
        };
        let span = before.map_or(self.keyword, |token| Span::new(token.start, token.start + token.text.len()).shift(self.body.start));
        changed.then_some(ClauseChange { span, rule })
    }

    fn matches(&self, text: &str, rule: ClauseRule) -> bool {
        let body = &text[self.body.start..self.body.end];
        match rule {
            ClauseRule::Condition(strategy) => r#where::parse(body).layout_ok(body, strategy.mode(), self.indent),
            ClauseRule::Select(strategy) => strategy.mode().list_layout_ok(body),
            ClauseRule::From(strategy) => strategy.mode().list_layout_ok(body),
            ClauseRule::Join(_) => unreachable!("JOIN layouts require boundary-aware validation"),
        }
    }
}
