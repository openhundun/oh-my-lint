//! Cargo 清单与工具链配置规则: 结构归一、可选依赖规则与规范 TOML 布局;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Severity};
use oh_my_lint_lib_core::span::Span;
use toml_edit::{Array, Decor, DocumentMut, InlineTable, Item, RawString, Table, Value};

use super::Options;
use crate::rs::rules::family_for_code;

const CODE_DOTTED_KEYS: &str = "rs-cargo-dotted-keys";
const CODE_DEPENDENCY_INLINE_TABLE: &str = "rs-cargo-dependency-inline-table";
const CODE_FEATURES_FILL: &str = "rs-cargo-features-fill";
const CODE_VERSION_NORMALIZE: &str = "rs-cargo-version-normalize";
const CODE_DEFAULT_FEATURES: &str = "rs-cargo-default-features";
const CODE_MANIFEST_FORMAT: &str = "rs-cargo-manifest-format";
const CODE_TOOLCHAIN_CONFIG_FORMAT: &str = "rs-toolchain-config-format";

pub(crate) struct ManifestFix {
    pub(crate) text: String,
    pub(crate) applied: Vec<String>,
    pub(crate) applied_codes: Vec<String>,
    pub(crate) remaining: Vec<LocatedFinding>,
}

#[derive(Clone, Debug)]
struct Violation {
    code: &'static str,
    message: String,
    span: Span,
}

pub(crate) fn analyze_manifest(path: &Path, text: &str, options: &Options) -> Result<Vec<LocatedFinding>> {
    let document = parse_manifest(path, text)?;
    let violations = detect_manifest(text, &document, options);
    Ok(violations.iter().map(|violation| located_finding(violation, text.len())).collect())
}

pub(crate) fn fix_manifest(path: &Path, text: &str, options: &Options) -> Result<ManifestFix> {
    let mut document = parse_manifest(path, text)?;
    let original_counts = count_codes(detect_manifest(text, &document, options).iter().map(|violation| violation.code));
    transform_document(&mut document, options);
    let final_text = render_canonical_layout(&mut document);
    let remaining = analyze_manifest(path, &final_text, options)?;
    if final_text == text && remaining.is_empty() {
        return Ok(ManifestFix { text: text.to_owned(), applied: Vec::new(), applied_codes: Vec::new(), remaining: Vec::new() });
    }
    let remaining_counts = count_codes(remaining.iter().filter_map(|located| located.finding.code.as_deref()));
    let mut applied_codes: Vec<String> = original_counts
        .into_iter()
        .filter(|(code, original_count)| remaining_counts.get(code.as_str()).copied().unwrap_or(0) < *original_count)
        .map(|(code, _)| code)
        .collect();
    applied_codes.sort();
    applied_codes.dedup();
    let mut applied: Vec<String> = applied_codes.iter().map(|code| family_for_code(code).to_owned()).collect();
    applied.sort();
    applied.dedup();
    Ok(ManifestFix { text: final_text, applied, applied_codes, remaining })
}

pub(crate) fn format_manifest(path: &Path, text: &str, options: &Options) -> Result<String> {
    let mut document = parse_manifest(path, text)?;
    transform_document(&mut document, options);
    Ok(render_canonical_layout(&mut document))
}

pub(crate) fn analyze_config(path: &Path, text: &str) -> Result<Vec<LocatedFinding>> {
    let mut document = parse_config(path, text)?;
    let canonical = render_canonical_layout(&mut document);
    if canonical == text {
        return Ok(Vec::new());
    }
    let violation = Violation {
        code: CODE_TOOLCHAIN_CONFIG_FORMAT,
        message: "toolchain config layout should match canonical formatting".to_owned(),
        span: first_differing_line_span(text, &canonical),
    };
    Ok(vec![located_finding(&violation, text.len())])
}

pub(crate) fn fix_config(path: &Path, text: &str) -> Result<ManifestFix> {
    let final_text = format_config(path, text)?;
    let remaining = analyze_config(path, &final_text)?;
    if final_text == text && remaining.is_empty() {
        return Ok(ManifestFix { text: text.to_owned(), applied: Vec::new(), applied_codes: Vec::new(), remaining: Vec::new() });
    }
    let (applied, applied_codes) = if final_text != text {
        (vec!["rs-toolchain".to_owned()], vec![CODE_TOOLCHAIN_CONFIG_FORMAT.to_owned()])
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(ManifestFix { text: final_text, applied, applied_codes, remaining })
}

pub(crate) fn format_config(path: &Path, text: &str) -> Result<String> {
    let mut document = parse_config(path, text)?;
    Ok(render_canonical_layout(&mut document))
}

pub(crate) fn workspace_manifest_paths(path: &Path) -> Result<Vec<PathBuf>> {
    let output = Command::new("cargo")
        .arg("metadata")
        .arg("--no-deps")
        .arg("--format-version")
        .arg("1")
        .arg("--manifest-path")
        .arg(path)
        .output()
        .map_err(|error| Error::Unsupported(format!("cargo metadata failed for {}: {error}", path.display())))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Unsupported(format!("cargo metadata failed for {}: {}", path.display(), stderr.trim())));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let record = serde_json::from_str::<serde_json::Value>(&stdout).map_err(|error| Error::Unsupported(format!("invalid cargo metadata output: {error}")))?;
    let packages = record
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Error::Unsupported("invalid cargo metadata output: missing packages".to_owned()))?;
    let mut paths = Vec::with_capacity(packages.len());
    for package in packages {
        let manifest_path = package
            .get("manifest_path")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Unsupported("invalid cargo metadata output: missing package manifest_path".to_owned()))?;
        paths.push(PathBuf::from(manifest_path));
    }
    Ok(paths)
}

fn parse_manifest(path: &Path, text: &str) -> Result<DocumentMut> {
    text.parse::<DocumentMut>()
        .map_err(|error| Error::Unsupported(format!("{}: could not parse Cargo.toml: {error}", path.display())))
}

fn parse_config(path: &Path, text: &str) -> Result<DocumentMut> {
    text.parse::<DocumentMut>()
        .map_err(|error| Error::Unsupported(format!("{}: could not parse TOML config: {error}", path.display())))
}

