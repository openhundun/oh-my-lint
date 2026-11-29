//! 其余 DDL 版式：`CREATE INDEX`（D6）、`ALTER TABLE`（D7）、`CREATE TABLE AS`（D8）。

use std::fmt::Write;

use crate::span::Span;
use crate::sql::decision;
use crate::sql::lexer::{Kind, Token, tokens};
use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::Mode;
use crate::sql::rules::Changes;
use crate::sql::splitter::split_elements;

/// `ddl_misc` 负责的三类语句。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LayoutKind {
    CreateIndex(Span),
    AlterTable,
    CreateTableAs(usize),
}

#[oh_my_lint_macros::clause_rules(applies_to = "CREATE INDEX statements")]
pub(crate) enum CreateIndexRule {
    #[rule(
        code = "inline-create-index",
        description = "Keep CREATE INDEX on one line",
        trigger = "A CREATE INDEX statement is split across lines or has noncanonical inline spacing.",
        layout = "Keep the index definition, options, and predicate on one line, with a space before structural parentheses.",
        rationale = "A compact definition makes related indexes easy to scan together.",
        before = "create index orders_customer_idx\n    on orders (customer_id);",
        after = "create index orders_customer_idx on orders (customer_id);"
    )]
    Inline,
}

#[oh_my_lint_macros::clause_rules(input(count: usize), output = Mode, applies_to = "ALTER TABLE action lists")]
#[derive(Clone, Copy)]
pub(crate) enum AlterActionStrategy {
    #[rule(
        code = "break-alter-actions",
        when = count >= 3,
        output = Mode::Break,
        description = "Break long ALTER TABLE action lists",
        trigger = "The statement has at least three top-level actions.",
        layout = "Keep the header on its own line and begin each action on a new line indented by four spaces.",
        rationale = "Separate lines make several table changes easy to distinguish.",
        before = "alter table t add column a int, drop column b, alter column c set default 0;",
        after = "alter table t\n    add column a int,\n    drop column b,\n    alter column c set default 0;",
    )]
    BreakActions,
    #[rule(
        code = "inline-alter-actions",
        otherwise,
        output = Mode::Inline,
        description = "Keep short ALTER TABLE action lists inline",
        trigger = "The statement has fewer than three top-level actions.",
        layout = "Begin the actions on the header line and separate them with a comma and a space; a complex EXCLUDE can still break internally.",
        rationale = "A short list of actions does not need another level of indentation.",
        before = "alter table items\n    add column note text,\n    drop column obsolete;",
        after = "alter table items add column note text, drop column obsolete;",
    )]
    InlineActions,
}

#[oh_my_lint_macros::clause_rules(applies_to = "Multiline ALTER TABLE ADD COLUMN lists")]
pub(crate) enum AlterColumnRule {
    #[rule(
        code = "align-alter-add-columns",
        description = "Align columns in a run of ADD COLUMN actions",
        trigger = "Every action in a multiline ALTER TABLE defines an added column with the same ADD prefix.",
        layout = "Align types beneath one another, and align the start of constraints in rows that have them.",
        rationale = "Consistent columns make the new names, types, and constraints easier to compare.",
        before = "alter table t\n    add column a int,\n    add column longer text,\n    add column b bigint;",
        after = "alter table t\n    add column a      int,\n    add column longer text,\n    add column b      bigint;"
    )]
    Align,
}

#[oh_my_lint_macros::clause_rules(input(elements: &[String]), output = Mode, applies_to = "ALTER TABLE ADD EXCLUDE constraints")]
#[derive(Clone, Copy)]
pub(crate) enum AlterExcludeStrategy {
    #[rule(
        code = "break-alter-exclude-list",
        when = elements.len() >= 4 || elements.iter().any(|element| decision::is_complex(element, "exclude")),
        output = Mode::Break,
        description = "Break long or complex ALTER TABLE exclusion lists",
        trigger = "The EXCLUDE list has at least four elements or contains a complex expression.",
        layout = "Put each element on its own line and place USING, when present, on a line beneath EXCLUDE.",
        rationale = "Separate lines make the excluded expressions and their operators easy to pair.",
        before = "alter table reservation add exclude using gist (a with =, b with =, c with =, d with =);",
        after = "alter table reservation add exclude\n    using gist (\n        a with =,\n        b with =,\n        c with =,\n        d with =\n    );",
    )]
    BreakList,
    #[rule(
        code = "inline-alter-exclude-list",
        otherwise,
        output = Mode::Inline,
        description = "Keep short, simple ALTER TABLE exclusion lists inline",
        trigger = "The EXCLUDE list has one to three elements and none is complex.",
        layout = "Keep the EXCLUDE action, access method, and elements together on one line.",
        rationale = "A short list stays readable next to its access method.",
        before = "alter table reservation add exclude\n    using gist (\n        during with &&\n    );",
        after = "alter table reservation add exclude using gist (during with &&);",
    )]
    InlineList,
}

