//! Mutation checks for output bindings and `&mut` captures.

mod mask;

use kiban_syntax::lang::Language;

use self::mask::mask_comments_and_strings;

/// How a variable is mutated inside a code slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MutationShape {
    /// Only read (no assignments or mutating calls).
    ReadOnly,
    /// Mutated through method calls, index writes, or `&mut` borrows.
    MethodOrIndex,
    /// Directly reassigned (`x = ...` or `x += ...`).
    DirectAssign,
}

const READ_ONLY_RUST_METHODS: &[&str] = &[
    "len",
    "is_empty",
    "capacity",
    "iter",
    "into_iter",
    "get",
    "first",
    "last",
    "clone",
    "contains",
    "contains_key",
    "as_slice",
    "as_str",
    "as_bytes",
    "as_ref",
    "to_vec",
    "to_owned",
    "to_string",
    "starts_with",
    "ends_with",
    "chars",
    "bytes",
    "lines",
    "split",
    "trim",
    "keys",
    "values",
    "count",
    "max",
    "min",
    "abs",
    "copied",
    "cloned",
    "eq",
    "cmp",
    "hash",
    "fmt",
    "deref",
    "join",
    "concat",
    "binary_search",
    "binary_search_by",
    "binary_search_by_key",
    "windows",
    "chunks",
    "chunks_exact",
    "is_some",
    "is_none",
    "is_ok",
    "is_err",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
];

/// Returns `true` when `var_name` is mutated anywhere inside `source`.
pub(super) fn is_mutated_in_code(lang: Language, var_name: &str, source: &str) -> bool {
    !matches!(
        classify_var_mutation(lang, var_name, source),
        MutationShape::ReadOnly
    )
}

/// Checks how `var_name` changes inside `source`.
pub(super) fn classify_var_mutation(lang: Language, var_name: &str, source: &str) -> MutationShape {
    let needle = var_name.as_bytes();
    if needle.is_empty() {
        return MutationShape::ReadOnly;
    }
    let code = mask_comments_and_strings(lang, source);
    let bytes = code.as_bytes();
    let mut idx = 0usize;
    let mut saw_method_or_index = false;
    while idx < bytes.len() {
        if bytes.get(idx).is_some_and(|&b| is_ident_char(b)) {
            let start = idx;
            while bytes.get(idx).is_some_and(|&b| is_ident_char(b)) {
                idx += 1;
            }
            if bytes.get(start..idx) == Some(needle) {
                let preceded_by_dot =
                    trim_ascii_end(bytes.get(..start).unwrap_or(&[])).ends_with(b".");
                if preceded_by_dot {
                    continue;
                }
                if has_following_assign_op(lang, bytes, idx)
                    || is_multi_target_assign_lhs(bytes, start, idx)
                {
                    return MutationShape::DirectAssign;
                }
                if has_preceding_mut_op(lang, bytes, start) {
                    if lang == Language::Rust {
                        saw_method_or_index = true;
                    } else {
                        return MutationShape::DirectAssign;
                    }
                }
                if lang == Language::Rust && has_rust_in_place_mutation(bytes, idx) {
                    saw_method_or_index = true;
                }
            }
        } else {
            idx += 1;
        }
    }
    if saw_method_or_index {
        MutationShape::MethodOrIndex
    } else {
        MutationShape::ReadOnly
    }
}

