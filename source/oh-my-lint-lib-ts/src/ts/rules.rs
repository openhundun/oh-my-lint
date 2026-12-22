//! TypeScript 与 TSX 源码规则实现;

use oh_my_lint_lib_core::model::{RuleDoc, TextEdit};
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

const STRUCTURE_FAMILY: &str = "ts-structure";
const OBJECT_KEYS_FAMILY: &str = "ts-object-keys";
const CODE_TOP_LEVEL_FUNCTIONS: &str = "ts-no-top-level-functions";
const CODE_OBJECT_KEY_CONSISTENCY: &str = "ts-object-key-consistency";

/// `rules` 与 `explain` 共享的规则说明;
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static STRUCTURE_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_TOP_LEVEL_FUNCTIONS,
    description: "Report top-level functions other than main",
    applies_to: "TypeScript and TSX modules",
    when: "A top-level function declaration, exported function, or function-valued variable binding is named something other than main.",
    layout: "Keep only main at module top level and move other functions into a class as static methods; .vue and frontend fixed templates are exempt.",
    rationale: "Class-level static methods give every function a fixed scope and keep the module top level declarative; structural moves need human review, so this rule only reports.",
    before: "function helper(): number {\n    return 1;\n}",
    after: "class Helpers {\n    static helper(): number {\n        return 1;\n    }\n}",
}];

static OBJECT_KEY_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_OBJECT_KEY_CONSISTENCY,
    description: "Enforce bracket-quoted object keys when any key requires quotes",
    applies_to: "TypeScript and TSX object literals made only of plain key: value data properties",
    when: "An object literal has at least one key that cannot be unquoted and another plain data key not written as [\"...\"], or all keys can be unquoted but a key is quoted or bracket-quoted.",
    layout: "If any plain data key requires quotes, write every plain data key as [\"...\"]; otherwise write bare identifier keys. Skip objects with shorthand properties, methods, accessors, spread, numeric keys, dynamic computed keys, escaped strings, or __proto__.",
    rationale: "All-bracketed keys keep one visual style and prevent formatters from stripping quotes from keys such as authorization; restricting the rule to simple data objects keeps rewrites safe.",
    before: "const headers = { \"content-type\": \"application/json\", authorization: \"Bearer token\" };",
    after: "const headers = { [\"content-type\"]: \"application/json\", [\"authorization\"]: \"Bearer token\" };",
}];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily { id: STRUCTURE_FAMILY, description: "TypeScript module structure rules", codes: STRUCTURE_CODES },
    RuleFamily { id: OBJECT_KEYS_FAMILY, description: "TypeScript object key style rules", codes: OBJECT_KEY_CODES },
];

pub(crate) struct Candidate {
    pub(crate) family: &'static str,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) span: Span,
    pub(crate) edit: Option<TextEdit>,
}

pub(crate) fn check(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    check_top_level_functions(root, text, &mut candidates);
    visit_objects(root, text, &mut candidates);
    candidates.sort_by(|left, right| left.span.start.cmp(&right.span.start).then(left.span.end.cmp(&right.span.end)).then(left.code.cmp(right.code)));
    candidates
}

fn check_top_level_functions(root: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    for index in 0..root.named_child_count() {
        let Some(node) = root.named_child(index as u32) else {
            continue;
        };
        check_top_level_statement(node, text, candidates);
    }
}

fn check_top_level_statement(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    match node.kind() {
        "function_declaration" | "generator_function_declaration" => check_function_declaration(node, text, candidates),
        "lexical_declaration" | "variable_declaration" => check_variable_declaration(node, text, candidates),
        "export_statement" => {
            if let Some(declaration) = node.child_by_field_name("declaration") {
                check_top_level_statement(declaration, text, candidates);
                return;
            }
            if let Some(value) = node.child_by_field_name("value")
                && matches!(value.kind(), "arrow_function" | "function_expression" | "generator_function")
            {
                candidates.push(Candidate {
                    family: STRUCTURE_FAMILY,
                    code: CODE_TOP_LEVEL_FUNCTIONS,
                    message: "top-level function must be a static method on a class; only main is allowed at module scope".to_owned(),
                    span: span_of(node),
                    edit: None,
                });
            }
        }
        _ => {}
    }
}

fn check_function_declaration(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let Some(name) = node.child_by_field_name("name") else {
        return;
    };
    let Some(name_text) = text.get(name.start_byte()..name.end_byte()) else {
        return;
    };
    if name_text == "main" {
        return;
    }
    candidates.push(Candidate {
        family: STRUCTURE_FAMILY,
        code: CODE_TOP_LEVEL_FUNCTIONS,
        message: format!("top-level function {name_text:?} must be a static method on a class; only main is allowed at module scope"),
        span: span_of(name),
        edit: None,
    });
}

