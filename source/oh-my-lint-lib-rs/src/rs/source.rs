//! `.rs` 源码规则与可安全应用的 match 臂顺序修复;

use std::path::Path;

use oh_my_lint_lib_core::engine::LocatedFinding;
use oh_my_lint_lib_core::error::{Error, Result};
use oh_my_lint_lib_core::model::{Finding, Severity};
use oh_my_lint_lib_core::span::Span;
use syn::spanned::Spanned;
use syn::visit::Visit;

pub(crate) struct SourceFix {
    pub(crate) text: String,
    pub(crate) applied: Vec<String>,
    pub(crate) applied_codes: Vec<String>,
    pub(crate) remaining: Vec<LocatedFinding>,
}

const RULE_ABSOLUTE_PATHS: &str = "rs-absolute-paths";
const RULE_MATCH_ARM_ORDER: &str = "rs-match-arm-order";
const RULE_INLINE_GENERIC_BOUNDS: &str = "rs-inline-generic-bounds";
const RULE_LINEAR_CONTROL_FLOW: &str = "rs-linear-control-flow";
const RULE_FUNCTION_ORGANIZATION: &str = "rs-function-organization";
const RULE_ENGLISH_SOURCE: &str = "rs-english-source";
const RULE_SERDE_CAMEL_CASE: &str = "rs-serde-camel-case";
const RULE_ZERO_SOURCE_TESTS: &str = "rs-zero-source-tests";

pub(crate) fn analyze(path: &Path, text: &str) -> Result<Vec<LocatedFinding>> {
    let file = parse_source(path, text)?;
    let text_len = text.len();
    let mut findings = Vec::new();

    let mut uses = UseVisitor { text_len, function_depth: 0, findings: Vec::new() };
    uses.visit_file(&file);
    findings.extend(uses.findings);

    let mut matches = MatchVisitor { text_len, findings: Vec::new() };
    matches.visit_file(&file);
    findings.extend(matches.findings);

    let mut generics = GenericBoundsVisitor { text_len, findings: Vec::new() };
    generics.visit_file(&file);
    findings.extend(generics.findings);

    let mut control_flow = ControlFlowVisitor { text_len, findings: Vec::new() };
    control_flow.visit_file(&file);
    findings.extend(control_flow.findings);

    check_function_organization(&file.items, text_len, &mut findings);

    let mut english = EnglishVisitor { text_len, findings: Vec::new() };
    english.visit_file(&file);
    findings.extend(english.findings);

    let mut serde = SerdeVisitor { text_len, findings: Vec::new() };
    serde.visit_file(&file);
    findings.extend(serde.findings);

    let mut tests = TestAttributeVisitor { text_len, findings: Vec::new() };
    tests.visit_file(&file);
    findings.extend(tests.findings);

    Ok(finalize(findings))
}

pub(crate) fn fix(path: &Path, text: &str) -> Result<SourceFix> {
    let mut parsed = parse_source(path, text)?;
    let mut current = text.to_owned();
    let mut changed = false;

    let total_arms = count_arms(&parsed);
    let budget = total_arms.saturating_mul(total_arms).saturating_add(1).min(100_000);
    for _ in 0..budget {
        let mut collector = MatchSwapCollector { text: &current, candidates: Vec::new() };
        collector.visit_file(&parsed);
        let mut candidates = collector.candidates;
        if candidates.is_empty() {
            break;
        }
        candidates.sort_by_key(|candidate| (candidate.left_start, candidate.right_end));
        let mut accepted = Vec::new();
        let mut cursor = 0usize;
        for candidate in candidates {
            if candidate.left_start < cursor {
                continue;
            }
            cursor = candidate.right_end;
            accepted.push(candidate);
        }
        if accepted.is_empty() {
            break;
        }
        let Some(next_text) = apply_swaps(&current, &accepted) else {
            break;
        };
        let Ok(next_file) = syn::parse_file(&next_text) else {
            break;
        };
        current = next_text;
        parsed = next_file;
        changed = true;
    }

    if changed {
        let remaining = analyze(path, &current)?;
        Ok(SourceFix {
            text: current,
            applied: vec!["rs-source".to_owned()],
            applied_codes: vec![RULE_MATCH_ARM_ORDER.to_owned()],
            remaining,
        })
    } else {
        let remaining = analyze(path, text)?;
        Ok(SourceFix { text: text.to_owned(), applied: Vec::new(), applied_codes: Vec::new(), remaining })
    }
}

fn parse_source(path: &Path, text: &str) -> Result<syn::File> {
    syn::parse_file(text).map_err(|error| Error::Unsupported(format!("{}: could not parse rust source: {error}", path.display())))
}

