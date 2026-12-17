//! `CREATE TABLE` 版式（D1–D5）；CTAS 交给 `create_table_as`。

use crate::sql::lexer::{Kind, Token, tokens};
use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::{Mode, r#where};
use crate::sql::rules::Changes;
use crate::sql::splitter::{Connector, Element as ConditionElement};
use crate::sql::token::{self, TokenRule};
use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;

#[oh_my_lint_macro::clause_rules(input(body: &Body<'_>), output = Mode, applies_to = "CREATE TABLE bodies")]
#[derive(Clone, Copy)]
pub(crate) enum TableBodyStrategy {
    #[rule(
        code = "break-table-body-with-constraints",
        when = !body.constraints.is_empty() || !body.promoted.is_empty(),
        output = Mode::Break,
        description = "Break a table body containing table constraints",
        trigger = "The body has a table-level constraint or a column primary key promoted to the table level.",
        layout = "Keep the opening parenthesis on the header line, indent each element four spaces, and put the closing parenthesis on its own line.",
        rationale = "Table constraints are easier to distinguish from column declarations on separate lines.",
        before = "create table t (a int, constraint uq unique (a));",
        after = "create table t (\n    a int,\n    constraint uq unique (a)\n);",
    )]
    Constraints,
    #[rule(
        code = "break-table-body-with-extra-modifiers",
        when = body.columns.len() >= 3 && body.extra,
        output = Mode::Break,
        description = "Break three or more column declarations with extra modifiers",
        trigger = "There are at least three columns and no table constraints, and a column has an extra modifier, such as DEFAULT or a named constraint. An unnamed NOT NULL alone is not extra.",
        layout = "Put each column on its own line, indented four spaces inside the table parentheses.",
        rationale = "Extra modifiers make adjacent declarations harder to read on a single line.",
        before = "create table t (a int default 1, b int default 2, c int default 3);",
        after = "create table t (\n    a int default 1,\n    b int default 2,\n    c int default 3\n);",
    )]
    ModifiedColumns,
    #[rule(
        code = "break-table-body-with-many-columns",
        when = body.columns.len() >= 4,
        output = Mode::Break,
        description = "Break four or more plain column declarations",
        trigger = "There are at least four columns without extra modifiers or table constraints.",
        layout = "Put each column on its own line, indented four spaces inside the table parentheses.",
        rationale = "A column per line makes a long table declaration easier to scan.",
        before = "create table t (a int, b int, c int, d int);",
        after = "create table t (\n    a int,\n    b int,\n    c int,\n    d int\n);",
    )]
    PlainColumns,
    #[rule(
        code = "inline-short-table-body",
        otherwise,
        output = Mode::Inline,
        description = "Keep a short table body inline",
        trigger = "There are no table constraints and at most three plain columns or two columns with extra modifiers, including an empty body.",
        layout = "Keep the column declarations within one pair of parentheses on the header line, separated by a comma and a space, without alignment padding.",
        rationale = "A short body can be read without taking up several lines.",
        before = "create table t (\n    a int,\n    b text,\n    c boolean\n);",
        after = "create table t (a int, b text, c boolean);",
    )]
    ShortBody,
}

#[oh_my_lint_macro::clause_rules(input(properties: PropertyLayout), output = Mode, applies_to = "CREATE TABLE properties")]
#[derive(Clone, Copy)]
pub(crate) enum TablePropertyStrategy {
    #[rule(
        code = "break-properties-of-multiline-table",
        when = properties.body_mode == Mode::Break,
        output = Mode::Break,
        description = "Separate properties of a multiline table body",
        trigger = "The table body uses the multiline layout.",
        layout = "Put each property at the start of its own line. When PARTITION OF precedes the body, keep the opening parenthesis with it.",
        rationale = "Each property remains distinct from the multiline body and from its neighbors.",
        before = "create table t (\n    a int,\n    b int,\n    c int,\n    d int\n) partition by range (a);",
        after = "create table t (\n    a int,\n    b int,\n    c int,\n    d int\n)\npartition by range (a);",
    )]
    MultilineBody,
    #[rule(
        code = "break-many-or-complex-table-properties",
        when = properties.count > 2 || !properties.all_simple,
        output = Mode::Break,
        description = "Separate many or complex table properties",
        trigger = "The body is inline, but there are more than two properties, a parameter list with more than three elements, or a property containing SELECT, CASE, AND, or OR.",
        layout = "Put each property at the start of its own line while keeping the body inline.",
        rationale = "Separating properties keeps a short column list from becoming a crowded statement.",
        before = "create table t (a int) with (a=1, b=2, c=3, d=4);",
        after = "create table t (a int)\nwith (a=1, b=2, c=3, d=4);"
    )]
    ManyOrComplex,
    #[rule(
        code = "inline-simple-table-properties",
        otherwise,
        output = Mode::Inline,
        description = "Keep short and simple table properties inline",
        trigger = "The body is inline and there are at most two simple properties, each with at most three parameters per list.",
        layout = "Keep the properties and the table body on the same line.",
        rationale = "Short properties do not need separate lines to stay readable.",
        before = "create table t (a int)\npartition by range (a);",
        after = "create table t (a int) partition by range (a);",
    )]
    SimpleProperties,
}

#[oh_my_lint_macro::clause_rules(input(elements: &[ConditionElement]), output = Mode, applies_to = "CREATE TABLE CHECK constraints")]
#[derive(Clone, Copy)]
pub(crate) enum TableCheckStrategy {
    #[rule(
        code = "break-table-check-condition",
        when = r#where::strategy(elements).mode() == Mode::Break,
        output = Mode::Break,
        description = "Break a long or complex table CHECK condition",
        trigger = "The condition list meets the WHERE rules for a multiline condition list.",
        layout = "Keep CHECK and its opening parenthesis together, indent the anchor and conditions four spaces, and align the close with the constraint. Apply the same condition rules within nested Boolean groups.",
        rationale = "The constraint's conditions can be scanned one at a time without changing the CHECK syntax.",
        before = "create table t (\n    a int,\n    check (a > 0 and a < 10 and a != 3 and a != 5)\n);",
        after = "create table t (\n    a int,\n    check (\n        1 = 1\n        and a > 0\n        and a < 10\n        and a != 3\n        and a != 5\n    )\n);",
    )]
    ComplexCondition,
    #[rule(
        code = "inline-table-check-condition",
        otherwise,
        output = Mode::Inline,
        description = "Keep a short table CHECK condition inline",
        trigger = "The condition list meets the WHERE rules for an inline condition list.",
        layout = "Keep the condition on the constraint line, retaining its required parentheses.",
        rationale = "A short condition fits next to CHECK without a multiline condition block.",
        before = "create table t (\n    a int,\n    check (a >\n0)\n);",
        after = "create table t (\n    a int,\n    check (a > 0)\n);",
    )]
    SimpleCondition,
}

#[oh_my_lint_macro::clause_rules(input(elements: &[&str]), output = Mode, applies_to = "CREATE TABLE EXCLUDE constraints")]
#[derive(Clone, Copy)]
pub(crate) enum TableExcludeStrategy {
    #[rule(
        code = "break-table-exclude-list",
        when = elements.len() >= 4 || elements.iter().any(|element| !exclude_element_simple(element)),
        output = Mode::Break,
        description = "Break a long or complex EXCLUDE element list",
        trigger = "The list has at least four elements or an element contains a nested expression, an arithmetic operator, SELECT, CASE, AND, or OR.",
        layout = "Put each element on its own line, indented four spaces inside the list. Align the closing parenthesis with the constraint and give each following option its own line.",
        rationale = "A multiline list separates the exclusion operators, expressions, and options.",
        before = "create table t (\n    a text,\n    b text,\n    c text,\n    d text,\n    exclude using gist (a with =, b with =, c with =, d with =)\n);",
        after = "create table t (\n    a text,\n    b text,\n    c text,\n    d text,\n    exclude using gist (\n        a with =,\n        b with =,\n        c with =,\n        d with =\n    )\n);",
    )]
    ManyOrComplexElements,
    #[rule(
        code = "inline-table-exclude-list",
        otherwise,
        output = Mode::Inline,
        description = "Keep a short EXCLUDE element list inline",
        trigger = "The list has at most three elements and none contains a complex expression.",
        layout = "Keep the elements and options on the constraint line.",
        rationale = "A few simple exclusions can be read together without extra lines.",
        before = "create table t (\n    a text,\n    b text,\n    exclude using gist (a with =,\nb with =)\n);",
        after = "create table t (\n    a text,\n    b text,\n    exclude using gist (a with =, b with =)\n);",
    )]
    SimpleElements,
}

