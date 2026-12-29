//! 深度感知切分：括号内的关键字、逗号、and/or 都不算切点。

/// 参与子句级判定的关键字；顺序决定同一位置上的最长匹配（`union all` 先于 `union`）。
pub const CLAUSE_KEYWORDS: [&str; 11] = ["select", "from", "where", "group by", "having", "order by", "limit", "union all", "union", "intersect", "except"];

/// 集合运算；出现即不能整条内联。
pub const SET_OPERATORS: [&str; 4] = ["union all", "union", "intersect", "except"];

/// 断行标记；不计入元素数。
pub const SENTINELS: [&str; 2] = ["1 = 1", "1 = 0"];

/// 语句边界：空行后跟 select / with。
static STATEMENT_BREAK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?m)\A\n\s*\n\s*(?:select|with)\b").expect("valid statement break"));

/// 一个子句：关键字起点、正文半开区间。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Clause {
    pub kind: &'static str,
    pub keyword_start: usize,
    pub body_start: usize,
    pub body_end: usize,
}

/// 元素与它前面的连接词；首元素为 `None`。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Connector {
    None,
    Comma,
    And,
    Or,
}

/// 一个子句元素。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Element {
    pub text: String,
    pub connector: Connector,
}

/// 切出深度 0 的子句；正文包含关键字后的空白，直到下一个子句或文本结束。
pub fn clause_spans(text: &str) -> Vec<Clause> {
    let masked = crate::sql::lexer::mask(text);
    let bytes = masked.as_bytes();
    let mut marks: Vec<(usize, &'static str)> = Vec::new();
    let mut depth: i32 = 0;
    let mut index = 0;

    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'(' {
            depth += 1;
            index += 1;
            continue;
        }
        if byte == b')' {
            depth -= 1;
            index += 1;
            continue;
        }
        if depth == 0 && (index == 0 || !is_identifier_byte(bytes[index - 1])) {
            let matched = CLAUSE_KEYWORDS.iter().copied().find(|kind| {
                let end = index + kind.len();
                bytes.get(index..end).is_some_and(|word| word.eq_ignore_ascii_case(kind.as_bytes()))
                    && !bytes.get(end).is_some_and(|&byte| is_identifier_byte(byte))
                    && (*kind != "from" || !previous_word(bytes, index).eq_ignore_ascii_case(b"distinct"))
            });
            if let Some(kind) = matched {
                marks.push((index, kind));
                index += kind.len();
                continue;
            }
        }
        index += 1;
    }

    let mut clauses = Vec::new();
    for (order, (position, kind)) in marks.iter().enumerate() {
        let body_start = position + kind.len();
        let body_end = marks.get(order + 1).map_or(text.len(), |(next, _)| *next);
        clauses.push(Clause { kind, keyword_start: *position, body_start, body_end });
    }
    clauses
}

/// 切出子句元素：where / having 按布尔连接词，其余按深度 0 逗号；去掉开头的断行哨兵。
pub fn split_elements(kind: &str, body: &str) -> Vec<Element> {
    if kind == "where" || kind == "having" {
        let mut items = split_conditions(body);
        if items.first().is_some_and(|element| SENTINELS.contains(&element.text.as_str())) {
            items.remove(0);
        }
        items
    } else {
        split_depth(body)
    }
}

