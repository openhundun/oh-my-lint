//! 检查命令策略、重定向以及已知 rsync 和 curl 调用的静态参数; 遇到未知选项或动态展开时不猜测;

use std::collections::HashSet;

use crate::sh::syntax;
use oh_my_lint_lib_core::model::RuleDoc;

/// 静态命令检查的规则说明;
pub(super) const DOCS: &[RuleDoc] = &[
    RuleDoc {
        code: "sh-command-order",
        description: "Write positional arguments before options",
        applies_to: "Statically recognized rsync calls in Bash and Zsh files analyzed by the shell parser",
        when: "A positional argument follows an option in an rsync call.",
        layout: "List the rsync sources and destinations first, then the options.",
        rationale: "A fixed argument order keeps command lines scannable and avoids option-parsing surprises.",
        before: "rsync -av src/ dst/",
        after: "rsync src/ dst/ -av",
    },
    RuleDoc {
        code: "sh-command-option-order",
        description: "Sort command options lexicographically",
        applies_to: "Statically recognized rsync calls in Bash and Zsh files analyzed by the shell parser",
        when: "Known rsync options are not in lexicographic order and no option repeats or is order-sensitive.",
        layout: "Keep each option and its value together, and sort the option groups by name.",
        rationale: "A stable option order makes repeated invocations easier to compare.",
        before: "rsync src/ dst/ -z -a",
        after: "rsync src/ dst/ -a -z",
    },
    RuleDoc {
        code: "sh-command-fold",
        description: "Keep at most three argument groups on one line",
        applies_to: "Modeled rsync and curl calls, plus ordinary Bash and Zsh calls whose arguments are quoted words or bare numbers",
        when: "A call does not use the required line layout for its number of argument groups. For an ordinary call the words before the first option are the prefix, and each option through the word before the next option is one group. Ordinary calls with other bare words are skipped because a bare word may be an option separated from its value.",
        layout: "Keep up to three argument groups inline; otherwise keep modeled operands or the ordinary call prefix on the first line, with each option group on its own continuation line.",
        rationale: "Bounded inline groups stay readable while longer invocations remain diff-friendly.",
        before: "execute \"${git}\" checkout \"--quiet\" \"--force\" \"-B\" \"stable\"",
        after: "execute \"${git}\" checkout \\\n    \"--quiet\" \\\n    \"--force\" \\\n    \"-B\" \"stable\"",
    },
    RuleDoc {
        code: "sh-curl",
        description: "Follow the curl argument template",
        applies_to: "Statically recognized curl calls in Bash and Zsh files analyzed by the shell parser",
        when: "A modeled curl call with one literal HTTP(S) URL is missing -fsSL, places options before the URL, or violates the option template.",
        layout: "Write exactly one URL first, then -fsSL, -X, -H (repeatable without reordering), and -d/--data-raw/--data-binary.",
        rationale: "One curl template keeps request commands predictable without auto-rewriting them.",
        before: "curl -fsSL https://example.com -X POST",
        after: "curl https://example.com -fsSL -X POST",
    },
    RuleDoc {
        code: "sh-no-eval-source",
        description: "Avoid eval and dynamic source paths",
        applies_to: "Statically recognized eval, source, and . calls in Bash and Zsh files analyzed by the shell parser",
        when: "A call invokes eval, or source and . receive a path with dynamic expansion or unquoted glob or brace expansion.",
        layout: "Do not use eval; source a static path without dynamic, glob, or brace expansion.",
        rationale: "eval and dynamic source paths execute or load strings that static analysis cannot see.",
        before: "source \"${DIR}/lib.sh\"\neval \"${command}\"",
        after: "source \"/etc/profile.d/lib.sh\"\nprintf \"%s\\n\" \"${validated_command}\"",
    },
    RuleDoc {
        code: "sh-heredoc-delimiter",
        description: "Use EOF as the heredoc delimiter",
        applies_to: "Heredoc redirections in Bash and Zsh files analyzed by the shell parser",
        when: "A << or <<- heredoc uses a literal delimiter other than EOF.",
        layout: "Name the heredoc delimiter EOF; quoted EOF is accepted and no fix is applied.",
        rationale: "One delimiter convention keeps heredoc boundaries recognizable and easy to review.",
        before: "cat <<END\nvalue\nEND",
        after: "cat << 'EOF'\nvalue\nEOF",
    },
    RuleDoc {
        code: "sh-sudo-tee",
        description: "Avoid shell redirection that bypasses sudo or misuses cat",
        applies_to: "Statically recognized sudo and cat calls with output redirections in Bash and Zsh files analyzed by the shell parser",
        when: "sudo is combined with > or >> redirection, or cat has no ordinary file operand and uses > or >>.",
        layout: "Pipe privileged writes through sudo tee; give cat an input file operand or use tee when writing stdin.",
        rationale: "Shell redirections run outside sudo, and operandless cat copies stdin rather than a named file.",
        before: "sudo echo value > /etc/file\ncat > output.txt",
        after: "echo value | sudo tee /etc/file\ncat input.txt > output.txt",
    },
];

