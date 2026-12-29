//! Config-free `FileIndexEntry` extraction with dual early-cutoff BLAKE3
//! hashes.

#[cfg(test)]
mod tests;

use blake3::Hasher;
use kiban_syntax::{Node, Tree, lang::LanguageId};
use serde::{Deserialize, Serialize};

use crate::{
    IndexConfig,
    slab::{SearchSlab, fnv1a_64},
};

const BITSET_WORDS: usize = 8;

/// Fixed 512-bit bitset of Tree-sitter `kind_id`s present in one file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeKindsBitset {
    words: [u64; BITSET_WORDS],
}

impl NodeKindsBitset {
    /// Marks `kind_id` as present in this bitset.
    pub fn insert(&mut self, kind_id: u16) {
        let idx = usize::from(kind_id) % (BITSET_WORDS * 64);
        if let Some(word) = self.words.get_mut(idx / 64) {
            *word |= 1u64 << (idx % 64);
        }
    }

    /// Returns `true` when `kind_id` is marked in this bitset.
    #[must_use]
    pub fn contains(&self, kind_id: u16) -> bool {
        let idx = usize::from(kind_id) % (BITSET_WORDS * 64);
        self.words
            .get(idx / 64)
            .is_some_and(|word| (word & (1u64 << (idx % 64))) != 0)
    }

    /// Returns `true` when both bitsets share at least one set bit.
    #[must_use]
    pub fn intersects(&self, other: &Self) -> bool {
        self.words
            .iter()
            .zip(other.words.iter())
            .any(|(a, b)| (a & b) != 0)
    }

    /// Returns `true` when no bits are set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&word| word == 0)
    }
}

/// Structural role of an indexed declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolRole {
    /// Function or method declaration.
    Function,
    /// Struct, class, enum, interface, or protocol declaration.
    TypeDecl,
    /// Trait or protocol impl block.
    Impl,
    /// Module or namespace declaration.
    Module,
    /// Constant or top-level binding.
    Constant,
}

/// One symbol extracted into a [`FileIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedSymbol {
    /// Declared symbol name.
    pub name: String,
    /// Optional enclosing type, impl, or module name.
    pub container: Option<String>,
    /// Structural role of the declaration.
    pub role: SymbolRole,
    /// 1-based start line.
    pub line: usize,
    /// Byte offset start in source.
    pub byte_start: usize,
    /// Byte offset end in source.
    pub byte_end: usize,
    /// 64-bit hash of the declaration signature (excluding function body).
    pub signature_hash: u64,
    /// Normalized single-line signature text (excluding function body).
    pub signature: String,
    /// Estimated parameter count extracted from the declaration signature.
    pub param_arity: u16,
    /// True when the declaration carries a public or exported marker.
    pub is_public: bool,
}

/// Config-free index record for one parsed source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIndexEntry {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Detected source language (built-in or dynamic).
    pub lang: LanguageId,
    /// 32-byte BLAKE3 hash of raw source bytes.
    pub content_hash: [u8; 32],
    /// 32-byte BLAKE3 hash of declarations, signatures, imports, and
    /// supertypes.
    pub stub_hash: [u8; 32],
    /// 32-byte BLAKE3 hash of non-trivia token stream (comments and whitespace
    /// stripped).
    pub dup_hash: [u8; 32],
    /// Extracted symbols in source order.
    pub symbols: Vec<IndexedSymbol>,
    /// Extracted import specifiers in source order.
    pub imports: Vec<String>,
    /// Direct supertypes, base classes, or implemented traits.
    pub supertypes: Vec<String>,
    /// Sorted unique identifier tokens referenced in this file.
    pub references: Vec<String>,
    /// Bitset of Tree-sitter `kind_id`s present in the file.
    pub node_ids: NodeKindsBitset,
    /// Six-layer search slab for sub-millisecond candidate filtering.
    pub slab: SearchSlab,
}

/// Extracts a config-free [`FileIndexEntry`] in a single `TreeCursor` pass.
#[must_use]
pub fn extract_file_entry(
    path: &str,
    lang: impl Into<LanguageId>,
    tree: &Tree,
    source: &[u8],
    config: &IndexConfig,
) -> FileIndexEntry {
    extract_file_entry_inner(path, lang.into(), tree, source, config)
}