fn count_codes<'a>(codes: impl Iterator<Item = &'a str>) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for code in codes {
        *counts.entry(code.to_owned()).or_insert(0) += 1;
    }
    counts
}

fn located_finding(violation: &Violation, text_len: usize) -> LocatedFinding {
    LocatedFinding {
        block_span: Span::new(0, text_len),
        finding: Finding {
            rule: family_for_code(violation.code).to_owned(),
            code: Some(violation.code.to_owned()),
            severity: Severity::Warning,
            message: violation.message.clone(),
            span: violation.span,
            fix: None,
        },
        fixable: true,
    }
}

fn transform_document(document: &mut DocumentMut, options: &Options) {
    apply_dotted_keys(document.as_table_mut());
    apply_inline_tables(document.as_table_mut());
    if options.features {
        apply_features_fill(document.as_table_mut());
    }
    if options.normalize_versions {
        apply_version_normalize(document.as_table_mut());
    }
    if options.default_features {
        apply_defaults(document.as_table_mut(), &mut |_, _| {});
    }
}

fn detect_manifest(text: &str, document: &DocumentMut, options: &Options) -> Vec<Violation> {
    let mut violations = Vec::new();
    detect_dotted_keys(&mut violations, text, document.as_table());
    detect_inline_tables(&mut violations, text, document.as_table());
    if options.features {
        detect_features_fill(&mut violations, text, document.as_table());
    }
    if options.normalize_versions {
        detect_version_normalize(&mut violations, text, document.as_table());
    }
    if options.default_features {
        detect_default_features(&mut violations, text, document);
    }
    let mut layout_document = document.clone();
    let canonical = render_canonical_layout(&mut layout_document);
    if canonical != text {
        violations.push(Violation {
            code: CODE_MANIFEST_FORMAT,
            message: "Cargo.toml layout should match canonical formatting".to_owned(),
            span: first_differing_line_span(text, &canonical),
        });
    }
    violations.sort_by(|left, right| (left.span.start, left.span.end, left.code).cmp(&(right.span.start, right.span.end, right.code)));
    violations
}

fn is_expandable(path: &[String]) -> bool {
    path.last()
        .is_some_and(|segment| matches!(segment.as_str(), "package" | "dependencies" | "dev-dependencies" | "build-dependencies"))
}

fn is_dependency(path: &[String]) -> bool {
    path.last()
        .is_some_and(|segment| matches!(segment.as_str(), "dependencies" | "dev-dependencies" | "build-dependencies"))
}

fn is_member_dependency(path: &[String]) -> bool {
    is_dependency(path) && !path.first().is_some_and(|segment| segment == "workspace")
}

fn visit_tables(root: &mut Table, visitor: &mut dyn FnMut(&mut Table, &[String]) -> usize) -> usize {
    let mut path = Vec::new();
    visit_tables_nested(root, &mut path, visitor)
}

fn visit_tables_nested(table: &mut Table, path: &mut Vec<String>, visitor: &mut dyn FnMut(&mut Table, &[String]) -> usize) -> usize {
    let ordinary_table_iter = table.iter_mut().filter_map(|(key, item)| {
        let ordinary_sub_table = item.as_table_mut().filter(|sub_table| !sub_table.is_dotted())?;
        Some((key, ordinary_sub_table))
    });
    ordinary_table_iter
        .map(|(key, sub_table)| {
            path.push(key.get().to_string());
            let current_count = visitor(sub_table, path);
            let descendant_count = visit_tables_nested(sub_table, path, visitor);
            path.pop();
            current_count + descendant_count
        })
        .sum()
}

fn visit_tables_ref(table: &Table, path: &mut Vec<String>, visitor: &mut dyn FnMut(&Table, &[String])) {
    for (key, item) in table.iter() {
        if let Some(sub_table) = item.as_table().filter(|sub_table| !sub_table.is_dotted()) {
            path.push(key.to_owned());
            visitor(sub_table, path);
            visit_tables_ref(sub_table, path, visitor);
            path.pop();
        }
    }
}

fn collect_comments_from_dotted_table(dotted_table: &Table, comment_list: &mut Vec<String>) {
    for (leaf_key, leaf_item) in dotted_table.iter() {
        if let Some(prefix_text) = dotted_table.key(leaf_key).and_then(|key| key.leaf_decor().prefix()).and_then(RawString::as_str) {
            for line in prefix_text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('#') {
                    comment_list.push(trimmed.to_owned());
                }
            }
        }
        match leaf_item {
            Item::Table(nested_table) => collect_comments_from_dotted_table(nested_table, comment_list),
            _ => {
                if let Some(trailing_text) = leaf_item.as_value().and_then(|value| value.decor().suffix()).and_then(RawString::as_str) {
                    let trimmed = trailing_text.trim();
                    if trimmed.starts_with('#') {
                        comment_list.push(trimmed.to_owned());
                    }
                }
            }
        }
    }
}

fn apply_dotted_keys(root: &mut Table) -> usize {
    visit_tables(root, &mut |table, path| {
        if !is_expandable(path) {
            return 0;
        }
        let mut count = 0;
        for (mut key, item) in table.iter_mut() {
            let Some(dotted_table) = item.as_table_mut().filter(|dotted_table| dotted_table.is_dotted()) else {
                continue;
            };
            let key_count = dotted_table.len();
            let mut comment_list = Vec::new();
            collect_comments_from_dotted_table(dotted_table, &mut comment_list);
            let dotted_owned = std::mem::take(dotted_table);
            let inline_value = dotted_table_into_value(dotted_owned);
            *item = Item::Value(inline_value);
            if !comment_list.is_empty() {
                key.leaf_decor_mut().set_prefix(comment_list.join("\n") + "\n");
            }
            count += key_count;
        }
        count
    })
}

fn dotted_table_into_value(dotted_table: Table) -> Value {
    let mut inline_table = InlineTable::new();
    for (key, item) in dotted_table.into_iter() {
        if let Some(value) = item_into_inline_value(item) {
            inline_table.insert(key, value);
        }
    }
    inline_table.fmt();
    Value::InlineTable(inline_table)
}