struct Word<'a> {
    node: &'a serde_json::Value,
    text: Option<&'a str>,
    multiline: bool,
}

struct Group<'a> {
    start: usize,
    end: usize,
    key: &'a str,
    order_sensitive: bool,
}

/// 看不清参数边界时不报告; 确定边界后返回首个相应的违规节点;
pub(super) fn check(call: &serde_json::Value) -> Vec<(&serde_json::Value, &'static str, &'static str)> {
    let args = syntax::items(call, "Args");
    let Some(name @ ("rsync" | "curl")) = args.first().and_then(syntax::literal_word) else {
        return check_generic(call, args);
    };
    let Some(words) = args
        .iter()
        .map(|node| {
            let text = syntax::literal_word(node).filter(|text| *text != "--")?;
            Some(Word { node, text: Some(text), multiline: line_of(node, "Pos")? != line_of(node, "End")? })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    if name == "rsync" { check_rsync(call, &words) } else { check_curl(call, &words) }
}

fn check_generic<'a>(call: &'a serde_json::Value, args: &'a [serde_json::Value]) -> Vec<(&'a serde_json::Value, &'static str, &'static str)> {
    let Some((_, name, tail)) = resolve_command(args) else { return Vec::new() };
    // 选项到下一个选项之前为一组, 选项和它的值不会被拆开; 只跳过含命令替换等动态部分的调用;
    if matches!(name, "rsync" | "curl") || tail.iter().any(|node| !simple_word(node)) {
        return Vec::new();
    }
    let Some(words) = args
        .iter()
        .map(|node| {
            let multiline = line_of(node, "Pos")? != line_of(node, "End")?;
            Some(Word { node, text: None, multiline })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    if words.iter().any(|word| word.multiline) {
        return Vec::new();
    }
    let prefix = args.len() - tail.len();
    // 首个选项之前的词是调用前缀, 留在首行; 从首个选项起, 每个选项到下一个选项之前为一组;
    let first_option = tail.iter().position(is_option_word).map_or(args.len(), |index| prefix + index);
    let mut starts = vec![0];
    starts.extend((first_option..args.len()).filter(|&index| is_option_word(&args[index])));
    let groups: Vec<_> = starts
        .iter()
        .enumerate()
        .map(|(position, &start)| (start, starts.get(position + 1).map_or(args.len(), |&next| next)))
        .collect();
    let valid = if groups.len() <= 3 {
        words.iter().all(|word| line_of(word.node, "Pos") == line_of(words[0].node, "Pos"))
    } else {
        prefix_then_spaced(&words, &groups)
    };
    if !valid {
        let message = if groups.len() <= 3 {
            "keep up to three argument groups on one line"
        } else {
            "keep the call prefix on the first line and each option group on its own line"
        };
        return vec![(call, "sh-command-fold", message)];
    }
    Vec::new()
}

/// 首组留在首行, 其余每组独占一行且逐组换行;
fn prefix_then_spaced(words: &[Word<'_>], groups: &[(usize, usize)]) -> bool {
    let Some(&(_, first_end)) = groups.first() else { return true };
    let Some(first_line) = line_of(words[0].node, "Pos") else { return false };
    if !words[..first_end].iter().all(|word| line_of(word.node, "Pos") == Some(first_line)) {
        return false;
    }
    let mut previous = first_line;
    groups[1..].iter().all(|&(start, end)| {
        let Some(current) = line_of(words[start].node, "Pos") else { return false };
        let valid = current > previous && words[start..end].iter().all(|word| line_of(word.node, "Pos") == Some(current));
        previous = current;
        valid
    })
}

/// 检查 eval/source 策略; 动态命令名不猜测;
pub(super) fn check_policy(call: &serde_json::Value) -> Vec<(&serde_json::Value, &'static str, &'static str)> {
    let args = syntax::items(call, "Args");
    let Some((command, name, tail)) = resolve_command(args) else { return Vec::new() };
    let mut findings = Vec::new();
    match name {
        "eval" => findings.push((command, "sh-no-eval-source", "avoid eval; parse and validate input before executing it")),
        "source" | "." => {
            let tail = if tail.first().and_then(syntax::literal_word) == Some("--") { &tail[1..] } else { tail };
            if let Some(path) = tail.first()
                && source_path_unsafe(path)
            {
                findings.push((path, "sh-no-eval-source", "source only a static quoted path"));
            }
        }
        _ => {}
    }
    findings
}

/// 检查 heredoc 分隔符以及 sudo/cat 的输出重定向; 动态命令名不猜测;
pub(super) fn check_redirections<'a>(call: &'a serde_json::Value, redirs: &'a [serde_json::Value]) -> Vec<(&'a serde_json::Value, &'static str, &'static str)> {
    let mut findings = Vec::new();
    for redir in redirs {
        if matches!(redir["Op"].as_str(), Some("<<" | "<<-"))
            && let Some(delimiter) = heredoc_delimiter(&redir["Word"])
            && delimiter != "EOF"
        {
            findings.push((&redir["Word"], "sh-heredoc-delimiter", "use EOF as the heredoc delimiter"));
        }
    }
    let Some((command, name, tail)) = resolve_command(syntax::items(call, "Args")) else {
        return findings;
    };
    if !redirs.iter().any(|redir| matches!(redir["Op"].as_str(), Some(">" | ">>"))) {
        return findings;
    }
    if name == "sudo" {
        findings.push((command, "sh-sudo-tee", "shell redirection runs outside sudo; pipe to sudo tee"));
    } else if name == "cat" && !cat_has_file_operand(tail) {
        findings.push((command, "sh-sudo-tee", "cat without a file operand copies stdin; give a file operand or use tee"));
    }
    findings
}

fn resolve_command(arguments: &[serde_json::Value]) -> Option<(&serde_json::Value, &str, &[serde_json::Value])> {
    let [first, rest @ ..] = arguments else { return None };
    let name = syntax::literal_word(first)?;
    if matches!(name, "builtin" | "command") {
        let rest = if rest.first().and_then(syntax::literal_word) == Some("--") { &rest[1..] } else { rest };
        let [command, tail @ ..] = rest else { return None };
        let name = syntax::literal_word(command)?;
        return Some((command, name, tail));
    }
    Some((first, name, rest))
}

/// 静态文本以 `-` 开头的词, 不论是否带引号; `--` 只分隔选项和位置参数, 不算选项;
fn is_option_word(node: &serde_json::Value) -> bool {
    syntax::literal_word(node).is_some_and(|text| text.starts_with('-') && text != "--")
}

/// 只接受字面量, 引号和参数展开; 命令替换, 进程替换, heredoc 等动态部分让整个调用不参与折行判定;
fn simple_word(node: &serde_json::Value) -> bool {
    match node {
        serde_json::Value::Array(values) => values.iter().all(simple_word),
        serde_json::Value::Object(_) => {
            matches!(syntax::type_of(node), None | Some("Lit" | "SglQuoted" | "DblQuoted" | "ParamExp" | "Word")) && node.as_object().is_some_and(|object| object.values().all(simple_word))
        }
        _ => true,
    }
}

fn source_path_unsafe(word: &serde_json::Value) -> bool {
    if has_dynamic_part(word) {
        return true;
    }
    syntax::items(word, "Parts").iter().any(|part| match syntax::type_of(part) {
        Some("ExtGlob" | "BraceExp") => true,
        Some("Lit") => part["Value"].as_str().is_some_and(has_unescaped_glob_or_brace),
        _ => false,
    })
}

fn has_dynamic_part(node: &serde_json::Value) -> bool {
    match node {
        serde_json::Value::Array(values) => values.iter().any(has_dynamic_part),
        serde_json::Value::Object(object) => {
            if matches!(syntax::type_of(node), Some("ParamExp" | "CmdSubst" | "ProcSubst" | "ArithmExp")) {
                return true;
            }
            object.values().any(has_dynamic_part)
        }
        _ => false,
    }
}

fn has_unescaped_glob_or_brace(text: &str) -> bool {
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            characters.next();
        } else if matches!(character, '*' | '?' | '[' | '{') {
            return true;
        }
    }
    false
}

fn heredoc_delimiter(word: &serde_json::Value) -> Option<String> {
    let parts = syntax::items(word, "Parts");
    if parts.is_empty() {
        return None;
    }
    let mut delimiter = String::new();
    for part in parts {
        match syntax::type_of(part) {
            Some("Lit") => append_unquoted_literal(part["Value"].as_str()?, &mut delimiter),
            Some("SglQuoted") => {
                let value = part["Value"].as_str()?;
                if part["Dollar"].as_bool() == Some(true) && value.contains('\\') {
                    return None;
                }
                delimiter.push_str(value);
            }
            Some("DblQuoted") if part["Dollar"].as_bool() != Some(true) => {
                for inner in syntax::items(part, "Parts") {
                    if syntax::type_of(inner) != Some("Lit") {
                        return None;
                    }
                    append_double_literal(inner["Value"].as_str()?, &mut delimiter);
                }
            }
            _ => return None,
        }
    }
    Some(delimiter)
}

fn append_unquoted_literal(text: &str, output: &mut String) {
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            if let Some(escaped) = characters.next() {
                output.push(escaped);
            }
        } else {
            output.push(character);
        }
    }
}

