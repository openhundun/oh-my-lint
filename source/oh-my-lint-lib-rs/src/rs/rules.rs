//! Rust 规则族与规则元数据;

use oh_my_lint_lib_core::model::RuleDoc;

pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static SOURCE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "rs-absolute-paths",
        description: "Use function-local trait imports and absolute paths instead of top-level use declarations",
        applies_to: "Rust source files",
        when: "A use item is at module scope, is public, appears after a statement or outside a function body's leading items, or uses a glob/rename import.",
        layout: "Remove top-level and pub use declarations; keep only trait imports as leading use items directly in the function body, and write other crate, std, core, alloc, and external paths in full.",
        rationale: "Full paths keep references grep-friendly with no alias table; function-local trait imports have the smallest scope needed for method resolution.",
        before: "use std::collections::HashMap;\n\nfn load() -> HashMap<String, String> { HashMap::new() }",
        after: "fn load() -> std::collections::HashMap<String, String> { std::collections::HashMap::new() }",
    },
    RuleDoc {
        code: "rs-match-arm-order",
        description: "Order Some before None and Ok before Err match arms with wildcard arms last",
        applies_to: "Rust match expressions over Option and Result",
        when: "A None arm appears before Some, an Err arm appears before Ok, or a wildcard arm appears before an explicit Some/None/Ok/Err arm.",
        layout: "Put Some before None and Ok before Err; place _ fallback arms last. Only adjacent unguarded single-line inverted arms are swapped automatically.",
        rationale: "Presence and success arms read first; overlapping or guarded arms are never reordered automatically.",
        before: "match value {\n    Err(error) => return Err(error),\n    Ok(value) => value,\n}",
        after: "match value {\n    Ok(value) => value,\n    Err(error) => return Err(error),\n}",
    },
    RuleDoc {
        code: "rs-inline-generic-bounds",
        description: "Prefer inline generic bounds and reserve where clauses for clauses that need them",
        applies_to: "Rust generic declarations with where clauses",
        when: "A where clause contains only simple bounds on a declared type parameter that can be written inline.",
        layout: "Write bounds as <T: Trait> next to the type parameter; keep where clauses for higher-ranked bounds, projections, associated types, or complex clauses.",
        rationale: "Inline bounds keep the contract beside the parameter; where clauses are reserved for syntax that cannot be inlined.",
        before: "fn load<T>(value: T) -> T\nwhere\n    T: Clone,\n{\n    value\n}",
        after: "fn load<T: Clone>(value: T) -> T {\n    value\n}",
    },
    RuleDoc {
        code: "rs-linear-control-flow",
        description: "Keep library control flow expression-oriented",
        applies_to: "Rust functions other than main",
        when: "A non-main function contains an explicit return, break, continue, or compound assignment such as +=.",
        layout: "Use expression values, ?, Option/Result combinators, iterator adapters, and let-else guards; keep entry-point loops and printing in main.",
        rationale: "Expression-oriented flow reduces mutable counters and early jumps; clippy only covers part of these forms.",
        before: "fn count(values: &[i32]) -> usize {\n    let mut total = 0;\n    for value in values {\n        if *value > 0 {\n            total += 1;\n        }\n    }\n    total\n}",
        after: "fn count(values: &[i32]) -> usize {\n    values.iter().filter(|value| **value > 0).count()\n}",
    },
    RuleDoc {
        code: "rs-function-organization",
        description: "Keep library module tops to types, traits, impls, and constants",
        applies_to: "Rust module item lists",
        when: "A module defines a top-level free function other than main.",
        layout: "Move logic into impl blocks, traits, or namespace types; keep main in the entry module.",
        rationale: "Type ownership makes module structure predictable across the workspace; nested helpers remain allowed.",
        before: "fn load(path: &std::path::Path) -> std::io::Result<String> {\n    std::fs::read_to_string(path)\n}",
        after: "struct Loader;\n\nimpl Loader {\n    fn load(path: &std::path::Path) -> std::io::Result<String> {\n        std::fs::read_to_string(path)\n    }\n}",
    },
    RuleDoc {
        code: "rs-english-source",
        description: "Keep Rust string literals and output in English",
        applies_to: "Rust string literals",
        when: "A string literal contains CJK characters.",
        layout: "Write diagnostic, log, and CLI output strings in English; write Chinese prose in knowledge-base documents or project-configured comments.",
        rationale: "English output keeps logs and CI grep stable; comments follow project policy separately.",
        before: "println!(\"加载失败\");",
        after: "println!(\"load failed\");",
    },
    RuleDoc {
        code: "rs-serde-camel-case",
        description: "Declare camelCase JSON naming on serde containers",
        applies_to: "Rust structs and enums deriving Serialize or Deserialize",
        when: "A serde container has multi-word fields or variants and no container-level #[serde(rename_all = ...)] attribute.",
        layout: "Add #[serde(rename_all = \"camelCase\")] or an explicit protocol naming style at the container level; keep field-level renames for exceptions only.",
        rationale: "JSON consumers expect camelCase while Rust fields stay snake_case; serde owns the wire boundary.",
        before: "#[derive(serde::Serialize)]\nstruct UserInfo {\n    user_name: String,\n}",
        after: "#[derive(serde::Serialize)]\n#[serde(rename_all = \"camelCase\")]\nstruct UserInfo {\n    user_name: String,\n}",
    },
    RuleDoc {
        code: "rs-zero-source-tests",
        description: "Keep test code out of Rust source files",
        applies_to: "Rust source files",
        when: "An attribute is a test attribute or cfg(test) marker.",
        layout: "Keep crate source free of test attributes and modules; verify through project smoke scripts or an explicitly approved test surface.",
        rationale: "The workspace Rust repositories verify release binaries through script smoke tests and keep source minimal.",
        before: "#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {}\n}",
        after: "// no test code in source",
    },
];