fn item_into_inline_value(item: Item) -> Option<Value> {
    match item {
        Item::Value(value) => Some(value),
        Item::Table(nested_table) => Some(dotted_table_into_value(nested_table)),
        Item::None | Item::ArrayOfTables(_) => None,
    }
}

fn apply_inline_tables(root: &mut Table) -> usize {
    visit_tables(root, &mut |table, path| {
        if !is_dependency(path) {
            return 0;
        }
        let mut count = 0;
        for (mut key, item) in table.iter_mut() {
            if !matches!(item, Item::Value(Value::String(_))) {
                continue;
            }
            let Item::Value(old_value) = std::mem::replace(item, Item::None) else {
                continue;
            };
            let relocated_comment = trailing_comment_text(&old_value);
            let mut inline_table = InlineTable::new();
            inline_table.insert("version", old_value);
            inline_table.fmt();
            *item = Item::Value(Value::InlineTable(inline_table));
            if let Some(comment) = relocated_comment {
                append_relocated_comment(&mut key, &comment);
            }
            count += 1;
        }
        count
    })
}

fn apply_features_fill(root: &mut Table) -> usize {
    visit_tables(root, &mut |table, path| {
        if !is_member_dependency(path) {
            return 0;
        }
        let mut count = 0;
        for (mut key, item) in table.iter_mut() {
            let changed = match item {
                Item::Value(Value::InlineTable(inline_table)) => {
                    if inline_table.contains_key("features") {
                        false
                    } else {
                        inline_table.insert("features", empty_feature_list_value());
                        inline_table.fmt();
                        true
                    }
                }
                Item::Value(_) => {
                    let Item::Value(old_value) = std::mem::replace(item, Item::None) else {
                        continue;
                    };
                    let relocated_comment = trailing_comment_text(&old_value);
                    let mut inline_table = InlineTable::new();
                    inline_table.insert("version", old_value);
                    inline_table.insert("features", empty_feature_list_value());
                    inline_table.fmt();
                    *item = Item::Value(Value::InlineTable(inline_table));
                    if let Some(comment) = relocated_comment {
                        append_relocated_comment(&mut key, &comment);
                    }
                    true
                }
                Item::Table(sub_table) => {
                    if sub_table.contains_key("features") {
                        false
                    } else {
                        sub_table.insert("features", Item::Value(empty_feature_list_value()));
                        true
                    }
                }
                _ => false,
            };
            if changed {
                count += 1;
            }
        }
        count
    })
}

fn apply_version_normalize(root: &mut Table) -> usize {
    visit_tables(root, &mut |table, path| {
        if !is_dependency(path) {
            return 0;
        }
        let mut count = 0;
        for (_, item) in table.iter_mut() {
            let changed = match item {
                Item::Value(Value::InlineTable(inline_table)) => inline_table.get_mut("version").is_some_and(normalize_version_value),
                Item::Table(sub_table) => sub_table.get_mut("version").is_some_and(normalize_version_item),
                Item::Value(_) => normalize_version_item(item),
                _ => false,
            };
            if changed {
                count += 1;
            }
        }
        count
    })
}

fn normalize_version_item(item: &mut Item) -> bool {
    match item.as_value_mut() {
        Some(value) => normalize_version_value(value),
        None => false,
    }
}

fn normalize_version_value(old_value: &mut Value) -> bool {
    let Some(normalized_text) = old_value.as_str().and_then(VersionUtil::normalize_version_text) else {
        return false;
    };
    let parser_item = toml_edit::value(normalized_text);
    let Item::Value(new_value) = parser_item else {
        return false;
    };
    let stolen_decor = std::mem::take(old_value.decor_mut());
    *old_value = new_value;
    *old_value.decor_mut() = stolen_decor;
    true
}

