//! 仅检查已知 rsync 和 curl 调用的静态参数; 遇到未知选项或动态展开时不猜测;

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
        description: "Keep at most three option groups on one line",
        applies_to: "Statically recognized rsync and curl calls in Bash and Zsh files analyzed by the shell parser",
        when: "A modeled call does not use the required line layout for its number of option/value groups.",
        layout: "Keep up to three groups inline; otherwise keep operands on the first line and each option with its value on a separate continuation line.",
        rationale: "Bounded inline groups stay readable while longer invocations remain diff-friendly.",
        before: "rsync src/ dst/ -a -h -v -z",
        after: "rsync src/ dst/ \\\n    -a \\\n    -h \\\n    -v \\\n    -z",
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
];

struct Word<'a> {
    node: &'a serde_json::Value,
    text: &'a str,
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
        return Vec::new();
    };
    let Some(words) = args
        .iter()
        .map(|node| {
            let text = syntax::literal_word(node).filter(|text| *text != "--")?;
            Some(Word { node, text, multiline: line_of(node, "Pos")? != line_of(node, "End")? })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    if name == "rsync" { check_rsync(call, &words) } else { check_curl(call, &words) }
}

fn check_rsync<'a>(call: &'a serde_json::Value, words: &[Word<'a>]) -> Vec<(&'a serde_json::Value, &'static str, &'static str)> {
    let mut findings = Vec::new();
    let mut groups: Vec<Group<'a>> = Vec::new();
    let mut saw_option = false;
    let mut late_positional = None;
    let mut index = 1;
    while index < words.len() {
        let word = &words[index];
        if !is_option(word.text) {
            if saw_option && late_positional.is_none() {
                late_positional = Some(word.node);
            }
            index += 1;
            continue;
        }
        saw_option = true;
        let Some(group) = rsync_group(word.text) else { return Vec::new() };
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
    add_fold(call, words, &groups, &mut findings);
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
        if !is_option(word.text) {
            if !(word.text.starts_with("https://") || word.text.starts_with("http://")) || word.text.contains(['[', ']', '{', '}']) || url.replace(index).is_some() {
                return Vec::new();
            }
            index += 1;
            continue;
        }
        let (key, inline) = word.text.split_once('=').map_or((word.text, None), |(key, value)| (key, Some(value)));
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
        if let Some(message) = short {
            violations.push((word.node, "sh-curl", message));
        }
        if rank < last_rank {
            violations.push((word.node, "sh-curl", "order -fsSL, -X, -H, and data options as in the template"));
        }
        if rank == 2
            && let Some((header, _)) = inline.unwrap_or(value.text).split_once(':')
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
    add_fold(call, words, &groups, &mut violations);
    violations
}

fn add_fold<'a>(call: &'a serde_json::Value, words: &[Word<'a>], groups: &[Group<'_>], findings: &mut Vec<(&'a serde_json::Value, &'static str, &'static str)>) {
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
        let message = if groups.len() <= 3 {
            "keep up to three option groups on one line"
        } else {
            "keep operands on the first line and each option with its value on its own line"
        };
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
