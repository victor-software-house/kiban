//! Streaming Source Code Intelligence Protocol (SCIP) `index.scip` reader.
//!
//! Decodes `Index`, `Document`, `Occurrence`, `SymbolInformation`, and
//! `Relationship` messages with a compact hand-written wire reader and no
//! protobuf runtime crates.

#[cfg(test)]
mod tests;
mod wire;

use std::{
    fs::{self, File},
    io::{BufReader, Read},
    path::Path,
};

use kiban_core::error::KibanError;

use self::wire::{SliceCursor, StreamCursor, WireEncoding};

/// SCIP `SymbolRole` bitflags from `scip.proto`.
pub mod symbol_role {
    /// Symbol definition (`0x1`).
    pub const DEFINITION: u32 = 0x1;
    /// Import binding (`0x2`).
    pub const IMPORT: u32 = 0x2;
    /// Write access (`0x4`).
    pub const WRITE_ACCESS: u32 = 0x4;
    /// Read access (`0x8`).
    pub const READ_ACCESS: u32 = 0x8;
    /// Generated symbol (`0x10`).
    pub const GENERATED: u32 = 0x10;
    /// Test symbol (`0x20`).
    pub const TEST: u32 = 0x20;
    /// Forward definition (`0x40`).
    pub const FORWARD_DEFINITION: u32 = 0x40;
}

/// Compact bitmask of SCIP `Relationship` boolean flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelationshipFlags(u8);

impl RelationshipFlags {
    /// `Relationship.is_reference`.
    pub const REFERENCE: u8 = 1 << 0;
    /// `Relationship.is_implementation`.
    pub const IMPLEMENTATION: u8 = 1 << 1;
    /// `Relationship.is_type_definition`.
    pub const TYPE_DEFINITION: u8 = 1 << 2;
    /// `Relationship.is_definition`.
    pub const DEFINITION: u8 = 1 << 3;

    /// Creates a bitmask from raw flags.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0x0f)
    }

    /// Returns `true` when `is_reference` is set.
    #[must_use]
    pub const fn is_reference(self) -> bool {
        (self.0 & Self::REFERENCE) != 0
    }

    /// Returns `true` when `is_implementation` is set.
    #[must_use]
    pub const fn is_implementation(self) -> bool {
        (self.0 & Self::IMPLEMENTATION) != 0
    }

    /// Returns `true` when `is_type_definition` is set.
    #[must_use]
    pub const fn is_type_definition(self) -> bool {
        (self.0 & Self::TYPE_DEFINITION) != 0
    }

    /// Returns `true` when `is_definition` is set.
    #[must_use]
    pub const fn is_definition(self) -> bool {
        (self.0 & Self::DEFINITION) != 0
    }
}

/// Zero-indexed SCIP occurrence range (`[start_line, start_col, end_line,
/// end_col]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScipRange {
    /// 0-indexed start line.
    pub start_line: u32,
    /// 0-indexed start character column.
    pub start_col: u32,
    /// 0-indexed end line.
    pub end_line: u32,
    /// 0-indexed end character column.
    pub end_col: u32,
}

impl ScipRange {
    /// Returns the 1-indexed start line for diagnostics and line-bounds checks.
    #[must_use]
    pub fn start_line_one_based(self) -> usize {
        usize::try_from(self.start_line)
            .unwrap_or(usize::MAX)
            .saturating_add(1)
    }

    /// Returns the 1-indexed end line for line-bounds checks.
    #[must_use]
    pub fn end_line_one_based(self) -> usize {
        usize::try_from(self.end_line)
            .unwrap_or(usize::MAX)
            .saturating_add(1)
    }
}

/// One decoded SCIP `Occurrence` inside a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScipOccurrence {
    /// Occurrence source range.
    pub range: ScipRange,
    /// Canonical SCIP symbol identifier.
    pub symbol: String,
    /// SCIP `SymbolRole` bitmask.
    pub symbol_roles: u32,
}

impl ScipOccurrence {
    /// Returns `true` when the `Definition` bit is set.
    #[must_use]
    pub const fn is_definition(&self) -> bool {
        (self.symbol_roles & symbol_role::DEFINITION) != 0
    }

    /// Returns `true` when this occurrence references (rather than defines) the
    /// symbol.
    #[must_use]
    pub const fn is_reference(&self) -> bool {
        !self.is_definition() && !self.symbol.is_empty()
    }
}

