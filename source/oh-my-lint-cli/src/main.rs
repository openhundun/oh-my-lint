//! SQL, Shell, Python, Dockerfile, Java, Rust, Markdown, TypeScript 与 kubectl YAML 的检查, 局部修复和规则查询入口;

const SKIP_DIRECTORIES: &[&str] = &[".git", ".venv", "__pycache__", ".ruff_cache", "build", "dist", "node_modules", "target"];

/// Main command.
#[derive(clap::Parser)]
#[command(name = "oh-my-lint", version, about = "Check code against house rules and fix only the affected syntax blocks")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Check SQL, Shell, Python, Dockerfile, Java, Rust, Markdown, TypeScript, and Kubernetes YAML sources or Cargo manifests in files or directories, plus hard-wrapped comment text in every supported file.
    Check(CheckArgs),
    /// Fix SQL blocks, safe Shell edits, pyproject.toml, Java comments and test layout, Rust, Markdown, TypeScript object keys, and Kubernetes flow mappings; Python source and Dockerfile remain check-only. File inputs default to a dry run.
    Fix(FixArgs),
    /// List built-in rule families and their rule IDs.
    Rules(RulesArgs),
    /// Show documentation for a rule family or rule ID.
    Explain(ExplainArgs),
    /// Format SQL, Shell, Python, Rust, Markdown, or Kubernetes YAML source read from standard input.
    Fmt(FmtArgs),
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum LanguageArg {
    Sql,
    Sh,
    Py,
    Dockerfile,
    Rs,
    Md,
    Ts,
    Kubectl,
    Java,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum DialectArg {
    Postgres,
    Mysql,
    #[value(name = "duckdb")]
    DuckDb,
    Hive,
    Bash,
    Zsh,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum FormatModeArg {
    Conservative,
    #[value(name = "best-effort")]
    BestEffort,
}

impl From<FormatModeArg> for oh_my_lint_lib::sql::FormatMode {
    fn from(value: FormatModeArg) -> Self {
        match value {
            FormatModeArg::Conservative => Self::Conservative,
            FormatModeArg::BestEffort => Self::BestEffort,
        }
    }
}

#[derive(clap::Args)]
struct CheckArgs {
    /// Files or directories to check. Defaults to the current directory.
    paths: Vec<std::path::PathBuf>,
    /// Read the document from standard input.
    #[arg(long)]
    stdin: bool,
    /// Stdin filename for diagnostics and for language selection when --lang is absent.
    #[arg(long, requires = "stdin")]
    stdin_filename: Option<std::path::PathBuf>,
    /// Stdin language (sql, sh, py, dockerfile, rs, md, ts, kubectl, java).
    #[arg(long, value_enum, requires = "stdin")]
    lang: Option<LanguageArg>,
    /// Dialect for inputs of the matching language. Defaults to Postgres for SQL and uses the filename or shebang for Shell, with Bash as the fallback.
    #[arg(long, value_enum)]
    dialect: Option<DialectArg>,
    /// SQL format mode: conservative skips statements without an implemented strategy; best-effort uses token normalization fallback.
    #[arg(long, value_enum, default_value = "best-effort")]
    format_mode: FormatModeArg,
    /// Rust Cargo manifests: fill missing features = [] on member dependency entries.
    #[arg(long)]
    features: bool,
    /// Rust Cargo manifests: expand crates.io default features for explicit dependency versions (network).
    #[arg(long)]
    default_features: bool,
    /// Manifest inputs: shrink Cargo numeric versions to the shortest caret form and Python PEP 440 release versions by trimming safe trailing zeros.
    #[arg(long)]
    normalize_versions: bool,
    /// Rust Cargo manifests: expand each Cargo.toml input to workspace members through cargo metadata.
    #[arg(long)]
    workspace: bool,
    /// Output JSON.
    #[arg(long)]
    json: bool,
    /// Show counts by rule.
    #[arg(long)]
    statistics: bool,
    /// Maximum number of warnings allowed before the check fails.
    #[arg(long, default_value_t = 0)]
    max_warnings: usize,
    /// Check only hard-wrapped comment text; language parsers are skipped, so partial snippets are accepted.
    #[arg(long)]
    comments: bool,
    /// Report only findings whose span intersects the L:C-L:C range; requires --stdin or exactly one file.
    #[arg(long)]
    range: Option<String>,
}

#[derive(clap::Args)]
struct FixArgs {
    /// Files or directories to fix. Defaults to the current directory.
    #[arg(default_value = ".")]
    paths: Vec<std::path::PathBuf>,
    /// Dialect for inputs of the matching language. Defaults to Postgres for SQL and uses the filename or shebang for Shell, with Bash as the fallback.
    #[arg(long, value_enum)]
    dialect: Option<DialectArg>,
    /// SQL format mode: conservative skips statements without an implemented strategy; best-effort uses token normalization fallback.
    #[arg(long, value_enum, default_value = "best-effort")]
    format_mode: FormatModeArg,
    /// Fix a single file, optionally limited by --range.
    #[arg(long, conflicts_with = "stdin")]
    file: Option<std::path::PathBuf>,
    /// Fix only SQL blocks or Markdown insertions within the L:C-L:C range.
    #[arg(long)]
    range: Option<String>,
    /// Read code from standard input and write the fixed document to standard output.
    #[arg(long, conflicts_with_all = ["file", "write"])]
    stdin: bool,
    /// Stdin filename for diagnostics and for language selection when --lang is absent.
    #[arg(long)]
    stdin_filename: Option<std::path::PathBuf>,
    /// Stdin language (sql, sh, py, dockerfile, rs, md, ts, kubectl, java).
    #[arg(long, value_enum, requires = "stdin")]
    lang: Option<LanguageArg>,
    /// Rust Cargo manifests: fill missing features = [] on member dependency entries.
    #[arg(long)]
    features: bool,
    /// Rust Cargo manifests: expand crates.io default features for explicit dependency versions (network).
    #[arg(long)]
    default_features: bool,
    /// Manifest inputs: shrink Cargo numeric versions to the shortest caret form and Python PEP 440 release versions by trimming safe trailing zeros.
    #[arg(long)]
    normalize_versions: bool,
    /// Rust Cargo manifests: expand each Cargo.toml input to workspace members through cargo metadata.
    #[arg(long)]
    workspace: bool,
    /// Preview fixes without writing files; exit with status 1 if changes are needed.
    #[arg(long, conflicts_with = "write")]
    dry_run: bool,
    /// Output a unified diff.
    #[arg(long)]
    diff: bool,
    /// Write fixes back to files.
    #[arg(long)]
    write: bool,
    /// Output JSON.
    #[arg(long)]
    json: bool,
    /// Allow unsafe fixes.
    #[arg(long = "unsafe")]
    unsafe_fixes: bool,
}

#[derive(clap::Args)]
struct FmtArgs {
    /// Read source text from standard input.
    #[arg(long, required = true)]
    stdin: bool,
    /// Stdin filename for diagnostics and for language selection when --lang is absent.
    #[arg(long, requires = "stdin")]
    stdin_filename: Option<std::path::PathBuf>,
    /// Stdin language (sql, sh, py, dockerfile, rs, md, ts, kubectl, java).
    #[arg(long, value_enum, requires = "stdin")]
    lang: Option<LanguageArg>,
    /// Dialect for the selected language. Defaults to Postgres for SQL and uses the filename or shebang for Shell, with Bash as the fallback.
    #[arg(long, value_enum)]
    dialect: Option<DialectArg>,
    /// SQL format mode: conservative skips statements without an implemented strategy; best-effort uses token normalization fallback.
    #[arg(long, value_enum, default_value = "best-effort")]
    format_mode: FormatModeArg,
    /// Rust Cargo manifests: fill missing features = [] on member dependency entries.
    #[arg(long)]
    features: bool,
    /// Rust Cargo manifests: expand crates.io default features for explicit dependency versions (network).
    #[arg(long)]
    default_features: bool,
    /// Manifest inputs: shrink Cargo numeric versions to the shortest caret form and Python PEP 440 release versions by trimming safe trailing zeros.
    #[arg(long)]
    normalize_versions: bool,
}

#[derive(clap::Args)]
struct RulesArgs {
    /// Output JSON.
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct ExplainArgs {
    /// Rule family or rule ID to look up.
    rule: String,
}

#[derive(Clone, Copy)]
enum SourceKind {
    Sql(oh_my_lint_lib::sql::Dialect),
    Shell(Option<oh_my_lint_lib::sh::Dialect>),
    Python,
    Dockerfile,
    Rust,
    Markdown,
    Ts,
    Kubectl,
    Java,
    /// Files that only carry the comment check, such as C/C++, TOML, and HTML.
    Comments,
}

impl From<DialectArg> for SourceKind {
    fn from(value: DialectArg) -> Self {
        use oh_my_lint_lib::{sh, sql};

        match value {
            DialectArg::Postgres => Self::Sql(sql::Dialect::Postgres),
            DialectArg::Mysql => Self::Sql(sql::Dialect::Mysql),
            DialectArg::DuckDb => Self::Sql(sql::Dialect::DuckDb),
            DialectArg::Hive => Self::Sql(sql::Dialect::Hive),
            DialectArg::Bash => Self::Shell(Some(sh::Dialect::Bash)),
            DialectArg::Zsh => Self::Shell(Some(sh::Dialect::Zsh)),
        }
    }
}

impl SourceKind {
    fn language(self) -> oh_my_lint_lib::core::model::Language {
        match self {
            Self::Sql(_) => oh_my_lint_lib::core::model::Language::Sql,
            Self::Shell(_) => oh_my_lint_lib::core::model::Language::Shell,
            Self::Python => oh_my_lint_lib::core::model::Language::Python,
            Self::Dockerfile => oh_my_lint_lib::core::model::Language::Dockerfile,
            Self::Rust => oh_my_lint_lib::core::model::Language::Rust,
            Self::Markdown => oh_my_lint_lib::core::model::Language::Markdown,
            Self::Ts => oh_my_lint_lib::core::model::Language::Ts,
            Self::Kubectl => oh_my_lint_lib::core::model::Language::Kubectl,
            Self::Java => oh_my_lint_lib::core::model::Language::Java,
            Self::Comments => oh_my_lint_lib::core::model::Language::Comments,
        }
    }

    fn with_dialect(self, dialect: Option<DialectArg>) -> oh_my_lint_lib::core::error::Result<Self> {
        let Some(dialect) = dialect else {
            return Ok(self);
        };
        if matches!(self, Self::Python) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for python inputs".to_owned()));
        }
        if matches!(self, Self::Dockerfile) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for dockerfile inputs".to_owned()));
        }
        if matches!(self, Self::Rust) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for rust inputs".to_owned()));
        }
        if matches!(self, Self::Markdown) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for markdown inputs".to_owned()));
        }
        if matches!(self, Self::Ts) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for typescript inputs".to_owned()));
        }
        if matches!(self, Self::Kubectl) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for kubectl inputs".to_owned()));
        }
        if matches!(self, Self::Java) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for java inputs".to_owned()));
        }
        if matches!(self, Self::Comments) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for comment-only inputs".to_owned()));
        }
        let dialect = Self::from(dialect);
        if self.language() != dialect.language() {
            Err(dialect.dialect_language_error())
        } else {
            Ok(dialect)
        }
    }

    fn dialect_language_error(self) -> oh_my_lint_lib::core::error::Error {
        let language = match self {
            Self::Sql(_) => "sql",
            Self::Shell(_) => "sh",
            Self::Python => "python",
            Self::Dockerfile => "dockerfile",
            Self::Rust => "rust",
            Self::Markdown => "markdown",
            Self::Ts => "typescript",
            Self::Kubectl => "kubectl",
            Self::Java => "java",
            Self::Comments => "sql or sh",
        };
        oh_my_lint_lib::core::error::Error::Rejected(format!("--dialect requires at least one {language} input"))
    }
}

