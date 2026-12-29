//! psql 客户端脚本的词法分段。
//!
//! 这一层只识别 psql 客户端语法边界：不解析或求值变量, 也不判断 `\if` 分支。
//! [`parse`] 把源码切分为连续的 [`Item`]：SQL 文本、元命令与 COPY 数据,
//! 每一项的 [`Span`] 按字节偏移覆盖整个输入且互不重叠。
//!
//! [`mask`] 在不改变字节数与换行位置的前提下, 把元命令、COPY 数据以及
//! `COPY ... FROM STDIN` 语句头遮蔽为空格, 供 SQL 格式化与检查跳过这些区域。

use std::borrow::Cow;

use oh_my_lint_lib_core::span::Span;

/// 元命令对查询缓冲区的影响。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MetaBehavior {
    /// 不提交也不清空查询缓冲区。
    Other,
    /// 发送查询缓冲区, 如 `\g`、`\gset`。
    Send,
    /// 清空查询缓冲区, 如 `\r`、`\reset`。
    Reset,
    /// 结束查询缓冲区但不发送, 如 pipeline 命令与 `\close_prepared`。
    Discard,
}

/// 一条 psql 元命令。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MetaCommand<'a> {
    /// 从反斜杠起, 到命令参数末尾的字节区间; 不含行尾换行。
    ///
    /// 多行 `\copy (` 兼容块可以跨行, 内部换行保留在区间内。
    pub span: Span,
    /// 不带前导反斜杠的命令名; `\\` 分隔符的名字是单个反斜杠字符。
    pub name: &'a str,
    /// 命令对查询缓冲区的影响。
    pub behavior: MetaBehavior,
}

/// psql 文档的一个条目。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Item<'a> {
    /// SQL 文本, 包括条目之间的空白与换行。
    Sql(Span),
    /// psql 元命令。
    Meta(MetaCommand<'a>),
    /// 直到 `\.` 行的 COPY 数据块, 包含终止行及其换行。
    CopyData(Span),
}

/// 一份 psql 源码的连续分段。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Document<'a> {
    /// 按偏移顺序排列、无重叠且无缺口的条目。
    pub items: Vec<Item<'a>>,
}

/// 按 psql 客户端的词法规则分段源码。
///
/// 只有 SQL 字符串、引号标识符、注释、dollar quote 之外的反斜杠才开始元命令;
/// 普通元命令结束于行尾或下一个未引用的反斜杠。`\copy ... from stdin` 与
/// SQL `COPY ... FROM STDIN` 之后直到 `\.` 行的数据是 [`Item::CopyData`]。
/// 未闭合的 SQL 字符串、注释、dollar quote 或元命令参数会延伸至输入末尾,
/// 不会报错或进入死循环。
pub fn parse(source: &str) -> Document<'_> {
    Scanned::new(source).parse().document
}

/// 遮蔽 psql 元命令、COPY 数据与 `COPY ... FROM STDIN` 语句头。
///
/// 输出与输入等字节长; 被遮蔽区域中的非 `\n` 字节替换为空格并保留 `\n`,
/// 因此行号与其余字节偏移保持不变。无需遮蔽时返回 [`Cow::Borrowed`]。
pub fn mask(source: &str) -> Cow<'_, str> {
    let parsed = Scanned::new(source).parse();
    let mut spans = Vec::new();
    for item in &parsed.document.items {
        match item {
            Item::Meta(meta) => spans.push(meta.span),
            Item::CopyData(span) => spans.push(*span),
            Item::Sql(_) => {}
        }
    }
    spans.extend(parsed.copy_headers);
    if spans.is_empty() {
        return Cow::Borrowed(source);
    }
    let len = source.len();
    let mut covered = vec![false; len];
    for span in spans {
        let start = span.start.min(len);
        let end = span.end.min(len);
        for slot in &mut covered[start..end] {
            *slot = true;
        }
    }
    let mut output = String::with_capacity(len);
    for (offset, ch) in source.char_indices() {
        let end = offset + ch.len_utf8();
        let masked = covered[offset..end].iter().any(|&covered| covered);
        if !masked || ch == '\n' {
            output.push(ch);
        } else {
            output.extend(std::iter::repeat_n(' ', ch.len_utf8()));
        }
    }
    Cow::Owned(output)
}

/// 文档中是否含有 psql 元命令。
pub fn has_meta(source: &str) -> bool {
    Scanned::new(source).parse().document.items.iter().any(|item| matches!(item, Item::Meta(_)))
}

struct Scanned<'a> {
    source: &'a str,
    bytes: &'a [u8],
}

