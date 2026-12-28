use kiban_index::{IndexConfig, extract_file_entry};
use kiban_syntax::{
    Parser,
    lang::{Language, LanguageId},
};
use rstest::rstest;

use super::compile_template;
use crate::config::{SigilOverride, StmConfig};

fn entry_for(lang: Language, path: &str, src: &str) -> kiban_index::FileIndexEntry {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(src, None).expect("parse");
    extract_file_entry(path, lang, &tree, src.as_bytes(), &IndexConfig::default())
}

#[test]
fn prefilter_skips_files_missing_required_literals() {
    let cfg = StmConfig::default();
    let tpl = compile_template(Language::Rust, "$X.unwrap_or_else($F)", &cfg, &[])
        .expect("compile rust template");
    assert!(
        tpl.required_literals
            .iter()
            .any(|lit| lit == "unwrap_or_else"),
        "required literal extracted: {:?}",
        tpl.required_literals
    );

    let idx_cfg = IndexConfig::default();
    let hit = entry_for(
        Language::Rust,
        "src/hit.rs",
        "fn demo(v: Option<i32>) -> i32 { v.unwrap_or_else(|| 1) }",
    );
    let miss = entry_for(
        Language::Rust,
        "src/miss.rs",
        "fn demo(v: Option<i32>) -> i32 { v.unwrap_or(1) }",
    );

    assert!(
        tpl.may_match_entry(&hit, &idx_cfg),
        "matching file passes slab prefilter"
    );
    assert!(
        !tpl.may_match_entry(&miss, &idx_cfg),
        "file lacking unwrap_or_else skips CST walk"
    );
}

#[test]
fn compiles_template_with_custom_bash_sigils() {
    let bash_cfg = StmConfig {
        per_lang_sigils: vec![SigilOverride {
            lang: LanguageId::Builtin(Language::Bash),
            single: "@".to_owned(),
            variadic: "@@@".to_owned(),
        }],
        ..StmConfig::default()
    };
    let bash_tpl =
        compile_template(Language::Bash, "echo @MSG", &bash_cfg, &[]).expect("bash template");
    assert_eq!(bash_tpl.lang, Language::Bash, "bash template compiles");
}

#[rstest]
#[case::rust(Language::Rust, "$X == $X")]
#[case::typescript(Language::TypeScript, "call($$$ARGS)")]
#[case::go(Language::Go, "call($$$ARGS)")]
#[case::swift(Language::Swift, "call($$$ARGS)")]
#[case::luau(Language::Luau, "call($$$ARGS)")]
fn compiles_templates_across_languages(#[case] lang: Language, #[case] pat: &str) {
    let cfg = StmConfig::default();
    let compiled = compile_template(lang, pat, &cfg, &[]);
    assert!(compiled.is_ok(), "template for {lang:?} must compile");
}
