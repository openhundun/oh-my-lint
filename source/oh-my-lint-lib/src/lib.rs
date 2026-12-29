//! 按 feature 聚合 SQL, Shell, Python, Dockerfile, Java, Markdown, Rust, TypeScript 与 kubectl 实现的统一入口;

pub use oh_my_lint_lib_core as core;

#[cfg(feature = "dockerfile")]
pub use oh_my_lint_lib_dockerfile::dockerfile;

#[cfg(feature = "java")]
pub use oh_my_lint_lib_java::java;

#[cfg(feature = "kubectl")]
pub use oh_my_lint_lib_kubectl::kubectl;

#[cfg(feature = "md")]
pub use oh_my_lint_lib_md::md;

#[cfg(feature = "py")]
pub use oh_my_lint_lib_py::py;

#[cfg(feature = "rs")]
pub use oh_my_lint_lib_rs::rs;

#[cfg(feature = "sql")]
pub use oh_my_lint_lib_sql::sql;

#[cfg(feature = "sh")]
pub use oh_my_lint_lib_sh::sh;

#[cfg(feature = "ts")]
pub use oh_my_lint_lib_ts::ts;