fn located_span(span: proc_macro2::Span, text_len: usize) -> Span {
    let range = span.byte_range();
    let start = range.start.min(text_len);
    let end = range.end.min(text_len);
    Span::new(start, end)
}

fn located(code: &'static str, message: impl Into<String>, span: Span, text_len: usize, fixable: bool) -> LocatedFinding {
    LocatedFinding {
        block_span: Span::new(0, text_len),
        finding: Finding {
            rule: crate::rs::rules::family_for_code(code).to_owned(),
            code: Some(code.to_owned()),
            severity: Severity::Warning,
            message: message.into(),
            span,
            fix: None,
        },
        fixable,
    }
}

fn finalize(mut findings: Vec<LocatedFinding>) -> Vec<LocatedFinding> {
    findings.sort_by(|left, right| {
        left.finding
            .span
            .start
            .cmp(&right.finding.span.start)
            .then_with(|| left.finding.span.end.cmp(&right.finding.span.end))
            .then_with(|| left.finding.code.as_deref().cmp(&right.finding.code.as_deref()))
            .then_with(|| left.finding.message.cmp(&right.finding.message))
    });
    findings.dedup_by(|left, right| {
        left.block_span == right.block_span
            && left.finding.span == right.finding.span
            && left.finding.rule == right.finding.rule
            && left.finding.code == right.finding.code
            && left.finding.severity == right.finding.severity
            && left.finding.message == right.finding.message
            && left.fixable == right.fixable
    });
    findings
}

// --- rs-absolute-paths ---

struct UseVisitor {
    text_len: usize,
    function_depth: usize,
    findings: Vec<LocatedFinding>,
}

impl UseVisitor {
    fn visit_function_block(&mut self, block: &syn::Block) {
        self.function_depth += 1;
        let mut leading = true;
        for statement in &block.stmts {
            if leading {
                if let syn::Stmt::Item(syn::Item::Use(item)) = statement {
                    self.check_use_item(item, true);
                    continue;
                }
                leading = false;
            }
            self.visit_stmt(statement);
        }
        self.function_depth -= 1;
    }

    fn check_use_item(&mut self, item: &syn::ItemUse, leading_local: bool) {
        let is_public = !matches!(&item.vis, syn::Visibility::Inherited);
        let has_glob_or_rename = use_tree_has_glob_or_rename(&item.tree);
        let offending = !leading_local || is_public || has_glob_or_rename;
        if !offending {
            return;
        }
        let mut reasons = Vec::new();
        if !leading_local {
            if self.function_depth > 0 {
                reasons.push("move the `use` into the leading run of the function body");
            } else {
                reasons.push("avoid module-level `use` items; write absolute paths instead");
            }
        }
        if is_public {
            reasons.push("avoid `pub use` re-exports");
        }
        if has_glob_or_rename {
            reasons.push("avoid wildcard globs and renamed imports");
        }
        let message = if reasons.is_empty() {
            format!("avoid this `use` item ({RULE_ABSOLUTE_PATHS})")
        } else {
            reasons.join("; ")
        };
        let span = located_span(item.span(), self.text_len);
        self.findings.push(located(RULE_ABSOLUTE_PATHS, message, span, self.text_len, false));
    }
}

impl<'ast> Visit<'ast> for UseVisitor {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.visit_function_block(&node.block);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.visit_function_block(&node.block);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if let Some(block) = &node.default {
            self.visit_function_block(block);
        }
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        self.check_use_item(node, false);
    }
}

fn use_tree_has_glob_or_rename(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Path(path) => use_tree_has_glob_or_rename(&path.tree),
        syn::UseTree::Group(group) => group.items.iter().any(use_tree_has_glob_or_rename),
        syn::UseTree::Rename(_) | syn::UseTree::Glob(_) => true,
        syn::UseTree::Name(_) => false,
    }
}