fn append_double_literal(text: &str, output: &mut String) {
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' {
            match characters.peek().copied() {
                Some('$' | '`' | '"' | '\\') => {
                    if let Some(escaped) = characters.next() {
                        output.push(escaped);
                    }
                }
                _ => output.push('\\'),
            }
        } else {
            output.push(character);
        }
    }
}

fn cat_has_file_operand(arguments: &[serde_json::Value]) -> bool {
    let mut after_options = false;
    for argument in arguments {
        match syntax::literal_word(argument) {
            Some("--") if !after_options => after_options = true,
            Some("-") => {}
            Some(text) if !after_options && is_option(text) => {}
            _ => return true,
        }
    }
    false
}

fn check_rsync<'a>(call: &'a serde_json::Value, words: &[Word<'a>]) -> Vec<(&'a serde_json::Value, &'static str, &'static str)> {
    let mut findings = Vec::new();
    let mut groups: Vec<Group<'a>> = Vec::new();
    let mut saw_option = false;
    let mut late_positional = None;
    let mut index = 1;
    while index < words.len() {
        let word = &words[index];
        let Some(text) = word.text else { return Vec::new() };
        if !is_option(text) {
            if saw_option && late_positional.is_none() {
                late_positional = Some(word.node);
            }
            index += 1;
            continue;
        }
        saw_option = true;
        let Some(group) = rsync_group(text) else { return Vec::new() };
        let end = index + usize::from(group.takes_value);
        if end >= words.len() {
            return Vec::new();
        }
        groups.push(Group { start: index, end, key: group.key, order_sensitive: group.order_sensitive });
        index = end + 1;
    }
    if let Some(node) = late_positional {
        findings.push((node, "sh-command-order", "write positional arguments before options"));
    }
    if groups.len() > 1 {
        let mut seen = HashSet::new();
        let duplicate = groups.iter().any(|group| !seen.insert(group.key));
        let sensitive = groups.iter().any(|group| group.order_sensitive);
        let same_form = groups.iter().all(|group| group.key.starts_with("--") == groups[0].key.starts_with("--"));
        if !duplicate && !sensitive && same_form {
            for pair in groups.windows(2) {
                if pair[1].key < pair[0].key {
                    findings.push((words[pair[1].start].node, "sh-command-option-order", "sort options lexicographically"));
                    break;
                }
            }
        }
    }
    add_fold(
        call,
        words,
        &groups,
        "keep up to three option groups on one line",
        "keep operands on the first line and each option with its value on its own line",
        &mut findings,
    );
    findings
}

