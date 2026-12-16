//! Dockerfile 规则只检查顶层指令布局、赋值形式、多行 RUN 首行与外部镜像引用（注册表限定和镜像 tag）。

use std::collections::HashSet;

use oh_my_lint_lib_core::model::{Finding, RuleDoc, Severity};
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

const LAYOUT: &str = "dockerfile-layout";
const IMAGES: &str = "dockerfile-images";

const INSTRUCTION_LAYOUT: &str = "dockerfile-instruction-layout";
const QUOTED_ASSIGNMENT: &str = "dockerfile-quoted-assignment";
const RUN_LAYOUT: &str = "dockerfile-run-layout";
const IMAGE_QUALIFIED: &str = "dockerfile-image-qualified";
const IMAGE_TAG: &str = "dockerfile-image-tag";

const INTERNAL_PREFIX: &str = "${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/";

/// `rules` 与 `explain` 共享的规则说明。
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static LAYOUT_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: INSTRUCTION_LAYOUT,
        description: "Uppercase instruction keywords and flush top-level instructions",
        applies_to: "Top-level Dockerfile instructions",
        when: "An instruction keyword is not uppercase, a top-level instruction is indented, or FROM AS is not uppercase.",
        layout: "Start top-level instructions at column 0, use uppercase keywords, and keep ONBUILD nested instructions and heredoc bodies unchanged.",
        rationale: "Instruction headers are unambiguous when keyword case and top-level indentation are consistent.",
        before: "  from alpine as base",
        after: "FROM alpine AS base",
    },
    RuleDoc {
        code: QUOTED_ASSIGNMENT,
        description: "Use one double-quoted assignment per ARG or ENV instruction",
        applies_to: "Top-level Dockerfile ARG and ENV instructions",
        when: "An ARG or ENV declares multiple pairs, ENV uses the legacy space form, or an assigned value is empty or not entirely double-quoted.",
        layout: "Declare one variable per instruction, write assigned values as KEY=\"value\" with KEY=\"\" for empty values, and keep bare ARG NAME declarations.",
        rationale: "Double quotes make the Dockerfile value boundary explicit and avoid unquoted or multi-assignment ambiguity.",
        before: "ENV A=1 B=\"two\"",
        after: "ENV A=\"1\"\nENV B=\"two\"",
    },
    RuleDoc {
        code: RUN_LAYOUT,
        description: "Keep multiline shell-form RUN headers to RUN and optional flags ending in a backslash",
        applies_to: "Top-level Dockerfile RUN instructions with line continuations in shell form",
        when: "A multiline shell-form RUN has a first physical line that does not end with a backslash or contains shell command tokens other than RUN and -- flags.",
        layout: "End the first physical line with a backslash and keep only RUN plus optional -- flags before it; put shell commands on continuation lines, leave single-line RUN and inline heredoc command headers unchanged, and defer layout inside RUN to Shell rules.",
        rationale: "Keeping Dockerfile-level RUN headers to the instruction and flags separates Dockerfile layout from shell command layout.",
        before: "RUN apt-get update && \\\n    apt-get install -y curl",
        after: "RUN \\\n    apt-get update && \\\n    apt-get install -y curl",
    },
];