struct InputDocument {
    document: oh_my_lint_lib::core::source::Document,
    kind: SourceKind,
}

impl InputDocument {
    fn load(path: &std::path::Path, kind: SourceKind) -> oh_my_lint_lib::core::error::Result<Self> {
        Ok(Self { document: oh_my_lint_lib::core::source::Document::load(path, kind.language())?, kind })
    }
}

#[derive(serde::Serialize)]
struct FindingOut {
    file: String,
    line: usize,
    column: usize,
    rule: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    severity: String,
    message: String,
    fixable: bool,
}

#[derive(serde::Serialize)]
struct SummaryOut {
    files: usize,
    blocks: usize,
    findings: usize,
}

#[derive(serde::Serialize)]
struct CheckOut {
    findings: Vec<FindingOut>,
    summary: SummaryOut,
}

#[derive(serde::Serialize)]
struct SkippedOut {
    rule: String,
    reason: String,
}

#[derive(serde::Serialize)]
struct FixOut {
    file: String,
    block_range: String,
    fixed_text: String,
    patch: String,
    applied: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    applied_codes: Vec<String>,
    skipped: Vec<SkippedOut>,
    remaining: Vec<FindingOut>,
    written: bool,
}

fn print_applied_codes(file: &str, block_range: &str, codes: &[String]) {
    if !codes.is_empty() {
        eprintln!("{file} [{block_range}] applied_codes={codes:?}");
    }
}

#[derive(serde::Serialize)]
struct RuleOut {
    id: &'static str,
    description: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    codes: Option<&'static [oh_my_lint_lib::core::model::RuleDoc]>,
}

