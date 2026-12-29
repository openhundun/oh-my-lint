//! SQL 与 Shell 整文件作为一块, Python, Dockerfile, Rust, Markdown, kubectl 与注释检查输入也按整文件分析; 语言由调用方显式给出, 路径不参与判定;

/// 源文件与其中的源码块; 块区间使用文件字节坐标;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Document {
    pub path: std::path::PathBuf,
    pub language: crate::model::Language,
    pub text: String,
    pub blocks: Vec<crate::model::Block>,
}

impl Document {
    /// 读取文件并按指定语言构造源码块; 路径只用于文件读写和诊断;
    pub fn load(path: &std::path::Path, language: crate::model::Language) -> crate::error::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::from_text(path.to_path_buf(), text, language)
    }

    /// 从已有文本和指定语言构造源码块;
    pub fn from_text(path: std::path::PathBuf, text: String, language: crate::model::Language) -> crate::error::Result<Self> {
        let blocks = blocks(&text, language);
        Ok(Self { path, language, text, blocks })
    }

    /// 字节偏移换算成 1 基行列；列按字符计。
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let mut line = 1;
        let mut column = 1;
        for (index, character) in self.text.char_indices() {
            if index >= offset {
                break;
            }
            if character == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        (line, column)
    }

    /// 1 基行列换算成字节偏移；越界返回错误。
    pub fn offset(&self, line: usize, column: usize) -> crate::error::Result<usize> {
        if line == 0 || column == 0 {
            return Err(crate::error::Error::Rejected("line and column are 1-based".to_owned()));
        }
        let mut current_line = 1;
        let mut current_column = 1;
        for (index, character) in self.text.char_indices() {
            if current_line == line && current_column == column {
                return Ok(index);
            }
            if character == '\n' {
                current_line += 1;
                current_column = 1;
            } else {
                current_column += 1;
            }
        }
        if current_line == line && current_column == column {
            return Ok(self.text.len());
        }
        Err(crate::error::Error::Rejected(format!("offset out of range: {line}:{column}")))
    }

    /// 解析 `L:C-L:C` 形式的范围；结束列是开区间。
    pub fn parse_range(&self, spec: &str) -> crate::error::Result<crate::span::Span> {
        let (start, end) = spec.split_once('-').ok_or_else(|| crate::error::Error::Rejected(format!("invalid range: {spec}")))?;
        let (start_line, start_column) = parse_position(start)?;
        let (end_line, end_column) = parse_position(end)?;
        let start_offset = self.offset(start_line, start_column)?;
        let end_offset = self.offset(end_line, end_column)?;
        if start_offset > end_offset {
            return Err(crate::error::Error::Rejected(format!("range starts after it ends: {spec}")));
        }
        Ok(crate::span::Span::new(start_offset, end_offset))
    }
}

fn parse_position(spec: &str) -> crate::error::Result<(usize, usize)> {
    let (line, column) = spec.split_once(':').ok_or_else(|| crate::error::Error::Rejected(format!("invalid position: {spec}")))?;
    let line = line.parse::<usize>().map_err(|_| crate::error::Error::Rejected(format!("invalid line: {line}")))?;
    let column = column.parse::<usize>().map_err(|_| crate::error::Error::Rejected(format!("invalid column: {column}")))?;
    Ok((line, column))
}

fn blocks(text: &str, language: crate::model::Language) -> Vec<crate::model::Block> {
    match language {
        crate::model::Language::Sql => sql_blocks(text),
        crate::model::Language::Shell => shell_blocks(text),
        crate::model::Language::Python => python_blocks(text),
        crate::model::Language::Dockerfile => dockerfile_blocks(text),
        crate::model::Language::Rust => rust_blocks(text),
        crate::model::Language::Markdown => markdown_blocks(text),
        crate::model::Language::Ts => ts_blocks(text),
        crate::model::Language::Kubectl => kubectl_blocks(text),
        crate::model::Language::Java => java_blocks(text),
        crate::model::Language::Comments => comments_blocks(text),
    }
}

fn comments_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Comments,
    }]
}

fn shell_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Shell,
    }]
}

fn python_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Python,
    }]
}

fn dockerfile_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Dockerfile,
    }]
}

fn rust_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Rust,
    }]
}

fn markdown_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Markdown,
    }]
}

fn kubectl_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Kubectl,
    }]
}

fn ts_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Ts,
    }]
}

fn java_blocks(text: &str) -> Vec<crate::model::Block> {
    vec![crate::model::Block {
        span: crate::span::Span::new(0, text.len()),
        text: text.to_owned(),
        language: crate::model::Language::Java,
    }]
}

fn sql_blocks(text: &str) -> Vec<crate::model::Block> {
    let trimmed = text.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return Vec::new();
    }
    let start = text.len() - text.trim_start_matches('\n').len();
    let span = crate::span::Span::new(start, start + trimmed.len());
    vec![crate::model::Block { span, text: trimmed.to_owned(), language: crate::model::Language::Sql }]
}

#[cfg(test)]
mod tests {
    use crate::model::Language;

