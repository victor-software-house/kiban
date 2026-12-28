//! JSON reader for symbol and subtype lookup tables.

use std::{fs, path::Path};

use kiban_core::error::KibanError;
use serde_json::{Map, Value};

use crate::scip::{
    RelationshipFlags, ScipDocument, ScipOccurrence, ScipRange, ScipRelationship, ScipSymbol,
    symbol_role,
};

/// JSON lookup table for symbols and subtypes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LookupTableFile {
    /// Schema version (`1`).
    pub version: u32,
    /// Per-file symbol, ref, and subtype records.
    pub documents: Vec<LookupDocument>,
}

/// One file entry inside a [`LookupTableFile`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LookupDocument {
    /// Repo-relative POSIX path.
    pub relative_path: String,
    /// Optional 64-char hex BLAKE3 digest of the file on disk.
    pub blake3: Option<String>,
    /// Declared symbols and their supertypes.
    pub symbols: Vec<LookupSymbol>,
    /// Referenced symbols in this file.
    pub references: Vec<LookupReference>,
}

/// One symbol inside a [`LookupDocument`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LookupSymbol {
    /// Symbol ID or short name.
    pub symbol: String,
    /// Optional display name.
    pub display_name: Option<String>,
    /// 1-based line (`1` when omitted).
    pub line: usize,
    /// Direct supertypes.
    pub supertypes: Vec<String>,
}

/// One symbol ref inside a [`LookupDocument`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LookupReference {
    /// Referenced symbol ID or short name.
    pub symbol: String,
    /// 1-based line (`1` when omitted).
    pub line: usize,
}

/// Reads and checks a JSON [`LookupTableFile`] under `max_bytes`.
///
/// # Errors
///
/// Fails with [`KibanError::OutOfRange`] over `max_bytes`, [`KibanError::Io`]
/// on read errors, or [`KibanError::Parse`] on bad JSON.
pub fn read_lookup_table_file(path: &Path, max_bytes: u64) -> Result<LookupTableFile, KibanError> {
    let meta = fs::metadata(path).map_err(|err| KibanError::io(path, err))?;
    if meta.len() > max_bytes {
        return Err(KibanError::out_of_range(
            format!("artifact `{}` size", path.display()),
            meta.len(),
            format!("exceeds max_artifact_bytes cap ({max_bytes})"),
        ));
    }
    let raw = fs::read_to_string(path).map_err(|err| KibanError::io(path, err))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|err| KibanError::parse(format!("lookup table {}", path.display()), err))?;
    parse_lookup_table(path, &val)
}

fn parse_lookup_table(path: &Path, val: &Value) -> Result<LookupTableFile, KibanError> {
    let obj = val.as_object().ok_or_else(|| {
        KibanError::parse(
            format!("lookup table {}", path.display()),
            "expected JSON object",
        )
    })?;
    let mut version = 1u32;
    let mut documents = Vec::new();
    for (key, entry) in obj {
        match key.as_str() {
            "version" => {
                version = entry
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        KibanError::invalid_option("lookup_table", "version", "expected u32")
                    })?;
            }
            "documents" => {
                let arr = entry.as_array().ok_or_else(|| {
                    KibanError::invalid_option("lookup_table", "documents", "expected array")
                })?;
                for doc_val in arr {
                    documents.push(parse_lookup_doc(doc_val)?);
                }
            }
            other => return Err(KibanError::unknown_option("lookup_table", other)),
        }
    }
    if version != 1 {
        return Err(KibanError::invalid_setting(
            "lookup_table.version",
            version.to_string(),
            "1",
        ));
    }
    Ok(LookupTableFile { version, documents })
}

fn parse_lookup_doc(val: &Value) -> Result<LookupDocument, KibanError> {
    let obj = val
        .as_object()
        .ok_or_else(|| KibanError::parse("lookup_table document", "expected object"))?;
    let mut doc = LookupDocument::default();
    for (key, entry) in obj {
        match key.as_str() {
            "relative_path" => {
                doc.relative_path = req_str("lookup_table.document", "relative_path", entry)?;
            }
            "blake3" => doc.blake3 = entry.as_str().map(str::to_owned),
            "symbols" => {
                let arr = entry.as_array().ok_or_else(|| {
                    KibanError::invalid_option("lookup_table.document", "symbols", "expected array")
                })?;
                for sym_val in arr {
                    doc.symbols.push(parse_lookup_symbol(sym_val)?);
                }
            }
            "references" => {
                let arr = entry.as_array().ok_or_else(|| {
                    KibanError::invalid_option(
                        "lookup_table.document",
                        "references",
                        "expected array",
                    )
                })?;
                for ref_val in arr {
                    doc.references.push(parse_lookup_ref(ref_val)?);
                }
            }
            other => return Err(KibanError::unknown_option("lookup_table.document", other)),
        }
    }
    Ok(doc)
}

