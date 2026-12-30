//! Tallies replaced call targets across patches and commit logs.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use kiban_core::git;

/// Tallies `(old_call, new_call)` pairs across patch hunks.
pub fn tally_diff_replacements(diff: &str, counts: &mut BTreeMap<(String, String), usize>) {
    let mut removed: Vec<String> = Vec::new();
    let mut added: Vec<String> = Vec::new();

    for line in diff.lines() {
        if line.starts_with("@@ ") || line.starts_with("diff --git ") {
            flush_hunk_replacements(&mut removed, &mut added, counts);
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if let Some(body) = line.strip_prefix('-') {
            removed.extend(extract_line_callees(body));
        } else if let Some(body) = line.strip_prefix('+') {
            added.extend(extract_line_callees(body));
        }
    }
    flush_hunk_replacements(&mut removed, &mut added, counts);
}

fn flush_hunk_replacements(
    removed: &mut Vec<String>,
    added: &mut Vec<String>,
    counts: &mut BTreeMap<(String, String), usize>,
) {
    if removed.is_empty() || added.is_empty() {
        removed.clear();
        added.clear();
        return;
    }

    let (net_removed, net_added) = subtract_common_calls(removed, added);
    record_net_replacements(net_removed, net_added, counts);
}

fn subtract_common_calls(
    removed: &mut Vec<String>,
    added: &mut Vec<String>,
) -> (Vec<String>, Vec<String>) {
    let mut rem_bag: BTreeMap<String, usize> = BTreeMap::new();
    for name in removed.iter() {
        *rem_bag.entry(name.clone()).or_default() += 1;
    }
    let mut add_bag: BTreeMap<String, usize> = BTreeMap::new();
    for name in added.iter() {
        *add_bag.entry(name.clone()).or_default() += 1;
    }

    let mut net_removed = Vec::new();
    for name in removed.drain(..) {
        if let Some(add_cnt) = add_bag.get_mut(&name)
            && *add_cnt > 0
        {
            *add_cnt -= 1;
            continue;
        }
        net_removed.push(name);
    }

    let mut net_added = Vec::new();
    for name in added.drain(..) {
        if let Some(rem_cnt) = rem_bag.get_mut(&name)
            && *rem_cnt > 0
        {
            *rem_cnt -= 1;
            continue;
        }
        net_added.push(name);
    }

    (net_removed, net_added)
}

fn record_net_replacements(
    net_removed: Vec<String>,
    net_added: Vec<String>,
    counts: &mut BTreeMap<(String, String), usize>,
) {
    if net_removed.is_empty() || net_added.is_empty() {
        return;
    }

    if net_removed.len() == net_added.len() {
        for (old_name, new_name) in net_removed.into_iter().zip(net_added) {
            if old_name != new_name {
                *counts.entry((old_name, new_name)).or_default() += 1;
            }
        }
    } else {
        let unique_rem: BTreeSet<&str> = net_removed.iter().map(String::as_str).collect();
        let unique_add: BTreeSet<&str> = net_added.iter().map(String::as_str).collect();
        if unique_rem.len() == 1
            && unique_add.len() == 1
            && let (Some(&old_name), Some(&new_name)) =
                (unique_rem.iter().next(), unique_add.iter().next())
            && old_name != new_name
        {
            let paired = net_removed.len().min(net_added.len());
            *counts
                .entry((old_name.to_owned(), new_name.to_owned()))
                .or_default() += paired;
        }
    }
}

fn extract_line_callees(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("--")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
    {
        return Vec::new();
    }

    let bytes = line.as_bytes();
    let mut out = Vec::new();

    for (idx, &byte) in bytes.iter().enumerate() {
        if byte != b'(' {
            continue;
        }
        let mut end = idx;
        while end > 0 && bytes.get(end - 1).is_some_and(u8::is_ascii_whitespace) {
            end -= 1;
        }
        if end > 0 && bytes.get(end - 1) == Some(&b'!') {
            end -= 1;
        }
        let mut start = end;
        while start > 0 && bytes.get(start - 1).is_some_and(|&b| is_ident_byte(b)) {
            start -= 1;
        }
        if start == end {
            continue;
        }
        let Some(ident) = line.get(start..end) else {
            continue;
        };
        if ident.len() < 2
            || ident.bytes().next().is_some_and(|b| b.is_ascii_digit())
            || is_non_call_keyword(ident)
        {
            continue;
        }
        let prefix = line.get(..start).unwrap_or("").trim_end();
        if is_decl_prefix(prefix) {
            continue;
        }
        out.push(ident.to_owned());
    }

    out
}

fn is_decl_prefix(prefix: &str) -> bool {
    let last_word = prefix
        .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .unwrap_or("");
    matches!(last_word, "fn" | "function" | "def" | "func")
}

fn is_non_call_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "if" | "for"
            | "while"
            | "match"
            | "switch"
            | "catch"
            | "return"
            | "sizeof"
            | "typeof"
            | "where"
            | "Some"
            | "Ok"
            | "Err"
            | "pub"
    )
}

pub(super) fn read_recent_patch_history(
    repo_root: &Path,
    window_commits: usize,
    start_ref: Option<&str>,
) -> Option<String> {
    if window_commits == 0 {
        return None;
    }
    let limit = window_commits.to_string();
    let mut args = vec!["log", "--no-merges", "-p", "--unified=0", "-n", &limit];
    if let Some(git_ref) = start_ref.and_then(|raw| git::validate_ref_arg(raw).ok()) {
        args.push(git_ref);
    }
    git::raw_stdout(repo_root, &args).ok()
}

pub(super) fn contains_whole_ident(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = haystack.get(offset..).and_then(|s| s.find(needle)) {
        let start = offset + rel;
        let end = start + needle.len();
        let left_ok = start == 0 || bytes.get(start - 1).is_none_or(|&b| !is_ident_byte(b));
        let right_ok = end == bytes.len() || bytes.get(end).is_none_or(|&b| !is_ident_byte(b));
        if left_ok && right_ok {
            return true;
        }
        offset = end;
    }
    false
}

const fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
