//! 行边界与编辑安全辅助;

/// 包含 `offset` 的行首字节偏移;
pub(crate) fn line_start(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text.as_bytes()[..offset].iter().rposition(|&byte| byte == b'\n').map_or(0, |index| index + 1)
}

/// 行尾字节偏移, 不含换行符 `\n`, CRLF 场景下包含 `\r`;
pub(crate) fn line_end(text: &str, offset: usize) -> usize {
    let start = line_start(text, offset);
    text.as_bytes()[start..].iter().position(|&byte| byte == b'\n').map_or(text.len(), |index| start + index)
}

/// 行内容结束偏移, 同时去掉 CRLF 中的 `\r`;
pub(crate) fn line_content_end(text: &str, offset: usize) -> usize {
    let start = line_start(text, offset);
    let end = line_end(text, offset);
    if end > start && text.as_bytes()[end - 1] == b'\r' { end - 1 } else { end }
}

/// 行尾字节偏移, 含换行符 `\n`;
pub(crate) fn line_end_with_newline(text: &str, offset: usize) -> usize {
    let end = line_end(text, offset);
    if end < text.len() && text.as_bytes()[end] == b'\n' { end + 1 } else { end }
}

/// 该行实际使用的换行符;
pub(crate) fn line_newline(text: &str, offset: usize) -> &str {
    let end = line_end_with_newline(text, offset);
    if end > 0 && text.as_bytes()[end - 1] == b'\n' {
        if end > 1 && text.as_bytes()[end - 2] == b'\r' { "\r\n" } else { "\n" }
    } else {
        ""
    }
}

/// 是否全部由空格或制表符组成;
pub(crate) fn horizontal_whitespace(text: &str) -> bool {
    text.bytes().all(|byte| matches!(byte, b' ' | b'\t'))
}

/// 删除注释后, 左右相邻字符是否会因为缺少分隔而合并成不同词法单元;
pub(crate) fn separator_needed(left: Option<char>, right: Option<char>) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    if left.is_whitespace() || right.is_whitespace() {
        return false;
    }
    let word = |character: char| character.is_alphanumeric() || matches!(character, '_' | '$');
    if word(left) && word(right) {
        return true;
    }
    let operator = |character: char| matches!(character, '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | '<' | '>' | '=' | '!' | '~' | '?' | ':');
    if operator(left) && operator(right) {
        return true;
    }
    if left == '.' && (right == '.' || right.is_ascii_digit()) {
        return true;
    }
    if right == '.' && left.is_ascii_digit() {
        return true;
    }
    (left == '"' && right == '"') || (left == '\'' && right == '\'')
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_helpers_accept_offsets_inside_multibyte_text() {
        let text = "前文\n中文注释\n后文\n";
        let inside = text.find("注释").expect("multibyte marker") + 1;
        assert_eq!(super::line_start(text, inside), text.find("中文注释").expect("line start"));
        assert_eq!(super::line_end(text, inside), text.find("\n后文").expect("line end"));
        assert_eq!(super::line_content_end(text, inside), text.find("\n后文").expect("line content end"));
        assert_eq!(super::line_end_with_newline(text, inside), text.find("\n后文").expect("line end with newline") + 1);
    }
}
