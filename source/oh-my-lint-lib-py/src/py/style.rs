//! 表达式, 命名, 类型与模型规则;

use std::collections::{HashMap, HashSet};

use oh_my_lint_lib_core::model::Finding;
use ruff_python_ast::visitor::{Visitor, walk_comprehension, walk_expr, walk_parameter, walk_stmt};
use ruff_python_ast::{Alias, Comprehension, Decorator, Expr, ExprCall, Parameter, Parameters, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::context::Context;
use super::rules::{error, warning};

const CONTAINER_SUFFIXES: [&str; 2] = ["_list", "_dict"];
const ABBREVIATION_WORDS: [&str; 18] = [
    "res", "resp", "req", "args", "kwargs", "params", "cls", "fs", "ps", "s", "obj", "data", "info", "tmp", "item", "docs", "deps", "stats",
];
const PLURAL_ENDING_EXCEPTIONS: [&str; 5] = ["ss", "us", "is", "ics", "ness"];
const PLURAL_WORD_EXCEPTIONS: [&str; 15] = [
    "series", "species", "news", "status", "process", "address", "class", "analysis", "basis", "axis", "alias", "canvas", "bias", "gas", "lens",
];

pub(crate) fn check(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    check_privacy(&context.module.body, &mut findings);
    let signatures = Signatures::collect(&context.module.body);
    let mut visitor = StyleVisitor {
        findings,
        function_stack: Vec::new(),
        class_depth: 0,
        class_stack: Vec::new(),
        signatures,
        seen_naming: HashSet::new(),
    };
    visitor.visit_body(&context.module.body);
    visitor.findings
}

#[derive(Default)]
struct Signatures {
    functions: HashMap<String, Vec<String>>,
    methods: HashMap<String, HashMap<String, Vec<String>>>,
}

impl Signatures {
    fn collect(body: &[Stmt]) -> Self {
        let mut signatures = Self::default();
        for stmt in body {
            match stmt {
                Stmt::FunctionDef(function) => {
                    signatures.functions.insert(function.name.as_str().to_owned(), parameter_order(&function.parameters));
                }
                Stmt::ClassDef(class_def) => {
                    let mut methods = HashMap::new();
                    for member in &class_def.body {
                        if let Stmt::FunctionDef(function) = member {
                            methods.insert(function.name.as_str().to_owned(), parameter_order(&function.parameters));
                        }
                    }
                    signatures.methods.insert(class_def.name.as_str().to_owned(), methods);
                }
                _ => {}
            }
        }
        signatures
    }

    fn lookup(&self, call: &ExprCall, class_stack: &[String]) -> Option<&[String]> {
        match call.func.as_ref() {
            Expr::Name(name) => self.functions.get(name.id.as_str()).map(Vec::as_slice),
            Expr::Attribute(attribute) => {
                let Expr::Name(owner) = attribute.value.as_ref() else {
                    return None;
                };
                if owner.id.as_str() != "self" && owner.id.as_str() != "cls" {
                    return None;
                }
                let class_name = class_stack.last()?;
                self.methods.get(class_name)?.get(attribute.attr.as_str()).map(Vec::as_slice)
            }
            _ => None,
        }
    }
}

fn parameter_order(parameters: &Parameters) -> Vec<String> {
    parameters.iter().map(|parameter| parameter.name().as_str().to_owned()).collect()
}

struct StyleVisitor {
    findings: Vec<Finding>,
    function_stack: Vec<bool>,
    class_depth: usize,
    class_stack: Vec<String>,
    signatures: Signatures,
    seen_naming: HashSet<TextRange>,
}

impl StyleVisitor {
    fn check_function_signature(&mut self, function: &ruff_python_ast::StmtFunctionDef) {
        for parameter in function.parameters.iter() {
            if matches!(parameter.name().as_str(), "self" | "cls") {
                continue;
            }
            if parameter.annotation().is_none() {
                self.findings.push(warning(
                    "py-type-hints",
                    format!("parameter `{}` must have a type annotation", parameter.name().as_str()),
                    parameter.as_parameter().range,
                ));
            }
        }
        if function.returns.is_none() {
            if has_value_return(&function.body) {
                self.findings.push(warning("py-type-hints", "function must declare a return type annotation", function.range));
            } else {
                self.findings.push(warning("py-no-return-none", "function with no return value must declare `-> None`", function.range));
            }
        }
    }

    fn skips_class_fields(&self) -> bool {
        self.class_depth > 0 && self.function_stack.is_empty()
    }

    fn check_binding(&mut self, name: &str, range: TextRange) {
        if self.seen_naming.contains(&range) {
            return;
        }
        let Some(message) = naming_violation(name) else {
            return;
        };
        self.seen_naming.insert(range);
        self.findings.push(warning("py-naming-vocabulary", message, range));
    }

    fn check_target(&mut self, expr: &Expr) {
        match expr {
            Expr::Name(name) => self.check_binding(name.id.as_str(), name.range),
            Expr::Tuple(tuple) => {
                for element in &tuple.elts {
                    self.check_target(element);
                }
            }
            Expr::List(list) => {
                for element in &list.elts {
                    self.check_target(element);
                }
            }
            Expr::Starred(starred) => self.check_target(&starred.value),
            _ => {}
        }
    }

    fn print_is_exempt(&self) -> bool {
        match self.function_stack.last() {
            None => true,
            Some(&exempt) => exempt,
        }
    }

    fn check_dataclass_decorator(&mut self, decorator: &Decorator) {
        let expression = &decorator.expression;
        let is_dataclass = match expression {
            Expr::Name(name) => name.id.as_str() == "dataclass",
            Expr::Attribute(attribute) => attribute.attr.as_str() == "dataclass",
            Expr::Call(call) => is_dataclass_callee(&call.func),
            _ => false,
        };
        if !is_dataclass {
            return;
        }
        let is_frozen = match expression {
            Expr::Call(call) => call
                .arguments
                .keywords
                .iter()
                .any(|keyword| keyword.arg.as_ref().is_some_and(|arg| arg.as_str() == "frozen") && matches!(&keyword.value, Expr::BooleanLiteral(boolean) if boolean.value)),
            _ => false,
        };
        if !is_frozen {
            self.findings
                .push(warning("py-data-models", "use @dataclass(frozen=True) for internal value objects", decorator.range()));
        }
    }
}

impl<'a> Visitor<'a> for StyleVisitor {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(function) => {
                self.check_function_signature(function);
                for decorator in &function.decorator_list {
                    self.visit_decorator(decorator);
                }
                if let Some(type_params) = function.type_params.as_deref() {
                    self.visit_type_params(type_params);
                }
                self.visit_parameters(&function.parameters);
                if let Some(returns) = function.returns.as_deref() {
                    self.visit_annotation(returns);
                }
                let exempt = function.name.as_str() == "main" && self.function_stack.is_empty() && self.class_depth == 0;
                self.function_stack.push(exempt);
                self.visit_body(&function.body);
                self.function_stack.pop();
            }
            Stmt::ClassDef(class_def) => {
                for decorator in &class_def.decorator_list {
                    self.check_dataclass_decorator(decorator);
                }
                self.class_depth += 1;
                self.class_stack.push(class_def.name.as_str().to_owned());
                walk_stmt(self, stmt);
                self.class_stack.pop();
                self.class_depth -= 1;
            }
            Stmt::Raise(raise) => {
                if let Some(exc) = raise.exc.as_deref() {
                    let missing_message = match exc {
                        Expr::Call(call) => call.arguments.args.is_empty() && call.arguments.keywords.is_empty(),
                        Expr::Name(name) => name.id.as_str().chars().next().is_some_and(|first| first.is_ascii_uppercase()),
                        _ => false,
                    };
                    if missing_message {
                        self.findings.push(warning("py-raise-messages", "construct the exception with a diagnostic message", exc.range()));
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::Assign(assign) => {
                if !self.skips_class_fields() {
                    for target in &assign.targets {
                        self.check_target(target);
                    }
                }
                if let Expr::Call(call) = assign.value.as_ref()
                    && is_typevar_callee(&call.func)
                {
                    for target in &assign.targets {
                        if let Expr::Name(name) = target
                            && !typevar_name_allowed(name.id.as_str())
                        {
                            self.findings
                                .push(warning("py-typing-name-casing", "TypeVar name must be T, KeyT, ValueT, or a private _T form", name.range));
                        }
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::AnnAssign(assign) => {
                if !self.skips_class_fields() {
                    self.check_target(&assign.target);
                }
                walk_stmt(self, stmt);
            }
            Stmt::For(for_stmt) => {
                if !self.skips_class_fields() {
                    self.check_target(&for_stmt.target);
                }
                walk_stmt(self, stmt);
            }
            Stmt::With(with_stmt) => {
                if !self.skips_class_fields() {
                    for item in &with_stmt.items {
                        if let Some(optional_vars) = item.optional_vars.as_deref() {
                            self.check_target(optional_vars);
                        }
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::TypeAlias(type_alias) => {
                if let Expr::Name(name) = type_alias.name.as_ref()
                    && !type_alias_name_allowed(name.id.as_str())
                {
                    self.findings.push(warning("py-typing-name-casing", "type alias name must use CapWords", name.range));
                }
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Compare(compare) => {
                if compare.ops.len() > 1 {
                    self.findings
                        .push(error("py-no-chained-comparison", "avoid chained comparison; write explicit and comparisons", expr.range()));
                }
            }
            Expr::Call(call) => {
                let has_positional = call.arguments.args.iter().any(|arg| !arg.is_starred_expr());
                let has_named_keyword = call.arguments.keywords.iter().any(|keyword| keyword.arg.is_some());
                if has_positional && has_named_keyword {
                    self.findings
                        .push(warning("py-call-style", "do not mix positional and keyword arguments; use one call style", expr.range()));
                } else if has_named_keyword
                    && let Some(signature) = self.signatures.lookup(call, &self.class_stack)
                    && keywords_out_of_order(call, signature)
                {
                    self.findings.push(warning("py-call-style", "keep keyword arguments in signature order", expr.range()));
                }
                if is_print_callee(&call.func) && !self.print_is_exempt() {
                    self.findings.push(warning("py-logging", "use logging instead of print in library logic", expr.range()));
                }
            }
            Expr::Named(named) => {
                self.check_target(&named.target);
            }
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.check_binding(parameter.name.as_str(), parameter.range());
        walk_parameter(self, parameter);
    }

    fn visit_comprehension(&mut self, comprehension: &'a Comprehension) {
        self.check_target(&comprehension.target);
        walk_comprehension(self, comprehension);
    }

    fn visit_alias(&mut self, alias: &'a Alias) {
        if alias.asname.is_some() {
            self.findings.push(warning("py-no-import-aliases", "do not alias imported names; use the original name", alias.range()));
        }
    }
}

#[derive(Default)]
struct ValueReturnVisitor {
    found: bool,
}

impl<'a> Visitor<'a> for ValueReturnVisitor {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found {
            return;
        }
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Return(return_stmt) => {
                if let Some(value) = return_stmt.value.as_deref()
                    && !matches!(value, Expr::NoneLiteral(_))
                {
                    self.found = true;
                }
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_)) {
            self.found = true;
            return;
        }
        walk_expr(self, expr);
    }
}

fn has_value_return(body: &[Stmt]) -> bool {
    let mut visitor = ValueReturnVisitor::default();
    visitor.visit_body(body);
    visitor.found
}

fn keywords_out_of_order(call: &ExprCall, signature: &[String]) -> bool {
    let mut previous = None;
    for keyword in &call.arguments.keywords {
        let Some(argument) = keyword.arg.as_ref() else {
            continue;
        };
        let Some(position) = signature.iter().position(|parameter| parameter == argument.as_str()) else {
            return false;
        };
        if previous.is_some_and(|previous| position <= previous) {
            return true;
        }
        previous = Some(position);
    }
    false
}

fn is_abbreviation(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let last = lower.rsplit('_').next().unwrap_or(lower.as_str());
    ABBREVIATION_WORDS.contains(&last)
}

fn naming_violation(name: &str) -> Option<&'static str> {
    if name.chars().all(|character| character == '_') {
        return None;
    }
    if name.starts_with("__") && name.ends_with("__") {
        return None;
    }
    let mut base = name;
    for suffix in CONTAINER_SUFFIXES {
        if let Some(stripped) = name.strip_suffix(suffix) {
            base = stripped;
            break;
        }
    }
    if is_abbreviation(name) || is_abbreviation(base) {
        return None;
    }
    let lower = base.to_ascii_lowercase();
    if lower.ends_with('s') && !PLURAL_ENDING_EXCEPTIONS.iter().any(|suffix| lower.ends_with(suffix)) && !PLURAL_WORD_EXCEPTIONS.contains(&lower.as_str()) {
        return Some("plural name; use a singular noun plus `_list` or `_dict`");
    }
    None
}

fn type_alias_name_allowed(name: &str) -> bool {
    let stripped = name.trim_start_matches('_');
    let mut characters = stripped.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    first.is_ascii_uppercase() && characters.all(|character| character.is_ascii_alphanumeric())
}

fn typevar_name_allowed(name: &str) -> bool {
    let stripped = name.strip_prefix('_').unwrap_or(name);
    let characters: Vec<char> = stripped.chars().collect();
    let Some(&first) = characters.first() else {
        return false;
    };
    if characters.len() == 1 {
        return first.is_ascii_uppercase();
    }
    first.is_ascii_uppercase() && characters.last() == Some(&'T') && characters.iter().all(|character| character.is_ascii_alphanumeric())
}

fn is_typevar_callee(func: &Expr) -> bool {
    match func {
        Expr::Name(name) => name.id.as_str() == "TypeVar",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "TypeVar",
        _ => false,
    }
}

fn is_dataclass_callee(func: &Expr) -> bool {
    match func {
        Expr::Name(name) => name.id.as_str() == "dataclass",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "dataclass",
        _ => false,
    }
}

fn is_print_callee(func: &Expr) -> bool {
    match func {
        Expr::Name(name) => name.id.as_str() == "print",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "print" && matches!(attribute.value.as_ref(), Expr::Name(owner) if owner.id.as_str() == "builtins"),
        _ => false,
    }
}

fn check_privacy(body: &[Stmt], findings: &mut Vec<Finding>) {
    for stmt in body {
        match stmt {
            Stmt::FunctionDef(function) => check_private_name(function.name.as_str(), function.name.range, findings),
            Stmt::ClassDef(class_def) => {
                check_private_name(class_def.name.as_str(), class_def.name.range, findings);
                check_privacy(&class_def.body, findings);
            }
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    if let Expr::Name(name) = target {
                        check_private_name(name.id.as_str(), name.range, findings);
                    }
                }
            }
            Stmt::AnnAssign(assign) => {
                if let Expr::Name(name) = assign.target.as_ref() {
                    check_private_name(name.id.as_str(), name.range, findings);
                }
            }
            _ => {}
        }
    }
}

fn check_private_name(name: &str, range: TextRange, findings: &mut Vec<Finding>) {
    if name.starts_with("__") && !name.ends_with("__") {
        findings.push(warning("py-privacy", "use single-underscore privacy instead of double-underscore name mangling", range));
    }
}

#[cfg(test)]
mod tests {
    use oh_my_lint_lib_core::model::{Finding, Severity};
    use std::path::Path;
    fn findings(source: &str, code: &str) -> Vec<Finding> {
        crate::py::analyze(Path::new("sample.py"), source, &crate::py::Options::default())
            .expect("source parses")
            .findings
            .into_iter()
            .map(|located| located.finding)
            .filter(|finding| finding.code.as_deref() == Some(code))
            .collect()
    }
    #[test]
    fn chained_comparison_is_an_error_and_explicit_and_is_allowed() {
        let chained = "if 0 <= index < len(item_list):\n    pass\n";
        let matched = findings(chained, "py-no-chained-comparison");
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].severity, Severity::Error);
        let allowed = "if 0 <= index and index < len(item_list):\n    pass\n";
        assert!(findings(allowed, "py-no-chained-comparison").is_empty());
    }
    #[test]
    fn call_style_rejects_mixed_arguments_and_allows_single_style_or_variadic() {
        let mixed = "result = compute(1, scale=2)\n";
        assert_eq!(findings(mixed, "py-call-style").len(), 1);
        let allowed = "first = compute(1, 2)\nsecond = compute(first=1, second=2)\nthird = compute(*args, **kwargs)\nfourth = compute(*args, scale=2)\n";
        assert!(findings(allowed, "py-call-style").is_empty());
    }
    #[test]
    fn function_signatures_require_complete_annotations() {
        let missing = "def load(user_id):\n    return user_id\n";
        assert_eq!(findings(missing, "py-type-hints").len(), 2);
        let complete = "def load(user_id: int) -> int:\n    return user_id\n";
        assert!(findings(complete, "py-type-hints").is_empty());
        let variadic = "def load(*arg_tuple, **keyword_dict) -> None:\n    pass\n";
        assert_eq!(findings(variadic, "py-type-hints").len(), 2);
        let variadic_complete = "def load(*arg_tuple: Any, **keyword_dict: Any) -> None:\n    pass\n";
        assert!(findings(variadic_complete, "py-type-hints").is_empty());
        let method = "class Store:\n    def __init__(self, value: int) -> None:\n        self.value = value\n";
        assert!(findings(method, "py-type-hints").is_empty());
        let lambda = "handler = lambda value: value\n";
        assert!(findings(lambda, "py-type-hints").is_empty());
    }
    #[test]
    fn no_return_none_requires_explicit_none_annotation() {
        let missing = "def load():\n    pass\n";
        assert_eq!(findings(missing, "py-no-return-none").len(), 1);
        let explicit = "def load() -> None:\n    pass\n";
        assert!(findings(explicit, "py-no-return-none").is_empty());
        let returns_none = "def load():\n    return None\n";
        assert_eq!(findings(returns_none, "py-no-return-none").len(), 1);
        let returns_value = "def load():\n    return 1\n";
        assert!(findings(returns_value, "py-no-return-none").is_empty());
        assert_eq!(findings(returns_value, "py-type-hints").len(), 1);
        let nested = "def outer():\n    def inner() -> None:\n        pass\n";
        assert_eq!(findings(nested, "py-no-return-none").len(), 1);
        let async_missing = "async def load():\n    pass\n";
        assert_eq!(findings(async_missing, "py-no-return-none").len(), 1);
        let init_missing = "class Store:\n    def __init__(self, value: int):\n        self.value = value\n";
        assert_eq!(findings(init_missing, "py-no-return-none").len(), 1);
        let generator = "def load():\n    yield 1\n";
        assert_eq!(findings(generator, "py-type-hints").len(), 1);
        assert!(findings(generator, "py-no-return-none").is_empty());
    }
    #[test]
    fn call_style_checks_keyword_order_for_same_module_signatures() {
        let source = concat!(
            "def save(user_id: int, name: str) -> None:\n    pass\n",
            "save(user_id=1, name=\"a\")\n",
            "save(name=\"a\", user_id=1)\n",
            "class Store:\n    def save(self, user_id: int, name: str) -> None:\n        pass\n",
            "    def run(self) -> None:\n        self.save(name=\"a\", user_id=1)\n",
        );
        assert_eq!(findings(source, "py-call-style").len(), 2);
    }
    #[test]
    fn import_aliases_report_top_level_and_nested_imports() {
        let aliased = "import numpy as np\nfrom pathlib import Path as PPath\ndef load() -> None:\n    import json as json_codec\n";
        assert_eq!(findings(aliased, "py-no-import-aliases").len(), 3);
        let plain = "import numpy\nfrom pathlib import Path\ndef load() -> None:\n    import json\n";
        assert!(findings(plain, "py-no-import-aliases").is_empty());
    }
    #[test]
    fn naming_vocabulary_only_flags_plural_collections_for_list_or_dict_suffixes() {
        let allowed = concat!(
            "user_list = []\nuser_dict = {}\nres = 1\nreq = res\nobj = {}\nitem = 2\ndata = []\n",
            "e = 1\nx = e\ny = x\na = b = 1\ncls = type\nps = \"ps\"\nfs = {}\nargs = []\nkwargs = {}\nparams = {}\nsingle_params = {}\n",
        );
        assert!(findings(allowed, "py-naming-vocabulary").is_empty());
        let plural = "users = []\ngroups = {}\nvalues = []\nusers_list = []\n";
        let matched = findings(plural, "py-naming-vocabulary");
        assert_eq!(matched.len(), 4);
        assert!(matched.iter().all(|finding| finding.message.contains("`_list` or `_dict`")));
        let class_fields = "class Model:\n    users: list[int] = []\n    values: dict[str, int] = {}\n";
        assert!(findings(class_fields, "py-naming-vocabulary").is_empty());
    }
    #[test]
    fn naming_vocabulary_checks_parameters_lambdas_with_comprehensions_and_walrus() {
        let source = "def load(users):\n    handler = lambda values: values\n    with open(1) as rows:\n        return [values for values in users if (users := any_value)]\n";
        assert_eq!(findings(source, "py-naming-vocabulary").len(), 5);
    }
    #[test]
    fn privacy_allows_dunders_and_ignores_function_locals() {
        let allowed = "class Store:\n    def __init__(self) -> None:\n        __local = 1\n    __all__ = []\n";
        assert!(findings(allowed, "py-privacy").is_empty());
        let private = "class Store:\n    __cache: dict[str, str] = {}\n    def __hidden(self) -> None:\n        pass\n__secret = 1\n";
        assert_eq!(findings(private, "py-privacy").len(), 3);
    }
    #[test]
    fn raise_messages_flag_empty_calls_and_bare_classes_only() {
        let missing = "def load() -> int:\n    raise ValueError()\ndef fail() -> None:\n    raise RuntimeError\n";
        assert_eq!(findings(missing, "py-raise-messages").len(), 2);
        let allowed = concat!(
            "def load(status: str, exc: Exception) -> None:\n    if not status:\n        raise\n",
            "    if status == \"missing\":\n        raise exc\n    raise ValueError(\"bad status\")\n",
            "    raise ValueError(f\"unknown {status!r}\")\n",
        );
        assert!(findings(allowed, "py-raise-messages").is_empty());
    }
    #[test]
    fn data_models_require_frozen_true_including_nested_classes() {
        let mutable = concat!(
            "from dataclasses import dataclass\n@dataclass\nclass User:\n    name: str\n",
            "@dataclass()\nclass Pair:\n    pass\n@dataclass(frozen=False)\nclass Mutable:\n    pass\n",
            "@dataclass(frozen=flag)\nclass Dynamic:\n    name: str\n",
        );
        assert_eq!(findings(mutable, "py-data-models").len(), 4);
        let frozen = "from dataclasses import dataclass\n@dataclass(frozen=True)\nclass User:\n    name: str\n@dataclass(frozen=True)\nclass Pair:\n    pass\n";
        assert!(findings(frozen, "py-data-models").is_empty());
        let nested = "import dataclasses\n@dataclasses.dataclass\nclass Outer:\n    @dataclasses.dataclass(frozen=True)\n    class Inner:\n        pass\n";
        assert_eq!(findings(nested, "py-data-models").len(), 1);
    }
    #[test]
    fn logging_flags_helper_nested_and_method_prints_but_allows_top_level_and_main() {
        let flagged = concat!(
            "def load() -> None:\n    print(\"load\")\nclass Store:\n    def save(self) -> None:\n        print(\"save\")\n",
            "def main() -> None:\n    def inner() -> None:\n        print(\"inner\")\n    print(\"main\")\n",
        );
        assert_eq!(findings(flagged, "py-logging").len(), 3);
        let allowed = "print(\"top\")\ndef main() -> None:\n    print(\"main\")\n";
        assert!(findings(allowed, "py-logging").is_empty());
    }
    #[test]
    fn typing_name_casing_checks_pep695_aliases_and_typevars() {
        let allowed = "from typing import TypeVar\ntype UserId = int\nT = TypeVar(\"T\")\nKeyT = TypeVar(\"KeyT\")\n_T = TypeVar(\"_T\")\n";
        assert!(findings(allowed, "py-typing-name-casing").is_empty());
        let bad_aliases = "type user_id = int\ntype User_Id = int\n";
        assert_eq!(findings(bad_aliases, "py-typing-name-casing").len(), 2);
        let bad_typevar = "from typing import TypeVar\nkey_t = TypeVar(\"key_t\")\n";
        assert_eq!(findings(bad_typevar, "py-typing-name-casing").len(), 1);
    }
}
