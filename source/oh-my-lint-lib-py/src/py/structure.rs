//! 模块结构与文件头规则;

use oh_my_lint_lib_core::model::Finding;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{CmpOp, Expr, Stmt, StmtIf, StmtImportFrom};
use ruff_text_size::{Ranged, TextRange, TextSize};

use super::context::{Context, docstring_expr, docstring_of};
use super::rules::warning;

pub(crate) fn check(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    findings.extend(file_header_findings(context));
    findings.extend(future_annotations_findings(context));
    findings.extend(module_shape_findings(context));
    findings.extend(namespace_class_findings(context));
    findings.extend(script_entry_findings(context));
    findings.extend(import_placement_findings(context));
    findings.extend(package_exports_findings(context));
    findings
}

fn byte_range(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32))
}

fn file_header_findings(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let text = context.text;
    if text.starts_with('\u{feff}') {
        findings.push(warning("py-file-header", "remove the UTF-8 BOM", byte_range(0, 3)));
    }
    if let Some(offset) = text.find("\r\n") {
        findings.push(warning("py-file-header", "use LF line endings", byte_range(offset, offset + 2)));
    }
    let mut line_start = 0;
    for physical in text.split('\n').take(2) {
        let line = physical.strip_suffix('\r').unwrap_or(physical);
        let comment = line.strip_prefix('\u{feff}').unwrap_or(line).trim_start_matches([' ', '\t', '\u{000c}']);
        if comment.starts_with('#') && is_encoding_cookie(comment) {
            findings.push(warning(
                "py-file-header",
                "remove the encoding cookie; UTF-8 is the source default",
                byte_range(line_start, line_start + line.len()),
            ));
        }
        line_start += physical.len() + 1;
    }
    let first_line_raw = text.split('\n').next().unwrap_or("");
    let first_line = first_line_raw.strip_suffix('\r').unwrap_or(first_line_raw);
    let shebang_present = first_line.starts_with("#!");
    if shebang_present && first_line != "#!/usr/bin/env python3" {
        findings.push(warning("py-file-header", "shebang must be #!/usr/bin/env python3", byte_range(0, first_line.len())));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(context.path)
            && metadata.is_file()
        {
            let executable = metadata.permissions().mode() & 0o111 != 0;
            if shebang_present && !executable {
                findings.push(warning("py-file-header", "script with a shebang must be executable", byte_range(0, first_line.len())));
            } else if !shebang_present && executable {
                findings.push(warning("py-file-header", "executable python file must start with #!/usr/bin/env python3", byte_range(0, 0)));
            }
        }
    }
    findings
}

fn is_encoding_cookie(comment_line: &str) -> bool {
    let bytes = comment_line.as_bytes();
    let mut index = 0;
    while let Some(offset) = comment_line[index..].find("coding") {
        let position = index + offset;
        let after = position + "coding".len();
        if bytes.get(after).is_some_and(|byte| *byte == b':' || *byte == b'=') {
            return true;
        }
        index = after;
    }
    false
}

fn future_import(stmt: &Stmt) -> Option<&StmtImportFrom> {
    let Stmt::ImportFrom(import) = stmt else {
        return None;
    };
    if import.module.as_ref().is_some_and(|module| module.as_str() == "__future__") {
        Some(import)
    } else {
        None
    }
}

fn imports_annotations(import: &StmtImportFrom) -> bool {
    import.names.iter().any(|alias| alias.name.as_str() == "annotations")
}

