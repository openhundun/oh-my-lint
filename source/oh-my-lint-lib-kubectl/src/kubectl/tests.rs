use super::quantity::{QuantityOutcome, normalize_cpu, normalize_memory};
use super::rules;
use super::{analyze, fix, format, rule_families};
use oh_my_lint_lib_core::error::Error;
use oh_my_lint_lib_core::model::Severity;
use std::path::Path;
const PATH: &str = "manifest.yaml";
fn codes(text: &str) -> Vec<String> {
    analyze(Path::new(PATH), text)
        .expect("analyze")
        .findings
        .into_iter()
        .filter_map(|located| located.finding.code)
        .collect()
}
fn count_code(text: &str, code: &str) -> usize {
    codes(text).iter().filter(|candidate| candidate.as_str() == code).count()
}
#[test]
fn formats_reference_style_flow_and_kyaml_order() {
    let source = "apiVersion: v1\nkind: Service\nmetadata:\n  annotations:\n    owner: x\n  labels:\n    app: cache\n  name: cache\n  namespace: infra\nspec:\n  ports:\n    - port: 8000\n      targetPort: 8000\n      protocol: TCP\n  selector:\n    app: cache\n  type: LoadBalancer\n";
    let expected = "apiVersion: v1\nkind: Service\nmetadata:\n  name: cache\n  namespace: infra\n  labels:\n    app: cache\n  annotations:\n    owner: x\nspec:\n  type: LoadBalancer\n  selector:\n    app: cache\n  ports:\n    - { port: 8000 }\n";
    let analysis = analyze(Path::new(PATH), source).expect("analyze");
    assert!(analysis.findings.iter().all(|finding| finding.finding.severity == Severity::Warning));
    assert!(analysis.findings.iter().all(|finding| finding.fixable));
    assert!(codes(source).iter().any(|code| code == rules::CODE_FLOW_FIELDS));
    assert!(codes(source).iter().any(|code| code == rules::CODE_FIELD_ORDER));
    assert!(codes(source).iter().any(|code| code == rules::CODE_SERVICE_TARGET_PORT));
    assert!(codes(source).iter().any(|code| code == rules::CODE_PORT_PROTOCOL));
    let fixed = fix(Path::new(PATH), source).expect("fix");
    assert_eq!(fixed.text, expected);
    assert!(fixed.remaining.is_empty());
    assert!(fixed.applied_codes.iter().any(|code| code == rules::CODE_FIELD_ORDER));
    assert!(fixed.applied_codes.iter().any(|code| code == rules::CODE_SERVICE_TARGET_PORT));
    assert!(fixed.applied_codes.iter().any(|code| code == rules::CODE_PORT_PROTOCOL));
    assert_eq!(format(Path::new(PATH), source).expect("format"), expected);
    let idempotent = fix(Path::new(PATH), expected).expect("fix idempotent");
    assert_eq!(idempotent.text, expected);
    assert!(idempotent.applied.is_empty());
    assert!(idempotent.remaining.is_empty());
}
#[test]
fn protocol_and_target_port_are_all_or_none_per_array() {
    let source = "apiVersion: v1\nkind: Service\nspec:\n  ports:\n    - port: 80\n    - port: 443\n      targetPort: 8443\n      protocol: UDP\n";
    let expected = "apiVersion: v1\nkind: Service\nspec:\n  ports:\n    - { protocol: TCP, port: 80, targetPort: 80 }\n    - { protocol: UDP, port: 443, targetPort: 8443 }\n";
    assert_eq!(format(Path::new(PATH), source).expect("format"), expected);
    let already_explicit = "apiVersion: v1\nkind: Service\nspec:\n  ports:\n    - { protocol: TCP, port: 80 }\n";
    assert_eq!(
        format(Path::new(PATH), already_explicit).expect("format"),
        "apiVersion: v1\nkind: Service\nspec:\n  ports:\n    - { port: 80 }\n"
    );
    let container_ports = "apiVersion: v1\nkind: Pod\nspec:\n  containers:\n    - name: app\n      ports:\n        - containerPort: 80\n          protocol: TCP\n";
    let expected = "apiVersion: v1\nkind: Pod\nspec:\n  containers:\n    - name: app\n      ports:\n        - { containerPort: 80 }\n";
    assert_eq!(format(Path::new(PATH), container_ports).expect("format"), expected);
}
#[test]
fn normalizes_cpu_and_memory_and_reports_unrepresentable_values() {
    let source = "apiVersion: apps/v1\nkind: Deployment\nspec:\n  template:\n    spec:\n      containers:\n        - name: a\n          resources:\n            limits:\n              cpu: 0.5\n              memory: 1Gi\n            requests:\n              cpu: 1\n              memory: 1.5Mi\n        - name: b\n          resources:\n            limits:\n              cpu: 0.0005\n              memory: 512Ki\n            requests:\n              cpu: 100m\n              memory: 1G\n";
    let fixed = fix(Path::new(PATH), source).expect("fix");
    let text = fixed.text.as_ref();
    assert!(text.contains("limits: { cpu: 500m, memory: 1024Mi }"), "{text}");
    assert!(text.contains("requests: { cpu: 1000m, memory: 1.5Mi }"), "{text}");
    assert!(text.contains("limits: { cpu: 0.0005, memory: 512Ki }"), "{text}");
    assert!(text.contains("requests: { cpu: 100m, memory: 1G }"), "{text}");
    assert_eq!(fixed.remaining.len(), 4, "{fixed:?}");
    assert!(fixed.remaining.iter().all(|finding| !finding.fixable));
    assert_eq!(
        fixed.remaining.iter().filter(|finding| finding.finding.code.as_deref() == Some(rules::CODE_RESOURCE_QUANTITY)).count(),
        4
    );
    let analysis = analyze(Path::new(PATH), source).expect("analyze");
    let quantity_findings: Vec<_> = analysis
        .findings
        .iter()
        .filter(|finding| finding.finding.code.as_deref() == Some(rules::CODE_RESOURCE_QUANTITY))
        .collect();
    assert_eq!(quantity_findings.len(), 7);
    assert_eq!(quantity_findings.iter().filter(|finding| finding.fixable).count(), 3);
}
#[test]
fn normalizes_image_references_tags_and_pull_policies() {
    let source = "apiVersion: apps/v1\nkind: Deployment\nspec:\n  template:\n    spec:\n      containers:\n        - name: app\n          image: nginx\n        - name: sidecar\n          image: docker.io/library/sidecar:latest\n          imagePullPolicy: Always\n        - name: pinned\n          image: ghcr.io/org/tool:v1\n";
    let fixed = fix(Path::new(PATH), source).expect("fix");
    let text = fixed.text.as_ref();
    assert!(text.contains("image: nginx:latest"), "{text}");
    assert!(text.contains("imagePullPolicy: Always"), "{text}");
    assert!(text.contains("image: ghcr.io/org/tool:v1\n          imagePullPolicy: IfNotPresent"), "{text}");
    assert_eq!(fixed.remaining.len(), 1, "{fixed:?}");
    assert_eq!(fixed.remaining[0].finding.code.as_deref(), Some(rules::CODE_IMAGE_REFERENCE));
    assert!(fixed.applied_codes.iter().any(|code| code == rules::CODE_IMAGE_TAG));
    assert!(fixed.applied_codes.iter().any(|code| code == rules::CODE_IMAGE_PULL_POLICY));
    let override_source = "apiVersion: v1\nkind: Pod\nspec:\n  containers:\n    - name: app\n      image: docker.io/library/app:1.0\n      imagePullPolicy: Never\n    - name: helper\n      image: docker.io/library/helper:1.0\n";
    let override_fixed = format(Path::new(PATH), override_source).expect("format override");
    assert!(override_fixed.contains("imagePullPolicy: Never"), "{override_fixed}");
    assert!(override_fixed.contains("image: docker.io/library/helper:1.0\n      imagePullPolicy: IfNotPresent"), "{override_fixed}");
    let clean = "apiVersion: v1\nkind: Pod\nspec:\n  containers:\n    - name: only\n      image: docker.io/library/busybox:1.36\n      imagePullPolicy: IfNotPresent\n    - name: digest\n      image: ghcr.io/org/app@sha256:abcdef\n";
    let fixed = fix(Path::new(PATH), clean).expect("fix clean");
    assert!(!fixed.text.contains("imagePullPolicy"), "{}", fixed.text);
    assert!(fixed.text.contains("image: ghcr.io/org/app@sha256:abcdef"), "{}", fixed.text);
    assert!(fixed.remaining.is_empty());
    let missing_prefix = "apiVersion: v1\nkind: Pod\nspec:\n  containers:\n    - name: app\n      image: docker.io/nginx:1.25\n";
    assert_eq!(count_code(missing_prefix, rules::CODE_IMAGE_REFERENCE), 1);
    let missing_tag = "apiVersion: v1\nkind: Pod\nspec:\n  containers:\n    - name: app\n      image: docker.io/library/nginx\n";
    let fixed = fix(Path::new(PATH), missing_tag).expect("fix tag");
    assert!(fixed.text.contains("image: docker.io/library/nginx:latest"), "{}", fixed.text);
    assert!(fixed.remaining.is_empty());
}
#[test]
fn parses_exact_quantities_and_orders_unknown_keys_lexicographically() {
    assert_eq!(normalize_cpu("1.5").expect("cpu"), QuantityOutcome::Canonical("1500m".to_owned()));
    assert_eq!(normalize_cpu("0").expect("cpu"), QuantityOutcome::Canonical("0m".to_owned()));
    assert_eq!(normalize_cpu("0.0005").expect("cpu"), QuantityOutcome::NotIntegerMilli);
    assert_eq!(normalize_memory("1.5Gi").expect("memory"), QuantityOutcome::Canonical("1536Mi".to_owned()));
    assert_eq!(normalize_memory("1.5Mi").expect("memory"), QuantityOutcome::NotIntegerMi);
    assert_eq!(normalize_memory("512Ki").expect("memory"), QuantityOutcome::BelowOneMi);
    assert_eq!(normalize_memory("1G").expect("memory"), QuantityOutcome::NotIntegerMi);
    let source = "apiVersion: v1\nkind: Pod\nmetadata:\n  zeta: x\n  alpha: y\n  name: app\nspec:\n  containers:\n    - name: app\n      image: docker.io/library/app:1.0\n";
    let expected = "apiVersion: v1\nkind: Pod\nmetadata:\n  name: app\n  alpha: y\n  zeta: x\nspec:\n  containers:\n    - name: app\n      image: docker.io/library/app:1.0\n";
    assert_eq!(format(Path::new(PATH), source).expect("format"), expected);
}
#[test]
fn skips_unsupported_or_commented_mappings_and_non_kubernetes_yaml() {
    let commented = "apiVersion: v1\nkind: Service\nspec:\n  ports:\n    - port: 80\n      # keep\n      targetPort: 8080\n";
    assert_eq!(format(Path::new(PATH), commented).expect("format"), commented);
    let non_k8s = "key:\n  ports:\n    - port: 80\n      targetPort: 8080\n";
    assert!(analyze(Path::new(PATH), non_k8s).expect("analyze").findings.is_empty());
    assert_eq!(format(Path::new(PATH), non_k8s).expect("format"), non_k8s);
    let error = analyze(Path::new(PATH), "kind: [\n").expect_err("parse error");
    assert!(matches!(error, Error::Unsupported(_)), "{error:?}");
}
#[test]
fn publishes_families_and_rule_docs() {
    let families = rule_families();
    assert_eq!(
        families.iter().map(|family| family.id).collect::<Vec<_>>(),
        vec![rules::FLOW_FAMILY, rules::ORDER_FAMILY, rules::RESOURCE_FAMILY, rules::DEFAULT_FAMILY, rules::IMAGE_FAMILY]
    );
    let all_codes: Vec<&str> = families.iter().flat_map(|family| family.codes.iter().map(|doc| doc.code)).collect();
    for code in [
        rules::CODE_FLOW_FIELDS,
        rules::CODE_FIELD_ORDER,
        rules::CODE_RESOURCE_QUANTITY,
        rules::CODE_PORT_PROTOCOL,
        rules::CODE_SERVICE_TARGET_PORT,
        rules::CODE_IMAGE_REFERENCE,
        rules::CODE_IMAGE_TAG,
        rules::CODE_IMAGE_PULL_POLICY,
    ] {
        assert!(all_codes.contains(&code), "{code}");
    }
    assert_eq!(
        families[1].codes[0].after,
        "metadata:\n  name: app\n  namespace: infra\n  labels:\n    app: x\n  annotations:\n    owner: x"
    );
}
