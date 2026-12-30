//! Structural type-pattern matching for struct-level `#[bok(on(<type>,
//! required))]`.

use kiban_syntax::{Node, rust_scope::split_top_level_args};

use super::ast::{bok_attr_inner, has_bok_required_arg};
use crate::rules::rust::hygiene::compact_text;

pub(super) fn option_field_signature(field_decl: Node<'_>, source: &[u8]) -> Option<String> {
    let ty = field_decl
        .child_by_field_name("type")
        .filter(|ty| ty.kind() == "generic_type")?;
    let base = ty
        .child_by_field_name("type")
        .and_then(|node| compact_text(node, source))?;
    let trimmed_base = base.strip_prefix("::").unwrap_or(&base);
    if !matches!(
        trimmed_base,
        "Option" | "core::option::Option" | "std::option::Option"
    ) {
        return None;
    }
    let raw = ty.utf8_text(source).ok()?.trim();
    (!raw.is_empty()).then(|| raw.to_owned())
}

pub(super) fn is_struct_bok_required_for_option(attr: &str, field_sig: &str) -> bool {
    let norm_sig = strip_option_path_prefix(field_sig);
    let inner_ty = norm_sig
        .strip_prefix("Option")
        .map(str::trim_start)
        .and_then(|rest| rest.strip_prefix('<'))
        .and_then(|rest| rest.strip_suffix('>'))
        .map(str::trim);
    bok_attr_inner(attr)
        .is_some_and(|inner| has_struct_bok_required_for_option(inner, norm_sig, inner_ty))
}

fn has_struct_bok_required_for_option(args: &str, field_sig: &str, inner_ty: Option<&str>) -> bool {
    split_top_level_args(args).into_iter().any(|part| {
        let Some((head, rest)) = part
            .split_once('(')
            .and_then(|(h, r)| r.strip_suffix(')').map(|body| (h.trim(), body)))
        else {
            return false;
        };
        match head {
            "on" => split_first_type_arg(rest).is_some_and(|(first, tail)| {
                has_bok_required_arg(tail)
                    && (type_pattern_matches(first, field_sig)
                        || inner_ty.is_some_and(|inner| type_pattern_matches(first, inner)))
            }),
            scope
                if !scope.is_empty()
                    && !scope.contains('=')
                    && scope
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') =>
            {
                has_struct_bok_required_for_option(rest, field_sig, inner_ty)
            }
            _ => false,
        }
    })
}

fn top_level_delimiters(input: &str, target: u8) -> Vec<usize> {
    let bytes = input.as_bytes();
    let (mut paren, mut bracket, mut brace, mut angle) = (0usize, 0usize, 0usize, 0usize);
    let mut positions = Vec::new();
    for (idx, &byte) in bytes.iter().enumerate() {
        match byte {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'<' if (bracket | brace) == 0 => angle += 1,
            b'>' if (bracket | brace) == 0 && (idx == 0 || bytes.get(idx - 1) != Some(&b'-')) => {
                angle = angle.saturating_sub(1);
            }
            b if b == target && (paren | bracket | brace | angle) == 0 => positions.push(idx),
            _ => {}
        }
    }
    positions
}

fn split_first_type_arg(input: &str) -> Option<(&str, &str)> {
    let idx = *top_level_delimiters(input, b',').first()?;
    Some((input.get(..idx)?.trim(), input.get(idx + 1..)?.trim()))
}

fn split_type_args(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for idx in top_level_delimiters(input, b',') {
        if let Some(piece) = input.get(start..idx) {
            out.push(piece.trim());
        }
        start = idx + 1;
    }
    if let Some(tail) = input.get(start..).map(str::trim)
        && !tail.is_empty()
    {
        out.push(tail);
    }
    out
}

fn split_top_level_semicolon(input: &str) -> Option<(&str, &str)> {
    let idx = *top_level_delimiters(input, b';').last()?;
    Some((input.get(..idx)?.trim(), input.get(idx + 1..)?.trim()))
}

fn strip_keyword_prefix<'a>(input: &'a str, keyword: &str) -> Option<&'a str> {
    input.strip_prefix(keyword).filter(|after| {
        after
            .as_bytes()
            .first()
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
    })
}

fn split_reference_parts(ty: &str) -> Option<(Option<&str>, bool, &str)> {
    let mut rest = ty.trim().strip_prefix('&')?.trim_start();
    let lifetime = if let Some(after_tick) = rest.strip_prefix('\'') {
        let len = after_tick
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        let lt = rest.get(..=len)?;
        rest = rest.get(len + 1..)?.trim_start();
        Some(lt)
    } else {
        None
    };
    let is_mut = if let Some(after_mut) = strip_keyword_prefix(rest, "mut") {
        rest = after_mut.trim_start();
        true
    } else {
        false
    };
    Some((lifetime, is_mut, rest.trim()))
}

