//! `UPDATE` / `DELETE` 头部：目标与简洁 CTE 前缀的同行版式。

#[oh_my_lint_macros::clause_rules(applies_to = "UPDATE and DELETE headers")]
pub(crate) enum DmlHeaderEdit {
    #[rule(
        code = "inline-dml-target",
        description = "Keep the UPDATE or DELETE FROM target inline",
        trigger = "Rendering the UPDATE or DELETE FROM header changes the target or the whitespace joining it to the keyword.",
        layout = "Keep the target on the keyword line and collapse extra whitespace within the header.",
        rationale = "The action and its target read as a single unit.",
        before = "update  t set a = 1;",
        after = "update t set a = 1;"
    )]
    InlineTarget,
    #[rule(
        code = "inline-delete-cte-prefix",
        description = "Keep a simple DELETE's WITH definitions inline",
        trigger = "A DELETE is eligible for inline CTE rendering and the WITH prefix itself changes.",
        layout = "Keep the WITH definitions on the WITH line, independently of the boundary before DELETE.",
        rationale = "Simple CTE definitions can be read without line breaks.",
        before = "with\nx as (select 1) delete from t;",
        after = "with x as (select 1) delete from t;"
    )]
    InlineDeleteCte,
}
