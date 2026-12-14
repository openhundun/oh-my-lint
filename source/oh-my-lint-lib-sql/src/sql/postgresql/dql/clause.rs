//! 子句策略分发：每个关键字模块只决定自己的断行模式与元素版式。

use crate::sql::postgresql::dql::from::FromStrategy;
use crate::sql::postgresql::dql::group_by::GroupByStrategy;
use crate::sql::postgresql::dql::having;
use crate::sql::postgresql::dql::order_by::OrderByStrategy;
use crate::sql::postgresql::dql::select::SelectStrategy;
use crate::sql::postgresql::dql::r#where;
use crate::sql::splitter::{self, Connector, Element};

/// 期望的版式。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Break,
    Inline,
}

impl Mode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Break => "break",
            Self::Inline => "inline",
        }
    }

    pub(super) fn list_layout_ok(self, body: &str) -> bool {
        match self {
            Self::Break => body.starts_with('\n'),
            Self::Inline => !splitter::has_top_level_newline(body.trim_end()),
        }
    }

    /// 子句是否必须一元素一行；未识别的子句沿用通用阈值。
    pub(super) fn of(kind: &str, elements: &[Element]) -> Self {
        match kind {
            "select" => SelectStrategy::clause_mode(elements),
            "from" => FromStrategy::clause_mode(elements),
            "where" => r#where::mode(elements),
            "having" => having::mode(elements),
            "group by" => GroupByStrategy::clause_mode(elements),
            "order by" => OrderByStrategy::clause_mode(elements),
            _ => {
                // 通用规则：≥4 或含复杂表达式时逐元素断行。
                if elements.len() < 4 && !elements.iter().any(|element| crate::sql::decision::is_complex(&element.text, "")) {
                    Self::Inline
                } else {
                    Self::Break
                }
            }
        }
    }
}

/// `needs_break` 的兼容入口，DML 也复用同一套子句阈值。
pub(crate) fn needs_break(kind: &str, elements: &[Element]) -> bool {
    Mode::of(kind, elements) == Mode::Break
}

/// 条件连接词转成文本；首元素为 `and`，保持 `where 1 = 1` 的语料形态。
pub(crate) fn connector_word(connector: Connector) -> &'static str {
    match connector {
        Connector::Or => "or",
        _ => "and",
    }
}
