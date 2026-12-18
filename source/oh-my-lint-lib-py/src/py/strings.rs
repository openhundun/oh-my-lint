//! 多行字符串与 docstring 规则;

use std::collections::HashSet;

use oh_my_lint_lib_core::model::Finding;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprStringLiteral, Stmt, StringFlags, StringLike, StringLikePart};
use ruff_text_size::{Ranged, TextRange, TextSize};

use super::context::{Context, docstring_of};
use super::rules::warning;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocstringKind {
    Module,
    Class,
    Function,
}

struct PlacementRecord {
    range: TextRange,
    kind: DocstringKind,
    owner: String,
    first_line: String,
    first_line_range: TextRange,
}

struct Checker<'a> {
    text: &'a str,
    findings: Vec<Finding>,
    placements: Vec<PlacementRecord>,
    seen_boundaries: HashSet<(usize, usize, &'static str)>,
}

pub(crate) fn check(context: &Context<'_>) -> Vec<Finding> {
    let body: &[Stmt] = &context.module.body;
    let mut checker = Checker { text: context.text, findings: Vec::new(), placements: Vec::new(), seen_boundaries: HashSet::new() };
    if let Some(literal) = docstring_of(body) {
        checker.record_docstring(literal, DocstringKind::Module, None);
    }
    for stmt in body {
        checker.visit_stmt(stmt);
    }
    checker.finish()
}

