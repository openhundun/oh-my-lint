//! Kubernetes YAML 的 flow, 字段顺序, quantity, 默认字段与镜像规则;

use oh_my_lint_lib_core::model::{RuleDoc, TextEdit};
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

use super::mapping::{
    MappingEntry, entries_sorted, mapping_child_mapping, mapping_data, mapping_field_node, mapping_node, mapping_pair_node, named_children, named_content, new_simple_entry, pair_colon,
    render_mapping, scalar_kind, scalar_node, scalar_raw, scalar_value, sequence_mapping_items, sequence_node, sorted_entries, unquote,
};
use super::quantity::{QuantityOutcome, normalize_cpu, normalize_memory};

pub(crate) const FLOW_FAMILY: &str = "kubectl-flow";
pub(crate) const ORDER_FAMILY: &str = "kubectl-order";
pub(crate) const RESOURCE_FAMILY: &str = "kubectl-resources";
pub(crate) const DEFAULT_FAMILY: &str = "kubectl-defaults";
pub(crate) const IMAGE_FAMILY: &str = "kubectl-images";
pub(crate) const CODE_FLOW_FIELDS: &str = "kubectl-flow-fields";
pub(crate) const CODE_FIELD_ORDER: &str = "kubectl-field-order";
pub(crate) const CODE_RESOURCE_QUANTITY: &str = "kubectl-resource-quantity";
pub(crate) const CODE_PORT_PROTOCOL: &str = "kubectl-port-protocol";
pub(crate) const CODE_SERVICE_TARGET_PORT: &str = "kubectl-service-target-port";
pub(crate) const CODE_IMAGE_REFERENCE: &str = "kubectl-image-reference";
pub(crate) const CODE_IMAGE_TAG: &str = "kubectl-image-tag";
pub(crate) const CODE_IMAGE_PULL_POLICY: &str = "kubectl-image-pull-policy";

/// `rules` 与 `explain` 共享的规则说明;
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static FLOW_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_FLOW_FIELDS,
    description: "Use flow mappings for selected Kubernetes fields",
    applies_to: "Kubernetes Service spec.ports items; pod container ports, env, and volumeMounts items; container resources.limits and resources.requests mappings",
    when: "A selected Kubernetes mapping is written in block style, contains only simple single-line scalar entries, and has no intervening comments or nested structures.",
    layout: "Format the selected mapping as a one-line flow mapping `{ key: value, ... }` in original key order, preserving scalar spelling, sequence-item prefixes, comments outside the mapping, and all unrelated YAML bytes.",
    rationale: "Short homogeneous Kubernetes records remain readable when each record occupies one line; the flow mappings cover entirely independent, single-level fields and ignore nested records.",
    before: "  ports:\n    - port: 8000\n      targetPort: 8000\n  resources:\n    limits:\n      cpu: 100m\n      memory: 512Mi",
    after: "  ports:\n    - { port: 8000, targetPort: 8000 }\n  resources:\n    limits: { cpu: 100m, memory: 512Mi }",
}];

static ORDER_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_FIELD_ORDER,
    description: "Order Kubernetes mapping fields with kyaml precedence",
    applies_to: "All mappings in Kubernetes documents that contain apiVersion and kind",
    when: "A mapping's keys are not in kyaml field priority order; known fields precede unknown fields, and unknown fields are ordered lexicographically.",
    layout: "Sort mapping entries by kyaml's static field priority, falling back to lexicographic order for unknown keys; preserve list order and skip mappings containing comments, anchors, tags, block scalars, or blank lines.",
    rationale: "This matches kustomize/kyaml's common Kubernetes formatting order without requiring per-Kind Go schema definitions.",
    before: "metadata:\n  annotations:\n    owner: x\n  labels:\n    app: x\n  name: app\n  namespace: infra",
    after: "metadata:\n  name: app\n  namespace: infra\n  labels:\n    app: x\n  annotations:\n    owner: x",
}];

