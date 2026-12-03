//! Errors returned by `kiban`.

use std::error::Error;
use std::path::PathBuf;
use std::{fmt, io};

/// Error returned while reading config, loading modules, or running checks.
#[derive(Debug)]
pub enum KibanError {
    /// File read or dir scan failed.
    Io {
        /// File path that failed.
        path: PathBuf,
        /// OS error from the failed read.
        source: io::Error,
    },
    /// Invalid `.luaurc` or config file.
    Config {
        /// File path that failed to parse.
        path: PathBuf,
        /// Short text stating what went wrong.
        message: String,
    },
    /// Blocked `../` import or missing module.
    UnsafeRequire {
        /// Import string passed to `require(...)`.
        specifier: String,
        /// Why the import was refused.
        reason: String,
    },
    /// Luau run failed or hit its cap.
    Luau {
        /// Source file that failed, if known.
        path: Option<PathBuf>,
        /// Error from `mlua`.
        source: mlua::Error,
    },
    /// Invalid plan option, duplicate ID, or unknown name.
    Plan(String),
    /// Tree-sitter setup, glob compile, or check run failed.
    Eval(String),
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
}

impl fmt::Display for KibanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Config { path, message } => write!(f, "{}: {message}", path.display()),
            Self::UnsafeRequire { specifier, reason } => {
                write!(f, "require({specifier:?}) rejected: {reason}")
            }
            Self::Luau {
                path: Some(path),
                source,
            } => write!(f, "{}: {source}", path.display()),
            Self::Luau { path: None, source } => write!(f, "luau: {source}"),
            Self::Plan(message) | Self::Eval(message) => f.write_str(message),
        }
    }
}

impl Error for KibanError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { path: _, source } => Some(source),
            Self::Luau { path: _, source } => Some(source),
            Self::Config {
                path: _,
                message: _,
            }
            | Self::UnsafeRequire {
                specifier: _,
                reason: _,
            }
            | Self::Plan(_)
            | Self::Eval(_) => None,
        }
    }
}
