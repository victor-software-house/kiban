pub(crate) mod fixture;

use kiban_core::error::KibanError;
use rstest::rstest;

use self::fixture::TestDir;
use super::LuauRc;

#[test]
fn load_reads_valid_config_and_handles_missing_file() {
    let base = TestDir::new("ok");

    let missing = LuauRc::load(base.path()).expect("missing .luaurc returns default");
    assert_eq!(missing, LuauRc::default(), "missing .luaurc is default");

    let _ = base.write(
        ".luaurc",
        r#"{ "languageMode": "strict", "aliases": { "Rules": "./rules" } }"#,
    );
    let _ = base.write("rules/helper.luau", "return {}");
    let _ = base.write("rules/pkg/init.luau", "return {}");

    let loaded = LuauRc::load(base.path()).expect("valid .luaurc loads");
    assert_eq!(
        loaded.language_mode.as_deref(),
        Some("strict"),
        "languageMode loaded"
    );
    assert!(loaded.digest.is_some(), "digest computed");

    let caller = base.path().join("rules").join("main.luau");
    let via_alias = loaded
        .resolve_require(base.path(), &caller, "@Rules/helper")
        .expect("resolve @Rules/helper");
    assert!(
        via_alias.ends_with("helper.luau"),
        "resolved alias module: {}",
        via_alias.display()
    );

    let via_init = loaded
        .resolve_require(base.path(), &caller, "@rules/pkg")
        .expect("resolve @rules/pkg/init.luau");
    assert!(
        via_init.ends_with("init.luau"),
        "resolved init.luau: {}",
        via_init.display()
    );

    let via_rel = loaded
        .resolve_require(base.path(), &caller, "./helper.luau")
        .expect("resolve relative ./helper.luau");
    assert!(
        via_rel.ends_with("helper.luau"),
        "resolved relative module: {}",
        via_rel.display()
    );
}

#[rstest]
#[case::invalid_json("{ not json", "invalid JSON:")]
#[case::invalid_alias_name(r#"{"aliases": {"bad name": "rules"}}"#, "invalid alias name")]
#[case::parent_dir_alias(
    r#"{"aliases": {"esc": "../outside"}}"#,
    r#"alias "esc" must stay inside the repository"#
)]
#[case::absolute_alias(
    r#"{"aliases": {"abs": "/etc"}}"#,
    r#"alias "abs" must stay inside the repository"#
)]
fn load_rejects_invalid_luaurc_contents(#[case] contents: &str, #[case] expected_prefix: &str) {
    let base = TestDir::new("bad");
    let rc_path = base.write(".luaurc", contents);

    let err = LuauRc::load(base.path()).expect_err("invalid .luaurc must fail");
    let KibanError::Config { path, message } = err else {
        panic!("expected Config error, got {err:?}");
    };
    assert_eq!(path, rc_path, "config error path");
    assert!(
        message.starts_with(expected_prefix),
        "expected prefix {expected_prefix:?}, got {message:?}"
    );
}

#[rstest]
#[case::empty("", "module specifier must not be empty")]
#[case::parent_traversal(
    "../secret",
    "parent-directory traversal ('..') is forbidden; declare an @alias in .luaurc"
)]
#[case::absolute_posix("/etc/passwd", "absolute paths are forbidden in require(...)")]
#[case::absolute_win(r"\windows\system", "absolute paths are forbidden in require(...)")]
#[case::bare_name("bare", "require(...) must start with '@alias/' or './'")]
#[case::unknown_alias("@missing/mod", "unknown alias '@missing'; define it in .luaurc")]
#[case::missing_module("./does_not_exist", "no .luau module found at")]
fn resolve_require_rejects_unsafe_or_missing_specifiers(
    #[case] specifier: &str,
    #[case] expected_prefix: &str,
) {
    let base = TestDir::new("req");
    let rc = LuauRc::default();
    let caller = base.path().join("init.luau");

    let err = rc
        .resolve_require(base.path(), &caller, specifier)
        .expect_err("invalid require must fail");
    let KibanError::UnsafeRequire {
        specifier: got_spec,
        reason,
    } = err
    else {
        panic!("expected UnsafeRequire, got {err:?}");
    };
    assert_eq!(got_spec, specifier, "specifier echoed");
    assert!(
        reason.starts_with(expected_prefix),
        "expected reason prefix {expected_prefix:?}, got {reason:?}"
    );
}