static RESOURCE_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_RESOURCE_QUANTITY,
    description: "Normalize Kubernetes container CPU and memory quantities",
    applies_to: "Container resources.limits and resources.requests cpu and memory fields",
    when: "A CPU quantity is not an integer millicore value, or a memory quantity is not an integer Mi value; memory below 1Mi or non-integral Mi is reported without automatic conversion.",
    layout: "Write CPU as `<integer>m` and memory as `<integer>Mi` using exact arithmetic; do not approximate values that cannot be represented exactly.",
    rationale: "One canonical CPU and memory unit removes equivalent spellings such as 0.5 / 500m and 1Gi / 1024Mi while avoiding lossy rounding.",
    before: "resources:\n  limits:\n    cpu: 0.5\n    memory: 1Gi",
    after: "resources:\n  limits:\n    cpu: 500m\n    memory: 1024Mi",
}];

static DEFAULT_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: CODE_PORT_PROTOCOL,
        description: "Make port protocol explicit only when the array varies",
        applies_to: "Service spec.ports and container ports arrays",
        when: "All ports use the default TCP protocol but protocol fields are written, or any port uses UDP/SCTP and not every port has an explicit protocol.",
        layout: "When all effective protocols are TCP, remove all protocol fields; otherwise write protocol on every port, using TCP for missing values.",
        rationale: "Redundant default fields are omitted, while mixed protocols remain visible on every item.",
        before: "ports:\n  - port: 8000\n  - port: 5353\n    protocol: UDP",
        after: "ports:\n  - port: 8000\n    protocol: TCP\n  - port: 5353\n    protocol: UDP",
    },
    RuleDoc {
        code: CODE_SERVICE_TARGET_PORT,
        description: "Make Service targetPort explicit only when it varies from port",
        applies_to: "Service spec.ports arrays",
        when: "All targetPort values equal their port but explicit targetPort fields are written, or any targetPort differs and not every item has an explicit targetPort.",
        layout: "When every effective targetPort equals port, remove all targetPort fields; otherwise write targetPort on every item, using port as the default value.",
        rationale: "Default targetPort values stay hidden when uniform and become explicit when the array contains a real variation.",
        before: "ports:\n  - port: 8000\n  - port: 9090\n    targetPort: 9091",
        after: "ports:\n  - port: 8000\n    targetPort: 8000\n  - port: 9090\n    targetPort: 9091",
    },
];

static IMAGE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: CODE_IMAGE_REFERENCE,
        description: "Report image references without a full registry/repository prefix",
        applies_to: "Pod container image fields",
        when: "An image reference does not contain an explicit registry and a registry/namespace/repository path.",
        layout: "Do not rewrite the image reference; keep the existing registry and repository when present and report missing registry or repository prefix.",
        rationale: "Explicit registry and repository paths make image provenance reviewable without silently changing image identity.",
        before: "image: nginx:1.25",
        after: "image: docker.io/library/nginx:1.25",
    },
    RuleDoc {
        code: CODE_IMAGE_TAG,
        description: "Require an explicit image tag or digest",
        applies_to: "Pod container image fields",
        when: "An image reference has neither an explicit tag nor a digest.",
        layout: "Append `:latest` when no tag is present; explicit `:latest` and digest-pinned references are accepted.",
        rationale: "Implicit tags hide which image version is running; the canonical missing-tag form is explicit `:latest`.",
        before: "image: nginx",
        after: "image: nginx:latest",
    },
    RuleDoc {
        code: CODE_IMAGE_PULL_POLICY,
        description: "Make imagePullPolicy explicit only when container defaults vary",
        applies_to: "Pod containers, initContainers, and ephemeralContainers lists",
        when: "All containers share the same effective default policy and no explicit override exists, but default fields are written; or defaults differ / an override exists and some fields are missing.",
        layout: "A latest tag or untagged non-digest image defaults to Always; other tags and digest-only images default to IfNotPresent. Remove explicit defaults when uniform, otherwise write the effective policy on every container in the list.",
        rationale: "Same effective policy can omit repetitive defaults; differing policies or explicit overrides should be visible on every container.",
        before: "containers:\n  - name: app\n    image: example/app:1.0\n    imagePullPolicy: IfNotPresent\n  - name: debug\n    image: example/debug:latest",
        after: "containers:\n  - name: app\n    image: example/app:1.0\n    imagePullPolicy: IfNotPresent\n  - name: debug\n    image: example/debug:latest\n    imagePullPolicy: Always",
    },
];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily { id: FLOW_FAMILY, description: "Kubernetes field flow-mapping rules", codes: FLOW_CODES },
    RuleFamily { id: ORDER_FAMILY, description: "Kubernetes field ordering rules", codes: ORDER_CODES },
    RuleFamily { id: RESOURCE_FAMILY, description: "Kubernetes resource quantity rules", codes: RESOURCE_CODES },
    RuleFamily { id: DEFAULT_FAMILY, description: "Kubernetes explicit default field rules", codes: DEFAULT_CODES },
    RuleFamily {
        id: IMAGE_FAMILY,
        description: "Kubernetes image reference and pull policy rules",
        codes: IMAGE_CODES,
    },
];

