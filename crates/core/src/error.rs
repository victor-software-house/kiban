//! Errors returned across `kiban` crates.

#[cfg(test)]
mod tests;

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use thiserror::Error;

/// Error returned while reading config, loading modules, or running checks.
#[derive(Debug, Error)]
pub enum KibanError {
    /// File read or dir scan failed.
    #[error("{}: {source}", path.display())]
    Io {
        /// File path that failed.
        path: PathBuf,
        /// OS error from the failed read.
        #[source]
        source: io::Error,
    },
    /// Invalid `.luaurc` or config file.
    #[error("{}: {message}", path.display())]
    Config {
        /// File path that failed to parse.
        path: PathBuf,
        /// Short text stating what went wrong.
        message: String,
    },
    /// Blocked `../` import or missing module.
    #[error("require({specifier:?}) rejected: {reason}")]
    UnsafeRequire {
        /// Import string passed to `require(...)`.
        specifier: String,
        /// Why the import was refused.
        reason: String,
    },
    /// Luau run failed or hit its cap.
    #[error("{}{message}", LuauPrefix(path.as_deref()))]
    Luau {
        /// Source file that failed, if known.
        path: Option<PathBuf>,
        /// Error text from the Luau runtime.
        message: String,
    },
    /// Invalid plan option, duplicate ID, or unknown name.
    #[error("{0}")]
    Plan(String),
    /// Tree-sitter setup, glob compile, or check run failed.
    #[error("{0}")]
    Eval(String),
    /// Invalid configuration option in a named section.
    #[error("{section}.{key}: {reason}")]
    InvalidOption {
        /// Config section or rule name.
        section: String,
        /// Option key name.
        key: String,
        /// Reason the option is invalid.
        reason: String,
    },
    /// Unrecognized configuration option in a named section.
    #[error("unknown {section} option `{key}`")]
    UnknownOption {
        /// Config section or rule name.
        section: String,
        /// Unknown key name.
        key: String,
    },
    /// Invalid setting for a named field or parameter.
    #[error("invalid {name} `{given}`: expected {expected}")]
    InvalidSetting {
        /// Field, flag, or option name.
        name: String,
        /// Rejected input.
        given: String,
        /// Allowed inputs or shape.
        expected: String,
    },
    /// Numeric setting outside its permitted range.
    #[error("{name} `{actual}` out of range: {constraint}")]
    OutOfRange {
        /// Field or option name.
        name: String,
        /// Rejected numeric input.
        actual: String,
        /// Valid range description.
        constraint: String,
    },
    /// Duplicate identifier registered in a plan or catalog.
    #[error("duplicate {entity} `{id}`")]
    DuplicateId {
        /// Entity category (for example `"rule"` or `"profile"`).
        entity: String,
        /// Conflicting identifier.
        id: String,
    },
    /// Referenced symbol, rule, format, or profile does not exist.
    #[error("unknown {category} `{name}`")]
    UnknownReference {
        /// Entity category (for example `"profile"`, `"format"`, or
        /// `"server"`).
        category: String,
        /// Missing name.
        name: String,
    },
    /// Glob, regex, or structural pattern failed to compile.
    #[error("invalid {syntax} `{pattern}`: {detail}")]
    InvalidPattern {
        /// Pattern syntax (for example `"glob"`, `"regex"`, or `"template"`).
        syntax: String,
        /// Raw pattern text.
        pattern: String,
        /// Compiler or parser error detail.
        detail: String,
    },
    /// Structured data failed to parse or decode.
    #[error("invalid {format}: {detail}")]
    Parse {
        /// Format or payload name (for example `"YAML"`, `"TOML"`, or
        /// `"JSON"`).
        format: String,
        /// Parser error detail.
        detail: String,
    },
    /// Structured data failed to encode or serialize.
    #[error("failed to serialize {format}: {detail}")]
    Serialization {
        /// Payload format name.
        format: String,
        /// Encoder error detail.
        detail: String,
    },
    /// Language grammar could not be loaded or is unavailable.
    #[error("grammar error for `{language}`: {detail}")]
    Grammar {
        /// Language key or name.
        language: String,
        /// Failure detail.
        detail: String,
    },
    /// External child process failed to start or exited abnormally.
    #[error("command `{program}` failed: {detail}")]
    Subprocess {
        /// Program name or command label.
        program: String,
        /// Exit status, stderr, or spawn error.
        detail: String,
    },
    /// Language server transport or protocol failure.
    #[error("LSP `{server}`: {detail}")]
    Lsp {
        /// Server identifier or role.
        server: String,
        /// Protocol or transport detail.
        detail: String,
    },
    /// Contextual failure in a named operation.
    #[error("{context}: {detail}")]
    Operation {
        /// Operation or subsystem label.
        context: String,
        /// Failure detail.
        detail: String,
    },
}

