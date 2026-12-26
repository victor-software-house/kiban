//! Built-in Tier 3 adapter identifiers, defaults, and fixed root configs.

use crate::checks::normalize_id;

/// Repo-root configs owned by upstream LSPs without `--config`.
///
/// `kiban` leaves these files as-is at the repo root and writes no shadow
/// cache copy for them.
pub const FIXED_ROOT_CONFIGS: &[&str] = &[
    "tombi.toml",
    "Cargo.toml",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "clippy.toml",
    "deny.toml",
    "oxlint.config.ts",
    "tsconfig.json",
    ".golangci.yml",
    ".swift-format",
];

/// Supported Tier 3 external tool adapters invoked with hashed `--config`
/// files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdapterId {
    /// Spelling checker (`typos`).
    Typos,
    /// Markdown linter and formatter (`rumdl`).
    Rumdl,
    /// Prose style linter (`hakkiri`).
    Hakkiri,
    /// Shell script linter (`shellcheck`).
    Shellcheck,
    /// Shell script formatter (`shfmt`).
    Shfmt,
    /// GitHub Actions workflow linter (`arbitre`).
    Arbitre,
    /// Luau formatter (`stylua`).
    Stylua,
    /// Nix formatter (`nixfmt`).
    Nixfmt,
}

impl AdapterId {
    /// All supported built-in Tier 3 adapters in deterministic order.
    pub const ALL: &[Self] = &[
        Self::Typos,
        Self::Rumdl,
        Self::Hakkiri,
        Self::Shellcheck,
        Self::Shfmt,
        Self::Arbitre,
        Self::Stylua,
        Self::Nixfmt,
    ];

    /// Parses an adapter name from a `tool`, `configure`, or CLI selector ID.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = normalize_id(raw);
        let head = normalized.split('/').next().unwrap_or(&normalized);
        match head {
            "typos" => Some(Self::Typos),
            "rumdl" => Some(Self::Rumdl),
            "hakkiri" => Some(Self::Hakkiri),
            "shellcheck" => Some(Self::Shellcheck),
            "shfmt" => Some(Self::Shfmt),
            "arbitre" | "jactionlint" => Some(Self::Arbitre),
            "stylua" => Some(Self::Stylua),
            "nixfmt" => Some(Self::Nixfmt),
            _ => None,
        }
    }

    /// Canonical adapter ID string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Typos => "typos",
            Self::Rumdl => "rumdl",
            Self::Hakkiri => "hakkiri",
            Self::Shellcheck => "shellcheck",
            Self::Shfmt => "shfmt",
            Self::Arbitre => "arbitre",
            Self::Stylua => "stylua",
            Self::Nixfmt => "nixfmt",
        }
    }

    /// Canonical adapter ID followed by any supported legacy aliases.
    #[must_use]
    pub const fn config_keys(self) -> &'static [&'static str] {
        match self {
            Self::Typos => &["typos"],
            Self::Rumdl => &["rumdl"],
            Self::Hakkiri => &["hakkiri"],
            Self::Shellcheck => &["shellcheck"],
            Self::Shfmt => &["shfmt"],
            Self::Arbitre => &["arbitre", "jactionlint"],
            Self::Stylua => &["stylua"],
            Self::Nixfmt => &["nixfmt"],
        }
    }

    /// Default executable binary name on `PATH`.
    #[must_use]
    pub const fn default_bin(self) -> &'static str {
        self.as_str()
    }

    /// Default repository-relative file globs handled by this adapter.
    #[must_use]
    pub const fn default_globs(self) -> &'static [&'static str] {
        match self {
            Self::Typos => &["**/*"],
            Self::Rumdl => &["**/*.md", "**/*.markdown"],
            Self::Hakkiri => &["**/*.md", "**/*.rs"],
            Self::Shellcheck | Self::Shfmt => &["**/*.sh", "**/*.bash"],
            Self::Arbitre => &[
                ".github/workflows/*.yml",
                ".github/workflows/*.yaml",
                "action.yml",
                "action.yaml",
                "**/action.yml",
                "**/action.yaml",
            ],
            Self::Stylua => &["**/*.luau", "**/*.lua"],
            Self::Nixfmt => &["**/*.nix"],
        }
    }

    /// True if this adapter formats source buffers for `kiban fix` and LSP.
    #[must_use]
    pub const fn is_formatter(self) -> bool {
        matches!(
            self,
            Self::Rumdl | Self::Shfmt | Self::Stylua | Self::Nixfmt
        )
    }
}

/// Returns true if `name` refers to a fixed repo-root config or upstream LSP
/// tool (`tombi`) that `kiban` must never shadow in its config cache.
#[must_use]
pub fn is_fixed_root_config(name: &str) -> bool {
    let normalized = normalize_id(name);
    let head = normalized.split('/').next().unwrap_or(&normalized);
    if head.eq_ignore_ascii_case("tombi")
        || head.eq_ignore_ascii_case("rustfmt")
        || head.eq_ignore_ascii_case("clippy")
        || head.eq_ignore_ascii_case("cargo-deny")
        || head.eq_ignore_ascii_case("oxlint")
        || head.eq_ignore_ascii_case("golangci-lint")
        || head.eq_ignore_ascii_case("swift-format")
    {
        return true;
    }
    FIXED_ROOT_CONFIGS.contains(&name)
}
