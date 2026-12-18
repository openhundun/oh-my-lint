//! `pyproject.toml` 规范布局、PEP 508 依赖书写归一化与 PEP 440 版本收缩;

use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::Result;
use oh_my_lint_lib_core::model::{Finding, Severity};
use oh_my_lint_lib_core::span::Span;
use oh_my_lint_lib_core::toml::{first_differing_line_span, key_line_span, parse_document, render_canonical_layout};
use toml_edit::{Array, DocumentMut, Item, Table, Value};

use super::Options;
use super::rules::family_for_code;

pub(crate) const CODE_PROJECT_FORMAT: &str = "py-project-format";
pub(crate) const CODE_DEPENDENCY_FORMAT: &str = "py-project-dependency-format";
pub(crate) const CODE_REQUIRES_PYTHON_FORMAT: &str = "py-project-requires-python-format";
pub(crate) const CODE_VERSION_NORMALIZE: &str = "py-project-version-normalize";

pub(crate) struct ProjectFix {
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

pub(crate) fn is_pyproject(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some("pyproject.toml")
}

pub(crate) fn analyze_pyproject(path: &Path, text: &str, options: &Options) -> Result<Vec<LocatedFinding>> {
    let document = parse_document(path, text, "pyproject.toml")?;
    Ok(detect(text, &document, options).iter().map(|violation| located_finding(violation, text.len())).collect())
}

pub(crate) fn fix_pyproject(path: &Path, text: &str, options: &Options) -> Result<ProjectFix> {
    let mut document = parse_document(path, text, "pyproject.toml")?;
    let original_counts = count_codes(detect(text, &document, options).iter().map(|violation| violation.code));
    transform_document(&mut document, options);
    let final_text = render_canonical_layout(&mut document);
    let remaining = analyze_pyproject(path, &final_text, options)?;
    if final_text == text && remaining.is_empty() {
        return Ok(ProjectFix { text: text.to_owned(), applied: Vec::new(), applied_codes: Vec::new(), remaining: Vec::new() });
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
    Ok(ProjectFix { text: final_text, applied, applied_codes, remaining })
}

pub(crate) fn format_pyproject(path: &Path, text: &str, options: &Options) -> Result<String> {
    let mut document = parse_document(path, text, "pyproject.toml")?;
    transform_document(&mut document, options);
    Ok(render_canonical_layout(&mut document))
}

fn transform_document(document: &mut DocumentMut, options: &Options) {
    normalize_dependency_arrays(document, options);
    normalize_requires_python(document, options);
}

fn detect(text: &str, document: &DocumentMut, options: &Options) -> Vec<Violation> {
    let mut violations = Vec::new();
    detect_dependency_arrays(&mut violations, text, document.as_table(), options);
    detect_requires_python(&mut violations, text, document.as_table(), options);
    let mut layout_document = document.clone();
    let canonical = render_canonical_layout(&mut layout_document);
    if canonical != text {
        violations.push(Violation {
            code: CODE_PROJECT_FORMAT,
            message: "pyproject.toml layout should match canonical formatting".to_owned(),
            span: first_differing_line_span(text, &canonical),
        });
    }
    violations.sort_by(|left, right| (left.span.start, left.span.end, left.code).cmp(&(right.span.start, right.span.end, right.code)));
    violations
}

fn count_codes<'a>(codes: impl Iterator<Item = &'a str>) -> std::collections::BTreeMap<String, usize> {
    let mut counts = std::collections::BTreeMap::new();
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

fn normalize_dependency_arrays(document: &mut DocumentMut, options: &Options) {
    let root = document.as_table_mut();
    if let Some(project) = root.get_mut("project").and_then(Item::as_table_mut) {
        if let Some(array) = project.get_mut("dependencies").and_then(Item::as_array_mut) {
            normalize_requirement_array(array, options);
        }
        if let Some(optional) = project.get_mut("optional-dependencies") {
            normalize_requirement_map(optional, options);
        }
    }
    if let Some(groups) = root.get_mut("dependency-groups") {
        normalize_requirement_map(groups, options);
    }
    if let Some(build_system) = root.get_mut("build-system").and_then(Item::as_table_mut)
        && let Some(array) = build_system.get_mut("requires").and_then(Item::as_array_mut)
    {
        normalize_requirement_array(array, options);
    }
    if let Some(uv) = root.get_mut("tool").and_then(Item::as_table_mut).and_then(|tool| tool.get_mut("uv")).and_then(Item::as_table_mut) {
        for key in ["dev-dependencies", "constraint-dependencies", "override-dependencies"] {
            if let Some(array) = uv.get_mut(key).and_then(Item::as_array_mut) {
                normalize_requirement_array(array, options);
            }
        }
    }
}

fn normalize_requirement_map(item: &mut Item, options: &Options) {
    match item {
        Item::Table(table) => {
            for (_, child) in table.iter_mut() {
                if let Some(array) = child.as_array_mut() {
                    normalize_requirement_array(array, options);
                }
            }
        }
        Item::Value(Value::InlineTable(inline_table)) => {
            for (_, value) in inline_table.iter_mut() {
                if let Some(array) = value.as_array_mut() {
                    normalize_requirement_array(array, options);
                }
            }
        }
        _ => {}
    }
}

fn normalize_requirement_array(array: &mut Array, options: &Options) {
    for value in array.iter_mut() {
        let Some(original) = value.as_str().map(str::to_owned) else {
            continue;
        };
        let Some(normalized) = normalize_requirement(&original, options.normalize_versions) else {
            continue;
        };
        if normalized != original {
            replace_string_value(value, normalized);
        }
    }
}

fn normalize_requires_python(document: &mut DocumentMut, options: &Options) {
    let Some(project) = document.as_table_mut().get_mut("project").and_then(Item::as_table_mut) else {
        return;
    };
    let Some(value) = project.get_mut("requires-python").and_then(Item::as_value_mut) else {
        return;
    };
    let Some(original) = value.as_str().map(str::to_owned) else {
        return;
    };
    let Some(normalized) = normalize_specifier_string(&original, options.normalize_versions) else {
        return;
    };
    if normalized != original {
        replace_string_value(value, normalized);
    }
}

fn replace_string_value(value: &mut Value, new_text: String) {
    let decor = std::mem::take(value.decor_mut());
    *value = Value::from(new_text);
    *value.decor_mut() = decor;
}

fn detect_dependency_arrays(violations: &mut Vec<Violation>, text: &str, root: &Table, options: &Options) {
    if let Some(project) = root.get("project").and_then(Item::as_table) {
        if let Some(array) = project.get("dependencies").and_then(Item::as_array) {
            check_requirement_array(violations, text, &["project".to_owned()], "dependencies", array, options);
        }
        if let Some(optional) = project.get("optional-dependencies") {
            let path = vec!["project".to_owned(), "optional-dependencies".to_owned()];
            match optional {
                Item::Table(table) => {
                    for (extra, item) in table.iter() {
                        if let Some(array) = item.as_array() {
                            check_requirement_array(violations, text, &path, extra, array, options);
                        }
                    }
                }
                Item::Value(Value::InlineTable(inline_table)) => {
                    for (_, value) in inline_table.iter() {
                        if let Some(array) = value.as_array() {
                            check_requirement_array(violations, text, &["project".to_owned()], "optional-dependencies", array, options);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(groups) = root.get("dependency-groups") {
        let path = vec!["dependency-groups".to_owned()];
        match groups {
            Item::Table(table) => {
                for (group, item) in table.iter() {
                    if let Some(array) = item.as_array() {
                        check_requirement_array(violations, text, &path, group, array, options);
                    }
                }
            }
            Item::Value(Value::InlineTable(inline_table)) => {
                for (_, value) in inline_table.iter() {
                    if let Some(array) = value.as_array() {
                        check_requirement_array(violations, text, &path, "dependency-groups", array, options);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(build_system) = root.get("build-system").and_then(Item::as_table) {
        let path = vec!["build-system".to_owned()];
        if let Some(array) = build_system.get("requires").and_then(Item::as_array) {
            check_requirement_array(violations, text, &path, "requires", array, options);
        }
    }
    if let Some(uv) = root.get("tool").and_then(Item::as_table).and_then(|tool| tool.get("uv")).and_then(Item::as_table) {
        let path = vec!["tool".to_owned(), "uv".to_owned()];
        for key in ["dev-dependencies", "constraint-dependencies", "override-dependencies"] {
            if let Some(array) = uv.get(key).and_then(Item::as_array) {
                check_requirement_array(violations, text, &path, key, array, options);
            }
        }
    }
}

fn check_requirement_array(violations: &mut Vec<Violation>, text: &str, path: &[String], key: &str, array: &Array, options: &Options) {
    let span = key_line_span(text, path, key);
    for value in array.iter() {
        let Some(original) = value.as_str() else {
            continue;
        };
        let Some(base) = normalize_requirement(original, false) else {
            continue;
        };
        if base != original {
            violations.push(Violation {
                code: CODE_DEPENDENCY_FORMAT,
                message: format!("dependency `{original}` should be written as `{base}`"),
                span,
            });
        }
        if options.normalize_versions {
            let Some(normalized) = normalize_requirement(original, true) else {
                continue;
            };
            if normalized != base {
                violations.push(Violation {
                    code: CODE_VERSION_NORMALIZE,
                    message: format!("dependency `{original}` version should be normalized as `{normalized}`"),
                    span,
                });
            }
        }
    }
}

fn detect_requires_python(violations: &mut Vec<Violation>, text: &str, root: &Table, options: &Options) {
    let Some(value) = root.get("project").and_then(Item::as_table).and_then(|project| project.get("requires-python")).and_then(Item::as_str) else {
        return;
    };
    let span = key_line_span(text, &["project".to_owned()], "requires-python");
    let Some(base) = normalize_specifier_string(value, false) else {
        return;
    };
    if base != value {
        violations.push(Violation {
            code: CODE_REQUIRES_PYTHON_FORMAT,
            message: format!("requires-python `{value}` should be written as `{base}`"),
            span,
        });
    }
    if options.normalize_versions
        && let Some(normalized) = normalize_specifier_string(value, true)
        && normalized != base
    {
        violations.push(Violation {
            code: CODE_VERSION_NORMALIZE,
            message: format!("requires-python `{value}` version should be normalized as `{normalized}`"),
            span,
        });
    }
}

fn normalize_requirement(input: &str, normalize_versions: bool) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (requirement_part, marker_part) = split_marker(trimmed)?;
    let bytes = requirement_part.as_bytes();
    let name_end = bytes.iter().position(|byte| !is_name_char(*byte)).unwrap_or(bytes.len());
    if name_end == 0 {
        return None;
    }
    let raw_name = &requirement_part[..name_end];
    if !is_valid_name(raw_name) {
        return None;
    }
    let name = canonicalize_name(raw_name);
    let mut rest = requirement_part[name_end..].trim_start();
    let mut extras = Vec::new();
    if rest.starts_with('[') {
        let close = rest.find(']')?;
        let extras_body = &rest[1..close];
        if extras_body.trim().is_empty() {
            return None;
        }
        for entry in extras_body.split(',') {
            let entry = entry.trim();
            if entry.is_empty() || !is_valid_name(entry) {
                return None;
            }
            extras.push(canonicalize_name(entry));
        }
        extras.sort();
        extras.dedup();
        rest = rest[close + 1..].trim_start();
    }
    let mut specifier_text = String::new();
    let mut url_text = None;
    if let Some(after_at) = rest.strip_prefix('@') {
        let url = after_at.trim();
        if url.is_empty() || url.chars().any(char::is_whitespace) {
            return None;
        }
        url_text = Some(url.to_owned());
    } else if !rest.is_empty() {
        let specifiers = normalize_specifier_set(rest, normalize_versions)?;
        if specifiers.is_empty() {
            return None;
        }
        specifier_text = specifiers;
    }
    let mut output = name;
    if !extras.is_empty() {
        output.push('[');
        output.push_str(&extras.join(","));
        output.push(']');
    }
    if let Some(url) = url_text {
        output.push_str(" @ ");
        output.push_str(&url);
    } else if !specifier_text.is_empty() {
        output.push_str(&specifier_text);
    }
    if let Some(marker) = marker_part {
        let marker = marker.trim();
        if marker.is_empty() {
            return None;
        }
        output.push_str("; ");
        output.push_str(marker);
    }
    Some(output)
}

fn normalize_specifier_string(input: &str, normalize_versions: bool) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = normalize_specifier_set(trimmed, normalize_versions)?;
    (!normalized.is_empty()).then_some(normalized)
}

fn normalize_specifier_set(input: &str, normalize_versions: bool) -> Option<String> {
    let mut body = input.trim();
    if body.starts_with('(') && body.ends_with(')') {
        body = body[1..body.len() - 1].trim();
    }
    if body.is_empty() {
        return None;
    }
    let mut clauses = Vec::new();
    for raw_clause in body.split(',') {
        let clause = raw_clause.trim();
        if clause.is_empty() {
            if body.ends_with(',') {
                continue;
            }
            return None;
        }
        let (operator, version) = split_specifier_operator(clause)?;
        let version = version.trim();
        if version.is_empty() || version.chars().any(char::is_whitespace) || !is_version_token(version) {
            return None;
        }
        let normalized_version = if normalize_versions {
            normalize_release_version(operator, version).unwrap_or_else(|| version.to_owned())
        } else {
            version.to_owned()
        };
        clauses.push(format!("{operator}{normalized_version}"));
    }
    (!clauses.is_empty()).then(|| clauses.join(","))
}

fn split_marker(input: &str) -> Option<(&str, Option<&str>)> {
    let bytes = input.as_bytes();
    let mut quote = None;
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(active_quote) => {
                if byte == b'\\' && active_quote == b'"' {
                    index += 2;
                    continue;
                }
                if byte == active_quote {
                    quote = None;
                }
                index += 1;
            }
            None => match byte {
                b'"' | b'\'' => {
                    quote = Some(byte);
                    index += 1;
                }
                b'[' | b'(' => {
                    depth += 1;
                    index += 1;
                }
                b']' | b')' => {
                    depth = depth.saturating_sub(1);
                    index += 1;
                }
                b';' if depth == 0 => {
                    let prefix = &input[..index];
                    let marker = input[index + 1..].trim();
                    if requirement_is_direct_url(prefix) && !prefix.chars().last().is_some_and(char::is_whitespace) && !looks_like_marker(marker) {
                        index += 1;
                        continue;
                    }
                    let requirement = prefix.trim_end();
                    if requirement.is_empty() || marker.is_empty() {
                        return None;
                    }
                    return Some((requirement, Some(marker)));
                }
                _ => index += 1,
            },
        }
    }
    Some((input.trim(), None))
}

fn requirement_is_direct_url(requirement: &str) -> bool {
    requirement.contains('@')
}

fn looks_like_marker(marker: &str) -> bool {
    const MARKER_VARIABLES: &[&str] = &[
        "python_version",
        "python_full_version",
        "os_name",
        "sys_platform",
        "platform_machine",
        "platform_python_implementation",
        "platform_release",
        "platform_system",
        "platform_version",
        "implementation_name",
        "implementation_version",
        "extra",
    ];
    MARKER_VARIABLES.iter().any(|variable| {
        marker
            .strip_prefix(variable)
            .is_some_and(|rest| rest.starts_with(|character: char| character.is_whitespace() || matches!(character, '=' | '!' | '<' | '>' | '~')))
    }) || marker.starts_with('(')
        || marker.starts_with('"')
        || marker.starts_with('\'')
}

fn split_specifier_operator(clause: &str) -> Option<(&str, &str)> {
    for operator in ["===", "~=", "==", "!=", "<=", ">=", "<", ">"] {
        if let Some(version) = clause.strip_prefix(operator) {
            return Some((operator, version));
        }
    }
    None
}

fn is_name_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

fn is_valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty() && bytes.iter().all(|byte| is_name_char(*byte)) && bytes.first().is_some_and(u8::is_ascii_alphanumeric) && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
}

fn canonicalize_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut in_separator = false;
    for character in name.chars() {
        if matches!(character, '.' | '_' | '-') {
            if !in_separator {
                normalized.push('-');
                in_separator = true;
            }
        } else {
            normalized.push(character.to_ascii_lowercase());
            in_separator = false;
        }
    }
    normalized
}

fn is_version_token(version: &str) -> bool {
    version.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'*' | b'+' | b'!' | b'-' | b'_'))
}

fn normalize_release_version(operator: &str, version: &str) -> Option<String> {
    if matches!(operator, "~=" | "===") || version.contains('*') {
        return None;
    }
    if !version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.') {
        return None;
    }
    let segments: Vec<&str> = version.split('.').collect();
    if segments.is_empty() || segments.len() > 3 || segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    let number_list = segments.iter().map(|segment| segment.parse::<u64>().ok()).collect::<Option<Vec<_>>>()?;
    let normalized_segment_count = match number_list.as_slice() {
        [major, 0] | [major, 0, 0] if *major != 0 => 1,
        [major, minor, 0] if *major != 0 || *minor != 0 => 2,
        _ => number_list.len(),
    };
    let has_redundant_trailing_zeros = normalized_segment_count != number_list.len();
    let needs_normalization = has_redundant_trailing_zeros || segments.iter().any(|segment| segment.len() > 1 && segment.starts_with('0'));
    needs_normalization.then(|| match &number_list[..normalized_segment_count] {
        [major] => major.to_string(),
        [major, minor] => format!("{major}.{minor}"),
        [major, minor, patch] => format!("{major}.{minor}.{patch}"),
        _ => version.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oh_my_lint_lib_core::error::Error;

    use super::*;
    use crate::py::Options;

    fn codes(findings: &[LocatedFinding]) -> Vec<String> {
        findings.iter().filter_map(|located| located.finding.code.clone()).collect()
    }

    #[test]
    fn pyproject_layout_and_dependency_fix_is_idempotent() {
        let path = Path::new("pyproject.toml");
        let input = r#"[project]
version = "0.1.0"
name = "smoke"
dependencies = ["Requests [Socks,security] >= 2.0.0 , < 3"]

[build-system]
requires = ["setuptools >= 61.0.0"]
build-backend = "setuptools.build_meta"
"#;
        let expected = r#"[project]
dependencies = ["requests[security,socks]>=2.0.0,<3"]
name         = "smoke"
version      = "0.1.0"

[build-system]
build-backend = "setuptools.build_meta"
requires      = ["setuptools>=61.0.0"]
"#;
        let options = Options::default();
        let initial = analyze_pyproject(path, input, &options).unwrap();
        let initial_codes = codes(&initial);
        assert!(initial_codes.iter().any(|code| code == CODE_PROJECT_FORMAT));
        assert!(initial_codes.iter().any(|code| code == CODE_DEPENDENCY_FORMAT));
        assert!(initial.iter().all(|located| located.fixable));
        let fixed = fix_pyproject(path, input, &options).unwrap();
        assert_eq!(fixed.text, expected);
        assert_eq!(fixed.applied, vec!["py-project".to_owned()]);
        assert!(fixed.applied_codes.contains(&CODE_PROJECT_FORMAT.to_owned()));
        assert!(fixed.applied_codes.contains(&CODE_DEPENDENCY_FORMAT.to_owned()));
        assert!(fixed.remaining.is_empty());
        assert_eq!(format_pyproject(path, input, &options).unwrap(), expected);
        let second = fix_pyproject(path, expected, &options).unwrap();
        assert_eq!(second.text, expected);
        assert!(second.applied.is_empty());
        assert!(second.remaining.is_empty());
        assert_eq!(format_pyproject(path, expected, &options).unwrap(), expected);
    }

    #[test]
    fn pyproject_normalizes_requirements_and_requires_python() {
        let input = r#"[project]
name = "demo"
requires-python = ">= 3.11.0"
dependencies = [
    "Requests[Socks,security] >= 2.0.0 , < 3 ; python_version >= \"3.11\"",
    "Alpha_Dep @ https://example.com/pkg.whl",
    "Url_Dep @ https://example.com/pkg;v=1",
    "not a valid requirement !!!",
]
optional-dependencies = { Dev = ["Pytest >= 8.0.0"] }
"#;
        let options = Options::default();
        let output = format_pyproject(Path::new("pyproject.toml"), input, &options).unwrap();
        assert!(output.contains(r#"requests[security,socks]>=2.0.0,<3; python_version >= "3.11""#), "{output}");
        assert!(output.contains("alpha-dep @ https://example.com/pkg.whl"), "{output}");
        assert!(output.contains("url-dep @ https://example.com/pkg;v=1"), "{output}");
        assert!(output.contains("not a valid requirement !!!"), "{output}");
        assert!(output.contains(r#"requires-python"#) && output.contains(r#"">=3.11.0""#), "{output}");
        assert!(output.contains(r#""pytest>=8.0.0""#), "{output}");
        let findings = analyze_pyproject(Path::new("pyproject.toml"), input, &options).unwrap();
        let found_codes = codes(&findings);
        assert!(found_codes.iter().any(|code| code == CODE_DEPENDENCY_FORMAT));
        assert!(found_codes.iter().any(|code| code == CODE_REQUIRES_PYTHON_FORMAT));
        assert!(!found_codes.iter().any(|code| code == CODE_VERSION_NORMALIZE));
    }

    #[test]
    fn pyproject_version_normalization_is_opt_in_and_semantic_safe() {
        let input = r#"[project]
name = "demo"
version = "0.1.0"
requires-python = ">= 3.11.0"
dependencies = [
    "alpha >= 1.0.0",
    "beta >= 2.3.0",
    "gamma ~= 1.0.0",
    "delta == 1.0.*",
    "epsilon === 1.0.0",
    "zeta >= 0.0.4",
    "eta == 1.0.0rc1",
    "theta >= 1.2.3",
]
[dependency-groups]
test = ["pytest >= 8.0.0", { include-group = "dev" }]
[build-system]
requires = ["setuptools >= 61.0.0"]
"#;
        let options = Options { normalize_versions: true };
        let output = format_pyproject(Path::new("pyproject.toml"), input, &options).unwrap();
        assert!(output.lines().any(|line| line.starts_with("version") && line.contains(r#""0.1.0""#)), "{output}");
        assert!(output.contains(r#"requires-python = ">=3.11""#), "{output}");
        assert!(output.contains(r#""alpha>=1""#), "{output}");
        assert!(output.contains(r#""beta>=2.3""#), "{output}");
        assert!(output.contains(r#""gamma~=1.0.0""#), "{output}");
        assert!(output.contains(r#""delta==1.0.*""#), "{output}");
        assert!(output.contains(r#""epsilon===1.0.0""#), "{output}");
        assert!(output.contains(r#""zeta>=0.0.4""#), "{output}");
        assert!(output.contains(r#""eta==1.0.0rc1""#), "{output}");
        assert!(output.contains(r#""theta>=1.2.3""#), "{output}");
        assert!(output.contains(r#"test = ["pytest>=8", { include-group = "dev" }]"#), "{output}");
        assert!(output.contains(r#"requires = ["setuptools>=61"]"#), "{output}");
        let findings = analyze_pyproject(Path::new("pyproject.toml"), input, &options).unwrap();
        let found_codes = codes(&findings);
        assert!(found_codes.iter().any(|code| code == CODE_VERSION_NORMALIZE));
        assert_eq!(analyze_pyproject(Path::new("pyproject.toml"), &output, &options).unwrap().len(), 0);
    }

    #[test]
    fn pyproject_invalid_config_returns_parse_error() {
        let error = analyze_pyproject(Path::new("pyproject.toml"), "[project\nname = \"x\"\n", &Options::default()).unwrap_err();
        assert!(matches!(error, Error::Unsupported(message) if message.contains("could not parse pyproject.toml")));
    }
}
