//! Built-in and custom resource/axis classification for function footprints.

use std::mem;

use super::FunctionFootprint;
use crate::drift::config::DriftConfig;

const DB_RECEIVER_TOKENS: &[&str] = &[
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
    "store",
    "storage",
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
    "client",
    "session",
];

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
    let sql_table = extract_sql_table(call_text);
    let is_generic = is_generic_db_method(callee);
    let db_receiver_ok = match receiver {
        Some(recv) => !is_non_db_receiver(recv) && (!is_generic || is_db_receiver(recv)),
        None => !is_generic,
    };
    let is_db_call = (sql_table.is_some() && !receiver.is_some_and(is_non_db_receiver))
        || (db_receiver_ok
            && (matches!(
                callee,
                "query"
                    | "execute"
                    | "insert"
                    | "update"
                    | "delete"
                    | "save"
                    | "upsert"
                    | "table"
                    | "from"
            ) || callee.contains("sql")
                || callee.contains("db_")));
    if is_db_call
        && let Some(table_name) = sql_table.or_else(|| arg_lit.and_then(valid_fallback_table_name))
    {
        let tag = format!("table:{table_name}");
        fp.resources.insert(tag.clone());
        let lower_call = call_text.to_ascii_lowercase();
        if matches!(callee, "insert" | "update" | "delete" | "save" | "upsert")
            || lower_call.contains("insert into ")
            || lower_call.contains("update ")
            || lower_call.contains("delete from ")
        {
            fp.written_tables.insert(tag);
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
    matches_token_list(&lower, DB_RECEIVER_TOKENS)
        || split_receiver_words(receiver)
            .iter()
            .any(|word| matches_token_list(word, DB_RECEIVER_TOKENS))
}

fn is_non_db_receiver(receiver: &str) -> bool {
    let words = split_receiver_words(receiver);
    if words
        .iter()
        .any(|word| matches_token_list(word, DB_RECEIVER_TOKENS))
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

fn split_receiver_words(ident: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut prev_lower_or_digit = false;
    for ch in ident.chars() {
        if ch == '_' {
            if !current.is_empty() {
                words.push(mem::take(&mut current));
            }
            prev_lower_or_digit = false;
            continue;
        }
        if prev_lower_or_digit && ch.is_ascii_uppercase() && !current.is_empty() {
            words.push(mem::take(&mut current));
        }
        prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        current.push(ch.to_ascii_lowercase());
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn extract_sql_table(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for kw in ["insert into ", "update ", "delete from ", "from "] {
        if let Some(pos) = lower.find(kw) {
            let rest = lower.get(pos + kw.len()..)?;
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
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
