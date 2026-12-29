//! SQL 断行规则：检查与增量修复。

mod core;
mod file_end;
mod mysql;
mod postgresql;
pub(crate) mod rules;

pub(crate) use core::{astmap, lexer, parse, splitter, token};
use postgresql::dml::on_conflict;
use postgresql::dql::values;
pub(crate) use postgresql::dql::{checker, fix};
pub(crate) use postgresql::expr as decision;
pub(crate) use postgresql::file::{comments, realign, reorder as groups};

pub(crate) use file_end::FileEndRule;
pub use file_end::splice_with_file_end;
pub use parse::Dialect;

use oh_my_lint_lib_core::model::RuleDoc;
use oh_my_lint_lib_core::span::Span;
use postgresql::dql::clause_decision::ClauseChanges;
use rules::{Changes, TokenMap};

use crate::sql::parse::StatementKind;

/// 格式化策略。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FormatMode {
    /// 只处理有显式策略的语句，其余语句原样保留。
    Conservative,
    /// 没有显式策略时仍执行 token 规范化等兜底处理。
    #[default]
    BestEffort,
}

#[oh_my_lint_macro::clause_rules(applies_to = "SQL blocks")]
enum BlockRule {
    #[rule(
        code = "terminate-final-statement",
        description = "End the last SQL statement with a semicolon",
        trigger = "The final parsed statement has no terminating semicolon or trailing comment.",
        layout = "Add a semicolon immediately after the statement.",
        rationale = "The explicit terminator makes the last statement safe to append to.",
        before = "select 1",
        after = "select 1;"
    )]
    FinalSemicolon,
}

/// 检查一段 SQL（Postgres 方言），返回块内坐标的诊断。
pub fn check(sql: &str) -> Vec<oh_my_lint_lib_core::model::Finding> {
    check_with(sql, Dialect::Postgres)
}

/// 按指定方言检查；无法解析的语句跳过，不报 finding。
pub fn check_with(sql: &str, dialect: Dialect) -> Vec<oh_my_lint_lib_core::model::Finding> {
    check_with_mode(sql, dialect, FormatMode::BestEffort)
}

/// 按指定方言与格式化策略检查；保守模式跳过没有显式策略的语句。
pub fn check_with_mode(sql: &str, dialect: Dialect, mode: FormatMode) -> Vec<oh_my_lint_lib_core::model::Finding> {
    crate::sql::lexer::with_dialect(dialect, || check_with_inner(sql, dialect, mode))
}

fn check_with_inner(sql: &str, dialect: Dialect, mode: FormatMode) -> Vec<oh_my_lint_lib_core::model::Finding> {
    let has_meta = crate::psql::has_meta(sql);
    let mut findings = Vec::new();
    let spans = crate::sql::splitter::statements(sql);
    let mut last_kind = None;
    for span in &spans {
        let statement = &sql[span.start..span.end];
        last_kind = crate::sql::parse::classify_one(statement, dialect).ok();
        let Some(kind) = last_kind else {
            continue;
        };
        if crate::sql::lexer::has_comment(statement) {
            if mode == FormatMode::BestEffort
                && let Some(rendered) = token_only(statement, dialect)
            {
                findings.extend(
                    token::issues_applied(statement, &rendered)
                        .into_iter()
                        .map(|issue| coded_finding(issue.message, issue.span.shift(span.start), issue.rule)),
                );
            }
            continue;
        }
        let Some((rendered, clauses, trace)) = check_statement(statement, kind, dialect, mode) else {
            if mode == FormatMode::Conservative {
                last_kind = None;
            }
            continue;
        };
        let differs = if kind == StatementKind::CreateIndex {
            // 同组索引的 `on` 对齐会引入额外空格；结构错误仍由 token 规则报告。
            comparable(&rendered) != comparable(statement)
        } else {
            rendered != statement
        };
        if differs {
            findings.extend(diff_findings(statement, kind, *span, &rendered, clauses, trace));
        }
    }
    if !has_meta {
        let mut comments = Changes::new(true);
        realign::check_comment_blocks(sql, &mut comments);
        findings.extend(traced_findings(comments, 0));
    }
    let last_has_comment = spans.last().is_some_and(|span| crate::sql::lexer::has_comment(&sql[span.start..span.end]));
    if !has_meta
        && let Some(last) = spans.last()
        && last_kind.is_some()
        && !last_has_comment
        && !has_terminating_semicolon(sql, last.end)
    {
        findings.push(coded_finding("statement must end with a semicolon".to_owned(), Span::empty(last.end), BlockRule::FinalSemicolon.doc()));
    }
    findings
}

