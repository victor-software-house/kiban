use std::path::Path;

use indoc::indoc;
use rstest::rstest;
use tree_sitter::Parser;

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
        Language::Python.default_statement_containers().first(),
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
#[case::py("app.py", Some(Language::Python))]
#[case::pyi("stubs.pyi", Some(Language::Python))]
#[case::upper_py("TOOL.PY", Some(Language::Python))]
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
#[case::python("python", Some(Language::Python))]
#[case::py("py", Some(Language::Python))]
#[case::pyi("pyi", Some(Language::Python))]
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

#[rstest]
#[case::env_python3(indoc! {"
    #!/usr/bin/env python3
    print('hi')
"}, Some(Language::Python))]
#[case::bin_python("#!/usr/bin/python3.12\n", Some(Language::Python))]
#[case::env_bash(indoc! {"
    #!/usr/bin/env bash
    echo hi
"}, Some(Language::Bash))]
#[case::plain_text("hello world\n", None)]
fn from_shebang_detects_python_and_shell(#[case] src: &str, #[case] expected: Option<Language>) {
    let detected = Language::from_shebang(src.as_bytes());
    assert_eq!(detected, expected);
    if let Some(lang) = detected {
        assert!(
            Language::SHEBANG_LANGUAGES.contains(&lang),
            "Language::SHEBANG_LANGUAGES must include shebang-detected {lang:?}"
        );
    }
}

#[rstest]
#[case::rust(Language::Rust, "fn main() {}")]
#[case::bash(Language::Bash, "echo ok")]
#[case::nix(Language::Nix, "{}")]
#[case::toml(Language::Toml, "a = 1")]
#[case::yaml(Language::Yaml, "a: 1")]
#[case::luau(Language::Luau, "local x = 1")]
#[case::swift(Language::Swift, "let x = 1")]
#[case::go(Language::Go, "package main")]
#[case::python(Language::Python, "x = 1")]
#[case::typescript(Language::TypeScript, "const x = 1;")]
#[case::tsx(Language::Tsx, "const x = <div/>;")]
fn static_grammar_node_kind_name_matches_parsed_root(#[case] lang: Language, #[case] src: &str) {
    let Some(grammar) = lang.static_grammar() else {
        assert!(
            !lang.is_grammar_enabled(),
            "enabled language {lang:?} must expose a static grammar"
        );
        return;
    };
    let mut parser = Parser::new();
    parser
        .set_language(grammar)
        .expect("set static grammar on parser");
    let tree = parser.parse(src, None).expect("parse sample snippet");
    let root = tree.root_node();
    assert_eq!(
        lang.node_kind_name(root.kind_id()),
        Some(root.kind()),
        "static node_kind_name must match Tree-sitter node.kind() for {lang:?}"
    );
}