#[oh_my_lint_macros::clause_rules(applies_to = "CREATE TABLE AS clauses")]
pub(crate) enum CtasClauseRule {
    #[rule(
        code = "place-ctas-clause",
        description = "Keep the CREATE TABLE AS header and query wrapper together",
        trigger = "The header, AS keyword, query parentheses, or data option is not in its expected position.",
        layout = "Keep the header through AS and the opening parenthesis on one line; put WITH NO DATA after the closing parenthesis on the same line.",
        rationale = "The wrapper separates the table definition from the query and its data option.",
        before = "create table snapshot as select id from source;",
        after = "create table snapshot as (select id from source);"
    )]
    Place,
}

#[oh_my_lint_macros::clause_rules(input(body: &str), output = Mode, applies_to = "CREATE TABLE AS query bodies")]
#[derive(Clone, Copy)]
pub(crate) enum CtasBodyStrategy {
    #[rule(
        code = "inline-simple-ctas-body",
        when = !starts_ctas_select(body) || decision::is_simple(body),
        output = Mode::Inline,
        description = "Keep simple CREATE TABLE AS query bodies inline",
        trigger = "The body is a simple query or does not start with SELECT or WITH.",
        layout = "Keep the body on one line between the parentheses.",
        rationale = "A compact body reads naturally as part of the table definition.",
        before = "create table snapshot as (select id\nfrom source);",
        after = "create table snapshot as (select id from source);",
    )]
    InlineBody,
    #[rule(
        code = "break-ctas-query-body",
        otherwise,
        output = Mode::Break,
        description = "Break complex CREATE TABLE AS query bodies",
        trigger = "The body starts with SELECT or WITH and is not a simple query.",
        layout = "Put the query on new lines indented by four spaces and put the closing parenthesis on its own unindented line.",
        rationale = "A complex query needs room for its own clause layout without obscuring the table definition.",
        before = "create table snapshot as (\n    select a, b, c\n    from source\n    group by 1, 2, 3);",
        after = "create table snapshot as (\n    select a, b, c\n    from source\n    group by 1, 2, 3\n);",
    )]
    BreakBody,
}

/// 关键字后括号保留一个空格（R39 的关键字一侧）。
const KEYWORD_PARENS: [&str; 31] = [
    "and",
    "as",
    "attach",
    "between",
    "by",
    "check",
    "constraint",
    "default",
    "exclude",
    "for",
    "foreign",
    "from",
    "identity",
    "in",
    "include",
    "not",
    "on",
    "opclass",
    "or",
    "partition",
    "primary",
    "references",
    "reset",
    "select",
    "set",
    "unique",
    "using",
    "values",
    "where",
    "with",
    "without",
];

/// 关键字后跟限定名再跟括号时仍需留空格的引导词。
const QUALIFIED_KEYWORDS: [&str; 5] = ["by", "on", "references", "table", "using"];

#[cfg(test)]
fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    layout_traced(sql, dialect, &mut Changes::new(false))
}

/// 渲染 `CREATE INDEX`、`ALTER TABLE`、CTAS；无法渲染时返回 `None`。
pub(crate) fn layout_traced(sql: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    if crate::sql::lexer::has_comment(sql) {
        return None;
    }
    let normalized = crate::sql::token::normalize(sql);
    let statement = normalized.trim();
    let statement = statement.strip_suffix(';').unwrap_or(statement).trim_end();
    if statement.is_empty() {
        return None;
    }
    let flat = significant(statement);
    let mut local = Changes::new(changes.enabled());
    let output = match detect_kind(&flat)? {
        LayoutKind::CreateIndex(index) => render_index(statement, index, &mut local),
        LayoutKind::AlterTable => render_alter(statement, &flat, &mut local)?,
        LayoutKind::CreateTableAs(as_index) => render_ctas(statement, &flat, as_index, dialect, &mut local)?,
    };
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !local.is_empty() && trimmed != statement {
        changes.extend_mapped(local, statement, sql);
    }
    Some(if trimmed.len() == output.len() { output } else { trimmed.to_owned() })
}

/// 只看语句开头：`create [unique|fulltext|spatial] index`、`alter table`、
/// 带顶层 `as` 的 `create ... table`；其余返回 `None`。
fn detect_kind(flat: &[Token]) -> Option<LayoutKind> {
    if word_is(flat.first(), "create") {
        let mut index = 1;
        if word_is(flat.get(index), "unique") || word_is(flat.get(index), "fulltext") || word_is(flat.get(index), "spatial") {
            index += 1;
        }
        if let Some(token) = flat.get(index).filter(|token| word_is(Some(token), "index")) {
            return Some(LayoutKind::CreateIndex(token_span(token)));
        }
        return depth_zero_word(flat, "as").map(LayoutKind::CreateTableAs);
    }
    if word_is(flat.first(), "alter") && word_is(flat.get(1), "table") {
        return Some(LayoutKind::AlterTable);
    }
    None
}

