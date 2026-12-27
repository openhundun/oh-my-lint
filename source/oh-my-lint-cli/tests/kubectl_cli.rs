use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
fn run(args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oh-my-lint"))
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start oh-my-lint");
    if let Some(input) = stdin {
        child.stdin.take().expect("piped stdin").write_all(input).expect("write stdin");
    }
    child.wait_with_output().expect("wait for oh-my-lint")
}
struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("oh-my-lint-kubectl-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&path).expect("create temp dir");
        Self(path)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("write fixture");
        path
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
const SERVICE_BLOCK: &str = "---\napiVersion: v1\nkind: Service\nmetadata:\n  name: casdoor\nspec:\n  ports:\n    - port: 8000\n      targetPort: 8000\n  selector:\n    app: casdoor\n";
const SERVICE_FLOW: &str = "---\napiVersion: v1\nkind: Service\nmetadata:\n  name: casdoor\nspec:\n  selector:\n    app: casdoor\n  ports:\n    - { port: 8000 }\n";
const WORKLOAD_BLOCK: &str = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: casdoor\nspec:\n  template:\n    spec:\n      volumes:\n        - name: config\n          configMap:\n            name: clash\n      containers:\n        - name: casdoor\n          ports:\n            - containerPort: 8000\n          env:\n            - name: TZ\n              value: Asia/Shanghai\n          resources:\n            limits:\n              cpu: 100m\n              memory: 512Mi\n          volumeMounts:\n            - mountPath: /root/.config/mihomo/config.yaml\n              name: config\n              subPath: config.yaml\n";
const WORKLOAD_FLOW: &str = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: casdoor\nspec:\n  template:\n    spec:\n      containers:\n        - name: casdoor\n          ports:\n            - { containerPort: 8000 }\n          env:\n            - { name: TZ, value: Asia/Shanghai }\n          resources:\n            limits: { cpu: 100m, memory: 512Mi }\n          volumeMounts:\n            - { name: config, mountPath: /root/.config/mihomo/config.yaml, subPath: config.yaml }\n      volumes:\n        - name: config\n          configMap:\n            name: clash\n";
#[test]
fn check_reports_kubectl_flow_findings() {
    let source = format!("{SERVICE_BLOCK}---\n{WORKLOAD_BLOCK}");
    let output = run(&["check", "--stdin", "--lang", "kubectl", "--json"], Some(source.as_bytes()));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
    assert_eq!(body["summary"], serde_json::json!({"files": 1, "blocks": 1, "findings": 9}), "{body}");
    let findings = body["findings"].as_array().expect("findings");
    let codes: Vec<&str> = findings.iter().map(|finding| finding["code"].as_str().expect("code")).collect();
    assert!(codes.contains(&"kubectl-flow-fields"), "{body}");
    assert!(codes.contains(&"kubectl-field-order"), "{body}");
    assert!(codes.contains(&"kubectl-service-target-port"), "{body}");
    assert!(findings.iter().all(|finding| finding["severity"] == "warning"), "{body}");
    assert!(findings.iter().all(|finding| finding["fixable"] == true), "{body}");
}
#[test]
fn stdin_filename_infers_yaml_and_yml() {
    for name in ["app.yaml", "app.yml"] {
        let output = run(&["check", "--stdin", "--stdin-filename", name, "--json"], Some(SERVICE_BLOCK.as_bytes()));
        assert_eq!(output.status.code(), Some(1), "{name}: {output:?}");
        let body: serde_json::Value = serde_json::from_slice(&output.stdout).expect("check JSON");
        assert_eq!(body["summary"]["findings"], 3, "{body}");
    }
    let comments = run(&["check", "--comments", "--stdin", "--stdin-filename", "app.yaml", "--json"], Some(b"# short\n"));
    assert_eq!(comments.status.code(), Some(0), "{comments:?}");
}
#[test]
fn fix_stdin_applies_flow_edits_and_reports_codes() {
    let source = format!("{SERVICE_BLOCK}---\n{WORKLOAD_BLOCK}");
    let output = run(&["fix", "--stdin", "--stdin-filename", "manifest.yaml"], Some(source.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, format!("{SERVICE_FLOW}---\n{WORKLOAD_FLOW}").as_bytes());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("applied_codes=[\"kubectl-field-order\", \"kubectl-flow-fields\", \"kubectl-service-target-port\"]"),
        "{stderr}"
    );
    let json = run(&["fix", "--stdin", "--lang", "kubectl", "--json"], Some(source.as_bytes()));
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    let body: serde_json::Value = serde_json::from_slice(&json.stdout).expect("fix JSON");
    assert_eq!(body[0]["applied"], serde_json::json!(["kubectl-defaults", "kubectl-flow", "kubectl-order"]), "{body}");
    assert_eq!(
        body[0]["applied_codes"],
        serde_json::json!(["kubectl-field-order", "kubectl-flow-fields", "kubectl-service-target-port"]),
        "{body}"
    );
    assert_eq!(body[0]["remaining"], serde_json::json!([]), "{body}");
}
#[test]
fn fix_file_writes_edits_and_rejects_range() {
    let dir = TempDir::new();
    let path = dir.write("manifest.yaml", SERVICE_BLOCK);
    let preview = run(&["fix", "--file", path.to_str().expect("path")], None);
    assert_eq!(preview.status.code(), Some(1), "{preview:?}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), SERVICE_BLOCK);
    let written = run(&["fix", "--file", path.to_str().expect("path"), "--write"], None);
    assert_eq!(written.status.code(), Some(0), "{written:?}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), SERVICE_FLOW);
    let range = run(&["fix", "--file", path.to_str().expect("path"), "--range", "1:1-2:1"], None);
    assert_eq!(range.status.code(), Some(2), "{range:?}");
    assert!(String::from_utf8_lossy(&range.stderr).contains("--range is not supported for kubectl files"), "{range:?}");
}
#[test]
fn fmt_stdin_formats_kubectl_and_leaves_non_kubernetes_yaml_unchanged() {
    let output = run(&["fmt", "--stdin", "--lang", "kubectl"], Some(SERVICE_BLOCK.as_bytes()));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, SERVICE_FLOW.as_bytes());
    let ordinary = b"key:\n  - name: value\n    count: 1\n";
    let unchanged = run(&["fmt", "--stdin", "--stdin-filename", "config.yaml"], Some(ordinary));
    assert_eq!(unchanged.status.code(), Some(0), "{unchanged:?}");
    assert_eq!(unchanged.stdout, ordinary);
    let clean = run(&["fmt", "--stdin", "--lang", "kubectl"], Some(SERVICE_FLOW.as_bytes()));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(clean.stdout, SERVICE_FLOW.as_bytes());
}
#[test]
fn check_and_fix_report_quantity_and_image_rules() {
    let source = b"apiVersion: apps/v1\nkind: Deployment\nspec:\n  template:\n    spec:\n      containers:\n        - name: app\n          image: nginx\n          resources:\n            limits:\n              cpu: 0.5\n              memory: 512Ki\n";
    let check = run(&["check", "--stdin", "--lang", "kubectl", "--json"], Some(source));
    assert_eq!(check.status.code(), Some(1), "{check:?}");
    let body: serde_json::Value = serde_json::from_slice(&check.stdout).expect("check JSON");
    let findings = body["findings"].as_array().expect("findings");
    let codes: Vec<&str> = findings.iter().map(|finding| finding["code"].as_str().expect("code")).collect();
    assert!(codes.contains(&"kubectl-resource-quantity"), "{body}");
    assert!(codes.contains(&"kubectl-image-reference"), "{body}");
    assert!(codes.contains(&"kubectl-image-tag"), "{body}");
    assert!(findings.iter().any(|finding| finding["code"] == "kubectl-resource-quantity" && finding["fixable"] == false), "{body}");
    let prefix = findings.iter().find(|finding| finding["code"] == "kubectl-image-reference").expect("prefix finding");
    assert_eq!(prefix["fixable"], false, "{body}");
    let fixed = run(&["fix", "--stdin", "--lang", "kubectl"], Some(source));
    assert_eq!(fixed.status.code(), Some(1), "{fixed:?}");
    let text = String::from_utf8(fixed.stdout).expect("stdout");
    assert!(text.contains("image: nginx:latest"), "{text}");
    assert!(text.contains("limits: { cpu: 500m, memory: 512Ki }"), "{text}");
    let stderr = String::from_utf8_lossy(&fixed.stderr);
    assert!(stderr.contains("kubectl-image-reference"), "{stderr}");
    assert!(stderr.contains("kubectl-resource-quantity"), "{stderr}");
    assert!(stderr.contains("applied_codes="), "{stderr}");
}
#[test]
fn rules_and_explain_expose_kubectl_family() {
    let rules = run(&["rules", "--json"], None);
    assert_eq!(rules.status.code(), Some(0), "{rules:?}");
    let body: serde_json::Value = serde_json::from_slice(&rules.stdout).expect("rules JSON");
    let ids: Vec<&str> = body.as_array().expect("array").iter().map(|item| item["id"].as_str().expect("id")).collect();
    assert!(ids.contains(&"kubectl-flow"), "{ids:?}");
    assert!(ids.contains(&"kubectl-order"), "{ids:?}");
    assert!(ids.contains(&"kubectl-resources"), "{ids:?}");
    assert!(ids.contains(&"kubectl-defaults"), "{ids:?}");
    assert!(ids.contains(&"kubectl-images"), "{ids:?}");
    let family = run(&["explain", "kubectl-flow"], None);
    assert_eq!(family.status.code(), Some(0), "{family:?}");
    assert!(String::from_utf8_lossy(&family.stdout).contains("Kubernetes field flow-mapping rules"));
    let code = run(&["explain", "kubectl-flow-fields"], None);
    assert_eq!(code.status.code(), Some(0), "{code:?}");
    assert!(String::from_utf8_lossy(&code.stdout).contains("Use flow mappings for selected Kubernetes fields"));
}
#[test]
fn rejects_dialect_and_reports_yaml_parse_errors() {
    let dir = TempDir::new();
    let path = dir.write("manifest.yaml", SERVICE_BLOCK);
    let dialect = run(&["check", "--dialect", "postgres", path.to_str().expect("path")], None);
    assert_eq!(dialect.status.code(), Some(2), "{dialect:?}");
    assert!(String::from_utf8_lossy(&dialect.stderr).contains("--dialect is not supported for kubectl inputs"), "{dialect:?}");
    let broken = run(&["check", "--stdin", "--lang", "kubectl"], Some(b"kind: [\n"));
    assert_eq!(broken.status.code(), Some(2), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stderr).contains("could not parse Kubernetes YAML"), "{broken:?}");
}
