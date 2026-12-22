//! Shell 自有规则只分析实际语法节点, 不把字面数据当作程序;

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::Value;

use super::{command, syntax};
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Fix, FixSafety, FixScope, RuleDoc, Severity, TextEdit};
use oh_my_lint_lib_core::span::Span;

const QUOTE_DATA: &str = "sh-quote-data";
const VAR_REF: &str = "sh-var-ref";
const ARRAY_REF: &str = "sh-array-ref";
const SHORT_CIRCUIT_JUMP: &str = "sh-short-circuit-jump";
const DECLARE_ASSIGN: &str = "sh-declare-assign";
const ARRAY_FOLD: &str = "sh-array-fold";

/// `rules` 与 `explain` 共享的规则说明;
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static ARGUMENT_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "sh-script-args",
        description: "Capture fixed script arguments in leading readonly declarations",
        applies_to: "Bash and Zsh scripts",
        when: "A numeric positional parameter is read outside the leading readonly ARG_ declarations.",
        layout: "Capture arguments in order, using a semantic name or ARG_P1, ARG_P2, etc.",
        rationale: "The script interface is visible before any work begins.",
        before: "echo \"$1\"",
        after: "readonly ARG_PATH=\"${1:-}\"\necho \"${ARG_PATH}\"",
    },
    RuleDoc {
        code: "sh-function-args",
        description: "Capture fixed function arguments in leading local declarations",
        applies_to: "Bash and Zsh functions",
        when: "A numeric positional parameter is read outside the leading local arg_ declarations.",
        layout: "Capture arguments in order, using a semantic name or arg_p1, arg_p2, etc.",
        rationale: "The function interface is visible at the start of its body.",
        before: "function show() { echo \"$1\"; }",
        after: "function show() {\n    local arg_path=\"${1:-}\"\n    echo \"${arg_path}\"\n}",
    },
    RuleDoc {
        code: "sh-no-variadic-args",
        description: "Reject variadic positional parameter expansion",
        applies_to: "Bash and Zsh shell files analyzed by the shell parser",
        when: "A parameter expansion reads the positional parameter list: $@, $*, ${@}, or ${*}.",
        layout: "Capture each fixed argument by name and use that name; do not forward or iterate the positional list.",
        rationale: "Variadic parameters hide arity at every call site and make the script harder to check.",
        before: "printf '%s\\n' \"$@\"",
        after: "printf '%s\\n' \"$ARG_P1\"",
    },
    RuleDoc {
        code: "sh-no-shift",
        description: "Reject shift in scripts and functions",
        applies_to: "Bash and Zsh shell files analyzed by the shell parser",
        when: "A command invokes shift.",
        layout: "Read fixed positional parameters directly or capture them once by name; do not rotate them.",
        rationale: "shift mutates the call frame and obscures which argument is consumed.",
        before: "shift\nprintf '%s\\n' \"$1\"",
        after: "printf '%s\\n' \"$ARG_P1\"",
    },
    RuleDoc {
        code: "sh-no-set-positional",
        description: "Reject set -- positional parameter replacement",
        applies_to: "Bash and Zsh shell files analyzed by the shell parser",
        when: "A statically recognized set invocation replaces or clears the positional parameter list.",
        layout: "Assign fixed arguments to named variables instead of replacing the positional list.",
        rationale: "Replacing positional parameters hides the values a script actually depends on.",
        before: "set -- alpha beta",
        after: "readonly ARG_P1=\"alpha\"\nreadonly ARG_P2=\"beta\"",
    },
];

