//! 分析上下文: 保存 Ruff parser 的 AST, token 与文件字节坐标;

use std::path::Path;

use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Severity};
use oh_my_lint_lib_core::span::Span;
use ruff_python_ast::token::Tokens;
use ruff_python_ast::{Expr, ExprStringLiteral, ModModule, Stmt};
use ruff_python_parser::parse_module;
use ruff_text_size::TextRange;

pub(crate) struct ParsedPython {
    parsed: ruff_python_parser::Parsed<ModModule>,
}

impl ParsedPython {
    pub(crate) fn parse(path: &Path, text: &str) -> Result<Self> {
        let parsed = parse_module(text).map_err(|error| Error::Unsupported(format!("{}: could not parse python source: {error}", path.display())))?;
        Ok(Self { parsed })
    }

    pub(crate) fn module(&self) -> &ModModule {
        self.parsed.syntax()
    }

    pub(crate) fn tokens(&self) -> &Tokens {
        self.parsed.tokens()
    }
}

pub(crate) struct Context<'a> {
    pub(crate) path: &'a Path,
    pub(crate) text: &'a str,
    pub(crate) module: &'a ModModule,
    pub(crate) tokens: &'a Tokens,
}

impl Context<'_> {
    pub(crate) fn source(&self, range: TextRange) -> &str {
        &self.text[range.start().to_usize()..range.end().to_usize()]
    }
}

pub(crate) fn finding(code: &'static str, severity: Severity, message: impl Into<String>, range: TextRange) -> Finding {
    Finding {
        rule: crate::py::rules::family_for_code(code).to_owned(),
        code: Some(code.to_owned()),
        severity,
        message: message.into(),
        span: Span::new(range.start().to_usize(), range.end().to_usize()),
        fix: None,
    }
}

pub(crate) fn docstring_of(body: &[Stmt]) -> Option<&ExprStringLiteral> {
    let Stmt::Expr(statement) = body.first()? else {
        return None;
    };
    let Expr::StringLiteral(literal) = statement.value.as_ref() else {
        return None;
    };
    Some(literal)
}

pub(crate) fn docstring_expr(statement: &Stmt) -> Option<&ExprStringLiteral> {
    let Stmt::Expr(expression) = statement else {
        return None;
    };
    let Expr::StringLiteral(literal) = expression.value.as_ref() else {
        return None;
    };
    Some(literal)
}
