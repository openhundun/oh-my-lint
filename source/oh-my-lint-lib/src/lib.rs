//! 按 feature 聚合 SQL, Shell, Python, Dockerfile 与 Rust 实现的统一入口;

pub use oh_my_lint_lib_core as core;

#[cfg(feature = "dockerfile")]
pub use oh_my_lint_lib_dockerfile::dockerfile;

#[cfg(feature = "py")]
pub use oh_my_lint_lib_py::py;

#[cfg(feature = "rs")]
pub use oh_my_lint_lib_rs::rs;

#[cfg(feature = "sql")]
pub use oh_my_lint_lib_sql::sql;

#[cfg(feature = "sh")]
pub use oh_my_lint_lib_sh::sh;