/// 正文在括号外是否换行——即该子句是否已经逐元素展开。
pub fn has_top_level_newline(body: &str) -> bool {
    let mut depth: i32 = 0;
    for token in crate::sql::lexer::tokens(body) {
        match token.kind {
            crate::sql::lexer::Kind::Punct if token.text == "(" || token.text == "[" => depth += 1,
            crate::sql::lexer::Kind::Punct if token.text == ")" || token.text == "]" => depth -= 1,
            crate::sql::lexer::Kind::Whitespace if depth == 0 && token.text.contains('\n') => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// 布尔组：括号内正文的字节区间。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Group {
    pub start: usize,
    pub end: usize,
}

/// 找出全部布尔组（含嵌套）；跳过子查询、函数、限定名与 `case` 括号。
pub fn boolean_group_spans(text: &str) -> Vec<Group> {
    group_spans(text, false)
}

/// 布局用的条件组：布尔组再加上“内部含子查询的单条件括号”。
///
/// token 层不能用这个集合递归，否则会给已经包好的 between 再补一层括号。
pub fn condition_group_spans(text: &str) -> Vec<Group> {
    group_spans(text, true)
}

fn group_spans(text: &str, include_single: bool) -> Vec<Group> {
    let masked = crate::sql::lexer::mask(text);
    let bytes = masked.as_bytes();
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (index, byte) in bytes.iter().enumerate() {
        match *byte {
            b'(' => stack.push(index),
            b')' => {
                if let Some(open) = stack.pop() {
                    pairs.push((open, index));
                }
            }
            _ => {}
        }
    }
    let mut groups = Vec::new();
    for (open, close) in pairs {
        let inner = &masked[open + 1..close];
        let trimmed = inner.trim_start();
        if starts_with_word(trimmed, "select") || starts_with_word(trimmed, "with") || starts_with_word(trimmed, "case") {
            continue;
        }
        if !is_group_prefix(&masked, open) {
            continue;
        }
        let inner = &text[open + 1..close];
        if split_elements("where", inner).len() >= 2 || (include_single && all_statements(inner).len() > 1) {
            groups.push(Group { start: open + 1, end: close });
        }
    }
    groups.sort_by_key(|group| group.start);
    groups
}

/// 括号前是否处在“条件组”位置：紧邻控制关键字、逗号、运算符或行首。
fn is_group_prefix(masked: &str, open: usize) -> bool {
    let bytes = masked.as_bytes();
    let mut index = open;
    while index > 0 && bytes[index - 1].is_ascii_whitespace() {
        index -= 1;
    }
    let Some(last) = index.checked_sub(1) else {
        return true;
    };
    match bytes[last] {
        byte if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' => {
            let mut start = last;
            while start > 0 {
                let previous = bytes[start - 1];
                if previous.is_ascii_alphanumeric() || previous == b'_' || previous == b'$' {
                    start -= 1;
                } else {
                    break;
                }
            }
            matches!(
                masked[start..last + 1].to_ascii_lowercase().as_str(),
                "and" | "or" | "not" | "where" | "having" | "on" | "when" | "then" | "else"
            )
        }
        b'.' | b']' | b')' => false,
        _ => true,
    }
}

/// 文本去掉前导空白后是否以某个词开头（按词边界判断）。
fn starts_with_word(text: &str, word: &str) -> bool {
    let Some(rest) = text.strip_prefix(word) else {
        return false;
    };
    rest.chars().next().is_none_or(|character| !(character.is_alphanumeric() || character == '_' || character == '$'))
}
pub fn all_statements(text: &str) -> Vec<oh_my_lint_lib_core::span::Span> {
    let mut blocks = vec![oh_my_lint_lib_core::span::Span::new(0, text.len())];
    let masked = split_mask(text);
    let mut starts: Vec<usize> = Vec::new();
    for (index, byte) in masked.bytes().enumerate() {
        if byte == b'(' {
            starts.push(index);
        } else if byte == b')' {
            let Some(start) = starts.pop() else {
                continue;
            };
            if starts_with_statement(&masked[start + 1..index]) {
                let inner = &text[start + 1..index];
                let leading = inner.len() - inner.trim_start().len();
                blocks.push(oh_my_lint_lib_core::span::Span::new(start + 1 + leading, index));
            }
        }
    }
    blocks
}

/// 按深度 0 的分号、psql 元命令边界或「空行 + select/with」切出多条语句。
pub fn statements(text: &str) -> Vec<oh_my_lint_lib_core::span::Span> {
    let document = crate::psql::parse(text);
    let metas: Vec<oh_my_lint_lib_core::span::Span> = document
        .items
        .iter()
        .filter_map(|item| match item {
            crate::psql::Item::Meta(meta) => Some(meta.span),
            _ => None,
        })
        .collect();
    let boundary = crate::psql::mask(text);
    let masked = crate::sql::lexer::mask(boundary.as_ref());
    let bytes = masked.as_bytes();
    let mut bounds: Vec<(usize, usize)> = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0;
    let mut index = 0;
    let mut next_meta = 0;

    while index < bytes.len() {
        if let Some(meta) = metas.get(next_meta)
            && index == meta.start
        {
            bounds.push((start, meta.start));
            start = meta.end;
            index = meta.end;
            depth = 0;
            next_meta += 1;
            continue;
        }
        match bytes[index] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b';' if depth == 0 => {
                bounds.push((start, index));
                start = index + 1;
            }
            b'\n' if depth == 0 && STATEMENT_BREAK.is_match(&masked[index..]) && !with_prefix_without_main_query(&masked[start..index]) => {
                bounds.push((start, index));
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    bounds.push((start, text.len()));

    bounds
        .into_iter()
        .filter_map(|(begin, end)| {
            let chunk = &boundary.as_ref()[begin..end];
            let trimmed = chunk.trim();
            if trimmed.is_empty() {
                return None;
            }
            let leading = chunk.len() - chunk.trim_start().len();
            let start = begin + leading;
            let end = start + trimmed.len();
            let (start, end) = trim_outer_comments(text, start, end);
            (start < end).then_some(oh_my_lint_lib_core::span::Span::new(start, end))
        })
        .collect()
}

/// 去掉语句块首尾的纯注释与空白，让结构规则只看 SQL 本体。
///
/// 注释仍留在原文里：span 只覆盖 SQL，替换时不会碰它们。
fn trim_outer_comments(text: &str, mut start: usize, mut end: usize) -> (usize, usize) {
    loop {
        while start < end && text.as_bytes()[start].is_ascii_whitespace() {
            start += 1;
        }
        if text[start..end].starts_with("--") {
            match text[start..end].find('\n') {
                Some(index) => start += index + 1,
                None => start = end,
            }
            continue;
        }
        if text[start..end].starts_with("/*") {
            match text[start + 2..end].find("*/") {
                Some(index) => start += 2 + index + 2,
                None => start = end,
            }
            continue;
        }
        break;
    }
    while start < end && text.as_bytes()[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    (start, end)
}

/// 切分前先抹掉 psql 元命令与 `COPY ... FROM stdin` 数据块，避免词法器整段回退。
///
/// 元命令与 `COPY` 数据可能包含分号或引号。这里只做等长空白替换，原文切片与
/// span 不受影响。
fn split_mask(text: &str) -> String {
    crate::sql::lexer::mask(crate::psql::mask(text).as_ref())
}

fn split_depth(body: &str) -> Vec<Element> {
    let mut elements: Vec<Element> = Vec::new();
    let masked = crate::sql::lexer::mask(body);
    let mut depth: i32 = 0;
    let mut start = 0;
    for (index, byte) in masked.bytes().enumerate() {
        match byte {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b',' if depth == 0 => {
                push_element(&mut elements, &body[start..index], Connector::Comma);
                start = index + 1;
            }
            _ => {}
        }
    }
    push_element(&mut elements, &body[start..], Connector::Comma);
    elements
}

fn push_element(elements: &mut Vec<Element>, piece: &str, connector: Connector) {
    let text = piece.trim();
    if text.is_empty() {
        return;
    }
    let connector = if elements.is_empty() { Connector::None } else { connector };
    elements.push(Element { text: text.to_owned(), connector });
}

fn split_conditions(body: &str) -> Vec<Element> {
    let masked = crate::sql::lexer::mask(body);
    let low = masked.to_ascii_lowercase();
    let bytes = masked.as_bytes();
    let mut pieces: Vec<Element> = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0;
    let mut index = 0;
    let mut pending = Connector::None;

    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            let mut matched = false;
            for (word, connector) in [("and", Connector::And), ("or", Connector::Or)] {
                let boundary = (index == 0 || !is_word(bytes[index - 1])) && (index + word.len() >= bytes.len() || !is_word(bytes[index + word.len()]));
                if boundary && low.get(index..).is_some_and(|rest| rest.starts_with(word)) {
                    push_element(&mut pieces, &body[start..index], pending);
                    pending = connector;
                    index += word.len();
                    start = index;
                    matched = true;
                    break;
                }
            }
            if matched {
                continue;
            }
        }
        index += 1;
    }
    push_element(&mut pieces, &body[start..], pending);
    merge_between(pieces)
}

/// 条件列表的区间：深度 0 的 and/or 切分、合并 `between … and`、去掉首锚点。
pub fn condition_spans(body: &str) -> Vec<oh_my_lint_lib_core::span::Span> {
    let masked = crate::sql::lexer::mask(body);
    let low = masked.to_ascii_lowercase();
    let bytes = masked.as_bytes();
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            let mut matched = false;
            for (word, len) in [("and", 3usize), ("or", 2usize)] {
                let boundary = (index == 0 || !is_word(bytes[index - 1])) && (index + len >= bytes.len() || !is_word(bytes[index + len]));
                if boundary && low.get(index..).is_some_and(|rest| rest.starts_with(word)) {
                    pieces.push((start, index));
                    index += len;
                    start = index;
                    matched = true;
                    break;
                }
            }
            if matched {
                continue;
            }
        }
        index += 1;
    }
    pieces.push((start, body.len()));
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (piece_start, piece_end) in pieces {
        if low[piece_start..piece_end].trim().is_empty() {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            let last_text = &body[last.0..last.1];
            if count_top_level_word(last_text, "between") > count_top_level_word(last_text, "and") {
                last.1 = piece_end;
                continue;
            }
        }
        merged.push((piece_start, piece_end));
    }
    if merged.first().is_some_and(|first| matches!(low[first.0..first.1].trim(), "1 = 1" | "1 = 0")) {
        merged.remove(0);
    }
    merged
        .into_iter()
        .filter_map(|(start, end)| {
            let piece = &body[start..end];
            let leading = piece.len() - piece.trim_start().len();
            let trailing = piece.trim_end().len();
            if trailing <= leading {
                return None;
            }
            Some(oh_my_lint_lib_core::span::Span::new(start + leading, start + trailing))
        })
        .collect()
}

