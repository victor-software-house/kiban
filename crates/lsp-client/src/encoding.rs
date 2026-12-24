//! Protocol character offset encoding (`utf-8`, `utf-16`, `utf-32`) and span
//! math.

use serde::{Deserialize, Serialize};

/// Character offset encoding negotiated during server initialization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OffsetEncoding {
    /// Raw byte offsets on each line.
    #[serde(rename = "utf-8", alias = "utf8")]
    Utf8,
    /// Standard 16-bit code units (default protocol fallback).
    #[default]
    #[serde(rename = "utf-16", alias = "utf16")]
    Utf16,
    /// Unicode scalar value offsets on each line.
    #[serde(rename = "utf-32", alias = "utf32")]
    Utf32,
}

impl OffsetEncoding {
    /// Parses a protocol encoding label (`utf-8`, `utf-16`, or `utf-32`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Some(Self::Utf8),
            "utf-16" | "utf16" => Some(Self::Utf16),
            "utf-32" | "utf32" => Some(Self::Utf32),
            _ => None,
        }
    }

    /// Returns the wire string sent in `general.positionEncodings`.
    #[must_use]
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::Utf32 => "utf-32",
        }
    }
}

/// Converts a 0-based `(line, character)` protocol position to a byte offset in
/// `source` under `encoding`.
#[must_use]
pub fn position_to_byte_offset(
    source: &str,
    line: u32,
    character: u32,
    encoding: OffsetEncoding,
) -> usize {
    let target_line = usize::try_from(line).unwrap_or(usize::MAX);
    let target_col = usize::try_from(character).unwrap_or(usize::MAX);
    let mut line_start = 0usize;
    for (idx, chunk) in source.split_inclusive('\n').enumerate() {
        if idx == target_line {
            let trimmed = chunk.strip_suffix('\n').unwrap_or(chunk);
            let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
            return line_start + col_to_byte_offset(trimmed, target_col, encoding);
        }
        line_start += chunk.len();
    }
    source.len()
}

/// Converts a byte offset in `source` into a 0-based `(line, character)` pair
/// under `encoding`.
#[must_use]
pub fn byte_offset_to_position(
    source: &str,
    byte_offset: usize,
    encoding: OffsetEncoding,
) -> (u32, u32) {
    let clamped = byte_offset.min(source.len());
    let prefix = source.get(..clamped).unwrap_or(source);
    let mut line_idx = 0usize;
    let mut last_line_start = 0usize;
    for (idx, b) in prefix.bytes().enumerate() {
        if b == b'\n' {
            line_idx += 1;
            last_line_start = idx + 1;
        }
    }
    let slice = prefix.get(last_line_start..).unwrap_or("");
    let col = match encoding {
        OffsetEncoding::Utf8 => slice.len(),
        OffsetEncoding::Utf16 => slice.encode_utf16().count(),
        OffsetEncoding::Utf32 => slice.chars().count(),
    };
    (
        u32::try_from(line_idx).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}

fn col_to_byte_offset(line_text: &str, target_col: usize, encoding: OffsetEncoding) -> usize {
    match encoding {
        OffsetEncoding::Utf8 => {
            let mut offset = target_col.min(line_text.len());
            while offset > 0 && !line_text.is_char_boundary(offset) {
                offset -= 1;
            }
            offset
        }
        OffsetEncoding::Utf16 => {
            let mut units = 0usize;
            for (byte_idx, ch) in line_text.char_indices() {
                if units >= target_col {
                    return byte_idx;
                }
                units += ch.len_utf16();
            }
            line_text.len()
        }
        OffsetEncoding::Utf32 => {
            for (count, (byte_idx, _)) in line_text.char_indices().enumerate() {
                if count >= target_col {
                    return byte_idx;
                }
            }
            line_text.len()
        }
    }
}