#[oh_my_lint_macro::clause_rules(applies_to = "CREATE TABLE declarations")]
#[derive(Clone, Copy)]
pub(crate) enum CreateTableEdit {
    #[rule(
        code = "order-table-column-modifiers",
        description = "Put column modifiers in declaration order",
        trigger = "Column modifiers are out of order, or a named modifier has a separated CONSTRAINT prefix.",
        layout = "After the column name and type, write STORAGE, COMPRESSION, COLLATE, NOT NULL, DEFAULT, GENERATED, UNIQUE, CHECK, and REFERENCES in that order. Keep each CONSTRAINT name with its modifier.",
        rationale = "A consistent slot for each modifier makes column declarations easier to compare.",
        before = "create table t (a int default 1 unique not null);",
        after = "create table t (a int not null default 1 unique);"
    )]
    ColumnOrder,
    #[rule(
        code = "promote-column-primary-key",
        description = "Promote a column primary key to a table constraint",
        trigger = "A PRIMARY KEY appears in a column declaration.",
        layout = "Move PRIMARY KEY to a separate table constraint that names the column. Preserve its constraint name and options.",
        rationale = "Keeping primary keys with other table constraints makes their scope visible.",
        before = "create table t (\n    id int not null primary key\n);",
        after = "create table t (\n    id int not null,\n    primary key (id)\n);"
    )]
    PrimaryKeyPromotion,
    #[rule(
        code = "declare-primary-key-not-null",
        description = "Explicitly declare primary key columns NOT NULL",
        trigger = "A column that participates in a primary key does not already specify NOT NULL.",
        layout = "Insert NOT NULL in the column declaration, after the type and any STORAGE, COMPRESSION, or COLLATE modifiers.",
        rationale = "Readers can see the column's nullability without having to look up the primary key.",
        before = "create table t (\n    a int,\n    b int,\n    primary key (a, b)\n);",
        after = "create table t (\n    a int not null,\n    b int not null,\n    primary key (a, b)\n);"
    )]
    PrimaryKeyNotNull,
    #[rule(
        code = "align-table-column-cells",
        description = "Align column cells in a multiline table body",
        trigger = "Column cell spacing differs from the adjacent-cell widths for the body.",
        layout = "Align the name, type, STORAGE, COMPRESSION, COLLATE, NOT NULL, and remaining modifiers. A missing optional cell does not reserve space. Do not pad at line ends or in typed-table column overrides.",
        rationale = "Alignment makes matching parts of neighboring declarations easy to compare.",
        before = "create table t (\n    code int,\n    description text,\n    title text,\n    year int\n);",
        after = "create table t (\n    code        int,\n    description text,\n    title       text,\n    year        int\n);"
    )]
    ColumnAlignment,
    #[rule(
        code = "order-table-constraints",
        description = "Order table constraints after column declarations",
        trigger = "A table constraint precedes a column or the table constraints do not follow the expected order by kind.",
        layout = "Keep the column order and place table constraints after the columns: primary keys, unique constraints, checks, foreign keys, and exclusion constraints.",
        rationale = "A stable ordering puts definitions of the same kind next to each other.",
        before = "create table t (\n    a int not null,\n    unique (a),\n    primary key (a)\n);",
        after = "create table t (\n    a int not null,\n    primary key (a),\n    unique (a)\n);"
    )]
    ConstraintOrder,
    #[rule(
        code = "align-table-constraints",
        description = "Align table constraint names and foreign key heads",
        trigger = "The CONSTRAINT prefixes or FOREIGN KEY heads of single-line constraints are not aligned, or the key constraint is split across lines.",
        layout = "Align the space after each CONSTRAINT name and before REFERENCES in foreign keys. Keep primary, unique, and foreign key constraints on a single line.",
        rationale = "Alignment distinguishes each constraint name and makes the referenced tables easier to compare.",
        before = "create table t (\n    a int not null,\n    constraint pk primary key (a),\n    constraint uq_long unique (a)\n);",
        after = "create table t (\n    a int not null,\n    constraint pk      primary key (a),\n    constraint uq_long unique (a)\n);"
    )]
    ConstraintAlignment,
    #[rule(
        code = "inline-table-without-body",
        description = "Keep a table definition without a column body inline",
        trigger = "The table definition has no parenthesized body, as in a default partition definition.",
        layout = "Keep the table header and its properties on one line.",
        rationale = "There is no column body that needs a separate layout.",
        before = "create table cities_partdef\npartition of cities default;",
        after = "create table cities_partdef partition of cities default;"
    )]
    NoBody,
}

#[cfg(test)]
fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    layout_traced(sql, dialect, &mut Changes::new(false))
}

/// 渲染普通 `CREATE TABLE`；CTAS 与无法渲染的语句交给调用方。
pub(crate) fn layout_traced(sql: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    let normalized = token::normalize(sql);
    let text = normalized.trim();
    let text = text.strip_suffix(';').unwrap_or(text).trim_end();
    if text.is_empty() || crate::sql::lexer::has_comment(text) {
        return None;
    }
    let toks = significant(text);
    let parsed = parse_statement(text, &toks)?;
    let mut trace = Trace { source: text, changes: Changes::new(changes.enabled()) };
    let output = if let Some(source_body) = parsed.body {
        let body = parse_body(source_body, parsed.typed, dialect, &mut trace)?;
        let properties = parse_properties(parsed.tail, &mut trace)?;
        render(parsed, body, &properties, &mut trace)
    } else {
        let output = collapse(text);
        if trace.enabled() && output != text {
            trace.record(parsed.keyword, CreateTableEdit::NoBody.doc());
        }
        output
    };
    if output != text {
        changes.extend_mapped(trace.changes, text, sql);
    }
    Some(output)
}

struct Trace<'a> {
    source: &'a str,
    changes: Changes,
}

impl Trace<'_> {
    fn enabled(&self) -> bool {
        self.changes.enabled()
    }

    fn record(&mut self, anchor: &str, rule: &'static RuleDoc) {
        if self.enabled() {
            let start = offset(self.source, anchor);
            self.changes.record(Span::new(start, start + anchor.len()), rule);
        }
    }
}

// `part` is a subslice of `source`, not separately rendered text.
fn offset(source: &str, part: &str) -> usize {
    part.as_ptr() as usize - source.as_ptr() as usize
}

/// 一条语句的头部与尾部切片。
struct Parsed<'a> {
    keyword: &'a str,
    base_header: &'a str,
    inline_header: &'a str,
    pre_property: Option<Property<'a>>,
    /// `create table ... of <type>` 的 typed table。
    typed: bool,
    /// 括号内的主体；没有括号时为 `None`。
    body: Option<&'a str>,
    /// 闭合 `)` 之后的表属性。
    tail: &'a str,
}

struct Property<'a> {
    source: &'a str,
    keyword: &'a str,
    leading: &'a str,
    text: String,
    inline_ok: bool,
}

struct PropertyLayout {
    body_mode: Mode,
    count: usize,
    all_simple: bool,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum ConstraintKind {
    Primary,
    Unique,
    Check,
    Foreign,
    Exclude,
}

struct Constraint<'a> {
    kind: ConstraintKind,
    source: Option<(&'a str, &'a str)>,
    prefix_end: Option<usize>,
    foreign_head: Option<Span>,
    text: String,
}

struct Body<'a> {
    source: &'a str,
    parts: Vec<&'a str>,
    columns: Vec<Column<'a>>,
    constraints: Vec<Constraint<'a>>,
    promoted: Vec<Constraint<'a>>,
    extra: bool,
}

#[derive(Default)]
struct Column<'a> {
    source: &'a str,
    name: &'a str,
    ty: String,
    original_fields: Option<Box<[Span; 11]>>,
    pk_keyword: Option<&'a str>,
    typed_prefix: Option<String>,
    storage: Option<String>,
    compression: Option<String>,
    collate: Option<String>,
    not_null: Option<String>,
    default: Option<String>,
    generated: Option<String>,
    unique: Option<String>,
    check: Option<String>,
    references: Option<String>,
    pk: Option<(Option<String>, String)>,
    named: bool,
}

impl Column<'_> {
    fn cells(&self) -> [&str; 11] {
        [
            self.name,
            self.typed_prefix.as_deref().unwrap_or(&self.ty),
            self.storage.as_deref().unwrap_or_default(),
            self.compression.as_deref().unwrap_or_default(),
            self.collate.as_deref().unwrap_or_default(),
            self.not_null.as_deref().unwrap_or_default(),
            self.default.as_deref().unwrap_or_default(),
            self.generated.as_deref().unwrap_or_default(),
            self.unique.as_deref().unwrap_or_default(),
            self.check.as_deref().unwrap_or_default(),
            self.references.as_deref().unwrap_or_default(),
        ]
    }

    /// D1：除 `not null` 之外的额外修饰。
    fn extra(&self) -> bool {
        self.typed_prefix.is_some()
            || self.storage.is_some()
            || self.compression.is_some()
            || self.collate.is_some()
            || self.default.is_some()
            || self.generated.is_some()
            || self.unique.is_some()
            || self.check.is_some()
            || self.references.is_some()
            || self.named
    }
}

