//! Python 自有规则的静态元数据与执行入口;

use oh_my_lint_lib_core::model::{Finding, RuleDoc, Severity};

use super::context::{Context, finding};

/// `rules` 与 `explain` 共享的规则说明;
pub struct RuleFamily {
    pub id: &'static str,
    pub description: &'static str,
    pub codes: &'static [RuleDoc],
}

static STRING_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "py-multiline-boundary",
        description: "Put multiline string opening and closing delimiters on their own boundary lines",
        applies_to: "Python multiline triple-quoted string literals, including docstrings",
        when: "A multiline triple-quoted string has content sharing the opening delimiter line or content before the closing delimiter line.",
        layout: "Keep any assignment or prefix before the opening delimiter, start content on the next physical line, and put the closing delimiter on its own indented line.",
        rationale: "A stable top and bottom delimiter box makes multiline text boundaries visible without changing the string value.",
        before: "text = \"\"\"first\nsecond\n\"\"\"",
        after: "text = \"\"\"\nfirst\nsecond\n\"\"\"",
    },
    RuleDoc {
        code: "py-docstring-shape",
        description: "Use multiline box docstrings instead of single-line docstrings",
        applies_to: "Python module, class, and function docstrings",
        when: "A docstring occupies a single physical line, including a triple-quoted single-line docstring.",
        layout: "Write the opening delimiter alone, content below it, and the closing delimiter alone. Ruff D213/D209 cover parts of this shape; Python rules cover the rest.",
        rationale: "One docstring shape reduces visual re-parsing and makes documentation blocks uniform across modules.",
        before: "def load() -> None:\n    \"\"\"Load the file.\"\"\"",
        after: "def load() -> None:\n    \"\"\"\n    Load the file.\n    \"\"\"",
    },
    RuleDoc {
        code: "py-docstring-body",
        description: "Keep docstring prose in Markdown paragraph or section form",
        applies_to: "Python docstrings",
        when: "A docstring uses unsupported section labels, headings outside code fences, or mixes a leading paragraph with ## sections.",
        layout: "Use paragraphs, lists, tables, and fenced code blocks, or use ## sections only starting with the first non-empty body block; avoid Google/NumPy/Sphinx parameter sections.",
        rationale: "Markdown structure is the workspace documentation convention and keeps docstring prose searchable and readable.",
        before: "\"\"\"\nArgs:\n    name: user name\n\"\"\"",
        after: "\"\"\"\nLoad one user record by name.\n\n- `name` identifies the record\n\"\"\"",
    },
    RuleDoc {
        code: "py-docstring-placement",
        description: "Keep docstring placement consistent within one module",
        applies_to: "Python module, class, and function docstrings",
        when: "One module mixes class-level docstrings and function-level docstrings, or a docstring only repeats the definition name.",
        layout: "Choose either class-level docstrings with bare functions or function-level docstrings with bare classes; write only information that the definition name does not already carry.",
        rationale: "Consistent placement makes documentation predictable and sparse instead of duplicating every definition.",
        before: "class Store:\n    \"\"\"Store.\"\"\"\n\n    def load(self) -> None:\n        \"\"\"load\"\"\"",
        after: "class Store:\n    \"\"\"Load and query stored records.\"\"\"\n\n    def load(self) -> None:\n        ...",
    },
];