struct Parsed<'a> {
    document: Document<'a>,
    /// `COPY ... FROM STDIN` 语句头区间, 供 [`mask`] 连同数据一起遮蔽。
    copy_headers: Vec<Span>,
}

impl<'a> Scanned<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, bytes: source.as_bytes() }
    }

    fn parse(&self) -> Parsed<'a> {
        let source = self.source;
        let bytes = self.bytes;
        let len = bytes.len();
        let mut items = Vec::new();
        let mut copy_headers = Vec::new();
        let mut sql_start = 0;
        let mut i = 0;
        let mut state = SqlState::new();

        while i < len {
            let b = bytes[i];
            if b == b'\\' {
                if sql_start < i {
                    items.push(Item::Sql(Span::new(sql_start, i)));
                }
                state = SqlState::new();
                if bytes.get(i + 1) == Some(&b'\\') {
                    let end = i + 2;
                    items.push(Item::Meta(MetaCommand { span: Span::new(i, end), name: &source[i + 1..end], behavior: MetaBehavior::Other }));
                    i = end;
                    sql_start = i;
                    continue;
                }
                let meta = parse_meta(source, i);
                let meta_end = meta.span.end;
                let from_stdin = meta.name == "copy" && meta_copies_from_stdin(&source[i..meta_end]);
                items.push(Item::Meta(meta));
                i = meta_end;
                sql_start = meta_end;
                if from_stdin && let Some(data_start) = line_after(bytes, meta_end) {
                    if sql_start < data_start {
                        items.push(Item::Sql(Span::new(sql_start, data_start)));
                    }
                    sql_start = data_start;
                    i = data_start;
                    if data_start < len {
                        let data_end = scan_copy_data(bytes, data_start);
                        if data_start < data_end {
                            items.push(Item::CopyData(Span::new(data_start, data_end)));
                            i = data_end;
                            sql_start = data_end;
                        }
                    }
                }
                continue;
            }

            match b {
                b'\'' => {
                    i = skip_sql_single_quote(bytes, i, is_e_string_prefix(bytes, i));
                    state.on_atom();
                }
                b'"' => {
                    i = skip_sql_double_quote(bytes, i);
                    state.on_atom();
                }
                b'-' if bytes.get(i + 1) == Some(&b'-') => {
                    i = skip_line_comment(bytes, i);
                }
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i = skip_block_comment(bytes, i);
                }
                b'$' => {
                    if let Some(delimiter) = dollar_quote_delimiter(bytes, i) {
                        i = skip_dollar_quote(bytes, i, delimiter);
                        state.on_atom();
                    } else {
                        state.on_other();
                        i += 1;
                    }
                }
                b':' => {
                    if matches!(bytes.get(i + 1), Some(b':' | b'=')) {
                        state.on_other();
                        i += 2;
                    } else if bytes.get(i + 1).is_some_and(|&next| is_variable_byte(next)) {
                        let mut j = i + 2;
                        while j < len && is_variable_byte(bytes[j]) {
                            j += 1;
                        }
                        state.on_atom();
                        i = j;
                    } else {
                        state.on_other();
                        i += 1;
                    }
                }
                b'(' => {
                    state.on_left_paren();
                    i += 1;
                }
                b')' => {
                    state.on_right_paren();
                    i += 1;
                }
                b';' => {
                    if state.in_parens() {
                        state.on_other();
                        i += 1;
                        continue;
                    }
                    let header_start = state.finish_semicolon();
                    i += 1;
                    if let Some(header_start) = header_start {
                        copy_headers.push(Span::new(header_start, i));
                        if let Some(data_start) = line_after(bytes, i) {
                            if sql_start < data_start {
                                items.push(Item::Sql(Span::new(sql_start, data_start)));
                            }
                            sql_start = data_start;
                            i = data_start;
                            state = SqlState::new();
                            if data_start < len {
                                let data_end = scan_copy_data(bytes, data_start);
                                if data_start < data_end {
                                    items.push(Item::CopyData(Span::new(data_start, data_end)));
                                    i = data_end;
                                    sql_start = data_end;
                                }
                            }
                            continue;
                        }
                    }
                }
                _ if is_sql_whitespace(b) => {
                    i += 1;
                }
                _ if is_word_byte(b) => {
                    let start = i;
                    i += 1;
                    while i < len && is_word_byte(bytes[i]) {
                        i += 1;
                    }
                    state.on_word(&source[start..i], start);
                }
                _ => {
                    state.on_other();
                    i += 1;
                }
            }
        }

        if sql_start < len {
            items.push(Item::Sql(Span::new(sql_start, len)));
        }
        Parsed { document: Document { items }, copy_headers }
    }
}