fn split_pointer_parts(ty: &str) -> Option<(bool, &str)> {
    let rest = ty.trim().strip_prefix('*')?.trim_start();
    strip_keyword_prefix(rest, "const")
        .map(|after| (false, after.trim()))
        .or_else(|| strip_keyword_prefix(rest, "mut").map(|after| (true, after.trim())))
}

fn strip_option_path_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    let no_root = trimmed.strip_prefix("::").map_or(trimmed, str::trim_start);
    no_root
        .strip_prefix("std::option::")
        .or_else(|| no_root.strip_prefix("core::option::"))
        .map_or(no_root, str::trim_start)
}

fn compact_path(raw: &str) -> String {
    let compact: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    strip_option_path_prefix(&compact).to_owned()
}

fn split_generic_head_args(ty: &str) -> Option<(&str, Vec<&str>)> {
    let trimmed = ty.trim();
    if trimmed.starts_with(['&', '*', '(', '[']) {
        return None;
    }
    let open = trimmed.find('<')?;
    let inner = trimmed.get(open + 1..)?.strip_suffix('>')?;
    Some((trimmed.get(..open)?.trim(), split_type_args(inner)))
}

fn strip_delimited<'a>(
    pat: &'a str,
    actual: &'a str,
    open: char,
    close: char,
) -> Option<(&'a str, &'a str)> {
    pat.trim()
        .strip_prefix(open)
        .and_then(|rest| rest.strip_suffix(close))
        .zip(
            actual
                .trim()
                .strip_prefix(open)
                .and_then(|rest| rest.strip_suffix(close)),
        )
}

fn match_reference_pattern(pat: &str, actual: &str) -> bool {
    let Some(((p_lt, p_mut, p_inner), (a_lt, a_mut, a_inner))) =
        split_reference_parts(pat).zip(split_reference_parts(actual))
    else {
        return false;
    };
    let lt_ok = p_lt.is_none_or(|lt| lt == "'_" || a_lt == Some(lt));
    p_mut == a_mut && lt_ok && type_pattern_matches(p_inner, a_inner)
}

fn match_pointer_pattern(pat: &str, actual: &str) -> bool {
    split_pointer_parts(pat)
        .zip(split_pointer_parts(actual))
        .is_some_and(|((p_mut, p_inner), (a_mut, a_inner))| {
            p_mut == a_mut && type_pattern_matches(p_inner, a_inner)
        })
}

fn match_tuple_pattern(pat: &str, actual: &str) -> bool {
    strip_delimited(pat, actual, '(', ')').is_some_and(|(p_inner, a_inner)| {
        let p_args = split_type_args(p_inner);
        let a_args = split_type_args(a_inner);
        let single_trailing_comma_matches = p_args.len() != 1
            || (p_inner.trim_end().ends_with(',') == a_inner.trim_end().ends_with(','));
        p_args.len() == a_args.len()
            && single_trailing_comma_matches
            && p_args
                .iter()
                .zip(a_args)
                .all(|(p, a)| type_pattern_matches(p, a))
    })
}

fn match_bracket_pattern(pat: &str, actual: &str) -> bool {
    strip_delimited(pat, actual, '[', ']').is_some_and(|(p_inner, a_inner)| {
        match (
            split_top_level_semicolon(p_inner),
            split_top_level_semicolon(a_inner),
        ) {
            (Some((p_elem, p_len)), Some((a_elem, a_len))) => {
                (p_len == "_" || compact_path(p_len) == compact_path(a_len))
                    && type_pattern_matches(p_elem, a_elem)
            }
            (None, None) => type_pattern_matches(p_inner, a_inner),
            _ => false,
        }
    })
}

fn match_generic_pattern(pat: &str, actual: &str) -> bool {
    split_generic_head_args(pat)
        .zip(split_generic_head_args(actual))
        .is_some_and(|((p_head, p_args), (a_head, a_args))| {
            compact_path(p_head) == compact_path(a_head)
                && p_args.len() == a_args.len()
                && p_args
                    .iter()
                    .zip(a_args)
                    .all(|(p, a)| type_pattern_matches(p, a))
        })
}

pub(super) fn type_pattern_matches(pat: &str, actual: &str) -> bool {
    let pat = pat.trim();
    let actual = actual.trim();
    pat == "_"
        || match_reference_pattern(pat, actual)
        || match_pointer_pattern(pat, actual)
        || match_tuple_pattern(pat, actual)
        || match_bracket_pattern(pat, actual)
        || match_generic_pattern(pat, actual)
        || compact_path(pat) == compact_path(actual)
}

#[cfg(test)]
mod tests;