/// D6：整条语句压成一行，关键字括号与访问方法括号补空格。
fn render_index(statement: &str, index: Span, changes: &mut Changes) -> String {
    let output = space_parens(&inline(statement));
    if changes.enabled() && statement != output {
        changes.record(index, CreateIndexRule::Inline.doc());
    }
    output
}

/// D7：`alter table <name>` 与顶层 action 分离；1–2 个 action 同行，3 个以上逐行。
fn render_alter(statement: &str, flat: &[Token], changes: &mut Changes) -> Option<String> {
    let header_end = alter_header_end(flat)?;
    let header = &statement[..header_end];
    let mut output = space_parens(&inline(header.trim()));
    let rest = statement[header_end..].trim();
    let mut action_layout_changed = changes.enabled() && header != output;
    if rest.is_empty() {
        if action_layout_changed {
            changes.record(token_span(&flat[0]), AlterActionStrategy::select(0).doc());
        }
        return Some(output);
    }
    let actions = split_elements("alter", rest);
    if actions.is_empty() {
        return None;
    }
    let strategy = AlterActionStrategy::select(actions.len());
    let multiline = strategy.mode() == Mode::Break;
    let base = if multiline { 4 } else { 0 };
    let mut rendered = actions.iter().map(|action| format_action(&action.text, base));
    // Alignment needs all rows; short lists can go straight to the output.
    let formatted: Vec<_> = if multiline { rendered.by_ref().collect() } else { Vec::new() };
    let aligned = if multiline { align_add_columns(&formatted) } else { None };
    let mut cursor = header_end;
    for (index, (action, rendered)) in actions.iter().zip(formatted.into_iter().chain(rendered)).enumerate() {
        let gap = match (multiline, index == 0) {
            (true, true) => "\n    ",
            (true, false) => ",\n    ",
            (false, true) => " ",
            (false, false) => ", ",
        };
        let aligned = aligned.as_ref().map(|columns| &columns[index]);
        let text = aligned.map_or(rendered.text.as_str(), |column| column.text.as_str());
        if changes.enabled()
            && let Some(offset) = statement[cursor..].find(action.text.as_str())
        {
            let start = cursor + offset;
            action_layout_changed |= &statement[cursor..start] != gap;
            cursor = start + action.text.len();
            if action.text != text {
                let tokens = &flat[flat.partition_point(|token| token.start < start)..];
                let tokens = &tokens[..tokens.partition_point(|token| token.start + token.text.len() <= cursor)];
                if let Some(exclude) = rendered.exclude.filter(|_| text == rendered.text)
                    && let Some(keyword) = depth_zero_word(tokens, "exclude")
                {
                    changes.record(token_span(&tokens[keyword]), exclude.doc());
                } else if let Some(column) = aligned
                    && let Some(cells) = add_column_cells(tokens)
                {
                    action_layout_changed |= trace_aligned_column(statement, Span::new(start, cursor), cells, column, changes);
                } else {
                    action_layout_changed = true;
                }
            }
        }
        output.push_str(gap);
        output.push_str(text);
    }
    if changes.enabled() && (action_layout_changed || cursor < statement.len()) {
        changes.record(token_span(&flat[0]), strategy.doc());
    }
    Some(output)
}

/// `alter table` 头部结束字节：可选 `if exists` / `only`、限定名与继承标记 `*`。
fn alter_header_end(tokens: &[Token]) -> Option<usize> {
    if !word_is(tokens.first(), "alter") || !word_is(tokens.get(1), "table") {
        return None;
    }
    let mut index = 2;
    if word_is(tokens.get(index), "if") && word_is(tokens.get(index + 1), "exists") {
        index += 2;
    }
    if word_is(tokens.get(index), "only") {
        index += 1;
    }
    let name = tokens.get(index)?;
    if !matches!(name.kind, Kind::Word | Kind::QuotedIdent) {
        return None;
    }
    index += 1;
    while let Some(dot) = tokens.get(index) {
        let Some(next) = tokens.get(index + 1) else {
            break;
        };
        if dot.kind == Kind::Punct && dot.text == "." && matches!(next.kind, Kind::Word | Kind::QuotedIdent) {
            index += 2;
            continue;
        }
        break;
    }
    if tokens.get(index).is_some_and(|token| token.kind == Kind::Punct && token.text == "*") {
        index += 1;
    }
    tokens.get(index.checked_sub(1)?).map(|token| token.start + token.text.len())
}

/// 一个顶层 action：`exclude` 列表按 D4 断行，其余保持单行。
fn format_action(action: &str, base: usize) -> RenderedAction {
    let inline = inline(action);
    match format_exclude(&inline, base) {
        Some((text, strategy)) => RenderedAction { text, exclude: Some(strategy) },
        None => RenderedAction { text: space_parens(&inline), exclude: None },
    }
}

struct RenderedAction {
    text: String,
    exclude: Option<AlterExcludeStrategy>,
}

