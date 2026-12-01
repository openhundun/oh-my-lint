# SQL 策略化重构路线图

目标：把当前“通用 checker + fix 文本手术”的 DQL 实现，收敛为“每个子句自己描述输入/输出模式”的策略式布局器；`check` 与 `fix` 共用同一棵布局树，消除两者行为漂移。DDL/DML 已经是整句 layout，主要做拆分和接口收敛。

本文件是长期规划与 todo 清单；具体规则判据仍以 `oh-my-lint rules --json` 列出的编码和 `oh-my-lint explain <rule-or-code>` 的说明为准。

## 基线

| 项目                | 基线                                                      |
| ------------------- | --------------------------------------------------------- |
| 起始提交            | `13b0f45`                                                 |
| 单元测试            | `cargo test -p oh-my-lint-lib --lib`：212 passed          |
| DDL/DML fixture     | 7 个，`check` 全绿                                        |
| 公司脚本            | 188 文件，`188 blocks, 0 findings`                        |
| PostgreSQL 白名单   | 见 `public/whitelist.json`（仅声明式 SQL）                |
| sqlfluff PostgreSQL | 146 文件（仅声明式 SQL），作为 smoke/幂等语料，不要求全绿 |

## 设计约束

1. **公共 API 不变**：`sql::check`、`sql::check_with`、`sql::format`、`sql::format_with` 继续作为测试与 CLI 的契约。
2. **core 与方言分离**：`lexer`、`token`、`splitter`、`astmap`、`parse`、关键字分类是方言无关核心，放在 `sql/core`；Postgres 房规放在 `sql/postgresql`。
3. **单一 renderer**：子句模块输出带 span 的布局文本；`check` 比较原文与规范输出，`fix` 替换差异区间。迁移完成前旧 `checker/fix` 作为 fallback。
4. **子句递归**：语句模块只负责自身骨架；子查询、函数实参、`case`、`values` 等交给子节点 renderer，按 `Input`/`Output` 枚举显式传递上下文。
5. **文本树优先**：从 sqlparser AST 只取结构与 span，不直接用 AST 重建 SQL；保留原始字面量、引号和不可解析语句字节。
6. **文件层最后做**：跨语句的分组、排序、对齐、注释归并只放 `file/`；子句模块永远不跨语句。
7. **token 规则保持单层**：大小写、空格、运算符、类型别名规则不能拆到各个关键字模块，否则风格会漂移。
8. **不引入行宽**：所有断行仅按语法/词法结构判定。

## 目标目录

```text
sql/
├── mod.rs                    # 公共 check / format；语句切分与派发
├── core/                     # dialect-neutral
│   ├── lexer.rs
│   ├── token.rs
│   ├── splitter.rs
│   ├── astmap.rs
│   ├── parse.rs
│   ├── keywords.rs
│   ├── layout.rs             # Mode / Ctx / Rendered / span
│   └── dispatch.rs
├── postgresql/
│   ├── dql/
│   │   ├── mod.rs
│   │   ├── select.rs / from.rs / where.rs
│   │   ├── group_by.rs / having.rs / order_by.rs
│   │   ├── join.rs / on.rs
│   │   ├── with.rs / values.rs
│   │   ├── in.rs / between_and.rs
│   │   └── over.rs / filter.rs / case.rs
│   ├── dml/
│   │   ├── insert.rs / update.rs / delete.rs
│   │   └── using.rs / on_conflict.rs
│   ├── ddl/
│   │   ├── create_table.rs / create_index.rs
│   │   ├── alter_table.rs / comment_on.rs
│   │   └── create_view.rs
│   └── file/
│       ├── reorder.rs
│       ├── realign.rs
│       └── remerge.rs
└── mysql/                    # 规则真正分化后再建，不提前放空目录
```

## 性能基线

| 场景                            |         重构后 | 说明                                                 |
| ------------------------------- | -------------: | ---------------------------------------------------- |
| 公司 188 文件 / 2.33 MB `check` | 123s → **66s** | check=render-diff 后单次渲染；空 findings 仍跳过 fix |
| 204 KB 单文件                   |          8.77s | 大文件仍受多次 parse/tokenize 影响                   |
| 21 KB 单文件                    |          2.00s | 小文件固定开销明显                                   |
| 212 单测                        |          0.67s | 行为测试不是性能门禁                                 |