// --- rs-match-arm-order ---

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum VariantKind {
    Some,
    None,
    Ok,
    Err,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PatternKind {
    Variant(VariantKind),
    Wild,
    Other,
    Ambiguous,
}

struct MatchVisitor {
    text_len: usize,
    findings: Vec<LocatedFinding>,
}

impl MatchVisitor {
    fn check_match(&mut self, node: &syn::ExprMatch) {
        let kinds: Vec<PatternKind> = node.arms.iter().map(|arm| classify_pattern(&arm.pat)).collect();
        let has_explicit_variant = kinds.iter().any(|kind| matches!(kind, PatternKind::Variant(_)));
        for (index, (arm, kind)) in node.arms.iter().zip(&kinds).enumerate() {
            let later = &kinds[index + 1..];
            let finding = match kind {
                PatternKind::Variant(VariantKind::None) if later.contains(&PatternKind::Variant(VariantKind::Some)) => Some("place `Some` arms before `None` arms".to_owned()),
                PatternKind::Variant(VariantKind::Err) if later.contains(&PatternKind::Variant(VariantKind::Ok)) => Some("place `Ok` arms before `Err` arms".to_owned()),
                PatternKind::Wild if index + 1 < node.arms.len() && has_explicit_variant => Some("place the wildcard `_` arm last".to_owned()),
                _ => None,
            };
            if let Some(message) = finding {
                let span = located_span(arm.pat.span(), self.text_len);
                self.findings.push(located(RULE_MATCH_ARM_ORDER, message, span, self.text_len, true));
            }
        }
    }
}

impl<'ast> Visit<'ast> for MatchVisitor {
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.check_match(node);
        syn::visit::visit_expr_match(self, node);
    }
}

fn variant_from_ident(ident: &syn::Ident) -> Option<VariantKind> {
    match ident.to_string().as_str() {
        "Some" => Some(VariantKind::Some),
        "None" => Some(VariantKind::None),
        "Ok" => Some(VariantKind::Ok),
        "Err" => Some(VariantKind::Err),
        _ => None,
    }
}

fn variant_from_path(path: &syn::Path) -> Option<VariantKind> {
    path.segments.last().and_then(|segment| variant_from_ident(&segment.ident))
}

fn classify_pattern(pattern: &syn::Pat) -> PatternKind {
    match pattern {
        syn::Pat::Paren(paren) => classify_pattern(&paren.pat),
        syn::Pat::TupleStruct(tuple) => variant_from_path(&tuple.path).map_or(PatternKind::Other, PatternKind::Variant),
        syn::Pat::Struct(structural) => variant_from_path(&structural.path).map_or(PatternKind::Other, PatternKind::Variant),
        syn::Pat::Path(path) => {
            if path.qself.is_some() {
                PatternKind::Other
            } else {
                variant_from_path(&path.path).map_or(PatternKind::Other, PatternKind::Variant)
            }
        }
        syn::Pat::Ident(ident) => {
            if ident.by_ref.is_some() || ident.mutability.is_some() || ident.subpat.is_some() {
                PatternKind::Other
            } else {
                variant_from_ident(&ident.ident).map_or(PatternKind::Other, PatternKind::Variant)
            }
        }
        syn::Pat::Wild(_) => PatternKind::Wild,
        syn::Pat::Or(_) => PatternKind::Ambiguous,
        _ => PatternKind::Other,
    }
}

#[derive(Clone, Copy)]
struct SwapCandidate {
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
}

struct MatchSwapCollector<'a> {
    text: &'a str,
    candidates: Vec<SwapCandidate>,
}

impl<'ast, 'a> Visit<'ast> for MatchSwapCollector<'a> {
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.collect_match(node);
        syn::visit::visit_expr_match(self, node);
    }
}

impl MatchSwapCollector<'_> {
    fn collect_match(&mut self, node: &syn::ExprMatch) {
        let mut index = 0;
        while index + 1 < node.arms.len() {
            let left_kind = classify_pattern(&node.arms[index].pat);
            let right_kind = classify_pattern(&node.arms[index + 1].pat);
            let inverted = matches!(
                (left_kind, right_kind),
                (PatternKind::Variant(VariantKind::None), PatternKind::Variant(VariantKind::Some)) | (PatternKind::Variant(VariantKind::Err), PatternKind::Variant(VariantKind::Ok))
            );
            if inverted && let Some(candidate) = swap_candidate(&node.arms[index], &node.arms[index + 1], self.text) {
                self.candidates.push(candidate);
                index += 2;
                continue;
            }
            index += 1;
        }
    }
}

fn valid_span_range(span: proc_macro2::Span, text: &str) -> Option<(usize, usize)> {
    let range = span.byte_range();
    if range.start > range.end || range.end > text.len() {
        return None;
    }
    if !text.is_char_boundary(range.start) || !text.is_char_boundary(range.end) {
        return None;
    }
    Some((range.start, range.end))
}

fn arm_content_range(arm: &syn::Arm, text: &str) -> Option<(usize, usize)> {
    if !arm.attrs.is_empty() || arm.guard.is_some() {
        return None;
    }
    let arm_range = valid_span_range(arm.span(), text)?;
    if text[arm_range.0..arm_range.1].contains('\n') {
        return None;
    }
    let pattern_range = valid_span_range(arm.pat.span(), text)?;
    let body_range = valid_span_range(arm.body.span(), text)?;
    let start = pattern_range.0;
    let end = body_range.1;
    if start > end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }
    Some((start, end))
}