static STRUCTURE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "sh-shebang",
        description: "Use the canonical env shebang for the declared shell",
        applies_to: "Bash and Zsh files with a recognized shebang",
        when: "The file declares a supported shell with a noncanonical interpreter line.",
        layout: "Use #!/usr/bin/env bash or #!/usr/bin/env zsh; review interpreter flags before changing the line.",
        rationale: "Using env allows PATH to select the target shell consistently across hosts.",
        before: "#!/bin/bash",
        after: "#!/usr/bin/env bash",
    },
    RuleDoc {
        code: "sh-function-def",
        description: "Declare functions with the function keyword and parentheses",
        applies_to: "Bash and Zsh function declarations",
        when: "A function declaration is missing the function keyword or parentheses.",
        layout: "Use function name() { ... }; only ordinary top-level Bash function name { headers can be fixed.",
        rationale: "An explicit declaration is easy to distinguish from a function call.",
        before: "function show {\n    echo \"ready\"\n}",
        after: "function show() {\n    echo \"ready\"\n}",
    },
    RuleDoc {
        code: "sh-no-xtrace",
        description: "Do not toggle xtrace inside Bash scripts",
        applies_to: "Bash scripts and functions",
        when: "A statically recognized set invocation toggles xtrace via x or -o xtrace.",
        layout: "Pass -x when invoking Bash instead of changing the script.",
        rationale: "Tracing is a caller decision and can expose values during normal runs.",
        before: "set -x\necho \"ready\"",
        after: "echo \"ready\"",
    },
    RuleDoc {
        code: "sh-one-var-per-line",
        description: "Declare or assign one variable per statement",
        applies_to: "Bash and Zsh declarations and standalone assignments",
        when: "One declaration or standalone assignment names several variables.",
        layout: "Give each variable its own declaration; command environment prefixes are not declarations.",
        rationale: "Each variable has a distinct edit and review boundary.",
        before: "readonly A=\"a\" B=\"b\"",
        after: "readonly A=\"a\"\nreadonly B=\"b\"",
    },
    RuleDoc {
        code: ARRAY_FOLD,
        description: "Place array elements on one line or one element per line",
        applies_to: "Bash and Zsh array assignments",
        when: "A multiline array mixes several elements on one row or shares a row with its parentheses.",
        layout: "Keep the whole array on one line, or put each element on its own line between the parentheses.",
        rationale: "A single-row or one-element-per-line layout keeps element boundaries easy to review.",
        before: "directories=(\n    \"bin\" \"etc\"\n    \"share\"\n)",
        after: "directories=(\n    \"bin\"\n    \"etc\"\n    \"share\"\n)",
    },
    RuleDoc {
        code: QUOTE_DATA,
        description: "Use double quotes for plain assignment data",
        applies_to: "Bash and Zsh assignments, declarations, command environment prefixes, and array literals",
        when: "A value contains unquoted plain data or parameter, command, or arithmetic expansion; a value that is only a special parameter such as $? stays bare.",
        layout: "Use double quotes for data. Fix quotes plain literals, empty assignments, and Bash scalar values made of plain data and expansions; Zsh array elements and other values are left for review.",
        rationale: "Consistent quoting marks data while preserving shell-specific expansion and literal code.",
        before: "REQUIRED_RUBY_VERSION=3.4",
        after: "REQUIRED_RUBY_VERSION=\"3.4\"",
    },
    RuleDoc {
        code: VAR_REF,
        description: "Use braces and double quotes for ordinary variable or positional parameter references",
        applies_to: "Named variable references and numeric positional parameters in Bash and Zsh words outside arithmetic",
        when: "An ordinary named or numeric positional reference uses a short form, or sits outside double quotes outside arithmetic, pattern positions, and heredoc text.",
        layout: "Use \"${name}\" or \"${1}\". Fix braces every writable reference and adds double quotes in Bash where the shell does not split words: scalar assignment values, [[ ]] operands that are not patterns, and the case selector. Review references in ordinary command arguments and pattern positions.",
        rationale: "Braces delimit the variable name. Double quotes preserve value boundaries where the shell would split or expand words.",
        before: "printf \"%s\\n\" \"$name\"",
        after: "printf \"%s\\n\" \"${name}\"",
    },
    RuleDoc {
        code: "sh-no-shellcheck-disable",
        description: "Keep ShellCheck enable/disable directives out of script comments",
        applies_to: "Bash comments",
        when: "A ShellCheck directive in a shell comment enables or suppresses diagnostics.",
        layout: "Keep that decision in the project's host ShellCheck profile.",
        rationale: "A shared profile makes diagnostic exceptions visible in one place.",
        before: "# shellcheck disable=SC2155\nlocal value=\"$(read_config)\"",
        after: "local value=\"$(read_config)\"",
    },
    RuleDoc {
        code: ARRAY_REF,
        description: "Use braced and quoted all-elements array expansions",
        applies_to: "Bash and Zsh parameter expansions with an explicit @ or * subscript",
        when: "An explicit @ or * subscript omits braces, or an unbraced value context leaves the expansion unquoted.",
        layout: "Use \"${name[@]}\" or \"${name[*]}\" as appropriate; do not switch between @ and *.",
        rationale: "Braces delimit the subscript and double quotes preserve element boundaries.",
        before: "printf '%s\\n' $arr[@]",
        after: "printf '%s\\n' \"${arr[@]}\"",
    },
    RuleDoc {
        code: SHORT_CIRCUIT_JUMP,
        description: "Do not jump out of a short-circuit command operand",
        applies_to: "Bash and Zsh conditional lists",
        when: "A literal exit, return, break, or continue call appears in an && or || operand.",
        layout: "Use an explicit if block so the control flow is visible.",
        rationale: "Short-circuit jumps hide condition exits behind command status chaining.",
        before: "test -f config || exit 1",
        after: "if ! test -f config; then\n    exit 1\nfi",
    },
    RuleDoc {
        code: DECLARE_ASSIGN,
        description: "Initialize local variables in the declaration",
        applies_to: "Bash and Zsh local declarations",
        when: "A naked local declaration is immediately followed by a plain assignment to the same name in the same block.",
        layout: "Write local name=value in the declaration.",
        rationale: "Keeping declaration and initial value together makes the variable's starting state explicit.",
        before: "local path\npath=\"/tmp\"",
        after: "local path=\"/tmp\"",
    },
];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily { id: "sh-args", description: "Shell fixed-argument rules", codes: ARGUMENT_CODES },
    RuleFamily {
        id: "sh-structure",
        description: "Shell declaration and script structure rules",
        codes: STRUCTURE_CODES,
    },
    RuleFamily {
        id: "sh-command",
        description: "Shell rules for recognized command invocations",
        codes: command::DOCS,
    },
];

pub(super) fn check(root: &Value, text: &str, dialect: syntax::Dialect, explicit_bash: bool) -> Result<Vec<Finding>> {
    let mut heredocs = Vec::new();
    if dialect == syntax::Dialect::Bash {
        collect_heredoc_ranges(root, &mut heredocs);
    }
    let mut checker = Checker {
        text,
        dialect,
        explicit_bash,
        heredocs,
        candidates: Vec::new(),
        operand_owned: Vec::new(),
        findings: Vec::new(),
    };
    if let Some(line) = text.split('\n').next().filter(|line| line.starts_with("#!")) {
        let canonical = match dialect {
            syntax::Dialect::Bash => "#!/usr/bin/env bash",
            syntax::Dialect::Zsh => "#!/usr/bin/env zsh",
        };
        if line != canonical {
            checker.push("sh-structure", "sh-shebang", "use the canonical env shebang for this dialect", Span::new(0, line.len()), None);
        }
    }
    let statements = syntax::items(root, "Stmts");
    let frame = Frame::new(statements, false);
    for statement in statements {
        checker.statement_redirections(statement)?;
        if let Some(object) = statement.as_object() {
            for (key, child) in object {
                checker.visit(child, &frame, key == "Cmd", ReferenceContext::default())?;
            }
        }
    }
    checker.visit(&root["Last"], &frame, false, ReferenceContext::default())?;
    checker.finalize();
    checker.findings.sort_by(|left, right| (left.span, left.code.as_deref()).cmp(&(right.span, right.code.as_deref())));
    checker.findings.dedup_by(|right, left| right.span == left.span && right.code == left.code && right.rule == left.rule);
    Ok(checker.findings)
}

