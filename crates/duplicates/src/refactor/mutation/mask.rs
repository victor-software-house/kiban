//! Masks comments and strings before mutation scans.

use kiban_syntax::lang::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockCommentNesting {
    Nested,
    Flat,
}

/// Masks comments and string bodies with spaces while keeping line breaks.
pub(super) fn mask_comments_and_strings(lang: Language, source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while let Some(&b) = bytes.get(idx) {
        if let Some(next) = try_skip_comment(lang, bytes, idx, &mut out) {
            idx = next;
        } else if let Some(next) = try_skip_string(lang, bytes, idx, &mut out) {
            idx = next;
        } else {
            out.push(b);
            idx += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| source.to_owned())
}

fn push_masked(slice: &[u8], out: &mut Vec<u8>) {
    for &b in slice {
        out.push(if b == b'\n' { b'\n' } else { b' ' });
    }
}

fn try_skip_comment(
    lang: Language,
    bytes: &[u8],
    start: usize,
    out: &mut Vec<u8>,
) -> Option<usize> {
    let tail = bytes.get(start..)?;
    match lang {
        Language::Luau => {
            if tail.starts_with(b"--[[") {
                let end = find_subslice(bytes, start + 4, b"]]").map_or(bytes.len(), |p| p + 2);
                push_masked(bytes.get(start..end)?, out);
                Some(end)
            } else if tail.starts_with(b"--") {
                let end = find_byte(bytes, start + 2, b'\n').unwrap_or(bytes.len());
                push_masked(bytes.get(start..end)?, out);
                Some(end)
            } else {
                None
            }
        }
        Language::Bash | Language::Nix | Language::Toml | Language::Yaml => {
            if tail.starts_with(b"#") {
                let end = find_byte(bytes, start + 1, b'\n').unwrap_or(bytes.len());
                push_masked(bytes.get(start..end)?, out);
                Some(end)
            } else {
                None
            }
        }
        Language::Rust | Language::Swift => {
            skip_c_style_comment(bytes, start, tail, BlockCommentNesting::Nested, out)
        }
        Language::Go | Language::TypeScript | Language::Tsx => {
            skip_c_style_comment(bytes, start, tail, BlockCommentNesting::Flat, out)
        }
    }
}

fn skip_c_style_comment(
    bytes: &[u8],
    start: usize,
    tail: &[u8],
    nesting: BlockCommentNesting,
    out: &mut Vec<u8>,
) -> Option<usize> {
    if tail.starts_with(b"//") {
        let end = find_byte(bytes, start + 2, b'\n').unwrap_or(bytes.len());
        push_masked(bytes.get(start..end)?, out);
        Some(end)
    } else if tail.starts_with(b"/*") {
        let end = scan_block_comment(bytes, start + 2, nesting);
        push_masked(bytes.get(start..end)?, out);
        Some(end)
    } else {
        None
    }
}

fn scan_block_comment(bytes: &[u8], mut pos: usize, nesting: BlockCommentNesting) -> usize {
    let mut depth = 1usize;
    while let Some(&b) = bytes.get(pos) {
        if nesting == BlockCommentNesting::Nested && b == b'/' && bytes.get(pos + 1) == Some(&b'*')
        {
            depth += 1;
            pos += 2;
        } else if b == b'*' && bytes.get(pos + 1) == Some(&b'/') {
            depth = depth.saturating_sub(1);
            pos += 2;
            if depth == 0 {
                return pos;
            }
        } else {
            pos += 1;
        }
    }
    bytes.len()
}

fn try_skip_string(lang: Language, bytes: &[u8], start: usize, out: &mut Vec<u8>) -> Option<usize> {
    let b = *bytes.get(start)?;
    if lang == Language::Rust
        && let Some(end) = try_scan_rust_raw_string(bytes, start)
    {
        out.push(b'"');
        push_masked(bytes.get(start + 1..end.saturating_sub(1))?, out);
        out.push(b'"');
        return Some(end);
    }
    match b {
        b'"' => {
            let end = scan_quoted_string(bytes, start + 1, b'"');
            out.push(b'"');
            push_masked(bytes.get(start + 1..end.saturating_sub(1))?, out);
            out.push(b'"');
            Some(end)
        }
        b'\'' if matches!(lang, Language::TypeScript | Language::Tsx | Language::Luau) => {
            let end = scan_quoted_string(bytes, start + 1, b'\'');
            out.push(b'\'');
            push_masked(bytes.get(start + 1..end.saturating_sub(1))?, out);
            out.push(b'\'');
            Some(end)
        }
        b'\'' if matches!(lang, Language::Rust | Language::Go) => {
            let end = try_scan_char_literal(bytes, start)?;
            out.push(b'\'');
            push_masked(bytes.get(start + 1..end.saturating_sub(1))?, out);
            out.push(b'\'');
            Some(end)
        }
        b'`' if lang == Language::Go => {
            let end = find_byte(bytes, start + 1, b'`').map_or(bytes.len(), |p| p + 1);
            out.push(b'`');
            push_masked(bytes.get(start + 1..end.saturating_sub(1))?, out);
            out.push(b'`');
            Some(end)
        }
        b'`' if matches!(lang, Language::TypeScript | Language::Tsx | Language::Luau) => {
            Some(mask_template_literal(lang, bytes, start, out))
        }
        _ => None,
    }
}

fn try_scan_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let prev = start.checked_sub(1).and_then(|p| bytes.get(p).copied());
    let mut pos = match (
        prev.is_some_and(super::is_ident_char),
        bytes.get(start),
        bytes.get(start + 1),
    ) {
        (false, Some(b'b' | b'c'), Some(b'r')) => start + 2,
        (false, Some(b'r'), _) => start + 1,
        _ => return None,
    };
    let mut hashes = 0usize;
    while bytes.get(pos) == Some(&b'#') {
        hashes += 1;
        pos += 1;
    }
    (bytes.get(pos) == Some(&b'"')).then(|| {
        pos += 1;
        while pos < bytes.len() {
            if bytes.get(pos) == Some(&b'"')
                && bytes
                    .get(pos + 1..pos + 1 + hashes)
                    .is_some_and(|s| s.iter().all(|&c| c == b'#'))
            {
                return pos + 1 + hashes;
            }
            pos += 1;
        }
        bytes.len()
    })
}