后续性能工作：fix 批处理、parse/token 缓存、文件级并行；详见评估报告。

## 子句输入/输出

每个子句模块自带上下文枚举，由 `dql::dispatch` 穷尽匹配。以 `values` 为样板：

```rust
enum ValuesInput {
    ForceInline,
    ForceExline,
    CtxInsert,
    CtxSubquery,
}

enum ValuesOutput {
    Inline { text: String, span: Span },
    Exline { lines: Vec<String>, span: Span },
}
```

布局树节点保留源 span；`check` 依据节点期望输出与原文的差异生成 finding，`fix` 直接替换节点 span。这样 check/fix 不再各写一套判断。

## 阶段与验收

### P0 基线与规划

- [x] 记录本文件与 todo 清单
- [x] 固定起始提交、测试数、公司语料结果
- 验收：后续每个阶段都以同一组门禁对比

### P1 核心抽取（零行为变化）

- [x] `lexer` / `token` / `splitter` / `astmap` / `parse` 迁入 `sql/core`
- [x] `is_function_name` 与结构关键字表迁入 `core/keywords`
- [x] `sql/mod.rs` 保留兼容导出，公共 API 不变
- [x] 现有测试只允许改 `use` 路径，不允许改断言
- 验收：212 tests 全绿；公司脚本 188/0；`format` 输出与基线逐字节一致

### P2 `values` 垂直切片

- [x] `values` 显式拆成 `ValuesInput` / `ValuesOutput`
- [x] 覆盖 insert values、派生表 values、单行/多行、`on conflict`
- [x] 旧 `values::format` 保留为 adapter
- 验收：现有 values 测试、公司文件、DDL/DML fixture 全绿

### P3 DQL 子句接入

- [x] `select` / `from` / `where` / `group by` / `having` / `order by` 独立文件
- [x] `join` 独立文件；`on` 复用条件/join 版式；`in` / `between` 由表达式与 token 策略处理
- [x] `with` / 集合运算 / `case` / `rollup` 独立文件
- [x] `over` / `filter` 保留在 `expr` / token 策略中：它们是函数修饰符，不是独立子句布局，不强行拆文件
- [x] 嵌套子查询与函数实参递归拆入 `subquery` / `function`
- [x] 旧 checker/fix 保留 fallback；DQL 结构逻辑已收敛到 `postgresql/dql`
- 验收：DQL 行为测试、7 fixture、公司语料无回归；`format` 幂等

### P4 DML 拆分

- [x] `insert` / `update` / `delete` / `explain` 拆入 `postgresql/dml`
- [x] `using` 归入 delete；`on conflict` 归入 `dml/on_conflict`
- [x] CTE 经 `format_cte_prefix` 复用 DQL 版式
- [x] DML 测试与公司语料回归

### P5 DDL 拆分

- [x] `create table` 独立；`create index` / `alter table` / CTAS 共享 `misc` 的 token/空格策略；`comment on` 在 `file/realign`
    - 不再把 `misc` 拆成三个薄文件：三者共用 `inline`/`space_parens`/`depth_zero_word`，强行拆会复制或暴露内部 helper
- [x] 列对齐、约束排序、同表 DDL 分组保持
- [x] DDL/DML fixture 与 PG 白名单不新增 findings

### P6 文件层收起

- [x] `groups` → `file/reorder`
- [x] `comments` 的 `comment on` 对齐 → `file/realign`
- [x] pg_dump 不透明区间保持
- [x] 全量 fix 幂等（`no changes`）
- 验收：公司脚本 188/0；全量 fix 幂等

### P7 旧引擎清理

- [x] 删除 check 侧旧分支；DQL `checker/fix` 仅作为 `format_statement` 内部 planner/renderer，不再存在第二条检查路径
- [x] `check` 统一为 render-diff：逐语句比较 `format_statement`
- [x] 删除已无调用的内部测试与 helper（调试测试、`statement_rest` 等）
- 验收：`check(format(sql))` 为空；`format(format(sql)) == format(sql)`；测试与语料门禁全绿；PG 白名单残 2 findings

