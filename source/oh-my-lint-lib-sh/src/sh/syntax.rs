//! 只读调用 `shfmt`; 检查时保留语法树的源码字节坐标, 格式化时只打印文本;

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// 显式选择或由 shebang 解析出的 Shell 方言;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dialect {
    Bash,
    Zsh,
}

impl Dialect {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
        }
    }
}

/// 通过 stdin 传入源码并等待 shfmt; 写入和等待并行, 避免大输入阻塞;
fn shfmt_with_stdin(path: &Path, text: &str, purpose: &str, args: &[&str]) -> oh_my_lint_lib_core::error::Result<(std::process::Output, std::thread::Result<std::io::Result<()>>)> {
    let mut command = Command::new("shfmt");
    command.args(args).arg("--filename").arg(path);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: shfmt is required to {purpose} shell files", path.display()))
        } else {
            oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: cannot start shfmt: {error}", path.display()))
        }
    })?;
    let mut stdin = child.stdin.take().expect("piped shfmt stdin");
    let (output, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(text.as_bytes()));
        let output = child.wait_with_output();
        (output, writer.join())
    });
    Ok((output?, written))
}

/// 以打印机模式格式化整段源码; 源码只经 stdin 传入, 不打开或执行目标脚本;
pub(crate) fn format(path: &Path, text: &str, dialect: Dialect) -> oh_my_lint_lib_core::error::Result<String> {
    let (output, written) = shfmt_with_stdin(path, text, "format", &["-ln", dialect.name(), "-i", "4", "-sr"])?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.trim();
        let reason = if message.is_empty() {
            format!("{}: shfmt could not format the shell source ({})", path.display(), output.status)
        } else {
            format!("{}: shfmt could not format the shell source: {message}", path.display())
        };
        return Err(oh_my_lint_lib_core::error::Error::Unsupported(reason));
    }
    written.map_err(|_| oh_my_lint_lib_core::error::Error::Unsupported("shfmt writer thread panicked".to_owned()))??;
    let formatted = String::from_utf8(output.stdout).map_err(|_| oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: shfmt returned non-UTF-8 output", path.display())))?;
    if formatted.is_empty() && !text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        return Err(oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: shfmt returned empty output", path.display())));
    }
    Ok(formatted)
}

/// 带字节坐标的 shfmt `File` 节点;
pub(crate) struct Parsed {
    root: serde_json::Value,
}

impl Parsed {
    pub(crate) fn root(&self) -> &serde_json::Value {
        &self.root
    }

    /// 只解析 stdin 提供的源码, 不打开或执行目标脚本;
    pub(crate) fn parse(path: &Path, text: &str, dialect: Dialect) -> oh_my_lint_lib_core::error::Result<Self> {
        let (output, written) = shfmt_with_stdin(path, text, "analyze", &["--to-json", "-ln", dialect.name()])?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            let message = message.trim();
            let reason = if message.is_empty() {
                format!("{}: shfmt could not parse the shell source ({})", path.display(), output.status)
            } else {
                format!("{}: shfmt could not parse the shell source: {message}", path.display())
            };
            return Err(oh_my_lint_lib_core::error::Error::Unsupported(reason));
        }
        written.map_err(|_| oh_my_lint_lib_core::error::Error::Unsupported("shfmt parser thread panicked".to_owned()))??;
        let invalid = |reason| oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: invalid shfmt AST: {reason}", path.display()));
        let root: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(|error| oh_my_lint_lib_core::error::Error::Unsupported(format!("{}: shfmt returned invalid JSON: {error}", path.display())))?;
        if type_of(&root) != Some("File") {
            return Err(invalid("expected a File node"));
        }
        match (offset(&root, "Pos"), offset(&root, "End")) {
            (Some(start), Some(end)) if start <= end && text.is_char_boundary(start) && text.is_char_boundary(end) => {}
            (None, None) if text.trim_matches([' ', '\t', '\r', '\n']).is_empty() => {}
            _ => return Err(invalid("invalid file offsets")),
        }
        for key in ["Stmts", "Last"] {
            if root.get(key).is_some_and(|value| !value.is_array() && !value.is_null()) {
                return Err(invalid("expected statement and comment lists"));
            }
        }
        if !text.trim_matches([' ', '\t', '\r', '\n']).is_empty() && items(&root, "Last").is_empty() && items(&root, "Stmts").is_empty() {
            return Err(invalid("missing statements or comments"));
        }
        Ok(Self { root })
    }
}

/// 读取 shfmt 位置对象的字节偏移;
pub(crate) fn offset(node: &serde_json::Value, key: &str) -> Option<usize> {
    node.get(key)?.get("Offset")?.as_u64()?.try_into().ok()
}

/// 读取 shfmt 位置对象的行号;
pub(super) fn line(node: &serde_json::Value, key: &str) -> Option<u64> {
    node.get(key)?.get("Line")?.as_u64()
}

/// 读取节点类型; 语句/词包装节点不带 `Type`;
pub(crate) fn type_of(node: &serde_json::Value) -> Option<&str> {
    node.get("Type").and_then(serde_json::Value::as_str)
}

pub(super) fn items<'a>(node: &'a serde_json::Value, key: &str) -> &'a [serde_json::Value] {
    node[key].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn literal_word(word: &serde_json::Value) -> Option<&str> {
    let [part] = items(word, "Parts") else { return None };
    match type_of(part)? {
        "SglQuoted" if part["Dollar"].as_bool() != Some(true) => part["Value"].as_str(),
        "DblQuoted" if part["Dollar"].as_bool() != Some(true) => match items(part, "Parts") {
            [] => Some(""),
            [lit] if type_of(lit) == Some("Lit") => lit["Value"].as_str().filter(|text| !text.contains('\\')),
            _ => None,
        },
        "Lit" => part["Value"].as_str().filter(|text| !text.contains(['\\', '*', '?', '[', ']', '{', '}', '~'])),
        _ => None,
    }
}
