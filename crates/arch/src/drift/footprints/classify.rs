//! Built-in and custom resource/axis classification for function footprints.

use std::collections::BTreeMap;

use super::FunctionFootprint;
use crate::drift::{config::DriftConfig, split_ident_words};

const STRONG_DB_RECEIVER_TOKENS: &[&str] = &[
    "db",
    "database",
    "sql",
    "sqlite",
    "postgres",
    "pg",
    "mysql",
    "conn",
    "connection",
    "tx",
    "txn",
    "transaction",
    "pool",
    "repo",
    "repository",
    "table",
    "schema",
    "orm",
    "dao",
    "prisma",
    "knex",
    "drizzle",
    "gorm",
    "mongo",
    "dynamo",
    "supabase",
];

const BROAD_DB_RECEIVER_TOKENS: &[&str] = &["store", "storage", "client", "session"];

const AMBIGUOUS_NON_DB_TOKENS: &[&str] = &["writer", "state", "cursor"];

const NON_DB_RECEIVER_TOKENS: &[&str] = &[
    "hasher", "hash", "digest", "sha", "blake", "md5", "crc", "hmac", "mac", "vec", "map", "set",
    "btree", "hashmap", "hashset", "buf", "buffer", "writer", "encoder", "decoder", "cursor",
    "state", "metrics", "counter", "hist", "progress", "ui", "dom",
];

pub(super) fn classify_axes(callee: &str, fp: &mut FunctionFootprint) {
    if callee.contains("auth") || callee.contains("perm") || callee.contains("verify_token") {
        fp.axes.insert("auth".to_owned());
    }
    if callee.contains("log") || callee.contains("trace") || callee.contains("audit") {
        fp.axes.insert("logging".to_owned());
    }
    if callee.contains("metric") || callee.contains("counter") || callee.contains("observe") {
        fp.axes.insert("metrics".to_owned());
    }
    if callee.contains("validate") || callee.contains("sanitize") || callee.contains("check_input")
    {
        fp.axes.insert("validation".to_owned());
    }
    if callee.contains("retry") || callee.contains("backoff") {
        fp.axes.insert("retry".to_owned());
    }
    if callee.contains("timeout") || callee.contains("deadline") {
        fp.axes.insert("timeout".to_owned());
    }
}

pub(super) fn classify_builtin_resources(
    callee: &str,
    receiver: Option<&str>,
    arg_lit: Option<&str>,
    call_text: &str,
    fp: &mut FunctionFootprint,
) {
    let key = arg_lit.map(normalize_key).filter(|s| !s.is_empty());

    // Database table reads/writes (`table:*`).
    let sql_tables = extract_sql_tables(call_text);
    let has_sql = !sql_tables.is_empty();
    let is_generic = is_generic_db_method(callee);
    let db_receiver_ok = receiver.map_or(!is_generic, |recv| {
        !is_non_db_receiver(recv) && (!is_generic || is_db_receiver(recv))
    });
    let is_db_callee = matches!(
        callee,
        "query" | "execute" | "insert" | "update" | "delete" | "save" | "upsert" | "table" | "from"
    ) || callee.contains("sql")
        || callee.contains("db_");
    let is_sql_exec_callee = [
        "exec", "prepare", "query", "fetch", "select", "raw", "batch", "scalar",
    ]
    .iter()
    .any(|word| callee.contains(word))
        || matches!(
            callee,
            "get"
                | "all"
                | "run"
                | "each"
                | "one"
                | "oneornone"
                | "many"
                | "manyornone"
                | "any"
                | "none"
                | "result"
                | "multi"
                | "multiresult"
        );
    let has_sql_on_db_receiver = has_sql
        && is_sql_exec_callee
        && receiver.is_some_and(|recv| is_db_receiver(recv) && !is_non_db_receiver(recv));
    let is_db_call = has_sql_on_db_receiver
        || (is_db_callee
            && (db_receiver_ok
                || (has_sql && receiver.is_none_or(|recv| !is_non_db_receiver(recv)))));
    let is_write_callee = matches!(callee, "insert" | "update" | "delete" | "save" | "upsert");
    if is_db_call {
        if has_sql {
            for (table_name, sql_is_write) in sql_tables {
                let tag = format!("table:{table_name}");
                fp.resources.insert(tag.clone());
                if is_write_callee || sql_is_write {
                    fp.written_tables.insert(tag);
                }
            }
        } else if let Some(table_name) = arg_lit.and_then(valid_fallback_table_name) {
            let tag = format!("table:{table_name}");
            fp.resources.insert(tag.clone());
            if is_write_callee {
                fp.written_tables.insert(tag);
            }
        }
    }

    // Cache reads/writes/purges (`cache:*`).
    if callee.contains("cache")
        || callee.contains("redis")
        || matches!(callee, "invalidate" | "purge" | "evict")
    {
        let cache_key = key.clone().unwrap_or_else(|| "default".to_owned());
        let tag = format!("cache:{cache_key}");
        fp.resources.insert(tag.clone());
        if callee.contains("invalidate")
            || callee.contains("purge")
            || callee.contains("evict")
            || callee.contains("del")
        {
            fp.purged_caches.insert(tag);
        }
    }

    // HTTP endpoints (`http:*`).
    if (callee.contains("http") || callee.contains("fetch") || callee.contains("request"))
        && let Some(k) = &key
    {
        fp.resources.insert(format!("http:{k}"));
    }

    // Queues / topics (`queue:*`).
    if (callee.contains("queue") || callee.contains("publish") || callee.contains("enqueue"))
        && let Some(k) = &key
    {
        fp.resources.insert(format!("queue:{k}"));
    }

    // Filesystem (`fs:*`).
    if (callee.contains("read_file") || callee.contains("write_file") || callee.contains("fs_"))
        && let Some(k) = &key
    {
        fp.resources.insert(format!("fs:{k}"));
    }
}

