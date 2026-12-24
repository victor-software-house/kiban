#[cfg(unix)]
use std::fs::{self, Permissions};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;

use ctl_core::fixture::Suite;
use indoc::indoc;
use rstest::rstest;

use super::{
    BinaryOrigin, builtin_servers, default_server_ids_for_language, discover_server_binary,
    resolve_language_server_ids, resolve_servers_for_language,
};
use crate::config::{FeatureMaskOverlay, LspBridgeConfig, ServerOverlay, ServerSpec};

#[rstest]
#[case::negate_and_expand(
    &["vtsls", "tsgo", "typescript-language-server"],
    &["!tsgo", "custom-ts", "..."],
    &["custom-ts", "vtsls", "typescript-language-server"]
)]
#[case::replace_without_ellipsis(
    &["vtsls", "tsgo", "typescript-language-server"],
    &["custom-ts"],
    &["custom-ts"]
)]
#[case::negation_only_keeps_remaining(
    &["vtsls", "tsgo", "typescript-language-server"],
    &["!vtsls"],
    &["tsgo", "typescript-language-server"]
)]
#[case::reorder_with_ellipsis(
    &["vtsls", "tsgo", "typescript-language-server"],
    &["tsgo", "..."],
    &["tsgo", "vtsls", "typescript-language-server"]
)]
fn override_algebra_handles_negation_and_ellipsis(
    #[case] defaults: &[&str],
    #[case] overrides: &[&str],
    #[case] expected: &[&str],
) {
    let defs: Vec<String> = defaults.iter().map(|s| (*s).to_owned()).collect();
    let overs: Vec<String> = overrides.iter().map(|s| (*s).to_owned()).collect();
    let got = resolve_language_server_ids(&defs, Some(&overs));
    let exp: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(got, exp);
}

#[rstest]
fn builtin_registry_contains_each_documented_server(
    #[values(
        "rust-analyzer",
        "vtsls",
        "tsgo",
        "typescript-language-server",
        "gopls",
        "sourcekit-lsp",
        "nixd",
        "nil",
        "luau-lsp",
        "bash-language-server",
        "pyright",
        "ty"
    )]
    id: &str,
) {
    let reg = builtin_servers();
    assert!(reg.contains_key(id), "missing built-in server `{id}`");
    assert_eq!(
        default_server_ids_for_language("rust"),
        vec!["rust-analyzer".to_owned()]
    );
}

#[test]
fn external_toml_registry_and_overlays_override_builtin_fields_cleanly() {
    let suite = Suite::new("lsp-registry-toml");
    let repo = suite.scenario("repo");
    repo.file(
        "servers.toml",
        indoc! {r#"
            [languages]
            zig = ["zls"]

            [servers.zls]
            languages = ["zig"]
            cmd = "zls"
            args = ["--log-level=warn"]
            root_markers = ["build.zig"]

            [servers.vtsls]
            args = ["--custom"]
        "#},
    );

    let mut cfg = LspBridgeConfig {
        registry_file: Some("servers.toml".to_owned()),
        ..LspBridgeConfig::default()
    };
    cfg.servers.insert(
        "vtsls".to_owned(),
        ServerOverlay {
            args: Some(Vec::new()),
            features: Some(FeatureMaskOverlay {
                diagnostics: Some(false),
                ..FeatureMaskOverlay::default()
            }),
            ..ServerOverlay::default()
        },
    );

    let zig = resolve_servers_for_language("zig", &cfg, repo.path());
    assert_eq!(zig.len(), 1);
    assert_eq!(zig[0].id, "zls");
    assert_eq!(zig[0].args, vec!["--log-level=warn".to_owned()]);

    let ts = resolve_servers_for_language("ts", &cfg, repo.path());
    assert_eq!(ts[0].id, "vtsls");
    assert!(
        ts[0].args.is_empty(),
        "explicit empty args overlay must win"
    );
    assert!(
        !ts[0].features.diagnostics && ts[0].features.type_queries,
        "partial features object deep-merges cleanly"
    );
}

#[cfg(unix)]
#[test]
fn discovery_prefers_explicit_path_and_rejects_broken_shims() {
    let suite = Suite::new("lsp-discovery");
    let repo = suite.scenario("repo");
    let good_bin = repo.file(
        "good-lsp",
        indoc! {"
            #!/bin/sh
            exit 0
        "},
    );
    let bad_bin = repo.file(
        "bad-lsp",
        indoc! {"
            #!/bin/sh
            exit 1
        "},
    );
    fs::set_permissions(&good_bin, Permissions::from_mode(0o755)).expect("chmod good");
    fs::set_permissions(&bad_bin, Permissions::from_mode(0o755)).expect("chmod bad");

    let mut good_spec = ServerSpec::new("custom", &["rust"], "custom", &[], &[]);
    good_spec.binary_path = Some(good_bin.display().to_string());
    let resolved = discover_server_binary(&good_spec, repo.path()).expect("good binary resolves");
    assert_eq!(resolved.source, BinaryOrigin::ExplicitPath);
    assert_eq!(resolved.path, good_bin);

    let mut bad_spec = ServerSpec::new("broken", &["rust"], "broken", &[], &[]);
    bad_spec.binary_path = Some(bad_bin.display().to_string());
    assert!(
        discover_server_binary(&bad_spec, repo.path()).is_none(),
        "failing liveness probe must skip broken binary"
    );
}
