//! Java 规则族、规则说明与语法结构检查;

use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;
use tree_sitter::Node;

pub(crate) const IMPORTS_FAMILY: &str = "java-imports";
pub(crate) const STYLE_FAMILY: &str = "java-style";
pub(crate) const TEST_LAYOUT_FAMILY: &str = "java-test-layout";

pub(crate) const CODE_IMPORT_QUALIFIED: &str = "java-imports-qualified";
pub(crate) const CODE_LOMBOK_ORDER: &str = "java-lombok-annotation-order";
pub(crate) const CODE_VAR_KEYWORD: &str = "java-var-keyword";
pub(crate) const CODE_TEST_LAYOUT: &str = "java-test-source-layout";

/// `rules` 与 `explain` 共享的规则说明;
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static IMPORT_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_IMPORT_QUALIFIED,
    description: "Require explicit imports instead of wildcard imports",
    applies_to: "Java source files",
    when: "An import declaration imports a package or type with a wildcard `*`.",
    layout: "Import each referenced type explicitly by its qualified class name; replace wildcard imports with the single classes actually used.",
    rationale: "Wildcard imports hide dependencies and introduce ambiguous or conflicting names when packages gain types; explicit imports keep references searchable and reviewable.",
    before: "import java.util.*;",
    after: "import java.util.List;\nimport java.util.Map;",
}];

static STYLE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: CODE_LOMBOK_ORDER,
        description: "Keep known Lombok annotations in the expected relative order",
        applies_to: "Java class, enum, interface, and record declarations using Lombok annotations",
        when: "A declaration carries known Lombok annotations whose relative order decreases: @Data, @AllArgsConstructor, @RequiredArgsConstructor, @NoArgsConstructor, @Builder, @Slf4j.",
        layout: "Keep the known Lombok annotations in the order @Data, @AllArgsConstructor, @RequiredArgsConstructor, @NoArgsConstructor, @Builder, @Slf4j; unrelated annotations do not affect relative order.",
        rationale: "A stable Lombok annotation order keeps generated constructors, builders, and logging setup easy to scan and diff; reordering annotations can be performed without changing generated behavior.",
        before: "@Builder\n@NoArgsConstructor\n@Data\npublic class Sample {}",
        after: "@Data\n@NoArgsConstructor\n@Builder\npublic class Sample {}",
    },
    RuleDoc {
        code: CODE_VAR_KEYWORD,
        description: "Recommend Java var instead of Lombok val for local variables",
        applies_to: "Java local variable declarations",
        when: "A local variable declaration uses Lombok's val as its type.",
        layout: "Use Java's standard var keyword for local variable type inference; Lombok val is not accepted by javac without Lombok and its finality and inference semantics differ from var.",
        rationale: "var is a standard Java language feature with clearer tooling and no annotation processing dependency; because val and var differ in mutability and inference, this rule only reports for manual review.",
        before: "val items = load();",
        after: "var items = load();",
    },
];

static TEST_LAYOUT_CODES: &[RuleDoc] = &[RuleDoc {
    code: CODE_TEST_LAYOUT,
    description: "Keep owned JUnit test methods free of comments and blank lines",
    applies_to: "JUnit test methods in Java source files when Options.ownership_range is set",
    when: "Options.ownership_range is Some(range), a JUnit test method annotated with @Test, @ParameterizedTest, @RepeatedTest, @TestFactory, or @TestTemplate intersects range, and its declaration or body contains comments or blank lines.",
    layout: "Remove comments and blank lines from test method declarations and bodies inside the ownership range; place explanation in test names or assertion messages. Methods outside ownership_range are untouched.",
    rationale: "Tests read as compact executable specifications, and ownership_range scopes layout cleanup to the methods being edited while preserving unrelated legacy code.",
    before: "# ownership_range covers this method\n@Test\nvoid loads() {\n    // old note\n\n    assertEquals(1, load());\n}",
    after: "# ownership_range covers this method\n@Test\nvoid loads() {\n    assertEquals(1, load());\n}",
}];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily { id: IMPORTS_FAMILY, description: "Java import declaration rules", codes: IMPORT_CODES },
    RuleFamily {
        id: STYLE_FAMILY,
        description: "Java Lombok annotation and local variable style rules",
        codes: STYLE_CODES,
    },
    RuleFamily {
        id: TEST_LAYOUT_FAMILY,
        description: "Java JUnit test source layout rules scoped by ownership range",
        codes: TEST_LAYOUT_CODES,
    },
];

#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub(crate) family: &'static str,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) span: Span,
}

#[derive(Clone, Debug)]
pub(crate) struct Annotation {
    pub(crate) span: Span,
    pub(crate) simple_name: String,
}