static IMAGE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: IMAGE_QUALIFIED,
        description: "Require explicit registry addresses for external image references",
        applies_to: "Top-level Dockerfile FROM and COPY --from external image references",
        when: "An external image name omits an explicit registry, uses docker.io without namespace and name, or contains an expansion outside ${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/.",
        layout: "Write full references such as docker.io/library/ubuntu:24.04, registry.example/name:tag, or ${IMAGE_REGISTRY}/${IMAGE_REPOSITORY_PREFIX}/name:tag; keep scratch and earlier stage aliases unchanged.",
        rationale: "Explicit registry and repository paths avoid implicit Docker Hub normalization and untraceable image expansion.",
        before: "FROM ubuntu:24.04",
        after: "FROM docker.io/library/ubuntu:24.04",
    },
    RuleDoc {
        code: IMAGE_TAG,
        description: "Require explicit tags for external image references",
        applies_to: "Top-level Dockerfile FROM and COPY --from external image references",
        when: "An external image reference lacks an explicit :tag; a digest alone does not satisfy the rule.",
        layout: "Add an explicit :tag before any optional @digest and keep local stage and scratch references unchanged.",
        rationale: "An explicit tag prevents implicit default-tag resolution and keeps digest-only references from hiding the intended version.",
        before: "FROM docker.io/library/ubuntu@sha256:abc",
        after: "FROM docker.io/library/ubuntu:24.04@sha256:abc",
    },
];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily { id: LAYOUT, description: "Dockerfile instruction and assignment layout rules", codes: LAYOUT_CODES },
    RuleFamily { id: IMAGES, description: "Dockerfile image reference rules", codes: IMAGE_CODES },
];

pub(crate) fn check(root: Node<'_>, text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    findings.extend(check_instruction_layout(root, text));
    findings.extend(check_quoted_assignment(root));
    findings.extend(check_run_layout(root, text));
    findings.extend(check_image_references(root, text));
    findings
}

fn check_instruction_layout(root: Node<'_>, text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for instruction in top_level_instructions(root) {
        if let Some(keyword) = instruction.child(0) {
            let source = &text[keyword.byte_range()];
            if source != source.to_ascii_uppercase() {
                findings.push(make_finding(
                    LAYOUT,
                    INSTRUCTION_LAYOUT,
                    span_of(keyword),
                    "Dockerfile instruction keyword must be uppercase".to_owned(),
                ));
            }
        }
        let line_start = text[..instruction.start_byte()].rfind('\n').map_or(0, |index| index + 1);
        let indent = &text[line_start..instruction.start_byte()];
        if !indent.is_empty() && indent.bytes().all(|byte| byte == b' ' || byte == b'\t') {
            findings.push(make_finding(
                LAYOUT,
                INSTRUCTION_LAYOUT,
                Span::new(line_start, instruction.start_byte()),
                "top-level Dockerfile instruction must start at column 0".to_owned(),
            ));
        }
        if instruction.kind() == "from_instruction" {
            for index in 0..instruction.child_count() {
                if let Some(child) = instruction.child(index).filter(|child| child.kind() == "AS") {
                    let source = &text[child.byte_range()];
                    if source != source.to_ascii_uppercase() {
                        findings.push(make_finding(LAYOUT, INSTRUCTION_LAYOUT, span_of(child), "FROM AS keyword must be uppercase".to_owned()));
                    }
                }
            }
        }
    }
    findings
}

fn check_quoted_assignment(root: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for instruction in top_level_instructions(root) {
        match instruction.kind() {
            "arg_instruction" => check_arg_instruction(instruction, &mut findings),
            "env_instruction" => check_env_instruction(instruction, &mut findings),
            _ => {}
        }
    }
    findings
}

fn check_run_layout(root: Node<'_>, text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for instruction in top_level_instructions(root).into_iter().filter(|instruction| instruction.kind() == "run_instruction") {
        if !direct_children(instruction, "json_string_array").is_empty() || direct_children(instruction, "shell_command").is_empty() {
            continue;
        }
        if !has_line_continuation(instruction) {
            continue;
        }
        let line_start = text[..instruction.start_byte()].rfind('\n').map_or(0, |index| index + 1);
        let line_end = text[instruction.start_byte()..].find('\n').map_or(text.len(), |index| instruction.start_byte() + index);
        let line_end = if line_end > line_start && text.as_bytes()[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        let line = &text[line_start..line_end];
        if !valid_run_header(line) {
            findings.push(make_finding(
                LAYOUT,
                RUN_LAYOUT,
                Span::new(line_start, line_end),
                "multiline RUN header must end with a backslash and contain only RUN and -- flags".to_owned(),
            ));
        }
    }
    findings
}