/// 检查与修复共用同一条语句渲染管线；`check` 只比较渲染结果。
fn check_statement(statement: &str, kind: StatementKind, dialect: Dialect, mode: FormatMode) -> Option<(String, ClauseChanges, Changes)> {
    let (output, mut clauses, mut trace) = format_statement(statement, kind, dialect, true, mode)?;
    let output = format_values_and_conflict(&output, dialect, kind == StatementKind::Insert, statement, &mut trace);
    confirm_restored_sources(statement, &output, &mut trace);
    let mut whitespace = Changes::new(true);
    let rendered = comments::trim_trailing_spaces_traced(&output, dialect, &mut whitespace);
    trace.extend_mapped(whitespace, &output, statement);
    trace.extend(clauses.confirmed_local(statement, &rendered, dialect), 0);
    token::changes(statement, &rendered, &mut trace);
    Some((rendered, clauses, trace))
}

/// 已命名编辑只报告真正落地的变化；保留其余渲染差异的语句级提示。
fn diff_findings(statement: &str, kind: StatementKind, span: Span, rendered: &str, clauses: ClauseChanges, trace: Changes) -> Vec<oh_my_lint_lib_core::model::Finding> {
    let mut findings: Vec<_> = traced_findings(trace, span.start).collect();
    findings.extend(clauses.confirmed(statement, rendered).into_iter().map(|change| {
        let anchor = &statement[change.span.start..change.span.end];
        coded_finding(change.rule.message(anchor), change.span.shift(span.start), change.rule.doc())
    }));
    if findings.is_empty() {
        findings.push(finding(format!("{} layout differs", label(kind)), span));
    } else {
        findings.sort_unstable_by(|left, right| left.span.cmp(&right.span).then_with(|| left.code.cmp(&right.code)));
        findings.dedup_by(|left, right| left.span == right.span && left.code == right.code);
    }
    findings
}

fn traced_findings(trace: Changes, offset: usize) -> impl Iterator<Item = oh_my_lint_lib_core::model::Finding> {
    trace
        .into_entries()
        .map(move |change| coded_finding(change.doc.description.to_owned(), change.span.shift(offset), change.doc))
}

fn coded_finding(message: String, span: Span, doc: &RuleDoc) -> oh_my_lint_lib_core::model::Finding {
    let mut finding = finding(message, span);
    finding.code = Some(doc.code.to_owned());
    finding
}

/// 忽略空白宽度差异的比较键。
fn comparable(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 语句之后（允许空白）是否紧接分号。
fn has_terminating_semicolon(sql: &str, end: usize) -> bool {
    sql.get(end..).is_some_and(|tail| tail.trim_start().starts_with(';'))
}

/// 一条块内诊断；语句级 span 已加基址。
fn finding(message: String, span: oh_my_lint_lib_core::span::Span) -> oh_my_lint_lib_core::model::Finding {
    oh_my_lint_lib_core::model::Finding {
        rule: "sql-break".to_owned(),
        code: None,
        severity: oh_my_lint_lib_core::model::Severity::Warning,
        message,
        span,
        fix: None,
    }
}

/// 派发版式模块；`None` 表示该门类没有模块能渲染。
fn layout(kind: StatementKind, sql: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
    if dialect == Dialect::Mysql {
        return mysql::layout_traced(kind, sql, changes);
    }
    match kind {
        StatementKind::Delete | StatementKind::Explain | StatementKind::Update | StatementKind::Insert => postgresql::dml::layout_traced(sql, dialect, changes),
        StatementKind::CreateTable => {
            postgresql::ddl::create_table::layout_traced(sql, dialect, changes).or_else(|| postgresql::ddl::create_table_as::CtasBodyStrategy::layout_traced(sql, dialect, changes))
        }
        StatementKind::CreateIndex => postgresql::ddl::create_index::CreateIndexRule::layout_traced(sql, dialect, changes),
        StatementKind::AlterTable => postgresql::ddl::alter_table::AlterActionStrategy::layout_traced(sql, dialect, changes),
        StatementKind::Query | StatementKind::Other => None,
    }
}

fn label(kind: StatementKind) -> &'static str {
    match kind {
        StatementKind::Query => "query",
        StatementKind::Delete => "delete",
        StatementKind::Explain => "explain",
        StatementKind::Update => "update",
        StatementKind::CreateTable => "create table",
        StatementKind::CreateIndex => "create index",
        StatementKind::AlterTable => "alter table",
        StatementKind::Insert => "insert",
        StatementKind::Other => "other",
    }
}