struct Checker<'a> {
    text: &'a str,
    dialect: syntax::Dialect,
    explicit_bash: bool,
    heredocs: Vec<(u64, u64)>,
    candidates: Vec<QuoteCandidate>,
    operand_owned: Vec<usize>,
    findings: Vec<Finding>,
}

/// 一个可以整体加双引号的词; 遍历结束后合并其中的引用级编辑;
struct QuoteCandidate {
    code: &'static str,
    message: &'static str,
    span: Span,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ReferenceMode {
    #[default]
    Word,
    Quoted,
    BracesOnly,
    Arithmetic,
    Test,
    Assign,
}

#[derive(Clone, Copy)]
struct ReferenceContext {
    mode: ReferenceMode,
    writable: bool,
    nested: bool,
    heredoc: bool,
    word: Option<Span>,
}

impl Default for ReferenceContext {
    fn default() -> Self {
        Self { mode: ReferenceMode::Word, writable: true, nested: false, heredoc: false, word: None }
    }
}

impl ReferenceContext {
    fn in_node(self, node_type: Option<&str>, node: &Value) -> Self {
        let mut context = self;
        match node_type {
            Some("DblQuoted") => {
                if context.mode != ReferenceMode::Arithmetic {
                    context.mode = ReferenceMode::Quoted;
                }
                context.writable &= node["Dollar"].as_bool() != Some(true);
            }
            Some("CmdSubst" | "ProcSubst") => {
                context.mode = ReferenceMode::Word;
                context.writable &= node["Backquotes"].as_bool() != Some(true);
            }
            Some("ArithmCmd" | "ArithmExp" | "CStyleLoop" | "LetClause") => context.mode = ReferenceMode::Arithmetic,
            _ => {}
        }
        context
    }

