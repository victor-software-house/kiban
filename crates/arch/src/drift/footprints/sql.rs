//! Lexical SQL table-access extractor for drift resource footprints.

use std::collections::{BTreeMap, BTreeSet};

/// Whether a SQL reference reads or mutates a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableAccess {
    Read,
    Write,
}

impl TableAccess {
    pub(super) const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Write, _) | (_, Self::Write) => Self::Write,
            (Self::Read, Self::Read) => Self::Read,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SqlToken {
    Word(String),
    LParen,
    RParen,
    Comma,
    Semi,
    Literal,
}

const SCALAR_FROM_FUNCS: &[&str] = &["extract", "trim", "substring", "overlay", "position"];

fn is_non_table_word(word: &str) -> bool {
    matches!(
        word,
        "select"
            | "where"
            | "group"
            | "order"
            | "having"
            | "limit"
            | "offset"
            | "union"
            | "intersect"
            | "except"
            | "values"
            | "lateral"
            | "unnest"
            | "set"
            | "on"
            | "using"
            | "join"
            | "inner"
            | "left"
            | "right"
            | "full"
            | "cross"
            | "natural"
            | "outer"
            | "as"
    )
}

/// Extracts all tables referenced across one or more SQL statements.
pub(super) fn extract_sql_tables(raw: &str) -> BTreeMap<String, TableAccess> {
    let normalized = normalize_sql_escapes(raw);
    let tokens = tokenize_sql(&normalized);
    let mut tables = BTreeMap::new();
    for stmt in split_statements(&tokens) {
        if !has_dml_verb(stmt) {
            continue;
        }
        let cte_names = collect_cte_names(stmt);
        scan_statement_tables(stmt, &cte_names, &mut tables);
    }
    tables
}

fn normalize_sql_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('n') => {
                let _ = chars.next();
                out.push('\n');
            }
            Some('r' | 't') => {
                let _ = chars.next();
                out.push(' ');
            }
            Some(escaped @ ('\'' | '"' | '\\')) => {
                let _ = chars.next();
                out.push(escaped);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn tokenize_sql(text: &str) -> Vec<SqlToken> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        match b {
            b'-' if bytes.get(i + 1) == Some(&b'-') => i = skip_line_comment(bytes, i + 2),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_block_comment(bytes, i + 2),
            b'\'' => {
                i = skip_single_quoted(bytes, i + 1);
                tokens.push(SqlToken::Literal);
            }
            b'"' | b'`' => {
                let (tok, next) = read_quoted_ident(text, bytes, i, b);
                tokens.push(tok);
                i = next;
            }
            b'(' | b')' | b',' | b';' => {
                tokens.push(match b {
                    b'(' => SqlToken::LParen,
                    b')' => SqlToken::RParen,
                    b',' => SqlToken::Comma,
                    _ => SqlToken::Semi,
                });
                i += 1;
            }
            _ if is_ident_start(b) => {
                let (word, next) = read_unquoted_word(text, bytes, i);
                if !word.is_empty() {
                    tokens.push(SqlToken::Word(word));
                }
                i = next;
            }
            _ => i += 1,
        }
    }
    tokens
}

fn skip_line_comment(bytes: &[u8], mut i: usize) -> usize {
    while let Some(&b) = bytes.get(i) {
        i += 1;
        if b == b'\n' {
            break;
        }
    }
    i
}

fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    while let Some(&b) = bytes.get(i) {
        if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
            return i + 2;
        }
        i += 1;
    }
    i
}

fn skip_single_quoted(bytes: &[u8], mut i: usize) -> usize {
    while let Some(&b) = bytes.get(i) {
        if b == b'\\' && bytes.get(i + 1).is_some() {
            i += 2;
            continue;
        }
        if b == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    i
}

fn read_quoted_ident(text: &str, bytes: &[u8], start: usize, quote: u8) -> (SqlToken, usize) {
    let mut i = start + 1;
    let body_start = i;
    while let Some(&b) = bytes.get(i) {
        if b == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            let body = text.get(body_start..i).unwrap_or("");
            let tok = if is_valid_sql_ident(body) {
                SqlToken::Word(body.to_ascii_lowercase())
            } else {
                SqlToken::Literal
            };
            return (tok, i + 1);
        }
        i += 1;
    }
    (SqlToken::Literal, i)
}