fn parse_lookup_symbol(val: &Value) -> Result<LookupSymbol, KibanError> {
    let obj = val
        .as_object()
        .ok_or_else(|| KibanError::parse("lookup_table symbol", "expected object"))?;
    let mut sym = LookupSymbol {
        line: 1,
        ..LookupSymbol::default()
    };
    for (key, entry) in obj {
        match key.as_str() {
            "symbol" => sym.symbol = req_str("lookup_table.symbol", "symbol", entry)?,
            "display_name" => sym.display_name = entry.as_str().map(str::to_owned),
            "line" => sym.line = opt_usize("lookup_table.symbol", "line", entry)?,
            "supertypes" => sym.supertypes = str_array("lookup_table.symbol", "supertypes", entry)?,
            other => return Err(KibanError::unknown_option("lookup_table.symbol", other)),
        }
    }
    Ok(sym)
}

fn parse_lookup_ref(val: &Value) -> Result<LookupReference, KibanError> {
    let obj: &Map<String, Value> = val
        .as_object()
        .ok_or_else(|| KibanError::parse("lookup_table reference", "expected object"))?;
    let mut item = LookupReference {
        line: 1,
        ..LookupReference::default()
    };
    for (key, entry) in obj {
        match key.as_str() {
            "symbol" => item.symbol = req_str("lookup_table.reference", "symbol", entry)?,
            "line" => item.line = opt_usize("lookup_table.reference", "line", entry)?,
            other => return Err(KibanError::unknown_option("lookup_table.reference", other)),
        }
    }
    Ok(item)
}

fn req_str(section: &str, key: &str, val: &Value) -> Result<String, KibanError> {
    val.as_str()
        .map(str::to_owned)
        .ok_or_else(|| KibanError::invalid_option(section, key, "expected string"))
}

fn opt_usize(section: &str, key: &str, val: &Value) -> Result<usize, KibanError> {
    val.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| KibanError::invalid_option(section, key, "expected integer"))
}

fn str_array(section: &str, key: &str, val: &Value) -> Result<Vec<String>, KibanError> {
    let arr = val
        .as_array()
        .ok_or_else(|| KibanError::invalid_option(section, key, "expected array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        out.push(req_str(section, key, entry)?);
    }
    Ok(out)
}

impl LookupDocument {
    /// Converts this lookup doc into a [`ScipDocument`] so disk checks run the
    /// same way for both formats.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Parse`] when `blake3` is not 64 hex chars.
    pub fn into_scip_document(self) -> Result<ScipDocument, KibanError> {
        let text_blake3 = self.blake3.as_deref().map(parse_hex_blake3).transpose()?;
        let mut occurrences = Vec::with_capacity(self.symbols.len() + self.references.len());
        let mut symbols = Vec::with_capacity(self.symbols.len());

        for sym in self.symbols {
            let line_zero = u32::try_from(sym.line.saturating_sub(1)).unwrap_or(0);
            occurrences.push(ScipOccurrence {
                range: ScipRange {
                    start_line: line_zero,
                    start_col: 0,
                    end_line: line_zero,
                    end_col: 0,
                },
                symbol: sym.symbol.clone(),
                symbol_roles: symbol_role::DEFINITION,
            });
            let relationships = sym
                .supertypes
                .into_iter()
                .map(|sup| ScipRelationship {
                    symbol: sup,
                    flags: RelationshipFlags::from_bits(RelationshipFlags::IMPLEMENTATION),
                })
                .collect();
            symbols.push(ScipSymbol {
                symbol: sym.symbol,
                display_name: sym.display_name,
                enclosing_symbol: None,
                relationships,
            });
        }

        for reference in self.references {
            let line_zero = u32::try_from(reference.line.saturating_sub(1)).unwrap_or(0);
            occurrences.push(ScipOccurrence {
                range: ScipRange {
                    start_line: line_zero,
                    start_col: 0,
                    end_line: line_zero,
                    end_col: 0,
                },
                symbol: reference.symbol,
                symbol_roles: symbol_role::READ_ACCESS,
            });
        }

        Ok(ScipDocument {
            relative_path: self.relative_path.replace('\\', "/"),
            language: None,
            text_blake3,
            occurrences,
            symbols,
        })
    }
}

fn parse_hex_blake3(hex: &str) -> Result<[u8; 32], KibanError> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err(KibanError::parse(
            "lookup table blake3 digest",
            format!("expected 64 hex chars, got {}", trimmed.len()),
        ));
    }
    let mut out = [0u8; 32];
    for (idx, slot) in out.iter_mut().enumerate() {
        let pair = trimmed
            .get(idx * 2..idx * 2 + 2)
            .ok_or_else(|| KibanError::parse("lookup table blake3 digest", "truncated hex"))?;
        *slot = u8::from_str_radix(pair, 16)
            .map_err(|err| KibanError::parse("lookup table blake3 digest", err))?;
    }
    Ok(out)
}
