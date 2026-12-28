mod fixture;

use std::{thread, time::Duration};

use indoc::indoc;
use rstest::rstest;
use serde_json::json;

use self::fixture::TestDir;
use super::{
    ArtifactOverlay, ConfidenceVerification, EvidenceSource, FreshnessOptions, StaleReason,
    UnverifiedHashPolicy, ingest_lookup_table_into_overlay, ingest_scip_into_overlay,
};
use crate::{WorkspaceIndex, scip::symbol_role};

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn push_tag(out: &mut Vec<u8>, field: u32, wire: u32) {
    push_varint(out, u64::from((field << 3) | wire));
}

fn push_bytes(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    push_tag(out, field, 2);
    push_varint(out, u64::try_from(payload.len()).unwrap_or(0));
    out.extend_from_slice(payload);
}

fn make_scip_doc(
    rel_path: &str,
    embedded_text: Option<&str>,
    def_symbol: &str,
    ref_symbol: &str,
    supertype: &str,
    occ_line_zero: u32,
) -> Vec<u8> {
    let mut rel = Vec::new();
    push_bytes(&mut rel, 1, supertype.as_bytes());
    push_tag(&mut rel, 3, 0);
    push_varint(&mut rel, 1);

    let mut sym = Vec::new();
    push_bytes(&mut sym, 1, def_symbol.as_bytes());
    push_bytes(&mut sym, 4, &rel);

    let mut range_def = Vec::new();
    push_varint(&mut range_def, u64::from(occ_line_zero));
    push_varint(&mut range_def, 0);
    push_varint(&mut range_def, 4);

    let mut def_occ = Vec::new();
    push_bytes(&mut def_occ, 1, &range_def);
    push_bytes(&mut def_occ, 2, def_symbol.as_bytes());
    push_tag(&mut def_occ, 3, 0);
    push_varint(&mut def_occ, u64::from(symbol_role::DEFINITION));

    let mut ref_occ = Vec::new();
    push_bytes(&mut ref_occ, 1, &range_def);
    push_bytes(&mut ref_occ, 2, ref_symbol.as_bytes());
    push_tag(&mut ref_occ, 3, 0);
    push_varint(&mut ref_occ, u64::from(symbol_role::READ_ACCESS));

    let mut doc = Vec::new();
    push_bytes(&mut doc, 1, rel_path.as_bytes());
    push_bytes(&mut doc, 2, &def_occ);
    push_bytes(&mut doc, 2, &ref_occ);
    push_bytes(&mut doc, 3, &sym);
    if let Some(text) = embedded_text {
        push_bytes(&mut doc, 5, text.as_bytes());
    }

    let mut index = Vec::new();
    push_bytes(&mut index, 2, &doc);
    index
}

#[test]
fn fresh_scip_with_matching_hash_populates_workspace_index_overlay() {
    let dir = TestDir::new();
    let src_text = indoc! {"
        pub struct Worker;
        impl Runner for Worker {}
    "};
    dir.write_str("src/worker.rs", src_text);

    let scip_bytes = make_scip_doc(
        "src/worker.rs",
        Some(src_text),
        "rust-analyzer cargo app 0.1.0 worker/Worker#",
        "rust-analyzer cargo app 0.1.0 api/Runner#",
        "rust-analyzer cargo app 0.1.0 api/Runner#",
        0,
    );
    let scip_path = dir.write_bytes("index.scip", &scip_bytes);

    let mut overlay = ArtifactOverlay::new();
    ingest_scip_into_overlay(
        dir.path(),
        &scip_path,
        "index.scip",
        FreshnessOptions {
            max_artifact_bytes: 1024 * 1024,
            unverified_hash_policy: UnverifiedHashPolicy::RequireVerified,
        },
        &mut overlay,
    )
    .expect("ingest fresh scip");

    assert!(overlay.stale_notices.is_empty(), "no stale notices");
    assert_eq!(
        overlay.evidence_source("src/worker.rs"),
        EvidenceSource::ScipArtifact,
        "evidence upgraded"
    );
    assert!(
        overlay.is_confidence_verified("src/worker.rs"),
        "hash match verifies confidence"
    );

    let mut ws = WorkspaceIndex::new();
    ws.merge_artifact_overlay(overlay);
    assert_eq!(
        ws.evidence_source("src/worker.rs"),
        EvidenceSource::ScipArtifact,
        "workspace index tracks evidence source"
    );
    assert_eq!(
        ws.files_for_symbol("Worker"),
        vec!["src/worker.rs"],
        "short symbol name indexed"
    );
    assert_eq!(
        ws.files_for_subtype("Runner"),
        vec!["src/worker.rs"],
        "is_implementation subtype edge indexed"
    );
}

#[test]
fn hash_mismatch_marks_document_stale_and_keeps_structural_confidence() {
    let dir = TestDir::new();
    dir.write_str("src/worker.rs", "pub struct WorkerV2;\n");

    let scip_bytes = make_scip_doc(
        "src/worker.rs",
        Some("pub struct WorkerV1;\n"),
        "pkg/Worker#",
        "pkg/Runner#",
        "pkg/Runner#",
        0,
    );
    let scip_path = dir.write_bytes("index.scip", &scip_bytes);

    let mut overlay = ArtifactOverlay::new();
    ingest_scip_into_overlay(
        dir.path(),
        &scip_path,
        "index.scip",
        FreshnessOptions {
            max_artifact_bytes: 1024 * 1024,
            unverified_hash_policy: UnverifiedHashPolicy::TrustUnverified,
        },
        &mut overlay,
    )
    .expect("ingest stale scip");

    assert_eq!(overlay.stale_notices.len(), 1, "one stale notice");
    assert_eq!(
        overlay.stale_notices[0].reason,
        StaleReason::HashMismatch,
        "hash mismatch detected"
    );
    assert_eq!(
        overlay.evidence_source("src/worker.rs"),
        EvidenceSource::Structural,
        "stale doc stays structural"
    );
}

#[rstest]
#[case::require_verified(
    UnverifiedHashPolicy::RequireVerified,
    ConfidenceVerification::Unverified
)]
#[case::trust_unverified(
    UnverifiedHashPolicy::TrustUnverified,
    ConfidenceVerification::Verified
)]
fn hashless_document_gates_confidence_upgrade_by_policy(
    #[case] policy: UnverifiedHashPolicy,
    #[case] expected: ConfidenceVerification,
) {
    let dir = TestDir::new();
    dir.write_str("src/a.rs", "fn alpha() {}\n");
    thread::sleep(Duration::from_millis(20));

    let scip_bytes = make_scip_doc("src/a.rs", None, "pkg/alpha().", "pkg/beta().", "pkg/T#", 0);
    let scip_path = dir.write_bytes("index.scip", &scip_bytes);

    let mut overlay = ArtifactOverlay::new();
    ingest_scip_into_overlay(
        dir.path(),
        &scip_path,
        "index.scip",
        FreshnessOptions {
            max_artifact_bytes: 1024 * 1024,
            unverified_hash_policy: policy,
        },
        &mut overlay,
    )
    .expect("ingest hashless scip");

    assert!(overlay.stale_notices.is_empty(), "mtime and bounds pass");
    assert_eq!(
        overlay.is_confidence_verified("src/a.rs"),
        expected.is_verified(),
        "confidence verification obeys UnverifiedHashPolicy"
    );
}