    fn for_child(self, node_type: Option<&str>, node: &Value, key: &str) -> Self {
        use ReferenceMode::{Arithmetic, Assign, BracesOnly, Test};

        let mode = match (node_type, key) {
            (_, "Hdoc") => return Self { mode: BracesOnly, heredoc: true, ..self },
            (_, "Index" | "Slice") => Arithmetic,
            (Some("BinaryTest"), "X" | "Y") => match node["Op"].as_str() {
                Some("-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge") => Arithmetic,
                Some("=" | "==" | "!=" | "=~") if key == "Y" => BracesOnly,
                _ => Test,
            },
            (Some("UnaryTest") | Some("ParenTest"), "X") | (Some("CaseClause"), "Word") => Test,
            (_, "Value") if is_scalar_assignment(node) => Assign,
            (_, "Patterns") | (Some("ParamExp"), "Repl") => BracesOnly,
            (Some("ParamExp"), "Exp") if matches!(node["Exp"]["Op"].as_str(), Some("#" | "##" | "%" | "%%" | "^" | "^^" | "," | ",,")) => BracesOnly,
            _ => self.mode,
        };
        Self { mode, nested: self.nested || node_type == Some("ParamExp"), ..self }
    }
}

impl Checker<'_> {
    fn visit(&mut self, node: &Value, frame: &Frame, top_level: bool, context: ReferenceContext) -> Result<()> {
        match node {
            Value::Array(nodes) => {
                for node in nodes {
                    self.visit(node, frame, false, context)?;
                }
            }
            Value::Object(object) => {
                let node_type = syntax::type_of(node);
                if node_type.is_none() && object.contains_key("Cmd") {
                    self.statement_redirections(node)?;
                }
                if frame.in_function
                    && let Some(statements) = object.get("Stmts").and_then(Value::as_array)
                {
                    self.declaration_pairs(statements)?;
                }
                let context = context.in_node(node_type, node);
                match node_type {
                    Some("FuncDecl") => {
                        self.function(node, top_level)?;
                        let body = &node["Body"];
                        let frame = Frame::new(syntax::items(&body["Cmd"], "Stmts"), true);
                        return self.visit(body, &frame, false, context);
                    }
                    Some("ParamExp") => {
                        self.argument_reference(node, frame)?;
                        if (array_expansion(node) || short_array_expansion(node, self.text)) && !matches!(context.mode, ReferenceMode::Arithmetic | ReferenceMode::BracesOnly) {
                            self.array_reference(node, context)?;
                        } else {
                            self.variable_reference(node, context)?;
                        }
                    }
                    Some("DeclClause") => {
                        let declarations = syntax::items(node, "Args");
                        self.declarations(declarations)?;
                        self.assignment_quotes(declarations, context.writable && !context.heredoc, true)?;
                    }
                    Some("CallExpr") => self.call(node, context.writable && !context.heredoc)?,
                    Some("BinaryCmd") => {
                        if matches!(node["Op"].as_str(), Some("&&" | "||")) {
                            self.short_circuit(node)?;
                        }
                    }
                    _ if self.dialect == syntax::Dialect::Bash && is_shellcheck_directive(node) => {
                        self.report("sh-structure", "sh-no-shellcheck-disable", "keep ShellCheck enable/disable directives in the host profile", node)?;
                    }
                    _ => {}
                }
                for (key, child) in object {
                    let mut child_context = context.for_child(node_type, node, key);
                    if key == "Parts" && self.quotable(node) {
                        child_context.word = assignment_data_span(node, self.text).ok();
                    }
                    self.visit(child, frame, false, child_context)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn statement_redirections(&mut self, statement: &Value) -> Result<()> {
        if statement.get("Cmd").is_none() {
            return Ok(());
        }
        for (at, code, message) in command::check_redirections(&statement["Cmd"], syntax::items(statement, "Redirs")) {
            self.report("sh-command", code, message, at)?;
        }
        Ok(())
    }

    fn declaration_pairs(&mut self, statements: &[Value]) -> Result<()> {
        for pair in statements.windows(2) {
            let Some(name) = naked_local_name(&pair[0]) else { continue };
            if plain_assignment_name(&pair[1]) == Some(name) {
                self.report("sh-structure", DECLARE_ASSIGN, "initialize the local variable in its declaration", &pair[0]["Cmd"])?;
            }
        }
        Ok(())
    }

    fn array_reference(&mut self, node: &Value, context: ReferenceContext) -> Result<()> {
        let short = node["Short"].as_bool() == Some(true);
        if short {
            let mut span = node_span(node, self.text)?;
            self.push("sh-structure", ARRAY_REF, "use braces for array @ or * expansions", span, None);
            span.end += 3;
            self.push("sh-structure", ARRAY_REF, "use double quotes for array @ or * expansions", span, None);
        } else if context.mode == ReferenceMode::Word {
            self.report("sh-structure", ARRAY_REF, "use double quotes for array @ or * expansions", node)?;
        }
        Ok(())
    }

    fn short_circuit(&mut self, node: &Value) -> Result<()> {
        self.short_circuit_operand(&node["X"])?;
        self.short_circuit_operand(&node["Y"])?;
        Ok(())
    }

    fn short_circuit_operand(&mut self, node: &Value) -> Result<()> {
        match node {
            Value::Array(nodes) => {
                for node in nodes {
                    self.short_circuit_operand(node)?;
                }
            }
            Value::Object(object) => {
                let node_type = syntax::type_of(node);
                if matches!(node_type, Some("FuncDecl" | "CmdSubst" | "ProcSubst" | "Block")) {
                    return Ok(());
                }
                if node_type == Some("BinaryCmd") {
                    return Ok(());
                }
                if node_type == Some("CallExpr") && is_jump_call(node) {
                    self.report("sh-structure", SHORT_CIRCUIT_JUMP, "avoid exit, return, break, or continue in a short-circuit operand", node)?;
                    return Ok(());
                }
                for child in object.values() {
                    self.short_circuit_operand(child)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn argument_reference(&mut self, node: &Value, frame: &Frame) -> Result<()> {
        if matches!(param_value(node), Some("@" | "*")) {
            self.report("sh-args", "sh-no-variadic-args", "avoid variadic positional parameters; capture fixed arguments by name", node)?;
        } else if positional_index(node).is_some() && !syntax::offset(node, "Pos").is_some_and(|start| frame.captures.contains(&start)) {
            self.report("sh-args", frame.code, "capture the fixed argument in a leading declaration before using it", node)?;
        }
        Ok(())
    }

    fn variable_reference(&mut self, node: &Value, context: ReferenceContext) -> Result<()> {
        if context.mode == ReferenceMode::Arithmetic {
            return Ok(());
        }
        let Some(reference) = VariableReference::from_node(node, self.text)? else { return Ok(()) };
        let plain = reference.plain(self.text);
        let bash = self.dialect == syntax::Dialect::Bash && context.writable && !context.heredoc;
        // [[ ]] 的非模式操作数不做分词, 整个操作数一起加引号;
        if context.mode == ReferenceMode::Test
            && !context.nested
            && bash
            && let Some(span) = context.word
        {
            let message = if reference.short {
                "use braces and double quotes for ordinary variable or positional parameter references"
            } else {
                "use double quotes for ordinary variable or positional parameter references"
            };
            self.candidate(VAR_REF, message, span);
        }
        // 赋值右值整段是单个引用时一次补成 "${x}";
        else if context.mode == ReferenceMode::Assign && !context.nested && bash && plain && context.word == Some(reference.span) {
            let message = if reference.short {
                "use double quotes and braces for assignment variable or positional parameter references"
            } else {
                "use double quotes for assignment variable or positional parameter references"
            };
            self.push("sh-structure", VAR_REF, message, reference.span, Some(reference.fix(true)));
            return Ok(());
        }
        let message = match (reference.short, context.mode) {
            (true, ReferenceMode::Word | ReferenceMode::Test) => "use braces and double quotes for ordinary variable or positional parameter references",
            (true, _) => "use braces for ordinary variable or positional parameter references",
            (false, ReferenceMode::Word | ReferenceMode::Test) => "use double quotes for ordinary variable or positional parameter references",
            _ => return Ok(()),
        };
        let zsh_suffix = self.dialect == syntax::Dialect::Zsh && zsh_reference_suffix(&self.text[reference.span.end..], reference.short && decimal_index(reference.name).is_some());
        let fix = (reference.short && plain && context.writable && !zsh_suffix).then(|| reference.fix(false));
        self.push("sh-structure", VAR_REF, message, reference.span, fix);
        if matches!(context.mode, ReferenceMode::Test | ReferenceMode::Assign) && self.covers_candidate(reference.span) {
            self.operand_owned.push(self.findings.len() - 1);
        }
        Ok(())
    }

    fn call(&mut self, node: &Value, quote_writable: bool) -> Result<()> {
        let arguments = syntax::items(node, "Args");
        let assignments = syntax::items(node, "Assigns");
        self.assignment_quotes(assignments, quote_writable, true)?;
        if arguments.is_empty() {
            return self.declarations(assignments);
        }
        let (name, tail) = builtin_call(arguments);
        if name == Some("shift") {
            self.report("sh-args", "sh-no-shift", "avoid shift; capture fixed arguments by name", node)?;
        } else if name == Some("set") {
            let mode = set_mode(tail, self.dialect);
            if mode.positional {
                self.report("sh-args", "sh-no-set-positional", "do not replace or clear the positional argument list", node)?;
            }
            if mode.xtrace && self.dialect == syntax::Dialect::Bash {
                self.report("sh-structure", "sh-no-xtrace", "toggle xtrace at Bash invocation, not inside the script", node)?;
            }
        }
        for (at, code, message) in command::check(node) {
            self.report("sh-command", code, message, at)?;
        }
        for (at, code, message) in command::check_policy(node) {
            self.report("sh-command", code, message, at)?;
        }
        Ok(())
    }

    fn declarations(&mut self, declarations: &[Value]) -> Result<()> {
        if let Some(extra) = declarations.iter().filter(|item| item["Name"]["Value"].is_string()).nth(1) {
            self.report("sh-structure", "sh-one-var-per-line", "declare or assign one variable per statement", extra)?;
        }
        Ok(())
    }

    fn assignment_quotes(&mut self, assignments: &[Value], writable: bool, scalar: bool) -> Result<()> {
        for assignment in assignments
            .iter()
            .filter(|assignment| assignment["Name"]["Value"].is_string() && assignment["Naked"].as_bool() != Some(true))
        {
            let array = &assignment["Array"];
            let value = &assignment["Value"];
            if array.is_object() {
                self.array_fold(array, assignment, writable)?;
                // 全局 alias 可以改写 Zsh 的裸数组元素;
                let writable = writable && self.dialect == syntax::Dialect::Bash;
                for element in syntax::items(array, "Elems") {
                    let writable = writable && syntax::line(element, "Pos").is_some_and(|line| !self.heredoc_covers_line(line));
                    self.word_quotes(&element["Value"], writable, false)?;
                }
            } else if value.is_object() {
                self.word_quotes(value, writable, scalar)?;
            } else {
                let assignment_span = assignment_data_span(assignment, self.text)?;
                if self.text[assignment_span.start..assignment_span.end].ends_with('=') {
                    let span = Span::empty(assignment_span.end);
                    let fix = writable.then(|| local_edit(QUOTE_DATA, span, "\"\"".to_owned()));
                    self.push("sh-structure", QUOTE_DATA, "use double quotes for empty assignment data", span, fix);
                }
            }
        }
        Ok(())
    }

    fn array_fold(&mut self, array: &Value, assignment: &Value, writable: bool) -> Result<()> {
        let elements = syntax::items(array, "Elems");
        let (Some(lparen_line), Some(rparen_line)) = (syntax::line(array, "Lparen"), syntax::line(array, "Rparen")) else {
            return Ok(());
        };
        if elements.is_empty() || lparen_line == rparen_line {
            return Ok(());
        }
        let mut previous_line = lparen_line;
        let mut folded = true;
        for element in elements {
            let (Some(start), Some(end)) = (syntax::line(element, "Pos"), syntax::line(element, "End")) else {
                return Ok(());
            };
            folded &= start > previous_line;
            previous_line = end;
        }
        if folded && previous_line < rparen_line {
            return Ok(());
        }
        let span = node_span(array, self.text)?;
        let fix = if writable && self.dialect == syntax::Dialect::Bash {
            self.array_fold_fix(array, assignment, span)
        } else {
            None
        };
        self.push("sh-structure", ARRAY_FOLD, "place each array element on its own line or keep the array on one line", span, fix);
        Ok(())
    }

    fn array_fold_fix(&self, array: &Value, assignment: &Value, span: Span) -> Option<Fix> {
        let content = self.text.get(span.start..span.end)?.strip_prefix('(')?.strip_suffix(')')?;
        let elements = syntax::items(array, "Elems");
        if content.contains('\r')
            || !assignment["Index"].is_null()
            || !syntax::items(array, "Last").is_empty()
            || elements.iter().any(|element| !element["Index"].is_null() || !syntax::items(element, "Comments").is_empty())
        {
            return None;
        }
        let closer_indent = statement_indent(assignment, self.text)?;
        let element_indent = array_element_indent(elements, self.text, closer_indent)?;
        let closing = span.end - 1;
        let closing_line = syntax::line(array, "Rparen")?;
        let mut previous_end = span.start + 1;
        let mut previous_line = syntax::line(array, "Lparen")?;
        let mut edits = Vec::new();
        for (index, element) in elements.iter().enumerate() {
            let start = syntax::offset(element, "Pos")?;
            let line = syntax::line(element, "Pos")?;
            let end = syntax::offset(element, "End")?;
            if start < previous_end || start >= end || end > closing || line < previous_line {
                return None;
            }
            if line == previous_line {
                // 保留左括号, 让折行编辑与首个元素的引号修复使用不同起点;
                let (gap_start, prefix) = if index == 0 { (span.start, "(") } else { (previous_end, "") };
                if gap_start == start {
                    return None;
                }
                edits.push(self.array_line_break(Span::new(gap_start, start), prefix, &element_indent, line)?);
            }
            previous_end = end;
            previous_line = syntax::line(element, "End")?;
        }
        if previous_line == closing_line {
            edits.push(self.array_line_break(Span::new(previous_end, closing), "", closer_indent, closing_line)?);
        }
        if edits.is_empty() || previous_line > closing_line {
            return None;
        }
        Some(Fix { edits, scope: FixScope::Local, safety: FixSafety::Safe, codes: vec![ARRAY_FOLD.to_owned()] })
    }

    fn array_line_break(&self, span: Span, prefix: &str, indent: &str, line: u64) -> Option<TextEdit> {
        let gap = self.text.get(span.start..span.end)?.strip_prefix(prefix)?;
        if !gap.bytes().all(|byte| matches!(byte, b' ' | b'\t')) || self.heredoc_covers_line(line) {
            return None;
        }
        Some(TextEdit { span, replacement: format!("{prefix}\n{indent}") })
    }

    fn heredoc_covers_line(&self, line: u64) -> bool {
        self.heredocs.iter().any(|&(start, end)| start <= line && line <= end)
    }

    fn word_quotes(&mut self, word: &Value, writable: bool, scalar: bool) -> Result<()> {
        let parts = syntax::items(word, "Parts");
        let mut bare = false;
        for part in parts {
            match syntax::type_of(part) {
                Some("Lit") => {
                    let literal = assignment_data_span(part, self.text)?;
                    if !is_plain_data(&self.text[literal.start..literal.end]) {
                        return Ok(());
                    }
                    bare = true;
                }
                Some("ParamExp" | "CmdSubst" | "ArithmExp") => bare = true,
                _ => {}
            }
        }
        if !bare {
            return Ok(());
        }
        // 特殊参数保持裸写;
        if let [part] = parts
            && syntax::type_of(part) == Some("ParamExp")
            && VariableReference::from_node(part, self.text)?.is_none()
        {
            return Ok(());
        }
        let span = assignment_data_span(word, self.text)?;
        let source = &self.text[span.start..span.end];
        let single = |kind: &str| matches!(parts, [part] if syntax::type_of(part) == Some(kind));
        if writable && single("Lit") && parts[0]["Value"].as_str() == Some(source) {
            let fix = Some(local_edit(QUOTE_DATA, span, format!("\"{source}\"")));
            self.push("sh-structure", QUOTE_DATA, "use double quotes for assignment data", span, fix);
            return Ok(());
        }
        // 单个普通引用由 sh-var-ref 一次补成 "${x}"; 其余标量右值在 Bash 下整体加引号;
        let reference_owned = single("ParamExp") && VariableReference::from_node(&parts[0], self.text)?.is_some_and(|reference| reference.plain(self.text));
        if writable && scalar && !reference_owned && self.dialect == syntax::Dialect::Bash && self.quotable(word) {
            self.candidate(QUOTE_DATA, "use double quotes for assignment data", span);
            return Ok(());
        }
        self.push("sh-structure", QUOTE_DATA, "use double quotes for assignment data", span, None);
        Ok(())
    }

    /// 词只含纯字面量, 普通参数展开, 长度展开, 命令替换或算术展开时, 整体加双引号不改语义; 带 @ 或 * 下标的展开会随 IFS 改变连接符, 不在此列;
    fn quotable(&self, word: &Value) -> bool {
        syntax::items(word, "Parts").iter().all(|part| match syntax::type_of(part) {
            Some("Lit") => assignment_data_span(part, self.text).is_ok_and(|span| is_plain_data(&self.text[span.start..span.end])),
            Some("ParamExp") => (part["Length"].as_bool() == Some(true) || !array_expansion(part)) && VariableReference::from_node(part, self.text).is_ok_and(|reference| reference.is_some()),
            Some("CmdSubst") => part["Backquotes"].as_bool() != Some(true),
            Some("ArithmExp") => true,
            _ => false,
        })
    }

    fn candidate(&mut self, code: &'static str, message: &'static str, span: Span) {
        if !self.candidates.iter().any(|known| known.span == span && known.code == code) {
            self.candidates.push(QuoteCandidate { code, message, span });
        }
    }

    fn covers_candidate(&self, span: Span) -> bool {
        self.candidates.iter().any(|candidate| candidate.span.start <= span.start && span.end <= candidate.span.end)
    }

    /// 把词级引号候选变成一条修复, 合并范围内引用级的花括号编辑, 保证所有编辑互不重叠;
    fn finalize(&mut self) {
        let mut candidates = std::mem::take(&mut self.candidates);
        candidates.sort_by_key(|candidate| (candidate.span.len(), candidate.span.start));
        let inside = |outer: Span, inner: Span| outer.start <= inner.start && inner.end <= outer.end;
        let mut dropped = BTreeSet::new();
        for candidate in candidates {
            let mut edits = Vec::new();
            for index in 0..self.findings.len() {
                let Some(fix) = &self.findings[index].fix else { continue };
                if !fix.edits.iter().all(|edit| inside(candidate.span, edit.span)) {
                    continue;
                }
                edits.extend(fix.edits.iter().cloned());
                let keeps_quote_report = self.findings[index].code.as_deref() == Some(VAR_REF) && self.findings[index].message.starts_with("use braces and double quotes");
                self.findings[index].fix = None;
                if !keeps_quote_report {
                    dropped.insert(index);
                }
            }
            dropped.extend(self.operand_owned.iter().copied().filter(|index| inside(candidate.span, self.findings[*index].span)));
            edits.sort_by_key(|edit| edit.span);
            let mut replacement = String::from("\"");
            let mut cursor = candidate.span.start;
            for edit in &edits {
                replacement.push_str(&self.text[cursor..edit.span.start]);
                replacement.push_str(&edit.replacement);
                cursor = edit.span.end;
            }
            replacement.push_str(&self.text[cursor..candidate.span.end]);
            replacement.push('"');
            let fix = local_edit(candidate.code, candidate.span, replacement);
            self.findings.push(Finding {
                rule: "sh-structure".to_owned(),
                code: Some(candidate.code.to_owned()),
                severity: Severity::Warning,
                message: candidate.message.to_owned(),
                span: candidate.span,
                fix: Some(fix),
            });
        }
        for index in dropped.iter().rev() {
            self.findings.remove(*index);
        }
    }

    fn function(&mut self, node: &Value, top_level: bool) -> Result<()> {
        let keyword = node["RsrvWord"].as_bool() == Some(true);
        let parens = node["Parens"].as_bool() == Some(true);
        if keyword && parens {
            return Ok(());
        }
        let header = node_span(&node["Name"], self.text)?;
        let safe = self.explicit_bash && self.dialect == syntax::Dialect::Bash && top_level && keyword;
        let fix = if safe { function_edit(node, self.text, header) } else { None };
        self.push("sh-structure", "sh-function-def", "use function name() for function declarations", header, fix);
        Ok(())
    }

    fn report(&mut self, family: &str, code: &str, message: &str, node: &Value) -> Result<()> {
        let span = node_span(node, self.text)?;
        self.push(family, code, message, span, None);
        Ok(())
    }

    fn push(&mut self, family: &str, code: &str, message: &str, span: Span, fix: Option<Fix>) {
        self.findings.push(Finding {
            rule: family.to_owned(),
            code: Some(code.to_owned()),
            severity: Severity::Warning,
            message: message.to_owned(),
            span,
            fix,
        });
    }
}

struct Frame {
    code: &'static str,
    captures: Vec<usize>,
    in_function: bool,
}

impl Frame {
    fn new(mut statements: &[Value], in_function: bool) -> Self {
        let (code, keyword, prefix) = if in_function {
            ("sh-function-args", "local", "arg_")
        } else {
            ("sh-script-args", "readonly", "ARG_")
        };
        if !in_function && let Some((first, rest)) = statements.split_first() {
            let cmd = &first["Cmd"];
            if syntax::type_of(cmd) == Some("CallExpr") && builtin_call(syntax::items(cmd, "Args")).0 == Some("set") {
                statements = rest;
            }
        }
        let mut captures = Vec::new();
        let mut previous = 0;
        for statement in statements {
            let Some((index, offset)) = capture(statement, keyword, prefix) else { break };
            if index <= previous {
                break;
            }
            previous = index;
            captures.push(offset);
        }
        Self { code, captures, in_function }
    }
}

fn capture(statement: &Value, keyword: &str, prefix: &str) -> Option<(usize, usize)> {
    let cmd = &statement["Cmd"];
    if syntax::type_of(cmd) != Some("DeclClause") || cmd["Variant"]["Value"].as_str() != Some(keyword) || !syntax::items(statement, "Redirs").is_empty() {
        return None;
    }
    let [declaration] = syntax::items(cmd, "Args") else { return None };
    let name = declaration["Name"]["Value"].as_str()?.strip_prefix(prefix)?;
    if name.is_empty() || name.starts_with('_') || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        return None;
    }
    let [part] = syntax::items(&declaration["Value"], "Parts") else { return None };
    let param = if syntax::type_of(part) == Some("DblQuoted") {
        let [param] = syntax::items(part, "Parts") else { return None };
        param
    } else {
        part
    };
    if syntax::type_of(param) != Some("ParamExp") {
        return None;
    }
    let index = positional_index(param)?;
    if let Some(position) = name.strip_prefix(['P', 'p']).and_then(decimal_index)
        && position != index
    {
        return None;
    }
    Some((index, syntax::offset(param, "Pos")?))
}

fn is_scalar_assignment(node: &Value) -> bool {
    // shfmt 的赋值节点没有 Type, 以 Name 区分声明选项, 以 Array 区分数组字面量;
    node.get("Type").is_none_or(|kind| kind.as_str() == Some("Assign")) && node["Name"]["Value"].is_string() && node["Array"].is_null()
}

fn param_value(node: &Value) -> Option<&str> {
    node["Param"]["Value"].as_str()
}

fn array_expansion(node: &Value) -> bool {
    if !param_value(node).is_some_and(is_identifier) {
        return false;
    }
    let [part] = syntax::items(&node["Index"], "Parts") else { return false };
    syntax::type_of(part) == Some("Lit") && matches!(part["Value"].as_str(), Some("@" | "*"))
}

fn short_array_expansion(node: &Value, text: &str) -> bool {
    if node["Short"].as_bool() != Some(true) || !param_value(node).is_some_and(is_identifier) {
        return false;
    }
    let Some(end) = syntax::offset(node, "End") else { return false };
    text.get(end..).is_some_and(|suffix| suffix.starts_with("[@]") || suffix.starts_with("[*]"))
}

fn naked_local_name(statement: &Value) -> Option<&str> {
    let cmd = &statement["Cmd"];
    if syntax::type_of(cmd) != Some("DeclClause") || cmd["Variant"]["Value"].as_str() != Some("local") || !syntax::items(statement, "Redirs").is_empty() {
        return None;
    }
    let [declaration] = syntax::items(cmd, "Args") else { return None };
    if declaration["Naked"].as_bool() != Some(true) || !declaration["Value"].is_null() || !declaration["Index"].is_null() || declaration["Append"].as_bool() == Some(true) {
        return None;
    }
    let name = declaration["Name"]["Value"].as_str()?;
    is_identifier(name).then_some(name)
}

fn plain_assignment_name(statement: &Value) -> Option<&str> {
    if !syntax::items(statement, "Redirs").is_empty() {
        return None;
    }
    let cmd = &statement["Cmd"];
    if syntax::type_of(cmd) != Some("CallExpr") || !syntax::items(cmd, "Args").is_empty() {
        return None;
    }
    let [assignment] = syntax::items(cmd, "Assigns") else { return None };
    if !assignment["Index"].is_null() || assignment["Append"].as_bool() == Some(true) || assignment["Array"].is_object() || assignment["Naked"].as_bool() == Some(true) {
        return None;
    }
    let name = assignment["Name"]["Value"].as_str()?;
    is_identifier(name).then_some(name)
}

fn is_jump_call(node: &Value) -> bool {
    let (name, _) = builtin_call(syntax::items(node, "Args"));
    matches!(name, Some("exit" | "return" | "break" | "continue"))
}

fn positional_index(node: &Value) -> Option<usize> {
    decimal_index(param_value(node)?).filter(|index| *index > 0)
}

fn decimal_index(text: &str) -> Option<usize> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn builtin_call(arguments: &[Value]) -> (Option<&str>, &[Value]) {
    let [command, tail @ ..] = arguments else { return (None, &[]) };
    let name = syntax::literal_word(command);
    if matches!(name, Some("builtin" | "command")) {
        let tail = if tail.first().and_then(syntax::literal_word) == Some("--") { &tail[1..] } else { tail };
        if let [builtin, tail @ ..] = tail {
            return (syntax::literal_word(builtin), tail);
        }
    }
    (name, tail)
}

#[derive(Default)]
struct SetMode {
    positional: bool,
    xtrace: bool,
}

fn set_mode(mut arguments: &[Value], dialect: syntax::Dialect) -> SetMode {
    let mut mode = SetMode::default();
    while let [argument, rest @ ..] = arguments {
        let Some(word) = syntax::literal_word(argument) else { break };
        if word == "--" {
            mode.positional = true;
            break;
        }
        if word == "-" {
            mode.positional = !rest.is_empty();
            break;
        }
        let Some(flags) = word.strip_prefix(['-', '+']) else {
            mode.positional = true;
            break;
        };
        arguments = rest;
        if dialect != syntax::Dialect::Bash {
            break;
        }
        let short = flags.strip_suffix('o').unwrap_or(flags);
        if !short.bytes().all(|b| b"abefhkmnptuvxBCEHPT".contains(&b)) {
            break;
        }
        mode.xtrace |= short.contains('x');
        if short.len() != flags.len() {
            let [name, rest @ ..] = arguments else { break };
            let Some(name) = syntax::literal_word(name) else { break };
            if !name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') {
                break;
            }
            mode.xtrace |= name == "xtrace";
            arguments = rest;
        }
    }
    mode
}

fn collect_heredoc_ranges(node: &Value, ranges: &mut Vec<(u64, u64)>) {
    match node {
        Value::Array(values) => {
            for value in values {
                collect_heredoc_ranges(value, ranges);
            }
        }
        Value::Object(object) => {
            if matches!(node["Op"].as_str(), Some("<<" | "<<-"))
                && node["Word"].is_object()
                && let Some(start) = syntax::line(node, "OpPos")
            {
                let end = syntax::line(node, "ClosePos").filter(|&line| line >= start).unwrap_or(u64::MAX);
                ranges.push((start, end));
            }
            for child in object.values() {
                collect_heredoc_ranges(child, ranges);
            }
        }
        _ => {}
    }
}

fn array_element_indent<'a>(elements: &[Value], text: &'a str, closer_indent: &str) -> Option<Cow<'a, str>> {
    let mut indent = None;
    let mut previous_line = 0;
    for element in elements {
        let line = syntax::line(element, "Pos")?;
        if line == previous_line {
            continue;
        }
        previous_line = line;
        let prefix = text.get(..syntax::offset(element, "Pos")?)?.rsplit('\n').next()?;
        if !prefix.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
            continue;
        }
        match indent {
            None => indent = Some(prefix),
            Some(existing) if existing == prefix => {}
            Some(_) => return None,
        }
    }
    Some(indent.map_or_else(|| Cow::Owned(format!("{closer_indent}    ")), Cow::Borrowed))
}

fn statement_indent<'a>(assignment: &Value, text: &'a str) -> Option<&'a str> {
    let line = text.get(..syntax::offset(assignment, "Pos")?)?.rsplit('\n').next()?;
    let end = line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
    Some(&line[..end])
}

fn is_shellcheck_directive(node: &Value) -> bool {
    if !node["Hash"].is_object() {
        return false;
    }
    let Some(comment) = node["Text"].as_str() else { return false };
    let mut words = comment.split_ascii_whitespace();
    words.next() == Some("shellcheck") && words.any(|word| word.starts_with("disable=") || word.starts_with("enable="))
}

fn assignment_data_span(node: &Value, text: &str) -> Result<Span> {
    let span = node_span(node, text)?;
    // shfmt 的值节点可能把 CRLF 的 CR 算进字节范围;
    if text[span.start..span.end].ends_with('\r') && text[span.end..].starts_with('\n') {
        return Ok(Span::new(span.start, span.end - 1));
    }
    Ok(span)
}

struct VariableReference<'a> {
    name: &'a str,
    span: Span,
    short: bool,
}