static CARGO_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "rs-cargo-manifest-format",
        description: "Format Cargo.toml layout deterministically",
        applies_to: "Rust Cargo.toml manifests",
        when: "Cargo.toml layout, key ordering, alignment, trailing whitespace, or final newline differs from canonical layout.",
        layout: "Use LF, sort keys within each table, align = and trailing comments per table, collapse extra blank lines to one, and end with one LF.",
        rationale: "One canonical layout keeps manifest diffs free of whitespace churn; the Rust plugin owns Cargo.toml formatting.",
        before: "[package]\nversion = \"0.1.0\"\nname = \"app\"\n",
        after: "[package]\nname    = \"app\"\nversion = \"0.1.0\"\n",
    },
    RuleDoc {
        code: "rs-cargo-dotted-keys",
        description: "Expand dotted keys in Cargo manifest tables",
        applies_to: "Cargo.toml package and dependency tables",
        when: "A table such as [package], [dependencies], or [workspace.dependencies] uses dotted key syntax like edition.workspace = true.",
        layout: "Expand dotted tables recursively to inline tables such as edition = { workspace = true } and keep comments on the expanded key.",
        rationale: "Both forms are semantically equivalent; one explicit form removes mixed-style noise.",
        before: "[package]\nedition.workspace = true\n",
        after: "[package]\nedition = { workspace = true }\n",
    },
    RuleDoc {
        code: "rs-cargo-dependency-inline-table",
        description: "Write dependency entries as inline tables",
        applies_to: "Cargo.toml dependency tables including [workspace.dependencies]",
        when: "A dependency entry is a bare version string such as dep = \"1.2\".",
        layout: "Rewrite it as dep = { version = \"1.2\" } and move a trailing comment above the key.",
        rationale: "Inline tables make version, features, and default-features consistently visible.",
        before: "[dependencies]\nserde = \"1.0.229\"\n",
        after: "[dependencies]\nserde = { version = \"1.0.229\" }\n",
    },
    RuleDoc {
        code: "rs-cargo-features-fill",
        description: "Fill missing features arrays on member dependency entries",
        applies_to: "Cargo.toml member dependency tables with --features",
        when: "A member dependency entry lacks a features field and the --features option is enabled.",
        layout: "Add features = [] to each missing member dependency entry; leave workspace dependency definitions untouched.",
        rationale: "Explicit features arrays remove implicit defaults; this capability stays opt-in behind --features.",
        before: "[dependencies]\nserde = { version = \"1.0.229\", features = [\"derive\"] }\ntoml_edit = { version = \"0.25.19\" }\n",
        after: "[dependencies]\nserde = { version = \"1.0.229\", features = [\"derive\"] }\ntoml_edit = { version = \"0.25.19\", features = [] }\n",
    },
    RuleDoc {
        code: "rs-cargo-default-features",
        description: "Expand crates.io default features for explicit dependency versions",
        applies_to: "Cargo.toml member dependency entries with --default-features",
        when: "The --default-features option is enabled and a member dependency has an explicit bare numeric version; registry lookup failures are skipped.",
        layout: "Fetch the crates.io default feature list, merge it into features preserving existing order, and set default-features = false; skip inherited entries.",
        rationale: "The capability requires network access and is therefore explicit and opt-in.",
        before: "[dependencies]\nserde = { version = \"1.0.229\" }\n",
        after: "[dependencies]\nserde = { version = \"1.0.229\", default-features = false, features = [\"std\"] }\n",
    },
    RuleDoc {
        code: "rs-cargo-version-normalize",
        description: "Normalize bare numeric dependency versions to the shortest caret form",
        applies_to: "Cargo.toml dependency tables with --normalize-versions",
        when: "The --normalize-versions option is enabled and a bare numeric version has redundant trailing zeros.",
        layout: "Shorten 1.0.0 to 1 and 2.3.0 to 2.3; keep 0.0.x and versions with operators unchanged.",
        rationale: "Caret-equivalent versions should use their shortest form without changing semver meaning.",
        before: "[dependencies]\nserde = { version = \"1.0.0\" }\n",
        after: "[dependencies]\nserde = { version = \"1\" }\n",
    },
    RuleDoc {
        code: "rs-cargo-workspace-members",
        description: "Expand Cargo workspace members through cargo metadata",
        applies_to: "Cargo.toml inputs with --workspace",
        when: "The --workspace option is enabled and Cargo.toml paths are passed explicitly.",
        layout: "Run cargo metadata --no-deps --format-version 1 --manifest-path for each manifest, deduplicate member manifest paths, and process each Cargo.toml with the manifest rules.",
        rationale: "Cargo metadata resolves globs and exclude rules exactly as Cargo does.",
        before: "oh-my-lint check Cargo.toml",
        after: "oh-my-lint check --workspace Cargo.toml",
    },
    RuleDoc {
        code: "rs-cargo-sort",
        description: "Sort Cargo.toml dependency entries, workspace lists, nested dependency tables, and table headers",
        applies_to: "Cargo.toml dependency tables, workspace members/exclude arrays, and top-level table headers",
        when: "A dependency table key, nested dependency table header, workspace members or exclude array, or top-level table order differs from the Cargo sort order.",
        layout: "Sort dependency table keys lexically, sort workspace members and exclude string arrays lexically, sort nested dependency tables lexically, and order top-level tables as package, workspace, lib, bin, features, dependencies, build-dependencies, dev-dependencies before remaining tables.",
        rationale: "Lexical dependency and stable table order keep Cargo manifests predictable without adding a second TOML formatter configuration.",
        before: "[workspace]\nmembers = [\"crate-b\", \"crate-a\"]\n\n[dependencies]\nzeta = { version = \"1\" }\nalpha = { version = \"1\" }\n",
        after: "[workspace]\nmembers = [\"crate-a\", \"crate-b\"]\n\n[dependencies]\nalpha = { version = \"1\" }\nzeta  = { version = \"1\" }\n",
    },
];