fn merge_between(pieces: Vec<Element>) -> Vec<Element> {
    let mut merged: Vec<Element> = Vec::new();
    for element in pieces {
        if let Some(last) = merged.last_mut()
            && count_top_level_word(&last.text, "between") > count_top_level_word(&last.text, "and")
        {
            last.text = format!("{} and {}", last.text, element.text);
            continue;
        }
        merged.push(element);
    }
    merged
}

fn starts_with_statement(text: &str) -> bool {
    let trimmed = text.trim_start().to_ascii_lowercase();
    starts_with_word(&trimmed, "select") || starts_with_word(&trimmed, "with")
}

/// `with` 只包含 CTE 定义、尚未出现主查询时，后续空行和 `select` 仍属于同一条语句。
fn with_prefix_without_main_query(masked: &str) -> bool {
    let tokens: Vec<_> = crate::sql::lexer::tokens(masked.trim_start())
        .into_iter()
        .filter(|token| token.kind != crate::sql::lexer::Kind::Whitespace)
        .collect();
    if !tokens
        .first()
        .is_some_and(|token| token.kind == crate::sql::lexer::Kind::Word && token.text.eq_ignore_ascii_case("with"))
    {
        return false;
    }
    let mut index = 1;
    if tokens
        .get(index)
        .is_some_and(|token| token.kind == crate::sql::lexer::Kind::Word && token.text.eq_ignore_ascii_case("recursive"))
    {
        index += 1;
    }
    let mut depth = 0i32;
    let mut after_as = false;
    let mut body_open = false;
    let mut body_closed = false;
    while let Some(token) = tokens.get(index) {
        if token.kind == crate::sql::lexer::Kind::Punct {
            match token.text {
                "(" => {
                    if depth == 0 && after_as {
                        body_open = true;
                        after_as = false;
                    }
                    depth += 1;
                }
                ")" => {
                    depth -= 1;
                    if depth == 0 && body_open {
                        body_open = false;
                        body_closed = true;
                    }
                }
                "," if depth == 0 && body_closed => {
                    body_closed = false;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        if token.kind == crate::sql::lexer::Kind::Word && depth == 0 {
            let lower = token.text.to_ascii_lowercase();
            if body_closed && matches!(lower.as_str(), "select" | "insert" | "update" | "delete" | "replace" | "merge" | "table" | "values") {
                return false;
            }
            if !body_open && !body_closed && lower == "as" {
                after_as = true;
            }
        }
        index += 1;
    }
    true
}

/// 统计深度 0 的完整词，忽略字符串、注释与引号标识符。
fn count_top_level_word(text: &str, word: &str) -> usize {
    let masked = crate::sql::lexer::mask(text);
    let bytes = masked.as_bytes();
    let lower = masked.to_ascii_lowercase();
    let mut depth = 0usize;
    let mut count = 0usize;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' => {
                depth += 1;
                index += 1;
                continue;
            }
            b')' | b']' => {
                depth = depth.saturating_sub(1);
                index += 1;
                continue;
            }
            _ => {}
        }
        if depth == 0 && (index == 0 || !is_word(bytes[index - 1])) && (index + word.len() >= bytes.len() || !is_word(bytes[index + word.len()])) && lower.get(index..index + word.len()) == Some(word)
        {
            count += 1;
            index += word.len();
            continue;
        }
        index += 1;
    }
    count
}

