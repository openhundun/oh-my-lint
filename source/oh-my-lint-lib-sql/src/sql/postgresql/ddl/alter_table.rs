//! PostgreSQL `ALTER TABLE` 版式（D7）：action 列表、ADD COLUMN 对齐与 EXCLUDE 断行。

use std::fmt::Write;

use crate::sql::decision;
use crate::sql::lexer::{Kind, Token};
use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::Mode;
use crate::sql::rules::Changes;
use crate::sql::splitter::split_elements;
use oh_my_lint_lib_core::span::Span;

use super::{DdlStatement, KeywordParens};

#[oh_my_lint_macro::clause_rules(input(count: usize), output = Mode, applies_to = "ALTER TABLE action lists")]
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

#[oh_my_lint_macro::clause_rules(applies_to = "Multiline ALTER TABLE ADD COLUMN lists")]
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

#[oh_my_lint_macro::clause_rules(input(elements: &[String]), output = Mode, applies_to = "ALTER TABLE ADD EXCLUDE constraints")]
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

impl AlterActionStrategy {
    /// 渲染 `ALTER TABLE`；不是 ALTER 语句或无法渲染时返回 `None`。
    pub(crate) fn layout_traced(sql: &str, _dialect: Dialect, changes: &mut Changes) -> Option<String> {
        let statement = DdlStatement::parse(sql)?;
        let flat = DdlStatement::significant(statement.text());
        let mut local = Changes::new(changes.enabled());
        let output = Self::render(statement.text(), &flat, &mut local)?;
        statement.finish(output, local, changes)
    }

