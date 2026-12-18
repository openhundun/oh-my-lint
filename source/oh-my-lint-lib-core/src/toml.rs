//! 通用 TOML 规范布局、注释保留与行定位辅助;

use std::path::Path;

use toml_edit::{Array, Decor, DocumentMut, InlineTable, Item, RawString, Table, Value};

use crate::error::{Error, Result};
use crate::span::Span;

pub fn parse_document(path: &Path, text: &str, label: &str) -> Result<DocumentMut> {
    text.parse::<DocumentMut>()
        .map_err(|error| Error::Unsupported(format!("{}: could not parse {label}: {error}", path.display())))
}

pub fn render_canonical_layout(document: &mut DocumentMut) -> String {
    canonicalize_table(document.as_table_mut());
    let rendered = document.to_string();
    let normalized = rendered.replace("\r\n", "\n").replace('\r', "\n");
    format_layout(&normalized)
}

pub fn trailing_comment_text(value: &Value) -> Option<String> {
    value
        .decor()
        .suffix()
        .and_then(RawString::as_str)
        .map(str::trim)
        .filter(|text| text.starts_with('#'))
        .map(str::to_owned)
}

pub fn append_relocated_comment(key: &mut toml_edit::KeyMut<'_>, comment: &str) {
    let mut prefix_text = key.leaf_decor().prefix().and_then(RawString::as_str).unwrap_or("").to_owned();
    if !prefix_text.is_empty() && !prefix_text.ends_with('\n') {
        prefix_text.push('\n');
    }
    prefix_text.push_str(comment);
    prefix_text.push('\n');
    key.leaf_decor_mut().set_prefix(prefix_text);
}

pub fn first_differing_line_span(original: &str, canonical: &str) -> Span {
    if original.is_empty() {
        return Span::new(0, 0);
    }
    let differing_offset = original.bytes().zip(canonical.bytes()).take_while(|(left, right)| left == right).count();
    line_span_at(original, differing_offset.min(original.len().saturating_sub(1)))
}

pub fn key_line_span(text: &str, path: &[String], key: &str) -> Span {
    find_key_line_in_section(text, path, key)
        .or_else(|| find_key_anywhere(text, key))
        .or_else(|| find_key_substring(text, key))
        .unwrap_or_else(|| Span::new(0, 0))
}

fn canonicalize_table(table: &mut Table) {
    for (_, item) in table.iter_mut() {
        match item {
            Item::Value(value) => canonicalize_value(value),
            Item::Table(sub_table) => canonicalize_table(sub_table),
            Item::ArrayOfTables(array_of_tables) => {
                for sub_table in array_of_tables.iter_mut() {
                    canonicalize_table(sub_table);
                }
            }
            Item::None => {}
        }
    }
    sort_table_entries(table);
}

fn canonicalize_value(value: &mut Value) {
    match value {
        Value::InlineTable(inline_table) => {
            for (_, child) in inline_table.iter_mut() {
                canonicalize_value(child);
            }
            if !inline_table_has_internal_comments(inline_table) {
                inline_table.fmt();
                inline_table.set_trailing_comma(false);
                inline_table.set_trailing("");
            }
        }
        Value::Array(array) => {
            for child in array.iter_mut() {
                canonicalize_value(child);
            }
            if !array_has_internal_comments(array) {
                array.fmt();
            }
        }
        Value::String(_) | Value::Integer(_) | Value::Float(_) | Value::Boolean(_) | Value::Datetime(_) => {}
    }
}

fn sort_table_entries(table: &mut Table) {
    let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    let mut entries = Vec::with_capacity(keys.len());
    for key in &keys {
        if let Some((parsed_key, item)) = table.remove_entry(key) {
            let value_like = item.is_value() || item.as_table().is_some_and(Table::is_dotted);
            entries.push((parsed_key.get().to_owned(), parsed_key, item, value_like));
        }
    }
    let mut flags = Vec::with_capacity(entries.len());
    let mut value_entries = Vec::new();
    let mut other_entries = Vec::new();
    for (sort_key, parsed_key, item, value_like) in entries {
        flags.push(value_like);
        if value_like {
            value_entries.push((sort_key, parsed_key, item));
        } else {
            other_entries.push((parsed_key, item));
        }
    }
    value_entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut value_iter = value_entries.into_iter();
    let mut other_iter = other_entries.into_iter();
    for value_like in flags {
        let entry = if value_like {
            value_iter.next().map(|(_, parsed_key, item)| (parsed_key, item))
        } else {
            other_iter.next()
        };
        if let Some((parsed_key, item)) = entry {
            table.insert_formatted(&parsed_key, item);
        }
    }
}

fn raw_string_has_comment(raw: &RawString) -> bool {
    raw.as_str().is_some_and(|text| text.contains('#'))
}

fn decor_has_comment(decor: &Decor) -> bool {
    decor.prefix().is_some_and(raw_string_has_comment) || decor.suffix().is_some_and(raw_string_has_comment)
}