fn future_annotations_findings(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let body = &context.module.body;
    let start = if docstring_of(body).is_some() { 1 } else { 0 };
    let rest = &body[start..];
    if rest.is_empty() {
        return findings;
    }
    let mut cursor = 0;
    let mut has_leading_annotations = false;
    let mut first_future = None;
    while cursor < rest.len() {
        let Some(import) = future_import(&rest[cursor]) else {
            break;
        };
        if first_future.is_none() {
            first_future = Some(import.range());
        }
        if imports_annotations(import) {
            has_leading_annotations = true;
        }
        cursor += 1;
    }
    if has_leading_annotations {
        for stmt in &rest[cursor..] {
            if let Some(import) = future_import(stmt)
                && imports_annotations(import)
            {
                findings.push(warning(
                    "py-future-annotations",
                    "from __future__ import annotations must appear immediately after the module docstring",
                    import.range(),
                ));
            }
        }
        return findings;
    }
    let mut misplaced = false;
    for stmt in &rest[cursor..] {
        if let Some(import) = future_import(stmt)
            && imports_annotations(import)
        {
            misplaced = true;
            findings.push(warning(
                "py-future-annotations",
                "from __future__ import annotations must appear immediately after the module docstring",
                import.range(),
            ));
        }
    }
    if !misplaced {
        let range = first_future.unwrap_or_else(|| rest[0].range());
        findings.push(warning("py-future-annotations", "module must start with from __future__ import annotations", range));
    }
    findings
}

fn is_simple_name(expr: &Expr, expected: &str) -> bool {
    matches!(expr, Expr::Name(name) if name.id.as_str() == expected)
}

fn is_main_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(literal) if literal.value.to_str() == "__main__")
}

fn main_guard_if(stmt: &Stmt) -> Option<&StmtIf> {
    let Stmt::If(if_stmt) = stmt else {
        return None;
    };
    let Expr::Compare(compare) = if_stmt.test.as_ref() else {
        return None;
    };
    if compare.ops.len() != 1 || compare.ops[0] != CmpOp::Eq || compare.operands.len() != 2 {
        return None;
    }
    let left = &compare.operands[0];
    let right = &compare.operands[1];
    if (is_simple_name(left, "__name__") && is_main_literal(right)) || (is_simple_name(right, "__name__") && is_main_literal(left)) {
        Some(if_stmt)
    } else {
        None
    }
}

fn is_main_guard(stmt: &Stmt) -> bool {
    main_guard_if(stmt).is_some()
}

fn is_all_assignment(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Assign(assign) => assign.targets.len() == 1 && is_simple_name(&assign.targets[0], "__all__"),
        Stmt::AnnAssign(assign) => is_simple_name(assign.target.as_ref(), "__all__"),
        _ => false,
    }
}

fn is_simple_assign(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Assign(assign) => !assign.targets.is_empty() && assign.targets.iter().all(|target| matches!(target, Expr::Name(_))),
        Stmt::AnnAssign(assign) => matches!(assign.target.as_ref(), Expr::Name(_)),
        _ => false,
    }
}

fn is_upper_snake(name: &str) -> bool {
    let stripped = name.trim_start_matches('_');
    !stripped.is_empty() && stripped.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_') && stripped.bytes().any(|byte| byte.is_ascii_uppercase())
}

fn check_constant_names(stmt: &Stmt, findings: &mut Vec<Finding>) {
    match stmt {
        Stmt::Assign(assign) => {
            for target in &assign.targets {
                if let Expr::Name(name) = target
                    && !is_upper_snake(name.id.as_str())
                {
                    findings.push(warning("py-module-shape", "module constant must use UPPER_SNAKE_CASE", name.range()));
                }
            }
        }
        Stmt::AnnAssign(assign) => {
            if let Expr::Name(name) = assign.target.as_ref()
                && !is_upper_snake(name.id.as_str())
            {
                findings.push(warning("py-module-shape", "module constant must use UPPER_SNAKE_CASE", name.range()));
            }
        }
        _ => {}
    }
}

fn is_type_checking_block(stmt: &Stmt) -> bool {
    let Stmt::If(if_stmt) = stmt else {
        return false;
    };
    is_simple_name(if_stmt.test.as_ref(), "TYPE_CHECKING")
        && if_stmt.elif_else_clauses.is_empty()
        && if_stmt.body.iter().all(|inner| matches!(inner, Stmt::Import(_) | Stmt::ImportFrom(_) | Stmt::Pass(_)))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Docstring,
    Imports,
    All,
    Constants,
    Classes,
    Functions,
    MainGuard,
}