static COMMENT_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "py-comment-minimal",
        description: "Keep explanatory comments on their own lines and tool markers bare",
        applies_to: "Python comments and tool directives",
        when: "An explanatory comment trails code, or a noqa, type ignore, or pyright ignore directive carries trailing explanation text.",
        layout: "Put explanatory comments on the line above the code; allow only bare machine directives such as # noqa: CODE, # type: ignore[...], and # pyright: ignore[...].",
        rationale: "Trailing prose comments compete with code and tool directives must stay machine-readable and minimal.",
        before: "value = load()  # read config\nvalue = load()  # noqa: F841 because old path",
        after: "# read config before validation\nvalue = load()\nvalue = load()  # noqa: F841",
    },
    RuleDoc {
        code: "py-todo-markers",
        description: "Use only dated TODO markers and NOOP placeholders",
        applies_to: "Python comments",
        when: "A comment contains FIXME, XXX, HACK, or a TODO without the YYYY-MM-DD date and description form.",
        layout: "Write TODO(YYYY-MM-DD): description for deferred work; use NOOP next to an intentionally empty path.",
        rationale: "A small dated marker vocabulary keeps grep meaningful and deferred work actionable.",
        before: "# FIXME: later\n# TODO: handle empty input",
        after: "# TODO(2026-12-16): handle empty input",
    },
    RuleDoc {
        code: "py-no-lint-exemptions",
        description: "Reject blanket noqa directives",
        applies_to: "Python comments",
        when: "A comment uses bare # noqa without rule codes, or a file-level # ruff: noqa or # flake8: noqa directive.",
        layout: "Use only targeted # noqa: CODE directives on the specific line that cannot be changed; keep configuration exceptions out of files.",
        rationale: "Blanket exemptions hide new problems silently; targeted exemptions keep the reason and scope inspectable.",
        before: "# noqa\nvalue = load()",
        after: "value = load()  # noqa: F841",
    },
];

static STRUCTURE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "py-file-header",
        description: "Keep Python file headers UTF-8 LF and pair shebangs with executable bits",
        applies_to: "Python source files",
        when: "A file starts with a BOM, uses CRLF line endings, declares a coding cookie, has a noncanonical shebang, or has an unpaired shebang and executable bit.",
        layout: "Use UTF-8 without BOM, LF line endings, no coding cookie; reserve #!/usr/bin/env python3 and an executable bit for CLI scripts installed on PATH.",
        rationale: "One encoding and line-ending convention avoids invisible bytes and keeps executable files self-describing.",
        before: "# -*- coding: utf-8 -*-\r\nprint('hi')",
        after: "from __future__ import annotations\n\nprint(\"hi\")",
    },
    RuleDoc {
        code: "py-future-annotations",
        description: "Start modules with from __future__ import annotations",
        applies_to: "Python modules with code statements",
        when: "A module lacks from __future__ import annotations or places it after another non-future statement.",
        layout: "Place the future import immediately after the module docstring, before all other imports.",
        rationale: "Uniform lazy annotation evaluation avoids forward-reference quoting and keeps module headers consistent.",
        before: "import os\nfrom __future__ import annotations",
        after: "from __future__ import annotations\n\nimport os",
    },
    RuleDoc {
        code: "py-module-shape",
        description: "Order module sections and reject top-level side effects",
        applies_to: "Python module bodies",
        when: "Top-level sections appear out of the fixed order, executable statements appear outside the main guard, or a module constant does not use UPPER_SNAKE_CASE.",
        layout: "Order module docstring, future import, imports, __all__, UPPER_SNAKE constants, classes, then main and the __main__ guard; keep top-level code declarative.",
        rationale: "Importing a module should be cheap and pure; a fixed declaration order makes every module easy to scan.",
        before: "class Store:\n    pass\nimport os",
        after: "import os\n\n\nclass Store:\n    pass",
    },
    RuleDoc {
        code: "py-namespace-classes",
        description: "Keep module logic in namespace classes instead of bare top-level functions",
        applies_to: "Python module top-level functions",
        when: "A top-level function other than main is defined.",
        layout: "Move related logic into a namespace class using staticmethod or classmethod; keep only constants and main or the entry function at module top level.",
        rationale: "Class scope gives functions a clear owner and enforces grouping; report only because moving code is a structural human decision.",
        before: "def load(path: Path) -> str:\n    ...",
        after: "class Loader:\n    \"\"\"Load stored records.\"\"\"\n\n    @staticmethod\n    def load(path: Path) -> str:\n        ...",
    },
    RuleDoc {
        code: "py-script-entry",
        description: "Keep the __main__ guard thin and avoid manual sys.argv parsing",
        applies_to: "Python runnable scripts",
        when: "An if __name__ == \"__main__\" guard does not call main() directly, or code reads sys.argv manually.",
        layout: "End the script with if __name__ == \"__main__\": main(); define a thin main() that parses arguments and orchestrates calls.",
        rationale: "A thin entry point remains importable and testable, and argparse replaces manual argument indexing.",
        before: "if __name__ == \"__main__\":\n    run()\nif len(sys.argv) > 1: ...",
        after: "def main() -> None:\n    ...\n\n\nif __name__ == \"__main__\":\n    main()",
    },
    RuleDoc {
        code: "py-import-placement",
        description: "Keep imports at module top level unless a local import is deliberate",
        applies_to: "Python import statements",
        when: "An import statement appears inside a function, method, or class body, outside a module-level TYPE_CHECKING block.",
        layout: "Put ordinary imports at module top level; keep only expensive or optional imports local and explain why.",
        rationale: "Top-level imports make dependencies and load-time failures visible; report only so deliberate optional imports remain possible.",
        before: "def load() -> None:\n    import json",
        after: "import json\n\n\ndef load() -> None:\n    ...",
    },
    RuleDoc {
        code: "py-package-exports",
        description: "Keep __init__.py files as public re-export surfaces",
        applies_to: "Python package __init__.py files",
        when: "A package __init__.py contains implementation statements, lacks __all__ while exporting names, or imports * from a module.",
        layout: "Keep only a docstring, explicit re-export imports, and __all__ in __init__.py; Ruff RUF022 keeps __all__ sorted.",
        rationale: "An explicit package boundary documents the public API and keeps initialization cheap.",
        before: "from .store import *\n\n\ndef helper() -> None:\n    ...",
        after: "from .store import Store\n\n__all__ = [\"Store\"]",
    },
];