fn swap_candidate(left: &syn::Arm, right: &syn::Arm, text: &str) -> Option<SwapCandidate> {
    let (left_start, left_end) = arm_content_range(left, text)?;
    let (right_start, right_end) = arm_content_range(right, text)?;
    if left_end > right_start {
        return None;
    }
    Some(SwapCandidate { left_start, left_end, right_start, right_end })
}

fn apply_swaps(text: &str, swaps: &[SwapCandidate]) -> Option<String> {
    let mut output = text.to_owned();
    for swap in swaps.iter().rev() {
        if swap.left_start > swap.left_end || swap.left_end > swap.right_start || swap.right_start > swap.right_end || swap.right_end > text.len() {
            return None;
        }
        let left = text.get(swap.left_start..swap.left_end)?;
        let right = text.get(swap.right_start..swap.right_end)?;
        if swap.right_end > output.len() || !output.is_char_boundary(swap.right_start) || !output.is_char_boundary(swap.right_end) {
            return None;
        }
        output.replace_range(swap.right_start..swap.right_end, left);
        if swap.left_end > output.len() || !output.is_char_boundary(swap.left_start) || !output.is_char_boundary(swap.left_end) {
            return None;
        }
        output.replace_range(swap.left_start..swap.left_end, right);
    }
    Some(output)
}

struct ArmCounter {
    count: usize,
}

impl<'ast> Visit<'ast> for ArmCounter {
    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.count += 1;
        syn::visit::visit_arm(self, node);
    }
}

fn count_arms(file: &syn::File) -> usize {
    let mut counter = ArmCounter { count: 0 };
    counter.visit_file(file);
    counter.count
}

// --- rs-inline-generic-bounds ---

struct GenericBoundsVisitor {
    text_len: usize,
    findings: Vec<LocatedFinding>,
}

impl GenericBoundsVisitor {
    fn check_generics(&mut self, generics: &syn::Generics) {
        let Some(where_clause) = &generics.where_clause else {
            return;
        };
        if where_clause.predicates.is_empty() {
            return;
        }
        let declared: Vec<String> = generics
            .params
            .iter()
            .filter_map(|param| match param {
                syn::GenericParam::Type(type_param) => Some(type_param.ident.to_string()),
                _ => None,
            })
            .collect();
        if declared.is_empty() {
            return;
        }
        let mut params: Vec<String> = Vec::new();
        for predicate in &where_clause.predicates {
            let syn::WherePredicate::Type(predicate) = predicate else {
                return;
            };
            if predicate.lifetimes.is_some() {
                return;
            }
            let Some(ident) = bounded_type_param(&predicate.bounded_ty, &declared) else {
                return;
            };
            if predicate.bounds.is_empty() || !predicate.bounds.iter().all(is_simple_bound) {
                return;
            }
            if !params.contains(&ident) {
                params.push(ident);
            }
        }
        if params.is_empty() {
            return;
        }
        let message = if params.len() == 1 {
            format!("inline the bound on `{}` into the generic parameter list instead of a where clause", params[0])
        } else {
            let names = params.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
            format!("inline the bounds on {names} into the generic parameter list instead of a where clause")
        };
        let span = located_span(where_clause.span(), self.text_len);
        self.findings.push(located(RULE_INLINE_GENERIC_BOUNDS, message, span, self.text_len, false));
    }
}

impl<'ast> Visit<'ast> for GenericBoundsVisitor {
    fn visit_generics(&mut self, node: &'ast syn::Generics) {
        self.check_generics(node);
        syn::visit::visit_generics(self, node);
    }
}

fn bounded_type_param(ty: &syn::Type, declared: &[String]) -> Option<String> {
    let syn::Type::Path(type_path) = ty else {
        return None;
    };
    if type_path.qself.is_some() || type_path.path.leading_colon.is_some() {
        return None;
    }
    if type_path.path.segments.len() != 1 {
        return None;
    }
    let segment = type_path.path.segments.first()?;
    if !matches!(segment.arguments, syn::PathArguments::None) {
        return None;
    }
    let name = segment.ident.to_string();
    declared.contains(&name).then_some(name)
}

fn is_simple_bound(bound: &syn::TypeParamBound) -> bool {
    match bound {
        syn::TypeParamBound::Trait(trait_bound) => trait_bound.lifetimes.is_none(),
        syn::TypeParamBound::Lifetime(_) => true,
        _ => false,
    }
}

// --- rs-linear-control-flow ---

struct ControlFlowVisitor {
    text_len: usize,
    findings: Vec<LocatedFinding>,
}