fn render(parsed: Parsed<'_>, mut body: Body<'_>, properties: &[Property<'_>], trace: &mut Trace<'_>) -> String {
    let body_strategy = TableBodyStrategy::select(&body);
    let body_mode = body_strategy.mode();
    let pre = parsed.pre_property.as_ref();
    let property_strategy = TablePropertyStrategy::select(PropertyLayout {
        body_mode,
        count: properties.len() + usize::from(pre.is_some()),
        all_simple: pre.is_none_or(|property| property.inline_ok) && properties.iter().all(|property| property.inline_ok),
    });
    let separator = if property_strategy.mode() == Mode::Inline { " " } else { "\n" };
    let mut output = if let Some(pre) = pre {
        let mut header = collapse(parsed.base_header);
        append_property(&mut header, pre, separator, property_strategy, trace);
        header
    } else {
        collapse(parsed.inline_header)
    };
    let header_gap = &parsed.inline_header[parsed.inline_header.trim_end().len()..];
    output.push_str(" (");
    let body_start = output.len();
    if body_mode == Mode::Inline {
        for (index, column) in body.columns.iter().enumerate() {
            if index > 0 {
                output.push_str(", ");
            }
            render_column(&mut output, column, None, trace);
        }
    } else {
        broken_body(&mut output, &mut body, trace);
        output.push('\n');
    }
    if trace.enabled() && (header_gap != " " || body_layout_differs(&body, &output[body_start..], body_mode)) {
        trace.record(parsed.keyword, body_strategy.doc());
    }
    output.push(')');
    for property in properties {
        append_property(&mut output, property, separator, property_strategy, trace);
    }
    output
}

fn record_property(property: &Property<'_>, separator: &str, strategy: TablePropertyStrategy, trace: &mut Trace<'_>) {
    if trace.enabled() && (property.leading != separator || property.source != property.text) {
        trace.record(property.keyword, strategy.doc());
    }
}

fn append_property(output: &mut String, property: &Property<'_>, separator: &str, strategy: TablePropertyStrategy, trace: &mut Trace<'_>) {
    record_property(property, separator, strategy, trace);
    output.push_str(separator);
    output.push_str(&property.text);
}

// Compare only the framing gaps; element edits have their own rules.
fn body_layout_differs(body: &Body<'_>, rendered: &str, mode: Mode) -> bool {
    if body.source == rendered {
        return false;
    }
    let (first, between, last) = match mode {
        Mode::Inline => ("", ", ", ""),
        Mode::Break => ("\n    ", ",\n    ", "\n"),
    };
    let mut end = 0;
    let mut gap = first;
    for part in &body.parts {
        let start = offset(body.source, part);
        if body.source[end..start] != *gap {
            return true;
        }
        end = start + part.len();
        gap = between;
    }
    body.source[end..] != *last
}

fn broken_body(output: &mut String, body: &mut Body<'_>, trace: &mut Trace<'_>) {
    body.constraints.sort_by_key(|constraint| constraint.kind);
    let constraints = body.promoted.iter().chain(&body.constraints);
    let (mut named_width, mut fk_width) = (0, 0);
    for constraint in constraints.clone() {
        if let Some(end) = constraint.prefix_end {
            named_width = named_width.max(constraint.text[..end].chars().count());
        }
        if let Some(head) = constraint.foreign_head {
            fk_width = fk_width.max(constraint.text[head.start..head.end].chars().count());
        }
    }

    let alignment = Alignment::new(&body.columns);
    let mut remaining = body.columns.len() + body.promoted.len() + body.constraints.len();
    for column in &body.columns {
        output.push_str("\n    ");
        render_column(output, column, Some(&alignment), trace);
        remaining -= 1;
        if remaining > 0 {
            output.push(',');
        }
    }
    for constraint in constraints {
        render_constraint(output, constraint, named_width, fk_width, trace);
        remaining -= 1;
        if remaining > 0 {
            output.push(',');
        }
    }
}

fn render_column(output: &mut String, column: &Column<'_>, alignment: Option<&Alignment>, trace: &mut Trace<'_>) {
    let start = output.len();
    let cells = column.cells();
    let mut aligned_change = false;
    let mut previous = None;
    for (slot, cell) in cells.into_iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
        if let Some(before) = previous {
            let padding = alignment
                .filter(|_| column.typed_prefix.is_none())
                .map_or(1, |alignment| alignment.padding(before, slot, cells[before]));
            let gap_start = output.len();
            push_spaces(output, padding);
            if let Some(fields) = &column.original_fields {
                let left = fields[before];
                let right = fields[slot];
                if !aligned_change && !left.is_empty() && !right.is_empty() && left.end <= right.start {
                    let original_gap = &column.source[left.end..right.start];
                    if original_gap.trim().is_empty() && original_gap != &output[gap_start..] {
                        aligned_change = true;
                    }
                }
            }
        }
        output.push_str(cell);
        previous = Some(slot);
    }
    if aligned_change && column.source != &output[start..] {
        let rule = if alignment.is_some() && column.typed_prefix.is_none() {
            CreateTableEdit::ColumnAlignment
        } else {
            CreateTableEdit::ColumnOrder
        };
        trace.record(column.name, rule.doc());
    }
}

fn push_spaces(output: &mut String, count: usize) {
    output.extend(std::iter::repeat_n(' ', count));
}

/// D3：name、type、storage、compression、collate、not null 的宽度。
///
/// 只有"该字段后面还有非空字段"的行才参与宽度计算；因此行尾字段不会把
/// 前面的列撑宽。某行缺失的可选字段不占位，后续字段直接左靠。
struct Alignment {
    /// `[当前单元格][下一个实际出现的单元格]` 的宽度。
    widths: [[usize; 7]; 7],
}

impl Alignment {
    fn new(columns: &[Column<'_>]) -> Self {
        let mut widths = [[0usize; 7]; 7];
        for column in columns {
            let cells = column.cells();
            let mut previous: Option<(usize, usize)> = None;
            for (slot, cell) in cells.into_iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
                let next = slot.min(6);
                if let Some((current, width)) = previous {
                    widths[current][next] = widths[current][next].max(width);
                }
                if next == 6 {
                    break;
                }
                // Typed columns have an empty type cell when computing the widths.
                if slot != 1 || column.typed_prefix.is_none() {
                    previous = Some((slot, cell.chars().count()));
                }
            }
        }
        Self { widths }
    }

    fn padding(&self, current: usize, next: usize, cell: &str) -> usize {
        if current >= 6 {
            1
        } else {
            self.widths[current][next.min(6)].saturating_sub(cell.chars().count()) + 1
        }
    }
}

fn render_constraint(output: &mut String, constraint: &Constraint<'_>, named_width: usize, fk_width: usize, trace: &mut Trace<'_>) {
    let text = &constraint.text;
    let (strategy, lines, inline_body) = match constraint.kind {
        ConstraintKind::Check => match check_lines(text) {
            Some((strategy, CheckBody::Lines(lines))) => (Some(strategy.doc()), Some(lines), None),
            Some((strategy, CheckBody::Inline(body))) => (Some(strategy.doc()), None, Some(body)),
            None => (None, None, None),
        },
        ConstraintKind::Exclude => {
            let (strategy, lines) = exclude_lines(text).map_or((None, None), |(strategy, lines)| (Some(strategy.doc()), lines));
            (strategy, lines, None)
        }
        _ => (None, None, None),
    };

    if let Some(lines) = lines {
        output.push_str("\n    ");
        let start = output.len();
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                output.push_str("\n    ");
            }
            output.push_str(line);
        }
        if let Some((source, keyword)) = constraint.source
            && let Some(doc) = strategy
            && trace.enabled()
            && source != &output[start..]
        {
            trace.record(keyword, doc);
        }
        return;
    }

    output.push_str("\n    ");
    let start = output.len();
    let mut rest = 0;
    if let Some(end) = constraint.prefix_end {
        let prefix = &text[..end];
        output.push_str(prefix);
        push_spaces(output, named_width.saturating_sub(prefix.chars().count()) + 1);
        rest = text.len() - text[end..].trim_start().len();
    }
    if let Some(head) = constraint.foreign_head {
        let head_text = &text[head.start..head.end];
        output.push_str(head_text);
        push_spaces(output, fk_width.saturating_sub(head_text.chars().count()) + 1);
        rest = text.len() - text[head.end..].trim_start().len();
    }
    let rendered_prefix = output.len() - start;
    if let Some(body) = inline_body {
        output.push_str(&body);
    } else {
        output.push_str(&text[rest..]);
    }
    if let Some((source, keyword)) = constraint.source
        && trace.enabled()
        && source != &output[start..]
    {
        // CHECK and EXCLUDE own the interior of the constraint, not the padding before its keyword.
        let prefix = offset(source, keyword);
        let (source_prefix, source_body) = source.split_at(prefix);
        let (rendered_prefix, rendered_body) = output[start..].split_at(rendered_prefix);
        if let Some(doc) = strategy {
            if source_body != rendered_body {
                trace.record(keyword, doc);
            }
            if source_prefix != rendered_prefix {
                trace.record(keyword, CreateTableEdit::ConstraintAlignment.doc());
            }
        } else {
            trace.record(keyword, CreateTableEdit::ConstraintAlignment.doc());
        }
    }
}