fn has_line_continuation(node: Node<'_>) -> bool {
    for index in 0..node.child_count() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if child.kind() == "heredoc_block" || child.kind() == "heredoc_content" {
            continue;
        }
        if child.kind() == "line_continuation" || has_line_continuation(child) {
            return true;
        }
    }
    false
}

fn valid_run_header(line: &str) -> bool {
    let Some(body) = line.trim_end().strip_suffix('\\') else {
        return false;
    };
    let mut tokens = body.split_whitespace();
    let Some(keyword) = tokens.next() else {
        return false;
    };
    keyword.eq_ignore_ascii_case("RUN") && tokens.all(|token| token.starts_with("--"))
}

fn check_arg_instruction(instruction: Node<'_>, findings: &mut Vec<Finding>) {
    let pairs = direct_children(instruction, "arg_pair");
    if pairs.len() != 1 {
        findings.push(make_finding(LAYOUT, QUOTED_ASSIGNMENT, span_of(instruction), "ARG must declare exactly one assignment".to_owned()));
        return;
    }
    let pair = pairs[0];
    let Some(equals) = direct_children(pair, "=").into_iter().next() else {
        return;
    };
    if !full_double_quoted(pair, equals.end_byte()) {
        findings.push(make_finding(LAYOUT, QUOTED_ASSIGNMENT, span_of(pair), "ARG value must be a complete double-quoted string".to_owned()));
    }
}

fn check_env_instruction(instruction: Node<'_>, findings: &mut Vec<Finding>) {
    let pairs = direct_children(instruction, "env_pair");
    if pairs.len() != 1 {
        findings.push(make_finding(LAYOUT, QUOTED_ASSIGNMENT, span_of(instruction), "ENV must declare exactly one assignment".to_owned()));
        return;
    }
    let pair = pairs[0];
    let Some(equals) = direct_children(pair, "=").into_iter().next() else {
        findings.push(make_finding(
            LAYOUT,
            QUOTED_ASSIGNMENT,
            span_of(pair),
            "ENV must use KEY=\"value\" instead of the legacy space form".to_owned(),
        ));
        return;
    };
    if !full_double_quoted(pair, equals.end_byte()) {
        findings.push(make_finding(LAYOUT, QUOTED_ASSIGNMENT, span_of(pair), "ENV value must be a complete double-quoted string".to_owned()));
    }
}

fn full_double_quoted(pair: Node<'_>, value_start: usize) -> bool {
    let value_end = pair.end_byte();
    value_start < value_end
        && direct_children(pair, "double_quoted_string")
            .into_iter()
            .any(|node| node.start_byte() == value_start && node.end_byte() == value_end)
}

fn check_image_references(root: Node<'_>, text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut aliases = HashSet::new();
    for instruction in top_level_instructions(root) {
        match instruction.kind() {
            "from_instruction" => check_from_instruction(instruction, text, &mut aliases, &mut findings),
            "copy_instruction" => check_copy_instruction(instruction, text, &aliases, &mut findings),
            _ => {}
        }
    }
    findings
}

fn check_from_instruction(instruction: Node<'_>, text: &str, aliases: &mut HashSet<String>, findings: &mut Vec<Finding>) {
    if let Some(image_spec) = direct_children(instruction, "image_spec").into_iter().next()
        && let Some(image_name) = image_spec.child_by_field_name("name")
    {
        let name = &text[image_name.byte_range()];
        let has_tag = image_spec.child_by_field_name("tag").is_some();
        let has_digest = image_spec.child_by_field_name("digest").is_some();
        let local = !has_tag && !has_digest && (name == "scratch" || aliases.contains(&name.to_ascii_lowercase()));
        if !local {
            if !qualified_name(name) {
                findings.push(make_finding(
                    IMAGES,
                    IMAGE_QUALIFIED,
                    span_of(image_name),
                    format!("external image must include an explicit registry: {name}"),
                ));
            }
            if !has_tag {
                findings.push(make_finding(IMAGES, IMAGE_TAG, span_of(image_spec), format!("external image must include an explicit tag: {name}")));
            }
        }
    }
    if let Some(alias) = instruction.child_by_field_name("as") {
        aliases.insert(text[alias.byte_range()].to_ascii_lowercase());
    }
}

