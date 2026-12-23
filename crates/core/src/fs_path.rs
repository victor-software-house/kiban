//! Shared path, URI, file mode, and JSON helpers for `kiban`.

#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;

use serde_json::Value;

/// Returns the parent directory of a slash-separated path, or `""` at root.
#[must_use]
pub fn parent_dir(rel_path: &str) -> &str {
    rel_path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Returns `true` when `path` is a regular executable file.
///
/// On Unix, checks that the file mode carries any execute bit (`0o111`).
/// On non-Unix platforms, checks whether the file starts with `#!`.
#[must_use]
pub fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    }
    #[cfg(not(unix))]
    {
        fs::read_to_string(path).is_ok_and(|text| text.starts_with("#!"))
    }
}

/// Decodes `%XX` UTF-8 escapes in URIs and file URLs.
///
/// Returns `None` on short escapes, bad hex bytes, or invalid UTF-8.
#[must_use]
pub fn percent_decode(input: &str) -> Option<String> {
    let mut bytes = input.bytes();
    let mut out = Vec::with_capacity(input.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hi = hex_nibble(bytes.next()?)?;
            let lo = hex_nibble(bytes.next()?)?;
            out.push((hi << 4) | lo);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

/// Reads an optional array of strings at `root[section][key]`.
#[must_use]
pub fn read_json_string_list(root: &Value, section: &str, key: &str) -> Option<Vec<String>> {
    let arr = root.get(section)?.get(key)?.as_array()?;
    Some(
        arr.iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
    )
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
