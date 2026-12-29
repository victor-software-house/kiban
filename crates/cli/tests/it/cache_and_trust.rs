use std::{collections::BTreeSet, path::Path};

use kiban::{
    core::{
        cache::{
            CacheMode, CacheSource, DuplicateFragment, EvalCache, FileStructureSummary,
            RemoteCacheConfig, RemoteCacheWrite,
        },
        diagnostic::{Diagnostic, Span},
        pack::BuiltinPackSource,
        plan::Severity,
        trust::{TrustLevel, TrustStore},
    },
    engine::{
        engine::{CheckOptions, run_check},
        files::FileScope,
    },
    luau::sandbox::evaluate_plan,
};
use rstest::rstest;

use crate::common::{Fixture, Suite};

fn sample_diag(path: &str, rule_id: &str) -> Diagnostic {
    Diagnostic {
        rule_id: rule_id.to_owned(),
        severity: Severity::Warn,
        path: path.to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 5,
            byte_start: 0,
            byte_end: 4,
        },
        message: "sample warning".to_owned(),
        note: None,
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}

fn populated_cache(digest: &str) -> EvalCache {
    let mut cache = EvalCache::new(digest);
    cache.record_full(
        "src/lib.rs".to_owned(),
        "blake-a".to_owned(),
        vec![sample_diag("src/lib.rs", "rust/demo")],
        Some(FileStructureSummary {
            total_lines: 42,
            inline_test_lines: 10,
            moved_test_targets: Vec::new(),
            prod_mod_targets: Vec::new(),
        }),
        Some(vec![DuplicateFragment {
            language: "rust".to_owned(),
            digest: "0123456789abcdef".to_owned(),
            span: Span {
                line: 1,
                column: 1,
                end_line: 12,
                end_column: 1,
                byte_start: 0,
                byte_end: 120,
            },
            tokens: 40,
            lines: 12,
            tier: 1,
            scope: None,
            is_exported: false,
            ast_shape: 0,
            subtree_hashes: Vec::new(),
            stmt_hashes: Vec::new(),
            stmt_weights: Vec::new(),
        }]),
    );
    cache.record(
        "src/stale.rs".to_owned(),
        "blake-b".to_owned(),
        vec![sample_diag("src/stale.rs", "rust/old")],
    );
    cache
}

#[test]
fn eval_cache_authenticated_round_trip_and_lookup_semantics() {
    let mut cache = populated_cache("cfg-1");
    assert!(!cache.is_empty());
    assert!(cache.remote_key().ends_with("/cfg-1.json"));

    let view = cache
        .lookup_full("src/lib.rs", "blake-a")
        .expect("matching path and hash must hit");
    assert_eq!(view.diagnostics.len(), 1);
    assert_eq!(view.structure.expect("structure").total_lines, 42);
    assert_eq!(view.duplicates.expect("duplicates").len(), 1);
    assert!(cache.lookup("src/lib.rs", "wrong-hash").is_none());
    assert!(cache.lookup_entry("src/missing.rs", "blake-a").is_none());

    let encoded = cache
        .encode_authenticated("super-secret-key")
        .expect("authenticated encode must succeed");
    let decoded = EvalCache::decode_authenticated(&encoded, "cfg-1", "super-secret-key")
        .expect("valid MAC and digest must decode");
    assert!(decoded.lookup_full("src/lib.rs", "blake-a").is_some());

    let live = BTreeSet::from(["src/lib.rs".to_owned()]);
    assert_eq!(cache.retain_paths(&live), 1);
    assert!(cache.lookup("src/stale.rs", "blake-b").is_none());
}

#[rstest]
#[case::empty_key("cfg-1", "", false)]
#[case::whitespace_key("cfg-1", "   ", false)]
#[case::wrong_key("cfg-1", "wrong-secret", false)]
#[case::wrong_digest("cfg-other", "super-secret-key", false)]
#[case::tampered_payload("cfg-1", "super-secret-key", true)]
fn eval_cache_rejects_unauthenticated_or_tampered_snapshots(
    #[case] decode_digest: &str,
    #[case] decode_key: &str,
    #[case] tamper: bool,
) {
    let cache = populated_cache("cfg-1");
    let err = cache
        .encode_authenticated("   ")
        .expect_err("blank secret must be rejected");
    assert_eq!(
        err.to_string(),
        "remote cache signing key must not be empty"
    );

    let mut bytes = cache
        .encode_authenticated("super-secret-key")
        .expect("encode valid snapshot");
    if tamper {
        let last = bytes.len().saturating_sub(1);
        bytes[last] ^= 0x01;
    }
    assert!(EvalCache::decode_authenticated(&bytes, decode_digest, decode_key).is_none());
    let unsigned = cache.encode_bytes().expect("encode unsigned");
    assert!(EvalCache::decode_authenticated(&unsigned, "cfg-1", "super-secret-key").is_none());
}