/// 把一段 SQL 修成房规版式（Postgres 方言）；合规输入原样返回。
pub fn format(sql: &str) -> oh_my_lint_lib_core::error::Result<String> {
    format_with(sql, Dialect::Postgres)
}

/// 按指定方言格式化；无法解析的语句逐字节保留。
pub fn format_with(sql: &str, dialect: Dialect) -> oh_my_lint_lib_core::error::Result<String> {
    format_with_mode(sql, dialect, FormatMode::BestEffort)
}

/// 按指定方言与格式化策略格式化；保守模式跳过没有显式策略的语句。
pub fn format_with_mode(sql: &str, dialect: Dialect, mode: FormatMode) -> oh_my_lint_lib_core::error::Result<String> {
    Ok(crate::sql::lexer::with_dialect(dialect, || format_with_inner(sql, dialect, None, mode)))
}

fn format_with_inner(sql: &str, dialect: Dialect, mut codes: Option<&mut Vec<String>>, mode: FormatMode) -> String {
    let track = codes.is_some();
    let has_meta = crate::psql::has_meta(sql);
    let mut trace = Changes::new(track);
    let source = if has_meta {
        strip_comments_preserving_psql(sql, dialect, &mut trace)
    } else {
        comments::strip_comments_traced(sql, dialect, &mut trace)
    };
    let spans = crate::sql::splitter::statements(&source);
    let mut output = source.clone();
    let mut last_processed = false;
    for (index, span) in spans.iter().enumerate().rev() {
        let statement = &source[span.start..span.end];
        let Ok(kind) = crate::sql::parse::classify_one(statement, dialect) else {
            continue;
        };
        let Some((replacement, mut clauses, mut statement_trace)) = format_statement(statement, kind, dialect, track, mode) else {
            continue;
        };
        if track && replacement != statement {
            statement_trace.extend(clauses.confirmed_local(statement, &replacement, dialect), 0);
            for change in clauses.confirmed(statement, &replacement) {
                statement_trace.record(change.span, change.rule.doc());
            }
            token::changes(statement, &replacement, &mut statement_trace);
            trace.extend(statement_trace, span.start);
        }
        output.replace_range(span.start..span.end, &replacement);
        if index + 1 == spans.len() {
            last_processed = true;
        }
    }
    if !has_meta
        && last_processed
        && let Some(last) = spans.last()
        && !crate::sql::lexer::has_comment(&source[last.start..last.end])
    {
        // 末尾字节不属于任何语句，替换后位置不变；据此换算最后一条语句的终点。
        let end = output.len() - (source.len() - last.end);
        ensure_final_semicolon(&mut output, end, &mut trace);
    }
    let output = format_values_and_conflict(&output, dialect, true, &source, &mut trace);
    confirm_restored_sources(&source, &output, &mut trace);
    let output = if has_meta {
        // Keep psql meta bytes, COPY data, and their line structure untouched.
        output
    } else {
        let output = if dialect == Dialect::Mysql {
            mysql::group_ddl_traced(&output)
        } else {
            groups::group_ddl_traced(&output, dialect, &mut trace, &source)
        };
        let output = realign::format_comment_blocks_traced(&output, dialect, &mut trace);
        let output = comments::trim_trailing_spaces_traced(&output, dialect, &mut trace);
        comments::collapse_blank_lines_traced(&output, &mut trace)
    };
    if let Some(codes) = codes.take()
        && output != sql
    {
        for change in trace.into_entries() {
            if !codes.iter().any(|code| code == change.doc.code) {
                codes.push(change.doc.code.to_owned());
            }
        }
    }
    output
}