#[derive(Debug)]
pub(crate) struct Candidate {
    pub family: &'static str,
    pub code: &'static str,
    pub span: Span,
    pub message: String,
    pub edit: Option<TextEdit>,
}

fn candidate(family: &'static str, code: &'static str, span: Span, message: impl Into<String>, edit: Option<TextEdit>) -> Candidate {
    Candidate { family, code, span, message: message.into(), edit }
}

pub(crate) fn check_all(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    candidates.extend(check_flow(root, text));
    candidates.extend(check_order(root, text));
    candidates.extend(check_quantity(root, text));
    candidates.extend(check_port_protocol(root, text));
    candidates.extend(check_service_target_port(root, text));
    candidates.extend(check_image_pull_policy(root, text));
    candidates.extend(check_image_reference(root, text));
    candidates.sort_by(|left, right| (left.span.start, left.family, left.code).cmp(&(right.span.start, right.family, right.code)));
    candidates
}

#[derive(Clone, Copy)]
enum FlowContext<'a> {
    SequenceItem,
    MappingValue(Node<'a>),
}

pub(crate) fn check_flow(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (root_mapping, kind) in documents(root, text) {
        if kind == "Service"
            && let Some(spec) = mapping_child_mapping(root_mapping, text, "spec")
            && let Some(ports) = mapping_field_node(spec, text, "ports").and_then(|value| sequence_node(value))
            && let Some(items) = sequence_mapping_items(ports, text)
        {
            for mapping in items {
                add_flow_candidate(mapping, text, FlowContext::SequenceItem, "Service spec.ports item", &mut candidates);
            }
        }
        if let Some(pod_spec) = pod_spec_for(root_mapping, &kind, text) {
            for container in containers_for_pod(pod_spec, text) {
                for field in ["ports", "env", "volumeMounts"] {
                    let Some(sequence) = mapping_field_node(container, text, field).and_then(|value| sequence_node(value)) else {
                        continue;
                    };
                    let Some(items) = sequence_mapping_items(sequence, text) else {
                        continue;
                    };
                    for mapping in items {
                        add_flow_candidate(mapping, text, FlowContext::SequenceItem, &format!("container {field} item"), &mut candidates);
                    }
                }
                let Some(resources) = mapping_child_mapping(container, text, "resources") else {
                    continue;
                };
                for field in ["limits", "requests"] {
                    if let Some((pair, value)) = mapping_pair_node(resources, text, field)
                        && let Some(mapping) = mapping_node(value)
                    {
                        add_flow_candidate(mapping, text, FlowContext::MappingValue(pair), &format!("container resources.{field}"), &mut candidates);
                    }
                }
            }
        }
    }
    candidates
}

