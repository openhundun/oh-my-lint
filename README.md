# oh-my-lint

## what

按项目规则检查 SQL, Shell, Python, Dockerfile, Java, Rust, Markdown, TypeScript 与 Kubernetes YAML, 并提供局部修复的命令行工具; `check` 报告问题, `fix` 只修复受影响的语法块, `fmt --stdin` 格式化整段文本但不写回文件;

`--dialect` 为 SQL 选择 `postgres`, `mysql`, `duckdb` 或 `hive`, 为 Shell 选择 `bash` 或 `zsh`; Python, Dockerfile, Java, Rust, Markdown, TypeScript 与 kubectl 不使用方言;

`--format-mode conservative|best-effort` (默认 `best-effort`) 控制 SQL 输入的回退策略: `conservative` 跳过没有显式布局策略的语句并保留原文, 不报告对应诊断; `best-effort` 对没有显式策略的语句使用 token 规范化回退;

Python 插件 (`oh-my-lint-lib-py`) 接管 `.py`, `.pyi` 与 `pyproject.toml`: `.py`/`.pyi` 使用与 Ruff 同源的 parser 执行 25 条源码规则 (全部 check-only), 格式化由 `ruff format` 负责并需要本机可用的 `ruff`; `pyproject.toml` 执行规范 TOML 布局, PEP 508 依赖书写形式归一化与 `requires-python` 归一化, 并支持 `--normalize-versions` 的 PEP 440 安全尾零收缩, 不依赖 Ruff; Ruff lint/fix 继续在外部工作流按项目配置单独运行;

