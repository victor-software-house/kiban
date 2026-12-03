//! Helpers for Rust strings, test scopes, and macros.

use tree_sitter::Node;

/// Parts of a parsed Rust string literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustString {
    /// Literal prefix (`""`, `"b"`, or `"c"`).
    pub prefix: &'static str,
    /// True for `r"..."`, `br#"..."#`, and `cr#"..."#`.
    pub is_raw: bool,
    /// Unquoted text between opening and closing quotes.
    pub body: String,
    /// Raw source text of the full literal token.
    pub raw_source: String,
}

impl RustString {
    /// Parses a Tree-sitter `string_literal` or `raw_string_literal` node.
    #[must_use]
    pub fn from_node(node: Node<'_>, source: &[u8]) -> Option<Self> {
        let kind = node.kind();
        if kind != "string_literal" && kind != "raw_string_literal" {
            return None;
        }
        let raw_source = node.utf8_text(source).ok()?.to_owned();
        let (prefix, rest) = if let Some(after) = raw_source.strip_prefix("br") {
            ("b", after)
        } else if let Some(after) = raw_source.strip_prefix("cr") {
            ("c", after)
        } else if let Some(after) = raw_source.strip_prefix('r') {
            ("", after)
        } else if let Some(after) = raw_source.strip_prefix('b') {
            ("b", after)
        } else if let Some(after) = raw_source.strip_prefix('c') {
            ("c", after)
        } else {
            ("", raw_source.as_str())
        };

        let is_raw = kind == "raw_string_literal";
        let body = if is_raw {
            let hashes = rest.bytes().take_while(|&b| b == b'#').count();
            let after_open = rest.get(hashes + 1..)?;
            let end_len = after_open.len().checked_sub(hashes + 1)?;
            after_open.get(..end_len)?.to_owned()
        } else {
            let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
            inner.to_owned()
        };

        Some(Self {
            prefix,
            is_raw,
            body,
            raw_source,
        })
    }

    /// Returns a raw-string rewrite when a basic string only escapes quotes.
    #[must_use]
    pub fn raw_quote_replacement(&self) -> Option<String> {
        if self.is_raw {
            return None;
        }
        let bytes = self.body.as_bytes();
        let mut idx = 0;
        let mut saw_escaped_quote = false;
        let mut unescaped = String::with_capacity(self.body.len());

        while idx < bytes.len() {
            if bytes[idx] == b'\\' {
                let next = *bytes.get(idx + 1)?;
                if next == b'"' {
                    saw_escaped_quote = true;
                    unescaped.push('"');
                    idx += 2;
                } else {
                    return None;
                }
            } else {
                let ch = self.body[idx..].chars().next()?;
                unescaped.push(ch);
                idx += ch.len_utf8();
            }
        }

        saw_escaped_quote.then(|| to_raw_rust_string(self.prefix, &unescaped))
    }

    /// Returns true when a basic string contains `\n` followed by more text.
    #[must_use]
    pub fn has_escaped_newline(&self) -> bool {
        if self.is_raw {
            return false;
        }
        let bytes = self.body.as_bytes();
        let mut idx = 0;
        let mut has_cr = false;
        let mut has_mid_newline = false;

        while idx < bytes.len() {
            if bytes[idx] == b'\\'
                && let Some(&next) = bytes.get(idx + 1)
            {
                if next == b'r' {
                    has_cr = true;
                } else if next == b'n' && idx + 2 < bytes.len() {
                    has_mid_newline = true;
                }
                idx += 2;
                continue;
            }
            idx += 1;
        }

        has_mid_newline && !has_cr
    }

    /// Returns true when the literal spans lines via an unescaped newline.
    #[must_use]
    pub fn has_literal_newline(&self) -> bool {
        if self.is_raw {
            return self.body.contains('\n');
        }
        let bytes = self.body.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() {
            if bytes[idx] == b'\\' {
                if bytes.get(idx + 1) == Some(&b'\n') {
                    idx += 2;
                    continue;
                }
                if bytes.get(idx + 1) == Some(&b'\r') && bytes.get(idx + 2) == Some(&b'\n') {
                    idx += 3;
                    continue;
                }
                idx += 2;
                continue;
            }
            if bytes[idx] == b'\n' {
                return true;
            }
            idx += 1;
        }
        false
    }

    /// Returns true when any content line after a newline starts at column 0.
    #[must_use]
    pub fn has_column0_content_line(&self) -> bool {
        let mut lines = self.body.split('\n');
        let _first = lines.next();
        for raw_line in lines {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if line.is_empty() {
                continue;
            }
            if !line.starts_with([' ', '\t']) {
                return true;
            }
        }
        false
    }