fn add_flow_candidate(mapping: Node<'_>, text: &str, context: FlowContext<'_>, label: &str, candidates: &mut Vec<Candidate>) {
    let Some(data) = mapping_data(mapping, text) else {
        return;
    };
    if data.flow {
        return;
    }
    let mut pairs = Vec::with_capacity(data.entries.len());
    for entry in &data.entries {
        if !matches!(entry.value_kind.as_str(), "plain_scalar" | "single_quote_scalar" | "double_quote_scalar") {
            return;
        }
        if entry.value_raw.contains(['\n', '\r']) || entry.key_raw.contains(['\n', '\r']) || !flow_scalar_safe(entry) {
            return;
        }
        pairs.push(format!("{}: {}", entry.key_raw, entry.value_raw));
    }
    let flow = format!("{{ {} }}", pairs.join(", "));
    if !valid_flow_mapping(&flow) {
        return;
    }
    let (edit, finding_span) = match context {
        FlowContext::SequenceItem => (TextEdit { span: data.replace_span, replacement: flow }, data.replace_span),
        FlowContext::MappingValue(pair) => {
            let Some(colon) = pair_colon(pair) else {
                return;
            };
            let Some(gap) = text.get(colon.end_byte()..data.replace_span.start) else {
                return;
            };
            if !gap.chars().all(char::is_whitespace) {
                return;
            }
            (
                TextEdit { span: Span::new(colon.end_byte(), data.replace_span.end), replacement: format!(" {flow}") },
                data.replace_span,
            )
        }
    };
    candidates.push(candidate(FLOW_FAMILY, CODE_FLOW_FIELDS, finding_span, format!("use flow mapping for {label}"), Some(edit)));
}

fn flow_scalar_safe(entry: &MappingEntry) -> bool {
    if entry.value_kind == "plain_scalar" {
        let raw = entry.value_raw.trim();
        if raw.is_empty()
            || raw.contains(',')
            || raw.contains('[')
            || raw.contains(']')
            || raw.contains('{')
            || raw.contains('}')
            || raw.contains('#')
            || raw.contains(": ")
            || raw.starts_with('?')
            || raw.starts_with(':')
        {
            return false;
        }
    }
    if entry.key_raw.starts_with('"') || entry.key_raw.starts_with('\'') {
        return true;
    }
    let key = entry.key_raw.trim();
    !key.is_empty() && !key.contains(',') && !key.contains('[') && !key.contains(']') && !key.contains('{') && !key.contains('}') && !key.contains('#')
}

pub(crate) fn check_order(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (mapping, _) in documents(root, text) {
        visit_order_candidates(mapping, text, &mut candidates);
    }
    candidates
}

fn visit_order_candidates(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    if matches!(node.kind(), "block_mapping" | "flow_mapping")
        && let Some(data) = mapping_data(node, text)
        && !entries_sorted(&data.entries)
    {
        let sorted = sorted_entries(&data.entries);
        let edit = render_mapping(&data, &sorted);
        candidates.push(candidate(
            ORDER_FAMILY,
            CODE_FIELD_ORDER,
            data.replace_span,
            "order Kubernetes fields with kyaml precedence",
            Some(edit),
        ));
    }
    for child in named_children(node) {
        visit_order_candidates(child, text, candidates);
    }
}