/// 多行 `add column` action：按列名、类型、其余约束对齐，同 CREATE TABLE 的字段列。
fn align_add_columns(actions: &[RenderedAction]) -> Option<Vec<AlignedColumn>> {
    let parsed: Vec<_> = actions.iter().map(|action| parse_add_column(&action.text)).collect::<Option<_>>()?;
    let prefix = &parsed.first()?.prefix;
    if parsed.iter().any(|column| &column.prefix != prefix) {
        return None;
    }
    let name_width = parsed.iter().map(|column| column.name.chars().count()).max()?;
    let type_width = parsed.iter().filter(|column| !column.rest.is_empty()).map(|column| column.ty.chars().count()).max().unwrap_or(0);
    Some(
        parsed
            .into_iter()
            .map(|column| {
                let mut text = format!("{} {:<name_width$}", column.prefix, column.name);
                let name = Span::new(column.prefix.len() + 1, column.prefix.len() + 1 + column.name.len());
                text.push(' ');
                let ty = Span::new(text.len(), text.len() + column.ty.len());
                let rest = if column.rest.is_empty() {
                    text.push_str(&column.ty);
                    None
                } else {
                    write!(text, "{:<type_width$} ", column.ty).expect("writing to a String is infallible");
                    let start = text.len();
                    text.push_str(&column.rest);
                    Some(start)
                };
                AlignedColumn { text, cells: ColumnCells { name, ty, rest } }
            })
            .collect(),
    )
}

struct AlignedColumn {
    text: String,
    cells: ColumnCells,
}

struct ColumnCells {
    name: Span,
    ty: Span,
    rest: Option<usize>,
}

fn trace_aligned_column(statement: &str, action: Span, original: ColumnCells, column: &AlignedColumn, changes: &mut Changes) -> bool {
    let rendered = &column.cells;
    let text = &column.text;
    let original_type_gap = original.rest.map(|rest| &statement[original.ty.end..rest]);
    let rendered_type_gap = rendered.rest.map(|rest| &text[rendered.ty.end..rest]);
    if statement[original.name.end..original.ty.start] != text[rendered.name.end..rendered.ty.start] || original_type_gap != rendered_type_gap {
        changes.record(original.name, AlterColumnRule::Align.doc());
    }
    // Padding belongs to the alignment rule; other action text still belongs to action layout.
    statement[action.start..original.name.end] != text[..rendered.name.end]
        || statement[original.ty.start..original.ty.end] != text[rendered.ty.start..rendered.ty.end]
        || original.rest.map(|rest| &statement[rest..action.end]) != rendered.rest.map(|rest| &text[rest..])
}

struct AddColumn<'a> {
    prefix: String,
    name: &'a str,
    ty: String,
    rest: String,
}

/// `add [column] [if not exists] <name> <type> [constraints]`。
fn parse_add_column(action: &str) -> Option<AddColumn<'_>> {
    let cells = add_column_cells(&significant(action))?;
    let mut prefix = inline(&action[..cells.name.start]);
    prefix.truncate(prefix.trim_end().len());
    let name = &action[cells.name.start..cells.name.end];
    let ty = inline(&action[cells.ty.start..cells.ty.end]);
    let rest = cells.rest.map_or_else(String::new, |start| inline(&action[start..]));
    (!prefix.is_empty() && !ty.is_empty()).then_some(AddColumn { prefix, name, ty, rest })
}