/// Strip SQL comments only inside `Sql` items so psql meta commands and COPY data keep
/// their exact bytes.
fn strip_comments_preserving_psql(sql: &str, dialect: Dialect, trace: &mut Changes) -> String {
    let document = crate::psql::parse(sql);
    let mut output = String::with_capacity(sql.len());
    let mut cursor = 0;
    for item in &document.items {
        let span = match item {
            crate::psql::Item::Sql(span) => *span,
            crate::psql::Item::Meta(meta) => meta.span,
            crate::psql::Item::CopyData(span) => *span,
        };
        if span.start > cursor {
            output.push_str(&sql[cursor..span.start]);
        }
        match item {
            crate::psql::Item::Sql(span) => {
                let mut local = Changes::new(trace.enabled());
                let stripped = comments::strip_comments_traced(&sql[span.start..span.end], dialect, &mut local);
                trace.extend(local, span.start);
                output.push_str(&stripped);
            }
            crate::psql::Item::Meta(_) | crate::psql::Item::CopyData(_) => output.push_str(&sql[span.start..span.end]),
        }
        cursor = span.end;
    }
    if cursor < sql.len() {
        output.push_str(&sql[cursor..]);
    }
    output
}

/// VALUES may temporarily inline an already-correct ON CONFLICT boundary.
fn format_values_and_conflict(text: &str, dialect: Dialect, conflict: bool, original: &str, trace: &mut Changes) -> String {
    let mut values = Changes::new(trace.enabled());
    let mut on_conflict = Changes::new(trace.enabled());
    let mut rendered = values::format_traced_from(text, dialect, &mut values, original);
    if conflict && dialect != Dialect::Mysql {
        let fixed = on_conflict::OnConflictRule::format_traced(&rendered, dialect, &mut on_conflict);
        on_conflict.remap(&rendered, original);
        rendered = fixed;
    }
    if !on_conflict.is_empty() {
        let map = TokenMap::new(original, &rendered);
        on_conflict.retain(|span, doc| doc.code != on_conflict::OnConflictRule::ClauseLine.code() || map.leading_gap_changed(span));
    }
    trace.extend(values, 0);
    trace.extend(on_conflict, 0);
    rendered
}

fn confirm_restored_sources(original: &str, rendered: &str, trace: &mut Changes) {
    let code = postgresql::dml::sources::SourceStrategy::Inline.code();
    if trace.contains(code) {
        let map = TokenMap::new(original, rendered);
        trace.retain(|anchor, doc| doc.code != code || !postgresql::dml::sources::SourceStrategy::inline_source_is_unchanged(original, rendered, anchor, &map));
    }
}

/// 渲染一条语句；`None` 表示跳过该语句、逐字节保留原文。
fn format_statement(statement: &str, kind: StatementKind, dialect: Dialect, track_rules: bool, mode: FormatMode) -> Option<(String, ClauseChanges, Changes)> {
    let mut clauses = ClauseChanges::new(track_rules);
    let mut trace = Changes::new(track_rules);
    if lexer::has_comment(statement) {
        if mode == FormatMode::Conservative {
            return None;
        }
        return Some((token_only(statement, dialect).unwrap_or_else(|| statement.to_owned()), clauses, trace));
    }
    let output = match kind {
        StatementKind::Query => {
            if mode == FormatMode::Conservative {
                // 保守模式只保留 DQL 引擎的收敛结果；引擎报错时跳过整条语句，不回落 token 规范化。
                let normalize = |text: &str| {
                    if dialect == Dialect::Mysql { mysql::normalize(text) } else { crate::sql::token::normalize(text) }
                };
                let mut current = normalize(statement);
                for _ in 0..4 {
                    let Ok((formatted, pass)) = fix::format_with_changes(&current, dialect, track_rules) else {
                        return None;
                    };
                    let next = normalize(&formatted);
                    if next != current {
                        clauses.extend(pass, &current, statement);
                    }
                    if next == current {
                        break;
                    }
                    current = next;
                }
                current
            } else if dialect == Dialect::Mysql {
                mysql::format_query(statement, &mut clauses, track_rules)
            } else {
                let mut current = crate::sql::token::normalize(statement);
                // token 规范化可能让原本布局器拒绝的表达式变得可布局；继续跑到不动点。
                for _ in 0..4 {
                    let Ok((formatted, pass)) = fix::format_with_changes(&current, dialect, track_rules) else {
                        break;
                    };
                    let next = crate::sql::token::normalize(&formatted);
                    if next != current {
                        clauses.extend(pass, &current, statement);
                    }
                    if next == current {
                        break;
                    }
                    current = next;
                }
                current
            }
        }
        StatementKind::Delete | StatementKind::Explain | StatementKind::Update | StatementKind::CreateTable | StatementKind::CreateIndex | StatementKind::AlterTable | StatementKind::Insert => {
            let laid_out = layout(kind, statement, dialect, &mut trace);
            if mode == FormatMode::Conservative {
                match laid_out {
                    Some(output) => output,
                    None if kind == StatementKind::Insert => token_only(statement, dialect).unwrap_or_else(|| statement.to_owned()),
                    None => return None,
                }
            } else {
                laid_out.or_else(|| token_only(statement, dialect)).unwrap_or_else(|| statement.to_owned())
            }
        }
        StatementKind::Other => {
            if mode == FormatMode::Conservative {
                return None;
            }
            token_only(statement, dialect).unwrap_or_else(|| statement.to_owned())
        }
    };
    if crate::sql::parse::classify_one(&output, dialect).is_err() {
        if mode == FormatMode::Conservative {
            return None;
        }
        return token_only(statement, dialect).map(|text| (text, ClauseChanges::new(track_rules), Changes::new(track_rules)));
    }
    Some((output, clauses, trace))
}