fn apply_defaults(root: &mut Table, on_changed: &mut dyn FnMut(&[String], &str)) -> usize {
    visit_tables(root, &mut |table, path| {
        if !is_member_dependency(path) {
            return 0;
        }
        let mut count = 0;
        for (mut key, item) in table.iter_mut() {
            let dependency_name = key.get().to_owned();
            let (explicit_version, inherited) = match item {
                Item::Value(Value::String(string_value)) => (Some(string_value.value().clone()), false),
                Item::Value(Value::InlineTable(inline_table)) => (
                    inline_table.get("version").and_then(Value::as_str).map(str::to_owned),
                    inline_table.get("workspace").and_then(Value::as_bool) == Some(true),
                ),
                Item::Table(sub_table) => (
                    sub_table.get("version").and_then(Item::as_str).map(str::to_owned),
                    sub_table.get("workspace").and_then(Item::as_bool) == Some(true),
                ),
                _ => (None, false),
            };
            let Some(version_text) = explicit_version.filter(|_| !inherited) else {
                continue;
            };
            if VersionUtil::bare_numeric_version_segment_list(&version_text).is_none() {
                eprintln!("oh-my-lint rs-cargo: skipping {dependency_name}: version '{version_text}' is not a bare numeric requirement");
                continue;
            }
            let default_feature_list = match fetch_version_features_json(&dependency_name, &version_text) {
                Ok(Some(json_text)) => default_features_from_json(&json_text),
                Ok(None) => {
                    eprintln!("oh-my-lint rs-cargo: skipping {dependency_name}: {dependency_name}/{version_text} not found on crates.io");
                    None
                }
                Err(error) => {
                    eprintln!("oh-my-lint rs-cargo: skipping {dependency_name}: registry fetch failed: {error}");
                    None
                }
            };
            let Some(default_feature_list) = default_feature_list.filter(|feature_list| !feature_list.is_empty()) else {
                continue;
            };
            let changed = match item {
                Item::Value(Value::String(_)) => {
                    let Item::Value(old_value) = std::mem::replace(item, Item::None) else {
                        continue;
                    };
                    let relocated_comment = trailing_comment_text(&old_value);
                    let mut inline_table = InlineTable::new();
                    inline_table.insert("version", old_value);
                    inline_table.insert("default-features", Value::from(false));
                    inline_table.insert("features", feature_list_value(&default_feature_list));
                    inline_table.fmt();
                    *item = Item::Value(Value::InlineTable(inline_table));
                    if let Some(comment) = relocated_comment {
                        append_relocated_comment(&mut key, &comment);
                    }
                    true
                }
                Item::Value(Value::InlineTable(_)) | Item::Table(_) => {
                    let changed = item.as_table_like_mut().is_some_and(|table_like| {
                        let feature_array = table_like.get("features").and_then(Item::as_value).and_then(Value::as_array);
                        let existing_feature_list: Vec<String> = feature_array.map(|array| array.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
                        let merged_feature_list = default_feature_list.iter().fold(existing_feature_list.clone(), |mut merged_feature_list, feature| {
                            if !merged_feature_list.contains(feature) {
                                merged_feature_list.push(feature.clone());
                            }
                            merged_feature_list
                        });
                        let features_changed = merged_feature_list != existing_feature_list;
                        if features_changed {
                            match table_like.get_mut("features") {
                                Some(Item::Value(old_value)) => {
                                    let stolen_decor = std::mem::take(old_value.decor_mut());
                                    *old_value = feature_list_value(&merged_feature_list);
                                    *old_value.decor_mut() = stolen_decor;
                                }
                                _ => {
                                    table_like.insert("features", Item::Value(feature_list_value(&merged_feature_list)));
                                }
                            }
                        }
                        let default_features_changed = table_like.get("default-features").and_then(Item::as_value).and_then(Value::as_bool) != Some(false);
                        if default_features_changed {
                            match table_like.get_mut("default-features") {
                                Some(Item::Value(old_value)) => {
                                    let stolen_decor = std::mem::take(old_value.decor_mut());
                                    *old_value = Value::from(false);
                                    *old_value.decor_mut() = stolen_decor;
                                }
                                _ => {
                                    table_like.insert("default-features", Item::Value(Value::from(false)));
                                }
                            }
                        }
                        features_changed || default_features_changed
                    });
                    if changed && let Item::Value(Value::InlineTable(inline_table)) = item {
                        inline_table.fmt();
                    }
                    changed
                }
                _ => false,
            };
            if changed {
                count += 1;
                on_changed(path, &dependency_name);
            }
        }
        count
    })
}

fn detect_dotted_keys(violations: &mut Vec<Violation>, text: &str, root: &Table) {
    let mut path = Vec::new();
    visit_tables_ref(root, &mut path, &mut |table, path| {
        if !is_expandable(path) {
            return;
        }
        for (outer_key, item) in table.iter() {
            let Some(dotted_table) = item.as_table().filter(|dotted_table| dotted_table.is_dotted()) else {
                continue;
            };
            let span = key_line_span(text, path, outer_key);
            for (leaf_key, _) in dotted_table.iter() {
                violations.push(Violation {
                    code: CODE_DOTTED_KEYS,
                    message: format!("dotted key `{outer_key}.{leaf_key}` should be expanded to an inline table"),
                    span,
                });
            }
        }
    });
}

fn detect_inline_tables(violations: &mut Vec<Violation>, text: &str, root: &Table) {
    let mut path = Vec::new();
    visit_tables_ref(root, &mut path, &mut |table, path| {
        if !is_dependency(path) {
            return;
        }
        for (key, item) in table.iter() {
            if matches!(item, Item::Value(Value::String(_))) {
                violations.push(Violation {
                    code: CODE_DEPENDENCY_INLINE_TABLE,
                    message: format!("dependency `{key}` should use an inline table with version"),
                    span: key_line_span(text, path, key),
                });
            }
        }
    });
}

fn detect_features_fill(violations: &mut Vec<Violation>, text: &str, root: &Table) {
    let mut path = Vec::new();
    visit_tables_ref(root, &mut path, &mut |table, path| {
        if !is_member_dependency(path) {
            return;
        }
        for (key, item) in table.iter() {
            let missing = match item {
                Item::Value(Value::InlineTable(inline_table)) => !inline_table.contains_key("features"),
                Item::Value(_) => true,
                Item::Table(sub_table) => !sub_table.contains_key("features"),
                _ => false,
            };
            if missing {
                violations.push(Violation {
                    code: CODE_FEATURES_FILL,
                    message: format!("dependency `{key}` is missing features"),
                    span: key_line_span(text, path, key),
                });
            }
        }
    });
}

fn detect_version_normalize(violations: &mut Vec<Violation>, text: &str, root: &Table) {
    let mut path = Vec::new();
    visit_tables_ref(root, &mut path, &mut |table, path| {
        if !is_dependency(path) {
            return;
        }
        for (key, item) in table.iter() {
            let version_text = match item {
                Item::Value(Value::InlineTable(inline_table)) => inline_table.get("version").and_then(Value::as_str),
                Item::Value(value) => value.as_str(),
                Item::Table(sub_table) => sub_table.get("version").and_then(Item::as_str),
                _ => None,
            };
            if let Some(normalized) = version_text.and_then(VersionUtil::normalize_version_text) {
                violations.push(Violation {
                    code: CODE_VERSION_NORMALIZE,
                    message: format!("dependency `{key}` version `{}` should be normalized to `{normalized}`", version_text.unwrap_or_default()),
                    span: key_line_span(text, path, key),
                });
            }
        }
    });
}

fn detect_default_features(violations: &mut Vec<Violation>, text: &str, document: &DocumentMut) {
    let mut clone = document.clone();
    let mut changed_entries = Vec::new();
    apply_defaults(clone.as_table_mut(), &mut |path, name| changed_entries.push((path.to_vec(), name.to_owned())));
    for (path, name) in changed_entries {
        violations.push(Violation {
            code: CODE_DEFAULT_FEATURES,
            message: format!("dependency `{name}` should merge default features and set default-features = false"),
            span: key_line_span(text, &path, &name),
        });
    }
}

fn feature_list_value(feature_list: &[String]) -> Value {
    let mut array = Array::new();
    for feature in feature_list {
        array.push(feature.as_str());
    }
    array.fmt();
    Value::Array(array)
}

fn empty_feature_list_value() -> Value {
    Value::Array(Array::new())
}

fn trailing_comment_text(value: &Value) -> Option<String> {
    value
        .decor()
        .suffix()
        .and_then(RawString::as_str)
        .map(str::trim)
        .filter(|text| text.starts_with('#'))
        .map(str::to_owned)
}

fn append_relocated_comment(key: &mut toml_edit::KeyMut<'_>, comment: &str) {
    let mut prefix_text = key.leaf_decor().prefix().and_then(RawString::as_str).unwrap_or("").to_owned();
    if !prefix_text.is_empty() && !prefix_text.ends_with('\n') {
        prefix_text.push('\n');
    }
    prefix_text.push_str(comment);
    prefix_text.push('\n');
    key.leaf_decor_mut().set_prefix(prefix_text);
}

fn fetch_version_features_json(name: &str, version: &str) -> std::result::Result<Option<String>, String> {
    let url = format!("https://crates.io/api/v1/crates/{name}/{version}");
    match ureq::get(&url).set("user-agent", "oh-my-lint-rs/0.1.0").call() {
        Ok(response) => response.into_string().map(Some).map_err(|error| error.to_string()),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn default_features_from_json(json_text: &str) -> Option<Vec<String>> {
    let response = serde_json::from_str::<serde_json::Value>(json_text).ok()?;
    let default_features = response.get("version")?.get("features")?.get("default")?.as_array()?;
    let mut feature_list = Vec::with_capacity(default_features.len());
    for feature in default_features {
        feature_list.push(feature.as_str()?.to_owned());
    }
    Some(feature_list)
}

struct VersionUtil;

impl VersionUtil {
    fn bare_numeric_version_segment_list(version_text: &str) -> Option<Vec<u64>> {
        let segment_count = version_text.split('.').take(4).count();
        (segment_count <= 3).then_some(())?;
        version_text.split('.').try_fold(Vec::with_capacity(segment_count), |mut number_list, segment| {
            (!segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())).then_some(())?;
            number_list.push(segment.parse::<u64>().ok()?);
            Some(number_list)
        })
    }

    fn normalize_version_text(version_text: &str) -> Option<String> {
        let number_list = Self::bare_numeric_version_segment_list(version_text)?;
        let normalized_segment_count = match number_list.as_slice() {
            [major, 0] | [major, 0, 0] if *major != 0 => 1,
            [major, minor, 0] if *major != 0 || *minor != 0 => 2,
            _ => number_list.len(),
        };
        let has_redundant_trailing_zeros = normalized_segment_count != number_list.len();
        let needs_normalization = has_redundant_trailing_zeros || version_text.split('.').any(|segment| segment.len() > 1 && segment.starts_with('0'));
        needs_normalization.then(|| match &number_list[..normalized_segment_count] {
            [major] => major.to_string(),
            [major, minor] => format!("{major}.{minor}"),
            [major, minor, patch] => format!("{major}.{minor}.{patch}"),
            _ => version_text.to_owned(),
        })
    }
}

fn render_canonical_layout(document: &mut DocumentMut) -> String {
    canonicalize_table(document.as_table_mut());
    let rendered = document.to_string();
    let normalized = rendered.replace("\r\n", "\n").replace('\r', "\n");
    format_layout(&normalized)
}

fn canonicalize_table(table: &mut Table) {
    for (_, item) in table.iter_mut() {
        match item {
            Item::Value(value) => canonicalize_value(value),
            Item::Table(sub_table) => canonicalize_table(sub_table),
            Item::ArrayOfTables(array_of_tables) => {
                for sub_table in array_of_tables.iter_mut() {
                    canonicalize_table(sub_table);
                }
            }
            Item::None => {}
        }
    }
    sort_table_entries(table);
}

fn canonicalize_value(value: &mut Value) {
    match value {
        Value::InlineTable(inline_table) => {
            for (_, child) in inline_table.iter_mut() {
                canonicalize_value(child);
            }
            if !inline_table_has_internal_comments(inline_table) {
                inline_table.fmt();
                inline_table.set_trailing_comma(false);
                inline_table.set_trailing("");
            }
        }
        Value::Array(array) => {
            for child in array.iter_mut() {
                canonicalize_value(child);
            }
            if !array_has_internal_comments(array) {
                array.fmt();
            }
        }
        Value::String(_) | Value::Integer(_) | Value::Float(_) | Value::Boolean(_) | Value::Datetime(_) => {}
    }
}

fn sort_table_entries(table: &mut Table) {
    let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    let mut entries = Vec::with_capacity(keys.len());
    for key in &keys {
        if let Some((parsed_key, item)) = table.remove_entry(key) {
            let value_like = item.is_value() || item.as_table().is_some_and(Table::is_dotted);
            entries.push((parsed_key.get().to_owned(), parsed_key, item, value_like));
        }
    }
    let mut flags = Vec::with_capacity(entries.len());
    let mut value_entries = Vec::new();
    let mut other_entries = Vec::new();
    for (sort_key, parsed_key, item, value_like) in entries {
        flags.push(value_like);
        if value_like {
            value_entries.push((sort_key, parsed_key, item));
        } else {
            other_entries.push((parsed_key, item));
        }
    }
    value_entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut value_iter = value_entries.into_iter();
    let mut other_iter = other_entries.into_iter();
    for value_like in flags {
        let entry = if value_like {
            value_iter.next().map(|(_, parsed_key, item)| (parsed_key, item))
        } else {
            other_iter.next()
        };
        if let Some((parsed_key, item)) = entry {
            table.insert_formatted(&parsed_key, item);
        }
    }
}

fn raw_string_has_comment(raw: &RawString) -> bool {
    raw.as_str().is_some_and(|text| text.contains('#'))
}

fn decor_has_comment(decor: &Decor) -> bool {
    decor.prefix().is_some_and(raw_string_has_comment) || decor.suffix().is_some_and(raw_string_has_comment)
}

fn value_has_comments(value: &Value) -> bool {
    if decor_has_comment(value.decor()) {
        return true;
    }
    match value {
        Value::InlineTable(inline_table) => inline_table_has_internal_comments(inline_table),
        Value::Array(array) => array_has_internal_comments(array),
        _ => false,
    }
}

fn inline_table_has_internal_comments(inline_table: &InlineTable) -> bool {
    if raw_string_has_comment(inline_table.trailing()) {
        return true;
    }
    for (key, value) in inline_table.iter() {
        if let Some(parsed_key) = inline_table.key(key)
            && (decor_has_comment(parsed_key.leaf_decor()) || decor_has_comment(parsed_key.dotted_decor()))
        {
            return true;
        }
        if value_has_comments(value) {
            return true;
        }
    }
    false
}

fn array_has_internal_comments(array: &Array) -> bool {
    if raw_string_has_comment(array.trailing()) {
        return true;
    }
    array.iter().any(value_has_comments)
}

fn format_layout(rendered: &str) -> String {
    enum LayoutLine {
        Blank,
        Header(String),
        Raw(String),
        KeyValue { section: usize, key: String, value: String, comment: Option<String> },
    }

    let mut section = 0usize;
    let mut max_key_widths = vec![0usize];
    let mut max_value_widths = vec![0usize];
    let mut lines = Vec::new();
    for raw_line in rendered.split('\n') {
        let line = raw_line.trim_end_matches([' ', '\t', '\r']).to_owned();
        if line.trim().is_empty() {
            lines.push(LayoutLine::Blank);
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            section += 1;
            max_key_widths.push(0);
            max_value_widths.push(0);
            lines.push(LayoutLine::Header(line));
            continue;
        }
        if trimmed.starts_with('#') {
            lines.push(LayoutLine::Raw(line));
            continue;
        }
        if let Some((key, value, comment)) = split_key_value(&line) {
            let key_width = key.chars().count();
            let value_width = value.chars().count();
            if max_key_widths[section] < key_width {
                max_key_widths[section] = key_width;
            }
            if max_value_widths[section] < value_width {
                max_value_widths[section] = value_width;
            }
            lines.push(LayoutLine::KeyValue { section, key, value, comment });
        } else {
            lines.push(LayoutLine::Raw(line));
        }
    }

    let mut output: Vec<String> = Vec::with_capacity(lines.len());
    let mut previous_blank = false;
    for line in lines {
        match line {
            LayoutLine::Blank => {
                if !previous_blank {
                    output.push(String::new());
                    previous_blank = true;
                }
            }
            LayoutLine::Header(line) | LayoutLine::Raw(line) => {
                output.push(line);
                previous_blank = false;
            }
            LayoutLine::KeyValue { section, key, value, comment } => {
                let key_padding = max_key_widths[section].saturating_sub(key.chars().count());
                let mut rendered_line = format!("{key}{} = {value}", " ".repeat(key_padding));
                if let Some(comment) = comment {
                    let value_padding = max_value_widths[section].saturating_sub(value.chars().count()) + 1;
                    rendered_line.push_str(&" ".repeat(value_padding));
                    rendered_line.push_str(&comment);
                }
                output.push(rendered_line);
                previous_blank = false;
            }
        }
    }
    while output.last().is_some_and(String::is_empty) {
        output.pop();
    }
    if output.is_empty() {
        return String::new();
    }
    output.join("\n") + "\n"
}

fn split_key_value(line: &str) -> Option<(String, String, Option<String>)> {
    let source = line.trim_start();
    let bytes = source.as_bytes();
    let mut index = 0usize;
    let mut quote = None;
    let mut separator = None;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            None => match byte {
                b'"' => {
                    quote = Some(b'"');
                    index += 1;
                }
                b'\'' => {
                    quote = Some(b'\'');
                    index += 1;
                }
                b'#' => return None,
                b'=' => {
                    separator = Some(index);
                    break;
                }
                _ => index += 1,
            },
            Some(b'"') => {
                if byte == b'\\' {
                    index += 2;
                } else if byte == b'"' {
                    quote = None;
                    index += 1;
                } else {
                    index += 1;
                }
            }
            Some(_) => {
                if byte == b'\'' {
                    quote = None;
                }
                index += 1;
            }
        }
    }
    let separator = separator?;
    let key = source[..separator].trim();
    if key.is_empty() {
        return None;
    }
    let rest = source[separator + 1..].trim_start();
    let (value, comment) = split_value_comment(rest);
    Some((key.to_owned(), value, comment))
}