impl ControlFlowVisitor {
    fn record_expr(&mut self, expr: &syn::Expr) {
        match expr {
            syn::Expr::Return(node) => {
                let span = located_span(node.span(), self.text_len);
                self.findings.push(located(
                    RULE_LINEAR_CONTROL_FLOW,
                    "avoid explicit `return`; use the function's tail expression",
                    span,
                    self.text_len,
                    false,
                ));
            }
            syn::Expr::Break(node) => {
                let span = located_span(node.span(), self.text_len);
                self.findings.push(located(
                    RULE_LINEAR_CONTROL_FLOW,
                    "avoid explicit `break`; prefer expression-oriented control flow",
                    span,
                    self.text_len,
                    false,
                ));
            }
            syn::Expr::Continue(node) => {
                let span = located_span(node.span(), self.text_len);
                self.findings.push(located(
                    RULE_LINEAR_CONTROL_FLOW,
                    "avoid explicit `continue`; prefer iterator adapters or expression values",
                    span,
                    self.text_len,
                    false,
                ));
            }
            syn::Expr::Binary(node) => {
                if let Some(symbol) = compound_assign_symbol(&node.op) {
                    let span = located_span(node.span(), self.text_len);
                    let message = format!("avoid compound assignment `{symbol}`; assign a plain value instead");
                    self.findings.push(located(RULE_LINEAR_CONTROL_FLOW, message, span, self.text_len, false));
                }
            }
            _ => {}
        }
    }
}

impl<'ast> Visit<'ast> for ControlFlowVisitor {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if node.sig.ident != "main" {
            syn::visit::visit_item_fn(self, node);
        }
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if node.sig.ident != "main" {
            syn::visit::visit_impl_item_fn(self, node);
        }
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if node.sig.ident != "main" {
            syn::visit::visit_trait_item_fn(self, node);
        }
    }

    fn visit_expr(&mut self, node: &'ast syn::Expr) {
        self.record_expr(node);
        syn::visit::visit_expr(self, node);
    }
}

fn compound_assign_symbol(op: &syn::BinOp) -> Option<&'static str> {
    match op {
        syn::BinOp::AddAssign(_) => Some("+="),
        syn::BinOp::SubAssign(_) => Some("-="),
        syn::BinOp::MulAssign(_) => Some("*="),
        syn::BinOp::DivAssign(_) => Some("/="),
        syn::BinOp::RemAssign(_) => Some("%="),
        syn::BinOp::BitAndAssign(_) => Some("&="),
        syn::BinOp::BitOrAssign(_) => Some("|="),
        syn::BinOp::BitXorAssign(_) => Some("^="),
        syn::BinOp::ShlAssign(_) => Some("<<="),
        syn::BinOp::ShrAssign(_) => Some(">>="),
        _ => None,
    }
}

// --- rs-function-organization ---

fn check_function_organization(items: &[syn::Item], text_len: usize, findings: &mut Vec<LocatedFinding>) {
    for item in items {
        match item {
            syn::Item::Fn(item_fn) => {
                if item_fn.sig.ident == "main" {
                    continue;
                }
                let name = item_fn.sig.ident.to_string();
                let message = format!("move free function `{name}` into an impl or trait; keep only `main` at module level");
                let span = located_span(item_fn.sig.ident.span(), text_len);
                findings.push(located(RULE_FUNCTION_ORGANIZATION, message, span, text_len, false));
            }
            syn::Item::Mod(item_mod) => {
                if let Some((_, inline_items)) = &item_mod.content {
                    check_function_organization(inline_items, text_len, findings);
                }
            }
            _ => {}
        }
    }
}

// --- rs-english-source ---

struct EnglishVisitor {
    text_len: usize,
    findings: Vec<LocatedFinding>,
}

impl<'ast> Visit<'ast> for EnglishVisitor {
    fn visit_lit_str(&mut self, node: &'ast syn::LitStr) {
        if node.value().chars().any(is_cjk) {
            let span = located_span(node.span(), self.text_len);
            self.findings.push(located(
                RULE_ENGLISH_SOURCE,
                "write Rust source string literals in English instead of CJK text",
                span,
                self.text_len,
                false,
            ));
        }
        syn::visit::visit_lit_str(self, node);
    }

    fn visit_attribute(&mut self, node: &'ast syn::Attribute) {
        if path_last_ident(node.path()).is_some_and(|ident| ident == "doc") {
            return;
        }
        syn::visit::visit_attribute(self, node);
    }
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3000..=0x303F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}

// --- rs-serde-camel-case ---

struct SerdeVisitor {
    text_len: usize,
    findings: Vec<LocatedFinding>,
}