Dockerfile 初版由 `tree-sitter-containerfile` 解析, 共 2 规则族 5 条规则, 全部为 check-only; 其中 `dockerfile-run-layout` 要求多行 shell-form RUN 的首个物理行只写 RUN 与可选 `--` flags 并以 `\` 结尾, RUN 内命令布局仍交给 Shell 层, 单行 RUN 与内联 heredoc 命令头保持不变; 文件发现只接收 `Dockerfile` 与 `*.dockerfile`, 支持 `--lang dockerfile`, `fmt` 暂不支持 Dockerfile;

Java 插件 (`oh-my-lint-lib-java`) 接管 `.java`: 由 `tree-sitter-java` 解析; `java-imports` 的 `java-imports-qualified` 报告通配符 import; `java-style` 的 `java-lombok-annotation-order` 与 `java-var-keyword` 报告注解顺序与 Lombok `val`; `java-test-layout` 的 `java-test-source-layout` 在显式 `--range` 选定的测试方法范围内报告注释和空行, `fix --range` 可删除归属范围内测试方法的注释与函数内部空行; Java 注释折行由 core `comment-wrap` 检查, `fix` 可合并不带代码围栏的行注释折行; `fmt --stdin --lang java` 暂不支持, Java 源代码格式化继续由 Prettier + `prettier-plugin-java` 负责;

Rust 插件 (`oh-my-lint-lib-rs`) 接管 `.rs`, `Cargo.toml` 与 Rust 工具链配置 (`rustfmt.toml`/`.rustfmt.toml`, `clippy.toml`/`.clippy.toml`, `rust-toolchain.toml`/`rust-toolchain`, `.cargo/config.toml`): `.rs` 由 syn 解析并执行 `rs-source` 规则 (仅 `rs-match-arm-order` 对相邻简单臂提供安全交换, 其余 check-only), `fmt --stdin` 委托 `rustfmt`; `Cargo.toml` 始终执行点键展开、依赖条目内联表、规范 TOML 布局与 cargo-sort 排序 (依赖键、嵌套依赖表、workspace members/exclude 数组和顶层 Cargo 表顺序), `--features`/`--default-features`/`--normalize-versions`/`--workspace` 显式启用对应 `rs-cargo-*` 规则, 工具链配置执行 `rs-toolchain-config-format`;

Markdown 插件 (`oh-my-lint-lib-md`) 接管 `.md`: 上游 Prettier 仍是 Markdown 的 formatter, `oh-my-lint` 只补充 Prettier 无法提供的 `md-spacing` 与 `md-code-fence` 规则族; `md-spacing` 包含 `md-cjk-latin-spacing` (在直接相邻的 CJK 与拉丁字符之间插入半角空格) 与 `md-inline-code-spacing` (在行内代码与相邻 CJK/拉丁文本或另一段行内代码之间插入半角空格); `md-code-fence` 的 `md-code-fence-lang` 将围栏代码块首个语言 token 的完整语言名替换为短扩展名 (`markdown -> md`, `bash`/`shell -> sh`, `javascript -> js`, `python -> py`, `rust -> rs`, `typescript -> ts`, 大小写不敏感), 保留 fence 标记, 缩进, 首个 token 后的属性与空/未知语言; 代码块内容, 行内代码内容, HTML, front matter, 图片与 URL 等边界保持原样; `check` 报告可修复位置, `fix` 与 `fmt --stdin --lang md` 应用安全的空格插入与语言别名替换并保持幂等, 不调用 Prettier 或其它外部工具; 文件发现只接收 `.md`, 支持 `--lang md`; `fix` 及 `fix --stdin` 支持 `--range` 局部修复 (空格插入需严格位于区间内部, 语言别名替换需完整 token 位于区间内部), 不触碰范围外 diff; Markdown 输入拒绝 `--dialect`;

TypeScript 插件 (`oh-my-lint-lib-ts`) 接管 `.ts`, `.tsx`, `.mts` 与 `.cts`, `.d.ts` 保持注释检查: 由 tree-sitter-typescript 解析; `ts-structure` 的 `ts-no-top-level-functions` 报告 `main` 之外的顶层函数 (warning, check-only); `ts-object-keys` 的 `ts-object-key-consistency` 在对象存在必须加引号的键时要求全部简单数据键写成 `["..."]`, 没有这种键时要求无引号, 只处理全部由 `key: value` 数据属性组成的对象 (跳过简写, 方法, 访问器, spread, 数字键, 动态计算键, 转义字符串与 `__proto__`), 支持安全修复; `fmt` 暂不支持 TypeScript;

Kubernetes YAML 插件 (`oh-my-lint-lib-kubectl`) 接管 `.yaml` 与 `.yml`, 由 tree-sitter-yaml 解析, 仅处理同时含 `apiVersion` 与 `kind` 的文档 (Service, Pod, Deployment, StatefulSet, DaemonSet, ReplicaSet, ReplicationController, Job, CronJob): `kubectl-flow` 的 `kubectl-flow-fields` 将 Service `spec.ports` 项, 容器 (`containers`/`initContainers`/`ephemeralContainers`) 的 `ports`/`env`/`volumeMounts` 项, 以及容器 `resources.limits`/`resources.requests` 映射中的简单平铺 block mapping 改为单行 flow mapping; `kubectl-order` 的 `kubectl-field-order` 按 kyaml `fieldSortOrder` 对映射键排序 (未知字段按字典序, 列表顺序保持, 含注释/锚点/标签/block scalar/内部空行的映射跳过); `kubectl-resources` 的 `kubectl-resource-quantity` 将 CPU 统一为整数 `m` (含 `1` -> `1000m`), 内存统一为整数 `Mi` (不再是 `Gi`), 小于 `1Mi` 或不能精确表示为整数 `Mi`/`m` 的值只报告; `kubectl-defaults` 的 `kubectl-port-protocol` 与 `kubectl-service-target-port` 在数组内全默认时省略, 有差异时全部显式; `kubectl-images` 的 `kubectl-image-reference` 对缺少显式 registry/namespace/repository 前缀的镜像只报告, `kubectl-image-tag` 为无 tag 且无 digest 的镜像补 `:latest`, `kubectl-image-pull-policy` 按 `:latest`/无 tag/digest 默认 `Always`/`IfNotPresent` 在容器列表内全显式或全省略; 非 Kubernetes 文档保持不变; `fix` 与 `fmt --stdin --lang kubectl` 按 quantity -> 镜像/默认字段 -> flow -> kyaml 字段顺序分阶段修复并保持幂等; 含内部注释或无法安全重写的映射跳过并保留原文; `fix` 拒绝 `--range`, kubectl 输入拒绝 `--dialect`;

`comment-wrap` 规则族由 core 提供, `check` 对每个已知注释语法的文件检查注释, 文档注释与 docstring 正文是否被硬折行 (`comment-hard-wrap`, error, check-only): 上一行没有句末标点而下一行续写即报告, 判定不依赖语言 parser, 所以 `check --comments` 可以直接检查不成文件的注释片段; 除 SQL, Shell, Python, Dockerfile, Java, Rust, Markdown, TypeScript 与 kubectl 外, C/C++, JS/JSX, Go, Kotlin, Swift, C#, TOML, Nix 与 HTML/XML 等文件也按注释语法进入 `check`;

## usage

```sh
# 检查文件或整个目录, 可混合传入
oh-my-lint check source
oh-my-lint check query.sql script/run.sh module.py --dialect mysql
oh-my-lint check Dockerfile app.dockerfile
oh-my-lint check pyproject.toml
oh-my-lint check README.md
oh-my-lint check app.ts
oh-my-lint check manifest.yaml