struct CopyState {
    header_start: usize,
    depth: usize,
    from_stdin: bool,
    after_from: bool,
}

struct SqlState {
    statement_start: bool,
    copy: Option<CopyState>,
}

impl SqlState {
    fn new() -> Self {
        Self { statement_start: true, copy: None }
    }

    fn on_word(&mut self, word: &str, start: usize) {
        let was_start = self.statement_start;
        self.statement_start = false;
        if let Some(copy) = self.copy.as_mut() {
            if copy.after_from {
                copy.after_from = false;
                if copy.depth == 0 && word.eq_ignore_ascii_case("STDIN") {
                    copy.from_stdin = true;
                }
            }
            if copy.depth == 0 && word.eq_ignore_ascii_case("FROM") {
                copy.after_from = true;
            }
        } else if was_start && word.eq_ignore_ascii_case("COPY") {
            self.copy = Some(CopyState { header_start: start, depth: 0, from_stdin: false, after_from: false });
        }
    }

    fn on_atom(&mut self) {
        self.statement_start = false;
        if let Some(copy) = self.copy.as_mut() {
            copy.after_from = false;
        }
    }

    fn on_left_paren(&mut self) {
        self.statement_start = false;
        if let Some(copy) = self.copy.as_mut() {
            copy.depth += 1;
            copy.after_from = false;
        }
    }

    fn on_right_paren(&mut self) {
        self.statement_start = false;
        if let Some(copy) = self.copy.as_mut() {
            copy.depth = copy.depth.saturating_sub(1);
            copy.after_from = false;
        }
    }

    fn on_other(&mut self) {
        self.statement_start = false;
        if let Some(copy) = self.copy.as_mut() {
            copy.after_from = false;
        }
    }

    fn in_parens(&self) -> bool {
        self.copy.as_ref().is_some_and(|copy| copy.depth > 0)
    }

    fn finish_semicolon(&mut self) -> Option<usize> {
        let header_start = self.copy.as_ref().filter(|copy| copy.depth == 0 && copy.from_stdin).map(|copy| copy.header_start);
        self.statement_start = true;
        self.copy = None;
        header_start
    }
}

fn parse_meta<'a>(source: &'a str, start: usize) -> MetaCommand<'a> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let name_start = start + 1;
    let mut name_end = name_start;
    while name_end < len {
        let b = bytes[name_end];
        if b == b'\\' || b == b'\n' || b == b'\r' || is_meta_space(b) {
            break;
        }
        name_end += 1;
    }
    let name = &source[name_start..name_end];
    let end = match name {
        "copy" => scan_copy_meta_end(bytes, name_end),
        "!" | "ef" | "ev" | "h" | "help" | "sf" | "sv" => scan_to_line_end(bytes, name_end),
        _ => scan_normal_meta_end(bytes, name_end),
    };
    MetaCommand { span: Span::new(start, end), name, behavior: behavior_for(name) }
}

fn behavior_for(name: &str) -> MetaBehavior {
    match name {
        "g" | "gx" | "gset" | "gexec" | "gdesc" | "crosstabview" | "watch" | "parse" | "sendpipeline" => MetaBehavior::Send,
        "r" | "reset" => MetaBehavior::Reset,
        "close_prepared" | "startpipeline" | "endpipeline" | "syncpipeline" | "flushrequest" | "flush" | "getresults" => MetaBehavior::Discard,
        _ => MetaBehavior::Other,
    }
}

/// 普通元命令读取到行尾或下一个未引用的反斜杠; 引号与反引号内的反斜杠不结束命令。
fn scan_normal_meta_end(bytes: &[u8], pos: usize) -> usize {
    let len = bytes.len();
    let mut j = pos;
    while j < len {
        match bytes[j] {
            b'\n' | b'\r' | b'\\' => return j,
            b'\'' => j = skip_meta_single_quote(bytes, j),
            b'"' => j = skip_meta_delimited(bytes, j, b'"'),
            b'`' => j = skip_meta_delimited(bytes, j, b'`'),
            _ => j += 1,
        }
    }
    len
}