fn add_column_cells(flat: &[Token]) -> Option<ColumnCells> {
    if !word_is(flat.first(), "add") {
        return None;
    }
    let mut index = 1;
    if word_is(flat.get(index), "column") {
        index += 1;
    }
    if word_is(flat.get(index), "if") && word_is(flat.get(index + 1), "not") && word_is(flat.get(index + 2), "exists") {
        index += 3;
    }
    let name = flat.get(index)?;
    if !matches!(name.kind, Kind::Word | Kind::QuotedIdent) {
        return None;
    }
    let type_start = index + 1;
    if type_start >= flat.len() {
        return None;
    }
    let mut depth = 0i32;
    let mut type_end = flat.len();
    for (index, token) in flat.iter().enumerate().skip(type_start) {
        if token.kind == Kind::Punct {
            match token.text {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            continue;
        }
        if depth == 0 && column_boundary(flat, index) {
            type_end = index;
            break;
        }
    }
    if type_end == type_start {
        return None;
    }
    let ty = Span::new(flat[type_start].start, token_span(&flat[type_end - 1]).end);
    Some(ColumnCells { name: token_span(name), ty, rest: flat.get(type_end).map(|token| token.start) })
}

/// 列类型之后开始列约束的关键字。
fn column_boundary(tokens: &[Token], index: usize) -> bool {
    let Some(token) = tokens.get(index) else {
        return false;
    };
    if token.kind != Kind::Word {
        return false;
    }
    match token.text.to_ascii_lowercase().as_str() {
        "storage" | "compression" | "collate" | "default" | "generated" | "unique" | "check" | "references" | "primary" | "constraint" | "null" => true,
        "not" => word_is(tokens.get(index + 1), "null"),
        _ => false,
    }
}

/// `add [constraint <name>] exclude ...`：元素 ≥4 或含复杂表达式时按 D4 断行。
fn format_exclude(flat_text: &str, base: usize) -> Option<(String, AlterExcludeStrategy)> {
    let flat = significant(flat_text);
    if !word_is(flat.first(), "add") {
        return None;
    }
    let exclude = depth_zero_word(&flat, "exclude")?;
    let exclude_token = flat.get(exclude)?;
    let after_exclude = exclude + 1;
    let mut index = after_exclude;
    let has_method = word_is(flat.get(index), "using");
    if has_method {
        index += 1;
        let mut words = 0;
        while let Some(token) = flat.get(index) {
            if matches!(token.kind, Kind::Word | Kind::QuotedIdent) {
                words += 1;
                index += 1;
            } else if token.kind == Kind::Punct && token.text == "." {
                index += 1;
            } else {
                break;
            }
        }
        if words == 0 {
            return None;
        }
    }
    let open = flat.get(index)?;
    if open.kind != Kind::Punct || open.text != "(" {
        return None;
    }
    let close = matching_paren(&flat, index)?;
    let close_token = flat.get(close)?;
    let inner = &flat_text[open.start + 1..close_token.start];
    let elements: Vec<_> = split_elements("exclude", inner).into_iter().map(|element| space_parens(&inline(&element.text))).collect();
    if elements.is_empty() {
        return None;
    }
    let strategy = AlterExcludeStrategy::select(&elements);
    if strategy.mode() == Mode::Inline {
        return Some((space_parens(flat_text), strategy));
    }
    let before = flat_text[..exclude_token.start].trim_end();
    let method = flat_text[exclude_token.start + exclude_token.text.len()..open.start].trim();
    let mut lines: Vec<String> = Vec::new();
    let (element_indent, close_indent) = if method.is_empty() {
        lines.push(format!("{before} exclude ("));
        (base + 4, base)
    } else {
        lines.push(format!("{before} exclude"));
        lines.push(format!("{}{} (", indent(base + 4), method));
        (base + 8, base + 4)
    };
    for (index, element) in elements.iter().enumerate() {
        let comma = if index + 1 < elements.len() { "," } else { "" };
        lines.push(format!("{}{element}{comma}", indent(element_indent)));
    }
    let tail_start = close_token.start + close_token.text.len();
    let (tail_head, segments) = exclude_tail(&flat_text[tail_start..]);
    let mut close_line = format!("{})", indent(close_indent));
    if !tail_head.is_empty() {
        close_line.push(' ');
        close_line.push_str(&tail_head);
    }
    lines.push(close_line);
    for segment in segments {
        lines.push(format!("{}{}", indent(base + 4), space_parens(&inline(&segment))));
    }
    Some((lines.join("\n"), strategy))
}

/// `exclude (...)` 之后的 `no inherit` / `include` / `with` / `using index` / `where` 分段。
fn exclude_tail(tail: &str) -> (String, Vec<String>) {
    let flat = significant(tail);
    let mut marks: Vec<usize> = Vec::new();
    let mut depth: i32 = 0;
    for token in &flat {
        if token.kind == Kind::Punct && token.text == "(" {
            depth += 1;
            continue;
        }
        if token.kind == Kind::Punct && token.text == ")" {
            depth -= 1;
            continue;
        }
        if depth != 0 || token.kind != Kind::Word {
            continue;
        }
        let lower = token.text.to_ascii_lowercase();
        if matches!(lower.as_str(), "include" | "using" | "where" | "with") {
            marks.push(token.start);
        }
    }
    let Some(first) = marks.first().copied() else {
        return (tail.trim().to_owned(), Vec::new());
    };
    let head = tail[..first].trim().to_owned();
    let mut segments = Vec::with_capacity(marks.len());
    for (index, start) in marks.iter().enumerate() {
        let end = marks.get(index + 1).copied().unwrap_or(tail.len());
        segments.push(tail[*start..end].trim().to_owned());
    }
    (head, segments)
}

/// D8：header 单行；简单或非 `select` 查询体同行，复杂查询体 `as (` 换行、+4、`)` 回 0。
fn render_ctas(statement: &str, flat: &[Token], as_index: usize, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    if !create_table_before(flat, as_index) {
        return None;
    }
    let keyword = token_span(flat.get(as_index)?);
    let header = space_parens(&inline(statement[..keyword.start].trim_end()));
    let rest = statement[keyword.end..].trim_start();
    if rest.is_empty() {
        return None;
    }
    let rest_start = statement.len() - rest.len();
    let body = ctas_body(rest)?;
    let inner = body.inner;
    let strategy = CtasBodyStrategy::select(inner);
    let clause_changed =
        changes.enabled() && (statement[..keyword.start].strip_suffix(' ') != Some(header.as_str()) || &statement[keyword.end..rest_start] != " " || body.offset == 0 || body.tail != body.suffix);
    let mut output = format!("{header} as (");
    let body_changed;
    if strategy.mode() == Mode::Inline {
        let rendered = space_parens(&inline(inner));
        body_changed = changes.enabled() && inner != rendered;
        output.push_str(&rendered);
        output.push(')');
    } else {
        let (dedented, margin) = dedent_body(inner);
        let normalized = crate::sql::token::normalize(&dedented);
        let mut nested = Changes::new(changes.enabled());
        let formatted = crate::sql::fix::format_with_trace(&normalized, dialect, &mut nested).ok()?;
        let formatted = formatted.trim();
        if formatted.is_empty() {
            return None;
        }
        // Compare only the outer margin here; changes inside it belong to the query's rules.
        body_changed = changes.enabled() && (margin != 4 || !inner.starts_with("\n    ") || &inner[inner.trim_end().len()..] != "\n");
        nested.remap(&normalized, inner);
        changes.extend(nested, rest_start + body.offset);
        output.push('\n');
        for (index, line) in formatted.lines().enumerate() {
            if index > 0 {
                output.push('\n');
            }
            if !line.is_empty() {
                output.push_str("    ");
            }
            output.push_str(line);
        }
        output.push_str("\n)");
    }
    output.push_str(body.suffix);
    if clause_changed {
        changes.record(keyword, CtasClauseRule::Place.doc());
    }
    if body_changed {
        changes.record(keyword, strategy.doc());
    }
    Some(output)
}

/// 去掉查询体各行共有的缩进，再交给 DQL 修复器重新排版。
fn dedent_body(text: &str) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let mut start = 0;
    while start < lines.len() && lines[start].trim().is_empty() {
        start += 1;
    }
    let mut end = lines.len();
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if start >= end {
        return (text.trim().to_owned(), 0);
    }
    let min = lines[start..end]
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let mut output = String::new();
    for (index, line) in lines[start..end].iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        if line.trim().is_empty() {
            continue;
        }
        output.push_str(line.get(min..).unwrap_or_else(|| line.trim_start_matches(' ')));
    }
    (output, min)
}