fn check_curl<'a>(call: &'a serde_json::Value, words: &[Word<'a>]) -> Vec<(&'a serde_json::Value, &'static str, &'static str)> {
    let mut groups = Vec::new();
    let mut violations = Vec::new();
    let mut url = None;
    let mut index = 1;
    let mut last_rank = 0;
    let mut has_flags = false;
    while let Some(word) = words.get(index) {
        let Some(text) = word.text else { return Vec::new() };
        if !is_option(text) {
            if !(text.starts_with("https://") || text.starts_with("http://")) || text.contains(['[', ']', '{', '}']) || url.replace(index).is_some() {
                return Vec::new();
            }
            index += 1;
            continue;
        }
        let (key, inline) = text.split_once('=').map_or((text, None), |(key, value)| (key, Some(value)));
        let (rank, short) = match key {
            "-fsSL" if inline.is_none() => (0, None),
            "-X" => (1, None),
            "--request" => (1, Some("use -X for the HTTP method")),
            "-H" => (2, None),
            "--header" => (2, Some("use -H for request headers")),
            "-d" | "--data-raw" | "--data-binary" => (3, None),
            "--data" => (3, Some("use -d for ordinary request data")),
            _ => return Vec::new(),
        };
        if inline.is_some() && !key.starts_with("--") {
            return Vec::new();
        }
        let end = index + usize::from(rank != 0 && inline.is_none());
        let Some(value) = words.get(end) else { return Vec::new() };
        let Some(value_text) = value.text else { return Vec::new() };
        if let Some(message) = short {
            violations.push((word.node, "sh-curl", message));
        }
        if rank < last_rank {
            violations.push((word.node, "sh-curl", "order -fsSL, -X, -H, and data options as in the template"));
        }
        if rank == 2
            && let Some((header, _)) = inline.unwrap_or(value_text).split_once(':')
            && !header.starts_with('@')
            && header.bytes().any(|b| b.is_ascii_uppercase())
        {
            violations.push((value.node, "sh-curl", "write request header names in lowercase"));
        }
        last_rank = rank;
        has_flags |= rank == 0;
        groups.push(Group { start: index, end, key, order_sensitive: true });
        index = end + 1;
    }
    let Some(url) = url else { return Vec::new() };
    if url != 1 {
        violations.push((words[url].node, "sh-curl", "write the URL before curl options"));
    }
    if !has_flags {
        violations.push((words[0].node, "sh-curl", "use -fsSL in the curl template"));
    }
    add_fold(
        call,
        words,
        &groups,
        "keep up to three option groups on one line",
        "keep operands on the first line and each option with its value on its own line",
        &mut violations,
    );
    violations
}

