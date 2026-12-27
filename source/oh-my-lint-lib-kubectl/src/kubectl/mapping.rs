//! Kubernetes YAML 节点遍历、mapping 编辑和 kyaml 字段顺序;

use oh_my_lint_lib_core::model::TextEdit;
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

/// kyaml `fieldSortOrder` 的字段优先级表; 顺序来自 `sigs.k8s.io/kustomize/kyaml/yaml/order.go`;
pub(crate) const KYAML_FIELD_ORDER: &[&str] = &[
    "name",
    "generateName",
    "namespace",
    "clusterName",
    "apiVersion",
    "kind",
    "metadata",
    "type",
    "labels",
    "annotations",
    "spec",
    "status",
    "stringData",
    "data",
    "binaryData",
    "parallelism",
    "completions",
    "activeDeadlineSeconds",
    "backoffLimit",
    "replicas",
    "selector",
    "manualSelector",
    "template",
    "ttlSecondsAfterFinished",
    "volumeClaimTemplates",
    "service",
    "serviceName",
    "podManagementPolicy",
    "updateStrategy",
    "strategy",
    "minReadySeconds",
    "revision",
    "revisionHistoryLimit",
    "paused",
    "progressDeadlineSeconds",
    "restartPolicy",
    "terminationGracePeriodSeconds",
    "activeDeadlineSeconds",
    "dnsPolicy",
    "serviceAccountName",
    "serviceAccount",
    "automountServiceAccountToken",
    "nodeName",
    "hostNetwork",
    "hostPID",
    "hostIPC",
    "shareProcessNamespace",
    "hostname",
    "subdomain",
    "schedulerName",
    "priorityClassName",
    "priority",
    "runtimeClassName",
    "enableServiceLinks",
    "nodeSelector",
    "hostAliases",
    "initContainers",
    "containers",
    "volumes",
    "securityContext",
    "imagePullSecrets",
    "affinity",
    "tolerations",
    "dnsConfig",
    "readinessGates",
    "image",
    "command",
    "args",
    "workingDir",
    "ports",
    "envFrom",
    "env",
    "resources",
    "volumeMounts",
    "volumeDevices",
    "livenessProbe",
    "readinessProbe",
    "lifecycle",
    "terminationMessagePath",
    "terminationMessagePolicy",
    "imagePullPolicy",
    "securityContext",
    "stdin",
    "stdinOnce",
    "tty",
    "clusterIP",
    "externalIPs",
    "loadBalancerIP",
    "loadBalancerSourceRanges",
    "externalName",
    "externalTrafficPolicy",
    "sessionAffinity",
    "protocol",
    "port",
    "targetPort",
    "hostPort",
    "containerPort",
    "hostIP",
    "readOnly",
    "mountPath",
    "subPath",
    "subPathExpr",
    "mountPropagation",
    "value",
    "valueFrom",
    "fieldRef",
    "resourceFieldRef",
    "configMapKeyRef",
    "secretKeyRef",
    "prefix",
    "configMapRef",
    "secretRef",
];

pub(crate) fn field_rank(key: &str) -> Option<usize> {
    let mut rank = None;
    for (index, name) in KYAML_FIELD_ORDER.iter().enumerate() {
        if *name == key {
            rank = Some(index);
        }
    }
    rank
}

/// 一条 mapping pair; `pair_text` 保留原键值和嵌套值的原始文本.
#[derive(Clone, Debug)]
pub(crate) struct MappingEntry {
    pub key: String,
    pub key_raw: String,
    pub pair_text: String,
    pub value_raw: String,
    pub scalar_value: Option<String>,
    pub value_kind: String,
    pub key_span: Span,
    pub value_span: Span,
}

/// 可重建的 mapping 视图; flow mapping 以整个节点为编辑范围, block mapping 以第一个 pair 到最后一个 pair 内容为编辑范围.
#[derive(Debug)]
pub(crate) struct MappingData {
    pub flow: bool,
    pub replace_span: Span,
    pub indent: String,
    pub entries: Vec<MappingEntry>,
}

impl MappingData {
    pub(crate) fn get(&self, key: &str) -> Option<&MappingEntry> {
        self.entries.iter().find(|entry| entry.key == key)
    }
}

pub(crate) fn new_simple_entry(key: &str, value: &str) -> MappingEntry {
    MappingEntry {
        key: key.to_owned(),
        key_raw: key.to_owned(),
        pair_text: format!("{key}: {value}"),
        value_raw: value.to_owned(),
        scalar_value: Some(value.to_owned()),
        value_kind: "plain_scalar".to_owned(),
        key_span: Span::new(0, 0),
        value_span: Span::new(0, 0),
    }
}