impl<'ast, 'text> Visitor<'ast> for Checker<'text> {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        match stmt {
            Stmt::FunctionDef(function) => {
                let body: &[Stmt] = &function.body;
                if let Some(literal) = docstring_of(body) {
                    self.record_docstring(literal, DocstringKind::Function, Some(function.name.as_str()));
                }
            }
            Stmt::ClassDef(class) => {
                let body: &[Stmt] = &class.body;
                if let Some(literal) = docstring_of(body) {
                    self.record_docstring(literal, DocstringKind::Class, Some(class.name.as_str()));
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let Ok(string_like) = StringLike::try_from(expr) {
            for part in string_like.parts() {
                self.check_multiline_part(part);
            }
        }
        walk_expr(self, expr);
    }
}

impl Checker<'_> {
    fn record_docstring(&mut self, literal: &ExprStringLiteral, kind: DocstringKind, owner: Option<&str>) {
        let range = literal.range();
        if !contains_newline(self.source(range)) {
            self.findings.push(warning("py-docstring-shape", "docstring must use multiline box form", range));
        }
        self.check_docstring_body(literal);
        if kind == DocstringKind::Module {
            return;
        }
        let value = literal.value.to_str();
        let mut first_line = "";
        let mut first_line_index = None;
        for (index, line) in value.lines().enumerate() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                first_line = trimmed;
                first_line_index = Some(index);
                break;
            }
        }
        let first_line_range = first_line_index.map_or(range, |index| self.docstring_line_range(literal, index));
        self.placements.push(PlacementRecord {
            range,
            kind,
            owner: owner.unwrap_or_default().to_owned(),
            first_line: first_line.to_owned(),
            first_line_range,
        });
    }

    fn check_multiline_part(&mut self, part: StringLikePart<'_>) {
        let flags = part.flags();
        if !flags.is_triple_quoted() {
            return;
        }
        let range = part.range();
        let start = range.start().to_usize();
        let end = range.end().to_usize();
        if !contains_newline(self.source(range)) {
            return;
        }
        let opener_end = start + flags.opener_len().to_usize();
        let closer_start = end.saturating_sub(flags.closer_len().to_usize());
        let after_opener = &self.text[opener_end..end];
        let next_newline = after_opener.find('\n').unwrap_or(after_opener.len());
        let opening_tail = &after_opener[..next_newline];
        if !opening_tail.chars().all(char::is_whitespace) {
            let violation = text_range(opener_end, opener_end + next_newline);
            self.push_boundary("multiline string opening delimiter must be followed by a newline", violation);
        }
        let before_closer = &self.text[..closer_start];
        let line_start = before_closer.rfind('\n').map_or(0, |index| index + 1);
        let closing_prefix = &self.text[line_start..closer_start];
        if !closing_prefix.chars().all(char::is_whitespace) {
            let violation = text_range(line_start, closer_start);
            self.push_boundary("multiline string closing delimiter must start its own line", violation);
        }
    }

    fn check_docstring_body(&mut self, literal: &ExprStringLiteral) {
        let value = literal.value.to_str();
        if value.trim().is_empty() {
            return;
        }
        let lines: Vec<(usize, &str)> = value.lines().enumerate().map(|(index, line)| (index, line.trim())).collect();
        let first_nonempty = lines.iter().find(|(_, line)| !line.is_empty()).copied();
        let mut in_fence = false;
        let mut section_line = None;
        let mut heading_line = None;
        let mut first_h2_line = None;
        for &(index, line) in &lines {
            if line.starts_with("```") || line.starts_with("~~~") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence || line.is_empty() {
                continue;
            }
            if section_line.is_none() && is_tool_section(line) {
                section_line = Some(index);
            }
            if line.starts_with('#') {
                if is_h2_heading(line) {
                    if first_h2_line.is_none() {
                        first_h2_line = Some(index);
                    }
                } else if heading_line.is_none() {
                    heading_line = Some(index);
                }
            }
        }
        let first_is_h2 = first_nonempty.is_some_and(|(_, line)| is_h2_heading(line));
        if let Some(index) = section_line {
            let range = self.docstring_line_range(literal, index);
            self.findings
                .push(warning("py-docstring-body", "docstring must use Markdown paragraph form instead of tool-specific sections", range));
        }
        if let Some(index) = heading_line {
            let range = self.docstring_line_range(literal, index);
            self.findings.push(warning("py-docstring-body", "docstring may use only ## headings outside code fences", range));
        }
        if let (false, Some(index)) = (first_is_h2, first_h2_line) {
            let range = self.docstring_line_range(literal, index);
            self.findings.push(warning("py-docstring-body", "docstring leading paragraph cannot mix with ## sections", range));
        }
    }

    fn docstring_line_range(&self, literal: &ExprStringLiteral, line_index: usize) -> TextRange {
        let range = literal.range();
        if literal.as_single_part_string().is_none() {
            return range;
        }
        let flags = literal.value.first_literal_flags();
        let start = range.start().to_usize() + flags.opener_len().to_usize();
        let end = range.end().to_usize().saturating_sub(flags.closer_len().to_usize());
        if start > end || end > self.text.len() {
            return range;
        }
        let content = &self.text[start..end];
        let mut line_start = 0;
        for (current, line) in content.split('\n').enumerate() {
            let line_end = line_start + line.len();
            if current == line_index {
                let leading = line.len() - line.trim_start().len();
                let trimmed = line.trim_start().trim_end();
                if trimmed.is_empty() {
                    return range;
                }
                let absolute_start = start + line_start + leading;
                return text_range(absolute_start, absolute_start + trimmed.len());
            }
            line_start = line_end + 1;
        }
        range
    }

    fn push_boundary(&mut self, message: &'static str, range: TextRange) {
        let key = (range.start().to_usize(), range.end().to_usize(), "py-multiline-boundary");
        if self.seen_boundaries.insert(key) {
            self.findings.push(warning("py-multiline-boundary", message, range));
        }
    }

    fn finish(mut self) -> Vec<Finding> {
        self.placements.sort_by_key(|record| record.range.start());
        let scoped: Vec<_> = self.placements.iter().filter(|record| matches!(record.kind, DocstringKind::Class | DocstringKind::Function)).collect();
        let mixed_range = scoped.first().and_then(|first| scoped.iter().find(|record| record.kind != first.kind).map(|record| record.range));
        if let Some(range) = mixed_range {
            self.findings
                .push(warning("py-docstring-placement", "module mixes class-level and function-level docstrings; keep one placement", range));
        }
        let repeated: Vec<TextRange> = self
            .placements
            .iter()
            .filter_map(|record| {
                let owner = normalize_name(&record.owner);
                if !owner.is_empty() && normalize_name(&record.first_line) == owner {
                    Some(record.first_line_range)
                } else {
                    None
                }
            })
            .collect();
        for range in repeated {
            self.findings.push(warning("py-docstring-placement", "docstring only repeats the definition name", range));
        }
        self.findings
    }

    fn source(&self, range: TextRange) -> &str {
        &self.text[range.start().to_usize()..range.end().to_usize()]
    }
}

fn contains_newline(text: &str) -> bool {
    text.as_bytes().iter().any(|byte| matches!(byte, b'\n' | b'\r'))
}

fn text_range(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32))
}

fn is_h2_heading(line: &str) -> bool {
    line == "##" || line.starts_with("## ")
}