#[test]
fn eval_cache_save_load_and_corrupt_file_recovery() {
    let suite = Suite::new("cache-disk").expect("suite");
    let sc = suite.scenario("disk").expect("scenario");
    let path = sc.cache_file();

    let cache = populated_cache("cfg-disk");
    cache.save(&path).expect("atomic save");
    let loaded = EvalCache::load(&path, "cfg-disk");
    assert!(loaded.lookup("src/lib.rs", "blake-a").is_some());

    let wrong_digest = EvalCache::load(&path, "cfg-stale");
    assert!(wrong_digest.is_empty());

    sc.file("corrupt.json", "{not valid json")
        .expect("seed corrupt");
    let corrupt = EvalCache::load(&sc.path().join("corrupt.json"), "cfg-disk");
    assert!(corrupt.is_empty());
}

#[test]
fn remote_file_cache_hydrates_respects_read_only_and_rejects_tampering() {
    let suite = Suite::new("remote-cache-e2e").expect("suite");
    let repo = suite.scenario("repo").expect("repo scenario");
    let remote = suite.scenario("remote").expect("remote scenario");

    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn clean() -> u32 { 1 }\n")
        .expect("src/lib.rs");

    let plan = evaluate_plan(repo.path(), &BuiltinPackSource).expect("plan");
    let endpoint = format!("file://{}", remote.path().display());

    let seed_report = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Enabled,
            cache_file: Some(repo.cache_file()),
            remote_cache: Some(RemoteCacheConfig {
                endpoint: endpoint.clone(),
                token: None,
                signing_key: "test-hmac-key".to_owned(),
                write: RemoteCacheWrite::ReadWrite,
                timeout_ms: RemoteCacheConfig::DEFAULT_TIMEOUT_MS,
            }),
            selectors: Vec::new(),
            ..CheckOptions::default()
        },
    )
    .expect("seed check");
    assert_eq!(seed_report.cache_source, CacheSource::Cold);

    let fresh_local = suite.scenario("fresh-local").expect("fresh local");
    let hydrated = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Enabled,
            cache_file: Some(fresh_local.cache_file()),
            remote_cache: Some(RemoteCacheConfig::read_only(&endpoint, "test-hmac-key")),
            selectors: Vec::new(),
            ..CheckOptions::default()
        },
    )
    .expect("hydrated check");
    assert_eq!(hydrated.cache_source, CacheSource::Remote);
    assert!(fresh_local.cache_file().is_file());

    let wrong_key_local = suite.scenario("wrong-key").expect("wrong key");
    let rejected = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Enabled,
            cache_file: Some(wrong_key_local.cache_file()),
            remote_cache: Some(RemoteCacheConfig::read_only(&endpoint, "wrong-key")),
            selectors: Vec::new(),
            ..CheckOptions::default()
        },
    )
    .expect("wrong key check");
    assert_eq!(rejected.cache_source, CacheSource::Cold);

    let ro_remote = suite.scenario("ro-remote").expect("ro remote");
    let ro_endpoint = format!("file://{}", ro_remote.path().display());
    let ro_local = suite.scenario("ro-local").expect("ro local");
    let ro_report = run_check(
        repo.path(),
        &plan,
        &CheckOptions {
            scope: FileScope::All,
            cache_mode: CacheMode::Enabled,
            cache_file: Some(ro_local.cache_file()),
            remote_cache: Some(RemoteCacheConfig::read_only(&ro_endpoint, "test-hmac-key")),
            selectors: Vec::new(),
            ..CheckOptions::default()
        },
    )
    .expect("read-only check");
    assert_eq!(ro_report.cache_source, CacheSource::Cold);
    assert!(
        !ro_remote
            .path()
            .join(EvalCache::new(&plan.config_digest).remote_key())
            .exists(),
        "read-only remote cache must never upload snapshots"
    );
}

#[test]
fn trust_store_persists_sorts_revokes_and_recovers_from_invalid_state() {
    let suite = Suite::new("trust-store").expect("suite");
    let sc = suite.scenario("state").expect("scenario");
    let state_file = sc.path().join("state/trust.json");

    let empty = TrustStore::load(&state_file);
    assert_eq!(empty.level_for(sc.path()), TrustLevel::Untrusted);
    assert!(!empty.is_trusted(sc.path()));

    let mut store = TrustStore::new();
    let repo_a = sc.path().join("alpha");
    let repo_b = sc.path().join("beta");
    let key_b = store.trust(&repo_b);
    let key_a = store.trust(&repo_a);
    assert_eq!(store.roots(), vec![key_a, key_b]);
    assert!(store.is_trusted(&repo_a));

    store.save(&state_file).expect("save trust store");
    let mut reloaded = TrustStore::load(&state_file);
    assert_eq!(reloaded.level_for(&repo_a), TrustLevel::Trusted);
    assert!(reloaded.revoke(&repo_a));
    assert!(!reloaded.revoke(&repo_a));
    assert!(!reloaded.is_trusted(&repo_a));

    let bad_schema = sc
        .file(
            "bad-schema.json",
            r#"{"version":99,"trusted_roots":["/tmp"]}"#,
        )
        .expect("write bad schema");
    assert_eq!(TrustStore::load(&bad_schema).roots(), Vec::<String>::new());

    let invalid_json = sc.file("invalid.json", "not-json").expect("write invalid");
    assert_eq!(
        TrustStore::load(&invalid_json).roots(),
        Vec::<String>::new()
    );

    let _ = Fixture::new("touch-fixture").file(Path::new("README.md"), "# ok\n");
}