fn extract_file_entry_inner(
    path: &str,
    lang: LanguageId,
    tree: &Tree,
    source: &[u8],
    config: &IndexConfig,
) -> FileIndexEntry {
    let content_hash = *blake3::hash(source).as_bytes();
    let mut dup_hasher = Hasher::new();
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut supertypes = Vec::new();
    let mut references = Vec::new();
    let mut node_ids = NodeKindsBitset::default();
    let mut containers: Vec<String> = Vec::new();

    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        node_ids.insert(node.kind_id());
        let kind = node.kind();
        let skipped = is_comment_syntax(kind) || config.is_ignored_node(&lang, kind);

        if !skipped {
            if node.child_count() == 0 {
                let raw = node_bytes(node, source);
                if !raw.is_empty() {
                    dup_hasher.update(kind.as_bytes());
                    dup_hasher.update(b"\x1f");
                    dup_hasher.update(raw);
                    dup_hasher.update(b"\x1e");
                    if is_reference_leaf(kind)
                        && raw.len() >= 2
                        && let Ok(text) = str::from_utf8(raw)
                    {
                        references.push(text.to_owned());
                    }
                }
            }
            if is_import_syntax(kind)
                && let Ok(text) = node.utf8_text(source)
            {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    imports.push(trimmed.to_owned());
                }
            }
            if let Some(sym) = extract_symbol(node, source, &mut supertypes) {
                if let Some(container) = &sym.container {
                    containers.push(container.clone());
                }
                if matches!(
                    sym.role,
                    SymbolRole::TypeDecl | SymbolRole::Module | SymbolRole::Impl
                ) {
                    containers.push(sym.name.clone());
                }
                symbols.push(sym);
            }
        }

        if !skipped && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                references.sort_unstable();
                references.dedup();
                let dup_hash = *dup_hasher.finalize().as_bytes();
                let stub_hash = compute_stub_hash(&lang, &symbols, &imports, &supertypes);
                let slab = SearchSlab::build(
                    symbols
                        .iter()
                        .map(|sym| sym.name.as_str())
                        .chain(references.iter().map(String::as_str)),
                    containers.iter().map(String::as_str),
                    config.slab_config(),
                );
                return FileIndexEntry {
                    path: path.to_owned(),
                    lang,
                    content_hash,
                    stub_hash,
                    dup_hash,
                    symbols,
                    imports,
                    supertypes,
                    references,
                    node_ids,
                    slab,
                };
            }
        }
    }
}

fn compute_stub_hash(
    lang: &LanguageId,
    symbols: &[IndexedSymbol],
    imports: &[String],
    supertypes: &[String],
) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(lang.as_key().as_bytes());
    hasher.update(b"\0");
    for sym in symbols {
        hasher.update(sym.name.as_bytes());
        hasher.update(b":");
        if let Some(container) = &sym.container {
            hasher.update(container.as_bytes());
        }
        hasher.update(b":");
        hasher.update(&sym.signature_hash.to_le_bytes());
        hasher.update(&[u8::from(sym.is_public)]);
        hasher.update(b"\n");
    }
    hasher.update(b"--imports--\n");
    for imp in imports {
        hasher.update(imp.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"--supertypes--\n");
    for sup in supertypes {
        hasher.update(sup.as_bytes());
        hasher.update(b"\n");
    }
    *hasher.finalize().as_bytes()
}

fn extract_symbol(
    node: Node<'_>,
    source: &[u8],
    supertypes: &mut Vec<String>,
) -> Option<IndexedSymbol> {
    let role = match node.kind() {
        "function_item"
        | "function_declaration"
        | "method_definition"
        | "method_declaration"
        | "function_definition"
        | "local_function_declaration"
        | "init_declaration" => SymbolRole::Function,
        "struct_item"
        | "enum_item"
        | "trait_item"
        | "type_item"
        | "class_declaration"
        | "class_definition"
        | "interface_declaration"
        | "type_alias_declaration"
        | "type_spec"
        | "protocol_declaration" => SymbolRole::TypeDecl,
        "impl_item" => SymbolRole::Impl,
        "mod_item" | "module" => SymbolRole::Module,
        "const_item" | "static_item" => SymbolRole::Constant,
        _ => return None,
    };

    if node.kind() == "impl_item" {
        if let Some(trait_node) = node.child_by_field_name("trait")
            && let Ok(trait_text) = trait_node.utf8_text(source)
        {
            let clean = trait_text.trim();
            if !clean.is_empty() {
                supertypes.push(clean.to_owned());
            }
        }
        let target = node
            .child_by_field_name("type")
            .and_then(|ty| ty.utf8_text(source).ok())
            .map(|text| text.trim().to_owned())?;
        return Some(build_symbol(
            node,
            source,
            target,
            role,
            enclosing_container(node, source),
        ));
    }

    // Record base classes / interfaces / protocols when present.
    for field in [
        "extends",
        "implements",
        "supertype",
        "superclasses",
        "inheritance",
    ] {
        if let Some(child) = node.child_by_field_name(field)
            && let Ok(text) = child.utf8_text(source)
        {
            let clean = text.trim();
            if !clean.is_empty() {
                supertypes.push(clean.to_owned());
            }
        }
    }

    let name_node = node
        .child_by_field_name("name")
        .or_else(|| first_identifier_child(node))?;
    let name = name_node
        .utf8_text(source)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())?;

    Some(build_symbol(
        node,
        source,
        name,
        role,
        enclosing_container(node, source),
    ))
}