impl Section {
    fn name(self) -> &'static str {
        match self {
            Self::Docstring => "module docstring",
            Self::Imports => "imports",
            Self::All => "__all__",
            Self::Constants => "constants",
            Self::Classes => "classes",
            Self::Functions => "functions",
            Self::MainGuard => "__main__ guard",
        }
    }
}

fn check_section_order(section: Section, stmt: &Stmt, last_section: &mut Option<Section>, findings: &mut Vec<Finding>) {
    if let Some(previous) = *last_section
        && section < previous
    {
        findings.push(warning(
            "py-module-shape",
            format!("module {} section must appear before the {} section", section.name(), previous.name()),
            stmt.range(),
        ));
        return;
    }
    *last_section = Some(section);
}

fn module_shape_findings(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let body = &context.module.body;
    let mut last_section = None;
    for (index, stmt) in body.iter().enumerate() {
        if index == 0 && docstring_expr(stmt).is_some() {
            last_section = Some(Section::Docstring);
            continue;
        }
        if future_import(stmt).is_some() {
            continue;
        }
        if matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_)) || is_type_checking_block(stmt) {
            check_section_order(Section::Imports, stmt, &mut last_section, &mut findings);
            continue;
        }
        if is_all_assignment(stmt) {
            check_section_order(Section::All, stmt, &mut last_section, &mut findings);
            continue;
        }
        if matches!(stmt, Stmt::TypeAlias(_)) {
            check_section_order(Section::Constants, stmt, &mut last_section, &mut findings);
            continue;
        }
        if is_simple_assign(stmt) {
            check_section_order(Section::Constants, stmt, &mut last_section, &mut findings);
            check_constant_names(stmt, &mut findings);
            continue;
        }
        if matches!(stmt, Stmt::ClassDef(_)) {
            check_section_order(Section::Classes, stmt, &mut last_section, &mut findings);
            continue;
        }
        if matches!(stmt, Stmt::FunctionDef(_)) {
            check_section_order(Section::Functions, stmt, &mut last_section, &mut findings);
            continue;
        }
        if is_main_guard(stmt) {
            check_section_order(Section::MainGuard, stmt, &mut last_section, &mut findings);
            if index + 1 != body.len() {
                findings.push(warning("py-module-shape", "the __main__ guard must be the last top-level statement", stmt.range()));
            }
            continue;
        }
        findings.push(warning(
            "py-module-shape",
            "top-level statement must be a declaration; move executable code into main or the __main__ guard",
            stmt.range(),
        ));
    }
    findings
}

fn namespace_class_findings(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for stmt in &context.module.body {
        let Stmt::FunctionDef(function) = stmt else {
            continue;
        };
        if function.name.as_str() == "main" {
            continue;
        }
        findings.push(warning(
            "py-namespace-classes",
            "move top-level function into a namespace class; only main is allowed at module top level",
            function.range(),
        ));
    }
    findings
}

fn is_sys_reference(expr: &Expr) -> bool {
    match expr {
        Expr::Name(name) => name.id.as_str() == "sys",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "sys",
        _ => false,
    }
}

struct ArgvVisitor {
    findings: Vec<Finding>,
}

impl<'a> Visitor<'a> for ArgvVisitor {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Attribute(attribute) = expr
            && attribute.attr.as_str() == "argv"
            && is_sys_reference(attribute.value.as_ref())
        {
            self.findings
                .push(warning("py-script-entry", "parse command line arguments with argparse instead of sys.argv", attribute.range()));
        }
        walk_expr(self, expr);
    }
}

fn is_main_call_stmt(stmt: &Stmt) -> bool {
    let Stmt::Expr(expression) = stmt else {
        return false;
    };
    let Expr::Call(call) = expression.value.as_ref() else {
        return false;
    };
    matches!(call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "main") && call.arguments.args.is_empty() && call.arguments.keywords.is_empty()
}