struct CtasBody<'a> {
    inner: &'a str,
    offset: usize,
    tail: &'a str,
    suffix: &'static str,
}

/// 拆出查询体与尾部；查询体统一去括号重排，默认 `with data` 省略。
fn ctas_body(rest: &str) -> Option<CtasBody<'_>> {
    let flat = significant(rest);
    let (inner, offset, tail) = if rest.starts_with('(') {
        let close = matching_paren(&flat, 0)?;
        let close = token_span(flat.get(close)?);
        (&rest[1..close.start], 1, &rest[close.end..])
    } else {
        let (inner, tail) = split_trailing_data(rest, &flat);
        (inner, 0, tail)
    };
    let suffix = ctas_suffix(tail.trim())?;
    Some(CtasBody { inner, offset, tail, suffix })
}

/// 把尾部规范成空或 `with no data`；无法识别的尾部视为不可渲染。
fn ctas_suffix(suffix: &str) -> Option<&'static str> {
    let suffix = space_parens(&inline(suffix));
    if suffix.is_empty() {
        return Some("");
    }
    if suffix.eq_ignore_ascii_case("with no data") {
        return Some(" with no data");
    }
    if suffix.eq_ignore_ascii_case("with data") {
        return Some("");
    }
    None
}

/// 无括号查询体末尾的 `with [no] data` 单独拆出。
fn split_trailing_data<'a>(rest: &'a str, flat: &[Token]) -> (&'a str, &'a str) {
    let len = flat.len();
    let end = if len >= 3 && word_is(flat.get(len - 1), "data") && word_is(flat.get(len - 2), "no") && word_is(flat.get(len - 3), "with") {
        flat[len - 3].start
    } else if len >= 2 && word_is(flat.get(len - 1), "data") && word_is(flat.get(len - 2), "with") {
        flat[len - 2].start
    } else {
        rest.len()
    };
    let inner = rest[..end].trim_end();
    (inner, &rest[inner.len()..])
}

/// `create` 与顶层 `as` 之间必须出现 `table`。
fn create_table_before(tokens: &[Token], as_index: usize) -> bool {
    let mut depth: i32 = 0;
    for token in &tokens[..as_index] {
        if token.kind == Kind::Punct && token.text == "(" {
            depth += 1;
            continue;
        }
        if token.kind == Kind::Punct && token.text == ")" {
            depth -= 1;
            continue;
        }
        if depth == 0 && token.kind == Kind::Word && token.text.eq_ignore_ascii_case("table") {
            return true;
        }
    }
    false
}

fn starts_ctas_select(text: &str) -> bool {
    tokens(text)
        .into_iter()
        .find(|token| token.kind == Kind::Word)
        .is_some_and(|word| word.text.eq_ignore_ascii_case("select") || word.text.eq_ignore_ascii_case("with"))
}

fn significant(text: &str) -> Vec<Token<'_>> {
    let mut flat = tokens(text);
    flat.retain(|token| token.kind != Kind::Whitespace);
    flat
}