pub(crate) fn check_quantity(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (root_mapping, kind) in documents(root, text) {
        let Some(pod_spec) = pod_spec_for(root_mapping, &kind, text) else {
            continue;
        };
        for container in containers_for_pod(pod_spec, text) {
            let Some(resources) = mapping_child_mapping(container, text, "resources") else {
                continue;
            };
            for resource_kind in ["limits", "requests"] {
                let Some(mapping) = mapping_field_node(resources, text, resource_kind).and_then(|value| mapping_node(value)) else {
                    continue;
                };
                for field in ["cpu", "memory"] {
                    let Some(value_node) = mapping_field_node(mapping, text, field) else {
                        continue;
                    };
                    let Some(content) = scalar_node(value_node) else {
                        continue;
                    };
                    let Some(raw) = scalar_raw(value_node, text) else {
                        continue;
                    };
                    let value = unquote(raw);
                    let outcome = if field == "cpu" { normalize_cpu(value) } else { normalize_memory(value) };
                    let Some(outcome) = outcome else {
                        continue;
                    };
                    let span = Span::new(content.start_byte(), content.end_byte());
                    match outcome {
                        QuantityOutcome::Canonical(canonical) => {
                            if canonical != value {
                                let kind = scalar_kind(value_node).unwrap_or("plain_scalar");
                                let edit = TextEdit { span, replacement: render_scalar(kind, &canonical) };
                                candidates.push(candidate(
                                    RESOURCE_FAMILY,
                                    CODE_RESOURCE_QUANTITY,
                                    span,
                                    format!("normalize {field} quantity to {canonical}"),
                                    Some(edit),
                                ));
                            }
                        }
                        QuantityOutcome::BelowOneMi => {
                            candidates.push(candidate(
                                RESOURCE_FAMILY,
                                CODE_RESOURCE_QUANTITY,
                                span,
                                "memory quantity is below 1Mi and cannot be normalized to integer Mi",
                                None,
                            ));
                        }
                        QuantityOutcome::NotIntegerMi => {
                            candidates.push(candidate(RESOURCE_FAMILY, CODE_RESOURCE_QUANTITY, span, "memory quantity is not an integer number of Mi", None));
                        }
                        QuantityOutcome::NotIntegerMilli => {
                            candidates.push(candidate(RESOURCE_FAMILY, CODE_RESOURCE_QUANTITY, span, "cpu quantity is not an integer number of millicores", None));
                        }
                    }
                }
            }
        }
    }
    candidates
}

pub(crate) fn check_port_protocol(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (mapping, kind) in documents(root, text) {
        let mut sequences = Vec::new();
        if kind == "Service"
            && let Some(spec) = mapping_child_mapping(mapping, text, "spec")
            && let Some(ports) = mapping_field_node(spec, text, "ports").and_then(|value| sequence_node(value))
        {
            sequences.push(ports);
        }
        if let Some(pod_spec) = pod_spec_for(mapping, &kind, text) {
            for container in containers_for_pod(pod_spec, text) {
                if let Some(ports) = mapping_field_node(container, text, "ports").and_then(|value| sequence_node(value)) {
                    sequences.push(ports);
                }
            }
        }
        for sequence in sequences {
            normalize_port_protocol(sequence, text, &mut candidates);
        }
    }
    candidates
}

fn normalize_port_protocol(sequence: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let Some(items) = sequence_mapping_items(sequence, text) else {
        return;
    };
    let mut prepared = Vec::with_capacity(items.len());
    let mut protocols = Vec::with_capacity(items.len());
    for item in items {
        let Some(data) = mapping_data(item, text) else {
            return;
        };
        let protocol = match data.get("protocol") {
            None => "TCP",
            Some(entry) => match entry.scalar_value.as_deref() {
                Some("TCP") => "TCP",
                Some("UDP") => "UDP",
                Some("SCTP") => "SCTP",
                _ => return,
            },
        };
        protocols.push(protocol);
        prepared.push(data);
    }
    if prepared.is_empty() {
        return;
    }
    let all_tcp = protocols.iter().all(|protocol| *protocol == "TCP");
    for (data, protocol) in prepared.iter().zip(protocols) {
        let mut entries = data.entries.clone();
        let existing = entries.iter().position(|entry| entry.key == "protocol");
        let changed = if all_tcp {
            if let Some(index) = existing {
                entries.remove(index);
                true
            } else {
                false
            }
        } else if existing.is_none() {
            entries.push(new_simple_entry("protocol", protocol));
            true
        } else {
            false
        };
        if changed {
            let edit = render_mapping(data, &entries);
            candidates.push(candidate(
                DEFAULT_FAMILY,
                CODE_PORT_PROTOCOL,
                data.replace_span,
                if all_tcp {
                    "omit default TCP protocol when all ports use TCP"
                } else {
                    "make protocol explicit for all ports in this array"
                },
                Some(edit),
            ));
        }
    }
}