/// One decoded SCIP `Relationship` attached to a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScipRelationship {
    /// Target SCIP symbol identifier.
    pub symbol: String,
    /// Relationship kind flags (`is_implementation`, `is_type_definition`,
    /// etc.).
    pub flags: RelationshipFlags,
}

/// One decoded SCIP `SymbolInformation` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScipSymbol {
    /// Canonical SCIP symbol identifier.
    pub symbol: String,
    /// Optional human-readable display name.
    pub display_name: Option<String>,
    /// Optional enclosing symbol identifier.
    pub enclosing_symbol: Option<String>,
    /// Outgoing symbol relationships.
    pub relationships: Vec<ScipRelationship>,
}

impl ScipSymbol {
    /// Builds a [`ScipSymbol`] from its canonical ID, display name, enclosing
    /// symbol, and outgoing relationships.
    #[must_use]
    pub const fn new(
        symbol: String,
        display_name: Option<String>,
        enclosing_symbol: Option<String>,
        relationships: Vec<ScipRelationship>,
    ) -> Self {
        Self {
            symbol,
            display_name,
            enclosing_symbol,
            relationships,
        }
    }
}

/// One decoded SCIP `Document`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScipDocument {
    /// Repository-relative POSIX file path.
    pub relative_path: String,
    /// Optional SCIP language string.
    pub language: Option<String>,
    /// BLAKE3 digest of embedded `Document.text`, when present.
    pub text_blake3: Option<[u8; 32]>,
    /// Decoded occurrences in source order.
    pub occurrences: Vec<ScipOccurrence>,
    /// Decoded symbol metadata and relationships.
    pub symbols: Vec<ScipSymbol>,
}

/// Collected SCIP index returned by [`read_scip_file`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScipIndex {
    /// Decoded documents.
    pub documents: Vec<ScipDocument>,
    /// Decoded external symbol records.
    pub external_symbols: Vec<ScipSymbol>,
}

/// Summary counters returned by [`stream_scip_file`] and [`read_scip_reader`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScipStreamStats {
    /// Total bytes read from the input stream.
    pub bytes_read: u64,
    /// Total `Document` messages streamed.
    pub documents: usize,
    /// Total `external_symbols` records decoded.
    pub external_symbols: usize,
}