fn is_tool_section(line: &str) -> bool {
    const SECTION_PREFIXES: [&str; 5] = ["Args:", "Returns:", "Raises:", "Attributes:", "Examples:"];
    const SPHINX_PREFIXES: [&str; 4] = [":param", ":returns", ":rtype", ":raises"];
    SECTION_PREFIXES.iter().any(|prefix| line.starts_with(prefix)) || line == "Parameters" || line == "Parameters:" || SPHINX_PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

fn normalize_name(text: &str) -> String {
    text.trim()
        .trim_end_matches(|character: char| character.is_ascii_punctuation() || character.is_whitespace())
        .chars()
        .filter(|character| *character != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use oh_my_lint_lib_core::model::{Finding, Severity};

    fn findings(source: &str, code: &str) -> Vec<Finding> {
        let analysis = crate::py::analyze(std::path::Path::new("sample.py"), source, &crate::py::Options::default()).expect("sample parses");
        analysis
            .findings
            .into_iter()
            .map(|located| located.finding)
            .filter(|finding| finding.code.as_deref() == Some(code))
            .collect()
    }

    fn assert_warning_findings(findings: &[Finding], code: &str) {
        assert!(findings.iter().all(|finding| finding.severity == Severity::Warning));
        assert!(findings.iter().all(|finding| finding.code.as_deref() == Some(code)));
    }

    #[test]
    fn accepts_valid_box_docstring() {
        let source = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    Return the loaded record.\n    \"\"\"\n";
        assert!(findings(source, "py-multiline-boundary").is_empty());
        assert!(findings(source, "py-docstring-shape").is_empty());
        assert!(findings(source, "py-docstring-body").is_empty());
        assert!(findings(source, "py-docstring-placement").is_empty());
    }

    #[test]
    fn flags_multiline_boundary_sharing_lines() {
        let opening = "value = \"\"\"first\nsecond\n\"\"\"\n";
        let opening_findings = findings(opening, "py-multiline-boundary");
        assert_eq!(opening_findings.len(), 1);
        assert_eq!(opening_findings[0].message, "multiline string opening delimiter must be followed by a newline");
        assert_warning_findings(&opening_findings, "py-multiline-boundary");
        let closing = "value = (\"\"\"\nfirst\nsecond\"\"\",)\n";
        let closing_findings = findings(closing, "py-multiline-boundary");
        assert_eq!(closing_findings.len(), 1);
        assert_eq!(closing_findings[0].message, "multiline string closing delimiter must start its own line");
        assert_eq!(findings("value = \"\"\"first\nsecond\"\"\"\n", "py-multiline-boundary").len(), 2);
        assert!(findings("value = (\n    \"\"\"\n    first\n    \"\"\",\n)\n", "py-multiline-boundary").is_empty());
        let docstring = "def load() -> None:\n    \"\"\"Read a record.\n    Return it.\n    \"\"\"\n";
        assert_eq!(findings(docstring, "py-multiline-boundary").len(), 1);
    }

    #[test]
    fn checks_triple_quote_prefix_variants() {
        assert_eq!(findings("value = '''first\nsecond\n'''\n", "py-multiline-boundary").len(), 1);
        assert_eq!(findings("value = r\"\"\"first\nsecond\n\"\"\"\n", "py-multiline-boundary").len(), 1);
        assert_eq!(findings("value = f\"\"\"first {name}\nsecond\n\"\"\"\n", "py-multiline-boundary").len(), 1);
        assert!(findings("value = f\"\"\"\n{name}\n\"\"\"\n", "py-multiline-boundary").is_empty());
        assert_eq!(findings("value = b'''first\nsecond\n'''\n", "py-multiline-boundary").len(), 1);
        assert_eq!(findings("value = '''\nfirst\nsecond'''\n", "py-multiline-boundary").len(), 1);
    }

    #[test]
    fn flags_single_line_docstrings() {
        let source = "def load() -> None:\n    \"\"\"Load a record.\"\"\"\n";
        let shape = findings(source, "py-docstring-shape");
        assert_eq!(shape.len(), 1);
        assert_eq!(shape[0].message, "docstring must use multiline box form");
        assert_warning_findings(&shape, "py-docstring-shape");
        assert_eq!(findings("\"\"\"Module.\"\"\"\n", "py-docstring-shape").len(), 1);
        let multiline = "def load() -> None:\n    \"\"\"\n    Load a record.\n    \"\"\"\n";
        assert!(findings(multiline, "py-docstring-shape").is_empty());
        let nested = "class Store:\n    class Inner:\n        \"\"\"Inner.\"\"\"\n";
        assert_eq!(findings(nested, "py-docstring-shape").len(), 1);
    }

    #[test]
    fn ignores_headings_and_sections_inside_fences() {
        let source = concat!(
            "def load() -> None:\n    \"\"\"\n    Load a record.\n\n",
            "    ```python\n    # not a heading\n    Args:\n        name: record\n    ```\n\n",
            "    ~~~\n    ### still ignored\n    :param name: record\n    ~~~\n    \"\"\"\n",
        );
        assert!(findings(source, "py-docstring-body").is_empty());
    }

    #[test]
    fn enforces_h2_sections_and_leading_paragraph() {
        let valid = "def load() -> None:\n    \"\"\"\n    ## Load\n\n    Load a record.\n    \"\"\"\n";
        assert!(findings(valid, "py-docstring-body").is_empty());
        let leading = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    ## Details\n\n    More text.\n    \"\"\"\n";
        let leading_findings = findings(leading, "py-docstring-body");
        assert_eq!(leading_findings.len(), 1);
        assert!(leading_findings[0].message.contains("leading paragraph"));
        let invalid_heading = "def load() -> None:\n    \"\"\"\n    ## Load\n\n    ### Details\n    \"\"\"\n";
        let heading_findings = findings(invalid_heading, "py-docstring-body");
        assert_eq!(heading_findings.len(), 1);
        assert!(heading_findings[0].message.contains("## headings"));
        let mixed = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    ## Details\n\n    # Extra\n    \"\"\"\n";
        let mixed_findings = findings(mixed, "py-docstring-body");
        assert_eq!(mixed_findings.len(), 2);
        assert_warning_findings(&mixed_findings, "py-docstring-body");
    }

    #[test]
    fn detects_tool_specific_sections() {
        let google = concat!(
            "def load() -> None:\n    \"\"\"\n    Load a record.\n\n",
            "    Args:\n        name: record name\n\n",
            "    Returns:\n        the record\n    \"\"\"\n",
        );
        let google_findings = findings(google, "py-docstring-body");
        assert_eq!(google_findings.len(), 1);
        assert!(google_findings[0].message.contains("Markdown paragraph form"));
        let numpy = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    Parameters\n    ----------\n    name : str\n    \"\"\"\n";
        assert_eq!(findings(numpy, "py-docstring-body").len(), 1);
        let sphinx = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    :param name: record name\n    :returns: the record\n    :rtype: str\n    :raises: ValueError\n    \"\"\"\n";
        assert_eq!(findings(sphinx, "py-docstring-body").len(), 1);
        let attributes = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    Attributes:\n        name: record name\n    \"\"\"\n";
        assert_eq!(findings(attributes, "py-docstring-body").len(), 1);
        let examples = "def load() -> None:\n    \"\"\"\n    Load a record.\n\n    Examples:\n        load()\n    \"\"\"\n";
        assert_eq!(findings(examples, "py-docstring-body").len(), 1);
    }

    #[test]
    fn flags_mixed_docstring_placement() {
        let mixed = "class Store:\n    \"\"\"\n    Hold records.\n    \"\"\"\n\n    def load(self) -> None:\n        \"\"\"\n        Load a record.\n        \"\"\"\n";
        let placement = findings(mixed, "py-docstring-placement");
        assert_eq!(placement.len(), 1);
        assert_eq!(placement[0].message, "module mixes class-level and function-level docstrings; keep one placement");
        assert_warning_findings(&placement, "py-docstring-placement");
        let class_only = "class Store:\n    \"\"\"\n    Hold records.\n    \"\"\"\n";
        assert!(findings(class_only, "py-docstring-placement").is_empty());
        let function_only = "def load() -> None:\n    \"\"\"\n    Load a record.\n    \"\"\"\n";
        assert!(findings(function_only, "py-docstring-placement").is_empty());
        let module_and_functions = "\"\"\"\nModule overview.\n\"\"\"\n\n\ndef load() -> None:\n    \"\"\"\n    Load a record.\n    \"\"\"\n";
        assert!(findings(module_and_functions, "py-docstring-placement").is_empty());
    }

    #[test]
    fn flags_docstrings_repeating_definition_names() {
        let class_source = "class UserStore:\n    \"\"\"\n    UserStore.\n    \"\"\"\n";
        let class_findings = findings(class_source, "py-docstring-placement");
        assert_eq!(class_findings.len(), 1);
        assert_eq!(class_findings[0].message, "docstring only repeats the definition name");
        assert_warning_findings(&class_findings, "py-docstring-placement");
        let function = "def _load_user() -> None:\n    \"\"\"\n    Load_User.\n    \"\"\"\n";
        assert_eq!(findings(function, "py-docstring-placement").len(), 1);
        let descriptive = "def _load_user() -> None:\n    \"\"\"\n    Load one user.\n    \"\"\"\n";
        assert!(findings(descriptive, "py-docstring-placement").is_empty());
        assert!(findings("\"\"\"Module.\"\"\"\n", "py-docstring-placement").is_empty());
    }
}
