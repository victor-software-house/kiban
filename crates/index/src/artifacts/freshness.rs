//! Checks each artifact file against disk (hash, mtime, and line bounds).

use std::{fmt, fs, path::Path, time::SystemTime};

use crate::scip::ScipDocument;

/// Sets if hashless docs can lift dead-code scores.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnverifiedHashPolicy {
    /// Require a matching BLAKE3 hash before lifting dead-code scores.
    #[default]
    RequireVerified,
    /// Let mtime- and span-checked hashless docs lift dead-code scores.
    TrustUnverified,
}

impl UnverifiedHashPolicy {
    /// Returns the default rule that needs a BLAKE3 hash.
    #[must_use]
    pub const fn require_verified() -> Self {
        Self::RequireVerified
    }

    /// Returns the rule that trusts hashless mtime-checked docs.
    #[must_use]
    pub const fn trust_unverified() -> Self {
        Self::TrustUnverified
    }
}

/// Why a doc in an offline artifact failed disk checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaleReason {
    /// Embedded text or manifest BLAKE3 hash differs from disk.
    HashMismatch,
    /// File on disk is newer than the artifact file.
    FileNewerThanArtifact,
    /// Span line sits past the end of the file on disk.
    SpanOutOfBounds {
        /// 1-based line from the artifact.
        line: usize,
        /// Total lines in the file on disk.
        file_lines: usize,
    },
    /// Document path is missing on disk.
    FileMissingOnDisk,
}

impl fmt::Display for StaleReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HashMismatch => f.write_str("BLAKE3 content hash mismatch against disk"),
            Self::FileNewerThanArtifact => {
                f.write_str("source file on disk is newer than the artifact")
            }
            Self::SpanOutOfBounds { line, file_lines } => write!(
                f,
                "artifact span line {line} exceeds file length ({file_lines} lines)"
            ),
            Self::FileMissingOnDisk => f.write_str("source file does not exist on disk"),
        }
    }
}

/// Marks if a fresh doc can lift dead-code scores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfidenceVerification {
    /// Hash matched or policy trusts hashless docs.
    Verified,
    /// Hashless doc under strict mode; merges edges with no score lift.
    Unverified,
}

impl ConfidenceVerification {
    /// Returns `true` when this doc can lift dead-code scores.
    #[must_use]
    pub const fn is_verified(self) -> bool {
        matches!(self, Self::Verified)
    }
}

/// Result of checking one [`ScipDocument`] against disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreshnessVerdict {
    /// Doc matches disk and enters `EvidenceSource::ScipArtifact`.
    Fresh(ConfidenceVerification),
    /// Doc is stale and stays at base score.
    Stale(StaleReason),
}

/// Checks `doc` against disk inside `repo_root`.
#[must_use]
pub fn check_document_freshness(
    repo_root: &Path,
    doc: &ScipDocument,
    artifact_mtime: Option<SystemTime>,
    policy: UnverifiedHashPolicy,
) -> FreshnessVerdict {
    let disk_path = repo_root.join(&doc.relative_path);
    let (Ok(meta), Ok(bytes)) = (fs::metadata(&disk_path), fs::read(&disk_path)) else {
        return FreshnessVerdict::Stale(StaleReason::FileMissingOnDisk);
    };
    let file_lines = count_lines(&bytes);

    doc.text_blake3.map_or_else(
        || {
            verify_hashless_doc(
                doc,
                artifact_mtime,
                meta.modified().ok(),
                file_lines,
                policy,
            )
        },
        |expected_hash| verify_hashed_doc(doc, &bytes, expected_hash, file_lines),
    )
}

fn verify_hashed_doc(
    doc: &ScipDocument,
    bytes: &[u8],
    expected_hash: [u8; 32],
    file_lines: usize,
) -> FreshnessVerdict {
    if *blake3::hash(bytes).as_bytes() != expected_hash {
        return FreshnessVerdict::Stale(StaleReason::HashMismatch);
    }
    check_line_bounds(doc, file_lines).map_or(
        FreshnessVerdict::Fresh(ConfidenceVerification::Verified),
        FreshnessVerdict::Stale,
    )
}

fn verify_hashless_doc(
    doc: &ScipDocument,
    artifact_mtime: Option<SystemTime>,
    file_mtime: Option<SystemTime>,
    file_lines: usize,
    policy: UnverifiedHashPolicy,
) -> FreshnessVerdict {
    if let (Some(art_time), Some(disk_time)) = (artifact_mtime, file_mtime)
        && disk_time > art_time
    {
        return FreshnessVerdict::Stale(StaleReason::FileNewerThanArtifact);
    }
    let verification = match policy {
        UnverifiedHashPolicy::TrustUnverified => ConfidenceVerification::Verified,
        UnverifiedHashPolicy::RequireVerified => ConfidenceVerification::Unverified,
    };
    check_line_bounds(doc, file_lines).map_or(
        FreshnessVerdict::Fresh(verification),
        FreshnessVerdict::Stale,
    )
}

fn check_line_bounds(doc: &ScipDocument, file_lines: usize) -> Option<StaleReason> {
    for occ in &doc.occurrences {
        let max_line = occ
            .range
            .start_line_one_based()
            .max(occ.range.end_line_one_based());
        if max_line > file_lines {
            return Some(StaleReason::SpanOutOfBounds {
                line: max_line,
                file_lines,
            });
        }
    }
    None
}

fn count_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    trimmed.split(|&b| b == b'\n').count()
}
