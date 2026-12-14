//! 按 feature 聚合 SQL 与 Shell 实现的统一入口;

pub use oh_my_lint_lib_core as core;

#[cfg(feature = "sql")]
pub use oh_my_lint_lib_sql::sql;

#[cfg(feature = "sh")]
pub use oh_my_lint_lib_sh::sh;