/// Extracts the trailing identifier name from a canonical SCIP symbol string.
///
/// For example, `rust-analyzer cargo app 0.1.0 mod/Client#connect().` yields
/// `"connect"`, and `pkg/Service#` yields `"Service"`.
#[must_use]
pub fn extract_short_symbol_name(scip_symbol: &str) -> &str {
    let trimmed = scip_symbol
        .trim()
        .trim_end_matches('.')
        .trim_end_matches('#')
        .trim_end_matches('/');
    let without_parens = trimmed
        .strip_suffix("()")
        .or_else(|| {
            trimmed
                .rfind('(')
                .filter(|_| trimmed.ends_with(')'))
                .and_then(|idx| trimmed.get(..idx))
        })
        .unwrap_or(trimmed);
    let tail = without_parens
        .rsplit(['/', '#', '.', ' ', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or(without_parens);
    tail.trim_matches('`')
}

/// Streams an `index.scip` file from disk one `Document` at a time while
/// enforcing `max_bytes`.
///
/// # Errors
///
/// Returns [`KibanError::OutOfRange`] when the file exceeds `max_bytes`,
/// [`KibanError::Io`] on read errors, or [`KibanError::Parse`] on malformed
/// protobuf wire bytes.
pub fn stream_scip_file<F>(
    path: &Path,
    max_bytes: u64,
    on_document: F,
) -> Result<ScipStreamStats, KibanError>
where
    F: FnMut(ScipDocument) -> Result<(), KibanError>,
{
    let meta = fs::metadata(path).map_err(|err| KibanError::io(path, err))?;
    if meta.len() > max_bytes {
        return Err(KibanError::out_of_range(
            format!("artifact `{}` size", path.display()),
            meta.len(),
            format!("exceeds max_artifact_bytes cap ({max_bytes})"),
        ));
    }
    let file = File::open(path).map_err(|err| KibanError::io(path, err))?;
    let reader = BufReader::new(file);
    read_scip_reader(
        reader,
        max_bytes,
        &path.display().to_string(),
        on_document,
        |_| {},
    )
}

/// Reads an entire `index.scip` file into a [`ScipIndex`] while enforcing
/// `max_bytes`.
///
/// # Errors
///
/// Returns [`KibanError`] when the file exceeds `max_bytes`, cannot be read,
/// or contains malformed protobuf wire data.
pub fn read_scip_file(path: &Path, max_bytes: u64) -> Result<ScipIndex, KibanError> {
    let meta = fs::metadata(path).map_err(|err| KibanError::io(path, err))?;
    if meta.len() > max_bytes {
        return Err(KibanError::out_of_range(
            format!("artifact `{}` size", path.display()),
            meta.len(),
            format!("exceeds max_artifact_bytes cap ({max_bytes})"),
        ));
    }
    let file = File::open(path).map_err(|err| KibanError::io(path, err))?;
    let mut index = ScipIndex::default();
    let _ = read_scip_reader(
        BufReader::new(file),
        max_bytes,
        &path.display().to_string(),
        |doc| {
            index.documents.push(doc);
            Ok(())
        },
        |sym| index.external_symbols.push(sym),
    )?;
    Ok(index)
}

/// Sans-IO streaming decoder for an `index.scip` reader.
///
/// # Errors
///
/// Returns [`KibanError`] on byte-cap overflow, I/O errors, malformed wire
/// encoding, or callback failure.
pub fn read_scip_reader<R, F, E>(
    mut reader: R,
    max_bytes: u64,
    artifact_label: &str,
    mut on_document: F,
    mut on_external_symbol: E,
) -> Result<ScipStreamStats, KibanError>
where
    R: Read,
    F: FnMut(ScipDocument) -> Result<(), KibanError>,
    E: FnMut(ScipSymbol),
{
    decode_scip_stream(
        &mut reader,
        max_bytes,
        artifact_label,
        &mut on_document,
        &mut on_external_symbol,
    )
}

fn decode_scip_stream(
    reader: &mut dyn Read,
    max_bytes: u64,
    artifact_label: &str,
    on_document: &mut dyn FnMut(ScipDocument) -> Result<(), KibanError>,
    on_external_symbol: &mut dyn FnMut(ScipSymbol),
) -> Result<ScipStreamStats, KibanError> {
    let mut cursor = StreamCursor::new(reader, max_bytes, artifact_label);
    let mut scratch = Vec::new();
    let mut stats = ScipStreamStats::default();

    while let Some((field_num, wire)) = cursor.read_tag()? {
        match (field_num, wire) {
            (2, WireEncoding::Bytes) => {
                cursor.read_len_delimited_into(&mut scratch)?;
                let doc = decode_document(&scratch)?;
                on_document(doc)?;
                stats.documents += 1;
            }
            (3, WireEncoding::Bytes) => {
                cursor.read_len_delimited_into(&mut scratch)?;
                let sym = decode_symbol(&scratch)?;
                on_external_symbol(sym);
                stats.external_symbols += 1;
            }
            (_, other_wire) => cursor.skip_field(other_wire)?,
        }
    }

    stats.bytes_read = cursor.bytes_read();
    Ok(stats)
}

fn decode_document(bytes: &[u8]) -> Result<ScipDocument, KibanError> {
    let mut cursor = SliceCursor::new(bytes);
    let mut relative_path = String::new();
    let mut language = None;
    let mut text_blake3 = None;
    let mut occurrences = Vec::new();
    let mut symbols = Vec::new();

    while let Some((field_num, wire)) = cursor.read_tag()? {
        match (field_num, wire) {
            (1, WireEncoding::Bytes) => {
                relative_path = cursor.read_str()?.replace('\\', "/");
            }
            (2, WireEncoding::Bytes) => {
                occurrences.push(decode_occurrence(cursor.read_bytes()?)?);
            }
            (3, WireEncoding::Bytes) => {
                symbols.push(decode_symbol(cursor.read_bytes()?)?);
            }
            (4, WireEncoding::Bytes) => {
                language = Some(cursor.read_str()?.to_owned());
            }
            (5, WireEncoding::Bytes) => {
                text_blake3 = Some(*blake3::hash(cursor.read_bytes()?).as_bytes());
            }
            (_, other_wire) => cursor.skip_field(other_wire)?,
        }
    }

    Ok(ScipDocument {
        relative_path,
        language,
        text_blake3,
        occurrences,
        symbols,
    })
}

fn decode_occurrence(bytes: &[u8]) -> Result<ScipOccurrence, KibanError> {
    let mut cursor = SliceCursor::new(bytes);
    let mut raw_range: Vec<u32> = Vec::with_capacity(4);
    let mut symbol = String::new();
    let mut symbol_roles = 0u32;

    while let Some((field_num, wire)) = cursor.read_tag()? {
        match (field_num, wire) {
            (1, WireEncoding::Bytes) => {
                let mut inner = SliceCursor::new(cursor.read_bytes()?);
                while !inner.is_empty() {
                    raw_range.push(u32::try_from(inner.read_varint()?).unwrap_or(0));
                }
            }
            (1, WireEncoding::Varint) => {
                raw_range.push(u32::try_from(cursor.read_varint()?).unwrap_or(0));
            }
            (2, WireEncoding::Bytes) => {
                cursor.read_str()?.clone_into(&mut symbol);
            }
            (3, WireEncoding::Varint) => {
                symbol_roles = u32::try_from(cursor.read_varint()?).unwrap_or(0);
            }
            (_, other_wire) => cursor.skip_field(other_wire)?,
        }
    }

    let range = match raw_range.as_slice() {
        [start_line, start_col, end_col] => ScipRange {
            start_line: *start_line,
            start_col: *start_col,
            end_line: *start_line,
            end_col: *end_col,
        },
        [start_line, start_col, end_line, end_col, ..] => ScipRange {
            start_line: *start_line,
            start_col: *start_col,
            end_line: *end_line,
            end_col: *end_col,
        },
        _ => ScipRange::default(),
    };

    Ok(ScipOccurrence {
        range,
        symbol,
        symbol_roles,
    })
}

fn decode_symbol(bytes: &[u8]) -> Result<ScipSymbol, KibanError> {
    let mut cursor = SliceCursor::new(bytes);
    let mut symbol = String::new();
    let mut display_name = None;
    let mut enclosing_symbol = None;
    let mut relationships = Vec::new();

    while let Some((field_num, wire)) = cursor.read_tag()? {
        match (field_num, wire) {
            (1, WireEncoding::Bytes) => {
                cursor.read_str()?.clone_into(&mut symbol);
            }
            (4, WireEncoding::Bytes) => {
                relationships.push(decode_relationship(cursor.read_bytes()?)?);
            }
            (6, WireEncoding::Bytes) => {
                let text = cursor.read_str()?;
                if !text.is_empty() {
                    display_name = Some(text.to_owned());
                }
            }
            (8, WireEncoding::Bytes) => {
                let text = cursor.read_str()?;
                if !text.is_empty() {
                    enclosing_symbol = Some(text.to_owned());
                }
            }
            (_, other_wire) => cursor.skip_field(other_wire)?,
        }
    }

    Ok(ScipSymbol {
        symbol,
        display_name,
        enclosing_symbol,
        relationships,
    })
}

fn decode_relationship(bytes: &[u8]) -> Result<ScipRelationship, KibanError> {
    let mut cursor = SliceCursor::new(bytes);
    let mut symbol = String::new();
    let mut bits = 0u8;

    while let Some((field_num, wire)) = cursor.read_tag()? {
        match (field_num, wire) {
            (1, WireEncoding::Bytes) => {
                cursor.read_str()?.clone_into(&mut symbol);
            }
            (2, WireEncoding::Varint) => {
                if cursor.read_varint()? != 0 {
                    bits |= RelationshipFlags::REFERENCE;
                }
            }
            (3, WireEncoding::Varint) => {
                if cursor.read_varint()? != 0 {
                    bits |= RelationshipFlags::IMPLEMENTATION;
                }
            }
            (4, WireEncoding::Varint) => {
                if cursor.read_varint()? != 0 {
                    bits |= RelationshipFlags::TYPE_DEFINITION;
                }
            }
            (5, WireEncoding::Varint) => {
                if cursor.read_varint()? != 0 {
                    bits |= RelationshipFlags::DEFINITION;
                }
            }
            (_, other_wire) => cursor.skip_field(other_wire)?,
        }
    }

    Ok(ScipRelationship {
        symbol,
        flags: RelationshipFlags::from_bits(bits),
    })
}