fn split_value_comment(rest: &str) -> (String, Option<String>) {
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum ScanState {
        Normal,
        Basic,
        Literal,
        MultilineBasic,
        MultilineLiteral,
    }

    let bytes = rest.as_bytes();
    let mut state = ScanState::Normal;
    let mut index = 0usize;
    let mut comment_start = None;
    while index < bytes.len() {
        match state {
            ScanState::Normal => {
                if bytes[index..].starts_with(b"\"\"\"") {
                    state = ScanState::MultilineBasic;
                    index += 3;
                } else if bytes[index..].starts_with(b"'''") {
                    state = ScanState::MultilineLiteral;
                    index += 3;
                } else if bytes[index] == b'"' {
                    state = ScanState::Basic;
                    index += 1;
                } else if bytes[index] == b'\'' {
                    state = ScanState::Literal;
                    index += 1;
                } else if bytes[index] == b'#' {
                    comment_start = Some(index);
                    break;
                } else {
                    index += 1;
                }
            }
            ScanState::Basic => {
                if bytes[index] == b'\\' {
                    index += 2;
                } else if bytes[index] == b'"' {
                    state = ScanState::Normal;
                    index += 1;
                } else {
                    index += 1;
                }
            }
            ScanState::Literal => {
                if bytes[index] == b'\'' {
                    state = ScanState::Normal;
                }
                index += 1;
            }
            ScanState::MultilineBasic => {
                if bytes[index..].starts_with(b"\"\"\"") {
                    state = ScanState::Normal;
                    index += 3;
                } else if bytes[index] == b'\\' {
                    index += 2;
                } else {
                    index += 1;
                }
            }
            ScanState::MultilineLiteral => {
                if bytes[index..].starts_with(b"'''") {
                    state = ScanState::Normal;
                    index += 3;
                } else {
                    index += 1;
                }
            }
        }
    }
    match comment_start {
        Some(start) => (rest[..start].trim_end().to_owned(), Some(rest[start..].trim_end().to_owned())),
        None => (rest.trim_end().to_owned(), None),
    }
}