/// psql 单引号参数: `''` 与反斜杠转义都保持在参数内。
fn skip_meta_single_quote(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start + 1;
    while j < len {
        let b = bytes[j];
        if b == b'\n' || b == b'\r' {
            return j;
        }
        if b == b'\'' {
            if bytes.get(j + 1) == Some(&b'\'') {
                j += 2;
                continue;
            }
            return j + 1;
        }
        if b == b'\\' {
            if j + 1 >= len {
                return len;
            }
            let next = bytes[j + 1];
            if next == b'\n' || next == b'\r' {
                return j + 1;
            }
            j += 2;
            continue;
        }
        j += 1;
    }
    len
}

/// psql 双引号与反引号参数原样读到匹配的引号; 其中的反斜杠不转义也不开启新命令。
fn skip_meta_delimited(bytes: &[u8], start: usize, quote: u8) -> usize {
    let len = bytes.len();
    let mut j = start + 1;
    while j < len {
        let b = bytes[j];
        if b == b'\n' || b == b'\r' {
            return j;
        }
        if b == quote {
            return j + 1;
        }
        j += 1;
    }
    len
}

fn scan_to_line_end(bytes: &[u8], pos: usize) -> usize {
    let mut j = pos;
    while j < bytes.len() && bytes[j] != b'\n' && bytes[j] != b'\r' {
        j += 1;
    }
    j
}

/// `\copy` 通常占整行, 但兼容 `\copy (` 括号未闭合时跨行直到匹配 `)` 所在行尾。
fn scan_copy_meta_end(bytes: &[u8], pos: usize) -> usize {
    let len = bytes.len();
    let mut j = pos;
    let mut depth = 0usize;
    let mut quote: Option<MetaQuote> = None;
    while j < len {
        let b = bytes[j];
        match quote {
            Some(MetaQuote::Single) => {
                if b == b'\\' {
                    if j + 1 < len && bytes[j + 1] != b'\n' && bytes[j + 1] != b'\r' {
                        j += 2;
                    } else {
                        j += 1;
                    }
                } else if b == b'\'' {
                    if bytes.get(j + 1) == Some(&b'\'') {
                        j += 2;
                    } else {
                        quote = None;
                        j += 1;
                    }
                } else if b == b'\n' || b == b'\r' {
                    if depth == 0 {
                        return j;
                    }
                    j += 1;
                } else {
                    j += 1;
                }
            }
            Some(current @ (MetaQuote::Double | MetaQuote::Backtick)) => {
                let closing = if current == MetaQuote::Double { b'"' } else { b'`' };
                if b == closing {
                    quote = None;
                    j += 1;
                } else if b == b'\n' || b == b'\r' {
                    if depth == 0 {
                        return j;
                    }
                    j += 1;
                } else {
                    j += 1;
                }
            }
            None => match b {
                b'\'' => {
                    quote = Some(MetaQuote::Single);
                    j += 1;
                }
                b'"' => {
                    quote = Some(MetaQuote::Double);
                    j += 1;
                }
                b'`' => {
                    quote = Some(MetaQuote::Backtick);
                    j += 1;
                }
                b'(' => {
                    depth += 1;
                    j += 1;
                }
                b')' => {
                    depth = depth.saturating_sub(1);
                    j += 1;
                }
                b'\n' | b'\r' => {
                    if depth == 0 {
                        return j;
                    }
                    j += 1;
                }
                _ => j += 1,
            },
        }
    }
    len
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum MetaQuote {
    Single,
    Double,
    Backtick,
}

/// `\copy` 是否从标准输入读取数据; 忽略引号内文本与括号内子查询, 不求值变量。
fn meta_copies_from_stdin(text: &str) -> bool {
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len < 5 {
        return false;
    }
    let mut j = 5;
    let mut depth = 0usize;
    let mut after_from = false;
    while j < len {
        let b = bytes[j];
        if b == b'\'' {
            j = skip_meta_single_quote(bytes, j);
            if depth == 0 {
                after_from = false;
            }
            continue;
        }
        if b == b'"' || b == b'`' {
            j = skip_meta_delimited(bytes, j, b);
            if depth == 0 {
                after_from = false;
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
            if depth == 1 {
                after_from = false;
            }
            j += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                after_from = false;
            }
            j += 1;
            continue;
        }
        if b == b':' {
            if depth == 0 {
                after_from = false;
            }
            j += 1;
            while j < len && is_variable_byte(bytes[j]) {
                j += 1;
            }
            continue;
        }
        if is_word_byte(b) {
            let start = j;
            j += 1;
            while j < len && is_word_byte(bytes[j]) {
                j += 1;
            }
            if depth == 0 {
                let word = &text[start..j];
                if after_from {
                    after_from = false;
                    if word.eq_ignore_ascii_case("STDIN") {
                        return true;
                    }
                } else if word.eq_ignore_ascii_case("FROM") {
                    after_from = true;
                }
            }
            continue;
        }
        if is_sql_whitespace(b) {
            j += 1;
            continue;
        }
        if depth == 0 {
            after_from = false;
        }
        j += 1;
    }
    false
}

fn skip_sql_single_quote(bytes: &[u8], start: usize, escape: bool) -> usize {
    let len = bytes.len();
    let mut j = start + 1;
    while j < len {
        let b = bytes[j];
        if escape && b == b'\\' {
            if j + 1 < len {
                j += 2;
            } else {
                return len;
            }
        } else if b == b'\'' {
            if bytes.get(j + 1) == Some(&b'\'') {
                j += 2;
            } else {
                return j + 1;
            }
        } else {
            j += 1;
        }
    }
    len
}

fn skip_sql_double_quote(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start + 1;
    while j < len {
        if bytes[j] == b'"' {
            if bytes.get(j + 1) == Some(&b'"') {
                j += 2;
            } else {
                return j + 1;
            }
        } else {
            j += 1;
        }
    }
    len
}

fn is_e_string_prefix(bytes: &[u8], quote: usize) -> bool {
    let Some(&previous) = quote.checked_sub(1).and_then(|index| bytes.get(index)) else {
        return false;
    };
    if previous != b'e' && previous != b'E' {
        return false;
    }
    quote < 2 || !is_word_byte(bytes[quote - 2])
}

fn skip_line_comment(bytes: &[u8], start: usize) -> usize {
    let mut j = start + 2;
    while j < bytes.len() {
        if bytes[j] == b'\n' || bytes[j] == b'\r' {
            return j;
        }
        j += 1;
    }
    bytes.len()
}

fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start + 2;
    let mut depth = 1usize;
    while j < len {
        if j + 1 < len && bytes[j] == b'/' && bytes[j + 1] == b'*' {
            depth += 1;
            j += 2;
        } else if j + 1 < len && bytes[j] == b'*' && bytes[j + 1] == b'/' {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return j;
            }
        } else {
            j += 1;
        }
    }
    len
}