enum CheckBody {
    Inline(String),
    Lines(Vec<String>),
}

/// 复杂 CHECK 正文按条件块渲染：`check (` 后换行，内容 +4，`)` 回约束缩进。
fn check_lines(text: &str) -> Option<(TableCheckStrategy, CheckBody)> {
    let toks = significant(text);
    let depth = depths(&toks);
    let mut check = None;
    for (index, _) in toks.iter().enumerate() {
        if depth[index] == 0 && word_at(&toks, index, "check") && punct_at(&toks, index + 1, "(") {
            check = Some(index);
            break;
        }
    }
    let check = check?;
    let open = check + 1;
    let close = matching_paren(&toks, open)?;
    let inner = &text[token_end(&toks[open])..toks[close].start];
    let parsed = r#where::parse(inner);
    let strategy = TableCheckStrategy::select(&parsed.elements);
    if strategy.mode() == Mode::Inline {
        let line = inline_condition(&format!(
            "{}{}{}",
            &text[toks[check].start..token_end(&toks[open])],
            r#where::inline_text(&parsed.elements),
            &text[toks[close].start..]
        ));
        return Some((strategy, CheckBody::Inline(line)));
    }
    let mut lines = vec![text[..token_end(&toks[open])].trim_end().to_owned()];
    lines.extend(condition_lines(&parsed.elements, 4));
    let tail = text[token_end(&toks[close])..].trim();
    lines.push(if tail.is_empty() { ")".to_owned() } else { format!(") {tail}") });
    Some((strategy, CheckBody::Lines(lines)))
}

/// 条件正文的递归渲染；返回的每一行都带相对约束的缩进。
fn condition_lines(elements: &[ConditionElement], indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    let connective = elements.get(1).or_else(|| elements.first()).map_or(Connector::And, |element| element.connector);
    let anchor = if connective == Connector::Or { "1 = 0" } else { "1 = 1" };
    let mut lines = vec![format!("{pad}{anchor}")];
    for (index, element) in elements.iter().enumerate() {
        let connector = if index == 0 { connective } else { element.connector };
        let prefix = crate::sql::postgresql::dql::clause::connector_word(connector);
        let body = element.text.trim();
        let Some(group) = outer_group_inner(body) else {
            lines.push(format!("{pad}{prefix} {}", collapse(body)));
            continue;
        };
        let parsed = r#where::parse(group);
        if parsed.elements.is_empty() {
            lines.push(format!("{pad}{prefix} {}", collapse(body)));
            continue;
        }
        if TableCheckStrategy::select(&parsed.elements).mode() == Mode::Inline {
            lines.push(format!("{pad}{prefix} ({})", r#where::inline_text(&parsed.elements)));
            continue;
        }
        lines.push(format!("{pad}{prefix} ("));
        lines.extend(condition_lines(&parsed.elements, indent + 4));
        lines.push(format!("{pad})"));
    }
    lines
}

/// 整段被一对括号包住的布尔组；函数调用、字符串内的括号不参与。
fn outer_group_inner(text: &str) -> Option<&str> {
    let text = text.trim();
    if !text.starts_with('(') || !text.ends_with(')') {
        return None;
    }
    let masked = crate::sql::lexer::mask(text);
    let mut depth = 0usize;
    for (index, character) in masked.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && index != text.len() - 1 {
                    return None;
                }
            }
            _ => {}
        }
    }
    (depth == 0).then(|| &text[1..text.len() - 1])
}

fn exclude_lines(text: &str) -> Option<(TableExcludeStrategy, Option<Vec<String>>)> {
    let toks = significant(text);
    if toks.is_empty() {
        return None;
    }
    let depth = depths(&toks);
    let mut open = None;
    for (index, token) in toks.iter().enumerate() {
        if depth[index] == 0 && punct(token, "(") {
            open = Some(index);
            break;
        }
    }
    let open = open?;
    let close = matching_paren(&toks, open)?;
    let inner = &text[token_end(&toks[open])..toks[close].start];
    let elements = split_top_level(inner);
    if elements.is_empty() {
        return None;
    }
    let strategy = TableExcludeStrategy::select(&elements);
    if strategy.mode() == Mode::Inline {
        return Some((strategy, None));
    }

    let mut lines = Vec::new();
    lines.push(collapse(&text[..token_end(&toks[open])]));
    for (index, element) in elements.iter().enumerate() {
        let mut line = format!("    {}", element.trim());
        if index + 1 < elements.len() {
            line.push(',');
        }
        lines.push(line);
    }
    lines.push(")".to_owned());
    let rest = &text[token_end(&toks[close])..];
    lines.extend(exclude_options(rest)?);
    Some((strategy, Some(lines)))
}

fn exclude_element_simple(element: &str) -> bool {
    let toks = significant(element);
    !toks.iter().any(|token| {
        if token.kind == Kind::Word {
            matches!(token.text.to_ascii_lowercase().as_str(), "select" | "case" | "and" | "or")
        } else {
            token.kind == Kind::Punct && matches!(token.text, "(" | ")" | "+" | "-" | "*" | "/")
        }
    })
}

fn exclude_options(text: &str) -> Option<Vec<String>> {
    let toks = significant(text);
    let mut options = Vec::new();
    let mut index = 0;
    while index < toks.len() {
        let start = index;
        let lower = toks[index].text.to_ascii_lowercase();
        match lower.as_str() {
            "include" | "with" => {
                index += 1;
                index = consume_paren_group(&toks, index)?;
            }
            "where" => {
                index += 1;
                index = consume_paren_group(&toks, index)?;
            }
            "using" => {
                index += 1;
                while index < toks.len() && !is_exclude_option_start(&toks, index) {
                    index += 1;
                }
            }
            "deferrable" | "initially" | "valid" | "not" => {
                index = toks.len();
            }
            _ => return None,
        }
        if index <= start {
            return None;
        }
        options.push(collapse(&text[toks[start].start..token_end(&toks[index - 1])]));
    }
    Some(options)
}