fn main() -> std::process::ExitCode {
    let cli = <Cli as clap::Parser>::parse();
    match run(cli) {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            eprintln!("oh-my-lint: {error}");
            std::process::ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> oh_my_lint_lib::core::error::Result<u8> {
    match cli.command {
        Command::Check(args) => check(args),
        Command::Fix(args) => fix(args),
        Command::Rules(args) => rules(args),
        Command::Explain(args) => explain(args),
        Command::Fmt(args) => format_stdin(args),
    }
}

fn format_stdin(args: FmtArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    let (path, kind) = stdin_input(args.stdin_filename.as_deref(), args.lang, args.dialect)?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
    let options = rust_options(args.features, args.default_features, args.normalize_versions);
    let python_options = python_options(args.normalize_versions);
    let formatted = match kind {
        SourceKind::Sql(dialect) => oh_my_lint_lib::sql::format_with_mode(&text, dialect, args.format_mode.into())?,
        SourceKind::Shell(dialect) => oh_my_lint_lib::sh::format(&path, &text, dialect)?,
        SourceKind::Python => oh_my_lint_lib::py::format(&path, &text, &python_options)?,
        SourceKind::Markdown => oh_my_lint_lib::md::format(&path, &text)?,
        SourceKind::Rust => oh_my_lint_lib::rs::format(&path, &text, &options)?,
        SourceKind::Ts => {
            return Err(oh_my_lint_lib::core::error::Error::Unsupported(format!("{}: unsupported TypeScript formatting", path.display())));
        }
        SourceKind::Kubectl => oh_my_lint_lib::kubectl::format(&path, &text)?,
        SourceKind::Java => {
            return Err(oh_my_lint_lib::core::error::Error::Unsupported(format!("{}: unsupported Java formatting", path.display())));
        }
        SourceKind::Dockerfile => {
            return Err(oh_my_lint_lib::core::error::Error::Unsupported(format!("{}: unsupported Dockerfile formatting", path.display())));
        }
        SourceKind::Comments => {
            return Err(oh_my_lint_lib::core::error::Error::Unsupported(format!("{}: comment-only inputs have no formatter", path.display())));
        }
    };
    write_stdout(&formatted)?;
    Ok(0)
}

fn sql_engine(dialect: oh_my_lint_lib::sql::Dialect, mode: oh_my_lint_lib::sql::FormatMode) -> oh_my_lint_lib::core::engine::Engine {
    oh_my_lint_lib::core::engine::Engine::new(vec![Box::new(oh_my_lint_lib::sql::SqlRule::with_mode(dialect, mode))])
}

fn check(args: CheckArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    let single_file = !args.stdin && args.paths.len() == 1 && args.paths[0].is_file();
    if args.range.is_some() && !args.stdin && !single_file {
        return Err(oh_my_lint_lib::core::error::Error::Rejected("--range requires --stdin or exactly one file".to_owned()));
    }
    let documents = if args.stdin {
        if !args.paths.is_empty() {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--stdin cannot be combined with paths".to_owned()));
        }
        let (path, kind) = stdin_input(args.stdin_filename.as_deref(), args.lang, args.dialect)?;
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
        let document = oh_my_lint_lib::core::source::Document::from_text(path, text, kind.language())?;
        vec![InputDocument { document, kind }]
    } else if args.paths.is_empty() {
        load_paths(&[std::path::PathBuf::from(".")], args.dialect, args.workspace)?
    } else {
        load_paths(&args.paths, args.dialect, args.workspace)?
    };
    let options = rust_options(args.features, args.default_features, args.normalize_versions);
    let python_options = python_options(args.normalize_versions);
    let mut findings = Vec::new();
    let mut blocks = 0usize;
    let mut engine = None;
    for InputDocument { document, kind } in &documents {
        blocks += document.blocks.len();
        let range = args.range.as_deref().map(|spec| document.parse_range(spec)).transpose()?;
        let mut located = Vec::new();
        if !args.comments {
            match *kind {
                SourceKind::Sql(dialect) => {
                    let engine = engine.get_or_insert_with(|| sql_engine(dialect, args.format_mode.into()));
                    located.extend(engine.check(document));
                }
                SourceKind::Shell(dialect) => located.extend(oh_my_lint_lib::sh::analyze(&document.path, &document.text, dialect)?.findings),
                SourceKind::Python => located.extend(oh_my_lint_lib::py::analyze(&document.path, &document.text, &python_options)?.findings),
                SourceKind::Dockerfile => located.extend(oh_my_lint_lib::dockerfile::analyze(&document.path, &document.text)?.findings),
                SourceKind::Markdown => located.extend(oh_my_lint_lib::md::analyze(&document.path, &document.text)?.findings),
                SourceKind::Rust => located.extend(oh_my_lint_lib::rs::analyze(&document.path, &document.text, &options)?.findings),
                SourceKind::Ts => located.extend(oh_my_lint_lib::ts::analyze(&document.path, &document.text)?.findings),
                SourceKind::Kubectl => located.extend(oh_my_lint_lib::kubectl::analyze(&document.path, &document.text)?.findings),
                SourceKind::Java => located.extend(oh_my_lint_lib::java::analyze(&document.path, &document.text, &oh_my_lint_lib::java::Options { ownership_range: range })?.findings),
                SourceKind::Comments => {}
            }
        }
        if args.comments || !matches!(*kind, SourceKind::Java) {
            located.extend(comment_findings(document));
        }
        findings.extend(
            located
                .into_iter()
                .filter(|located| range.is_none_or(|range| located.finding.span.shift(located.block_span.start).intersects(range)))
                .map(|located| located_output(document, located)),
        );
    }

    if args.statistics {
        let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for finding in &findings {
            *counts.entry(finding.code.as_deref().unwrap_or(&finding.rule)).or_default() += 1;
        }
        for (rule, count) in counts {
            if args.json {
                eprintln!("{count:>6}  {rule}");
            } else {
                println!("{count:>6}  {rule}");
            }
        }
    }

    let total = findings.len();
    if args.json {
        let output = CheckOut { findings, summary: SummaryOut { files: documents.len(), blocks, findings: total } };
        println!("{}", serde_json::to_string_pretty(&output).map_err(json_error)?);
    } else {
        for finding in &findings {
            let (separator, code) = finding.code.as_deref().map_or(("", ""), |code| (" ", code));
            println!(
                "{}:{}:{}: {}{separator}{code} {}: {}",
                finding.file, finding.line, finding.column, finding.rule, finding.severity, finding.message
            );
        }
        println!("checked {} files, {} blocks, {} findings", documents.len(), blocks, total);
    }

    if total > args.max_warnings { Ok(1) } else { Ok(0) }
}

fn comment_findings(document: &oh_my_lint_lib::core::source::Document) -> Vec<oh_my_lint_lib::core::engine::LocatedFinding> {
    match comment_syntax(&document.path) {
        Some(syntax) => oh_my_lint_lib::core::comment::analyze(&document.text, syntax, &comment_options(&document.path)),
        None => Vec::new(),
    }
}

fn located_output(document: &oh_my_lint_lib::core::source::Document, located: oh_my_lint_lib::core::engine::LocatedFinding) -> FindingOut {
    let offset = located.block_span.start + located.finding.span.start;
    let (line, column) = document.line_col(offset);
    FindingOut {
        file: display_path(&document.path),
        line,
        column,
        rule: located.finding.rule,
        code: located.finding.code,
        severity: severity_name(located.finding.severity).to_owned(),
        message: located.finding.message,
        fixable: located.fixable,
    }
}

fn fix(args: FixArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    if args.stdin {
        return fix_stdin(&args);
    }
    if let Some(file) = &args.file {
        return fix_file(file, args.range.as_deref(), &args);
    }
    if args.range.is_some() {
        return Err(oh_my_lint_lib::core::error::Error::Rejected("--range requires --file or --stdin".to_owned()));
    }
    fix_paths(&args)
}

fn fix_stdin(args: &FixArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    use std::io::Write as _;

    let (path, kind) = stdin_input(args.stdin_filename.as_deref(), args.lang, args.dialect)?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
    let document = oh_my_lint_lib::core::source::Document::from_text(path, text, kind.language())?;
    let options = rust_options(args.features, args.default_features, args.normalize_versions);
    let python_options = python_options(args.normalize_versions);
    let dialect = match kind {
        SourceKind::Shell(dialect) => return emit_whole_file_fix(&document, args, true, "shell", false, |document, _| shell_fix_out(document, dialect)),
        SourceKind::Python => return emit_whole_file_fix(&document, args, true, "python", false, |document, _| python_fix_out(document, &python_options)),
        SourceKind::Dockerfile => return emit_whole_file_fix(&document, args, true, "dockerfile", false, |document, _| dockerfile_fix_out(document)),
        SourceKind::Markdown => return emit_whole_file_fix(&document, args, true, "markdown", true, markdown_fix_out),
        SourceKind::Rust => return emit_whole_file_fix(&document, args, true, "rust", false, |document, _| rust_fix_out(document, &options)),
        SourceKind::Ts => return emit_whole_file_fix(&document, args, true, "typescript", false, |document, _| ts_fix_out(document)),
        SourceKind::Kubectl => return emit_whole_file_fix(&document, args, true, "kubectl", false, |document, _| kubectl_fix_out(document)),
        SourceKind::Java => return emit_whole_file_fix(&document, args, true, "java", true, java_fix_out),
        SourceKind::Sql(dialect) => dialect,
        SourceKind::Comments => return Err(oh_my_lint_lib::core::error::Error::Unsupported("comment-only inputs have no fixes".to_owned())),
    };
    let range = args.range.as_deref().map(|spec| document.parse_range(spec)).transpose()?;
    let fixes = sql_engine(dialect, args.format_mode.into()).apply(&document, range, args.unsafe_fixes);
    if args.json || args.diff {
        return emit_fixes(&document, fixes, args, false, true);
    }

    let mut stdout = std::io::stdout().lock();
    let original = document.text.as_bytes();
    let mut cursor = 0;
    let mut failed = false;
    let mut file = None;
    for fix in fixes {
        let span = fix.block_span;
        stdout.write_all(&original[cursor..span.start])?;
        stdout.write_all(fix.fixed.as_bytes())?;
        cursor = span.end;
        failed |= !fix.skipped.is_empty() || !fix.remaining.is_empty() || (args.dry_run && fix.fixed != fix.original);
        if !fix.applied_codes.is_empty() {
            let file = file.get_or_insert_with(|| display_path(&document.path));
            print_applied_codes(file, &block_range(&document, span.start, span.end), &fix.applied_codes);
        }
    }
    stdout.write_all(&original[cursor..])?;
    stdout.flush()?;
    Ok(u8::from(failed))
}

fn fix_file(file: &std::path::Path, range: Option<&str>, args: &FixArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    let kind = require_source_kind(file)?.with_dialect(args.dialect)?;
    let document = oh_my_lint_lib::core::source::Document::load(file, kind.language())?;
    let options = rust_options(args.features, args.default_features, args.normalize_versions);
    let python_options = python_options(args.normalize_versions);
    let dialect = match kind {
        SourceKind::Shell(dialect) => return emit_whole_file_fix(&document, args, false, "shell", false, |document, _| shell_fix_out(document, dialect)),
        SourceKind::Python => return emit_whole_file_fix(&document, args, false, "python", false, |document, _| python_fix_out(document, &python_options)),
        SourceKind::Dockerfile => return emit_whole_file_fix(&document, args, false, "dockerfile", false, |document, _| dockerfile_fix_out(document)),
        SourceKind::Markdown => return emit_whole_file_fix(&document, args, false, "markdown", true, markdown_fix_out),
        SourceKind::Rust => return emit_whole_file_fix(&document, args, false, "rust", false, |document, _| rust_fix_out(document, &options)),
        SourceKind::Ts => return emit_whole_file_fix(&document, args, false, "typescript", false, |document, _| ts_fix_out(document)),
        SourceKind::Kubectl => return emit_whole_file_fix(&document, args, false, "kubectl", false, |document, _| kubectl_fix_out(document)),
        SourceKind::Java => return emit_whole_file_fix(&document, args, false, "java", true, java_fix_out),
        SourceKind::Sql(dialect) => dialect,
        SourceKind::Comments => return Err(oh_my_lint_lib::core::error::Error::Unsupported("comment-only inputs have no fixes".to_owned())),
    };
    let snippet = range.is_some();
    let range = range.map(|spec| document.parse_range(spec)).transpose()?;
    let fixes = sql_engine(dialect, args.format_mode.into()).apply(&document, range, args.unsafe_fixes);
    emit_fixes(&document, fixes, args, args.write, snippet)
}

fn fix_paths(args: &FixArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    let options = rust_options(args.features, args.default_features, args.normalize_versions);
    let python_options = python_options(args.normalize_versions);
    let documents = load_paths(&args.paths, args.dialect, args.workspace)?;
    let previews: oh_my_lint_lib::core::error::Result<Vec<_>> = documents
        .iter()
        .map(|InputDocument { document, kind }| match *kind {
            SourceKind::Sql(_) => Ok(None),
            SourceKind::Comments => Ok(None),
            SourceKind::Shell(dialect) => shell_fix_out(document, dialect),
            SourceKind::Python => python_fix_out(document, &python_options),
            SourceKind::Dockerfile => dockerfile_fix_out(document),
            SourceKind::Markdown => markdown_fix_out(document, None),
            SourceKind::Rust => rust_fix_out(document, &options),
            SourceKind::Ts => ts_fix_out(document),
            SourceKind::Kubectl => kubectl_fix_out(document),
            SourceKind::Java => java_fix_out(document, None),
        })
        .collect();
    let mut outcomes = Vec::new();
    let mut engine = None;
    for (InputDocument { document, kind }, preview) in documents.iter().zip(previews?) {
        let dialect = match *kind {
            SourceKind::Sql(dialect) => dialect,
            SourceKind::Shell(_)
            | SourceKind::Python
            | SourceKind::Dockerfile
            | SourceKind::Rust
            | SourceKind::Markdown
            | SourceKind::Ts
            | SourceKind::Kubectl
            | SourceKind::Java
            | SourceKind::Comments => {
                if let Some(mut outcome) = preview {
                    if args.write && !outcome.applied.is_empty() {
                        let language = match *kind {
                            SourceKind::Shell(_) => "shell",
                            SourceKind::Python => "python",
                            SourceKind::Dockerfile => "dockerfile",
                            SourceKind::Rust => "rust",
                            SourceKind::Markdown => "markdown",
                            SourceKind::Ts => "typescript",
                            SourceKind::Kubectl => "kubectl",
                            SourceKind::Java => "java",
                            SourceKind::Comments | SourceKind::Sql(_) => unreachable!(),
                        };
                        write_source_atomic(&document.path, &outcome.fixed_text, language)?;
                        outcome.written = true;
                    }
                    if !args.json {
                        print_shell_findings(&outcome.remaining);
                    }
                    outcomes.push(outcome);
                }
                continue;
            }
        };
        let engine = engine.get_or_insert_with(|| sql_engine(dialect, args.format_mode.into()));
        let mut fixes = engine.apply(document, None, args.unsafe_fixes);
        if args.write {
            if fixes.is_empty() {
                let (text, code) = oh_my_lint_lib::sql::splice_with_file_end(&document.text, &[]);
                if let Some(code) = code {
                    write_atomic(&document.path, &text)?;
                    outcomes.push(file_end_output(document, &text, code));
                }
            } else {
                write_block_fixes(document, &mut fixes, true)?;
            }
        }
        outcomes.extend(outputs(document, fixes, args.write));
    }
    print_outcomes(&outcomes, args);
    let changed = outcomes.iter().any(|outcome| !outcome.patch.is_empty());
    let remaining: usize = outcomes.iter().map(|outcome| outcome.remaining.len()).sum();
    if remaining > 0 {
        return Ok(1);
    }
    if args.write { Ok(0) } else { Ok(if changed { 1 } else { 0 }) }
}

fn emit_fixes(
    document: &oh_my_lint_lib::core::source::Document,
    mut fixes: Vec<oh_my_lint_lib::core::engine::FileFix>,
    args: &FixArgs,
    write: bool,
    snippet: bool,
) -> oh_my_lint_lib::core::error::Result<u8> {
    if write && !fixes.is_empty() {
        write_block_fixes(document, &mut fixes, !snippet)?;
    }
    let outputs = outputs(document, fixes, write);
    if args.json {
        println!("{}", serde_json::to_string_pretty(&outputs).map_err(json_error)?);
    } else if snippet && !args.diff {
        for outcome in &outputs {
            println!("{}", outcome.fixed_text);
            print_applied_codes(&outcome.file, &outcome.block_range, &outcome.applied_codes);
        }
    } else {
        print_outcomes(&outputs, args);
    }
    let changed = outputs.iter().any(|outcome| !outcome.patch.is_empty());
    let remaining: usize = outputs.iter().map(|outcome| outcome.remaining.len()).sum();
    let failed = remaining > 0 || (changed && !write);
    Ok(if failed { 1 } else { 0 })
}

fn emit_whole_file_fix(
    document: &oh_my_lint_lib::core::source::Document,
    args: &FixArgs,
    stdin: bool,
    language: &str,
    allow_range: bool,
    fix_out: impl FnOnce(&oh_my_lint_lib::core::source::Document, Option<oh_my_lint_lib::core::span::Span>) -> oh_my_lint_lib::core::error::Result<Option<FixOut>>,
) -> oh_my_lint_lib::core::error::Result<u8> {
    let range = match args.range.as_deref() {
        Some(spec) if allow_range => Some(document.parse_range(spec)?),
        Some(_) => {
            return Err(oh_my_lint_lib::core::error::Error::Rejected(format!("--range is not supported for {language} files; use a whole file")));
        }
        None => None,
    };
    let filter = stdin && !args.diff && !args.json;
    let mut outcome = match fix_out(document, range) {
        Ok(outcome) => outcome,
        Err(error) => {
            if filter {
                write_stdout(&document.text)?;
            }
            return Err(error);
        }
    };
    if let Some(outcome) = &mut outcome
        && args.write
        && !outcome.applied.is_empty()
    {
        write_source_atomic(&document.path, &outcome.fixed_text, language)?;
        outcome.written = true;
    }
    let outputs = outcome.as_slice();
    if filter {
        write_stdout(outcome.as_ref().map_or(document.text.as_str(), |outcome| outcome.fixed_text.as_str()))?;
        for outcome in outputs {
            print_applied_codes(&outcome.file, &outcome.block_range, &outcome.applied_codes);
        }
    } else {
        print_outcomes(outputs, args);
    }
    if !args.json {
        for outcome in outputs {
            print_shell_findings(&outcome.remaining);
        }
    }
    Ok(u8::from(outputs.iter().any(|outcome| {
        !outcome.remaining.is_empty() || (!outcome.applied.is_empty() && !args.write && (!filter || args.dry_run))
    })))
}

fn shell_fix_out(document: &oh_my_lint_lib::core::source::Document, dialect: Option<oh_my_lint_lib::sh::Dialect>) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::sh::fix(&document.path, &document.text, dialect)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn python_fix_out(document: &oh_my_lint_lib::core::source::Document, options: &oh_my_lint_lib::py::Options) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::py::fix(&document.path, &document.text, options)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn dockerfile_fix_out(document: &oh_my_lint_lib::core::source::Document) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::dockerfile::fix(&document.path, &document.text)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn ts_fix_out(document: &oh_my_lint_lib::core::source::Document) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::ts::fix(&document.path, &document.text)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn kubectl_fix_out(document: &oh_my_lint_lib::core::source::Document) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::kubectl::fix(&document.path, &document.text)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn java_fix_out(document: &oh_my_lint_lib::core::source::Document, range: Option<oh_my_lint_lib::core::span::Span>) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::java::fix(&document.path, &document.text, &oh_my_lint_lib::java::Options { ownership_range: range })?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn markdown_fix_out(document: &oh_my_lint_lib::core::source::Document, range: Option<oh_my_lint_lib::core::span::Span>) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::md::fix_range(&document.path, &document.text, range)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn rust_fix_out(document: &oh_my_lint_lib::core::source::Document, options: &oh_my_lint_lib::rs::Options) -> oh_my_lint_lib::core::error::Result<Option<FixOut>> {
    let result = oh_my_lint_lib::rs::fix(&document.path, &document.text, options)?;
    Ok(whole_fix_out(document, result.text, result.applied, result.applied_codes, result.remaining))
}

fn rust_options(features: bool, default_features: bool, normalize_versions: bool) -> oh_my_lint_lib::rs::Options {
    oh_my_lint_lib::rs::Options { features, default_features, normalize_versions }
}

fn python_options(normalize_versions: bool) -> oh_my_lint_lib::py::Options {
    oh_my_lint_lib::py::Options { normalize_versions }
}

fn whole_fix_out(
    document: &oh_my_lint_lib::core::source::Document,
    text: std::borrow::Cow<'_, str>,
    applied: Vec<String>,
    applied_codes: Vec<String>,
    remaining: Vec<oh_my_lint_lib::core::engine::LocatedFinding>,
) -> Option<FixOut> {
    if applied.is_empty() && remaining.is_empty() {
        return None;
    }
    let file = display_path(&document.path);
    let fixed_text = text.into_owned();
    let patch = if applied.is_empty() {
        String::new()
    } else {
        oh_my_lint_lib::core::diff::unified(&file, &document.text, &fixed_text)
    };
    let skipped = remaining
        .iter()
        .map(|located| located.finding.rule.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|rule| SkippedOut { rule: rule.to_owned(), reason: "no automatic fix for remaining findings".to_owned() })
        .collect();
    let fixed = oh_my_lint_lib::core::source::Document {
        path: document.path.clone(),
        text: fixed_text.clone(),
        language: document.language,
        blocks: Vec::new(),
    };
    let remaining = remaining.into_iter().map(|located| located_output(&fixed, located)).collect();
    Some(FixOut {
        file,
        block_range: block_range(document, 0, document.text.len()),
        fixed_text,
        patch,
        applied,
        applied_codes,
        skipped,
        remaining,
        written: false,
    })
}

fn write_stdout(text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

fn print_shell_findings(findings: &[FindingOut]) {
    for finding in findings {
        let (separator, code) = finding.code.as_deref().map_or(("", ""), |code| (" ", code));
        eprintln!(
            "{}:{}:{}: {}{separator}{code} {}: {}",
            finding.file, finding.line, finding.column, finding.rule, finding.severity, finding.message
        );
    }
}

fn write_block_fixes(document: &oh_my_lint_lib::core::source::Document, fixes: &mut [oh_my_lint_lib::core::engine::FileFix], report_file_end: bool) -> oh_my_lint_lib::core::error::Result<()> {
    let (text, code) = oh_my_lint_lib::sql::splice_with_file_end(&document.text, fixes);
    write_atomic(&document.path, &text)?;
    if report_file_end
        && let Some(code) = code
        && let Some(fix) = fixes.last_mut()
        && let Err(index) = fix.applied_codes.binary_search_by(|known| known.as_str().cmp(code))
    {
        fix.applied_codes.insert(index, code.to_owned());
    }
    Ok(())
}

fn file_end_output(document: &oh_my_lint_lib::core::source::Document, text: &str, code: &str) -> FixOut {
    let file = display_path(&document.path);
    let patch = oh_my_lint_lib::core::diff::unified(&file, &document.text, text);
    let rule = oh_my_lint_lib::core::model::Rule::id(&oh_my_lint_lib::sql::SqlRule::default());
    FixOut {
        file,
        block_range: block_range(document, text.len() - 1, document.text.len()),
        fixed_text: "\n".to_owned(),
        patch,
        applied: vec![rule.to_owned()],
        applied_codes: vec![code.to_owned()],
        skipped: Vec::new(),
        remaining: Vec::new(),
        written: true,
    }
}

fn outputs(document: &oh_my_lint_lib::core::source::Document, fixes: Vec<oh_my_lint_lib::core::engine::FileFix>, written: bool) -> Vec<FixOut> {
    fixes
        .into_iter()
        .map(|fix| {
            let fixed_document = oh_my_lint_lib::core::source::Document { path: fix.path, text: fix.fixed, language: document.language, blocks: Vec::new() };
            let remaining = fix.remaining.into_iter().map(|finding| finding_output(Some(&fixed_document), finding)).collect();
            FixOut {
                file: display_path(&document.path),
                block_range: block_range(document, fix.block_span.start, fix.block_span.end),
                patch: oh_my_lint_lib::core::diff::unified(&display_path(&document.path), &fix.original, &fixed_document.text),
                fixed_text: fixed_document.text,
                applied: fix.applied,
                applied_codes: fix.applied_codes,
                skipped: fix.skipped.into_iter().map(|skip| SkippedOut { rule: skip.rule, reason: skip.reason }).collect(),
                remaining,
                written,
            }
        })
        .collect()
}

fn block_range(document: &oh_my_lint_lib::core::source::Document, start: usize, end: usize) -> String {
    let (start_line, start_column) = document.line_col(start);
    let (end_line, end_column) = document.line_col(end);
    format!("{start_line}:{start_column}-{end_line}:{end_column}")
}

fn finding_output(document: Option<&oh_my_lint_lib::core::source::Document>, finding: oh_my_lint_lib::core::model::Finding) -> FindingOut {
    let (line, column) = document.map_or((1, 1), |document| document.line_col(finding.span.start));
    FindingOut {
        file: document.map_or_else(|| "<fixed>".to_owned(), |document| display_path(&document.path)),
        line,
        column,
        rule: finding.rule,
        code: finding.code,
        severity: severity_name(finding.severity).to_owned(),
        message: finding.message,
        fixable: finding.fix.is_some(),
    }
}

fn print_outcomes(outcomes: &[FixOut], args: &FixArgs) {
    if args.json {
        if let Ok(text) = serde_json::to_string_pretty(outcomes) {
            println!("{text}");
        }
        return;
    }
    if args.diff {
        for outcome in outcomes {
            print!("{}", outcome.patch);
            print_applied_codes(&outcome.file, &outcome.block_range, &outcome.applied_codes);
        }
        return;
    }
    for outcome in outcomes {
        let action = if outcome.applied.is_empty() && outcome.applied_codes.is_empty() {
            "skipped"
        } else if outcome.written {
            "wrote"
        } else {
            "would change"
        };
        print!(
            "{action} {} [{}] applied={:?} skipped={:?}",
            outcome.file,
            outcome.block_range,
            outcome.applied,
            outcome.skipped.iter().map(|skip| skip.rule.as_str()).collect::<Vec<_>>()
        );
        if !outcome.applied_codes.is_empty() {
            print!(" applied_codes={:?}", outcome.applied_codes);
        }
        println!();
    }
    if outcomes.is_empty() {
        println!("no changes");
    }
}

fn rules(args: RulesArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    let (sql_id, sql_description, sql_codes) = oh_my_lint_lib::sql::rule_metadata();
    let mut rules = vec![RuleOut { id: sql_id, description: sql_description, codes: Some(sql_codes) }];
    rules.extend(
        oh_my_lint_lib::sh::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::py::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::dockerfile::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::rs::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::md::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::ts::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::kubectl::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::java::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    rules.extend(
        oh_my_lint_lib::core::comment::rule_families()
            .iter()
            .map(|family| RuleOut { id: family.id, description: family.description, codes: Some(family.codes) }),
    );
    if args.json {
        println!("{}", serde_json::to_string_pretty(&rules).map_err(json_error)?);
    } else {
        for rule in rules {
            println!("{:<16} {}", rule.id, rule.description);
            for doc in rule.codes.into_iter().flatten() {
                println!("  {:<14} {}", doc.code, doc.description);
            }
        }
    }
    Ok(0)
}

fn explain(args: ExplainArgs) -> oh_my_lint_lib::core::error::Result<u8> {
    let (sql_id, sql_description, sql_codes) = oh_my_lint_lib::sql::rule_metadata();
    if args.rule == sql_id {
        println!("{sql_id}");
        println!("{sql_description}");
        return Ok(0);
    }
    if let Some(doc) = sql_codes.iter().find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::sh::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::sh::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::py::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::py::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::dockerfile::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::dockerfile::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::rs::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::rs::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::md::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::md::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::ts::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::ts::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::kubectl::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::kubectl::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::java::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::java::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    if let Some(family) = oh_my_lint_lib::core::comment::rule_families().iter().find(|family| family.id == args.rule) {
        println!("{}", family.id);
        println!("{}", family.description);
        return Ok(0);
    }
    if let Some(doc) = oh_my_lint_lib::core::comment::rule_families().iter().flat_map(|family| family.codes).find(|doc| doc.code == args.rule) {
        print_rule_doc(doc);
        return Ok(0);
    }
    Err(oh_my_lint_lib::core::error::Error::Rejected(format!("unknown rule: {}", args.rule)))
}

fn print_rule_doc(doc: &oh_my_lint_lib::core::model::RuleDoc) {
    println!("{}\n{}", doc.code, doc.description);
    println!("Applies to: {}\nWhen: {}\nLayout: {}\nRationale: {}", doc.applies_to, doc.when, doc.layout, doc.rationale);
    println!("\nBefore:\n{}\n\nAfter:\n{}", doc.before, doc.after);
}

fn source_kind(path: &std::path::Path) -> Option<SourceKind> {
    language_kind(path).or_else(|| comment_syntax(path).map(|_| SourceKind::Comments))
}

/// Files whose comments start with `//` or are delimited by `/* */`.
const SLASH_EXTENSIONS: &[&str] = &[
    "c", "cc", "cpp", "cs", "cts", "cxx", "dart", "go", "gradle", "h", "hh", "hpp", "hxx", "java", "js", "jsx", "kt", "kts", "m", "mjs", "mm", "mts", "rs", "scala", "swift", "ts", "tsx",
];
/// Files whose comments start with `#`.
const HASH_EXTENSIONS: &[&str] = &[
    "bats",
    "cmake",
    "dockerfile",
    "ex",
    "exs",
    "jl",
    "nix",
    "properties",
    "py",
    "pyi",
    "r",
    "rb",
    "sh",
    "toml",
    "yaml",
    "yml",
];
/// Files whose comments start with `--`.
const DASH_EXTENSIONS: &[&str] = &["adb", "ada", "elm", "hs", "lua", "sql", "vhdl"];
/// Files whose comments are delimited by `<!-- -->`.
const MARKUP_EXTENSIONS: &[&str] = &["htm", "html", "md", "mdx", "svg", "xhtml", "xml"];
/// Extension-less files whose comments start with `#`.
const HASH_NAMES: &[&str] = &[
    ".bash_profile",
    ".bashrc",
    ".clang-format",
    ".editorconfig",
    ".gitconfig",
    ".gitignore",
    ".prettierignore",
    ".zprofile",
    ".zshrc",
    "Dockerfile",
    "Justfile",
    "Makefile",
    "rust-toolchain",
];

/// Resolve the comment syntax of a path from its extension or file name.
fn comment_syntax(path: &std::path::Path) -> Option<oh_my_lint_lib::core::comment::Syntax> {
    use oh_my_lint_lib::core::comment::Syntax;

    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default();
    if SLASH_EXTENSIONS.contains(&extension) {
        Some(Syntax::Slash)
    } else if DASH_EXTENSIONS.contains(&extension) {
        Some(Syntax::Dash)
    } else if MARKUP_EXTENSIONS.contains(&extension) {
        Some(Syntax::Markup)
    } else if HASH_EXTENSIONS.contains(&extension) || HASH_NAMES.contains(&name) {
        Some(Syntax::Hash)
    } else {
        None
    }
}

fn comment_options(path: &std::path::Path) -> oh_my_lint_lib::core::comment::Options {
    let python = path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| matches!(extension, "py" | "pyi"));
    oh_my_lint_lib::core::comment::Options { docstrings: python }
}

fn language_kind(path: &std::path::Path) -> Option<SourceKind> {
    use oh_my_lint_lib::sh::Dialect;

    let name = path.file_name().and_then(|name| name.to_str());
    if name.is_some_and(|name| name.ends_with(".d.ts")) {
        return None;
    }
    if name == Some("pyproject.toml") {
        return Some(SourceKind::Python);
    }
    if matches!(
        name,
        Some("Cargo.toml" | "rustfmt.toml" | ".rustfmt.toml" | "clippy.toml" | ".clippy.toml" | "rust-toolchain.toml" | "rust-toolchain")
    ) || name == Some("config.toml") && path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()) == Some(".cargo")
    {
        return Some(SourceKind::Rust);
    }
    match name {
        Some(".bashrc" | ".bash_profile") => Some(SourceKind::Shell(Some(Dialect::Bash))),
        Some(".zshrc" | ".zprofile") => Some(SourceKind::Shell(Some(Dialect::Zsh))),
        Some("Dockerfile") => Some(SourceKind::Dockerfile),
        _ => match path.extension().and_then(|extension| extension.to_str()) {
            Some("sql") => Some(SourceKind::Sql(oh_my_lint_lib::sql::Dialect::default())),
            Some("sh") => Some(SourceKind::Shell(None)),
            Some("py" | "pyi") => Some(SourceKind::Python),
            Some("dockerfile") => Some(SourceKind::Dockerfile),
            Some("rs") => Some(SourceKind::Rust),
            Some("md") => Some(SourceKind::Markdown),
            Some("ts" | "tsx" | "mts" | "cts") => Some(SourceKind::Ts),
            Some("yaml" | "yml") => Some(SourceKind::Kubectl),
            Some("java") => Some(SourceKind::Java),
            _ => None,
        },
    }
}

fn require_source_kind(path: &std::path::Path) -> oh_my_lint_lib::core::error::Result<SourceKind> {
    source_kind(path).ok_or_else(|| oh_my_lint_lib::core::error::Error::Unsupported(format!("unsupported source file: {}", path.display())))
}

fn load_paths(paths: &[std::path::PathBuf], dialect: Option<DialectArg>, workspace: bool) -> oh_my_lint_lib::core::error::Result<Vec<InputDocument>> {
    let dialect = dialect.map(SourceKind::from);
    let mut documents = Vec::new();
    let mut saw_source = false;
    let mut matched_dialect = false;
    let mut load = |path: &std::path::Path, kind: SourceKind| {
        saw_source = true;
        let kind = if let Some(dialect) = dialect
            && kind.language() == dialect.language()
        {
            matched_dialect = true;
            dialect
        } else {
            kind
        };
        let input = InputDocument::load(path, kind)?;
        if !input.document.blocks.is_empty() {
            documents.push(input);
        }
        Ok(())
    };
    for path in paths {
        if path.is_dir() {
            collect_directory(path, &mut load)?;
        } else if path.is_file() {
            let kind = require_source_kind(path)?;
            if workspace && matches!(kind, SourceKind::Rust) && path.file_name().and_then(|name| name.to_str()) == Some("Cargo.toml") {
                let mut manifest_paths = vec![path.clone()];
                manifest_paths.extend(oh_my_lint_lib::rs::workspace_manifest_paths(path)?);
                let mut seen = std::collections::HashSet::new();
                for manifest_path in manifest_paths {
                    let key = std::fs::canonicalize(&manifest_path).unwrap_or_else(|_| manifest_path.clone());
                    if seen.insert(key) {
                        let kind = require_source_kind(&manifest_path)?;
                        load(&manifest_path, kind)?;
                    }
                }
            } else {
                load(path, kind)?;
            }
        } else {
            return Err(oh_my_lint_lib::core::error::Error::Rejected(format!("path not found: {}", path.display())));
        }
    }
    if let Some(dialect) = dialect
        && saw_source
        && !matched_dialect
    {
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Python)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for python inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Dockerfile)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for dockerfile inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Rust)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for rust inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Markdown)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for markdown inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Ts)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for typescript inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Kubectl)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for kubectl inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Java)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for java inputs".to_owned()));
        }
        if !documents.is_empty() && documents.iter().all(|input| matches!(input.kind, SourceKind::Comments)) {
            return Err(oh_my_lint_lib::core::error::Error::Rejected("--dialect is not supported for comment-only inputs".to_owned()));
        }
        return Err(dialect.dialect_language_error());
    }
    documents.sort_by(|left, right| left.document.path.cmp(&right.document.path));
    Ok(documents)
}