pub(crate) fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub(crate) fn unwrap_node<'a>(mut node: Node<'a>) -> Option<Node<'a>> {
    loop {
        match node.kind() {
            "block_node" | "flow_node" => {
                let children = named_children(node);
                if children.len() != 1 {
                    return None;
                }
                node = children[0];
            }
            _ => return Some(node),
        }
    }
}

pub(crate) fn named_content(node: Node<'_>) -> Option<Node<'_>> {
    let mut content = None;
    for child in named_children(node) {
        if matches!(
            child.kind(),
            "block_node"
                | "flow_node"
                | "block_mapping"
                | "flow_mapping"
                | "block_sequence"
                | "flow_sequence"
                | "plain_scalar"
                | "single_quote_scalar"
                | "double_quote_scalar"
                | "block_scalar"
                | "alias"
        ) {
            if content.is_some() {
                return None;
            }
            content = Some(child);
        }
    }
    content
}

pub(crate) fn mapping_node(node: Node<'_>) -> Option<Node<'_>> {
    let node = unwrap_node(node)?;
    if matches!(node.kind(), "block_mapping" | "flow_mapping") { Some(node) } else { None }
}

pub(crate) fn sequence_node(node: Node<'_>) -> Option<Node<'_>> {
    let node = unwrap_node(node)?;
    if matches!(node.kind(), "block_sequence" | "flow_sequence") { Some(node) } else { None }
}

pub(crate) fn scalar_node(node: Node<'_>) -> Option<Node<'_>> {
    let node = unwrap_node(node)?;
    if matches!(node.kind(), "plain_scalar" | "single_quote_scalar" | "double_quote_scalar") {
        Some(node)
    } else {
        None
    }
}

pub(crate) fn scalar_raw<'a>(node: Node<'_>, text: &'a str) -> Option<&'a str> {
    let content = scalar_node(node)?;
    text.get(content.byte_range()).map(str::trim)
}

pub(crate) fn unquote(raw: &str) -> &str {
    if raw.len() >= 2 && ((raw.starts_with('"') && raw.ends_with('"')) || (raw.starts_with('\'') && raw.ends_with('\''))) {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}

pub(crate) fn scalar_value(node: Node<'_>, text: &str) -> Option<String> {
    scalar_raw(node, text).map(|raw| unquote(raw).to_owned())
}

pub(crate) fn scalar_kind(node: Node<'_>) -> Option<&'static str> {
    match unwrap_node(node)?.kind() {
        "plain_scalar" => Some("plain_scalar"),
        "single_quote_scalar" => Some("single_quote_scalar"),
        "double_quote_scalar" => Some("double_quote_scalar"),
        _ => None,
    }
}

pub(crate) fn mapping_pair_node<'a>(mapping: Node<'a>, text: &str, key: &str) -> Option<(Node<'a>, Node<'a>)> {
    for child in named_children(mapping) {
        if matches!(child.kind(), "block_mapping_pair" | "flow_pair") {
            let Some(key_node) = child.child_by_field_name("key") else {
                continue;
            };
            let Some(value_node) = child.child_by_field_name("value") else {
                continue;
            };
            if scalar_value(key_node, text).as_deref() == Some(key) {
                return Some((child, value_node));
            }
        }
    }
    None
}

pub(crate) fn mapping_field_node<'a>(mapping: Node<'a>, text: &str, key: &str) -> Option<Node<'a>> {
    mapping_pair_node(mapping, text, key).map(|(_, value)| value)
}

pub(crate) fn pair_colon(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|child| child.kind() == ":")
}

pub(crate) fn mapping_child_mapping<'a>(mapping: Node<'a>, text: &str, key: &str) -> Option<Node<'a>> {
    mapping_node(mapping_field_node(mapping, text, key)?)
}

pub(crate) fn sequence_mapping_items<'a>(sequence: Node<'a>, _text: &str) -> Option<Vec<Node<'a>>> {
    let mut items = Vec::new();
    match sequence.kind() {
        "block_sequence" => {
            for item in named_children(sequence) {
                if item.kind() != "block_sequence_item" {
                    continue;
                }
                let content = named_content(item)?;
                if let Some(mapping) = mapping_node(content) {
                    items.push(mapping);
                }
            }
        }
        "flow_sequence" => {
            for item in named_children(sequence) {
                if let Some(mapping) = mapping_node(item) {
                    items.push(mapping);
                }
            }
        }
        _ => return None,
    }
    Some(items)
}

pub(crate) fn contains_unsupported(node: Node<'_>) -> bool {
    if matches!(node.kind(), "comment" | "alias" | "anchor" | "tag" | "block_scalar") {
        return true;
    }
    named_children(node).into_iter().any(contains_unsupported)
}