pub(super) fn classify_custom_resources(
    callee: &str,
    arg_lit: Option<&str>,
    config: &DriftConfig,
    fp: &mut FunctionFootprint,
) {
    for rule in &config.custom_resources {
        let matched = rule
            .call_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(callee));
        if !matched {
            continue;
        }
        let suffix = arg_lit
            .map(normalize_key)
            .filter(|s| !s.is_empty())
            .or_else(|| rule.default_name.clone())
            .unwrap_or_else(|| callee.to_owned());
        let prefix = if rule.tag_prefix.ends_with(':') {
            rule.tag_prefix.clone()
        } else {
            format!("{}:", rule.tag_prefix)
        };
        fp.resources.insert(format!("{prefix}{suffix}"));
    }
}

fn is_generic_db_method(callee: &str) -> bool {
    matches!(callee, "update" | "insert" | "delete" | "from" | "save")
}

fn is_db_receiver(receiver: &str) -> bool {
    let lower = receiver.to_ascii_lowercase();
    let is_db_token = |token: &str| {
        matches_token_list(token, STRONG_DB_RECEIVER_TOKENS)
            || matches_token_list(token, BROAD_DB_RECEIVER_TOKENS)
    };
    is_db_token(&lower)
        || split_ident_words(receiver)
            .iter()
            .map(String::as_str)
            .any(is_db_token)
}

fn is_non_db_receiver(receiver: &str) -> bool {
    let words = split_ident_words(receiver);
    if words
        .iter()
        .any(|word| matches_token_list(word, STRONG_DB_RECEIVER_TOKENS))
    {
        return words.iter().any(|word| {
            matches_token_list(word, NON_DB_RECEIVER_TOKENS)
                && !matches_token_list(word, AMBIGUOUS_NON_DB_TOKENS)
        });
    }
    let lower = receiver.to_ascii_lowercase();
    matches_token_list(&lower, NON_DB_RECEIVER_TOKENS)
        || words
            .iter()
            .any(|word| matches_token_list(word, NON_DB_RECEIVER_TOKENS))
}

fn matches_token_list(token: &str, tokens: &[&str]) -> bool {
    let alpha = token.trim_end_matches(|ch: char| ch.is_ascii_digit());
    tokens.contains(&token) || (!alpha.is_empty() && tokens.contains(&alpha))
}