## 测试与语料门禁

每个阶段至少运行：

```sh
cargo fmt --all
cargo test -p oh-my-lint-lib --lib
cargo clippy --workspace --all-targets -- -D warnings
git diff --check
```

涉及公司语料时：

```sh
./target/release/oh-my-lint check --statistics --dialect postgres /opt/code/openhundun-workspace/.agents/__code__/company-sql
./target/release/oh-my-lint fix --write --dialect postgres /opt/code/openhundun-workspace/.agents/__code__/company-sql
```

语料分层：

1. **精确门禁**：7 个 DDL/DML fixture + 行为测试的精确字符串。
2. **差分门禁**：公司 188 文件与 PG 白名单；只允许 findings 减少，不允许新增。
3. **smoke 门禁**：146 个 sqlfluff PG 文件；格式幂等、不可解析语句逐字节保留、无 panic。

## 风险与回退

- DQL 是唯一真正的重写区；DDL/DML 以移动和拆分为主。
- `astmap` 目前只有 Query span；子句级 span 是 P1/P3 的主要基础工作。
- 旧 `checker/fix` 作为 renderer 内部 planner/renderer 保留；check 已不再走独立违规检测路径。
- 文件层重排风险最高，必须最后接入并有公司语料差分。
- PostgreSQL 白名单曾在 `collate.sql` 留下两条布局诊断。P10 已验证对应的最小样例；历史快照已移除，当前白名单见 `public/whitelist.json`。

## 进度

| 阶段                      | 状态 | 提交 | 备注                                                                                           |
| ------------------------- | ---- | ---- | ---------------------------------------------------------------------------------------------- |
| P0 基线与规划             | done | —    | 本文件                                                                                         |
| P1 核心抽取               | done | —    | `core/` 已抽出，212 tests / 公司 188/0                                                         |
| P2 values                 | done | —    | `ValuesInput` / `ValuesOutput` + adapter                                                       |
| P3 DQL                    | done | —    | 子句/递归已拆；over/filter 保留在表达式策略                                                    |
| P4 DML                    | done | —    | insert/update/delete/explain + on conflict                                                     |
| P5 DDL                    | done | —    | create_table/misc/realign；白名单 2 findings（基线 57）                                        |
| P6 file                   | done | —    | reorder/comments/realign；fix 无 changes                                                       |
| P7 清理                   | done | —    | check=render-diff；旧 check 分支删除；215 tests                                                |
| P8 条件块                 | done | —    | Break 整块加括号；where/having/on/DML/CHECK 共用；SET/ADD COLUMN 对齐；261 tests；公司 0；PG 2 |
| P9.1 条件策略编码         | done | —    | `WHERE` / `HAVING` / `JOIN ON` 共用决策、渲染、归因与说明；不引入规则开关                      |
| P9.2 SELECT 投影策略编码  | done | —    | 投影列表共用有序策略、归因与说明                                                               |
| P9.3 FROM / JOIN 策略编码 | done | —    | `FROM` 来源列表与显式 `JOIN` 版式共用策略、归因与说明；逗号改写仍按原版式生效                  |
| P9.4 其余 SQL 规则        | done | —    | 查询、DML、DDL、token 和文件编辑均可按 ID 查说明；保留原版式与检查边界                         |
| P10 SQL 健壮性与 CLI 体验 | done | —    | UTF-8、嵌套 `VALUES`、递归 CTE、`EXPLAIN VALUES` 与 stdin 过滤器的定向回归                     |

## P8 条件块