# 预览修复; 文件输入默认只预览, 只有 --write 写回文件
oh-my-lint fix source --dry-run --diff
oh-my-lint fix query.sql --write
oh-my-lint fix README.md --range 1:1-20:1 --write
oh-my-lint fix --stdin --lang md --range 1:1-20:1 < README.md
oh-my-lint fix manifest.yaml --write
oh-my-lint fmt --stdin --lang kubectl < manifest.yaml
oh-my-lint fmt --stdin --lang sql --format-mode conservative < query.sql

# 查询规则族与单条规则
oh-my-lint rules
oh-my-lint explain sql-break
oh-my-lint explain py-multiline-boundary
oh-my-lint explain dockerfile-image-tag
oh-my-lint explain rs-match-arm-order
oh-my-lint explain md-cjk-latin-spacing
oh-my-lint explain md-inline-code-spacing
oh-my-lint explain md-code-fence-lang
oh-my-lint explain ts-object-key-consistency
oh-my-lint explain ts-no-top-level-functions
oh-my-lint explain kubectl-flow-fields
oh-my-lint explain kubectl-field-order
oh-my-lint explain kubectl-resource-quantity
oh-my-lint explain kubectl-port-protocol
oh-my-lint explain kubectl-image-pull-policy
oh-my-lint explain comment-hard-wrap