static STYLE_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "py-no-chained-comparison",
        description: "Avoid chained comparison expressions",
        applies_to: "Python comparison expressions",
        when: "A comparison expression has more than one comparison operator, such as a < b < c.",
        layout: "Write explicit comparisons joined with and; parenthesize when needed. Report only because expanding chained comparisons can evaluate the middle expression twice.",
        rationale: "Chained comparisons hide single evaluation of the middle operand and are harder to translate into explicit conditions.",
        before: "if 0 <= index < len(item_list): ...",
        after: "if 0 <= index and index < len(item_list): ...",
    },
    RuleDoc {
        code: "py-call-style",
        description: "Do not mix positional and keyword arguments in one call",
        applies_to: "Python call expressions",
        when: "One call contains both positional arguments and named keyword arguments, or keyword arguments follow a different order than a same-module definition signature.",
        layout: "Use all positional arguments or convert every argument to a named argument; keep keyword arguments in signature order.",
        rationale: "One call style reads top to bottom without mapping positional arguments at every use site.",
        before: "store.save(user_id, name=name)",
        after: "store.save(user_id=user_id, name=name)",
    },
    RuleDoc {
        code: "py-no-import-aliases",
        description: "Do not alias imported modules or names",
        applies_to: "Python import statements",
        when: "An import statement uses as to bind an alias, including ecosystem abbreviations such as np or pd.",
        layout: "Import the original module name and qualify references, or keep the original imported member name.",
        rationale: "Original names remain grep-friendly and avoid a per-file translation table; report only because renames are human decisions.",
        before: "import numpy as np",
        after: "import numpy",
    },
    RuleDoc {
        code: "py-naming-vocabulary",
        description: "Use singular nouns with _list or _dict suffixes for plural collections",
        applies_to: "Python local variables, parameters, and loop targets outside class field declarations",
        when: "A binding or parameter uses a plural name instead of a singular noun plus _list or _dict.",
        layout: "Rename plural collection bindings to singular noun plus _list or _dict; keep abbreviations and short names unchanged.",
        rationale: "The suffix makes collection shape explicit at every use; abbreviations stay readable and are not expanded.",
        before: "users = load_user_list()",
        after: "user_list = load_user_list()",
    },
    RuleDoc {
        code: "py-privacy",
        description: "Use single underscore privacy instead of double underscore name mangling",
        applies_to: "Python module-level and class-level member names",
        when: "A non-dunder member name starts with two underscores.",
        layout: "Use _name for private members; use __name only when subclass override protection is a deliberate requirement.",
        rationale: "Single underscore is the ecosystem convention; name mangling is a narrow inheritance tool rather than a privacy default.",
        before: "class Store:\n    __cache: dict[str, str] = {}",
        after: "class Store:\n    _cache: dict[str, str] = {}",
    },
    RuleDoc {
        code: "py-raise-messages",
        description: "Give explicit exception calls a diagnostic message",
        applies_to: "Python raise statements",
        when: "A raise constructs an exception with no diagnostic message, using an empty call or a bare exception class.",
        layout: "Construct the exception with a message at the raise site, using an f-string when values are needed.",
        rationale: "A raise is the hand-off to a human debugger; an empty constructor message loses the failing value.",
        before: "raise ValueError()",
        after: "raise ValueError(f\"unknown status {status!r}\")",
    },
    RuleDoc {
        code: "py-data-models",
        description: "Use frozen dataclasses for internal value objects",
        applies_to: "Python @dataclass declarations",
        when: "A dataclass decorator does not statically specify frozen=True.",
        layout: "Use @dataclass(frozen=True) for pure internal values; use Pydantic BaseModel at validation and serialization boundaries.",
        rationale: "Frozen internal values are safe to share and reason about; mutable dataclasses at boundaries lose validation and mutation control.",
        before: "@dataclass\nclass User:\n    name: str",
        after: "@dataclass(frozen=True)\nclass User:\n    name: str",
    },
    RuleDoc {
        code: "py-logging",
        description: "Keep print calls out of non-entry logic",
        applies_to: "Python functions and methods other than main",
        when: "A print call appears inside a function or method whose name is not main.",
        layout: "Use the logging module for diagnostics and reserve print for the script entry point or demos.",
        rationale: "Library code must stay quiet; output belongs to the caller-facing entry point.",
        before: "def load() -> None:\n    print(\"loading\")",
        after: "import logging\n\n\ndef load() -> None:\n    logging.getLogger(__name__).info(\"loading\")",
    },
    RuleDoc {
        code: "py-type-hints",
        description: "Require complete parameter and return type annotations on functions and methods",
        applies_to: "Python function and method definitions, including private methods, staticmethod, classmethod, and nested functions",
        when: "A non-self/cls parameter lacks an annotation, or a function that returns a value lacks a return annotation.",
        layout: "Annotate every non-self/cls parameter including *args and **kwargs, and annotate the return type; use -> None when no value is returned (enforced by py-no-return-none).",
        rationale: "Complete signatures turn runtime type errors into static diagnostics and let tools understand every call boundary.",
        before: "def load(user_id):\n    return user_id",
        after: "def load(user_id: int) -> int:\n    return user_id",
    },
    RuleDoc {
        code: "py-no-return-none",
        description: "Declare -> None explicitly on functions that do not return a value",
        applies_to: "Python function and method definitions without a value return, including __init__ and tests",
        when: "A function with no value return and no explicit return annotation omits -> None.",
        layout: "Write -> None explicitly instead of omitting the return annotation.",
        rationale: "An explicit -> None distinguishes an intentional side-effect function from an unfinished signature.",
        before: "def load():\n    pass",
        after: "def load() -> None:\n    pass",
    },
    RuleDoc {
        code: "py-typing-name-casing",
        description: "Name type aliases and TypeVars as types",
        applies_to: "PEP 695 type aliases and TypeVar bindings",
        when: "A type alias is not CapWords or a TypeVar binding is not T, KeyT, ValueT, or a private _T form.",
        layout: "Use CapWords for PEP 695 type aliases and single capital letters or descriptive *T names for TypeVar bindings.",
        rationale: "Type names appear in signatures and should immediately read as types rather than variables.",
        before: "type user_id = int\nTKey = TypeVar(\"TKey\")",
        after: "type UserId = int\nKeyT = TypeVar(\"KeyT\")",
    },
];