#[test]
fn span_out_of_bounds_marks_hashless_document_stale() {
    let dir = TestDir::new();
    dir.write_str("src/short.rs", "fn one() {}\n");
    thread::sleep(Duration::from_millis(20));

    let scip_bytes = make_scip_doc(
        "src/short.rs",
        None,
        "pkg/one().",
        "pkg/other().",
        "pkg/T#",
        50,
    );
    let scip_path = dir.write_bytes("index.scip", &scip_bytes);

    let mut overlay = ArtifactOverlay::new();
    ingest_scip_into_overlay(
        dir.path(),
        &scip_path,
        "index.scip",
        FreshnessOptions {
            max_artifact_bytes: 1024 * 1024,
            unverified_hash_policy: UnverifiedHashPolicy::TrustUnverified,
        },
        &mut overlay,
    )
    .expect("ingest out-of-bounds scip");

    assert_eq!(overlay.stale_notices.len(), 1, "one stale notice");
    assert_eq!(
        overlay.stale_notices[0].reason,
        StaleReason::SpanOutOfBounds {
            line: 51,
            file_lines: 1,
        },
        "span out of bounds detected"
    );
}

#[test]
fn lookup_table_with_blake3_verifies_and_merges_subtypes() {
    let dir = TestDir::new();
    let src = "pub struct Adapter;\n";
    dir.write_str("src/adapter.rs", src);
    let digest = blake3::hash(src.as_bytes()).to_hex().to_string();

    let payload = json!({
        "version": 1,
        "documents": [{
            "relative_path": "src/adapter.rs",
            "blake3": digest,
            "symbols": [{
                "symbol": "pkg/Adapter#",
                "display_name": "Adapter",
                "line": 1,
                "supertypes": ["pkg/Sink#"]
            }],
            "references": [{
                "symbol": "pkg/Sink#",
                "line": 1
            }]
        }]
    });
    let table_path = dir.write_bytes(
        "symbols.lookup.json",
        &serde_json::to_vec(&payload).expect("serialize lookup"),
    );

    let mut overlay = ArtifactOverlay::new();
    ingest_lookup_table_into_overlay(
        dir.path(),
        &table_path,
        "symbols.lookup.json",
        FreshnessOptions {
            max_artifact_bytes: 1024 * 1024,
            unverified_hash_policy: UnverifiedHashPolicy::RequireVerified,
        },
        &mut overlay,
    )
    .expect("ingest lookup table");

    assert!(overlay.stale_notices.is_empty(), "lookup table is fresh");
    assert!(
        overlay.is_confidence_verified("src/adapter.rs"),
        "manifest blake3 verifies confidence"
    );
    assert_eq!(
        overlay.files_for_subtype("Sink"),
        vec!["src/adapter.rs"],
        "supertype edge merged"
    );
}
