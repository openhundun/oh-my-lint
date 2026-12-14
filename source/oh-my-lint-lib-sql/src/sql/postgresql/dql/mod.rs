//! DQL 子句布局；每个子句只描述自己的输入/输出模式。

pub(crate) mod case;
pub(crate) mod checker;
pub(crate) mod clause;
pub(crate) mod clause_decision;
pub(crate) mod clause_rule;
mod clause_site;
pub(crate) mod fix;
pub(crate) mod from;
pub(crate) mod function;
pub(crate) mod group;
pub(crate) mod group_by;
mod having;
pub(crate) mod join;
mod on;
pub(crate) mod order_by;
pub(crate) mod rollup;
pub(crate) mod select;
pub(crate) mod set_op;
pub(crate) mod subquery;
mod util;
pub(crate) mod values;
pub(crate) mod r#where;
pub(crate) mod with;

pub(crate) use clause::Mode;