/// Returns `true` when every use of `var_name` in `source` is a `.` or `[`
/// receiver so `&mut T` keeps valid Rust syntax.
pub(super) fn rust_ident_safe_as_mut_ref(var_name: &str, source: &str) -> bool {
    let needle = var_name.as_bytes();
    if needle.is_empty() {
        return false;
    }
    let code = mask_comments_and_strings(Language::Rust, source);
    let bytes = code.as_bytes();
    let mut idx = 0usize;
    let mut saw_any = false;
    while idx < bytes.len() {
        if bytes.get(idx).is_some_and(|&b| is_ident_char(b)) {
            let start = idx;
            while bytes.get(idx).is_some_and(|&b| is_ident_char(b)) {
                idx += 1;
            }
            if bytes.get(start..idx) == Some(needle) {
                let before = trim_ascii_end(bytes.get(..start).unwrap_or(&[]));
                if before.ends_with(b".") || before.ends_with(b"::") {
                    continue;
                }
                saw_any = true;
                let after = trim_ascii_start(bytes.get(idx..).unwrap_or(&[]));
                let is_receiver = matches!(after.first().copied(), Some(b'.' | b'['));
                if !is_receiver {
                    return false;
                }
            }
        } else {
            idx += 1;
        }
    }
    saw_any
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_multi_target_assign_lhs(bytes: &[u8], ident_start: usize, ident_end: usize) -> bool {
    let mut saw_separator = false;
    let mut pos = skip_ascii_ws(bytes, ident_end);
    let mut found_assign = false;
    while let Some(&b) = bytes.get(pos) {
        match b {
            b',' | b']' | b')' | b'}' => {
                saw_separator = true;
                pos = skip_ascii_ws(bytes, pos + 1);
            }
            b'[' => {
                let Some(next) = skip_bracket_group(bytes, pos) else {
                    return false;
                };
                pos = skip_ascii_ws(bytes, next);
            }
            b'.' | b':' | b'*' => {
                pos = skip_ascii_ws(bytes, pos + 1);
            }
            b'=' => {
                let prev = pos.checked_sub(1).and_then(|p| bytes.get(p).copied());
                let next = bytes.get(pos + 1).copied();
                found_assign = saw_separator
                    && !matches!(prev, Some(b':' | b'!' | b'<' | b'>' | b'='))
                    && !matches!(next, Some(b'=' | b'>'));
                break;
            }
            b if is_ident_char(b) => {
                while bytes.get(pos).is_some_and(|&c| is_ident_char(c)) {
                    pos += 1;
                }
                pos = skip_ascii_ws(bytes, pos);
            }
            _ => break,
        }
    }
    found_assign && lhs_prefix_is_pure_targets(bytes, ident_start)
}

fn lhs_prefix_is_pure_targets(bytes: &[u8], ident_start: usize) -> bool {
    let prefix = bytes.get(..ident_start).unwrap_or(&[]);
    let stmt_start = prefix
        .iter()
        .rposition(|&b| matches!(b, b';' | b'\n' | b'{'))
        .map_or(0, |p| p + 1);
    let slice = prefix.get(stmt_start..).unwrap_or(&[]);
    let mut pos = 0usize;
    while let Some(&b) = slice.get(pos) {
        match b {
            b' ' | b'\t' | b'\r' | b',' | b'.' | b'[' | b']' | b'*' => pos += 1,
            b'(' => {
                let before = trim_ascii_end(slice.get(..pos).unwrap_or(&[]));
                if before.last().is_some_and(|&c| is_ident_char(c)) {
                    return false;
                }
                pos += 1;
            }
            b if is_ident_char(b) => {
                let word_start = pos;
                while slice.get(pos).is_some_and(|&c| is_ident_char(c)) {
                    pos += 1;
                }
                let word = slice.get(word_start..pos).unwrap_or(&[]);
                if matches!(
                    word,
                    b"let"
                        | b"const"
                        | b"var"
                        | b"local"
                        | b"fn"
                        | b"func"
                        | b"function"
                        | b"for"
                        | b"if"
                        | b"while"
                        | b"return"
                        | b"case"
                        | b"type"
                        | b"match"
                ) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn has_preceding_mut_op(lang: Language, bytes: &[u8], ident_start: usize) -> bool {
    let before = bytes.get(..ident_start).unwrap_or(&[]);
    let trimmed = trim_ascii_end(before);
    match lang {
        Language::Rust => trimmed.strip_suffix(b"mut").is_some_and(|rest| {
            rest.last().is_none_or(|&b| !is_ident_char(b)) && trim_ascii_end(rest).ends_with(b"&")
        }),
        Language::TypeScript | Language::Tsx => {
            trimmed.ends_with(b"++") || trimmed.ends_with(b"--")
        }
        Language::Go
        | Language::Luau
        | Language::Swift
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => false,
    }
}

fn has_following_assign_op(lang: Language, bytes: &[u8], ident_end: usize) -> bool {
    let after = trim_ascii_start(bytes.get(ident_end..).unwrap_or(&[]));
    let first = after.first().copied();
    let second = after.get(1).copied();
    let third = after.get(2).copied();
    let plain_assign = first == Some(b'=') && !matches!(second, Some(b'=' | b'>'));
    let compound_assign = matches!(
        (first, second),
        (
            Some(b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'),
            Some(b'=')
        )
    ) || matches!(
        (first, second, third),
        (Some(b'<'), Some(b'<'), Some(b'=')) | (Some(b'>'), Some(b'>'), Some(b'='))
    );
    let inc_dec = matches!(lang, Language::TypeScript | Language::Tsx | Language::Go)
        && matches!(
            (first, second),
            (Some(b'+'), Some(b'+')) | (Some(b'-'), Some(b'-'))
        );
    plain_assign || compound_assign || inc_dec
}

fn has_rust_in_place_mutation(bytes: &[u8], ident_end: usize) -> bool {
    let mut pos = skip_ascii_ws(bytes, ident_end);
    let mut saw_access = false;
    while let Some(&ch) = bytes.get(pos) {
        match ch {
            b'.' => {
                saw_access = true;
                let member_start = skip_ascii_ws(bytes, pos + 1);
                pos = member_start;
                while bytes.get(pos).is_some_and(|&b| is_ident_char(b)) {
                    pos += 1;
                }
                let member_name = bytes
                    .get(member_start..pos)
                    .and_then(|slice| str::from_utf8(slice).ok())
                    .unwrap_or("");
                pos = skip_ascii_ws(bytes, pos);
                let is_call = bytes
                    .get(pos..)
                    .is_some_and(|tail| tail.starts_with(b"(") || tail.starts_with(b"::<"));
                if is_call {
                    if !READ_ONLY_RUST_METHODS.contains(&member_name) {
                        return true;
                    }
                    break;
                }
            }
            b'[' => {
                saw_access = true;
                let Some(next) = skip_bracket_group(bytes, pos) else {
                    return true;
                };
                pos = skip_ascii_ws(bytes, next);
            }
            _ => break,
        }
    }
    saw_access && has_following_assign_op(Language::Rust, bytes, pos)
}

fn skip_ascii_ws(bytes: &[u8], mut pos: usize) -> usize {
    while bytes.get(pos).is_some_and(u8::is_ascii_whitespace) {
        pos += 1;
    }
    pos
}

fn skip_bracket_group(bytes: &[u8], open_pos: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = open_pos;
    while let Some(&b) = bytes.get(pos) {
        match b {
            b'[' => depth += 1,
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(pos + 1);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

fn trim_ascii_start(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if first.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

fn trim_ascii_end(mut slice: &[u8]) -> &[u8] {
    while let Some((&last, rest)) = slice.split_last() {
        if last.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}