fn add_fold<'a>(
    call: &'a serde_json::Value,
    words: &[Word<'a>],
    groups: &[Group<'_>],
    inline_message: &'static str,
    spaced_message: &'static str,
    findings: &mut Vec<(&'a serde_json::Value, &'static str, &'static str)>,
) {
    if words.iter().any(|word| word.multiline) {
        return;
    }
    let first_line = line_of(words[0].node, "Pos");
    let valid = if groups.len() <= 3 {
        words.iter().all(|word| line_of(word.node, "Pos") == first_line)
    } else {
        let mut line = first_line;
        let mut next = groups[0].start;
        words[..next].iter().all(|word| line_of(word.node, "Pos") == line)
            && groups.iter().all(|group| {
                let current = line_of(words[group.start].node, "Pos");
                let valid = group.start == next && current > line && current == line_of(words[group.end].node, "End");
                line = current;
                next = group.end + 1;
                valid
            })
            && next == words.len()
    };
    if !valid {
        let message = if groups.len() <= 3 { inline_message } else { spaced_message };
        findings.push((call, "sh-command-fold", message));
    }
}

struct RsyncGroup<'a> {
    key: &'a str,
    takes_value: bool,
    order_sensitive: bool,
}

fn rsync_group(text: &str) -> Option<RsyncGroup<'_>> {
    if let Some((name, _)) = text.split_once('=') {
        if !name.starts_with("--") || !RSYNC_LONG_VALUE.contains(&name) {
            return None;
        }
        return Some(RsyncGroup { key: name, takes_value: false, order_sensitive: is_rsync_sensitive(name) });
    }
    if text.starts_with("--") {
        if RSYNC_LONG_FLAGS.contains(&text) {
            return Some(RsyncGroup { key: text, takes_value: false, order_sensitive: is_rsync_sensitive(text) });
        }
        if RSYNC_LONG_VALUE.contains(&text) {
            return Some(RsyncGroup { key: text, takes_value: true, order_sensitive: is_rsync_sensitive(text) });
        }
        return None;
    }
    let body = text.strip_prefix('-')?;
    if body.len() == 1 {
        if RSYNC_SHORT_VALUE.contains(body) {
            return Some(RsyncGroup { key: text, takes_value: true, order_sensitive: is_rsync_sensitive(text) });
        }
        if RSYNC_SHORT_FLAGS.contains(body) {
            return Some(RsyncGroup { key: text, takes_value: false, order_sensitive: is_rsync_sensitive(text) });
        }
        return None;
    }
    if !body.is_empty() && body.chars().all(|flag| RSYNC_SHORT_FLAGS.contains(flag)) {
        return Some(RsyncGroup { key: text, takes_value: false, order_sensitive: true });
    }
    None
}

