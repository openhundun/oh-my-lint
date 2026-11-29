//! 文件级能力：同表 DDL 重排、注释对齐、空白收敛；子句模块不跨语句。

pub(crate) mod comments;
pub(crate) mod realign;
pub(crate) mod reorder;

#[oh_my_lint_macros::clause_rules(applies_to = "SQL files and statement blocks")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileRule {
    #[rule(
        code = "remove-sql-comments",
        description = "Remove SQL comments before formatting",
        trigger = "A SQL comment is outside the body of a statement that failed to parse.",
        layout = "Delete the comment, including its line when the comment is the only content on that line.",
        rationale = "Comment removal lets statement formatting operate on SQL while leaving unparseable statement bodies intact.",
        before = "-- heading\nselect 1;",
        after = "select 1;"
    )]
    RemoveSqlComments,
    #[rule(
        code = "collapse-blank-lines",
        description = "Collapse repeated blank lines outside statements",
        trigger = "A gap outside SQL statements contains consecutive blank lines, or the block ends with extra line breaks.",
        layout = "Keep at most one blank line in a gap and reduce trailing line breaks to a single newline without adding a missing final newline.",
        rationale = "Consistent separation makes statement boundaries easy to scan.",
        before = "select 1;\n\n\nselect 2;\n\n\n",
        after = "select 1;\n\nselect 2;\n"
    )]
    CollapseBlankLines,
    #[rule(
        code = "align-comment-on",
        description = "Align consecutive COMMENT ON statements",
        trigger = "A terminated block of supported COMMENT ON statements has uneven IS columns, splits IS from its value, or lacks the extra space after COMMENT ON TABLE.",
        layout = "Align IS across the block, using two spaces after COMMENT ON TABLE, and put each value after IS on the same line.",
        rationale = "Aligned values make related object descriptions easy to compare.",
        before = "comment on table t is\n    'table';\ncomment on column t.a is 'column';",
        after = "comment on table  t   is 'table';\ncomment on column t.a is 'column';"
    )]
    AlignCommentOn,
    #[rule(
        code = "group-table-ddl",
        description = "Group and order DDL for a table",
        trigger = "A CREATE TABLE statement is immediately followed by associated DDL in a different order or with extra spacing.",
        layout = "Follow the table definition with comments in column order, unique indexes, other indexes, table alterations, and sequence alterations, without intervening blank lines.",
        rationale = "An ordered group keeps the table definition and its associated changes together.",
        before = "create table t (a int);\n\ncreate index i on t (a);\n\ncomment on table t is 'table';",
        after = "create table t (a int);\ncomment on table  t is 'table';\ncreate index i on t (a);"
    )]
    GroupTableDdl,
    #[rule(
        code = "align-table-indexes",
        description = "Align named indexes within a table DDL group",
        trigger = "Named CREATE INDEX statements in one table DDL group have uneven index name, ON, or WHERE columns.",
        layout = "Pad the index name, ON, and WHERE columns to align with the corresponding columns in the group.",
        rationale = "Aligned index definitions are easier to compare within the table group.",
        before = "create table t (a int);\ncreate index i on t (a);\ncreate index long_name on t (a);",
        after = "create table t (a int);\ncreate index i         on t (a);\ncreate index long_name on t (a);"
    )]
    AlignTableIndexes,
}