# 检查注释折行: 整文件只看某个区间, 或直接传入注释片段
oh-my-lint check --comments src/lib.rs --range 12:1-40:1
oh-my-lint check --comments --stdin --stdin-filename src/lib.rs < snippet.rs
```

标准输入用 `--lang sql|sh|py|dockerfile|rs|md|ts|kubectl` 指定语言

```sh
oh-my-lint check --stdin --lang sql < query.sql
oh-my-lint fix --stdin --lang sql < query.sql > fixed.sql
oh-my-lint check --stdin --lang dockerfile < Dockerfile
oh-my-lint fmt --stdin --lang sh --dialect bash < script/run.sh
oh-my-lint fmt --stdin --lang py --stdin-filename module.py < module.py
oh-my-lint fmt --stdin --stdin-filename pyproject.toml --normalize-versions < pyproject.toml
oh-my-lint check --stdin --stdin-filename Cargo.toml --features --json < Cargo.toml
oh-my-lint fmt --stdin --lang rs --stdin-filename Cargo.toml < Cargo.toml
oh-my-lint check --stdin --lang md < README.md
oh-my-lint fix --stdin --lang md < README.md > fixed.md
oh-my-lint fmt --stdin --lang md < README.md
oh-my-lint check --stdin --lang ts < app.ts
oh-my-lint check --stdin --lang kubectl < manifest.yaml
```

- 省略 `--lang` 时, 从 `--stdin-filename` 推断语言
- 显式指定 `--lang` 时, 文件名用于诊断
- SQL 默认用 `postgres`
- Shell 按启动文件名或 shebang 推断方言, 无提示时用 Bash
- 显式 Shell 方言优先于文件名提示, 与 shebang 冲突时报告 `dialect conflict` 并退出 `2`
- `--dialect` 只作用于对应语言的输入, 有源码输入但没有匹配语言时退出 `2`; Python, Dockerfile, Rust, Markdown, TypeScript 与 kubectl 输入不接受 `--dialect`
- `--format-mode` 只作用于 SQL 输入, `check`, `fix` 与 `fmt` 均接受该开关; `conservative` 跳过没有已实现策略的语句, `best-effort` 使用 token 规范化回退
- Python 文件发现接收 `.py`, `.pyi` 与 basename 为 `pyproject.toml` 的文件; `.py`/`.pyi` 的 `fmt --stdin --lang py` 通过 `ruff format --stdin-filename <path> -` 输出格式化文本, 缺 `ruff` 或解析失败退出 `2`; `pyproject.toml` 使用自有 TOML 格式化, 不调用 Ruff
- Dockerfile 规则对 `check` 为 check-only, `fix --write` 不写回文件; `fmt --stdin --lang dockerfile` 或由 `.dockerfile` 推断时退出 `2` 并报告不支持
- TypeScript 文件发现接收 `.ts`, `.tsx`, `.mts` 与 `.cts` (`.d.ts` 只做注释检查); `check --stdin --lang ts` 报告 `ts-structure` / `ts-object-keys` 规则, `fix` 支持整文件与 `--stdin` 的对象键修复并输出剩余诊断, TypeScript 的 `fix` 拒绝 `--range`, `fmt --stdin --lang ts` 退出 `2` 并报告不支持; `rules` 与 `explain` 读取静态元数据
- kubectl 文件发现接收 `.yaml` 与 `.yml`; `check --stdin --lang kubectl` 报告 `kubectl-flow`, `kubectl-order`, `kubectl-resources`, `kubectl-defaults` 与 `kubectl-images` 规则族, 仅处理 Kubernetes 文档中的选定字段; `fix` 支持整文件与 `--stdin` 的分阶段安全修复, `fmt --stdin --lang kubectl` 输出格式化后的 YAML, `fix` 拒绝 `--range`; 非法 YAML 退出 `2`
- Rust 文件发现包含 `.rs`, `Cargo.toml`, `rustfmt.toml`/`.rustfmt.toml`, `clippy.toml`/`.clippy.toml`, `rust-toolchain.toml`/`rust-toolchain` 与 `.cargo/config.toml`; `fmt --stdin --lang rs` 对 `.rs` 调用 `rustfmt`, 对清单和工具链配置应用规范 TOML 布局
- `--features` 为成员依赖补 `features = []`; `--default-features` 联网查询 crates.io 默认特性; `--normalize-versions` 对 Cargo 收缩裸数字版本, 对 `pyproject.toml` 收缩语义等价的 PEP 440 版本尾零; `--workspace` 通过 `cargo metadata` 展开 Cargo.toml 输入的 workspace 成员; `--features`, `--default-features` 与 `--workspace` 只作用于 Cargo.toml 输入
- Rust 修复按整文件处理并拒绝 `--range`, Rust 输入拒绝 `--dialect`
- Markdown 文件发现只接收 `.md`; `check --stdin --lang md` 报告 `md-cjk-latin-spacing` / `md-inline-code-spacing` 插入位置与 `md-code-fence-lang` 语言别名替换位置, `fix` 与 `fmt --stdin --lang md` 插入缺失空格并替换围栏语言别名且不改变其它 Markdown 版式; `fix` 支持整文件与 `--range` 局部修复, `--range` 对空格只应用严格位于区间内部的插入点, 对围栏语言替换要求完整 token 位于区间内部, 范围外字节和 diff 块保持原样; 也可把单个片段直接传入 stdin (片段需按独立 Markdown 解析, 截断行内语法时优先传入完整文档并使用 `--range`); Markdown 输入拒绝 `--dialect`; `rules` 与 `explain md-cjk-latin-spacing` / `explain md-inline-code-spacing` / `explain md-code-fence-lang` 读取静态元数据, 不启动外部工具

`fix --stdin` 是过滤器: 默认把完整修复结果写到 stdout, 即使有改动也以 `0` 成功; 配合 `--dry-run`, `--diff` 或 `--json` 预览且有改动时退出 `1`; Python 源码与 Dockerfile 自有规则为 check-only, 有发现时保留原文并退出 `1`; `pyproject.toml`, Shell, Rust, Markdown, TypeScript 对象键与 kubectl 可修复规则按整文件输出候选修复; `fmt --stdin` 只输出格式化文本;

- `check` 始终附带 `comment-hard-wrap`; `--comments` 只检查注释折行并跳过语言 parser, 因此片段无需能被解析; `--range L:C-L:C` 只保留与区间相交的发现, 需要 `--stdin` 或单个文件; 生成文件与文件头部的许可声明不检查; Markdown 正文段落的折行不在该规则内

规则条目和修复边界用 `rules` 与 `explain <rule>` 查询;

退出码: `0` 成功, `1` 表示检查发现问题或有待应用的改动, `2` 表示参数, I/O, 外部工具或解析错误;

## build

本地与 CI 共用 `script/oh-my-lint.sh`; `job__check` 不带步骤时依次运行 `step__fmt`, `step__clippy`, `step__test`, `step__build`, `step__shell` 和 `step__smoke`;

```sh
bash script/oh-my-lint.sh job__check
```

常用的单独步骤; `step__shell` 读取 `target/release/oh-my-lint`, 需要先运行 `step__build`, 并安装 `shfmt` 与 `shellcheck`:

```sh
bash script/oh-my-lint.sh job__check step__build
bash script/oh-my-lint.sh job__check step__shell
bash script/oh-my-lint.sh job__check step__clippy
```