fn extract_sql_tables(text: &str) -> BTreeMap<String, bool> {
    let lower = normalize_sql_escapes(text);
    let mut tables: BTreeMap<String, bool> = BTreeMap::new();
    let mut record = |name: String, is_write: bool| {
        tables
            .entry(name)
            .and_modify(|written| *written |= is_write)
            .or_insert(is_write);
    };

    for (first, second) in [("insert", "into"), ("delete", "from")] {
        for after_first in keyword_positions(&lower, first) {
            if let Some(after_second) = after_first
                .trim_start()
                .strip_prefix(second)
                .filter(|tail| tail.starts_with(char::is_whitespace))
                && let Some(name) = parse_sql_ident(after_second)
            {
                record(name, true);
            }
        }
    }
    for name in keyword_positions(&lower, "update").filter_map(parse_update_target) {
        record(name, true);
    }
    for after_select in keyword_positions(&lower, "select") {
        let stmt_tail = truncate_at_next_statement(after_select);
        if let Some(name) = keyword_positions(stmt_tail, "from").find_map(parse_sql_ident) {
            record(name, false);
        }
    }
    tables
}

fn truncate_at_next_statement(tail: &str) -> &str {
    for (idx, _) in tail.match_indices(';') {
        let next_word = tail
            .get(idx + 1..)
            .and_then(|after| after.split_whitespace().next());
        if matches!(
            next_word,
            Some("select" | "insert" | "update" | "delete" | "with" | "create" | "drop" | "alter")
        ) {
            return tail.get(..idx).unwrap_or(tail);
        }
    }
    tail
}

fn parse_update_target(after_update: &str) -> Option<String> {
    let mut rest = after_update;
    while let Some((name, after_name)) = parse_sql_ident_with_rest(rest) {
        let next_is_ident = after_name
            .split_whitespace()
            .next()
            .is_some_and(|word| word != "set" && word != "as");
        if next_is_ident && matches!(name.as_str(), "only" | "ignore" | "low_priority") {
            let tail = after_name.trim_start();
            if name == "only"
                && let Some(inner) = tail.strip_prefix('(')
            {
                let (table, after_table) = parse_sql_ident_with_rest(inner)?;
                let closed = after_table.trim_start().strip_prefix(')')?;
                return has_sql_set_clause(closed).then_some(table);
            }
            rest = tail;
            continue;
        }
        return has_sql_set_clause(after_name).then_some(name);
    }
    None
}

fn normalize_sql_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('n' | 'r' | 't') => {
                    let _ = chars.next();
                    out.push(' ');
                }
                Some('\\') => {
                    let _ = chars.next();
                    out.push('\\');
                }
                _ => out.push(ch),
            }
        } else {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

fn keyword_positions<'a>(lower: &'a str, kw: &'static str) -> impl Iterator<Item = &'a str> {
    let bytes = lower.as_bytes();
    lower.match_indices(kw).filter_map(move |(pos, matched)| {
        let left_ok = pos
            .checked_sub(1)
            .and_then(|idx| bytes.get(idx))
            .is_none_or(|&b| !b.is_ascii_alphanumeric() && b != b'_');
        let tail = lower.get(pos + matched.len()..)?;
        (left_ok && tail.starts_with(char::is_whitespace)).then_some(tail)
    })
}

fn has_sql_set_clause(after_table: &str) -> bool {
    let mut words = after_table.split_whitespace();
    match words.next() {
        Some("set") => true,
        Some("as") => words.nth(1) == Some("set"),
        Some(_) => words.next() == Some("set"),
        None => false,
    }
}

fn parse_sql_ident(rest: &str) -> Option<String> {
    parse_sql_ident_with_rest(rest).map(|(name, _)| name)
}

fn parse_sql_ident_with_rest(rest: &str) -> Option<(String, &str)> {
    let trimmed = rest.trim_start();
    let end = trimmed
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.')))
        .unwrap_or(trimmed.len());
    let name = trimmed.get(..end)?.trim_end_matches('.');
    let tail = trimmed.get(end..)?;
    (!name.is_empty()).then(|| (name.to_owned(), tail))
}

fn valid_fallback_table_name(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let valid_len = (2..=64).contains(&bytes.len());
    let no_escapes_or_ctrl =
        !raw.contains('\\') && !raw.chars().any(|ch| ch.is_control() || ch.is_whitespace());
    let valid_chars = bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1..).is_some_and(|rest| {
            rest.iter()
                .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        });
    (valid_len && no_escapes_or_ctrl && valid_chars).then(|| raw.to_ascii_lowercase())
}

fn normalize_key(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '*' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}