fn read_unquoted_word(text: &str, bytes: &[u8], start: usize) -> (String, usize) {
    let mut end = start;
    while let Some(&b) = bytes.get(end) {
        if is_ident_continue(b) {
            end += 1;
        } else {
            break;
        }
    }
    let slice = text.get(start..end).unwrap_or("").trim_end_matches('.');
    (slice.to_ascii_lowercase(), end)
}

const fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

const fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.'
}

fn is_valid_sql_ident(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.first().copied().is_some_and(is_ident_start)
        && bytes.iter().copied().all(is_ident_continue)
        && !raw.ends_with('.')
}

fn split_statements(tokens: &[SqlToken]) -> Vec<&[SqlToken]> {
    let mut stmts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;

    for (idx, tok) in tokens.iter().enumerate() {
        match tok {
            SqlToken::LParen => depth += 1,
            SqlToken::RParen => depth = depth.saturating_sub(1),
            SqlToken::Semi if depth == 0 => {
                if let Some(slice) = tokens.get(start..idx)
                    && !slice.is_empty()
                {
                    stmts.push(slice);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(tail) = tokens.get(start..)
        && !tail.is_empty()
    {
        stmts.push(tail);
    }
    stmts
}

fn has_dml_verb(stmt: &[SqlToken]) -> bool {
    stmt.iter().any(|tok| {
        matches!(
            word_of(Some(tok)),
            Some("select" | "insert" | "update" | "delete")
        )
    })
}

fn collect_cte_names(stmt: &[SqlToken]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut i = 0;
    while i < stmt.len() {
        if !is_word(stmt.get(i), "with") {
            i += 1;
            continue;
        }
        i = parse_cte_list(stmt, i + 1, &mut names);
    }
    names
}

fn parse_cte_list(stmt: &[SqlToken], mut i: usize, names: &mut BTreeSet<String>) -> usize {
    if is_word(stmt.get(i), "recursive") {
        i += 1;
    }
    while let Some((cte, body_open, after_body)) = parse_cte_entry(stmt, i) {
        names.insert(cte);
        if let Some(body) = stmt.get(body_open + 1..after_body.saturating_sub(1)) {
            names.extend(collect_cte_names(body));
        }
        if matches!(stmt.get(after_body), Some(SqlToken::Comma)) {
            i = after_body + 1;
        } else {
            return after_body;
        }
    }
    i
}

fn parse_cte_entry(stmt: &[SqlToken], i: usize) -> Option<(String, usize, usize)> {
    let cte = word_of(stmt.get(i))?.to_owned();
    let mut next = i + 1;
    if matches!(stmt.get(next), Some(SqlToken::LParen)) {
        next = skip_paren_group(stmt, next)?;
    }
    next = is_word(stmt.get(next), "as").then_some(next + 1)?;
    if is_word(stmt.get(next), "not") {
        next += 1;
    }
    if is_word(stmt.get(next), "materialized") {
        next += 1;
    }
    let after_body = matches!(stmt.get(next), Some(SqlToken::LParen))
        .then(|| skip_paren_group(stmt, next))
        .flatten()?;
    Some((cte, next, after_body))
}

fn scan_statement_tables(
    stmt: &[SqlToken],
    cte_names: &BTreeSet<String>,
    tables: &mut BTreeMap<String, TableAccess>,
) {
    let mut scalar_from_stack: Vec<bool> = Vec::new();
    let mut i = 0;

    while let Some(tok) = stmt.get(i) {
        match tok {
            SqlToken::LParen => {
                let prev = i.checked_sub(1).and_then(|idx| word_of(stmt.get(idx)));
                scalar_from_stack.push(prev.is_some_and(|w| SCALAR_FROM_FUNCS.contains(&w)));
                i += 1;
            }
            SqlToken::RParen => {
                let _ = scalar_from_stack.pop();
                i += 1;
            }
            SqlToken::Word(word) => match word.as_str() {
                "insert" if is_word(stmt.get(i + 1), "into") => {
                    if let Some((name, _)) = parse_relation_target(stmt, i + 2) {
                        record_table(tables, cte_names, name, TableAccess::Write);
                    }
                    i += 2;
                }
                "delete" if is_word(stmt.get(i + 1), "from") => {
                    if let Some((name, _)) = parse_relation_target(stmt, i + 2) {
                        record_table(tables, cte_names, name, TableAccess::Write);
                    }
                    i += 2;
                }
                "update" => {
                    if let Some(name) = parse_update_target(stmt, i + 1) {
                        record_table(tables, cte_names, name, TableAccess::Write);
                    }
                    i += 1;
                }
                "from" if !scalar_from_stack.last().copied().unwrap_or(false) => {
                    collect_from_targets(stmt, i + 1, cte_names, tables);
                    i += 1;
                }
                "join" => {
                    if let Some((name, _)) = parse_relation_target(stmt, i + 1) {
                        record_table(tables, cte_names, name, TableAccess::Read);
                    }
                    i += 1;
                }
                _ => i += 1,
            },
            _ => i += 1,
        }
    }
}

fn collect_from_targets(
    stmt: &[SqlToken],
    mut idx: usize,
    cte_names: &BTreeSet<String>,
    tables: &mut BTreeMap<String, TableAccess>,
) {
    loop {
        if is_word(stmt.get(idx), "lateral") {
            idx += 1;
        }
        let next = if matches!(stmt.get(idx), Some(SqlToken::LParen)) {
            skip_paren_group(stmt, idx)
        } else if let Some((name, after)) = parse_relation_target(stmt, idx) {
            record_table(tables, cte_names, name, TableAccess::Read);
            Some(after)
        } else {
            None
        };
        let Some(after_target) = next else {
            break;
        };
        idx = skip_optional_alias(stmt, after_target);
        if matches!(stmt.get(idx), Some(SqlToken::Comma)) {
            idx += 1;
        } else {
            break;
        }
    }
}

fn parse_relation_target(stmt: &[SqlToken], idx: usize) -> Option<(String, usize)> {
    let (saw_only, cur) =
        if is_word(stmt.get(idx), "only") { (true, idx + 1) } else { (false, idx) };
    if saw_only && matches!(stmt.get(cur), Some(SqlToken::LParen)) {
        let name = word_of(stmt.get(cur + 1))?;
        return matches!(stmt.get(cur + 2), Some(SqlToken::RParen))
            .then(|| (name.to_owned(), cur + 3));
    }
    word_of(stmt.get(cur))
        .filter(|name| {
            !is_non_table_word(name) && !matches!(stmt.get(cur + 1), Some(SqlToken::LParen))
        })
        .map(|name| (name.to_owned(), cur + 1))
}

fn parse_update_target(stmt: &[SqlToken], mut idx: usize) -> Option<String> {
    while let Some(word) = word_of(stmt.get(idx)) {
        let next = idx + 1;
        let next_is_set_or_as = matches!(word_of(stmt.get(next)), Some("set" | "as"));
        if !next_is_set_or_as && matches!(word, "only" | "ignore" | "low_priority") {
            if word == "only" && matches!(stmt.get(next), Some(SqlToken::LParen)) {
                let table = word_of(stmt.get(next + 1))?;
                if !matches!(stmt.get(next + 2), Some(SqlToken::RParen)) {
                    return None;
                }
                return has_set_clause(stmt, next + 3).then(|| table.to_owned());
            }
            idx = next;
            continue;
        }
        return has_set_clause(stmt, next).then(|| word.to_owned());
    }
    None
}

fn has_set_clause(stmt: &[SqlToken], idx: usize) -> bool {
    match word_of(stmt.get(idx)) {
        Some("set") => true,
        Some("as") => is_word(stmt.get(idx + 2), "set"),
        Some(_) => is_word(stmt.get(idx + 1), "set"),
        None => false,
    }
}

fn skip_optional_alias(stmt: &[SqlToken], idx: usize) -> usize {
    match (word_of(stmt.get(idx)), word_of(stmt.get(idx + 1))) {
        (Some("as"), Some(_)) => idx + 2,
        (Some(word), _) if !is_non_table_word(word) => idx + 1,
        _ => idx,
    }
}

fn skip_paren_group(stmt: &[SqlToken], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, tok) in stmt.get(open_idx..)?.iter().enumerate() {
        match tok {
            SqlToken::LParen => depth += 1,
            SqlToken::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_idx + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn record_table(
    tables: &mut BTreeMap<String, TableAccess>,
    cte_names: &BTreeSet<String>,
    name: String,
    access: TableAccess,
) {
    if cte_names.contains(&name) {
        return;
    }
    tables
        .entry(name)
        .and_modify(|existing| *existing = existing.merge(access))
        .or_insert(access);
}

fn word_of(tok: Option<&SqlToken>) -> Option<&str> {
    match tok {
        Some(SqlToken::Word(word)) => Some(word.as_str()),
        _ => None,
    }
}

fn is_word(tok: Option<&SqlToken>, expected: &str) -> bool {
    word_of(tok) == Some(expected)
}