/// 检查 import 与 Java 风格规则, 返回文件字节坐标候选诊断;
pub(crate) fn check(root: Node<'_>, text: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_declaration" => check_import(node, text, &mut candidates),
            "class_declaration" | "enum_declaration" | "interface_declaration" | "record_declaration" => {
                check_lombok_order(node, text, &mut candidates);
            }
            "local_variable_declaration" => check_local_variable(node, text, &mut candidates),
            _ => {}
        }
        for index in (0..node.named_child_count()).rev() {
            if let Some(child) = node.named_child(index as u32) {
                stack.push(child);
            }
        }
    }
    candidates.sort_by(|left, right| left.span.start.cmp(&right.span.start).then(left.span.end.cmp(&right.span.end)).then(left.code.cmp(right.code)));
    candidates
}

fn check_import(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let wildcard = (0..node.named_child_count()).any(|index| node.named_child(index as u32).is_some_and(|child| child.kind() == "asterisk"));
    if !wildcard {
        return;
    }
    let declaration = text.get(node.start_byte()..node.end_byte()).unwrap_or("import ...;").trim();
    candidates.push(Candidate {
        family: IMPORTS_FAMILY,
        code: CODE_IMPORT_QUALIFIED,
        message: format!("wildcard import `{declaration}` must be replaced with explicit single-class imports"),
        span: Span::new(node.start_byte(), node.end_byte()),
    });
}

fn check_lombok_order(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let mut highest: Option<usize> = None;
    for annotation in annotations(node, text) {
        let Some(rank) = lombok_rank(&annotation.simple_name) else {
            continue;
        };
        if let Some(max) = highest
            && rank < max
        {
            candidates.push(Candidate {
                family: STYLE_FAMILY,
                code: CODE_LOMBOK_ORDER,
                message: format!(
                    "Lombok annotation @{} is out of order; expected relative order is @Data, @AllArgsConstructor, @RequiredArgsConstructor, @NoArgsConstructor, @Builder, @Slf4j",
                    annotation.simple_name
                ),
                span: annotation.span,
            });
        }
        highest = Some(highest.map_or(rank, |max| max.max(rank)));
    }
}

fn check_local_variable(node: Node<'_>, text: &str, candidates: &mut Vec<Candidate>) {
    let Some(type_node) = node.child_by_field_name("type") else {
        return;
    };
    let Some(type_text) = text.get(type_node.start_byte()..type_node.end_byte()) else {
        return;
    };
    let normalized = type_text.trim();
    if normalized != "val" && normalized != "lombok.val" {
        return;
    }
    candidates.push(Candidate {
        family: STYLE_FAMILY,
        code: CODE_VAR_KEYWORD,
        message: "Lombok val is not standard Java; use var instead after checking finality and inference semantics".to_owned(),
        span: Span::new(type_node.start_byte(), type_node.end_byte()),
    });
}

fn lombok_rank(name: &str) -> Option<usize> {
    match name {
        "Data" => Some(0),
        "AllArgsConstructor" => Some(1),
        "RequiredArgsConstructor" => Some(2),
        "NoArgsConstructor" => Some(3),
        "Builder" => Some(4),
        "Slf4j" => Some(5),
        _ => None,
    }
}

/// 提取声明上的注解节点与简单名, 按源码顺序返回;
pub(crate) fn annotations(node: Node<'_>, text: &str) -> Vec<Annotation> {
    let mut found = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "annotation" | "marker_annotation" => push_annotation(child, text, &mut found),
            "modifiers" => {
                let mut modifier_cursor = child.walk();
                for modifier in child.named_children(&mut modifier_cursor) {
                    if matches!(modifier.kind(), "annotation" | "marker_annotation") {
                        push_annotation(modifier, text, &mut found);
                    }
                }
            }
            _ => {}
        }
    }
    found.sort_by_key(|annotation| (annotation.span.start, annotation.span.end));
    found.dedup_by(|left, right| left.span == right.span);
    found
}

fn push_annotation(node: Node<'_>, text: &str, found: &mut Vec<Annotation>) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let Some(name) = text.get(name_node.start_byte()..name_node.end_byte()) else {
        return;
    };
    let simple_name = name.rsplit('.').next().unwrap_or(name).trim().to_owned();
    if simple_name.is_empty() {
        return;
    }
    found.push(Annotation { span: Span::new(node.start_byte(), node.end_byte()), simple_name });
}

/// 是否为 JUnit 测试方法;
pub(crate) fn is_junit_test_method(node: Node<'_>, text: &str) -> bool {
    node.kind() == "method_declaration"
        && annotations(node, text)
            .iter()
            .any(|annotation| matches!(annotation.simple_name.as_str(), "Test" | "ParameterizedTest" | "RepeatedTest" | "TestFactory" | "TestTemplate"))
}