pub(crate) fn check_service_target_port(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (mapping, kind) in documents(root, text) {
        if kind != "Service" {
            continue;
        }
        let Some(spec) = mapping_child_mapping(mapping, text, "spec") else {
            continue;
        };
        let Some(ports) = mapping_field_node(spec, text, "ports").and_then(|value| sequence_node(value)) else {
            continue;
        };
        normalize_service_target_port(ports, text, &mut candidates);
    }
    candidates
}

fn normalize_service_target_port(sequence: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let Some(items) = sequence_mapping_items(sequence, text) else {
        return;
    };
    let mut prepared = Vec::with_capacity(items.len());
    let mut ports: Vec<String> = Vec::with_capacity(items.len());
    let mut targets: Vec<Option<String>> = Vec::with_capacity(items.len());
    for item in items {
        let Some(data) = mapping_data(item, text) else {
            return;
        };
        let Some(port) = data.get("port") else {
            return;
        };
        if port.value_kind != "plain_scalar" {
            return;
        }
        let Some(port_value) = port.scalar_value.as_deref() else {
            return;
        };
        let target = match data.get("targetPort") {
            None => None,
            Some(entry) => {
                if entry.value_kind != "plain_scalar" {
                    return;
                }
                let Some(value) = entry.scalar_value.as_deref() else {
                    return;
                };
                Some(value)
            }
        };
        ports.push(port_value.to_owned());
        targets.push(target.map(str::to_owned));
        prepared.push(data);
    }
    if prepared.is_empty() {
        return;
    }
    let any_different = targets.iter().zip(&ports).any(|(target, port)| target.as_deref().is_some_and(|value| value != port.as_str()));
    for (data, (port, target)) in prepared.iter().zip(ports.into_iter().zip(targets)) {
        let mut entries = data.entries.clone();
        let index = entries.iter().position(|entry| entry.key == "targetPort");
        let changed = if any_different {
            if index.is_none() {
                entries.push(new_simple_entry("targetPort", &port));
                true
            } else {
                false
            }
        } else if target.is_some() {
            if let Some(index) = index {
                entries.remove(index);
            }
            true
        } else {
            false
        };
        if changed {
            let edit = render_mapping(data, &entries);
            candidates.push(candidate(
                DEFAULT_FAMILY,
                CODE_SERVICE_TARGET_PORT,
                data.replace_span,
                if any_different {
                    "make targetPort explicit for all Service ports in this array"
                } else {
                    "omit default targetPort when it equals port"
                },
                Some(edit),
            ));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PullDefault {
    Always,
    IfNotPresent,
}

impl PullDefault {
    fn as_str(self) -> &'static str {
        match self {
            Self::Always => "Always",
            Self::IfNotPresent => "IfNotPresent",
        }
    }
}

pub(crate) fn check_image_pull_policy(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (root_mapping, kind) in documents(root, text) {
        let Some(pod_spec) = pod_spec_for(root_mapping, &kind, text) else {
            continue;
        };
        for containers in container_lists_for_pod(pod_spec, text) {
            normalize_image_pull_policy(&containers, text, &mut candidates);
        }
    }
    candidates
}

fn normalize_image_pull_policy(containers: &[Node<'_>], text: &str, candidates: &mut Vec<Candidate>) {
    let mut prepared = Vec::with_capacity(containers.len());
    let mut defaults = Vec::with_capacity(containers.len());
    let mut policies = Vec::with_capacity(containers.len());
    for container in containers {
        let Some(image_node) = mapping_field_node(*container, text, "image") else {
            return;
        };
        let Some(image) = scalar_value(image_node, text) else {
            return;
        };
        let Some(reference) = ImageReference::parse(&image) else {
            return;
        };
        let default = reference.default_pull_policy();
        let policy = match mapping_field_node(*container, text, "imagePullPolicy") {
            None => None,
            Some(node) => {
                let Some(value) = scalar_value(node, text) else {
                    return;
                };
                if !matches!(value.as_str(), "Always" | "IfNotPresent" | "Never") {
                    return;
                }
                Some(value)
            }
        };
        let Some(data) = mapping_data(*container, text) else {
            return;
        };
        defaults.push(default);
        policies.push(policy);
        prepared.push(data);
    }
    if prepared.is_empty() {
        return;
    }
    let same_default = defaults.windows(2).all(|window| window[0] == window[1]);
    let has_override = policies.iter().zip(&defaults).any(|(policy, default)| policy.as_deref().is_some_and(|value| value != default.as_str()));
    let demand_explicit = !same_default || has_override;
    for (data, (default, policy)) in prepared.iter().zip(defaults.into_iter().zip(policies)) {
        let desired = demand_explicit.then_some(policy.as_deref().unwrap_or(default.as_str()));
        let mut entries = data.entries.clone();
        let index = entries.iter().position(|entry| entry.key == "imagePullPolicy");
        let changed = match desired {
            None => {
                if let Some(index) = index {
                    entries.remove(index);
                    true
                } else {
                    false
                }
            }
            Some(value) => {
                if index.is_none() {
                    entries.push(new_simple_entry("imagePullPolicy", value));
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            let edit = render_mapping(data, &entries);
            candidates.push(candidate(
                IMAGE_FAMILY,
                CODE_IMAGE_PULL_POLICY,
                data.replace_span,
                if demand_explicit {
                    "make imagePullPolicy explicit for every container in this list"
                } else {
                    "omit default imagePullPolicy when all containers share the same effective policy"
                },
                Some(edit),
            ));
        }
    }
}

pub(crate) fn check_image_reference(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (root_mapping, kind) in documents(root, text) {
        let Some(pod_spec) = pod_spec_for(root_mapping, &kind, text) else {
            continue;
        };
        for container in containers_for_pod(pod_spec, text) {
            let Some(image_node) = mapping_field_node(container, text, "image") else {
                continue;
            };
            let Some(content) = scalar_node(image_node) else {
                continue;
            };
            let Some(raw) = scalar_value(image_node, text) else {
                continue;
            };
            let Some(reference) = ImageReference::parse(&raw) else {
                continue;
            };
            let span = Span::new(content.start_byte(), content.end_byte());
            if !reference.has_full_prefix() {
                let message = if reference.has_registry() {
                    "image reference lacks a complete registry/repository prefix"
                } else {
                    "image reference lacks an explicit registry prefix"
                };
                candidates.push(candidate(IMAGE_FAMILY, CODE_IMAGE_REFERENCE, span, message, None));
            }
            if !reference.has_tag && !reference.has_digest {
                let kind = scalar_kind(image_node).unwrap_or("plain_scalar");
                let replacement = render_scalar(kind, &format!("{}:latest", reference.name));
                candidates.push(candidate(
                    IMAGE_FAMILY,
                    CODE_IMAGE_TAG,
                    span,
                    "image tag must be explicit; add :latest",
                    Some(TextEdit { span, replacement }),
                ));
            }
        }
    }
    candidates
}

struct ImageReference<'a> {
    name: &'a str,
    tag: Option<&'a str>,
    has_digest: bool,
    has_tag: bool,
}

impl<'a> ImageReference<'a> {
    fn parse(raw: &'a str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() || raw.chars().any(char::is_whitespace) || raw.contains('$') || raw.contains('{') {
            return None;
        }
        let (name, digest) = match raw.split_once('@') {
            Some((name, digest)) if !digest.is_empty() => (name, Some(digest)),
            Some(_) => return None,
            None => (raw, None),
        };
        if name.is_empty() {
            return None;
        }
        let last_component = name.rsplit('/').next().unwrap_or(name);
        let (tag, has_tag) = match last_component.rsplit_once(':') {
            Some((_, tag)) if !tag.is_empty() => (Some(tag), true),
            Some(_) => return None,
            None => (None, false),
        };
        Some(Self { name, tag, has_digest: digest.is_some(), has_tag })
    }

    fn has_registry(&self) -> bool {
        let mut segments = self.name.split('/');
        let first = segments.next().unwrap_or_default();
        let has_second = segments.next().is_some();
        has_second && (first.contains('.') || first.contains(':') || first == "localhost")
    }

    fn has_full_prefix(&self) -> bool {
        if !self.has_registry() {
            return false;
        }
        self.name.split('/').count() >= 3
    }

    fn default_pull_policy(&self) -> PullDefault {
        if self.has_digest && !self.has_tag {
            return PullDefault::IfNotPresent;
        }
        match self.tag {
            None | Some("latest") => PullDefault::Always,
            Some(_) => PullDefault::IfNotPresent,
        }
    }
}

fn documents<'a>(root: Node<'a>, text: &str) -> Vec<(Node<'a>, String)> {
    let mut documents = Vec::new();
    for document in named_children(root) {
        if document.kind() != "document" {
            continue;
        }
        let Some(content) = named_content(document) else {
            continue;
        };
        let Some(mapping) = mapping_node(content) else {
            continue;
        };
        let Some(api_version) = mapping_field_node(mapping, text, "apiVersion").and_then(|value| scalar_value(value, text)) else {
            continue;
        };
        if api_version.trim().is_empty() {
            continue;
        }
        let Some(kind) = mapping_field_node(mapping, text, "kind").and_then(|value| scalar_value(value, text)) else {
            continue;
        };
        documents.push((mapping, kind));
    }
    documents
}

fn pod_spec_for<'a>(root_mapping: Node<'a>, kind: &str, text: &str) -> Option<Node<'a>> {
    match kind {
        "Pod" => mapping_child_mapping(root_mapping, text, "spec"),
        "CronJob" => {
            let spec = mapping_child_mapping(root_mapping, text, "spec")?;
            let job_template = mapping_child_mapping(spec, text, "jobTemplate")?;
            let job_spec = mapping_child_mapping(job_template, text, "spec")?;
            let template = mapping_child_mapping(job_spec, text, "template")?;
            mapping_child_mapping(template, text, "spec")
        }
        "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "ReplicationController" | "Job" => {
            let spec = mapping_child_mapping(root_mapping, text, "spec")?;
            let template = mapping_child_mapping(spec, text, "template")?;
            mapping_child_mapping(template, text, "spec")
        }
        _ => None,
    }
}