fn collect_directory(directory: &std::path::Path, load: &mut impl FnMut(&std::path::Path, SourceKind) -> oh_my_lint_lib::core::error::Result<()>) -> oh_my_lint_lib::core::error::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if path.symlink_metadata().is_ok_and(|metadata| metadata.file_type().is_symlink()) {
                continue;
            }
            if SKIP_DIRECTORIES.iter().any(|skip| name.to_string_lossy() == *skip) {
                continue;
            }
            collect_directory(&path, load)?;
            continue;
        }
        if let Some(kind) = source_kind(&path)
            && path.is_file()
        {
            load(&path, kind)?;
        }
    }
    Ok(())
}

fn stdin_input(filename: Option<&std::path::Path>, lang: Option<LanguageArg>, dialect: Option<DialectArg>) -> oh_my_lint_lib::core::error::Result<(std::path::PathBuf, SourceKind)> {
    let kind = match lang {
        Some(LanguageArg::Sql) => SourceKind::Sql(oh_my_lint_lib::sql::Dialect::default()),
        Some(LanguageArg::Sh) => SourceKind::Shell(None),
        Some(LanguageArg::Py) => SourceKind::Python,
        Some(LanguageArg::Dockerfile) => SourceKind::Dockerfile,
        Some(LanguageArg::Rs) => SourceKind::Rust,
        Some(LanguageArg::Md) => SourceKind::Markdown,
        Some(LanguageArg::Ts) => SourceKind::Ts,
        Some(LanguageArg::Kubectl) => SourceKind::Kubectl,
        Some(LanguageArg::Java) => SourceKind::Java,
        None => {
            let path = filename.ok_or_else(|| oh_my_lint_lib::core::error::Error::Rejected("--stdin needs --stdin-filename or --lang sql|sh|py|dockerfile|rs|md|ts|kubectl|java".to_owned()))?;
            require_source_kind(path)?
        }
    };
    let kind = kind.with_dialect(dialect)?;
    let path = filename.map(std::path::Path::to_path_buf).unwrap_or_else(|| match kind {
        SourceKind::Sql(_) => std::path::PathBuf::from("stdin.sql"),
        SourceKind::Shell(_) => std::path::PathBuf::from("stdin.sh"),
        SourceKind::Python => std::path::PathBuf::from("stdin.py"),
        SourceKind::Dockerfile => std::path::PathBuf::from("stdin.dockerfile"),
        SourceKind::Rust => std::path::PathBuf::from("stdin.rs"),
        SourceKind::Markdown => std::path::PathBuf::from("stdin.md"),
        SourceKind::Ts => std::path::PathBuf::from("stdin.ts"),
        SourceKind::Kubectl => std::path::PathBuf::from("stdin.yaml"),
        SourceKind::Java => std::path::PathBuf::from("stdin.java"),
        SourceKind::Comments => std::path::PathBuf::from("stdin.txt"),
    });
    Ok((path, kind))
}

