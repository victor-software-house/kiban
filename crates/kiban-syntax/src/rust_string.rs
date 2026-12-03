//! Rust string literal parsing and raw-string formatting.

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
        let (prefix, rest) = raw_source
            .strip_prefix("br")
            .map(|after| ("b", after))
            .or_else(|| raw_source.strip_prefix("cr").map(|after| ("c", after)))
            .or_else(|| raw_source.strip_prefix('r').map(|after| ("", after)))
            .or_else(|| raw_source.strip_prefix('b').map(|after| ("b", after)))
            .or_else(|| raw_source.strip_prefix('c').map(|after| ("c", after)))
            .unwrap_or(("", raw_source.as_str()));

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

    /// Counts content lines inside the literal, ignoring delimiter-only lines.
    #[must_use]
    pub fn content_line_count(&self) -> usize {
        let trimmed_start = self
            .body
            .strip_prefix("\r\n")
            .or_else(|| self.body.strip_prefix('\n'))
            .unwrap_or(&self.body);
        let without_trailing_indent = trimmed_start.trim_end_matches([' ', '\t']);
        let trimmed = without_trailing_indent
            .strip_suffix("\r\n")
            .or_else(|| without_trailing_indent.strip_suffix('\n'))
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
        let closing = format!(r#""{}"#, "#".repeat(hashes));
        if !content.contains(&closing) {
            let fence = "#".repeat(hashes);
            return format!(r#"{prefix}r{fence}"{content}"{fence}"#);
        }
        hashes += 1;
    }
}