fn check_copy_instruction(instruction: Node<'_>, text: &str, aliases: &HashSet<String>, findings: &mut Vec<Finding>) {
    for param in direct_children(instruction, "param") {
        let Some((name, value)) = param_parts(param, text) else {
            continue;
        };
        if name != "from" {
            continue;
        }
        let value = strip_outer_quotes(value.unwrap_or_default());
        if aliases.contains(&value.to_ascii_lowercase()) {
            continue;
        }
        let reference = parse_reference(value);
        if reference.name == "scratch" && !reference.has_tag && !reference.has_digest {
            continue;
        }
        if !qualified_name(reference.name) {
            findings.push(make_finding(
                IMAGES,
                IMAGE_QUALIFIED,
                span_of(param),
                format!("external image must include an explicit registry: {}", reference.name),
            ));
        }
        if !reference.has_tag {
            findings.push(make_finding(
                IMAGES,
                IMAGE_TAG,
                span_of(param),
                format!("external image must include an explicit tag: {}", reference.name),
            ));
        }
    }
}

struct ImageReference<'a> {
    name: &'a str,
    has_tag: bool,
    has_digest: bool,
}

fn parse_reference(value: &str) -> ImageReference<'_> {
    let (before_digest, has_digest) = match value.split_once('@') {
        Some((before, _)) => (before, true),
        None => (value, false),
    };
    let tail_start = before_digest.rfind('/').map_or(0, |index| index + 1);
    let tail = &before_digest[tail_start..];
    let colon = tail.find(':');
    let has_tag = colon.is_some_and(|index| index + 1 < tail.len());
    let name_end = colon.map_or(before_digest.len(), |index| tail_start + index);
    ImageReference { name: &before_digest[..name_end], has_tag, has_digest }
}

fn qualified_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.contains('$') {
        return name.strip_prefix(INTERNAL_PREFIX).is_some_and(|suffix| !suffix.is_empty());
    }
    let Some((registry, path)) = name.split_once('/') else {
        return false;
    };
    if registry.is_empty() || path.is_empty() {
        return false;
    }
    if !(registry.contains('.') || registry.contains(':') || registry == "localhost") {
        return false;
    }
    if registry == "docker.io" {
        let segments: Vec<&str> = path.split('/').collect();
        segments.len() >= 2 && segments.iter().all(|segment| !segment.is_empty())
    } else {
        !path.is_empty()
    }
}

fn param_parts<'a>(param: Node<'_>, text: &'a str) -> Option<(&'a str, Option<&'a str>)> {
    let source = text.get(param.byte_range())?;
    let body = source.strip_prefix("--")?;
    match body.split_once('=') {
        Some((name, value)) => Some((name, Some(value))),
        None => Some((body, None)),
    }
}

fn strip_outer_quotes(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && (bytes[0] == b'"' || bytes[0] == b'\'') && bytes[bytes.len() - 1] == bytes[0] {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn top_level_instructions<'tree>(root: Node<'tree>) -> Vec<Node<'tree>> {
    (0..root.child_count())
        .filter_map(|index| root.child(index))
        .filter(|child| child.is_named() && child.kind().ends_with("_instruction"))
        .collect()
}

fn direct_children<'tree>(node: Node<'tree>, kind: &str) -> Vec<Node<'tree>> {
    (0..node.child_count()).filter_map(|index| node.child(index)).filter(|child| child.kind() == kind).collect()
}

fn span_of(node: Node<'_>) -> Span {
    let range = node.byte_range();
    Span::new(range.start, range.end)
}

fn make_finding(rule: &'static str, code: &'static str, span: Span, message: String) -> Finding {
    Finding {
        rule: rule.to_owned(),
        code: Some(code.to_owned()),
        severity: Severity::Warning,
        message,
        span,
        fix: None,
    }
}
