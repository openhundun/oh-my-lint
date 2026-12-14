//! Shell 自有规则只分析实际语法节点, 不把字面数据当作程序;

use serde_json::Value;

use super::{command, syntax};
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Fix, FixSafety, FixScope, RuleDoc, Severity, TextEdit};
use oh_my_lint_lib_core::span::Span;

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
        code: "sh-no-shellcheck-disable",
        description: "Keep ShellCheck enable/disable directives out of script comments",
        applies_to: "Bash comments",
        when: "A ShellCheck directive in a shell comment enables or suppresses diagnostics.",
        layout: "Keep that decision in the project's host ShellCheck profile.",
        rationale: "A shared profile makes diagnostic exceptions visible in one place.",
        before: "# shellcheck disable=SC2155\nlocal value=\"$(read_config)\"",
        after: "local value=\"$(read_config)\"",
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
    let mut checker = Checker { text, dialect, explicit_bash, findings: Vec::new() };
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
        if let Some(object) = statement.as_object() {
            for (key, child) in object {
                checker.visit(child, &frame, key == "Cmd")?;
            }
        }
    }
    checker.visit(&root["Last"], &frame, false)?;
    checker.findings.sort_by(|left, right| (left.span, left.code.as_deref()).cmp(&(right.span, right.code.as_deref())));
    Ok(checker.findings)
}

struct Checker<'a> {
    text: &'a str,
    dialect: syntax::Dialect,
    explicit_bash: bool,
    findings: Vec<Finding>,
}

impl Checker<'_> {
    fn visit(&mut self, node: &Value, frame: &Frame, top_level: bool) -> Result<()> {
        match node {
            Value::Array(nodes) => {
                for node in nodes {
                    self.visit(node, frame, false)?;
                }
            }
            Value::Object(object) => {
                match syntax::type_of(node) {
                    Some("FuncDecl") => {
                        self.function(node, top_level)?;
                        let body = &node["Body"];
                        let frame = Frame::new(syntax::items(&body["Cmd"], "Stmts"), true);
                        return self.visit(body, &frame, false);
                    }
                    Some("ParamExp") => {
                        if matches!(param_value(node), Some("@" | "*")) {
                            self.report("sh-args", "sh-no-variadic-args", "avoid variadic positional parameters; capture fixed arguments by name", node)?;
                        } else if positional_index(node).is_some() && !syntax::offset(node, "Pos").is_some_and(|start| frame.captures.contains(&start)) {
                            self.report("sh-args", frame.code, "capture the fixed argument in a leading declaration before using it", node)?;
                        }
                    }
                    Some("DeclClause") => self.declarations(syntax::items(node, "Args"))?,
                    Some("CallExpr") => self.call(node)?,
                    _ if self.dialect == syntax::Dialect::Bash && is_shellcheck_directive(node) => {
                        self.report("sh-structure", "sh-no-shellcheck-disable", "keep ShellCheck enable/disable directives in the host profile", node)?;
                    }
                    _ => {}
                }
                for child in object.values() {
                    self.visit(child, frame, false)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn call(&mut self, node: &Value) -> Result<()> {
        let arguments = syntax::items(node, "Args");
        if arguments.is_empty() {
            return self.declarations(syntax::items(node, "Assigns"));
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
        Ok(())
    }

    fn declarations(&mut self, declarations: &[Value]) -> Result<()> {
        if let Some(extra) = declarations.iter().filter(|item| item["Name"]["Value"].is_string()).nth(1) {
            self.report("sh-structure", "sh-one-var-per-line", "declare or assign one variable per statement", extra)?;
        }
        Ok(())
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
        Self { code, captures }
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

fn param_value(node: &Value) -> Option<&str> {
    node["Param"]["Value"].as_str()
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

fn is_shellcheck_directive(node: &Value) -> bool {
    if !node["Hash"].is_object() {
        return false;
    }
    let Some(comment) = node["Text"].as_str() else { return false };
    let mut words = comment.split_ascii_whitespace();
    words.next() == Some("shellcheck") && words.any(|word| word.starts_with("disable=") || word.starts_with("enable="))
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
    let mut characters = identifier.bytes();
    if !characters.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !characters.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || prefix.is_empty()
        || suffix.is_empty()
        || !prefix.bytes().chain(suffix.bytes()).all(|b| matches!(b, b' ' | b'\t'))
        || text.as_bytes().get(open) != Some(&b'{')
    {
        return None;
    }
    Some(Fix {
        edits: vec![TextEdit { span: Span::empty(name.end), replacement: "()".to_owned() }],
        scope: FixScope::Local,
        safety: FixSafety::Safe,
        codes: vec!["sh-function-def".to_owned()],
    })
}

fn node_span(node: &Value, text: &str) -> Result<Span> {
    let span = syntax::offset(node, "Pos").zip(syntax::offset(node, "End"));
    match span {
        Some((start, end)) if start <= end && text.is_char_boundary(start) && text.is_char_boundary(end) => Ok(Span::new(start, end)),
        _ => Err(Error::Unsupported("shfmt returned an invalid source span".to_owned())),
    }
}