fn write_atomic(path: &std::path::Path, text: &str) -> oh_my_lint_lib::core::error::Result<()> {
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let file_name = path.file_name().map_or_else(|| "stdin".into(), |name| name.to_string_lossy());
    let temporary = parent.join(format!(".{file_name}.oh-my-lint.tmp"));
    {
        let mut file = std::fs::File::create(&temporary)?;
        std::io::Write::write_all(&mut file, text.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn write_source_atomic(path: &std::path::Path, text: &str, language: &str) -> oh_my_lint_lib::core::error::Result<()> {
    use std::io::Write as _;
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err(oh_my_lint_lib::core::error::Error::Rejected(format!(
            "{}: refusing to replace a non-regular {language} file",
            path.display()
        )));
    }
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().expect("regular file name"));
    name.push(format!(".{}.oh-my-lint.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.set_permissions(metadata.permissions())?;
        file.sync_all()
    })();
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(Into::into)
}

fn display_path(path: &std::path::Path) -> String {
    path.strip_prefix(std::env::current_dir().unwrap_or_default()).unwrap_or(path).display().to_string()
}

fn severity_name(severity: oh_my_lint_lib::core::model::Severity) -> &'static str {
    match severity {
        oh_my_lint_lib::core::model::Severity::Error => "error",
        oh_my_lint_lib::core::model::Severity::Warning => "warning",
    }
}

fn json_error(error: serde_json::Error) -> oh_my_lint_lib::core::error::Error {
    oh_my_lint_lib::core::error::Error::Unsupported(format!("json: {error}"))
}