fn script_entry_findings(context: &Context<'_>) -> Vec<Finding> {
    let mut visitor = ArgvVisitor { findings: Vec::new() };
    visitor.visit_body(&context.module.body);
    let mut findings = visitor.findings;
    for stmt in &context.module.body {
        let Some(guard) = main_guard_if(stmt) else {
            continue;
        };
        if guard.body.len() == 1 && is_main_call_stmt(&guard.body[0]) {
            continue;
        }
        let range = guard
            .body
            .iter()
            .find(|inner| !is_main_call_stmt(inner))
            .map(|inner| inner.range())
            .or_else(|| guard.body.get(1).map(|inner| inner.range()))
            .unwrap_or_else(|| stmt.range());
        findings.push(warning("py-script-entry", "the __main__ guard must contain only main()", range));
    }
    findings
}

struct ImportPlacementVisitor {
    scope_depth: usize,
    findings: Vec<Finding>,
}

impl<'a> Visitor<'a> for ImportPlacementVisitor {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                self.scope_depth += 1;
                walk_stmt(self, stmt);
                self.scope_depth -= 1;
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                if self.scope_depth > 0 {
                    self.findings.push(warning(
                        "py-import-placement",
                        "move import to module top level; only deliberate optional imports stay local",
                        stmt.range(),
                    ));
                }
            }
            _ => walk_stmt(self, stmt),
        }
    }
}

fn import_placement_findings(context: &Context<'_>) -> Vec<Finding> {
    let mut visitor = ImportPlacementVisitor { scope_depth: 0, findings: Vec::new() };
    visitor.visit_body(&context.module.body);
    visitor.findings
}

fn package_exports_findings(context: &Context<'_>) -> Vec<Finding> {
    if context.path.file_name().and_then(|name| name.to_str()) != Some("__init__.py") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let mut has_import = false;
    let mut has_all = false;
    let mut first_import_range = None;
    for (index, stmt) in context.module.body.iter().enumerate() {
        if index == 0 && docstring_expr(stmt).is_some() {
            continue;
        }
        match stmt {
            Stmt::Import(_) => {
                has_import = true;
                if first_import_range.is_none() {
                    first_import_range = Some(stmt.range());
                }
            }
            Stmt::ImportFrom(import) => {
                has_import = true;
                if first_import_range.is_none() {
                    first_import_range = Some(stmt.range());
                }
                if import.names.iter().any(|alias| alias.name.as_str() == "*") {
                    findings.push(warning("py-package-exports", "package __init__.py must re-export explicit names", stmt.range()));
                }
            }
            _ if is_all_assignment(stmt) => {
                has_all = true;
            }
            _ => {
                findings.push(warning("py-package-exports", "package __init__.py must contain only re-export imports and __all__", stmt.range()));
            }
        }
    }
    if has_import
        && !has_all
        && let Some(range) = first_import_range
    {
        findings.push(warning("py-package-exports", "package __init__.py must declare __all__", range));
    }
    findings
}

#[cfg(test)]
mod tests {
    const PATH: &str = "__oh_my_lint_missing__/module.py";
    const PACKAGE_INIT: &str = "__oh_my_lint_missing__/pkg/__init__.py";

    fn lint(path: &str, source: &str) -> Vec<(String, String, usize, usize)> {
        let analysis = crate::py::analyze(std::path::Path::new(path), source, &crate::py::Options::default()).expect("python source should parse");
        analysis
            .findings
            .into_iter()
            .map(|located| {
                let finding = located.finding;
                (finding.code.unwrap_or_default(), finding.message, finding.span.start, finding.span.end)
            })
            .collect()
    }

    fn code_findings(path: &str, source: &str, code: &str) -> Vec<(String, usize, usize)> {
        lint(path, source)
            .into_iter()
            .filter(|(finding_code, _, _, _)| finding_code == code)
            .map(|(_, message, start, end)| (message, start, end))
            .collect()
    }