static PROJECT_CODES: &[RuleDoc] = &[
    RuleDoc {
        code: "py-project-format",
        description: "Format pyproject.toml layout deterministically",
        applies_to: "Python pyproject.toml manifests",
        when: "pyproject.toml layout, key ordering, alignment, trailing whitespace, or final newline differs from canonical layout.",
        layout: "Use LF, sort keys within each table, align = and trailing comments per table, collapse extra blank lines to one, and end with one LF.",
        rationale: "One canonical layout keeps pyproject diffs free of whitespace churn; the Python plugin owns pyproject.toml formatting.",
        before: "[project]\nversion = \"0.1.0\"\nname = \"app\"\n",
        after: "[project]\nname    = \"app\"\nversion = \"0.1.0\"\n",
    },
    RuleDoc {
        code: "py-project-dependency-format",
        description: "Normalize PEP 508 dependency requirement spelling in pyproject.toml",
        applies_to: "pyproject.toml project dependencies, optional dependencies, dependency groups, build-system requires, and uv dependency arrays",
        when: "A requirement uses noncanonical package name, extra ordering, operator or comma spacing, or marker separator spacing.",
        layout: "Normalize package names to PEP 503 lowercase hyphen form, sort and deduplicate extras, remove whitespace around version operators and commas, and write a single space after the marker semicolon; preserve markers, direct URLs, and unparsable entries.",
        rationale: "Canonical requirement strings make dependencies predictable and comparable without changing version meaning.",
        before: "[project]\ndependencies = [\"Requests [Socks,security] >= 2.0.0 , < 3\"]\n",
        after: "[project]\ndependencies = [\"requests[security,socks]>=2.0.0,<3\"]\n",
    },
    RuleDoc {
        code: "py-project-requires-python-format",
        description: "Normalize the requires-python version specifier spelling",
        applies_to: "pyproject.toml project requires-python specifier",
        when: "requires-python uses noncanonical whitespace around specifier operators or commas.",
        layout: "Remove whitespace around operators and commas and join clauses with commas; leave unparsable values unchanged.",
        rationale: "One version specifier spelling avoids noise in project metadata diffs.",
        before: "[project]\nrequires-python = \">= 3.11\"\n",
        after: "[project]\nrequires-python = \">=3.11\"\n",
    },
    RuleDoc {
        code: "py-project-version-normalize",
        description: "Shrink redundant trailing zero release segments in Python version specifiers",
        applies_to: "pyproject.toml dependency specifiers and requires-python with --normalize-versions",
        when: "The --normalize-versions option is enabled and a safe PEP 440 numeric release specifier has redundant trailing zeros or leading zeros.",
        layout: "Shorten >=1.0.0 to >=1 and >=2.3.0 to >=2.3 while skipping ~=, wildcard ==1.0.*, ===, prerelease, postrelease, dev, local, and epoch versions; keep project.version unchanged.",
        rationale: "PEP 440 compares release segments with zero padding, so shortening safe numeric bounds preserves semantics while reducing noise.",
        before: "[project]\ndependencies = [\"requests>=2.0.0\"]\n",
        after: "[project]\ndependencies = [\"requests>=2\"]\n",
    },
];