- `where` / `having` / `on` 使用同一个 `where` 条件解析器；断行时整块加 `(` / `)`，锚点放在块内，闭括号回关键字缩进。
- 内联条件不保留结构化外层括号；`ON (a = b)` 这类单条件包裹会被解开。
- DML 的 `where` 复用同一渲染；CTAS 的简单判定会先解开结构化外层括号，避免把条件块重新压回一行。
- `on` 从 `join_starts` 之后的第一个深度 0 `on` 取正文，遇到下一个 join 或顶层逗号截止。
- CTE 字段列表判定要求 `as` 后紧跟 `(`，避免 `with` 查询里的 `round(...) as alias` 被误判成 CTE 列而加空格。
- `over (...)` 内的 `case` 强制内联，窗口整体仍按简单表达式处理；窗口外的独立 `case` 继续按分支复杂度展开。
- 子查询只按 `is_simple` 判定是否内联，不再额外按子句数量强制断行；`select` / `from` / `where` 三个简单子句也保持一行。
- 任意嵌套查询或条件布尔组都会使父级退出 simple；条件里任意层级的布尔组都会触发外层断行，避免 q07/q85/q88 这类嵌套条件被压成一行。
- `update ... set ... where ... is distinct from ...` 中的 `from` 不再被误判为 FROM 子句，`where` 能正常进入条件块。
- 派生单行 `(values (...))` 也按 M3 展开：`values` 在左括号下一行，闭括号回左缩进；`check` 与 `fix` 共用同一 values 渲染。
- `insert ... values (...)` 元组内的派生 `values` 保持单行，只规范括号内空白，避免与元组不折行规则互相振荡。
- `insert ... select ... on conflict` 先渲染 select 查询体，再单独追加 `on conflict`，避免整条语句因 DQL 无法解析而回退原样。
- `is [not] distinct from` 不再被 `clause_spans` 当作 FROM 子句；条件元素像 `between ... and` 一样整体加括号。
- DML 的复杂 CTE 使用保留式回退：DQL 无法稳定渲染时，至少保证 `with`、CTE 定义和主语句分行。
- psql 元命令支持行内 `; \gexec` 与语句前导 `\c`：切分时只抹掉元命令本身，后续 `create table` 不再被整段吞掉。
- 断行模式下要求元素正文从换行开始；`select m.id ...` 这种把首元素留在关键字行、后续列对齐的旧版式会被识别并重排为 `select` 独行、元素 +4。
- CTE 分隔符 `),` 后的下一个 CTE 名必须另起一行；`with` 检查新增 `with-separator` 违规与修复。
- DML `from`/`using` 的单元素派生表若子查询非简单，按 DQL 子查询版式展开；不再把 `select ... order by ...` 压回表别名一行。
- 多行 `insert ... values` 的 `values` 独立成行、与 `insert into` 头同缩进，元组与 `values` 同缩进；单行仍保持 `insert ... values (...)` 同行。
- 多行 `values` 元组按列左对齐，列宽用 Unicode display width（ASCII 1、CJK 2）；末列补空格，右括号对齐。
- `on conflict ... do update set` 保持同一行，赋值逐行 +4；`where`/`returning` 回语句缩进。单个 `values` 元组的元组换行会并回 `values` 行。
- `comment on` 的 `is` 与值并回一行，连续块按前缀对齐；`check` 现在也覆盖 comment 块对齐；支持 `table`/`column`/`index` 等对象。
- UPDATE `set` 断行时按 `=` 对齐；ALTER TABLE 多条 `add column` 按列名、类型、其余约束对齐。
- 单 CTE 且正文简单时 `with <名称> as (<子查询>)` 与 `with` 同行；多个或非简单 CTE 仍截断为 `with` 独占一行。
- JSON 提取 `->`/`->>` 两侧紧贴操作数。
- complex `check` 正文按 `where` 条件块渲染：`check (` 后换行、内容 +4、`)` 回约束缩进；简单的 `check` 保持单行。
- `coalesce`/`nullif` 的 JSON `->`/`->>` 提取视为简单操作数，避免嵌套条件组被误判为复杂而强制断行。
- tokenizer 遇到 `DO $$ ... $$` 等正文会整段回退；fallback mask 现在扫描字符串、美元引用和注释，只保留 SQL 分号，DO 块不再吞掉后续语句。

## P9 可枚举策略

- 每个 `#[rule(...)]` 声明英文 kebab-case ID、判据说明、版式、理由和示例。互斥策略另外声明 `when` / `output`，由 `#[clause_rules]` 按顺序选择；独立编辑在实际修改点引用规则，不增加选择器。两者都生成供 `check`、`fix`、`rules --json` 和 `explain` 使用的同一份元数据。
- 新行为优先挂在有明确职责的类型上：例如 `ConditionStrategy` 选版式，`ConditionLayout` 规划和渲染，`ConditionBody` 判断合规。只为命名不空造结构体，不批量搬迁无关函数。
- 覆盖剩余查询子句、子查询和表达式、DML/DDL、token 及文件级编辑。归因使用原文锚点，忽略父级重建或后续阶段恢复的临时修改；解析门禁和输出复验不变。`sql-break` 保持为规则族，不增加开关或扩大 `check` 的覆盖范围。