fn first_differing_line_span(original: &str, canonical: &str) -> Span {
    if original.is_empty() {
        return Span::new(0, 0);
    }
    let differing_offset = original.bytes().zip(canonical.bytes()).take_while(|(left, right)| left == right).count();
    line_span_at(original, differing_offset.min(original.len().saturating_sub(1)))
}

fn line_span_at(text: &str, offset: usize) -> Span {
    let position = offset.min(text.len());
    let bytes = text.as_bytes();
    let line_start = bytes[..position].iter().rposition(|byte| *byte == b'\n').map_or(0, |index| index + 1);
    let line_end = bytes[position..].iter().position(|byte| *byte == b'\n').map_or(text.len(), |index| position + index);
    let content_end = if line_end > line_start && bytes[line_end - 1] == b'\r' { line_end - 1 } else { line_end };
    Span::new(line_start, content_end)
}

fn key_line_span(text: &str, path: &[String], key: &str) -> Span {
    find_key_line_in_section(text, path, key)
        .or_else(|| find_key_anywhere(text, key))
        .or_else(|| find_key_substring(text, key))
        .unwrap_or_else(|| Span::new(0, 0))
}

fn find_key_line_in_section(text: &str, path: &[String], key: &str) -> Option<Span> {
    let mut offset = 0usize;
    let mut in_section = path.is_empty();
    for segment in text.split_inclusive('\n') {
        let content = segment.trim_end_matches(['\n', '\r']);
        let trimmed = content.trim_start();
        if trimmed.starts_with('[') {
            in_section = !path.is_empty() && header_matches(content, path);
        } else if in_section && line_matches_key(trimmed, key) {
            return Some(Span::new(offset, offset + content.len()));
        }
        offset += segment.len();
    }
    None
}