fn value_has_comments(value: &Value) -> bool {
    if decor_has_comment(value.decor()) {
        return true;
    }
    match value {
        Value::InlineTable(inline_table) => inline_table_has_internal_comments(inline_table),
        Value::Array(array) => array_has_internal_comments(array),
        _ => false,
    }
}

fn inline_table_has_internal_comments(inline_table: &InlineTable) -> bool {
    if raw_string_has_comment(inline_table.trailing()) {
        return true;
    }
    for (key, value) in inline_table.iter() {
        if let Some(parsed_key) = inline_table.key(key)
            && (decor_has_comment(parsed_key.leaf_decor()) || decor_has_comment(parsed_key.dotted_decor()))
        {
            return true;
        }
        if value_has_comments(value) {
            return true;
        }
    }
    false
}

fn array_has_internal_comments(array: &Array) -> bool {
    if raw_string_has_comment(array.trailing()) {
        return true;
    }
    array.iter().any(value_has_comments)
}

fn format_layout(rendered: &str) -> String {
    enum LayoutLine {
        Blank,
        Header(String),
        Raw(String),
        KeyValue { section: usize, key: String, value: String, comment: Option<String> },
    }

    let mut section = 0usize;
    let mut max_key_widths = vec![0usize];
    let mut max_value_widths = vec![0usize];
    let mut lines = Vec::new();
    for raw_line in rendered.split('\n') {
        let line = raw_line.trim_end_matches([' ', '\t', '\r']).to_owned();
        if line.trim().is_empty() {
            lines.push(LayoutLine::Blank);
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            section += 1;
            max_key_widths.push(0);
            max_value_widths.push(0);
            lines.push(LayoutLine::Header(line));
            continue;
        }
        if trimmed.starts_with('#') {
            lines.push(LayoutLine::Raw(line));
            continue;
        }
        if let Some((key, value, comment)) = split_key_value(&line) {
            let key_width = key.chars().count();
            let value_width = value.chars().count();
            if max_key_widths[section] < key_width {
                max_key_widths[section] = key_width;
            }
            if max_value_widths[section] < value_width {
                max_value_widths[section] = value_width;
            }
            lines.push(LayoutLine::KeyValue { section, key, value, comment });
        } else {
            lines.push(LayoutLine::Raw(line));
        }
    }

    let mut output: Vec<String> = Vec::with_capacity(lines.len());
    let mut previous_blank = false;
    for line in lines {
        match line {
            LayoutLine::Blank => {
                if !output.is_empty() && !previous_blank {
                    output.push(String::new());
                    previous_blank = true;
                }
            }
            LayoutLine::Header(line) => {
                let previous_is_comment = output.last().is_some_and(|last_line| last_line.trim_start().starts_with('#'));
                if !output.is_empty() && !previous_blank && !previous_is_comment {
                    output.push(String::new());
                }
                output.push(line);
                previous_blank = false;
            }
            LayoutLine::Raw(line) => {
                output.push(line);
                previous_blank = false;
            }
            LayoutLine::KeyValue { section, key, value, comment } => {
                let key_padding = max_key_widths[section].saturating_sub(key.chars().count());
                let mut rendered_line = format!("{key}{} = {value}", " ".repeat(key_padding));
                if let Some(comment) = comment {
                    let value_padding = max_value_widths[section].saturating_sub(value.chars().count()) + 1;
                    rendered_line.push_str(&" ".repeat(value_padding));
                    rendered_line.push_str(&comment);
                }
                output.push(rendered_line);
                previous_blank = false;
            }
        }
    }
    while output.last().is_some_and(String::is_empty) {
        output.pop();
    }
    if output.is_empty() {
        return String::new();
    }
    output.join("\n") + "\n"
}

fn split_key_value(line: &str) -> Option<(String, String, Option<String>)> {
    let source = line.trim_start();
    let bytes = source.as_bytes();
    let mut index = 0usize;
    let mut quote = None;
    let mut separator = None;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            None => match byte {
                b'"' => {
                    quote = Some(b'"');
                    index += 1;
                }
                b'\'' => {
                    quote = Some(b'\'');
                    index += 1;
                }
                b'#' => return None,
                b'=' => {
                    separator = Some(index);
                    break;
                }
                _ => index += 1,
            },
            Some(b'"') => {
                if byte == b'\\' {
                    index += 2;
                } else if byte == b'"' {
                    quote = None;
                    index += 1;
                } else {
                    index += 1;
                }
            }
            Some(_) => {
                if byte == b'\'' {
                    quote = None;
                }
                index += 1;
            }
        }
    }
    let separator = separator?;
    let key = source[..separator].trim();
    if key.is_empty() {
        return None;
    }
    let rest = source[separator + 1..].trim_start();
    let (value, comment) = split_value_comment(rest);
    Some((key.to_owned(), value, comment))
}