impl<'a> VariableReference<'a> {
    fn from_node(node: &'a Value, text: &str) -> Result<Option<Self>> {
        let Some(name) = param_value(node).filter(|name| is_identifier(name) || decimal_index(name).is_some()) else {
            return Ok(None);
        };
        let span = assignment_data_span(node, text)?;
        Ok(Some(Self { name, span, short: node["Short"].as_bool() == Some(true) }))
    }

    fn plain(&self, text: &str) -> bool {
        let source = &text[self.span.start..self.span.end];
        if self.short {
            source.strip_prefix('$') == Some(self.name)
        } else {
            source.strip_prefix("${").and_then(|word| word.strip_suffix('}')) == Some(self.name)
        }
    }

    fn fix(&self, quote: bool) -> Fix {
        let name = self.name;
        let replacement = if quote { format!("\"${{{name}}}\"") } else { format!("${{{name}}}") };
        local_edit(VAR_REF, self.span, replacement)
    }
}

fn zsh_reference_suffix(mut remaining: &str, numeric_short: bool) -> bool {
    // shfmt 3.15 把 Zsh 的 :h 等后缀留在参数节点外, 续行符不隔开后缀;
    while let Some(suffix) = remaining.strip_prefix("\\\n").or_else(|| remaining.strip_prefix("\\\r\n")) {
        remaining = suffix;
    }
    remaining.starts_with(':') || (numeric_short && remaining.bytes().next().is_some_and(|byte| byte.is_ascii_digit()))
}