fn try_scan_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 1;
    match bytes.get(pos).copied()? {
        b'\\' => {
            pos += 2;
            while let Some(&b) = bytes.get(pos) {
                match b {
                    b'\'' => return Some(pos + 1),
                    b'\n' => return None,
                    _ if pos - start > 12 => return None,
                    _ => pos += 1,
                }
            }
            None
        }
        b'\n' | b'\'' => None,
        first => {
            let char_len = match first {
                0..=0x7f => 1,
                0x80..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xff => 4,
            };
            (bytes.get(pos + char_len) == Some(&b'\'')).then_some(pos + char_len + 1)
        }
    }
}

fn scan_quoted_string(bytes: &[u8], mut pos: usize, quote: u8) -> usize {
    while let Some(&b) = bytes.get(pos) {
        match b {
            b'\\' => pos = (pos + 2).min(bytes.len()),
            ch if ch == quote => return pos + 1,
            _ => pos += 1,
        }
    }
    bytes.len()
}

fn mask_template_literal(lang: Language, bytes: &[u8], start: usize, out: &mut Vec<u8>) -> usize {
    out.push(b'`');
    let mut pos = start + 1;
    let is_luau = lang == Language::Luau;
    while let Some(&b) = bytes.get(pos) {
        match b {
            b'\\' => {
                let end = (pos + 2).min(bytes.len());
                if let Some(chunk) = bytes.get(pos..end) {
                    push_masked(chunk, out);
                }
                pos = end;
            }
            b'`' => {
                out.push(b'`');
                return pos + 1;
            }
            b'$' if !is_luau && bytes.get(pos + 1) == Some(&b'{') => {
                out.extend_from_slice(b"${");
                pos = copy_braced_interpolation(lang, bytes, pos + 2, out);
            }
            b'{' if is_luau => {
                out.push(b'{');
                pos = copy_braced_interpolation(lang, bytes, pos + 1, out);
            }
            _ => {
                out.push(if b == b'\n' { b'\n' } else { b' ' });
                pos += 1;
            }
        }
    }
    bytes.len()
}

fn copy_braced_interpolation(
    lang: Language,
    bytes: &[u8],
    mut pos: usize,
    out: &mut Vec<u8>,
) -> usize {
    let mut depth = 1usize;
    while let Some(&b) = bytes.get(pos) {
        if let Some(next) = try_skip_comment(lang, bytes, pos, out) {
            pos = next;
        } else if let Some(next) = try_skip_string(lang, bytes, pos, out) {
            pos = next;
        } else {
            out.push(b);
            pos += 1;
            match b {
                b'{' => depth += 1,
                b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return pos;
                    }
                }
                _ => {}
            }
        }
    }
    bytes.len()
}

fn find_byte(bytes: &[u8], start: usize, target: u8) -> Option<usize> {
    bytes
        .get(start..)?
        .iter()
        .position(|&b| b == target)
        .map(|offset| start + offset)
}

fn find_subslice(bytes: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
    bytes
        .get(start..)?
        .windows(needle.len())
        .position(|win| win == needle)
        .map(|offset| start + offset)
}