    /// Counts content lines inside the literal, ignoring a leading empty line.
    #[must_use]
    pub fn content_line_count(&self) -> usize {
        let trimmed_start = self
            .body
            .strip_prefix("\r\n")
            .or_else(|| self.body.strip_prefix('\n'))
            .unwrap_or(&self.body);
        let trimmed = trimmed_start
            .strip_suffix("\r\n")
            .or_else(|| trimmed_start.strip_suffix('\n'))
            .unwrap_or(trimmed_start);
        if trimmed.is_empty() {
            0
        } else {
            trimmed.lines().count()
        }
    }
}

/// Formats `content` as a Rust raw string with the fewest `#` delimiters.
#[must_use]
pub fn to_raw_rust_string(prefix: &str, content: &str) -> String {
    let mut hashes = 1usize;
    loop {
        let closing = format!("\"{}", "#".repeat(hashes));
        if !content.contains(&closing) {
            let fence = "#".repeat(hashes);
            return format!("{prefix}r{fence}\"{content}\"{fence}");
        }
        hashes += 1;
    }
}

/// Returns the inclusive 1-based line span of a Tree-sitter node.
#[must_use]
pub fn node_line_count(node: Node<'_>) -> usize {
    node.end_position()
        .row
        .saturating_sub(node.start_position().row)
        + 1
}

/// Returns true when `path` or any enclosing item is Rust test code.
#[must_use]
pub fn is_in_rust_test_code(path: &str, node: Node<'_>, source: &[u8]) -> bool {
    if is_test_file_path(path) {
        return true;
    }
    let mut current = Some(node);
    while let Some(cur) = current {
        if matches!(cur.kind(), "mod_item" | "function_item") && has_test_attribute(cur, source) {
            return true;
        }
        current = cur.parent();
    }
    false
}

/// Returns true when `node` sits directly inside an `indoc!`/`dedent!` macro.
#[must_use]
pub fn is_inside_dedent_macro(node: Node<'_>, source: &[u8]) -> bool {
    let Some(token_tree) = node.parent() else {
        return false;
    };
    if token_tree.kind() != "token_tree" {
        return false;
    }
    let Some(mac) = token_tree.parent() else {
        return false;
    };
    if mac.kind() != "macro_invocation" {
        return false;
    }
    let Some(name_node) = mac.child_by_field_name("macro") else {
        return false;
    };
    let Ok(name) = name_node.utf8_text(source) else {
        return false;
    };
    let leaf = name.rsplit("::").next().unwrap_or(name);
    matches!(
        leaf,
        "indoc" | "formatdoc" | "writedoc" | "printdoc" | "eprintdoc" | "concatdoc" | "dedent"
    )
}

/// Returns true when `node` is an `insta` `@r#"..."#` inline snapshot literal.
#[must_use]
pub fn is_insta_inline_snapshot(node: Node<'_>, source: &[u8]) -> bool {
    let prev_is_at = node
        .prev_sibling()
        .and_then(|sib| sib.utf8_text(source).ok())
        .is_some_and(|text| text == "@");
    if !prev_is_at {
        return false;
    }
    let mut current = node.parent();
    while let Some(cur) = current {
        if cur.kind() == "macro_invocation"
            && let Some(mac) = cur.child_by_field_name("macro")
            && let Ok(name) = mac.utf8_text(source)
        {
            let leaf = name.rsplit("::").next().unwrap_or(name);
            if leaf.starts_with("assert_") && leaf.ends_with("snapshot") {
                return true;
            }
        }
        current = cur.parent();
    }
    false
}

/// Returns true when `item` has an immediate `#[cfg(test)]` or `#[*test]` attr.
#[must_use]
pub fn has_test_attribute(item: Node<'_>, source: &[u8]) -> bool {
    let mut sib = item.prev_sibling();
    while let Some(node) = sib {
        if node.kind() == "attribute_item" {
            if let Ok(text) = node.utf8_text(source) {
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                if compact.contains("cfg(test)")
                    || compact == "#[test]"
                    || compact.ends_with("::test]")
                    || compact.contains("::test(")
                {
                    return true;
                }
            }
            sib = node.prev_sibling();
            continue;
        }
        if matches!(node.kind(), "line_comment" | "block_comment") {
            sib = node.prev_sibling();
            continue;
        }
        break;
    }
    false
}

fn is_test_file_path(path: &str) -> bool {
    path == "tests.rs"
        || path.ends_with("/tests.rs")
        || path.starts_with("tests/")
        || path.contains("/tests/")
        || path.starts_with("benches/")
        || path.contains("/benches/")
        || path.starts_with("examples/")
        || path.contains("/examples/")
}