fn check_variable_declaration(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    for index in 0..node.named_child_count() {
        let Some(declarator) = node.named_child(index as u32) else {
            continue;
        };
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let Some(value) = declarator.child_by_field_name("value") else {
            continue;
        };
        if !matches!(value.kind(), "arrow_function" | "function_expression" | "generator_function") {
            continue;
        }
        let Some(name) = declarator.child_by_field_name("name") else {
            continue;
        };
        if name.kind() != "identifier" {
            continue;
        }
        let Some(name_text) = text.get(name.start_byte()..name.end_byte()) else {
            continue;
        };
        if name_text == "main" {
            continue;
        }
        candidates.push(Candidate {
            family: STRUCTURE_FAMILY,
            code: CODE_TOP_LEVEL_FUNCTIONS,
            message: format!("top-level function {name_text:?} must be a static method on a class; only main is allowed at module scope"),
            span: span_of(name),
            edit: None,
        });
    }
}

fn visit_objects(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    if node.kind() == "object" {
        check_object(node, text, candidates);
    }
    for index in 0..node.child_count() {
        let Some(child) = node.child(index) else {
            continue;
        };
        visit_objects(child, text, candidates);
    }
}

struct KeyInfo {
    span: Span,
    content: String,
}

fn check_object(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let mut keys = Vec::new();
    for index in 0..node.child_count() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if !child.is_named() || child.kind() == "comment" {
            continue;
        }
        if child.kind() != "pair" {
            return;
        }
        let Some(key) = child.child_by_field_name("key") else {
            return;
        };
        let Some(info) = classify_key(key, text) else {
            return;
        };
        if info.content == "__proto__" {
            return;
        }
        keys.push(info);
    }
    if keys.is_empty() {
        return;
    }
    let bracketed = keys.iter().any(|key| !is_identifier_name(&key.content));
    for key in keys {
        let desired = if bracketed { format!("[\"{}\"]", key.content) } else { key.content.clone() };
        let Some(source) = text.get(key.span.start..key.span.end) else {
            continue;
        };
        if source == desired {
            continue;
        }
        let message = if bracketed {
            format!("object key must use bracket-quoted form [\"{}\"]", key.content)
        } else {
            format!("object key must be written without quotes as {}", key.content)
        };
        candidates.push(Candidate {
            family: OBJECT_KEYS_FAMILY,
            code: CODE_OBJECT_KEY_CONSISTENCY,
            message,
            span: key.span,
            edit: Some(TextEdit { span: key.span, replacement: desired }),
        });
    }
}

fn classify_key(node: Node<'_>, text: &str) -> Option<KeyInfo> {
    let span = span_of(node);
    match node.kind() {
        "property_identifier" => Some(KeyInfo { span, content: text.get(span.start..span.end)?.to_owned() }),
        "string" => Some(KeyInfo { span, content: simple_string_content(node, text)? }),
        "computed_property_name" => {
            let mut inner = None;
            for index in 0..node.named_child_count() {
                let Some(child) = node.named_child(index as u32) else {
                    continue;
                };
                if child.kind() == "comment" {
                    continue;
                }
                if inner.is_some() {
                    return None;
                }
                inner = Some(child);
            }
            let inner = inner?;
            if inner.kind() != "string" {
                return None;
            }
            Some(KeyInfo { span, content: simple_string_content(inner, text)? })
        }
        _ => None,
    }
}

fn simple_string_content(node: Node<'_>, text: &str) -> Option<String> {
    let source = text.get(node.start_byte()..node.end_byte())?;
    let bytes = source.as_bytes();
    let quote = *bytes.first()?;
    if (quote != b'\'' && quote != b'"') || bytes.len() < 2 || bytes[bytes.len() - 1] != quote {
        return None;
    }
    for index in 0..node.named_child_count() {
        if node.named_child(index as u32).is_some_and(|child| child.kind() == "escape_sequence") {
            return None;
        }
    }
    let content = source.get(1..source.len() - 1)?;
    if content.contains('"') || content.contains('\\') {
        return None;
    }
    Some(content.to_owned())
}

fn is_identifier_name(content: &str) -> bool {
    let bytes = content.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || *first == b'_' || *first == b'$') {
        return false;
    }
    bytes[1..].iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'$')
}

fn span_of(node: Node<'_>) -> Span {
    Span::new(node.start_byte(), node.end_byte())
}
