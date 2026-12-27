//! 归因锚点：用关键字的词法顺序穿过现有的 token 和嵌套重排。

use crate::sql::core::{lexer, splitter};
use crate::sql::postgresql::dql::join::JoinStrategy;
use crate::sql::postgresql::dql::on::OnClause;
use crate::sql::postgresql::dql::util::{block_indent, line_indent};
use crate::sql::postgresql::dql::r#where;
use oh_my_lint_lib_core::span::Span;

use super::clause_decision::ClauseDecision;
use super::clause_rule::{CLASS_COUNT, ClauseChange, ClauseRule, KeywordClass};

pub(super) struct ClauseSite {
    keyword: Span,
    body: Span,
    indent: usize,
}

impl ClauseSite {
    pub(super) fn collect(text: &str, active: [bool; CLASS_COUNT]) -> Vec<Self> {
        let conditions = active[KeywordClass::Condition as usize];
        let selects = active[KeywordClass::Select as usize];
        let sources = active[KeywordClass::From as usize];
        let mut sites = Vec::new();
        for query in splitter::all_statements(text) {
            let query_text = &text[query.start..query.end];
            let query_indent = block_indent(text, query.start);
            for clause in splitter::clause_spans(query_text) {
                let start = query.start + clause.keyword_start;
                let body = Span::new(query.start + clause.body_start, query.start + clause.body_end);
                match clause.kind {
                    "select" if selects => sites.push(Self { keyword: Span::new(start, body.start), body, indent: 0 }),
                    "where" | "having" if conditions => {
                        sites.push(Self { keyword: Span::new(start, body.start), body, indent: query_indent });
                    }
                    "from" if sources || conditions => {
                        if sources {
                            sites.push(Self { keyword: Span::new(start, body.start), body, indent: query_indent });
                        }
                        if conditions {
                            for on in OnClause::clauses(&text[body.start..body.end]) {
                                let start = body.start + on.body_start;
                                sites.push(Self {
                                    keyword: Span::new(body.start + on.keyword_start, start),
                                    body: Span::new(start, body.start + on.body_end),
                                    indent: query_indent,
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

    pub(super) fn at(sites: &[Self], keyword: Span) -> Option<&Self> {
        sites.binary_search_by_key(&keyword, |site| site.keyword).ok().map(|index| &sites[index])
    }

    pub(super) fn confirm(&self, after: &Self, original: &str, rendered: &str, mut changes: &[ClauseDecision], confirmed: &mut Vec<ClauseChange>) {
        if let [head, tail @ ..] = changes
            && head.boundary.is_none()
        {
            confirmed.extend(self.confirm_one(after, original, rendered, head.rule, None));
            changes = tail;
        }
        if changes.is_empty() {
            return;
        }

        let mut before_boundaries = JoinStrategy::boundaries(&original[self.body.start..self.body.end]);
        let mut after_boundaries = JoinStrategy::boundaries(&rendered[after.body.start..after.body.end]);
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
            ClauseRule::Condition(strategy) => {
                let source_indent = line_indent(text, self.keyword.start);
                r#where::parse(body).layout_ok(body, strategy.mode(), self.indent, source_indent)
            }
            ClauseRule::Select(strategy) => strategy.mode().list_layout_ok(body),
            ClauseRule::From(strategy) => strategy.mode().list_layout_ok(body),
            ClauseRule::Join(_) => unreachable!("JOIN layouts require boundary-aware validation"),
        }
    }
}