    #[test]
    fn file_header_flags_bom_and_crlf() {
        let bom = code_findings(PATH, "\u{feff}from __future__ import annotations\n", "py-file-header");
        assert!(bom.iter().any(|(_, start, end)| *start == 0 && *end == 3));
        let crlf = code_findings(PATH, "from __future__ import annotations\r\n", "py-file-header");
        assert_eq!(crlf.len(), 1);
        assert_eq!(crlf[0].0, "use LF line endings");
        assert_eq!(crlf[0].2 - crlf[0].1, 2);
    }

    #[test]
    fn file_header_flags_cookie_and_shebang() {
        let cookie = code_findings(PATH, "# -*- coding: utf-8 -*-\nfrom __future__ import annotations\n", "py-file-header");
        assert_eq!(cookie.len(), 1);
        assert_eq!(cookie[0].0, "remove the encoding cookie; UTF-8 is the source default");
        let second_line = code_findings(PATH, "#!/usr/bin/env python3\n# coding=utf-8\nfrom __future__ import annotations\n", "py-file-header");
        assert_eq!(second_line.len(), 1);
        assert_eq!(second_line[0].0, "remove the encoding cookie; UTF-8 is the source default");
        let third_line = code_findings(PATH, "#!/usr/bin/env python3\n# plain comment\n# coding: utf-8\nfrom __future__ import annotations\n", "py-file-header");
        assert!(third_line.is_empty());
        let shebang = code_findings(PATH, "#!/usr/bin/python\nfrom __future__ import annotations\n", "py-file-header");
        assert_eq!(shebang.len(), 1);
        assert!(shebang[0].0.contains("#!/usr/bin/env python3"));
        let clean = code_findings(PATH, "#!/usr/bin/env python3\nfrom __future__ import annotations\n", "py-file-header");
        assert!(clean.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn file_header_pairs_shebang_and_executable_bit() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("oh-my-lint-py-structure-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("temp dir should be created");
        let canonical = directory.join("script.py");
        let shebang_source = "#!/usr/bin/env python3\nfrom __future__ import annotations\n";
        fs::write(&canonical, shebang_source).expect("temp file should be written");
        fs::set_permissions(&canonical, fs::Permissions::from_mode(0o644)).expect("permissions should be set");
        let non_exec = code_findings(canonical.to_str().expect("path should be utf8"), shebang_source, "py-file-header");
        assert!(non_exec.iter().any(|(message, _, _)| message.contains("executable")));
        fs::set_permissions(&canonical, fs::Permissions::from_mode(0o755)).expect("permissions should be set");
        let executable = code_findings(canonical.to_str().expect("path should be utf8"), shebang_source, "py-file-header");
        assert!(executable.is_empty());
        let bare = directory.join("bare.py");
        let bare_source = "from __future__ import annotations\n";
        fs::write(&bare, bare_source).expect("temp file should be written");
        fs::set_permissions(&bare, fs::Permissions::from_mode(0o755)).expect("permissions should be set");
        let bare_findings = code_findings(bare.to_str().expect("path should be utf8"), bare_source, "py-file-header");
        assert_eq!(bare_findings.len(), 1);
        assert_eq!(bare_findings[0].0, "executable python file must start with #!/usr/bin/env python3");
        assert_eq!((bare_findings[0].1, bare_findings[0].2), (0, 0));
        fs::remove_dir_all(&directory).expect("temp dir should be removed");
    }

    #[test]
    fn future_annotations_requires_leading_import() {
        let missing = code_findings(PATH, "import os\n", "py-future-annotations");
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "module must start with from __future__ import annotations");
        assert_eq!((missing[0].1, missing[0].2), (0, 9));
        let misplaced = code_findings(PATH, "import os\nfrom __future__ import annotations\n", "py-future-annotations");
        assert_eq!(misplaced.len(), 1);
        assert_eq!(misplaced[0].0, "from __future__ import annotations must appear immediately after the module docstring");
        let valid = code_findings(PATH, "from __future__ import annotations\nimport os\n", "py-future-annotations");
        assert!(valid.is_empty());
        let empty = code_findings(PATH, "", "py-future-annotations");
        assert!(empty.is_empty());
        let docstring_only = code_findings(PATH, "\"\"\"Only docs.\"\"\"\n", "py-future-annotations");
        assert!(docstring_only.is_empty());
        let docstring_then_future = code_findings(PATH, "\"\"\"Docs.\"\"\"\nfrom __future__ import annotations\n", "py-future-annotations");
        assert!(docstring_then_future.is_empty());
        let no_annotations = code_findings(PATH, "from __future__ import division\n", "py-future-annotations");
        assert_eq!(no_annotations.len(), 1);
        assert_eq!(no_annotations[0].0, "module must start with from __future__ import annotations");
        assert_eq!(no_annotations[0].1, 0);
    }

    #[test]
    fn module_shape_enforces_section_order() {
        let out_of_order = code_findings(PATH, "from __future__ import annotations\n\nclass Store:\n    pass\n\nimport os\n", "py-module-shape");
        assert_eq!(out_of_order.len(), 1);
        assert!(out_of_order[0].0.contains("imports"));
        assert!(out_of_order[0].0.contains("classes"));
        let valid = code_findings(
            PATH,
            concat!(
                "from __future__ import annotations\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import json\n",
                "__all__ = [\"Store\"]\nMAX_SIZE = 3\ntype UserId = int\nclass Store:\n    pass\n",
                "def main() -> None:\n    pass\nif __name__ == \"__main__\":\n    main()\n",
            ),
            "py-module-shape",
        );
        assert!(valid.is_empty());
        let side_effect = code_findings(PATH, "from __future__ import annotations\nprint(\"hi\")\n", "py-module-shape");
        assert_eq!(side_effect.len(), 1);
        assert_eq!(side_effect[0].0, "top-level statement must be a declaration; move executable code into main or the __main__ guard");
        let lower_constant = code_findings(PATH, "value = 1\n", "py-module-shape");
        assert_eq!(lower_constant.len(), 1);
        assert_eq!(lower_constant[0].0, "module constant must use UPPER_SNAKE_CASE");
        assert_eq!((lower_constant[0].1, lower_constant[0].2), (0, 5));
    }

    #[test]
    fn module_shape_requires_main_guard_last() {
        let source = "from __future__ import annotations\n\ndef main() -> None:\n    pass\n\nif __name__ == \"__main__\":\n    main()\n\nVALUE = 1\n";
        let findings = code_findings(PATH, source, "py-module-shape");
        assert!(findings.iter().any(|(message, _, _)| message == "the __main__ guard must be the last top-level statement"));
        let docstring_only = code_findings(PATH, "\"\"\"Docs.\"\"\"\n", "py-module-shape");
        assert!(docstring_only.is_empty());
    }

    #[test]
    fn namespace_classes_flags_top_level_functions() {
        let source = "from __future__ import annotations\n\n\ndef load() -> None:\n    pass\n";
        let findings = code_findings(PATH, source, "py-namespace-classes");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].0, "move top-level function into a namespace class; only main is allowed at module top level");
        let main = code_findings(PATH, "from __future__ import annotations\n\n\ndef main() -> None:\n    pass\n", "py-namespace-classes");
        assert!(main.is_empty());
        let method = code_findings(
            PATH,
            "from __future__ import annotations\n\n\nclass Loader:\n    def load(self) -> None:\n        pass\n",
            "py-namespace-classes",
        );
        assert!(method.is_empty());
    }

    #[test]
    fn script_entry_flags_sys_argv() {
        let argv = code_findings(PATH, "from __future__ import annotations\nimport sys\n\nARG = sys.argv\n", "py-script-entry");
        assert_eq!(argv.len(), 1);
        assert_eq!(argv[0].0, "parse command line arguments with argparse instead of sys.argv");
        let aliased = code_findings(PATH, "from __future__ import annotations\nimport os\n\nARG = os.sys.argv\n", "py-script-entry");
        assert_eq!(aliased.len(), 1);
        assert_eq!(aliased[0].0, "parse command line arguments with argparse instead of sys.argv");
    }

    #[test]
    fn script_entry_checks_main_guard_body() {
        let prefix = "from __future__ import annotations\n\n\ndef main() -> None:\n    pass\n\n\n";
        let source_for = |call: &str| format!("{prefix}if __name__ == \"__main__\":\n    {call}\n");
        let bad_call = code_findings(PATH, &source_for("run()"), "py-script-entry");
        assert_eq!(bad_call.len(), 1);
        assert_eq!(bad_call[0].0, "the __main__ guard must contain only main()");
        let bad_args = code_findings(PATH, &source_for("main(1)"), "py-script-entry");
        assert_eq!(bad_args.len(), 1);
        let bad_keyword = code_findings(PATH, &source_for("main(value=1)"), "py-script-entry");
        assert_eq!(bad_keyword.len(), 1);
        let extra_statement = code_findings(PATH, &source_for("main()\n    print(1)"), "py-script-entry");
        assert_eq!(extra_statement.len(), 1);
        let good = code_findings(PATH, &source_for("main()"), "py-script-entry");
        assert!(good.is_empty());
        let reversed = code_findings(
            PATH,
            "from __future__ import annotations\n\n\ndef main() -> None:\n    pass\n\n\nif \"__main__\" == __name__:\n    main()\n",
            "py-script-entry",
        );
        assert!(reversed.is_empty());
    }

    #[test]
    fn import_placement_flags_local_imports() {
        let function = code_findings(PATH, "from __future__ import annotations\n\n\ndef main() -> None:\n    import json\n", "py-import-placement");
        assert_eq!(function.len(), 1);
        assert_eq!(function[0].0, "move import to module top level; only deliberate optional imports stay local");
        let class_body = code_findings(PATH, "from __future__ import annotations\n\n\nclass Loader:\n    import json\n", "py-import-placement");
        assert_eq!(class_body.len(), 1);
        let nested = code_findings(
            PATH,
            "from __future__ import annotations\n\n\ndef main() -> None:\n    if True:\n        import json\n",
            "py-import-placement",
        );
        assert_eq!(nested.len(), 1);
        let module_level = code_findings(
            PATH,
            "from __future__ import annotations\nimport os\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import json\ntry:\n    import decimal\nexcept ImportError:\n    decimal = None\n",
            "py-import-placement",
        );
        assert!(module_level.is_empty());
    }

    #[test]
    fn package_exports_requires_explicit_reexports() {
        let implementation = code_findings(
            PACKAGE_INIT,
            "from .store import Store\n__all__ = [\"Store\"]\n\n\ndef helper() -> None:\n    pass\n",
            "py-package-exports",
        );
        assert_eq!(implementation.len(), 1);
        assert_eq!(implementation[0].0, "package __init__.py must contain only re-export imports and __all__");
        let star = code_findings(PACKAGE_INIT, "from .store import *\n__all__ = [\"Store\"]\n", "py-package-exports");
        assert_eq!(star.len(), 1);
        assert_eq!(star[0].0, "package __init__.py must re-export explicit names");
        let missing_all_source = "from .store import Store\n";
        let missing_all = code_findings(PACKAGE_INIT, missing_all_source, "py-package-exports");
        assert_eq!(missing_all.len(), 1);
        assert_eq!(missing_all[0].0, "package __init__.py must declare __all__");
        assert_eq!((missing_all[0].1, missing_all[0].2), (0, "from .store import Store".len()));
        let clean = code_findings(
            PACKAGE_INIT,
            "\"\"\"Package.\"\"\"\nfrom __future__ import annotations\nfrom .store import Store\n__all__ = [\"Store\"]\n",
            "py-package-exports",
        );
        assert!(clean.is_empty());
        let docstring_only = code_findings(PACKAGE_INIT, "\"\"\"Package.\"\"\"\n", "py-package-exports");
        assert!(docstring_only.is_empty());
        let regular_module = code_findings(PATH, "from .store import *\ndef helper() -> None:\n    pass\n", "py-package-exports");
        assert!(regular_module.is_empty());
    }
}