impl SerdeVisitor {
    fn check_struct(&mut self, item: &syn::ItemStruct) {
        if !derives_serde(&item.attrs) || has_serde_rename_all(&item.attrs) {
            return;
        }
        let syn::Fields::Named(named) = &item.fields else {
            return;
        };
        let offending = named.named.iter().any(|field| field.ident.as_ref().is_some_and(|ident| ident.to_string().contains('_')));
        if offending {
            self.report(&item.ident);
        }
    }

    fn check_enum(&mut self, item: &syn::ItemEnum) {
        if !derives_serde(&item.attrs) || has_serde_rename_all(&item.attrs) {
            return;
        }
        let offending = item.variants.iter().any(|variant| {
            let name = variant.ident.to_string();
            name.contains('_') || name.chars().skip(1).any(|character| character.is_uppercase())
        });
        if offending {
            self.report(&item.ident);
        }
    }

    fn report(&mut self, ident: &syn::Ident) {
        let message = format!("add #[serde(rename_all = \"camelCase\")] to `{ident}` for serde field names");
        let span = located_span(ident.span(), self.text_len);
        self.findings.push(located(RULE_SERDE_CAMEL_CASE, message, span, self.text_len, false));
    }
}

impl<'ast> Visit<'ast> for SerdeVisitor {
    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        self.check_struct(node);
        syn::visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        self.check_enum(node);
        syn::visit::visit_item_enum(self, node);
    }
}

fn path_last_ident(path: &syn::Path) -> Option<&syn::Ident> {
    path.segments.last().map(|segment| &segment.ident)
}

fn tokens_contain_ident(tokens: proc_macro2::TokenStream, needle: &str) -> bool {
    tokens.into_iter().any(|tree| match tree {
        proc_macro2::TokenTree::Ident(ident) => ident == needle,
        proc_macro2::TokenTree::Group(group) => tokens_contain_ident(group.stream(), needle),
        _ => false,
    })
}

fn derives_serde(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !path_last_ident(attr.path()).is_some_and(|ident| ident == "derive") {
            return false;
        }
        attr.parse_args_with(syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated)
            .is_ok_and(|paths| paths.iter().any(|path| path_last_ident(path).is_some_and(|ident| ident == "Serialize" || ident == "Deserialize")))
    })
}

fn has_serde_rename_all(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !path_last_ident(attr.path()).is_some_and(|ident| ident == "serde") {
            return false;
        }
        matches!(&attr.meta, syn::Meta::List(list) if tokens_contain_ident(list.tokens.clone(), "rename_all"))
    })
}

// --- rs-zero-source-tests ---

struct TestAttributeVisitor {
    text_len: usize,
    findings: Vec<LocatedFinding>,
}

impl<'ast> Visit<'ast> for TestAttributeVisitor {
    fn visit_attribute(&mut self, node: &'ast syn::Attribute) {
        if is_test_attribute(node) {
            let span = located_span(node.span(), self.text_len);
            self.findings.push(located(
                RULE_ZERO_SOURCE_TESTS,
                "keep test attributes and cfg(test) markers out of Rust source files",
                span,
                self.text_len,
                false,
            ));
        }
        syn::visit::visit_attribute(self, node);
    }
}