static TOOLCHAIN_CODES: &[RuleDoc] = &[RuleDoc {
    code: "rs-toolchain-config-format",
    description: "Format Rust toolchain configuration TOML files",
    applies_to: "rustfmt.toml, clippy.toml, rust-toolchain.toml, and .cargo/config.toml",
    when: "A Rust toolchain config TOML file differs from canonical layout.",
    layout: "Use LF, sort keys within each table, align = and trailing comments per table, collapse extra blank lines to one, and end with one LF.",
    rationale: "Toolchain config formatting belongs to the Rust language plugin rather than generic TOML ownership.",
    before: "[toolchain]\ncomponents = [\"clippy\"]\nchannel = \"nightly\"\n",
    after: "[toolchain]\nchannel    = \"nightly\"\ncomponents = [\"clippy\"]\n",
}];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily {
        id: "rs-source",
        description: "Rust source path, match order, generics, control-flow, and source conventions",
        codes: SOURCE_CODES,
    },
    RuleFamily {
        id: "rs-cargo",
        description: "Rust Cargo manifest structure, formatting, and workspace rules",
        codes: CARGO_CODES,
    },
    RuleFamily { id: "rs-toolchain", description: "Rust toolchain configuration file rules", codes: TOOLCHAIN_CODES },
];

pub(crate) fn family_for_code(code: &str) -> &'static str {
    if code.starts_with("rs-cargo-") {
        "rs-cargo"
    } else if code.starts_with("rs-toolchain-") {
        "rs-toolchain"
    } else {
        "rs-source"
    }
}