/// DQL 布局器不支持的语句仍执行 token 规范化；结构版式保持原样。
fn token_only(statement: &str, dialect: Dialect) -> Option<String> {
    let normalized = if dialect == Dialect::Mysql {
        mysql::normalize(statement)
    } else {
        crate::sql::token::normalize(statement)
    };
    if normalized == statement {
        return None;
    }
    crate::sql::parse::classify_one(&normalized, dialect).ok()?;
    Some(normalized)
}

/// R26：最后一条语句被处理时，确保语句之后有一个分号。
fn ensure_final_semicolon(text: &mut String, end: usize, trace: &mut Changes) {
    if !has_terminating_semicolon(text, end) {
        text.insert(end, ';');
        trace.record(Span::empty(end), BlockRule::FinalSemicolon.doc());
    }
}

/// 规则入口：`sql-break`。
pub struct SqlRule {
    dialect: Dialect,
    mode: FormatMode,
}

impl SqlRule {
    /// 用指定解析方言构造规则。
    pub fn new(dialect: Dialect) -> Self {
        Self { dialect, mode: FormatMode::BestEffort }
    }

    /// 用指定解析方言与格式化策略构造规则。
    pub fn with_mode(dialect: Dialect, mode: FormatMode) -> Self {
        Self { dialect, mode }
    }
}

impl Default for SqlRule {
    fn default() -> Self {
        Self::new(Dialect::Postgres)
    }
}
/// SQL formatter 暴露给 `rules` / `explain` 的静态元数据;
pub fn rule_metadata() -> (&'static str, &'static str, &'static [RuleDoc]) {
    use oh_my_lint_lib_core::model::Rule as _;

    let rule = SqlRule::default();
    (rule.id(), rule.description(), rule.codes())
}