/// 把任意空白压成单行；是否存在空白与是否保留空格分开决策。
fn inline(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut seen: Vec<Token> = Vec::new();
    let mut gap = false;
    for token in tokens(text) {
        if token.kind == Kind::Whitespace {
            if !seen.is_empty() {
                gap = true;
            }
            continue;
        }
        if gap && keep_space(&seen, token) {
            output.push(' ');
        }
        gap = false;
        output.push_str(token.text);
        seen.push(token);
    }
    output
}

/// 跨行空白处是否需要保留一个空格。
fn keep_space(seen: &[Token], next: Token) -> bool {
    let Some(previous) = seen.last() else {
        return false;
    };
    if next.kind == Kind::Punct {
        return match next.text {
            ")" | "]" | "," | ";" | "." | "::" | "[" => false,
            "(" => {
                if previous.kind == Kind::Word {
                    space_before_paren(seen)
                } else {
                    previous.kind == Kind::Punct && previous.text != ")"
                }
            }
            _ => true,
        };
    }
    if previous.kind == Kind::Punct {
        return !matches!(previous.text, "(" | "[" | "." | "::");
    }
    true
}

/// R39：结构性关键字与访问方法/表名后的括号补一个空格；函数调用保持紧贴。
fn space_parens(text: &str) -> String {
    let mut output = String::with_capacity(text.len() + 8);
    let mut seen: Vec<Token> = Vec::new();
    for token in tokens(text) {
        if token.kind == Kind::Whitespace {
            output.push_str(token.text);
            continue;
        }
        if token.kind == Kind::Punct && token.text == "(" && space_before_paren(&seen) && !output.ends_with(' ') {
            output.push(' ');
        }
        output.push_str(token.text);
        seen.push(token);
    }
    output
}

/// 括号前是否是关键字、`primary key`/`foreign key`、`set null` 或限定名引导词。
fn space_before_paren(seen: &[Token]) -> bool {
    let Some(previous) = seen.last() else {
        return false;
    };
    if previous.kind != Kind::Word {
        return false;
    }
    let lower = previous.text.to_ascii_lowercase();
    if KEYWORD_PARENS.contains(&lower.as_str()) {
        return true;
    }
    let before = seen.len().checked_sub(2).and_then(|index| seen.get(index));
    if lower == "key"
        && let Some(before) = before
        && before.kind == Kind::Word
        && matches!(before.text.to_ascii_lowercase().as_str(), "primary" | "foreign")
    {
        return true;
    }
    if lower == "null"
        && let Some(before) = before
        && before.kind == Kind::Word
        && before.text.eq_ignore_ascii_case("set")
    {
        return true;
    }
    // 表达式后的 opclass 名（`myfunc(a, b) fop (opt=1)`）参数列表留空格。
    if let Some(before) = before
        && before.kind == Kind::Punct
        && before.text == ")"
    {
        return true;
    }
    if let Some(before) = word_before_qualified(seen)
        && before.kind == Kind::Word
    {
        let lower = before.text.to_ascii_lowercase();
        return QUALIFIED_KEYWORDS.contains(&lower.as_str());
    }
    false
}

/// `seen` 末尾的限定名（如 `schema.table`）之前的词。
fn word_before_qualified<'a>(seen: &'a [Token<'a>]) -> Option<&'a Token<'a>> {
    let mut index = seen.len().checked_sub(1)?;
    while index >= 2 {
        let dot = &seen[index - 1];
        if dot.kind != Kind::Punct || dot.text != "." {
            break;
        }
        index -= 2;
    }
    seen.get(index.checked_sub(1)?)
}

fn depth_zero_word(tokens: &[Token], word: &str) -> Option<usize> {
    let mut depth: i32 = 0;
    for (index, token) in tokens.iter().enumerate() {
        if token.kind == Kind::Punct && token.text == "(" {
            depth += 1;
            continue;
        }
        if token.kind == Kind::Punct && token.text == ")" {
            depth -= 1;
            continue;
        }
        if depth == 0 && token.kind == Kind::Word && token.text.eq_ignore_ascii_case(word) {
            return Some(index);
        }
    }
    None
}