fn is_rsync_sensitive(text: &str) -> bool {
    RSYNC_ORDER_SENSITIVE.contains(&text)
}

const RSYNC_SHORT_FLAGS: &str = "avzhPnrlptgoDucqxS";
const RSYNC_SHORT_VALUE: &str = "eBfT";
const RSYNC_ORDER_SENSITIVE: &[&str] = &[
    "-P",
    "-e",
    "-f",
    "--append",
    "--copy-links",
    "--delete-after",
    "--delete-before",
    "--delete-during",
    "--delete-excluded",
    "--exclude",
    "--exclude-from",
    "--existing",
    "--files-from",
    "--filter",
    "--ignore-existing",
    "--include",
    "--include-from",
    "--inplace",
    "--links",
    "--rsh",
    "--safe-links",
];
const RSYNC_LONG_FLAGS: &[&str] = &[
    "--archive",
    "--verbose",
    "--compress",
    "--dry-run",
    "--itemize-changes",
    "--partial",
    "--progress",
    "--human-readable",
    "--recursive",
    "--links",
    "--perms",
    "--times",
    "--group",
    "--owner",
    "--devices",
    "--specials",
    "--update",
    "--checksum",
    "--quiet",
    "--one-file-system",
    "--delete",
    "--delete-after",
    "--delete-before",
    "--delete-during",
    "--delete-excluded",
    "--numeric-ids",
    "--safe-links",
    "--copy-links",
    "--hard-links",
    "--executability",
    "--relative",
    "--inplace",
    "--append",
    "--prune-empty-dirs",
    "--whole-file",
    "--sparse",
    "--size-only",
    "--ignore-existing",
    "--existing",
    "--protect-args",
];
const RSYNC_LONG_VALUE: &[&str] = &[
    "--exclude",
    "--include",
    "--exclude-from",
    "--include-from",
    "--files-from",
    "--filter",
    "--rsh",
    "--chown",
    "--chmod",
    "--bwlimit",
    "--port",
    "--timeout",
    "--log-file",
    "--backup-dir",
    "--suffix",
    "--link-dest",
    "--compare-dest",
    "--copy-dest",
    "--partial-dir",
    "--temp-dir",
    "--block-size",
];

fn is_option(text: &str) -> bool {
    text.len() > 1 && text.starts_with('-')
}

fn line_of(node: &serde_json::Value, key: &str) -> Option<u64> {
    node.get(key)?.get("Line")?.as_u64()
}
