use std::path::Path;

use rstest::rstest;

use super::Language;

#[test]
fn default_statement_containers_cover_all_languages() {
    assert_eq!(
        Language::Rust.default_statement_containers().first(),
        Some(&"block")
    );
    assert_eq!(
        Language::TypeScript.default_statement_containers().first(),
        Some(&"statement_block")
    );
    assert_eq!(
        Language::Tsx.default_statement_containers().first(),
        Some(&"statement_block")
    );
    assert_eq!(
        Language::Go.default_statement_containers().first(),
        Some(&"block")
    );
    assert_eq!(
        Language::Swift.default_statement_containers().first(),
        Some(&"statements")
    );
    assert_eq!(
        Language::Nix.default_statement_containers().first(),
        Some(&"let_expression")
    );
    assert_eq!(
        Language::Bash.default_statement_containers().first(),
        Some(&"compound_statement")
    );
    assert_eq!(
        Language::Luau.default_statement_containers().first(),
        Some(&"block")
    );
    assert_eq!(
        Language::Toml.default_statement_containers().first(),
        Some(&"document")
    );
    assert_eq!(
        Language::Yaml.default_statement_containers().first(),
        Some(&"block_mapping")
    );
}

#[rstest]
#[case::ts("index.ts", Some(Language::TypeScript))]
#[case::mts("mod.mts", Some(Language::TypeScript))]
#[case::cts("cfg.cts", Some(Language::TypeScript))]
#[case::js("app.js", Some(Language::TypeScript))]
#[case::mjs("module.mjs", Some(Language::TypeScript))]
#[case::cjs("config.cjs", Some(Language::TypeScript))]
#[case::upper_js("APP.JS", Some(Language::TypeScript))]
#[case::tsx("App.tsx", Some(Language::Tsx))]
#[case::jsx("Component.jsx", Some(Language::Tsx))]
#[case::upper_jsx("VIEW.JSX", Some(Language::Tsx))]
#[case::unknown("README.md", None)]
fn from_path_maps_typescript_and_javascript_extensions(
    #[case] path: &str,
    #[case] expected: Option<Language>,
) {
    assert_eq!(
        Language::from_path(Path::new(path)),
        expected,
        "unexpected language for {path}"
    );
}

#[rstest]
#[case::ts("ts", Some(Language::TypeScript))]
#[case::typescript("typescript", Some(Language::TypeScript))]
#[case::js("js", Some(Language::TypeScript))]
#[case::javascript("javascript", Some(Language::TypeScript))]
#[case::tsx("tsx", Some(Language::Tsx))]
#[case::jsx("jsx", Some(Language::Tsx))]
fn parse_str_recognizes_javascript_and_jsx_aliases(
    #[case] raw: &str,
    #[case] expected: Option<Language>,
) {
    assert_eq!(
        Language::parse_str(raw),
        expected,
        "unexpected language for alias {raw}"
    );
}