    #[test]
    fn trims_only_newlines_on_sql_files() {
        let text = "\nselect 1\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("q.sql"), text.to_owned(), Language::Sql).expect("load");
        assert_eq!(document.blocks[0].text, "select 1");
        assert_eq!(document.blocks[0].span, crate::span::Span::new(1, 9));
        assert_eq!(document.blocks[0].language, Language::Sql);
    }

    #[test]
    fn drops_blank_sql_files() {
        let document = crate::source::Document::from_text(std::path::PathBuf::from("q.sql"), "\n\n".to_owned(), Language::Sql).expect("load");
        assert!(document.blocks.is_empty());
    }

    #[test]
    fn loads_shell_files_as_one_exact_block() {
        let text = "#!/usr/bin/env bash\r\nprintf '%s\\n' \"$1\"\r\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("run.sh"), text.to_owned(), Language::Shell).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, text);
        assert_eq!(document.blocks[0].span, crate::span::Span::new(0, text.len()));
        assert_eq!(document.blocks[0].language, Language::Shell);
    }

    #[test]
    fn loads_python_files_as_one_exact_block() {
        let text = "from __future__ import annotations\n\nx = 1\r\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("main.py"), text.to_owned(), Language::Python).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, text);
        assert_eq!(document.blocks[0].span, crate::span::Span::new(0, text.len()));
        assert_eq!(document.blocks[0].language, Language::Python);
    }

    #[test]
    fn keeps_empty_shell_files_as_a_block() {
        let document = crate::source::Document::from_text(std::path::PathBuf::from("empty.txt"), String::new(), Language::Shell).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert!(document.blocks[0].text.is_empty());
        assert_eq!(document.blocks[0].language, Language::Shell);
    }

    #[test]
    fn loads_dockerfile_files_as_one_exact_block() {
        let text = "FROM docker.io/library/ubuntu:24.04\r\nRUN echo hi\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("Dockerfile"), text.to_owned(), Language::Dockerfile).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, text);
        assert_eq!(document.blocks[0].span, crate::span::Span::new(0, text.len()));
        assert_eq!(document.blocks[0].language, Language::Dockerfile);
        let empty = crate::source::Document::from_text(std::path::PathBuf::from("Dockerfile"), String::new(), Language::Dockerfile).expect("load");
        assert_eq!(empty.blocks.len(), 1);
        assert!(empty.blocks[0].text.is_empty());
        assert_eq!(empty.blocks[0].span, crate::span::Span::new(0, 0));
        assert_eq!(empty.blocks[0].language, Language::Dockerfile);
    }

    #[test]
    fn loads_rust_files_as_one_exact_block() {
        let text = "fn main() {\n    println!(\"hi\");\n}\r\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("main.rs"), text.to_owned(), Language::Rust).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, text);
        assert_eq!(document.blocks[0].span, crate::span::Span::new(0, text.len()));
        assert_eq!(document.blocks[0].language, Language::Rust);
    }

    #[test]
    fn loads_markdown_files_as_one_exact_block() {
        let text = "# 标题\n\n正文\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("README.md"), text.to_owned(), Language::Markdown).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, text);
        assert_eq!(document.blocks[0].span, crate::span::Span::new(0, text.len()));
        assert_eq!(document.blocks[0].language, Language::Markdown);
    }

    #[test]
    fn loads_java_files_as_one_exact_block() {
        let text = "class Demo {\r\n    int value = 1;\r\n}\r\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("Demo.java"), text.to_owned(), Language::Java).expect("load");
        assert_eq!(document.blocks.len(), 1);
        assert_eq!(document.blocks[0].text, text);
        assert_eq!(document.blocks[0].span, crate::span::Span::new(0, text.len()));
        assert_eq!(document.blocks[0].language, Language::Java);
    }

    #[test]
    fn language_comes_from_the_argument_not_the_extension() {
        let text = "select 1\n";
        let as_shell = crate::source::Document::from_text(std::path::PathBuf::from("q.sql"), text.to_owned(), Language::Shell).expect("load");
        assert_eq!(as_shell.blocks.len(), 1);
        assert_eq!(as_shell.blocks[0].text, text);
        assert_eq!(as_shell.blocks[0].language, Language::Shell);
        assert_eq!(as_shell.language, Language::Shell);
        let as_sql = crate::source::Document::from_text(std::path::PathBuf::from("arbitrary.txt"), text.to_owned(), Language::Sql).expect("load");
        assert_eq!(as_sql.blocks.len(), 1);
        assert_eq!(as_sql.language, Language::Sql);
        assert_eq!(as_sql.blocks[0].text, "select 1");
        assert_eq!(as_sql.blocks[0].language, Language::Sql);
    }

    #[test]
    fn converts_line_and_column() {
        let text = "select 1\nfrom t\n";
        let document = crate::source::Document::from_text(std::path::PathBuf::from("q.sql"), text.to_owned(), Language::Sql).expect("load");
        assert_eq!(document.line_col(9), (2, 1));
        assert_eq!(document.offset(2, 1).expect("offset"), 9);
        assert_eq!(document.parse_range("2:1-3:1").expect("range"), crate::span::Span::new(9, 16));
    }
}