    /// D7：`alter table <name>` 与顶层 action 分离；1–2 个 action 同行，3 个以上逐行。
    fn render(statement: &str, flat: &[Token], changes: &mut Changes) -> Option<String> {
        let header_end = Self::header_end(flat)?;
        let header = &statement[..header_end];
        let mut output = KeywordParens::space_parens(&KeywordParens::inline(header.trim()));
        let rest = statement[header_end..].trim();
        let mut action_layout_changed = changes.enabled() && header != output;
        if rest.is_empty() {
            if action_layout_changed {
                changes.record(DdlStatement::span(&flat[0]), Self::select(0).doc());
            }
            return Some(output);
        }
        let actions = split_elements("alter", rest);
        if actions.is_empty() {
            return None;
        }
        let strategy = Self::select(actions.len());
        let multiline = strategy.mode() == Mode::Break;
        let base = if multiline { 4 } else { 0 };
        let mut rendered = actions.iter().map(|action| {
            let inline = KeywordParens::inline(&action.text);
            match AlterExcludeStrategy::format(&inline, base) {
                Some((text, exclude)) => RenderedAction { text, exclude: Some(exclude) },
                None => RenderedAction { text: KeywordParens::space_parens(&inline), exclude: None },
            }
        });
        // Alignment needs all rows; short lists can go straight to the output.
        let formatted: Vec<_> = if multiline { rendered.by_ref().collect() } else { Vec::new() };
        let aligned = if multiline { AlterColumnRule::align(&formatted) } else { None };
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
                        && let Some(keyword) = DdlStatement::depth_zero_word(tokens, "exclude")
                    {
                        changes.record(DdlStatement::span(&tokens[keyword]), exclude.doc());
                    } else if let Some(column) = aligned
                        && let Some(cells) = AddColumn::cells(tokens)
                    {
                        action_layout_changed |= AlterColumnRule::trace(statement, Span::new(start, cursor), cells, column, changes);
                    } else {
                        action_layout_changed = true;
                    }
                }
            }
            output.push_str(gap);
            output.push_str(text);
        }
        if changes.enabled() && (action_layout_changed || cursor < statement.len()) {
            changes.record(DdlStatement::span(&flat[0]), strategy.doc());
        }
        Some(output)
    }

    /// `alter table` 头部结束字节：可选 `if exists` / `only`、限定名与继承标记 `*`。
    fn header_end(tokens: &[Token]) -> Option<usize> {
        if !DdlStatement::is_word(tokens.first(), "alter") || !DdlStatement::is_word(tokens.get(1), "table") {
            return None;
        }
        let mut index = 2;
        if DdlStatement::is_word(tokens.get(index), "if") && DdlStatement::is_word(tokens.get(index + 1), "exists") {
            index += 2;
        }
        if DdlStatement::is_word(tokens.get(index), "only") {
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
}

/// 一个顶层 action：`exclude` 列表按 D4 断行，其余保持单行。
struct RenderedAction {
    text: String,
    exclude: Option<AlterExcludeStrategy>,
}

impl AlterColumnRule {
    /// 多行 `add column` action：按列名、类型、其余约束对齐，同 CREATE TABLE 的字段列。
    fn align(actions: &[RenderedAction]) -> Option<Vec<AlignedColumn>> {
        let parsed: Vec<_> = actions.iter().map(|action| AddColumn::parse(&action.text)).collect::<Option<_>>()?;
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

    fn trace(statement: &str, action: Span, original: ColumnCells, column: &AlignedColumn, changes: &mut Changes) -> bool {
        let rendered = &column.cells;
        let text = &column.text;
        let original_type_gap = original.rest.map(|rest| &statement[original.ty.end..rest]);
        let rendered_type_gap = rendered.rest.map(|rest| &text[rendered.ty.end..rest]);
        if statement[original.name.end..original.ty.start] != text[rendered.name.end..rendered.ty.start] || original_type_gap != rendered_type_gap {
            changes.record(original.name, Self::Align.doc());
        }
        // Padding belongs to the alignment rule; other action text still belongs to action layout.
        statement[action.start..original.name.end] != text[..rendered.name.end]
            || statement[original.ty.start..original.ty.end] != text[rendered.ty.start..rendered.ty.end]
            || original.rest.map(|rest| &statement[rest..action.end]) != rendered.rest.map(|rest| &text[rest..])
    }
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

struct AddColumn<'a> {
    prefix: String,
    name: &'a str,
    ty: String,
    rest: String,
}

impl<'a> AddColumn<'a> {
    /// `add [column] [if not exists] <name> <type> [constraints]`。
    fn parse(action: &'a str) -> Option<Self> {
        let cells = Self::cells(&DdlStatement::significant(action))?;
        let mut prefix = KeywordParens::inline(&action[..cells.name.start]);
        prefix.truncate(prefix.trim_end().len());
        let name = &action[cells.name.start..cells.name.end];
        let ty = KeywordParens::inline(&action[cells.ty.start..cells.ty.end]);
        let rest = cells.rest.map_or_else(String::new, |start| KeywordParens::inline(&action[start..]));
        (!prefix.is_empty() && !ty.is_empty()).then_some(Self { prefix, name, ty, rest })
    }

    fn cells(flat: &[Token]) -> Option<ColumnCells> {
        if !DdlStatement::is_word(flat.first(), "add") {
            return None;
        }
        let mut index = 1;
        if DdlStatement::is_word(flat.get(index), "column") {
            index += 1;
        }
        if DdlStatement::is_word(flat.get(index), "if") && DdlStatement::is_word(flat.get(index + 1), "not") && DdlStatement::is_word(flat.get(index + 2), "exists") {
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
            if depth == 0 && Self::is_boundary(flat, index) {
                type_end = index;
                break;
            }
        }
        if type_end == type_start {
            return None;
        }
        let ty = Span::new(flat[type_start].start, DdlStatement::span(&flat[type_end - 1]).end);
        Some(ColumnCells { name: DdlStatement::span(name), ty, rest: flat.get(type_end).map(|token| token.start) })
    }

    /// 列类型之后开始列约束的关键字。
    fn is_boundary(tokens: &[Token], index: usize) -> bool {
        let Some(token) = tokens.get(index) else {
            return false;
        };
        if token.kind != Kind::Word {
            return false;
        }
        match token.text.to_ascii_lowercase().as_str() {
            "storage" | "compression" | "collate" | "default" | "generated" | "unique" | "check" | "references" | "primary" | "constraint" | "null" => true,
            "not" => DdlStatement::is_word(tokens.get(index + 1), "null"),
            _ => false,
        }
    }
}

impl AlterExcludeStrategy {
    /// `add [constraint <name>] exclude ...`：元素 ≥4 或含复杂表达式时按 D4 断行。
    fn format(flat_text: &str, base: usize) -> Option<(String, Self)> {
        let flat = DdlStatement::significant(flat_text);
        if !DdlStatement::is_word(flat.first(), "add") {
            return None;
        }
        let exclude = DdlStatement::depth_zero_word(&flat, "exclude")?;
        let exclude_token = flat.get(exclude)?;
        let after_exclude = exclude + 1;
        let mut index = after_exclude;
        let has_method = DdlStatement::is_word(flat.get(index), "using");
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
        let close = DdlStatement::matching_paren(&flat, index)?;
        let close_token = flat.get(close)?;
        let inner = &flat_text[open.start + 1..close_token.start];
        let elements: Vec<_> = split_elements("exclude", inner)
            .into_iter()
            .map(|element| KeywordParens::space_parens(&KeywordParens::inline(&element.text)))
            .collect();
        if elements.is_empty() {
            return None;
        }
        let strategy = Self::select(&elements);
        if strategy.mode() == Mode::Inline {
            return Some((KeywordParens::space_parens(flat_text), strategy));
        }
        let before = flat_text[..exclude_token.start].trim_end();
        let method = flat_text[exclude_token.start + exclude_token.text.len()..open.start].trim();
        let mut lines: Vec<String> = Vec::new();
        let (element_indent, close_indent) = if method.is_empty() {
            lines.push(format!("{before} exclude ("));
            (base + 4, base)
        } else {
            lines.push(format!("{before} exclude"));
            lines.push(format!("{}{} (", Self::indent(base + 4), method));
            (base + 8, base + 4)
        };
        for (index, element) in elements.iter().enumerate() {
            let comma = if index + 1 < elements.len() { "," } else { "" };
            lines.push(format!("{}{element}{comma}", Self::indent(element_indent)));
        }
        let tail_start = close_token.start + close_token.text.len();
        let (tail_head, segments) = Self::tail(&flat_text[tail_start..]);
        let mut close_line = format!("{})", Self::indent(close_indent));
        if !tail_head.is_empty() {
            close_line.push(' ');
            close_line.push_str(&tail_head);
        }
        lines.push(close_line);
        for segment in segments {
            lines.push(format!("{}{}", Self::indent(base + 4), KeywordParens::space_parens(&KeywordParens::inline(&segment))));
        }
        Some((lines.join("\n"), strategy))
    }

    /// `exclude (...)` 之后的 `no inherit` / `include` / `with` / `using index` / `where` 分段。
    fn tail(tail: &str) -> (String, Vec<String>) {
        let flat = DdlStatement::significant(tail);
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

    fn indent(width: usize) -> String {
        " ".repeat(width)
    }
}

#[cfg(test)]
fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    AlterActionStrategy::layout_traced(sql, dialect, &mut Changes::new(false))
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

        // sqlparser 解析不了的列级主键 + index 选项：版式层仍不得拆成多个 action。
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
}