fn is_test_attribute(attr: &syn::Attribute) -> bool {
    let Some(last) = path_last_ident(attr.path()) else {
        return false;
    };
    let name = last.to_string();
    if name.ends_with("test") {
        return true;
    }
    name == "cfg" && matches!(&attr.meta, syn::Meta::List(list) if tokens_contain_ident(list.tokens.clone(), "test"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze_text(source: &str) -> Vec<LocatedFinding> {
        analyze(Path::new("test.rs"), source).expect("source parses")
    }

    fn findings_for<'a>(findings: &'a [LocatedFinding], code: &str) -> Vec<&'a LocatedFinding> {
        findings.iter().filter(|finding| finding.finding.code.as_deref() == Some(code)).collect()
    }

    #[test]
    fn reports_absolute_path_uses_once() {
        let source = "\
use std::collections::HashMap;
pub use std::fmt;
use std::io::*;
use std::sync::Arc as Shared;

fn load() {
    use std::vec::Vec;
    let _ = Vec::<u8>::new();
    let _ = HashMap::<u8, u8>::new();
    use std::string::String;
    {
        use std::mem;
        let _ = std::mem::size_of::<u8>();
    }
}

fn allowed() {
    use std::collections::BTreeMap;
    let _: BTreeMap<u8, u8> = BTreeMap::new();
}
";
        let findings = analyze_text(source);
        let uses = findings_for(&findings, RULE_ABSOLUTE_PATHS);
        assert_eq!(uses.len(), 6);
        let spans: Vec<(usize, usize)> = uses.iter().map(|finding| (finding.finding.span.start, finding.finding.span.end)).collect();
        assert!(spans.windows(2).all(|pair| pair[0] <= pair[1]));
        for finding in &uses {
            assert_eq!(finding.finding.rule, "rs-source");
            assert!(!finding.fixable);
        }
    }

    #[test]
    fn keeps_leading_function_local_use_allowed_unless_renamed_or_public() {
        let source = "\
fn load() {
    use std::collections::HashMap;
    let _ = HashMap::<u8, u8>::new();
}

fn renamed() {
    use std::sync::Arc as Shared;
    let _: Option<Shared<u8>> = None;
}
";
        let findings = analyze_text(source);
        let uses = findings_for(&findings, RULE_ABSOLUTE_PATHS);
        assert_eq!(uses.len(), 1);
        assert!(source[uses[0].finding.span.start..uses[0].finding.span.end].contains("as Shared"));
    }

    #[test]
    fn reports_match_arm_order() {
        let source = "\
fn load(value: Option<u8>, result: Result<u8, u8>) -> u8 {
    let _ = match value {
        None => 0,
        Some(number) => number,
    };
    let _ = match result {
        Err(_) => 0,
        Ok(number) => number,
    };
    let _ = match value {
        _ => 0,
        Some(number) => number,
        None => 0,
    };
    match value {
        Some(number) | None => number,
    }
}
";
        let findings = analyze_text(source);
        let arms = findings_for(&findings, RULE_MATCH_ARM_ORDER);
        assert_eq!(arms.len(), 3);
        assert!(arms.iter().all(|finding| finding.fixable));
        let spans: Vec<&str> = arms.iter().map(|finding| &source[finding.finding.span.start..finding.finding.span.end]).collect();
        assert_eq!(spans, vec!["None", "Err(_)", "_"]);
    }

    #[test]
    fn fixes_adjacent_simple_match_arms() {
        let source = "\
fn main() {
    let result = match Ok::<u8, u8>(1) {
        Err(error) => error,
        Ok(value) => value,
    };
    let value = match Some(result) {
        None => 0,
        Some(number) => number,
    };
    let _ = value;
}
";
        let fixed = fix(Path::new("test.rs"), source).expect("fix works");
        assert_eq!(fixed.applied, vec!["rs-source".to_owned()]);
        assert_eq!(fixed.applied_codes, vec!["rs-match-arm-order".to_owned()]);
        let ok_position = fixed.text.find("Ok(value)").expect("ok arm");
        let err_position = fixed.text.find("Err(error)").expect("err arm");
        assert!(ok_position < err_position);
        let some_position = fixed.text.find("Some(number)").expect("some arm");
        let none_position = fixed.text.find("None =>").expect("none arm");
        assert!(some_position < none_position);
        assert!(findings_for(&fixed.remaining, RULE_MATCH_ARM_ORDER).is_empty());
        assert!(syn::parse_file(&fixed.text).is_ok());
    }

    #[test]
    fn does_not_fix_guarded_or_multiline_match_arms() {
        let source = "\
fn load(value: Option<u8>, flag: bool) -> u8 {
    match value {
        None if flag => 0,
        Some(number) => number,
    }
}
";
        let fixed = fix(Path::new("test.rs"), source).expect("fix works");
        assert!(fixed.applied.is_empty());
        assert!(fixed.applied_codes.is_empty());
        assert_eq!(fixed.text, source);
        assert_eq!(findings_for(&fixed.remaining, RULE_MATCH_ARM_ORDER).len(), 1);
    }

    #[test]
    fn reports_inline_generic_bounds() {
        let source = "\
fn load<T>(value: T) -> T
where
    T: Clone + 'static,
{
    value
}

fn complex<T: Iterator>(value: T)
where
    T::Item: Clone,
{
    let _ = value;
}

fn higher<T>(value: T)
where
    for<'a> T: From<&'a str>,
{
    let _ = value;
}

fn lifetime<'a, 'b>(first: &'a str, second: &'b str) -> &'a str
where
    'b: 'a,
{
    let _ = second;
    first
}

fn plain<T: Clone>(value: T) -> T {
    value
}
";
        let findings = analyze_text(source);
        let generics = findings_for(&findings, RULE_INLINE_GENERIC_BOUNDS);
        assert_eq!(generics.len(), 1);
        assert!(generics[0].finding.message.contains("`T`"));
        let covered = &source[generics[0].finding.span.start..generics[0].finding.span.end];
        assert!(covered.starts_with("where"));
        assert!(covered.contains("T: Clone"));
    }

    #[test]
    fn reports_linear_control_flow_outside_main() {
        let source = "\
fn load(values: &[u8], flag: bool) -> u8 {
    let mut total = 0;
    for value in values {
        if *value == 0 {
            continue;
        }
        total += *value;
        if flag {
            break;
        }
    }
    let closure = || {
        if flag {
            return 1;
        }
        2
    };
    total += closure();
    total = total + 1;
    total
}