fn trim_trailing_linebreaks(text: &str, start: usize, end: usize) -> usize {
    let mut end = end.min(text.len());
    while end > start && matches!(text.as_bytes()[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    end
}

fn line_prefix(text: &str, offset: usize) -> &str {
    let line_start = text[..offset].rfind('\n').map_or(0, |index| index + 1);
    &text[line_start..offset]
}

fn block_indent(text: &str, offset: usize) -> Option<String> {
    let prefix = line_prefix(text, offset);
    if prefix.chars().all(|character| character == ' ' || character == '\t') {
        return Some(prefix.to_owned());
    }
    if prefix.contains('-') {
        return Some(prefix.chars().map(|character| if character == '\t' { '\t' } else { ' ' }).collect());
    }
    None
}

/// 读取 mapping 条目; 含注释, 锚点, block scalar, 内部空行或多行 flow 的 mapping 不返回可编辑视图.
pub(crate) fn mapping_data(node: Node<'_>, text: &str) -> Option<MappingData> {
    let flow = match node.kind() {
        "block_mapping" => false,
        "flow_mapping" => true,
        _ => return None,
    };
    if contains_unsupported(node) {
        return None;
    }
    let mut pairs = Vec::new();
    for child in named_children(node) {
        if matches!(child.kind(), "block_mapping_pair" | "flow_pair") {
            pairs.push(child);
        } else {
            return None;
        }
    }
    let first = *pairs.first()?;
    let last = *pairs.last()?;
    let content_start = first.start_byte();
    let content_end = trim_trailing_linebreaks(text, content_start, last.end_byte());
    if content_end <= content_start {
        return None;
    }
    if flow && text.get(content_start..content_end)?.contains('\n') {
        return None;
    }
    let indent = if flow { String::new() } else { block_indent(text, content_start)? };
    let mut entries = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let key_node = pair.child_by_field_name("key")?;
        let value_node = pair.child_by_field_name("value")?;
        let key_content = scalar_node(key_node)?;
        let key_raw = text.get(key_content.byte_range())?.trim().to_owned();
        let key = unquote(&key_raw).to_owned();
        let pair_text = text.get(pair.byte_range())?.trim_end_matches(['\r', '\n']).to_owned();
        let value_content = unwrap_node(value_node)?;
        let scalar_value = scalar_value(value_node, text);
        let value_raw = text.get(value_content.byte_range())?.trim().to_owned();
        entries.push(MappingEntry {
            key,
            key_raw,
            pair_text,
            value_raw,
            scalar_value,
            value_kind: value_content.kind().to_owned(),
            key_span: Span::new(key_node.start_byte(), key_node.end_byte()),
            value_span: Span::new(value_node.start_byte(), value_node.end_byte()),
        });
    }
    if !flow {
        for pair in entries.windows(2) {
            let previous_end = trim_trailing_linebreaks(text, pair[0].value_span.start, pair[0].value_span.end);
            let next_start = pair[1].key_span.start;
            let gap = text.get(previous_end..next_start)?;
            if gap.bytes().filter(|byte| *byte == b'\n').count() > 1 {
                return None;
            }
        }
    }
    let replace_span = if flow {
        Span::new(node.start_byte(), node.end_byte())
    } else {
        Span::new(content_start, content_end)
    };
    Some(MappingData { flow, replace_span, indent, entries })
}

pub(crate) fn render_mapping(data: &MappingData, entries: &[MappingEntry]) -> TextEdit {
    let replacement = if data.flow {
        format!("{{ {} }}", entries.iter().map(|entry| entry.pair_text.trim()).collect::<Vec<_>>().join(", "))
    } else {
        let mut output = String::new();
        for (index, entry) in entries.iter().enumerate() {
            if index > 0 {
                output.push('\n');
                output.push_str(&data.indent);
            }
            output.push_str(&entry.pair_text);
        }
        output
    };
    TextEdit { span: data.replace_span, replacement }
}

pub(crate) fn sorted_entries(entries: &[MappingEntry]) -> Vec<MappingEntry> {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|left, right| match (field_rank(&left.key), field_rank(&right.key)) {
        (Some(left_rank), Some(right_rank)) => left_rank.cmp(&right_rank),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left.key.cmp(&right.key),
    });
    sorted
}

pub(crate) fn entries_sorted(entries: &[MappingEntry]) -> bool {
    entries.windows(2).all(|pair| {
        let left = field_rank(&pair[0].key);
        let right = field_rank(&pair[1].key);
        match (left, right) {
            (Some(left_rank), Some(right_rank)) => left_rank <= right_rank,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => pair[0].key <= pair[1].key,
        }
    })
}
