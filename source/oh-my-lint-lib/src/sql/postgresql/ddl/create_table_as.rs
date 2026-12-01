//! PostgreSQL `CREATE TABLE AS` 版式（D8）。

use crate::sql::decision;
use crate::sql::lexer::{Kind, Token, tokens};
use crate::sql::parse::Dialect;
use crate::sql::postgresql::dql::Mode;
use crate::sql::rules::Changes;

use super::{DdlStatement, KeywordParens};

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
        when = !Self::starts_ctas_select(body) || decision::is_simple(body),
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

impl CtasBodyStrategy {
    /// 渲染 CTAS；不是带顶层 `as` 的 CREATE 语句或无法渲染时返回 `None`。
    pub(crate) fn layout_traced(sql: &str, dialect: Dialect, changes: &mut Changes) -> Option<String> {
        let statement = DdlStatement::parse(sql)?;
        let flat = DdlStatement::significant(statement.text());
        if !DdlStatement::is_word(flat.first(), "create") {
            return None;
        }
        let as_index = DdlStatement::depth_zero_word(&flat, "as")?;
        let mut local = Changes::new(changes.enabled());
        let output = Self::render(statement.text(), &flat, as_index, dialect, &mut local)?;
        statement.finish(output, local, changes)
    }

    /// D8：header 单行；简单或非 `select` 查询体同行，复杂查询体 `as (` 换行、+4、`)` 回 0。
    fn render(statement: &str, flat: &[Token], as_index: usize, dialect: Dialect, changes: &mut Changes) -> Option<String> {
        if !Self::is_create_table(flat, as_index) {
            return None;
        }
        let keyword = DdlStatement::span(flat.get(as_index)?);
        let header = KeywordParens::space_parens(&KeywordParens::inline(statement[..keyword.start].trim_end()));
        let rest = statement[keyword.end..].trim_start();
        if rest.is_empty() {
            return None;
        }
        let rest_start = statement.len() - rest.len();
        let body = CtasBody::parse(rest)?;
        let inner = body.inner;
        let strategy = Self::select(inner);
        let clause_changed =
            changes.enabled() && (statement[..keyword.start].strip_suffix(' ') != Some(header.as_str()) || &statement[keyword.end..rest_start] != " " || body.offset == 0 || body.tail != body.suffix);
        let mut output = format!("{header} as (");
        let body_changed;
        if strategy.mode() == Mode::Inline {
            let rendered = KeywordParens::space_parens(&KeywordParens::inline(inner));
            body_changed = changes.enabled() && inner != rendered;
            output.push_str(&rendered);
            output.push(')');
        } else {
            let (dedented, margin) = Self::dedent(inner);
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
    fn dedent(text: &str) -> (String, usize) {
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

    /// `create` 与顶层 `as` 之间必须出现 `table`。
    fn is_create_table(tokens: &[Token], as_index: usize) -> bool {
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
}

struct CtasBody<'a> {
    inner: &'a str,
    offset: usize,
    tail: &'a str,
    suffix: &'static str,
}

impl<'a> CtasBody<'a> {
    /// 拆出查询体与尾部；查询体统一去括号重排，默认 `with data` 省略。
    fn parse(rest: &'a str) -> Option<Self> {
        let flat = DdlStatement::significant(rest);
        let (inner, offset, tail) = if rest.starts_with('(') {
            let close = DdlStatement::matching_paren(&flat, 0)?;
            let close = DdlStatement::span(flat.get(close)?);
            (&rest[1..close.start], 1, &rest[close.end..])
        } else {
            let (inner, tail) = Self::split_trailing_data(rest, &flat);
            (inner, 0, tail)
        };
        let suffix = Self::suffix(tail.trim())?;
        Some(Self { inner, offset, tail, suffix })
    }

    /// 把尾部规范成空或 `with no data`；无法识别的尾部视为不可渲染。
    fn suffix(tail: &str) -> Option<&'static str> {
        let suffix = KeywordParens::space_parens(&KeywordParens::inline(tail));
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
    fn split_trailing_data(rest: &'a str, flat: &[Token]) -> (&'a str, &'a str) {
        let len = flat.len();
        let end = if len >= 3 && DdlStatement::is_word(flat.get(len - 1), "data") && DdlStatement::is_word(flat.get(len - 2), "no") && DdlStatement::is_word(flat.get(len - 3), "with") {
            flat[len - 3].start
        } else if len >= 2 && DdlStatement::is_word(flat.get(len - 1), "data") && DdlStatement::is_word(flat.get(len - 2), "with") {
            flat[len - 2].start
        } else {
            rest.len()
        };
        let inner = rest[..end].trim_end();
        (inner, &rest[inner.len()..])
    }
}

#[cfg(test)]
fn layout(sql: &str, dialect: Dialect) -> Option<String> {
    CtasBodyStrategy::layout_traced(sql, dialect, &mut Changes::new(false))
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