fn find_key_anywhere(text: &str, key: &str) -> Option<Span> {
    let mut offset = 0usize;
    for segment in text.split_inclusive('\n') {
        let content = segment.trim_end_matches(['\n', '\r']);
        if line_matches_key(content.trim_start(), key) {
            return Some(Span::new(offset, offset + content.len()));
        }
        offset += segment.len();
    }
    None
}

fn find_key_substring(text: &str, key: &str) -> Option<Span> {
    let mut offset = 0usize;
    for segment in text.split_inclusive('\n') {
        let content = segment.trim_end_matches(['\n', '\r']);
        let trimmed = content.trim_start();
        if !trimmed.starts_with('#') && trimmed.contains(key) {
            return Some(Span::new(offset, offset + content.len()));
        }
        offset += segment.len();
    }
    None
}

fn header_matches(line: &str, path: &[String]) -> bool {
    let trimmed = line.trim();
    let (start, end_marker) = if trimmed.starts_with("[[") { (2, "]]") } else { (1, "]") };
    if !trimmed.starts_with('[') {
        return false;
    }
    let Some(close) = trimmed.find(end_marker) else {
        return false;
    };
    if close < start {
        return false;
    }
    let inner: String = trimmed[start..close].chars().filter(|character| *character != '"' && *character != '\'').collect();
    inner.trim() == path.join(".")
}