## P10 sqlparser 兼容边界

- Cargo 通过 git 依赖消费 `icefery/datafusion-sqlparser-rs` 的 `custom` 分支。该分支从 Apache `main` 出发，按语料需要集成尚未合并的补丁。PR [#3074](https://github.com/apache/datafusion-sqlparser-rs/pull/3074) 补齐 `VALUES`/`VALUE` 关键字范围，关联 [#1548](https://github.com/apache/datafusion-sqlparser-rs/issues/1548)；PR [#3040](https://github.com/apache/datafusion-sqlparser-rs/pull/3040) 支持 PostgreSQL `CREATE STATISTICS`。`core/parse.rs` 负责逐语句解析门禁，`core/lexer.rs` 把字符列换成原文字节偏移，`core/astmap.rs` 补齐布局所需的词法边界。`core/splitter.rs` 负责保留 psql 元命令和 `COPY` 数据区间。
- `dql/values.rs` 和 `postgresql/dml/explain.rs` 直接使用 `Values::span()`，不再从首行括号回溯关键字；以 `VALUES` 开头的集合运算嵌套块因此与 `SELECT` 分支一样按查询块展开。投稿合并后把 `custom` rebase 到 Apache `main`，采用上游实现并移除对应补丁。
- PostgreSQL 语法缺口以 `custom` 为准逐项验证；每项可用最小 SQL 独立报告。被拒绝的语句正文继续按 R34 保留。
- `custom` 的 `990f8ffc` 支持 `ALTER TABLE` 和 `ALTER MATERIALIZED VIEW` 的命名列 `SET STATISTICS`。146 个 SQLFluff PostgreSQL 样例中，整文件可解析的从 73 增至 74。`create_statistics.sql` 的 3 条语句全部通过，`alter_materialized_view.sql` 新增 2 条可解析语句。

## P11 识别状态与语料门禁（proposed）

背景：首次使用 `custom` 的直接解析扫描覆盖 `public/sqlfluff/postgres` 的 146 个文件，其中 73 个含解析失败的语句；`check`/`fix` 仍可能返回 0 或空 diff。另有一条已复现的 `CREATE RULE ... DO INSTEAD UPDATE` 误判：会应用 `layout-on-conflict-update-set` 并删掉目标表。

目标：让“已解析 / 已跳过 / 解析失败”成为可观察状态，把边界内 parser gap 显式列入白名单，并保证不会在不认识的语句上下文里做破坏性 token 编辑；不扩大 parser 或版式覆盖。

约束：

- 默认 `check`/`fix` 的退出语义先保持不变，新增字段和 `--strict-parse` 作为可选门禁；避免现有语料和调用方突然变红。
- 不重新引入边界外对象；白名单仍只列声明式 DDL/DML/DQL。
- 不借本次重构扩大 layout 规则、不批量补这 73 个 parser gap、不改变现有版式。
- 解析失败仍按 R34 保留字节；但必须能被报告，不能继续伪装成零 finding。

步骤：

1. **暴露解析状态**：`check --json` 与 `fix --json` 的 summary 增加 `parsed`、`skipped`、`parse_errors`（或等价字段）；`--strict-parse` 在存在解析失败时返回非零。`alter_materialized_view.sql` 应报告 skipped，而不是看起来全绿。
2. **白名单 schema v2**：在 `public/whitelist.json` 增加 `known_parser_failures[]`，每项记录 `file`、`error`、`upstream`（issue/PR 链接，可为空）和原因；校验脚本/测试同时检查 `files` 与磁盘一致，并要求每个实际解析失败文件都有显式记录。
3. **安全跳过**：为 `CreateRule` / `DO INSTEAD UPDATE` 加语句族保护，禁止把其中的 `UPDATE ... SET` 当成 `ON CONFLICT DO UPDATE SET`；对没有可靠 AST 上下文的 `Other` 语句只做保守 token 规则或整句跳过。补 `create rule` 回归。
4. **语料门禁**：smoke 只跑已解析文件；known parser failures 单独统计；CI 使用白名单校验和 `--strict-parse` 的显式范围，避免把 skipped 计入格式化成功。

验收：

- `alter_materialized_view.sql`：`check` 结果包含 skipped；`--strict-parse` 非零；不再出现“0 finding 即通过”。
- `CREATE RULE ... DO INSTEAD UPDATE customers SET ...`：格式化前后不再丢失 `customers`；可解析时保持字节/语义，否则整句跳过并报告。
- 白名单缺文件、多文件或未登记 parser failure 时校验失败。
- 7 个 DDL/DML golden fixture 仍为零 findings；现有测试通过，并新增 parse-status 与 `CREATE RULE` 回归。

非目标：不把这 73 个 parser gap 全部补齐；不恢复边界外语料；不改变空白、缩进、换行等现有版式；不在本次重构中更换 sqlparser 版本。

## P12 一文件一语法与函数进类型（第一轮）

原则：

- 语法目录 `postgresql/{ddl,dml,dql}/` 下一个文件只放一条语句或一个子句，连同它的 `#[clause_rules]` 枚举、解析/版式结构体、`impl` 和测试；文件名就是语法名；不再有 `misc`、`changes`、`util` 这类看不出语法的文件；
- 语法文件里的顶层 `fn` 只保留该文件唯一的对外入口，且仅当文件里没有合适的宿主类型；其余都是同文件类型的关联函数。只有一个调用点且不超过 8 行的小函数直接内联；同一目录多条语句共用的项目放该目录的 `mod.rs`；
- 规则枚举的名称、顺序、code 和文案逐字不动；`rules --json` 在重构前后必须逐字节一致。

第一轮落地：

- DDL：`ddl/misc.rs` 拆成 `create_index.rs`、`alter_table.rs`、`create_table_as.rs`；`LayoutKind` 文本探测删除，`sql/mod.rs::layout` 直接按 `StatementKind` 派发；三条语句共用的关键字括号间距归 `ddl::KeywordParens`，语句归一化归 `ddl::DdlStatement`；
- DML：`dml/mod.rs` 拆出 `cte.rs`、`header.rs`、`sources.rs`、`returning.rs`；`layout_delete`、`layout_update`、`layout_insert`、`layout_explain` 和 on-conflict 系列函数挂到各自的策略类型；
- DQL：`clause_changes.rs` 拆成 `clause_rule.rs`、`clause_decision.rs`、`clause_site.rs`；`list.rs` 并入 `fix.rs`；子句文件的 `check` / `render` / `mode` / `plan` 入口挂到策略枚举（`SetEdit::check`、`CaseStrategy::render` 等）；
- 验证：319 + 5 测试通过，`public` 语料 `check` 0 findings 且 `fix --dry-run` 无变化，`rules --json` 与重构前逐字节一致。

第二轮候选，按风险从低到高：

1. 跨目录重复的 token 与空白小工具（各文件各有一份 `collapse`、`token_end`、`word`、`is_ident`、`punct`、`matching_paren`、`previous_non_ws`、`next_non_ws`）收进 `core/lexer`；`dql/util.rs` 与 `dml/mod.rs` 剩下的共享 helper 一并处理；
2. `dml/mod.rs::render_where` 并入 `dql/where.rs` 的 `ConditionLayout`，`separator(mode)` 改成 `Mode` 的方法；
3. `ddl/create_table.rs`（2038 行，约 50 个顶层函数）按列定义、表约束、CHECK、EXCLUDE、表属性拆分内部结构；
4. `core/token.rs`（21 条 token 规则，76 个顶层函数）一条规则一个文件；
5. `dql/values.rs`、`file/reorder.rs`、`sql/mod.rs` 的编排函数进类型。

当前边界：`sql/core/**` 的纯文本工具和 `expr` 的决策函数（被 `#[rule(when = ...)]` 按路径引用）保持自由函数；`#[cfg(test)]` 的测试辅助函数不计入。