fn container_lists_for_pod<'a>(pod_spec: Node<'a>, text: &str) -> Vec<Vec<Node<'a>>> {
    let mut lists = Vec::new();
    for field in ["containers", "initContainers", "ephemeralContainers"] {
        let Some(sequence) = mapping_field_node(pod_spec, text, field).and_then(|value| sequence_node(value)) else {
            continue;
        };
        let Some(items) = sequence_mapping_items(sequence, text) else {
            continue;
        };
        if !items.is_empty() {
            lists.push(items);
        }
    }
    lists
}

fn containers_for_pod<'a>(pod_spec: Node<'a>, text: &str) -> Vec<Node<'a>> {
    container_lists_for_pod(pod_spec, text).into_iter().flatten().collect()
}

fn render_scalar(kind: &str, value: &str) -> String {
    match kind {
        "single_quote_scalar" => format!("'{value}'"),
        "double_quote_scalar" => format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")),
        _ => value.to_owned(),
    }
}

fn valid_flow_mapping(flow: &str) -> bool {
    let source = format!("value: {flow}\n");
    let mut parser = tree_sitter::Parser::new();
    let language: tree_sitter::Language = tree_sitter_yaml::LANGUAGE.into();
    if parser.set_language(&language).is_err() {
        return false;
    }
    parser.parse(&source, None).is_some_and(|tree| !tree.root_node().has_error())
}
