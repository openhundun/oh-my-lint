# oh-my-lint

## what

按项目规则检查 SQL, Shell 与 Python, 并提供局部修复的命令行工具; `check` 报告问题, `fix` 只修复受影响的语法块, `fmt --stdin` 格式化整段文本但不写回文件;

`--dialect` 为 SQL 选择 `postgres`, `mysql`, `duckdb` 或 `hive`, 为 Shell 选择 `bash` 或 `zsh`; Python 不使用方言;

Python 自有规则全部为 check-only, 使用与 Ruff 同源的 parser; 格式化由 `ruff format` 负责, 需要本机可用的 `ruff`; Ruff lint/fix 继续在外部工作流按项目配置单独运行;

## usage

```sh
# 检查文件或整个目录, 可混合传入
oh-my-lint check source
oh-my-lint check query.sql script/run.sh module.py --dialect mysql

# 预览修复; 文件输入默认只预览, 只有 --write 写回文件
oh-my-lint fix source --dry-run --diff
oh-my-lint fix query.sql --write

# 查询规则族与单条规则
oh-my-lint rules
oh-my-lint explain sql-break
oh-my-lint explain py-multiline-boundary
```

标准输入用 `--lang sql|sh|py` 指定语言

```sh
oh-my-lint check --stdin --lang sql < query.sql
oh-my-lint fix --stdin --lang sql < query.sql > fixed.sql
oh-my-lint fmt --stdin --lang sh --dialect bash < script/run.sh
oh-my-lint fmt --stdin --lang py --stdin-filename module.py < module.py
```

- 省略 `--lang` 时, 从 `--stdin-filename` 推断语言
- 显式指定 `--lang` 时, 文件名用于诊断
- SQL 默认用 `postgres`
- Shell 按启动文件名或 shebang 推断方言, 无提示时用 Bash
- 显式 Shell 方言优先于文件名提示, 与 shebang 冲突时报告 `dialect conflict` 并退出 `2`
- `--dialect` 只作用于对应语言的输入, 有源码输入但没有匹配语言时退出 `2`; Python 输入不接受 `--dialect`
- Python 文件发现只接收 `.py` 与 `.pyi`; `fmt --stdin --lang py` 通过 `ruff format --stdin-filename <path> -` 输出格式化文本, 缺 `ruff` 或解析失败退出 `2`

`fix --stdin` 是过滤器: 默认把完整修复结果写到 stdout, 即使有改动也以 `0` 成功; 配合 `--dry-run`, `--diff` 或 `--json` 预览且有改动时退出 `1`; Python 自有规则目前全部 check-only, 有发现时保留原文并退出 `1`; `fmt --stdin` 只输出格式化文本;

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