fn matching_paren(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth: i32 = 0;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        if token.kind == Kind::Punct && token.text == "(" {
            depth += 1;
        } else if token.kind == Kind::Punct && token.text == ")" {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn token_span(token: &Token) -> Span {
    Span::new(token.start, token.start + token.text.len())
}

fn word_is(token: Option<&Token>, word: &str) -> bool {
    token.is_some_and(|token| token.kind == Kind::Word && token.text.eq_ignore_ascii_case(word))
}

fn indent(width: usize) -> String {
    " ".repeat(width)
}

#[cfg(test)]
mod tests {
    use crate::sql::parse::Dialect;

    fn layout(sql: &str) -> String {
        super::layout(sql, Dialect::Postgres).expect("layout")
    }

    fn assert_idempotent(output: &str) {
        assert_eq!(super::layout(output, Dialect::Postgres).as_deref(), Some(output));
    }

    #[test]
    fn create_index_is_one_line() {
        let sql = "create unique index title_idx\n    on films using btree (title, code)\n    include (director, rating)\n    with (fillfactor=70)\n    where title != ''";
        let expected = "create unique index title_idx on films using btree (title, code) include (director, rating) with (fillfactor=70) where title != ''";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn create_index_hugs_expression_parens() {
        let sql = "create index idx_expr on t using btree ((col::my_type(10)))";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }

    #[test]
    fn create_index_adds_access_method_space() {
        let sql = "create index pointloc on points using gist(box(location, location))";
        assert_eq!(layout(sql), "create index pointloc on points using gist (box(location, location))");
    }

    #[test]
    fn create_index_keeps_tablespace_inline() {
        let sql = "create index code_idx on films (code) tablespace indexspace";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }

    #[test]
    fn alter_one_or_two_actions_stay_inline() {
        let one = "alter table distributors add column address varchar(30)";
        assert_eq!(layout(one), one);
        assert_idempotent(one);
        let sql = "alter table distributors\n    add column address varchar(30),\n    alter column address set default 'old'";
        let expected = "alter table distributors add column address varchar(30), alter column address set default 'old'";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn alter_three_actions_break() {
        let sql = "alter table foo alter column foo_timestamp drop default, alter column foo_timestamp type timestamptz using 'epoch'::timestamp + foo_timestamp * '1 second'::interval, alter column foo_timestamp set default now()";
        let expected = "alter table foo\n    alter column foo_timestamp drop default,\n    alter column foo_timestamp type timestamptz using 'epoch'::timestamp + foo_timestamp * '1 second'::interval,\n    alter column foo_timestamp set default now()";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn alter_add_columns_align_fields() {
        let sql = "alter table t add column if not exists a varchar(255), add column if not exists long_name bigint not null default 0, add column if not exists c jsonb";
        let expected =
            "alter table t\n    add column if not exists a         varchar(255),\n    add column if not exists long_name bigint not null default 0,\n    add column if not exists c         jsonb";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn alter_field_level_primary_key_is_not_split() {
        let sql = "alter table tbl add column id int not null primary key";
        let output = layout(sql);
        assert_eq!(output, sql);
        assert!(!output.contains('\n'), "{output}");
        assert_idempotent(&output);

        // sqlparser 0.64 解析不了的列级主键 + index 选项：版式层仍不得拆成多个 action。
        let sql = "alter table tbl add pk text default 'hello' primary key with (arg1=3) using index tablespace tblspace not null";
        let output = layout(sql);
        assert!(!output.contains('\n'), "{output}");
        assert!(!output.contains(", "), "{output}");
        assert!(output.ends_with("primary key with (arg1=3) using index tablespace tblspace not null"));
    }

    #[test]
    fn alter_keeps_set_storage_default() {
        let sql = "alter table mytable alter mycolumn set storage default";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }

    #[test]
    fn alter_exclude_list_breaks_per_d4() {
        let sql = "alter table reservation add exclude using gist (a with =, b with =, c with =, d with =)";
        let expected = "alter table reservation add exclude\n    using gist (\n        a with =,\n        b with =,\n        c with =,\n        d with =\n    )";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn ctas_simple_body_stays_inline() {
        let sql = "create table t1 as (select something from t2)";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }

    #[test]
    fn ctas_unparenthesized_select_gets_parentheses() {
        let sql = "create table t1 as select something from t2";
        assert_eq!(layout(sql), "create table t1 as (select something from t2)");
    }

    #[test]
    fn ctas_keeps_using_method_header() {
        let sql = "create table t1 using method as (select something from t2)";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
    }

    #[test]
    fn ctas_keeps_with_no_data() {
        let sql = "create table t1 as (select something from t2) with no data";
        assert_eq!(layout(sql), sql);
        assert_idempotent(sql);
        let unparenthesized = "create table t1 as select something from t2 with no data";
        assert_eq!(layout(unparenthesized), "create table t1 as (select something from t2) with no data");
    }

    #[test]
    fn ctas_omits_default_with_data() {
        let sql = "create table t1 as (select something from t2) with data";
        assert_eq!(layout(sql), "create table t1 as (select something from t2)");
    }

    #[test]
    fn ctas_complex_body_breaks_with_header_properties() {
        let sql = "create temp table a_new_table with (appendoptimized=true, compresstype=zstd) as (select column_1, column_2, column_3 from schema.tablename group by 1, 2, 3)";
        let expected = "create temp table a_new_table with (appendoptimized=true, compresstype=zstd) as (\n    select column_1, column_2, column_3\n    from schema.tablename\n    group by 1, 2, 3\n)";
        assert_eq!(layout(sql), expected);
        assert_idempotent(expected);
    }

    #[test]
    fn non_ctas_and_other_statements_are_not_handled() {
        assert_eq!(super::layout("create table t (a int)", Dialect::Postgres), None);
        assert_eq!(super::layout("insert into t values (1)", Dialect::Postgres), None);
    }
}