fn is_identifier(name: &str) -> bool {
    let mut characters = name.bytes();
    characters.next().is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_') && characters.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn is_plain_data(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|character| character.is_alphanumeric() || "_./:+,%-@".contains(character))
}

fn local_edit(code: &str, span: Span, replacement: String) -> Fix {
    Fix {
        edits: vec![TextEdit { span, replacement }],
        scope: FixScope::Local,
        safety: FixSafety::Safe,
        codes: vec![code.to_owned()],
    }
}

fn function_edit(node: &Value, text: &str, name: Span) -> Option<Fix> {
    let start = syntax::offset(node, "Pos")?;
    let body = &node["Body"];
    if syntax::type_of(&body["Cmd"]) != Some("Block") {
        return None;
    }
    let open = syntax::offset(body, "Pos")?;
    let prefix = text.get(start..name.start)?.strip_prefix("function")?;
    let suffix = text.get(name.end..open)?;
    let identifier = text.get(name.start..name.end)?;
    if !is_identifier(identifier) || prefix.is_empty() || suffix.is_empty() || !prefix.bytes().chain(suffix.bytes()).all(|b| matches!(b, b' ' | b'\t')) || text.as_bytes().get(open) != Some(&b'{') {
        return None;
    }
    Some(local_edit("sh-function-def", Span::empty(name.end), "()".to_owned()))
}

fn node_span(node: &Value, text: &str) -> Result<Span> {
    let span = syntax::offset(node, "Pos").zip(syntax::offset(node, "End"));
    match span {
        Some((start, end)) if start <= end && text.is_char_boundary(start) && text.is_char_boundary(end) => Ok(Span::new(start, end)),
        _ => Err(Error::Unsupported("shfmt returned an invalid source span".to_owned())),
    }
}