fn build_symbol(
    node: Node<'_>,
    source: &[u8],
    name: String,
    role: SymbolRole,
    container: Option<String>,
) -> IndexedSymbol {
    let body_start = node
        .child_by_field_name("body")
        .map_or_else(|| node.end_byte(), |body| body.start_byte());
    let sig_end = body_start.min(source.len());
    let sig_start = node.start_byte().min(sig_end);
    let sig_slice = source.get(sig_start..sig_end).unwrap_or(&[]);
    let normalized_sig = normalize_signature_bytes(sig_slice);
    let signature_hash = fnv1a_64(&normalized_sig);
    let full_sig = String::from_utf8_lossy(&normalized_sig);
    let signature = truncate_signature(&full_sig, 160);
    let param_arity = count_signature_arity(&full_sig);
    let is_public = detect_visibility(node, sig_slice, &name);

    IndexedSymbol {
        name,
        container,
        role,
        line: node.start_position().row + 1,
        byte_start: node.start_byte(),
        byte_end: node.end_byte(),
        signature_hash,
        signature,
        param_arity,
        is_public,
    }
}

fn truncate_signature(sig: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in sig.chars().enumerate() {
        if idx >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn count_signature_arity(sig: &str) -> u16 {
    let Some(open_pos) = sig.find('(') else {
        return 0;
    };
    let mut depth = 0usize;
    let mut commas = 0u16;
    let mut has_token = false;
    for byte in sig.as_bytes().get(open_pos..).unwrap_or(&[]) {
        match *byte {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            b',' if depth == 1 => commas = commas.saturating_add(1),
            b' ' | b'\t' | b'\n' | b'\r' => {}
            _ if depth >= 1 => has_token = true,
            _ => {}
        }
    }
    if has_token { commas.saturating_add(1) } else { 0 }
}

fn is_reference_leaf(kind: &str) -> bool {
    matches!(
        kind,
        "identifier"
            | "type_identifier"
            | "simple_identifier"
            | "field_identifier"
            | "property_identifier"
            | "command_name"
    )
}

fn normalize_signature_bytes(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut prev_space = true;
    for &byte in raw {
        if byte.is_ascii_whitespace() {
            if !prev_space {
                out.push(b' ');
                prev_space = true;
            }
        } else {
            out.push(byte);
            prev_space = false;
        }
    }
    while out.last() == Some(&b' ') {
        let _ = out.pop();
    }
    out
}

fn detect_visibility(node: Node<'_>, sig_bytes: &[u8], name: &str) -> bool {
    let sig = str::from_utf8(sig_bytes).unwrap_or("");
    let is_python_public = matches!(node.kind(), "function_definition" | "class_definition")
        && (sig.starts_with("def ") || sig.starts_with("async def ") || sig.starts_with("class "))
        && !name.starts_with('_');
    sig.starts_with("pub ")
        || sig.starts_with("pub(")
        || sig.contains("export ")
        || is_python_public
        || node
            .parent()
            .is_some_and(|parent| parent.kind() == "export_statement")
        || (matches!(node.kind(), "function_declaration" | "method_declaration")
            && name.bytes().next().is_some_and(|b| b.is_ascii_uppercase()))
}

fn enclosing_container(node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut cur = node.parent();
    while let Some(parent) = cur {
        if matches!(
            parent.kind(),
            "impl_item"
                | "struct_item"
                | "trait_item"
                | "mod_item"
                | "class_declaration"
                | "class_definition"
                | "interface_declaration"
                | "module"
        ) {
            let name_node = parent
                .child_by_field_name("name")
                .or_else(|| parent.child_by_field_name("type"));
            if let Some(found) = name_node
                && let Ok(text) = found.utf8_text(source)
            {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        }
        cur = parent.parent();
    }
    None
}

fn first_identifier_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            child.kind(),
            "identifier" | "type_identifier" | "simple_identifier" | "property_identifier"
        ) {
            return Some(child);
        }
    }
    None
}

fn is_comment_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "multiline_comment"
    )
}

fn is_import_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "use_declaration"
            | "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "import_declaration"
            | "extern_crate_declaration"
    )
}

fn node_bytes<'a>(node: Node<'_>, source: &'a [u8]) -> &'a [u8] {
    source
        .get(node.start_byte()..node.end_byte())
        .unwrap_or(&[])
}
