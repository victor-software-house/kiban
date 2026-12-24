use indoc::indoc;
use kiban_core::trust::TrustLevel;
use rstest::rstest;
use serde_json::json;

use super::{CliLspOverride, ExecutionSurface, LspBridgeConfig, ServerSpec, SurfaceMode};
use crate::encoding::{OffsetEncoding, byte_offset_to_position, position_to_byte_offset};

#[rstest]
#[case::check_default(
    ExecutionSurface::CliCheck,
    CliLspOverride::Inherit,
    SurfaceMode::SocketOnly
)]
#[case::preflight_default(
    ExecutionSurface::CliPreflight,
    CliLspOverride::Inherit,
    SurfaceMode::SocketOnly
)]
#[case::refactor_default(
    ExecutionSurface::CliRefactor,
    CliLspOverride::Inherit,
    SurfaceMode::Auto
)]
#[case::mcp_default(
    ExecutionSurface::McpSession,
    CliLspOverride::Inherit,
    SurfaceMode::Auto
)]
#[case::lsp_default(
    ExecutionSurface::LspServer,
    CliLspOverride::Inherit,
    SurfaceMode::Auto
)]
#[case::check_forced_on(
    ExecutionSurface::CliCheck,
    CliLspOverride::ForceAuto,
    SurfaceMode::Auto
)]
#[case::refactor_forced_off(
    ExecutionSurface::CliRefactor,
    CliLspOverride::ForceOff,
    SurfaceMode::Off
)]
fn surface_defaults_and_cli_overrides_resolve_correctly(
    #[case] surface: ExecutionSurface,
    #[case] cli: CliLspOverride,
    #[case] expected: SurfaceMode,
) {
    let cfg = LspBridgeConfig::default();
    assert_eq!(cfg.effective_mode(surface, cli), expected);
}

#[rstest]
#[case::cli_check_untrusted(ExecutionSurface::CliCheck, TrustLevel::Untrusted, true)]
#[case::cli_preflight_untrusted(ExecutionSurface::CliPreflight, TrustLevel::Untrusted, true)]
#[case::cli_refactor_untrusted(ExecutionSurface::CliRefactor, TrustLevel::Untrusted, true)]
#[case::mcp_untrusted(ExecutionSurface::McpSession, TrustLevel::Untrusted, true)]
#[case::lsp_untrusted(ExecutionSurface::LspServer, TrustLevel::Untrusted, false)]
#[case::lsp_trusted(ExecutionSurface::LspServer, TrustLevel::Trusted, true)]
fn trust_boundary_applies_only_to_kiban_lsp(
    #[case] surface: ExecutionSurface,
    #[case] trust: TrustLevel,
    #[case] expected: bool,
) {
    assert_eq!(LspBridgeConfig::can_spawn_stdio(surface, trust), expected);
}

#[rstest]
#[case::utf8_after_emoji(OffsetEncoding::Utf8, 8)]
#[case::utf16_after_emoji(OffsetEncoding::Utf16, 6)]
#[case::utf32_after_emoji(OffsetEncoding::Utf32, 5)]
fn offset_encoding_round_trips_surrogate_pairs(
    #[case] encoding: OffsetEncoding,
    #[case] expected_col: u32,
) {
    let src = indoc! {"
        fn main() {}
        let \u{1F680} = 1;
    "};
    let byte_after_emoji = src.find(" = 1").expect("marker offset");
    let (line, col) = byte_offset_to_position(src, byte_after_emoji, encoding);
    assert_eq!(line, 1);
    assert_eq!(col, expected_col);
    let back = position_to_byte_offset(src, line, col, encoding);
    assert_eq!(back, byte_after_emoji);
}

#[test]
fn config_parses_luau_overrides_and_rejects_invalid_and_unknown_values() {
    let cfg = LspBridgeConfig::from_json_override(&json!({
        "cli_mode": "auto",
        "startup_timeout_ms": 3000,
        "request_timeout_ms": 900,
        "language_servers": {
            "ts": ["!tsgo", "custom-ts", "..."]
        },
        "servers": {
            "custom-ts": {
                "cmd": "custom-ts-lsp",
                "args": ["--stdio"],
                "socket": "unix:///tmp/custom.sock",
                "offset_encoding": "utf-8",
                "features": {
                    "diagnostics": false,
                    "types": true
                }
            }
        }
    }))
    .expect("valid override");

    assert_eq!(cfg.cli_mode, SurfaceMode::Auto);
    assert_eq!(cfg.startup_timeout_ms, 3000);
    assert_eq!(cfg.request_timeout_ms, 900);
    let overlay = cfg
        .servers
        .get("custom-ts")
        .cloned()
        .expect("custom server");
    let custom = ServerSpec::from_overlays(
        "custom-ts",
        [overlay],
        cfg.startup_timeout_ms,
        cfg.request_timeout_ms,
    );
    assert_eq!(custom.offset_encoding, Some(OffsetEncoding::Utf8));
    assert!(!custom.features.diagnostics);
    assert!(custom.features.type_queries);

    let bad_mode = LspBridgeConfig::from_json_override(&json!({ "cli_mode": "bogus" }));
    assert!(bad_mode.is_err(), "invalid cli_mode must error");

    let unknown_key = LspBridgeConfig::from_json_override(&json!({ "typo_field": true }));
    assert!(unknown_key.is_err(), "unknown config key must be rejected");
}
