//! 通过 stdin 调用 `ruff format`, 不打开或执行目标文件;

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use oh_my_lint_lib_core::error::{Error, Result};

pub(crate) fn format(path: &Path, text: &str) -> Result<String> {
    let mut command = Command::new("ruff");
    command.args(["format", "--stdin-filename"]).arg(path).arg("-");
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::Unsupported(format!("{}: ruff is required to format python files", path.display()))
        } else {
            Error::Unsupported(format!("{}: cannot start ruff: {error}", path.display()))
        }
    })?;
    let mut stdin = child.stdin.take().expect("piped ruff stdin");
    let (output, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(text.as_bytes()));
        let output = child.wait_with_output();
        (output, writer.join())
    });
    let output = output?;
    written.map_err(|_| Error::Unsupported("ruff writer thread panicked".to_owned()))??;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.trim();
        let reason = if message.is_empty() {
            format!("{}: ruff could not format the python source ({})", path.display(), output.status)
        } else {
            format!("{}: ruff could not format the python source: {message}", path.display())
        };
        return Err(Error::Unsupported(reason));
    }
    String::from_utf8(output.stdout).map_err(|_| Error::Unsupported(format!("{}: ruff returned non-UTF-8 output", path.display())))
}
