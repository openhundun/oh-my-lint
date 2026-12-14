//! 子句修复的规则族与关键字分类。

use crate::sql::postgresql::dql::from::FromStrategy;
use crate::sql::postgresql::dql::join::JoinStrategy;
use crate::sql::postgresql::dql::select::SelectStrategy;
use crate::sql::postgresql::dql::r#where::ConditionStrategy;
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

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

    pub(super) fn class(self) -> KeywordClass {
        match self {
            Self::Condition(_) => KeywordClass::Condition,
            Self::Select(_) => KeywordClass::Select,
            Self::From(_) | Self::Join(_) => KeywordClass::From,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum KeywordClass {
    Condition,
    Select,
    From,
}

impl KeywordClass {
    pub(super) const ALL: [Self; CLASS_COUNT] = [Self::Condition, Self::Select, Self::From];

    pub(super) fn matches(self, word: &str) -> bool {
        match self {
            Self::Condition => ["where", "having", "on"].iter().any(|keyword| word.eq_ignore_ascii_case(keyword)),
            Self::Select => word.eq_ignore_ascii_case("select"),
            Self::From => word.eq_ignore_ascii_case("from"),
        }
    }
}

pub(super) const CLASS_COUNT: usize = KeywordClass::From as usize + 1;