fn is_exclude_option_start(toks: &[Token<'_>], index: usize) -> bool {
    toks.get(index).is_some_and(|token| {
        token.kind == Kind::Word
            && matches!(
                token.text.to_ascii_lowercase().as_str(),
                "include" | "with" | "using" | "where" | "deferrable" | "initially" | "valid" | "not"
            )
    })
}

fn parse_body<'a>(source: &'a str, typed: bool, dialect: Dialect, trace: &mut Trace<'_>) -> Option<Body<'a>> {
    let mut body = Body {
        source,
        parts: split_top_level(source),
        columns: Vec::new(),
        constraints: Vec::new(),
        promoted: Vec::new(),
        extra: false,
    };
    let mut primary_keys = Vec::new();
    let mut highest_constraint = None;
    let mut order_change = None;
    for &part in &body.parts {
        let toks = significant(part);
        if toks.is_empty() {
            continue;
        }
        if is_word(&toks[0], "like") {
            return None;
        }
        if let Some((kind, at)) = table_constraint(&toks) {
            let keyword = toks[at].text;
            if trace.enabled() {
                if highest_constraint.is_some_and(|(previous, _)| previous > kind) {
                    order_change.get_or_insert(keyword);
                } else {
                    highest_constraint = Some((kind, keyword));
                }
            }
            let text = collapse(part);
            if kind == ConstraintKind::Primary
                && let Some(names) = primary_key_columns(&text)
            {
                primary_keys.extend(names);
            }
            let prefix_end = if at == 2 { constraint_prefix_end(&text) } else { None };
            let foreign_head = if kind == ConstraintKind::Foreign { foreign_key_head(&text) } else { None };
            body.constraints.push(Constraint { kind, source: Some((part, keyword)), prefix_end, foreign_head, text });
        } else {
            let mut column = parse_column(part, &toks, typed, dialect, trace)?;
            if let Some((_, keyword)) = highest_constraint {
                order_change.get_or_insert(keyword);
            }
            if let Some((prefix, suffix)) = column.pk.take() {
                if let Some(keyword) = column.pk_keyword {
                    trace.record(keyword, CreateTableEdit::PrimaryKeyPromotion.doc());
                }
                primary_keys.push(column.name.to_owned());
                let prefix_end = prefix.as_ref().map(String::len);
                let text = promoted_key(column.name, &prefix, &suffix);
                body.promoted.push(Constraint { kind: ConstraintKind::Primary, source: None, prefix_end, foreign_head: None, text });
            }
            body.extra |= column.extra();
            body.columns.push(column);
        }
    }
    if let Some(anchor) = order_change {
        trace.record(anchor, CreateTableEdit::ConstraintOrder.doc());
    }
    for column in &mut body.columns {
        if column.not_null.is_none() && primary_keys.iter().any(|name| name == column.name) {
            column.not_null = Some("not null".to_owned());
            trace.record(column.name, CreateTableEdit::PrimaryKeyNotNull.doc());
        }
    }
    Some(body)
}

fn constraint_prefix_end(text: &str) -> Option<usize> {
    let toks = significant(text);
    let name = toks.get(1)?;
    (word_at(&toks, 0, "constraint") && is_ident(name)).then(|| token_end(name))
}

fn foreign_key_head(text: &str) -> Option<Span> {
    let toks = significant(text);
    let at = if word_at(&toks, 0, "constraint") { 2 } else { 0 };
    let open = at + 2;
    let end = consume_paren_group(&toks, open)?;
    word_at(&toks, end, "references").then(|| Span::new(toks[at].start, token_end(&toks[end - 1])))
}

fn promoted_key(name: &str, prefix: &Option<String>, suffix: &str) -> String {
    let mut output = String::new();
    if let Some(prefix) = prefix {
        output.push_str(prefix);
        output.push(' ');
    }
    output.push_str("primary key (");
    output.push_str(name);
    output.push(')');
    if !suffix.is_empty() {
        output.push(' ');
        output.push_str(suffix);
    }
    output
}

/// 表级 `primary key (...)` 的字段名。
fn primary_key_columns(text: &str) -> Option<Vec<String>> {
    let toks = significant(text);
    let mut index = 0;
    if word_at(&toks, index, "constraint") {
        index += 2;
    }
    if !(word_at(&toks, index, "primary") && word_at(&toks, index + 1, "key")) {
        return None;
    }
    index += 2;
    if !punct_at(&toks, index, "(") {
        return None;
    }
    let close = matching_paren(&toks, index)?;
    let inner = &text[token_end(&toks[index])..toks[close].start];
    let mut names = Vec::new();
    for part in split_top_level(inner) {
        if !part.is_empty() {
            names.push(collapse(part));
        }
    }
    if names.is_empty() { None } else { Some(names) }
}

fn table_constraint(toks: &[Token<'_>]) -> Option<(ConstraintKind, usize)> {
    let index = if word_at(toks, 0, "constraint") { 2 } else { 0 };
    let token = toks.get(index)?;
    if token.kind != Kind::Word {
        return None;
    }
    let kind = match token.text.to_ascii_lowercase().as_str() {
        "primary" if word_at(toks, index + 1, "key") => ConstraintKind::Primary,
        "foreign" if word_at(toks, index + 1, "key") => ConstraintKind::Foreign,
        "unique" if punct_at(toks, index + 1, "(") || word_at(toks, index + 1, "nulls") => ConstraintKind::Unique,
        "check" if punct_at(toks, index + 1, "(") => ConstraintKind::Check,
        "exclude" if punct_at(toks, index + 1, "(") || word_at(toks, index + 1, "using") => ConstraintKind::Exclude,
        _ => return None,
    };
    Some((kind, index))
}

fn parse_column<'a>(element: &'a str, toks: &[Token<'a>], typed: bool, dialect: Dialect, trace: &mut Trace<'_>) -> Option<Column<'a>> {
    let name = toks.first()?;
    if !is_ident(name) {
        return None;
    }
    let depth = depths(toks);
    let mut column = Column { source: element, name: name.text, ..Column::default() };
    let mut fields = trace.enabled().then(|| Box::new([Span::default(); 11]));
    if let Some(fields) = &mut fields {
        fields[0] = Span::new(name.start, token_end(name));
    }
    let mut index = 1;

    if typed {
        if !(word_at(toks, index, "with") && word_at(toks, index + 1, "options")) {
            return None;
        }
        column.typed_prefix = Some("with options".to_owned());
        index += 2;
    } else {
        let start = index;
        while index < toks.len() {
            if depth[index] == 0 && is_type_boundary(toks, index) {
                break;
            }
            index += 1;
        }
        if index == start {
            return None;
        }
        column.ty = canonical_type(slice(element, toks, start, index), dialect, trace);
    }
    if let Some(fields) = &mut fields {
        fields[1] = Span::new(toks[1].start, token_end(&toks[index - 1]));
    }
    let mut high_slot = 1;
    let mut order_change = None;

    while index < toks.len() {
        if depth[index] != 0 {
            return None;
        }
        let start = index;
        let (prefix, at) = parse_constraint_prefix(toks, index)?;
        if at >= toks.len() {
            return None;
        }
        let lower = toks[at].text.to_ascii_lowercase();
        let slot = match lower.as_str() {
            "not" if word_at(toks, at + 1, "null") => {
                if column.not_null.is_some() {
                    return None;
                }
                column.not_null = Some(attach(&prefix, "not null"));
                column.named |= prefix.is_some();
                index = at + 2;
                Some(5)
            }
            "null" => {
                // R38：显式 null 省略。
                index = at + 1;
                trace.record(toks[at].text, TokenRule::RedundantDefault.doc());
                None
            }
            "storage" | "compression" => {
                let value = toks.get(at + 1)?;
                if !is_ident(value) {
                    return None;
                }
                let omit = value.text.eq_ignore_ascii_case("default");
                index = at + 2;
                if !omit {
                    let body = slice(element, toks, at, index);
                    let value = attach(&prefix, body);
                    column.named |= prefix.is_some();
                    Some(if lower == "storage" {
                        if column.storage.is_some() {
                            return None;
                        }
                        column.storage = Some(value);
                        2
                    } else {
                        if column.compression.is_some() {
                            return None;
                        }
                        column.compression = Some(value);
                        3
                    })
                } else {
                    trace.record(toks[at].text, TokenRule::RedundantDefault.doc());
                    None
                }
            }
            "collate" => {
                let mut end = at + 1;
                consume_qualified(toks, &mut end)?;
                index = end;
                if column.collate.is_some() {
                    return None;
                }
                column.collate = Some(attach(&prefix, slice(element, toks, at, index)));
                column.named |= prefix.is_some();
                Some(4)
            }
            "default" => {
                let mut end = at + 1;
                if end >= toks.len() {
                    return None;
                }
                while end < toks.len() && !(end > at + 1 && is_constraint_boundary(toks, end)) {
                    end += 1;
                }
                index = end;
                if column.default.is_some() {
                    return None;
                }
                column.default = Some(attach(&prefix, slice(element, toks, at, index)));
                column.named |= prefix.is_some();
                Some(6)
            }
            "generated" => {
                let start = at;
                let mut end = at + 1;
                if word_at(toks, end, "always") {
                    end += 1;
                } else if word_at(toks, end, "by") && word_at(toks, end + 1, "default") {
                    end += 2;
                } else {
                    return None;
                }
                if !word_at(toks, end, "as") {
                    return None;
                }
                end += 1;
                if word_at(toks, end, "identity") {
                    end += 1;
                } else {
                    end = consume_paren_group(toks, end)?;
                    if word_at(toks, end, "stored") || word_at(toks, end, "virtual") {
                        end += 1;
                    }
                }
                index = end;
                if column.generated.is_some() {
                    return None;
                }
                column.generated = Some(attach(&prefix, slice(element, toks, start, index)));
                column.named |= prefix.is_some();
                Some(7)
            }
            "unique" => {
                let mut end = at + 1;
                let mut nulls_not_distinct = false;
                if word_at(toks, end, "nulls") {
                    end += 1;
                    let not = word_at(toks, end, "not");
                    if not {
                        end += 1;
                    }
                    if !word_at(toks, end, "distinct") {
                        return None;
                    }
                    end += 1;
                    nulls_not_distinct = not;
                    if !not {
                        trace.record(toks[at + 1].text, TokenRule::RedundantDefault.doc());
                    }
                }
                let mut extras = Vec::new();
                if word_at(toks, end, "with") {
                    let extra_start = end;
                    end += 1;
                    end = consume_paren_group(toks, end)?;
                    extras.push(collapse(slice(element, toks, extra_start, end)));
                }
                if word_at(toks, end, "using") {
                    let extra_start = end;
                    end += 1;
                    if !word_at(toks, end, "index") {
                        return None;
                    }
                    end += 1;
                    if word_at(toks, end, "tablespace") {
                        end += 1;
                        end = consume_ident(toks, end)?;
                    }
                    extras.push(collapse(slice(element, toks, extra_start, end)));
                }
                index = end;
                if column.unique.is_some() {
                    return None;
                }
                let mut body = String::from("unique");
                if nulls_not_distinct {
                    body.push_str(" nulls not distinct");
                }
                for extra in extras {
                    body.push(' ');
                    body.push_str(&extra);
                }
                column.unique = Some(attach(&prefix, &body));
                column.named |= prefix.is_some();
                Some(8)
            }
            "check" => {
                let start = at;
                let mut end = at + 1;
                end = consume_paren_group(toks, end)?;
                if word_at(toks, end, "no") && word_at(toks, end + 1, "inherit") {
                    end += 2;
                }
                index = end;
                if column.check.is_some() {
                    return None;
                }
                column.check = Some(attach(&prefix, slice(element, toks, start, index)));
                column.named |= prefix.is_some();
                Some(9)
            }
            "references" => {
                let start = at;
                let mut end = at + 1;
                consume_qualified(toks, &mut end)?;
                while end < toks.len() && !is_reference_boundary(toks, end) {
                    end += 1;
                }
                index = end;
                if column.references.is_some() {
                    return None;
                }
                column.references = Some(attach(&prefix, slice(element, toks, start, index)));
                column.named |= prefix.is_some();
                Some(10)
            }
            "primary" => {
                if !word_at(toks, at + 1, "key") {
                    return None;
                }
                if column.pk.is_some() {
                    return None;
                }
                let mut end = at + 2;
                while end < toks.len() && !is_constraint_boundary(toks, end) {
                    end += 1;
                }
                let suffix = if end > at + 2 { collapse(slice(element, toks, at + 2, end)) } else { String::new() };
                column.pk = Some((prefix, suffix));
                index = end;
                column.pk_keyword = trace.enabled().then_some(toks[at].text);
                None
            }
            _ => return None,
        };
        if let Some(fields) = &mut fields
            && let Some(slot) = slot
        {
            fields[slot] = Span::new(toks[start].start, token_end(&toks[index - 1]));
            if slot < high_slot || (start != at && prefix_gap_changed(element, toks, start)) {
                order_change.get_or_insert(toks[at].text);
            }
            high_slot = high_slot.max(slot);
        }
    }
    if let Some(anchor) = order_change {
        trace.record(anchor, CreateTableEdit::ColumnOrder.doc());
    }
    column.original_fields = fields;
    Some(column)
}

fn prefix_gap_changed(element: &str, toks: &[Token<'_>], start: usize) -> bool {
    &element[token_end(&toks[start])..toks[start + 1].start] != " " || &element[token_end(&toks[start + 1])..toks[start + 2].start] != " "
}

fn parse_constraint_prefix(toks: &[Token<'_>], index: usize) -> Option<(Option<String>, usize)> {
    if !word_at(toks, index, "constraint") {
        return Some((None, index));
    }
    let name = toks.get(index + 1)?;
    if !is_ident(name) {
        return None;
    }
    Some((Some(format!("constraint {}", name.text)), index + 2))
}

fn is_type_boundary(toks: &[Token<'_>], index: usize) -> bool {
    let Some(token) = toks.get(index) else {
        return false;
    };
    if token.kind != Kind::Word {
        return false;
    }
    match token.text.to_ascii_lowercase().as_str() {
        "storage" | "compression" | "collate" | "default" | "generated" | "unique" | "check" | "references" | "primary" | "constraint" | "null" => true,
        "not" => word_at(toks, index + 1, "null"),
        _ => false,
    }
}

fn is_constraint_boundary(toks: &[Token<'_>], index: usize) -> bool {
    is_type_boundary(toks, index)
}

fn is_reference_boundary(toks: &[Token<'_>], index: usize) -> bool {
    let Some(token) = toks.get(index) else {
        return false;
    };
    if token.kind != Kind::Word {
        return false;
    }
    match token.text.to_ascii_lowercase().as_str() {
        "default" => !word_at(toks, index.wrapping_sub(1), "set"),
        "storage" | "compression" | "collate" | "generated" | "unique" | "check" | "references" | "primary" | "constraint" => true,
        "not" => word_at(toks, index + 1, "null"),
        _ => false,
    }
}

fn attach(prefix: &Option<String>, body: &str) -> String {
    match prefix {
        Some(prefix) => format!("{prefix} {body}"),
        None => body.to_owned(),
    }
}

/// R36：类型位置的名字归一；`collate numeric` 不在类型位置，故不受影响。
fn canonical_type(text: &str, dialect: Dialect, trace: &mut Trace<'_>) -> String {
    let toks = significant(text);
    if toks.is_empty() {
        return collapse(text);
    }
    let first = &toks[0];
    if first.kind != Kind::Word {
        return collapse(text);
    }
    if toks.get(1).is_some_and(|token| punct(token, ".")) {
        return collapse(text);
    }
    let lower = first.text.to_ascii_lowercase();

    if lower == "timestamp" || lower == "time" {
        if dialect == Dialect::Mysql {
            return collapse(text);
        }
        let depth = depths(&toks);
        let mut suffix = None;
        for (index, level) in depth.iter().enumerate().skip(1) {
            if *level != 0 {
                continue;
            }
            if (word_at(&toks, index, "with") || word_at(&toks, index, "without")) && word_at(&toks, index + 1, "time") && word_at(&toks, index + 2, "zone") {
                suffix = Some((index, word_at(&toks, index, "with")));
                break;
            }
        }
        if let Some((with_index, with_zone)) = suffix {
            trace.record(first.text, TokenRule::CanonicalType.doc());
            let replacement = match (lower.as_str(), with_zone) {
                ("timestamp", true) => "timestamptz",
                ("timestamp", false) => "timestamp",
                ("time", true) => "timetz",
                _ => "time",
            };
            let mut output = String::new();
            output.push_str(&text[..first.start]);
            output.push_str(replacement);
            output.push_str(&text[token_end(first)..toks[with_index].start]);
            let output = output.trim_end();
            let after = &text[token_end(&toks[with_index + 2])..];
            return collapse(&format!("{output}{after}"));
        }
        return collapse(text);
    }

    let mut replacement: Option<(&str, usize)> = None;
    match lower.as_str() {
        "double" if word_at(&toks, 1, "precision") => {
            replacement = Some((if dialect == Dialect::Mysql { "double" } else { "float8" }, 2));
        }
        "character" | "char" if word_at(&toks, 1, "varying") => {
            replacement = Some(("varchar", 2));
        }
        "character" => replacement = Some(("char", 1)),
        "integer" | "int4" => replacement = Some(("int", 1)),
        "int2" => replacement = Some(("smallint", 1)),
        "int8" => replacement = Some(("bigint", 1)),
        "bool" => replacement = Some(("boolean", 1)),
        "numeric" => replacement = Some(("decimal", 1)),
        "real" if dialect != Dialect::Mysql => replacement = Some(("float4", 1)),
        _ => {}
    }
    let Some((name, count)) = replacement else {
        return collapse(text);
    };
    trace.record(first.text, TokenRule::CanonicalType.doc());
    let mut output = String::new();
    output.push_str(&text[..first.start]);
    output.push_str(name);
    output.push_str(&text[token_end(&toks[count - 1])..]);
    collapse(&output)
}

fn parse_statement<'a>(text: &'a str, toks: &[Token<'a>]) -> Option<Parsed<'a>> {
    if toks.is_empty() || !is_word(&toks[0], "create") {
        return None;
    }
    let depth = depths(toks);
    // CTAS 的顶层 `as` 不归本模块。
    if toks.iter().enumerate().any(|(index, token)| depth[index] == 0 && is_word(token, "as")) {
        return None;
    }

    let mut index = 1;
    let mut found_table = false;
    let mut keyword = toks[0].text;
    while index < toks.len() {
        if is_word(&toks[index], "table") {
            keyword = toks[index].text;
            found_table = true;
            index += 1;
            break;
        }
        let lower = toks[index].text.to_ascii_lowercase();
        if matches!(lower.as_str(), "global" | "local" | "temporary" | "temp" | "unlogged" | "or" | "replace") {
            index += 1;
            continue;
        }
        return None;
    }
    if !found_table {
        return None;
    }
    if word_at(toks, index, "if") && word_at(toks, index + 1, "not") && word_at(toks, index + 2, "exists") {
        index += 3;
    }
    consume_qualified(toks, &mut index)?;
    let mut base_end = token_end(&toks[index - 1]);
    let mut typed = false;
    let mut pre_property = None;

    if word_at(toks, index, "of") {
        typed = true;
        index += 1;
        consume_qualified(toks, &mut index)?;
        base_end = token_end(&toks[index - 1]);
    } else if word_at(toks, index, "partition") && word_at(toks, index + 1, "of") {
        let at = index;
        let start = toks[at].start;
        let keyword = toks[at].text;
        index += 2;
        consume_qualified(toks, &mut index)?;
        let end = token_end(&toks[index - 1]);
        let source = &text[start..end];
        pre_property = Some(Property {
            source,
            keyword,
            leading: &text[base_end..start],
            text: collapse(source),
            inline_ok: property_inline(&toks[at..index], text),
        });
    }

    if index >= toks.len() || !punct(&toks[index], "(") {
        return Some(Parsed { keyword, base_header: text, inline_header: text, pre_property: None, typed, body: None, tail: "" });
    }

    let open = &toks[index];
    let close = matching_paren(toks, index)?;
    let close_token = &toks[close];
    Some(Parsed {
        keyword,
        base_header: &text[..base_end],
        inline_header: &text[..open.start],
        pre_property,
        typed,
        body: Some(&text[token_end(open)..close_token.start]),
        tail: &text[token_end(close_token)..],
    })
}

fn parse_properties<'a>(text: &'a str, trace: &mut Trace<'_>) -> Option<Vec<Property<'a>>> {
    let toks = significant(text);
    let mut properties = Vec::new();
    let mut index = 0;
    let mut previous_end = 0;
    while index < toks.len() {
        let start = index;
        if toks[index].kind != Kind::Word {
            return None;
        }
        let lower = toks[index].text.to_ascii_lowercase();
        match lower.as_str() {
            "inherits" => {
                index += 1;
                index = consume_paren_group(&toks, index)?;
            }
            "partition" => {
                index += 1;
                if word_at(&toks, index, "of") {
                    index += 1;
                    consume_qualified(&toks, &mut index)?;
                } else if word_at(&toks, index, "by") {
                    index += 1;
                    index = consume_ident(&toks, index)?;
                    index = consume_paren_group(&toks, index)?;
                } else {
                    return None;
                }
            }
            "for" => {
                index += 1;
                if !word_at(&toks, index, "values") {
                    return None;
                }
                index += 1;
                if word_at(&toks, index, "in") {
                    index += 1;
                    index = consume_paren_group(&toks, index)?;
                } else if word_at(&toks, index, "from") {
                    index += 1;
                    index = consume_paren_group(&toks, index)?;
                    if !word_at(&toks, index, "to") {
                        return None;
                    }
                    index += 1;
                    index = consume_paren_group(&toks, index)?;
                } else if word_at(&toks, index, "with") {
                    index += 1;
                    index = consume_paren_group(&toks, index)?;
                } else {
                    return None;
                }
            }
            "using" => {
                index += 1;
                index = consume_ident(&toks, index)?;
            }
            "with" => {
                index += 1;
                if punct_at(&toks, index, "(") {
                    index = consume_paren_group(&toks, index)?;
                } else {
                    index = consume_ident(&toks, index)?;
                }
            }
            "without" => {
                if word_at(&toks, index + 1, "oids") {
                    index += 2;
                    previous_end = token_end(&toks[index - 1]);
                    trace.record(toks[start].text, TokenRule::RedundantDefault.doc());
                    continue;
                }
                return None;
            }
            "on" => {
                index += 1;
                if !word_at(&toks, index, "commit") {
                    return None;
                }
                index += 1;
                if word_at(&toks, index, "preserve") && word_at(&toks, index + 1, "rows") {
                    index += 2;
                    previous_end = token_end(&toks[index - 1]);
                    trace.record(toks[start].text, TokenRule::RedundantDefault.doc());
                    continue;
                } else if word_at(&toks, index, "delete") && word_at(&toks, index + 1, "rows") {
                    index += 2;
                } else if word_at(&toks, index, "drop") {
                    index += 1;
                } else {
                    return None;
                }
            }
            "tablespace" => {
                index += 1;
                index = consume_ident(&toks, index)?;
            }
            "default" => {
                index += 1;
            }
            _ => return None,
        }
        if index <= start {
            return None;
        }
        let start_byte = toks[start].start;
        let end = token_end(&toks[index - 1]);
        let source = &text[start_byte..end];
        let property_tokens = &toks[start..index];
        properties.push(Property {
            source,
            keyword: toks[start].text,
            leading: &text[previous_end..start_byte],
            text: collapse(source),
            inline_ok: property_inline(property_tokens, text),
        });
        previous_end = end;
    }
    Some(properties)
}

fn property_inline(toks: &[Token<'_>], text: &str) -> bool {
    if toks
        .iter()
        .any(|token| token.kind == Kind::Word && ["select", "case", "and", "or"].iter().any(|word| is_word(token, word)))
    {
        return false;
    }
    let depth = depths(toks);
    let mut index = 0;
    while index < toks.len() {
        if depth[index] == 0
            && punct(&toks[index], "(")
            && let Some(close) = matching_paren(toks, index)
        {
            let inner = &text[token_end(&toks[index])..toks[close].start];
            if split_top_level(inner).len() > 3 {
                return false;
            }
            index = close + 1;
            continue;
        }
        index += 1;
    }
    true
}

fn split_top_level(text: &str) -> Vec<&str> {
    let toks = significant(text);
    if toks.is_empty() {
        return Vec::new();
    }
    let depth = depths(&toks);
    let mut parts = Vec::new();
    let mut start = 0usize;
    for (index, token) in toks.iter().enumerate() {
        if depth[index] == 0 && punct(token, ",") {
            let part = text[start..token.start].trim();
            if !part.is_empty() {
                parts.push(part);
            }
            start = token.start + 1;
        }
    }
    let part = text[start..].trim();
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

fn depths(tokens: &[Token<'_>]) -> Vec<usize> {
    let mut depth = 0usize;
    let mut result = Vec::with_capacity(tokens.len());
    for token in tokens {
        result.push(depth);
        if token.kind == Kind::Punct {
            match token.text {
                "(" | "[" => depth += 1,
                ")" | "]" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    result
}

fn matching_paren(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text {
            "(" => depth += 1,
            ")" => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn consume_paren_group(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    if !punct_at(tokens, index, "(") {
        return None;
    }
    matching_paren(tokens, index).map(|close| close + 1)
}

fn consume_ident(tokens: &[Token<'_>], index: usize) -> Option<usize> {
    tokens.get(index).is_some_and(is_ident).then_some(index + 1)
}

fn consume_qualified(tokens: &[Token<'_>], index: &mut usize) -> Option<()> {
    if !tokens.get(*index).is_some_and(is_ident) {
        return None;
    }
    *index += 1;
    while *index + 1 < tokens.len() && punct(&tokens[*index], ".") && is_ident(&tokens[*index + 1]) {
        *index += 2;
    }
    Some(())
}

fn significant(text: &str) -> Vec<Token<'_>> {
    tokens(text).into_iter().filter(|token| !matches!(token.kind, Kind::Whitespace | Kind::Comment)).collect()
}

/// 把 segment 内的空白折叠成一个空格；字符串与引号标识符原样保留。
fn collapse(text: &str) -> String {
    let mut output = String::new();
    for token in tokens(text) {
        match token.kind {
            Kind::Whitespace => {
                if !output.is_empty() && !output.ends_with(' ') {
                    output.push(' ');
                }
            }
            Kind::Comment => {}
            _ => output.push_str(token.text),
        }
    }
    output.trim().to_owned()
}

fn slice<'a>(text: &'a str, toks: &[Token<'a>], start: usize, end: usize) -> &'a str {
    &text[toks[start].start..token_end(&toks[end - 1])]
}

/// 内联 CHECK 条件的 token 化空白：折叠空白，去掉括号内侧空格，逗号后恰一空格。
fn inline_condition(text: &str) -> String {
    let mut output = String::new();
    let mut pending = false;
    for token in tokens(text) {
        match token.kind {
            Kind::Whitespace => pending = true,
            Kind::Comment => {}
            _ => {
                let before_close = token.kind == Kind::Punct && token.text == ")";
                let comma = token.kind == Kind::Punct && token.text == ",";
                if pending && !output.is_empty() && !before_close && !comma && !output.ends_with('(') {
                    output.push(' ');
                }
                output.push_str(token.text);
                pending = comma;
            }
        }
    }
    output.trim().to_owned()
}

fn token_end(token: &Token<'_>) -> usize {
    token.start + token.text.len()
}

fn is_word(token: &Token<'_>, word: &str) -> bool {
    token.kind == Kind::Word && token.text.eq_ignore_ascii_case(word)
}

fn is_ident(token: &Token<'_>) -> bool {
    matches!(token.kind, Kind::Word | Kind::QuotedIdent)
}

fn punct(token: &Token<'_>, text: &str) -> bool {
    token.kind == Kind::Punct && token.text == text
}

fn word_at(toks: &[Token<'_>], index: usize, word: &str) -> bool {
    toks.get(index).is_some_and(|token| is_word(token, word))
}

fn punct_at(toks: &[Token<'_>], index: usize, text: &str) -> bool {
    toks.get(index).is_some_and(|token| punct(token, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(sql: &str) -> String {
        layout(sql, Dialect::Postgres).expect(sql)
    }

    fn check(sql: &str, expected: &str) {
        let output = rendered(sql);
        assert_eq!(output, expected, "input: {sql}");
        assert_eq!(rendered(&output), output, "not idempotent: {sql}");
    }

    #[test]
    fn three_columns_stay_inline() {
        check("create table t (a int, b text, c boolean);", "create table t (a int, b text, c boolean)");
    }

    #[test]
    fn four_columns_break() {
        check("create table t (a int, b int, c int, d int);", "create table t (\n    a int,\n    b int,\n    c int,\n    d int\n)");
    }

    #[test]
    fn table_constraint_breaks_body() {
        check(
            "create table t (a int, b int, constraint uq unique (b));",
            "create table t (\n    a int,\n    b int,\n    constraint uq unique (b)\n)",
        );
    }

    #[test]
    fn table_constraints_are_ordered_and_aligned() {
        check(
            "create table t (a int, b int, constraint fk_b foreign key (b) references p (id), constraint uq unique (a), primary key (a, b));",
            "create table t (\n    a int not null,\n    b int not null,\n    primary key (a, b),\n    constraint uq   unique (a),\n    constraint fk_b foreign key (b) references p (id)\n)",
        );
    }

    #[test]
    fn column_primary_key_is_promoted_with_not_null() {
        check(
            "create table t (id int primary key, name text);",
            "create table t (\n    id   int not null,\n    name text,\n    primary key (id)\n)",
        );
    }

    #[test]
    fn typed_table_primary_key_keeps_options() {
        check(
            "create table employees of employee_type (name with options primary key, salary with options default 1000);",
            "create table employees of employee_type (\n    name with options not null,\n    salary with options default 1000,\n    primary key (name)\n)",
        );
    }

    #[test]
    fn table_primary_key_adds_not_null() {
        check(
            "create table t (a int, b int, primary key (a, b));",
            "create table t (\n    a int not null,\n    b int not null,\n    primary key (a, b)\n)",
        );
    }

    #[test]
    fn named_primary_key_keeps_constraint_name() {
        check(
            "create table t (id int constraint pk primary key);",
            "create table t (\n    id int not null,\n    constraint pk primary key (id)\n)",
        );
    }

    #[test]
    fn broken_columns_align_name_type_and_not_null() {
        check(
            "create table t (a int, longer varchar(10), flag boolean not null, d date);",
            "create table t (\n    a      int,\n    longer varchar(10),\n    flag   boolean not null,\n    d      date\n)",
        );
    }

    #[test]
    fn last_type_does_not_widen_not_null() {
        check(
            "create table t (code char(5) not null, title varchar(40) not null, date_prod date, kind varchar(10), len interval hour to minute, primary key (code));",
            "create table t (\n    code      char(5)     not null,\n    title     varchar(40) not null,\n    date_prod date,\n    kind      varchar(10),\n    len       interval hour to minute,\n    primary key (code)\n)",
        );
    }

    #[test]
    fn last_type_does_not_widen_not_null_in_user_table() {
        check(
            "create table myschema.user (user_id bigint not null, name varchar(40), primary key (user_id));",
            "create table myschema.user (\n    user_id bigint not null,\n    name    varchar(40),\n    primary key (user_id)\n)",
        );
    }

    #[test]
    fn absent_optional_fields_do_not_reserve_columns() {
        check(
            "create table t (id bigint not null default 1, a text collate numeric not null unique, b text unique);",
            "create table t (\n    id bigint not null default 1,\n    a  text collate numeric not null unique,\n    b  text unique\n)",
        );
    }

    #[test]
    fn extra_modifier_limits_inline_to_two_columns() {
        check("create table t (a int default 1, b int default 2);", "create table t (a int default 1, b int default 2)");
        check(
            "create table t (a int default 1, b int default 2, c int default 3);",
            "create table t (\n    a int default 1,\n    b int default 2,\n    c int default 3\n)",
        );
    }

    #[test]
    fn column_field_order_is_d2_order() {
        check(
            "create table t (a int default 1 unique collate \"C\" not null);",
            "create table t (a int collate \"C\" not null default 1 unique)",
        );
    }

    #[test]
    fn constraint_name_stays_attached() {
        check("create table t (a int constraint nn not null, b int);", "create table t (a int constraint nn not null, b int)");
    }

    #[test]
    fn explicit_null_and_default_storage_are_omitted() {
        check("create table t (a int null);", "create table t (a int)");
        check("create table t (a text storage default, b text compression default);", "create table t (a text, b text)");
    }

    #[test]
    fn type_names_are_canonical() {
        check("create table t (a integer, b int8, c bool);", "create table t (a int, b bigint, c boolean)");
        check(
            "create table t (a numeric(10, 2), b real, c double precision);",
            "create table t (a decimal(10, 2), b float4, c float8)",
        );
        check(
            "create table t (a timestamp with time zone, b time with time zone, c character varying(40));",
            "create table t (a timestamptz, b timetz, c varchar(40))",
        );
        check("create table t (a character(5), b int4, c character varying);", "create table t (a char(5), b int, c varchar)");
        check(
            "create table t (a timestamp(3) with time zone, b timestamp without time zone);",
            "create table t (a timestamptz(3), b timestamp)",
        );
    }

    #[test]
    fn collate_numeric_is_not_a_type_name() {
        check("create table t (a text collate numeric not null);", "create table t (a text collate numeric not null)");
        check("create table t (a numeric(10, 2) collate numeric);", "create table t (a decimal(10, 2) collate numeric)");
    }

    #[test]
    fn quoted_identifiers_and_strings_are_preserved() {
        check(
            "create table \"My Table\" (\"Col\" character varying(10) default 'Hello, World' not null);",
            "create table \"My Table\" (\"Col\" varchar(10) not null default 'Hello, World')",
        );
    }

    #[test]
    fn empty_body_stays_inline() {
        check("create table t ();", "create table t ()");
        check("create table t () inherits (parent_table);", "create table t () inherits (parent_table)");
    }

    #[test]
    fn properties_inline_when_body_and_property_are_simple() {
        check("create table t (a int) partition by range (a);", "create table t (a int) partition by range (a)");
        check(
            "create table t (a int) partition by range (extract(year from a), extract(month from a));",
            "create table t (a int) partition by range (extract(year from a), extract(month from a))",
        );
        check(
            "create table t (a int) with (fillfactor=70) tablespace ts;",
            "create table t (a int) with (fillfactor=70) tablespace ts",
        );
    }

    #[test]
    fn properties_break_with_broken_body_or_too_many_clauses() {
        check(
            "create table t (a int, b int, c int, d int) partition by range (a);",
            "create table t (\n    a int,\n    b int,\n    c int,\n    d int\n)\npartition by range (a)",
        );
        check(
            "create table t (a int) with (fillfactor=70) tablespace ts on commit delete rows;",
            "create table t (a int)\nwith (fillfactor=70)\ntablespace ts\non commit delete rows",
        );
    }

    #[test]
    fn partition_of_keeps_its_line_before_a_broken_body() {
        check(
            "create table cities_ab partition of cities (constraint city_id_nonzero check (city_id != 0)) for values in ('a', 'b');",
            "create table cities_ab\npartition of cities (\n    constraint city_id_nonzero check (city_id != 0)\n)\nfor values in ('a', 'b')",
        );
    }

    #[test]
    fn default_properties_are_omitted() {
        check("create table t (a int) without oids;", "create table t (a int)");
        check("create table t (a int) on commit preserve rows;", "create table t (a int)");
    }

    #[test]
    fn simple_exclude_list_stays_inline() {
        check(
            "create table t (a text, b text, exclude using gist (a with &&));",
            "create table t (\n    a text,\n    b text,\n    exclude using gist (a with &&)\n)",
        );
    }

    #[test]
    fn complex_check_conditions_break() {
        check(
            "create table t (a int, b int, constraint ck check (1 = 0 or a != 1 or (1 = 1 and b > 0 and (1 = 0 or b != 2 or (b != 3 and b != 4)))));",
            "create table t (\n    a int,\n    b int,\n    constraint ck check (\n        1 = 0\n        or a != 1\n        or (\n            1 = 1\n            and b > 0\n            and (\n                1 = 0\n                or b != 2\n                or (b != 3 and b != 4)\n            )\n        )\n    )\n)",
        );
    }

    #[test]
    fn inlines_multiline_check_with_normalized_spaces() {
        let sql = "create table t (\n    id int,\n    constraint ck check (\n        coalesce(id, 0) > 0\n        and id in (\n            1,\n            2\n        )\n    )\n);";
        let expected = "create table t (\n    id int,\n    constraint ck check (coalesce(id, 0) > 0 and id in (1, 2))\n)";
        let output = rendered(sql);
        assert_eq!(output, expected);
        assert_eq!(rendered(expected), expected);
        let checked = format!("{output};");
        assert!(crate::sql::check(&checked).is_empty(), "{:?}", crate::sql::check(&checked));
    }

    #[test]
    fn inlines_multiline_simple_check() {
        let sql = "create table t (\n    a int,\n    check (a >\n0)\n);";
        let expected = "create table t (\n    a int,\n    check (a > 0)\n)";
        let output = rendered(sql);
        assert_eq!(output, expected);
        assert_eq!(rendered(expected), expected);
        let checked = format!("{output};");
        assert!(crate::sql::check(&checked).is_empty(), "{:?}", crate::sql::check(&checked));
    }

    #[test]
    fn long_exclude_list_breaks() {
        check(
            "create table t (a text, b text, c text, d text, exclude using gist (a with =, b with =, c with =, d with =));",
            "create table t (\n    a text,\n    b text,\n    c text,\n    d text,\n    exclude using gist (\n        a with =,\n        b with =,\n        c with =,\n        d with =\n    )\n)",
        );
    }

    #[test]
    fn ctas_is_not_owned() {
        assert_eq!(layout("create table t as select 1", Dialect::Postgres), None);
        assert_eq!(layout("create table t (a int) as select 1", Dialect::Postgres), None);
    }

    #[test]
    fn no_paren_partition_table_stays_one_line() {
        check("create table cities_partdef partition of cities default;", "create table cities_partdef partition of cities default");
    }
}