fn dollar_quote_delimiter(bytes: &[u8], start: usize) -> Option<&[u8]> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let len = bytes.len();
    let mut j = start + 1;
    if j < len && bytes[j] == b'$' {
        return Some(&bytes[start..j + 1]);
    }
    if j >= len || !is_dollar_tag_start(bytes[j]) {
        return None;
    }
    j += 1;
    while j < len {
        let b = bytes[j];
        if b == b'$' {
            return Some(&bytes[start..j + 1]);
        }
        if is_dollar_tag_cont(b) {
            j += 1;
        } else {
            return None;
        }
    }
    None
}

fn is_dollar_tag_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_dollar_tag_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn skip_dollar_quote(bytes: &[u8], start: usize, delimiter: &[u8]) -> usize {
    let len = bytes.len();
    let mut j = start + delimiter.len();
    while j + delimiter.len() <= len {
        if &bytes[j..j + delimiter.len()] == delimiter {
            return j + delimiter.len();
        }
        j += 1;
    }
    len
}

/// COPY 数据从给定行首开始, 包含 `\.` 终止行及其换行; 缺少终止行时直到输入末尾。
fn scan_copy_data(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut pos = start;
    while pos < len {
        let (line_end, next) = match bytes[pos..].iter().position(|&b| b == b'\n') {
            Some(offset) => {
                let newline = pos + offset;
                let line_end = if newline > pos && bytes[newline - 1] == b'\r' { newline - 1 } else { newline };
                (line_end, newline + 1)
            }
            None => (len, len),
        };
        if &bytes[pos..line_end] == b"\\." {
            return next;
        }
        if next == len {
            return len;
        }
        pos = next;
    }
    len
}

/// 若 `pos` 位于行尾(允许水平空白), 返回下一行行首; 否则返回 `None`。
fn line_after(bytes: &[u8], pos: usize) -> Option<usize> {
    let mut j = pos;
    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | 0x0c | 0x0b) {
        j += 1;
    }
    match bytes.get(j) {
        Some(b'\n') => Some(j + 1),
        Some(b'\r') if bytes.get(j + 1) == Some(&b'\n') => Some(j + 2),
        Some(b'\r') => Some(j + 1),
        _ => None,
    }
}

fn is_meta_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | 0x0c | 0x0b)
}

fn is_sql_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b)
}

fn is_variable_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn is_word_byte(b: u8) -> bool {
    is_variable_byte(b) || b == b'$'
}

#[cfg(test)]
mod tests;
