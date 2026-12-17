//! `.rs` 外部 rustfmt 格式化入口;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use oh_my_lint_lib_core::error::{Error, Result};

pub(crate) fn format(path: &Path, text: &str) -> Result<String> {
    let config = find_rustfmt_config(path);
    let edition = config
        .as_deref()
        .and_then(edition_from_config)
        .or_else(|| edition_from_cargo(path))
        .unwrap_or_else(|| "2024".to_owned());

    let mut command = Command::new("rustfmt");
    command.args(["--emit", "stdout", "--edition"]).arg(&edition);
    if let Some(config) = &config {
        command.arg("--config-path").arg(config);
    }
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::Unsupported(format!("{}: rustfmt is required to format rust files", path.display()))
        } else {
            Error::Unsupported(format!("{}: cannot start rustfmt: {error}", path.display()))
        }
    })?;
    let mut stdin = child.stdin.take().expect("piped rustfmt stdin");
    let (output, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(text.as_bytes()));
        let output = child.wait_with_output();
        (output, writer.join())
    });
    let output = output?;
    written.map_err(|_| Error::Unsupported("rustfmt writer thread panicked".to_owned()))??;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.trim();
        let reason = if message.is_empty() {
            format!("{}: rustfmt could not format the rust source ({})", path.display(), output.status)
        } else {
            format!("{}: rustfmt could not format the rust source: {message}", path.display())
        };
        return Err(Error::Unsupported(reason));
    }
    String::from_utf8(output.stdout).map_err(|_| Error::Unsupported(format!("{}: rustfmt returned non-UTF-8 output", path.display())))
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    }
}

fn find_rustfmt_config(path: &Path) -> Option<PathBuf> {
    let absolute = absolute_path(path);
    let parent = absolute.parent()?;
    for directory in parent.ancestors() {
        for name in [".rustfmt.toml", "rustfmt.toml"] {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn edition_from_config(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let document = text.parse::<toml_edit::DocumentMut>().ok()?;
    document.get("edition").and_then(toml_edit::Item::as_str).map(ToOwned::to_owned)
}

fn edition_from_cargo(path: &Path) -> Option<String> {
    let absolute = absolute_path(path);
    let parent = absolute.parent()?;
    for directory in parent.ancestors() {
        let manifest = directory.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        let Ok(document) = text.parse::<toml_edit::DocumentMut>() else {
            continue;
        };
        let package_edition = document.get("package").and_then(|item| item.get("edition")).and_then(toml_edit::Item::as_str);
        let workspace_edition = document
            .get("workspace")
            .and_then(|item| item.get("package"))
            .and_then(|item| item.get("edition"))
            .and_then(toml_edit::Item::as_str);
        if let Some(edition) = package_edition.or(workspace_edition) {
            return Some(edition.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_basic_rust_source() {
        let available = Command::new("rustfmt").arg("--version").output().is_ok_and(|output| output.status.success());
        if !available {
            return;
        }
        let directory = std::env::temp_dir().join(format!("oh-my-lint-rustfmt-{}", std::process::id()));
        let path = directory.join("sample.rs");
        let formatted = format(&path, "fn main(){let value=  1;}\n").expect("rustfmt formats source");
        assert_eq!(formatted, "fn main() {\n    let value = 1;\n}\n");
    }
}