pub(crate) static FAMILIES: &[RuleFamily] = &[
    RuleFamily {
        id: "py-structure",
        description: "Python module structure and file-header rules",
        codes: STRUCTURE_CODES,
    },
    RuleFamily { id: "py-strings", description: "Python multiline string and docstring rules", codes: STRING_CODES },
    RuleFamily { id: "py-comments", description: "Python comment and directive rules", codes: COMMENT_CODES },
    RuleFamily {
        id: "py-style",
        description: "Python expression, naming, typing, and model rules",
        codes: STYLE_CODES,
    },
    RuleFamily {
        id: "py-project",
        description: "Python pyproject.toml layout, dependency requirement, and version rules",
        codes: PROJECT_CODES,
    },
];

pub(crate) fn family_for_code(code: &str) -> &'static str {
    for family in FAMILIES {
        if family.codes.iter().any(|doc| doc.code == code) {
            return family.id;
        }
    }
    "py-style"
}

pub(crate) fn check(context: &Context<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    findings.extend(super::strings::check(context));
    findings.extend(super::comments::check(context));
    findings.extend(super::structure::check(context));
    findings.extend(super::style::check(context));
    findings.sort_by(|left, right| (left.span.start, left.span.end, left.code.as_deref()).cmp(&(right.span.start, right.span.end, right.code.as_deref())));
    findings.dedup_by(|right, left| right.span == left.span && right.code == left.code && right.rule == left.rule);
    findings
}

pub(crate) fn warning(code: &'static str, message: impl Into<String>, range: ruff_text_size::TextRange) -> Finding {
    finding(code, Severity::Warning, message, range)
}

pub(crate) fn error(code: &'static str, message: impl Into<String>, range: ruff_text_size::TextRange) -> Finding {
    finding(code, Severity::Error, message, range)
}