struct LuauPrefix<'a>(Option<&'a Path>);

impl fmt::Display for LuauPrefix<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(path) => write!(f, "{}: ", path.display()),
            None => f.write_str("luau: "),
        }
    }
}

impl KibanError {
    /// Wraps an `io::Error` with the path that triggered it.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Wraps a configuration error with its file path.
    #[must_use]
    pub fn config(path: impl Into<PathBuf>, message: impl Into<String>) -> Self {
        Self::Config {
            path: path.into(),
            message: message.into(),
        }
    }

    /// Wraps a Luau runtime error message with an optional file path.
    #[must_use]
    pub fn luau(path: Option<PathBuf>, message: impl Into<String>) -> Self {
        Self::Luau {
            path,
            message: message.into(),
        }
    }

    /// Builds an invalid-option error for a named configuration section.
    #[must_use]
    pub fn invalid_option(
        section: impl Into<String>,
        key: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self::InvalidOption {
            section: section.into(),
            key: key.into(),
            reason: reason.into(),
        }
    }

    /// Builds an unknown-option error for a named configuration section.
    #[must_use]
    pub fn unknown_option(section: impl Into<String>, key: impl Into<String>) -> Self {
        Self::UnknownOption {
            section: section.into(),
            key: key.into(),
        }
    }

    /// Builds an invalid-setting error naming the rejected input and
    /// expectation.
    #[must_use]
    pub fn invalid_setting(
        name: impl Into<String>,
        given: impl Into<String>,
        expected: impl Into<String>,
    ) -> Self {
        Self::InvalidSetting {
            name: name.into(),
            given: given.into(),
            expected: expected.into(),
        }
    }

    /// Builds an out-of-range error naming the field, input, and constraint.
    #[must_use]
    pub fn out_of_range(
        name: impl Into<String>,
        actual: impl fmt::Display,
        constraint: impl Into<String>,
    ) -> Self {
        Self::OutOfRange {
            name: name.into(),
            actual: actual.to_string(),
            constraint: constraint.into(),
        }
    }

    /// Builds a duplicate-identifier error.
    #[must_use]
    pub fn duplicate_id(entity: impl Into<String>, id: impl Into<String>) -> Self {
        Self::DuplicateId {
            entity: entity.into(),
            id: id.into(),
        }
    }

    /// Builds an unknown-reference error.
    #[must_use]
    pub fn unknown_reference(category: impl Into<String>, name: impl Into<String>) -> Self {
        Self::UnknownReference {
            category: category.into(),
            name: name.into(),
        }
    }

    /// Builds an invalid-pattern error for globs, regexes, or templates.
    #[must_use]
    pub fn invalid_pattern(
        syntax: impl Into<String>,
        pattern: impl Into<String>,
        detail: impl fmt::Display,
    ) -> Self {
        Self::InvalidPattern {
            syntax: syntax.into(),
            pattern: pattern.into(),
            detail: detail.to_string(),
        }
    }

    /// Builds a structured parse/decode error.
    #[must_use]
    pub fn parse(format: impl Into<String>, detail: impl fmt::Display) -> Self {
        Self::Parse {
            format: format.into(),
            detail: detail.to_string(),
        }
    }

    /// Builds a structured serialization/encoding error.
    #[must_use]
    pub fn serialization(format: impl Into<String>, detail: impl fmt::Display) -> Self {
        Self::Serialization {
            format: format.into(),
            detail: detail.to_string(),
        }
    }

    /// Builds a grammar-loading or unsupported-language error.
    #[must_use]
    pub fn grammar(language: impl Into<String>, detail: impl fmt::Display) -> Self {
        Self::Grammar {
            language: language.into(),
            detail: detail.to_string(),
        }
    }

    /// Builds a child-process failure error.
    #[must_use]
    pub fn subprocess(program: impl Into<String>, detail: impl fmt::Display) -> Self {
        Self::Subprocess {
            program: program.into(),
            detail: detail.to_string(),
        }
    }

    /// Builds an LSP transport or protocol error.
    #[must_use]
    pub fn lsp(server: impl Into<String>, detail: impl fmt::Display) -> Self {
        Self::Lsp {
            server: server.into(),
            detail: detail.to_string(),
        }
    }

    /// Builds a contextual operation error.
    #[must_use]
    pub fn operation(context: impl Into<String>, detail: impl fmt::Display) -> Self {
        Self::Operation {
            context: context.into(),
            detail: detail.to_string(),
        }
    }
}
