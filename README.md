# oh-my-lint

## what

按项目规则检查 SQL 与 Shell, 并提供局部修复的命令行工具; `check` 报告问题, `fix` 只修复受影响的语法块, `fmt --stdin` 格式化整段文本但不写回文件;

`--dialect` 为 SQL 选择 `postgres`, `mysql`, `duckdb` 或 `hive`, 为 Shell 选择 `bash` 或 `zsh`

## usage

```sh
# 检查文件或整个目录, 可混合传入
oh-my-lint check source
oh-my-lint check query.sql script/run.sh --dialect mysql

# 预览修复; 文件输入默认只预览, 只有 --write 写回文件
oh-my-lint fix source --dry-run --diff
oh-my-lint fix query.sql --write

# 查询规则族与单条规则
oh-my-lint rules
oh-my-lint explain sql-break
```

标准输入用 `--lang sql|sh` 指定语言

```sh
oh-my-lint check --stdin --lang sql < query.sql
oh-my-lint fix --stdin --lang sql < query.sql > fixed.sql
oh-my-lint fmt --stdin --lang sh --dialect bash < script/run.sh
```

- 省略 `--lang` 时, 从 `--stdin-filename` 推断语言
- 显式指定 `--lang` 时, 文件名用于诊断
- SQL 默认用 `postgres`
- Shell 按启动文件名或 shebang 推断方言, 无提示时用 Bash
- 显式 Shell 方言优先于文件名提示, 与 shebang 冲突时报告 `dialect conflict` 并退出 `2`
- `--dialect` 只作用于对应语言的输入, 有源码输入但没有匹配语言时退出 `2`

`fix --stdin` 是过滤器: 默认把完整修复结果写到 stdout, 即使有改动也以 `0` 成功; 配合 `--dry-run`, `--diff` 或 `--json` 预览且有改动时退出 `1`; skipped 或 remaining 非空仍为 `1`, 解析, I/O 或外部工具错误仍为 `2`; `fmt --stdin` 只输出格式化文本;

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