impl oh_my_lint_lib_core::model::Rule for SqlRule {
    fn id(&self) -> &'static str {
        "sql-break"
    }

    fn description(&self) -> &'static str {
        "SQL layout and token normalization."
    }

    fn codes(&self) -> &'static [RuleDoc] {
        use postgresql::{ddl, dml, dql, file};

        const GROUPS: &[&[RuleDoc]] = &[
            dql::r#where::ConditionStrategy::DOCS,
            dql::select::SelectStrategy::DOCS,
            dql::from::FromStrategy::DOCS,
            dql::join::JoinStrategy::DOCS,
            dql::checker::QueryRule::DOCS,
            dql::group_by::GroupByStrategy::DOCS,
            dql::order_by::OrderByStrategy::DOCS,
            dql::case::CaseStrategy::DOCS,
            dql::group::ConditionGroupStrategy::DOCS,
            dql::function::FunctionArgRule::DOCS,
            dql::rollup::RollupStrategy::DOCS,
            dql::subquery::SubqueryStrategy::DOCS,
            dql::subquery::SubqueryShapeRule::DOCS,
            dql::with::WithStrategy::DOCS,
            dql::with::WithShapeRule::DOCS,
            dql::set_op::SetEdit::DOCS,
            dql::values::ValuesStrategy::DOCS,
            dql::values::ValuesRule::DOCS,
            dml::returning::ReturningStrategy::DOCS,
            dml::returning::ReturningEdit::DOCS,
            dml::sources::SourceStrategy::DOCS,
            dml::cte::DmlCteEdit::DOCS,
            dml::header::DmlHeaderEdit::DOCS,
            dml::update::UpdateSetStrategy::DOCS,
            dml::update::UpdateStatementStrategy::DOCS,
            dml::delete::DeleteStatementStrategy::DOCS,
            dml::insert::InsertEdit::DOCS,
            dml::explain::ExplainEdit::DOCS,
            dml::on_conflict::OnConflictRule::DOCS,
            ddl::create_table::TableBodyStrategy::DOCS,
            ddl::create_table::TablePropertyStrategy::DOCS,
            ddl::create_table::TableCheckStrategy::DOCS,
            ddl::create_table::TableExcludeStrategy::DOCS,
            ddl::create_table::CreateTableEdit::DOCS,
            ddl::create_index::CreateIndexRule::DOCS,
            ddl::alter_table::AlterActionStrategy::DOCS,
            ddl::alter_table::AlterColumnRule::DOCS,
            ddl::alter_table::AlterExcludeStrategy::DOCS,
            ddl::create_table_as::CtasClauseRule::DOCS,
            ddl::create_table_as::CtasBodyStrategy::DOCS,
            token::TokenRule::DOCS,
            file::FileRule::DOCS,
            BlockRule::DOCS,
            FileEndRule::DOCS,
        ];
        static DOCS: [RuleDoc; count(GROUPS)] = {
            let mut docs = [GROUPS[0][0]; count(GROUPS)];
            let mut tail = docs.as_mut_slice();
            let mut index = 0;
            while index < GROUPS.len() {
                let (head, rest) = tail.split_at_mut(GROUPS[index].len());
                head.copy_from_slice(GROUPS[index]);
                tail = rest;
                index += 1;
            }
            let mut right = 1;
            while right < docs.len() {
                let mut left = 0;
                while left < right {
                    assert!(!same_code(docs[left].code, docs[right].code), "duplicate SQL rule code");
                    left += 1;
                }
                right += 1;
            }
            docs
        };

        const fn count(groups: &[&[RuleDoc]]) -> usize {
            let mut count = 0;
            let mut index = 0;
            while index < groups.len() {
                count += groups[index].len();
                index += 1;
            }
            count
        }

        const fn same_code(left: &str, right: &str) -> bool {
            let left = left.as_bytes();
            let right = right.as_bytes();
            if left.len() != right.len() {
                return false;
            }
            let mut index = 0;
            while index < left.len() {
                if left[index] != right[index] {
                    return false;
                }
                index += 1;
            }
            true
        }

        &DOCS
    }

    fn check(&self, block: &oh_my_lint_lib_core::model::Block) -> Vec<oh_my_lint_lib_core::model::Finding> {
        crate::sql::check_with_mode(&block.text, self.dialect, self.mode)
    }

    fn fix(&self, block: &oh_my_lint_lib_core::model::Block) -> Option<oh_my_lint_lib_core::model::Fix> {
        let mut codes = Vec::new();
        let formatted = lexer::with_dialect(self.dialect, || format_with_inner(&block.text, self.dialect, Some(&mut codes), self.mode));
        if formatted == block.text {
            return None;
        }
        codes.sort_unstable();
        Some(oh_my_lint_lib_core::model::Fix {
            edits: vec![oh_my_lint_lib_core::model::TextEdit { span: oh_my_lint_lib_core::span::Span::new(0, block.text.len()), replacement: formatted }],
            scope: oh_my_lint_lib_core::model::FixScope::Local,
            safety: oh_my_lint_lib_core::model::FixSafety::Safe,
            codes,
        })
    }

    fn can_fix(&self, _block: &oh_my_lint_lib_core::model::Block) -> oh_my_lint_lib_core::error::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