fn main() {
    let mut total = 0;
    total += 1;
    for _ in 0..3 {
        continue;
    }
    println!(\"{total}\");
}
";
        let findings = analyze_text(source);
        let flow = findings_for(&findings, RULE_LINEAR_CONTROL_FLOW);
        assert_eq!(flow.len(), 5);
        assert!(flow.iter().all(|finding| !finding.fixable));
        let messages: Vec<&str> = flow.iter().map(|finding| finding.finding.message.as_str()).collect();
        assert!(messages.iter().any(|message| message.contains("continue")));
        assert!(messages.iter().any(|message| message.contains("break")));
        assert!(messages.iter().any(|message| message.contains("`+=`")));
        assert!(messages.iter().any(|message| message.contains("return")));
    }

    #[test]
    fn reports_top_level_free_functions_only() {
        let source = "\
fn helper() {}

fn main() {}

struct Loader;

impl Loader {
    fn load() {}
}

mod inner {
    fn nested_helper() {}
    fn main() {}
}

fn outer() {
    fn local_helper() {}
    local_helper();
}
";
        let findings = analyze_text(source);
        let functions = findings_for(&findings, RULE_FUNCTION_ORGANIZATION);
        let names: Vec<&str> = functions.iter().map(|finding| &source[finding.finding.span.start..finding.finding.span.end]).collect();
        assert_eq!(names, vec!["helper", "nested_helper", "outer"]);
    }

    #[test]
    fn reports_cjk_string_literals_only_in_literals() {
        let source = "\
// 中文注释不扫描
/// 中文文档注释也不扫描
fn load() {
    let english = \"load failed\";
    let chinese = \"加载失败\";
    let escaped = \"\\u{4e00}\";
    let _ = (english, chinese, escaped);
}
";
        let findings = analyze_text(source);
        let english = findings_for(&findings, RULE_ENGLISH_SOURCE);
        assert_eq!(english.len(), 2);
        let spans: Vec<&str> = english.iter().map(|finding| &source[finding.finding.span.start..finding.finding.span.end]).collect();
        assert_eq!(spans, vec!["\"加载失败\"", "\"\\u{4e00}\""]);
    }

    #[test]
    fn reports_serde_containers_without_rename_all() {
        let source = "\
#[derive(serde::Serialize)]
struct UserInfo {
    user_name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = \"camelCase\")]
struct Configured {
    user_name: String,
}

#[derive(Deserialize)]
enum Status {
    InProgress,
    AllGood,
}

#[derive(Clone)]
struct Ignored {
    user_name: String,
}

#[derive(Serialize)]
struct Tuple(u8);

#[derive(Serialize)]
struct Unit;

#[derive(Serialize)]
struct Simple {
    name: String,
}
";
        let findings = analyze_text(source);
        let serde = findings_for(&findings, RULE_SERDE_CAMEL_CASE);
        assert_eq!(serde.len(), 2);
        for finding in &serde {
            assert!(finding.finding.message.contains("#[serde(rename_all = \"camelCase\")]"));
            assert!(!finding.fixable);
        }
        let names: Vec<&str> = serde.iter().map(|finding| &source[finding.finding.span.start..finding.finding.span.end]).collect();
        assert_eq!(names, vec!["UserInfo", "Status"]);
    }

    #[test]
    fn reports_zero_source_tests() {
        let source = "\
#[test]
fn unit() {}

#[tokio::test]
async fn async_unit() {}

#[cfg(test)]
mod tests {}

#[cfg(feature = \"test\")]
mod enabled {}

#[allow(dead_code)]
fn helper() {}
";
        let findings = analyze_text(source);
        let tests = findings_for(&findings, RULE_ZERO_SOURCE_TESTS);
        assert_eq!(tests.len(), 3);
        assert!(tests.iter().all(|finding| finding.finding.rule == "rs-source"));
        let spans: Vec<&str> = tests.iter().map(|finding| &source[finding.finding.span.start..finding.finding.span.end]).collect();
        assert_eq!(spans, vec!["#[test]", "#[tokio::test]", "#[cfg(test)]"]);
    }

    #[test]
    fn reports_parse_errors() {
        let error = analyze(Path::new("broken.rs"), "fn broken( {").expect_err("invalid rust should fail");
        let message = error.to_string();
        assert!(message.contains("broken.rs"));
        assert!(message.contains("could not parse rust source"));
    }
}