/// join 修饰词；用于把 `left outer join` 整体移到新行。
pub fn is_join_modifier(word: &str) -> bool {
    matches!(word.to_ascii_lowercase().as_str(), "left" | "right" | "full" | "inner" | "cross" | "natural" | "outer")
}

/// 关键字前最近的未加引号的单词；没有单词时返回空切片。
fn previous_word(bytes: &[u8], index: usize) -> &[u8] {
    let mut end = index;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && is_identifier_byte(bytes[start - 1]) {
        start -= 1;
    }
    &bytes[start..end]
}

fn is_identifier_byte(byte: u8) -> bool {
    // PostgreSQL treats high bytes and '$' as identifier continuations.
    is_word(byte) || !byte.is_ascii() || byte == b'$'
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    #[test]
    fn splits_clause_bodies() {
        let clauses = crate::sql::splitter::clause_spans("select a from t where x = 1");
        assert_eq!(clauses.len(), 3);
        assert_eq!(clauses[0].kind, "select");
        assert_eq!(&"select a from t where x = 1"[clauses[0].body_start..clauses[0].body_end], " a ");
    }

    #[test]
    fn splits_do_block_and_following_statements() {
        let sql = "DO $$\nBEGIN\n    ALTER TABLE t ADD c int;\nEND $$;\nCREATE TABLE u (id int);";
        let spans = crate::sql::splitter::statements(sql);
        assert_eq!(spans.len(), 2);
        assert!(sql[spans[0].start..spans[0].end].starts_with("DO $$"));
        assert_eq!(&sql[spans[1].start..spans[1].end], "CREATE TABLE u (id int)");
        let formatted = crate::sql::format(sql).expect("format do block");
        assert!(formatted.contains("END $$;"), "{formatted}");
        assert!(formatted.contains("create table u (id int);"), "{formatted}");
    }

    #[test]
    fn statements_skip_leading_comments() {
        let text = "-- head\ninsert into t (a) values (1);";
        let spans = crate::sql::splitter::statements(text);
        assert_eq!(&text[spans[0].start..spans[0].end], "insert into t (a) values (1)");
    }

    #[test]
    fn ignores_clause_keywords_as_identifier_prefix() {
        let clauses = crate::sql::splitter::clause_spans("alter table selected_table drop column if exists datasource_id");
        assert!(clauses.is_empty(), "{clauses:?}");

        let clauses = crate::sql::splitter::clause_spans("select a from selected_table");
        assert_eq!(clauses.len(), 2);
        assert_eq!(clauses[0].kind, "select");
        assert_eq!(clauses[1].kind, "from");
    }

    #[test]
    fn ignores_keywords_inside_parentheses() {
        let clauses = crate::sql::splitter::clause_spans("select a from (select b from t) x");
        assert_eq!(clauses.len(), 2);
        assert_eq!(clauses.iter().filter(|clause| clause.kind == "select").count(), 1);
    }

    #[test]
    fn keeps_distinct_from_inside_where() {
        let sql = "select a from t where b is distinct from 'x' and c is not distinct from 'y'";
        let clauses = crate::sql::splitter::clause_spans(sql);
        assert_eq!(clauses.len(), 3);
        assert_eq!(clauses[2].kind, "where");
        assert_eq!(&sql[clauses[2].body_start..clauses[2].body_end], " b is distinct from 'x' and c is not distinct from 'y'");
    }

    #[test]
    fn checks_and_formats_bare_unicode_identifier() {
        let sql = "select Ä from t;";
        assert!(!crate::sql::check(sql).is_empty());

        let formatted = crate::sql::format(sql).expect("format Unicode identifier");
        assert_eq!(formatted, "select ä from t;");
        assert!(crate::sql::check(&formatted).is_empty());
        assert_eq!(crate::sql::format(&formatted).expect("reformat Unicode identifier"), formatted);
    }

    #[test]
    fn checks_and_formats_mixed_case_clauses_without_splitting_identifiers() {
        let sql = "SeLeCt äFrOm, FrOmé, x$FrOm, édIsTiNcT FrOm t WhErE é Is NoT DiStInCt FrOm 'ÄFrOm';";
        let clauses = crate::sql::splitter::clause_spans(sql);
        assert_eq!(clauses.len(), 3);
        assert_eq!(&sql[clauses[0].body_start..clauses[0].body_end], " äFrOm, FrOmé, x$FrOm, édIsTiNcT ");
        assert_eq!(clauses[1].kind, "from");
        assert_eq!(&sql[clauses[1].keyword_start..clauses[1].body_end], "FrOm t ");
        assert_eq!(clauses[2].kind, "where");
        assert_eq!(&sql[clauses[2].body_start..clauses[2].body_end], " é Is NoT DiStInCt FrOm 'ÄFrOm';");

        assert!(!crate::sql::check(sql).is_empty());
        let formatted = crate::sql::format(sql).expect("format mixed-case SQL");
        for preserved in ["äfrom", "fromé", "x$from", "édistinct", "from t", "é is not distinct from 'ÄFrOm'"] {
            assert!(formatted.contains(preserved), "missing {preserved:?} in {formatted}");
        }
        assert!(crate::sql::check(&formatted).is_empty());
        assert_eq!(crate::sql::format(&formatted).expect("reformat mixed-case SQL"), formatted);
    }

    #[test]
    fn splits_conditions_and_keeps_connectors() {
        let elements = crate::sql::splitter::split_elements("where", " 1 = 1 and a = 1 or b = 2 ");
        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0].text, "a = 1");
        assert_eq!(elements[1].connector, crate::sql::splitter::Connector::Or);
    }

    #[test]
    fn merges_between_and() {
        let elements = crate::sql::splitter::split_elements("where", "x between 1 and 3 and y = 1");
        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0].text, "x between 1 and 3");
    }

    #[test]
    fn keeps_array_commas_inside_a_single_element() {
        let body = " array[['meeting', 'lunch'], ['training', 'presentation']] ";
        let elements = crate::sql::splitter::split_elements("select", body);
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].text, "array[['meeting', 'lunch'], ['training', 'presentation']]");

        let set = crate::sql::splitter::split_elements("set", " a = array[1, 2], b = 3 ");
        assert_eq!(set.len(), 2);
        assert_eq!(set[0].text, "a = array[1, 2]");
        assert_eq!(set[1].text, "b = 3");
    }

    #[test]
    fn keeps_array_connectors_inside_condition_elements() {
        let body = " array[a and b, c or d] = flag and x = 1 ";
        let elements = crate::sql::splitter::split_elements("where", body);
        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0].text, "array[a and b, c or d] = flag");
        assert_eq!(elements[1].text, "x = 1");
        assert_eq!(elements[1].connector, crate::sql::splitter::Connector::And);

        let spans = crate::sql::splitter::condition_spans(body);
        assert_eq!(spans.len(), 2);
        assert_eq!(&body[spans[0].start..spans[0].end], "array[a and b, c or d] = flag");
        assert_eq!(&body[spans[1].start..spans[1].end], "x = 1");
    }

    #[test]
    fn merges_between_with_array_connector() {
        let body = "x between array[a and b] and array[c]";
        let elements = crate::sql::splitter::split_elements("where", body);
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].text, body);
    }

    #[test]
    fn merges_between_with_nested_and() {
        let body = "d_month_seq between (select x from t where a = 1 and b = 2) and (select y from u)";
        let elements = crate::sql::splitter::split_elements("where", body);
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].text, body);
        let spans = crate::sql::splitter::condition_spans(body);
        assert_eq!(spans.len(), 1);
        assert_eq!(&body[spans[0].start..spans[0].end], body);
    }

    #[test]
    fn layout_group_covers_wrapped_single_subquery_condition() {
        let body = "(x between (select 1 from u where p = 1 and q = 2) and (select 2 from u))";
        let groups = crate::sql::splitter::condition_group_spans(body);
        assert_eq!(groups.len(), 1);
        assert_eq!(&body[groups[0].start..groups[0].end], "x between (select 1 from u where p = 1 and q = 2) and (select 2 from u)");
        assert!(crate::sql::splitter::boolean_group_spans(body).is_empty(), "token layer must not recurse into this group");
    }

    #[test]
    fn detects_top_level_newlines() {
        assert!(crate::sql::splitter::has_top_level_newline(" a,\n b "));
        assert!(!crate::sql::splitter::has_top_level_newline(" (a,\n b) "));
        assert!(!crate::sql::splitter::has_top_level_newline(" array[['a',\n 'b']] "));
    }

    #[test]
    fn finds_nested_statements() {
        let blocks = crate::sql::splitter::all_statements("select a from (select b from t) x");
        assert_eq!(blocks.len(), 2);
        assert_eq!(&"select a from (select b from t) x"[blocks[1].start..blocks[1].end], "select b from t");
    }

    #[test]
    fn statement_break_is_anchored() {
        let sql = "select a\nfrom t\n\nselect b\nfrom u";
        let spans = crate::sql::splitter::statements(sql);
        assert_eq!(spans.len(), 2);
        assert_eq!(&sql[spans[0].start..spans[0].end], "select a\nfrom t");
        assert_eq!(&sql[spans[1].start..spans[1].end], "select b\nfrom u");
    }

    #[test]
    fn keeps_blank_line_between_cte_prefix_and_main_query() {
        let sql = "with\na as (select 1),\nb as (select 2)\n\nselect *\nfrom a;";
        let spans = crate::sql::splitter::statements(sql);
        assert_eq!(spans.len(), 1);
        assert_eq!(&sql[spans[0].start..spans[0].end], "with\na as (select 1),\nb as (select 2)\n\nselect *\nfrom a");
        let sql = "with a as (select 1) select * from a\n\nselect 2";
        assert_eq!(crate::sql::splitter::statements(sql).len(), 2);
        let sql = "with replace as (select 1)\n\nselect * from replace;";
        let spans = crate::sql::splitter::statements(sql);
        assert_eq!(spans.len(), 1);
        assert_eq!(&sql[spans[0].start..spans[0].end], "with replace as (select 1)\n\nselect * from replace");
    }

    #[test]
    fn splits_statements_on_semicolon() {
        let spans = crate::sql::splitter::statements("select 1; select 2");
        assert_eq!(spans.len(), 2);
    }

    #[test]
    fn skips_inline_psql_meta_and_leading_meta_line() {
        let text = "select 1; \\gexec\n\n-- use database\n\\c db;\ncreate table t (a int);";
        let spans = crate::sql::splitter::statements(text);
        let statements: Vec<&str> = spans.iter().map(|span| &text[span.start..span.end]).collect();
        assert_eq!(statements, ["select 1", "create table t (a int)"]);
    }

    #[test]
    fn formats_sql_before_psql_send_meta_without_adding_semicolon() {
        let sql = "SELECT A FROM T \\gset\nSELECT B FROM U \\crosstabview\n";
        let spans = crate::sql::splitter::statements(sql);
        let statements: Vec<&str> = spans.iter().map(|span| &sql[span.start..span.end]).collect();
        assert_eq!(statements, ["SELECT A FROM T", "SELECT B FROM U"]);

        let formatted = crate::sql::format(sql).expect("format psql send meta");
        assert!(formatted.contains("select"), "{formatted}");
        assert!(formatted.contains("\\gset\n"), "{formatted}");
        assert!(formatted.contains("\\crosstabview\n"), "{formatted}");
        assert!(!formatted.contains("SELECT"), "{formatted}");
        assert!(!formatted.contains(';'), "{formatted}");
    }

    #[test]
    fn formats_sql_after_multiline_copy_meta() {
        let meta = "\\copy (\n    SELECT A FROM T\n) TO STDOUT WITH CSV HEADER";
        let sql = format!("{meta}\nSELECT B FROM U;");
        let formatted = crate::sql::format(&sql).expect("format multiline psql copy");
        assert!(formatted.starts_with(meta), "{formatted}");
        assert!(formatted.ends_with("select b from u;"), "{formatted}");
        assert_eq!(crate::sql::format(&formatted).expect("reformat multiline psql copy"), formatted);
    }

    #[test]
    fn meta_documents_do_not_report_final_semicolon() {
        let sql = "select 1 \\gset\n";
        let findings = crate::sql::check(sql);
        assert!(findings.iter().all(|finding| finding.code.as_deref() != Some("terminate-final-statement")), "{findings:?}");
    }

    #[test]
    fn pure_sql_copy_data_is_preserved() {
        let sql = "COPY t (a) FROM stdin;\n1;2\n\\.\nselect a from t where a=1;";
        let spans = crate::sql::splitter::statements(sql);
        assert_eq!(spans.len(), 1);
        assert_eq!(&sql[spans[0].start..spans[0].end], "select a from t where a=1");
        let formatted = crate::sql::format(sql).expect("format pure SQL copy");
        assert!(formatted.contains("COPY t (a) FROM stdin;\n1;2\n\\.\n"), "{formatted}");
        assert!(formatted.ends_with("select a from t where a = 1;"), "{formatted}");
    }

    #[test]
    fn skips_pg_dump_meta_and_copy_data() {
        let sql = "\\restrict token\nSET X = 1;\nCOPY t (a) FROM stdin;\n1;2\n3\n\\.\nCREATE INDEX IDX ON T (A);\n\\unrestrict token\n";
        let spans = crate::sql::splitter::statements(sql);
        assert_eq!(spans.len(), 2);
        assert_eq!(&sql[spans[0].start..spans[0].end], "SET X = 1");
        assert_eq!(&sql[spans[1].start..spans[1].end], "CREATE INDEX IDX ON T (A)");

        let formatted = crate::sql::format(sql).expect("format pg_dump");
        assert!(formatted.contains("set x = 1;"));
        assert!(formatted.contains("COPY t (a) FROM stdin;"));
        assert!(formatted.contains("1;2\n3\n\\.\n"));
        assert!(formatted.contains("create index idx on t (a);"));
        assert!(formatted.starts_with("\\restrict token\n"));
        assert!(formatted.ends_with("\\unrestrict token\n"));
    }
}