fn split_value_comment(rest: &str) -> (String, Option<String>) {
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum ScanState {
        Normal,
        Basic,
        Literal,
        MultilineBasic,
        MultilineLiteral,
    }

    let bytes = rest.as_bytes();
    let mut state = ScanState::Normal;
    let mut index = 0usize;
    let mut comment_start = None;
    while index < bytes.len() {
        match state {
            ScanState::Normal => {
                if bytes[index..].starts_with(b"\"\"\"") {
                    state = ScanState::MultilineBasic;
                    index += 3;
                } else if bytes[index..].starts_with(b"'''") {
                    state = ScanState::MultilineLiteral;
                    index += 3;
                } else if bytes[index] == b'"' {
                    state = ScanState::Basic;
                    index += 1;
                } else if bytes[index] == b'\'' {
                    state = ScanState::Literal;
                    index += 1;
                } else if bytes[index] == b'#' {
                    comment_start = Some(index);
                    break;
                } else {
                    index += 1;
                }
            }
            ScanState::Basic => {
                if bytes[index] == b'\\' {
                    index += 2;
                } else if bytes[index] == b'"' {
                    state = ScanState::Normal;
                    index += 1;
                } else {
                    index += 1;
                }
            }
            ScanState::Literal => {
                if bytes[index] == b'\'' {
                    state = ScanState::Normal;
                }
                index += 1;
            }
            ScanState::MultilineBasic => {
                if bytes[index..].starts_with(b"\"\"\"") {
                    state = ScanState::Normal;
                    index += 3;
                } else if bytes[index] == b'\\' {
                    index += 2;
                } else {
                    index += 1;
                }
            }
            ScanState::MultilineLiteral => {
                if bytes[index..].starts_with(b"'''") {
                    state = ScanState::Normal;
                    index += 3;
                } else {
                    index += 1;
                }
            }
        }
    }
    match comment_start {
        Some(start) => (rest[..start].trim_end().to_owned(), Some(rest[start..].trim_end().to_owned())),
        None => (rest.trim_end().to_owned(), None),
    }
}

fn line_span_at(text: &str, offset: usize) -> Span {
    let position = offset.min(text.len());
    let bytes = text.as_bytes();
    let line_start = bytes[..position].iter().rposition(|byte| *byte == b'\n').map_or(0, |index| index + 1);
    let line_end = bytes[position..].iter().position(|byte| *byte == b'\n').map_or(text.len(), |index| position + index);
    let content_end = if line_end > line_start && bytes[line_end - 1] == b'\r' { line_end - 1 } else { line_end };
    Span::new(line_start, content_end)
}

fn find_key_line_in_section(text: &str, path: &[String], key: &str) -> Option<Span> {
    let mut offset = 0usize;
    let mut in_section = path.is_empty();
    for segment in text.split_inclusive('\n') {
        let content = segment.trim_end_matches(['\n', '\r']);
        let trimmed = content.trim_start();
        if trimmed.starts_with('[') {
            in_section = !path.is_empty() && header_matches(content, path);
        } else if in_section && line_matches_key(trimmed, key) {
            return Some(Span::new(offset, offset + content.len()));
        }
        offset += segment.len();
    }
    None
}

fn find_key_anywhere(text: &str, key: &str) -> Option<Span> {
    let mut offset = 0usize;
    for segment in text.split_inclusive('\n') {
        let content = segment.trim_end_matches(['\n', '\r']);
        if line_matches_key(content.trim_start(), key) {
            return Some(Span::new(offset, offset + content.len()));
        }
        offset += segment.len();
    }
    None
}

fn find_key_substring(text: &str, key: &str) -> Option<Span> {
    let mut offset = 0usize;
    for segment in text.split_inclusive('\n') {
        let content = segment.trim_end_matches(['\n', '\r']);
        let trimmed = content.trim_start();
        if !trimmed.starts_with('#') && trimmed.contains(key) {
            return Some(Span::new(offset, offset + content.len()));
        }
        offset += segment.len();
    }
    None
}

fn header_matches(line: &str, path: &[String]) -> bool {
    let trimmed = line.trim();
    let (start, end_marker) = if trimmed.starts_with("[[") { (2, "]]") } else { (1, "]") };
    if !trimmed.starts_with('[') {
        return false;
    }
    let Some(close) = trimmed.find(end_marker) else {
        return false;
    };
    if close < start {
        return false;
    }
    let inner: String = trimmed[start..close].chars().filter(|character| *character != '"' && *character != '\'').collect();
    inner.trim() == path.join(".")
}

fn line_matches_key(trimmed: &str, key: &str) -> bool {
    if trimmed.starts_with('#') || trimmed.starts_with('[') {
        return false;
    }
    let quoted = format!("\"{key}\"");
    let literal = format!("'{key}'");
    for prefix in [key, quoted.as_str(), literal.as_str()] {
        if let Some(rest) = trimmed.strip_prefix(prefix)
            && (rest.is_empty() || rest.starts_with(|character: char| character.is_whitespace() || matches!(character, '=' | '.' | '#')))
        {
            return true;
        }
    }
    false
}