fn line_matches_key(trimmed: &str, key: &str) -> bool {
    if trimmed.starts_with('#') || trimmed.starts_with('[') {
        return false;
    }
    let quoted = format!("\"{key}\"");
    let literal = format!("'{key}'");
    for prefix in [key, quoted.as_str(), literal.as_str()] {
        if let Some(rest) = trimmed.strip_prefix(prefix)
            && (rest.is_empty() || rest.starts_with(|character: char| character.is_whitespace() || matches!(character, '=' | '.' | '#')))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oh_my_lint_lib_core::error::Error;

    use super::*;

    fn codes(findings: &[LocatedFinding]) -> Vec<String> {
        findings.iter().filter_map(|located| located.finding.code.clone()).collect()
    }

    #[test]
    fn dotted_keys_comment_relocation_and_inline_dependency_fix_is_idempotent() {
        let path = Path::new("Cargo.toml");
        let input = r#"[package]
name = "smoke"
version = "0.1.0"
edition.workspace = true

[dependencies]
alpha.workspace = true # relocated comment
beta = "1.0.0" # beta tail
"#;
        let expected = r#"[package]
edition = { workspace = true }
name    = "smoke"
version = "0.1.0"

[dependencies]
# relocated comment
alpha = { workspace = true }
# beta tail
beta  = { version = "1.0.0" }
"#;
        let options = Options::default();
        let initial = analyze_manifest(path, input, &options).unwrap();
        let initial_codes = codes(&initial);
        assert!(initial_codes.iter().any(|code| code == CODE_DOTTED_KEYS));
        assert!(initial_codes.iter().any(|code| code == CODE_DEPENDENCY_INLINE_TABLE));
        assert!(initial_codes.iter().any(|code| code == CODE_MANIFEST_FORMAT));
        assert!(initial.iter().all(|located| located.fixable));

        let fixed = fix_manifest(path, input, &options).unwrap();
        assert_eq!(fixed.text, expected);
        assert_eq!(fixed.applied, vec!["rs-cargo".to_owned()]);
        assert!(fixed.applied_codes.contains(&CODE_DOTTED_KEYS.to_owned()));
        assert!(fixed.applied_codes.contains(&CODE_DEPENDENCY_INLINE_TABLE.to_owned()));
        assert!(fixed.applied_codes.contains(&CODE_MANIFEST_FORMAT.to_owned()));
        assert!(fixed.remaining.is_empty());
        assert_eq!(format_manifest(path, input, &options).unwrap(), expected);

        let second = fix_manifest(path, expected, &options).unwrap();
        assert_eq!(second.text, expected);
        assert!(second.applied.is_empty());
        assert!(second.applied_codes.is_empty());
        assert!(second.remaining.is_empty());
        assert_eq!(format_manifest(path, expected, &options).unwrap(), expected);
    }

    #[test]
    fn manifest_layout_sorts_aligns_comments_and_collapses_blank_lines() {
        let path = Path::new("Cargo.toml");
        let input = r#"[package]
version="0.1.0"
name = "smoke"
edition = { workspace = true }



[dependencies]
gamma = { version = "0.0.4", features = [] } # tail
beta = { version = "1.2" } # beta comment
alpha = { workspace = true, features = [] }
"#;
        let expected = r#"[package]
edition = { workspace = true }
name    = "smoke"
version = "0.1.0"

[dependencies]
alpha = { workspace = true, features = [] }
beta  = { version = "1.2" }                  # beta comment
gamma = { version = "0.0.4", features = [] } # tail
"#;
        let options = Options::default();
        assert_eq!(format_manifest(path, input, &options).unwrap(), expected);
        assert_eq!(format_manifest(path, expected, &options).unwrap(), expected);
        let findings = analyze_manifest(path, input, &options).unwrap();
        assert!(codes(&findings).iter().any(|code| code == CODE_MANIFEST_FORMAT));
        assert!(fix_manifest(path, input, &options).unwrap().remaining.is_empty());
        assert!(analyze_manifest(path, expected, &options).unwrap().is_empty());
    }

    #[test]
    fn features_fill_applies_only_to_member_dependency_tables() {
        let path = Path::new("Cargo.toml");
        let input = r#"[package]
name = "demo"
version = "0.1.0"

[dependencies]
alpha = { version = "1" }
beta.workspace = true

[dev-dependencies]
gamma = { version = "2", features = ["a"] }

[workspace.dependencies]
delta = "3"
"#;
        let expected = r#"[package]
name    = "demo"
version = "0.1.0"

[dependencies]
alpha = { version = "1", features = [] }
beta  = { workspace = true, features = [] }

[dev-dependencies]
gamma = { version = "2", features = ["a"] }

[workspace.dependencies]
delta = { version = "3" }
"#;
        let options = Options { features: true, ..Options::default() };
        let findings = analyze_manifest(path, input, &options).unwrap();
        assert_eq!(codes(&findings).iter().filter(|code| code.as_str() == CODE_FEATURES_FILL).count(), 2);
        let fixed = fix_manifest(path, input, &options).unwrap();
        assert_eq!(fixed.text, expected);
        assert!(fixed.remaining.is_empty());
        assert!(!fixed.text.contains("delta = { version = \"3\", features"));
        assert_eq!(format_manifest(path, input, &options).unwrap(), expected);
        assert!(analyze_manifest(path, expected, &options).unwrap().is_empty());
    }

    #[test]
    fn version_normalization_uses_shortest_caret_equivalent_form() {
        let path = Path::new("Cargo.toml");
        let input = r#"[package]
name = "smoke"
version = "0.1.0"

[dependencies]
one = "1.0.0"
two = "2.3.0"
three = "1.2.3"
four = "0.0.4"
five = "=1.2.3"

[workspace.dependencies]
six = "2.3.0"
"#;
        let expected = r#"[package]
name    = "smoke"
version = "0.1.0"

[dependencies]
five  = { version = "=1.2.3" }
four  = { version = "0.0.4" }
one   = { version = "1" }
three = { version = "1.2.3" }
two   = { version = "2.3" }

[workspace.dependencies]
six = { version = "2.3" }
"#;
        let options = Options { normalize_versions: true, ..Options::default() };
        let findings = analyze_manifest(path, input, &options).unwrap();
        assert_eq!(codes(&findings).iter().filter(|code| code.as_str() == CODE_VERSION_NORMALIZE).count(), 3);
        let fixed = fix_manifest(path, input, &options).unwrap();
        assert_eq!(fixed.text, expected);
        assert!(fixed.remaining.is_empty());
        assert_eq!(format_manifest(path, input, &options).unwrap(), expected);
        assert!(analyze_manifest(path, expected, &options).unwrap().is_empty());
    }

    #[test]
    fn toolchain_config_formatting_and_parse_error() {
        let path = Path::new("rustfmt.toml");
        let input = "max_width=100\nedition = \"2024\"\n";
        let expected = "edition   = \"2024\"\nmax_width = 100\n";
        let findings = analyze_config(path, input).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].finding.rule, "rs-toolchain");
        assert_eq!(findings[0].finding.code.as_deref(), Some(CODE_TOOLCHAIN_CONFIG_FORMAT));
        assert!(findings[0].fixable);
        assert_eq!(format_config(path, input).unwrap(), expected);
        assert_eq!(format_config(path, expected).unwrap(), expected);
        assert_eq!(format_config(path, "").unwrap(), "");
        assert!(analyze_config(path, expected).unwrap().is_empty());
        let fixed = fix_config(path, input).unwrap();
        assert_eq!(fixed.text, expected);
        assert_eq!(fixed.applied, vec!["rs-toolchain".to_owned()]);
        assert_eq!(fixed.applied_codes, vec![CODE_TOOLCHAIN_CONFIG_FORMAT.to_owned()]);
        assert!(fixed.remaining.is_empty());

        let invalid_config = analyze_config(path, "[toolchain\nchannel = \"stable\"\n").unwrap_err();
        assert!(matches!(invalid_config, Error::Unsupported(message) if message.contains("could not parse TOML config")));
        let invalid_manifest = analyze_manifest(Path::new("Cargo.toml"), "[package\nname = \"x\"\n", &Options::default()).unwrap_err();
        assert!(matches!(invalid_manifest, Error::Unsupported(message) if message.contains("could not parse Cargo.toml")));
    }

    #[test]
    fn default_options_do_not_apply_feature_or_version_rules() {
        let path = Path::new("Cargo.toml");
        let input = r#"[dependencies]
beta = "1.0.0"
"#;
        let options = Options::default();
        let findings = analyze_manifest(path, input, &options).unwrap();
        let finding_codes = codes(&findings);
        assert!(finding_codes.iter().any(|code| code == CODE_DEPENDENCY_INLINE_TABLE));
        assert!(!finding_codes.iter().any(|code| code == CODE_FEATURES_FILL));
        assert!(!finding_codes.iter().any(|code| code == CODE_VERSION_NORMALIZE));
        assert!(!finding_codes.iter().any(|code| code == CODE_DEFAULT_FEATURES));
        let fixed = fix_manifest(path, input, &options).unwrap();
        assert!(fixed.text.contains("beta = { version = \"1.0.0\" }"));
        assert!(!fixed.text.contains("default-features"));
        assert!(!fixed.text.contains("features"));
    }
}
