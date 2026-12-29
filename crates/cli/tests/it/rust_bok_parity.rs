//! Parity and rendering tests for native `@std/rust` `bok` rules.

use std::process::ExitCode;

use indoc::{formatdoc, indoc};
use insta::assert_snapshot;
use kiban::core::plan::Severity;
use rstest::{Context, rstest};
use serde_json::Value;

use crate::common::{Fixture, Suite, case_settings, run_kiban_bin};

#[rstest]
#[case::duplicate_serde_bok_derive_and_attr(
    indoc! {r#"
        #[derive(Debug, Clone, Copy, Serialize, Deserialize, EnumStr)]
        #[bok(trim, case_insensitive)]
        pub enum OffsetEncoding {
            #[serde(rename = "utf-8", alias = "utf8")]
            #[bok(rename = "utf-8", alias = "utf8")]
            Utf8,
        }
    "#},
    "rust/no-duplicate-serde-bok",
    Some(Severity::Error)
)]
#[case::duplicate_serde_bok_try_from(
    indoc! {r#"
        #[derive(Debug, Clone, Copy, bok::EnumStr)]
        #[serde(try_from = "String")]
        pub enum Format {
            TarGz,
            Zip,
        }
    "#},
    "rust/no-duplicate-serde-bok",
    Some(Severity::Error)
)]
#[case::duplicate_serde_bok_clean_bok_serde(
    indoc! {r#"
        #[derive(Debug, Clone, Copy, bok::EnumStr)]
        #[bok(rename_all = "kebab-case", serde)]
        pub enum Mode {
            Fast,
            Slow,
        }
    "#},
    "rust/no-duplicate-serde-bok",
    None
)]
#[case::duplicate_serde_bok_exempts_json_schema(
    indoc! {r#"
        #[derive(Debug, Clone, Copy, bok::EnumStr)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[cfg_attr(feature = "schema", serde(rename_all = "lowercase"))]
        pub enum Severity {
            Error,
            Warn,
        }
    "#},
    "rust/no-duplicate-serde-bok",
    None
)]
#[case::bok_passthrough_parse(
    indoc! {"
        #[derive(bok::EnumStr)]
        pub enum OffsetEncoding {
            Utf8,
        }
        impl OffsetEncoding {
            pub fn parse(raw: &str) -> Option<Self> {
                Self::parse_str(raw)
            }
        }
    "},
    "rust/no-bok-passthrough-method",
    Some(Severity::Error)
)]
#[case::bok_passthrough_as_wire(
    indoc! {"
        #[derive(bok::EnumStr)]
        pub enum OffsetEncoding {
            Utf8,
        }
        impl OffsetEncoding {
            pub const fn as_wire(self) -> &'static str {
                self.as_str()
            }
        }
    "},
    "rust/no-bok-passthrough-method",
    Some(Severity::Error)
)]
#[case::bok_passthrough_explicit_return(
    indoc! {"
        #[derive(bok::EnumStr)]
        pub enum OffsetEncoding {
            Utf8,
        }
        impl OffsetEncoding {
            pub const fn as_wire(self) -> &'static str {
                return self.as_str();
            }
        }
    "},
    "rust/no-bok-passthrough-method",
    Some(Severity::Error)
)]
#[case::bok_passthrough_plain_newtype_clean(
    indoc! {"
        pub struct RecordId(String);
        impl RecordId {
            pub fn as_str(&self) -> &str {
                &self.0
            }
            pub fn id(&self) -> &str {
                self.as_str()
            }
        }
    "},
    "rust/no-bok-passthrough-method",
    None
)]
#[case::bok_passthrough_trait_impl_clean(
    indoc! {"
        impl AsRef<str> for OffsetEncoding {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }
    "},
    "rust/no-bok-passthrough-method",
    None
)]
#[case::repeated_bok_default_four_warns(
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Options {
            #[bok(default)]
            pub a: bool,
            #[bok(default)]
            pub b: bool,
            #[bok(default)]
            pub c: bool,
            #[bok(default)]
            pub d: bool,
        }
    "},
    "rust/no-repeated-bok-default",
    Some(Severity::Warn)
)]
#[case::repeated_bok_default_custom_expr_clean(
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Options {
            #[bok(default = 1)]
            pub a: u32,
            #[bok(default = 2)]
            pub b: u32,
            #[bok(default = 3)]
            pub c: u32,
            #[bok(default = 4)]
            pub d: u32,
        }
    "},
    "rust/no-repeated-bok-default",
    None
)]
#[case::manual_enum_str_as_str(
    indoc! {r#"
        impl Encoding {
            pub const fn as_str(self) -> &'static str {
                match self {
                    Self::Utf8 => "utf-8",
                    Self::Utf16 => "utf-16",
                    Self::Utf32 => "utf-32",
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    Some(Severity::Error)
)]
#[case::manual_enum_str_parse(
    indoc! {r#"
        impl Encoding {
            pub fn parse(raw: &str) -> Option<Self> {
                match raw.trim() {
                    "utf-8" | "utf8" => Some(Self::Utf8),
                    "utf-16" | "utf16" => Some(Self::Utf16),
                    "utf-32" | "utf32" => Some(Self::Utf32),
                    _ => None,
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    Some(Severity::Error)
)]
#[case::manual_enum_str_keyword_if_arm(
    indoc! {r#"
        impl Keyword {
            pub fn parse(raw: &str) -> Option<Self> {
                match raw {
                    "if" => Some(Self::If),
                    "else" => Some(Self::Else),
                    "while" => Some(Self::While),
                    _ => None,
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    Some(Severity::Error)
)]
#[case::manual_enum_str_prose_description_clean(
    indoc! {r#"
        impl Mode {
            pub const fn description(self) -> &'static str {
                match self {
                    Self::Fast => "Fast mode",
                    Self::Slow => "Slow mode",
                    Self::Safe => "Safe mode",
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    None
)]
#[case::manual_enum_str_catch_all_variant_clean(
    indoc! {r#"
        impl FromStr for Kind {
            type Err = Infallible;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    "a" => Ok(Self::A),
                    "b" => Ok(Self::B),
                    "c" => Ok(Self::C),
                    other => Ok(Self::Custom(other.to_owned())),
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    None
)]
#[case::manual_enum_str_guarded_string_arm_clean(
    indoc! {r#"
        impl Kind {
            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    "a" => Some(Self::A),
                    "b" => Some(Self::B),
                    "c" => Some(Self::C),
                    other if other.starts_with("x-") => Some(Self::Custom(other.into())),
                    _ => None,
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    None
)]
#[case::manual_enum_str_literal_non_unit_arm_clean(
    indoc! {r#"
        impl Kind {
            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    "a" => Some(Self::A),
                    "b" => Some(Self::B),
                    "c" => Some(Self::C),
                    "custom" => Some(Self::Custom(0)),
                    _ => None,
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    None
)]
#[case::manual_enum_str_block_arm_clean(
    indoc! {r#"
        impl Kind {
            pub fn parse(s: &str) -> Result<Self, Infallible> {
                match s {
                    "a" => Ok(Self::A),
                    "b" => Ok(Self::B),
                    "c" => Ok(Self::C),
                    other => { Ok(Self::Custom(other.to_owned())) }
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    None
)]
#[case::manual_enum_str_side_effect_literal_block_clean(
    indoc! {r#"
        impl Kind {
            pub fn parse(s: &str) -> Result<Self, Infallible> {
                match s {
                    "a" => { record_use(); Ok(Self::A) }
                    "b" => Ok(Self::B),
                    "c" => Ok(Self::C),
                    "d" => Ok(Self::D),
                    _ => Err(Infallible),
                }
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    None
)]
#[case::manual_enum_str_explicit_return(
    indoc! {r#"
        impl Encoding {
            pub const fn as_str(self) -> &'static str {
                return match self {
                    Self::Utf8 => "utf-8",
                    Self::Utf16 => "utf-16",
                    Self::Utf32 => "utf-32",
                };
            }
        }
    "#},
    "rust/no-manual-enum-str-match",
    Some(Severity::Error)
)]
#[case::manual_with_setter_ladder(
    indoc! {"
        impl Config {
            pub fn with_host(mut self, host: impl Into<String>) -> Self {
                self.host = host.into();
                self
            }
            pub fn with_port(mut self, port: u16) -> Self {
                self.port = port;
                self
            }
            pub fn with_verbose(mut self) -> Self {
                self.verbose = true;
                self
            }
        }
    "},
    "rust/no-manual-with-setter-ladder",
    Some(Severity::Error)
)]
#[case::manual_with_setter_two_methods_clean(
    indoc! {"
        impl Config {
            pub fn with_host(mut self, host: String) -> Self {
                self.host = host;
                self
            }
            pub fn with_port(mut self, port: u16) -> Self {
                self.port = port;
                self
            }
        }
    "},
    "rust/no-manual-with-setter-ladder",
    None
)]
#[case::static_toml_lazylock_include_str(
    indoc! {r#"
        static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
            toml::from_str(include_str!("defaults.toml")).expect("valid")
        });
    "#},
    "rust/no-static-toml-lazylock",
    Some(Severity::Warn)
)]
#[case::static_toml_lazylock_turbofish(
    indoc! {r#"
        static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
            toml::from_str::<Defaults>(include_str!("defaults.toml")).expect("valid")
        });
    "#},
    "rust/no-static-toml-lazylock",
    Some(Severity::Warn)
)]
#[case::static_toml_lazylock_scoped_const(
    indoc! {r#"
        static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
            toml::from_str(assets::DEFAULTS_TOML).expect("valid")
        });
    "#},
    "rust/no-static-toml-lazylock",
    Some(Severity::Warn)
)]
#[case::static_toml_lazylock_ref_const(
    indoc! {r#"
        static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
            toml::from_str(&DEFAULTS_TOML).expect("valid")
        });
    "#},
    "rust/no-static-toml-lazylock",
    Some(Severity::Warn)
)]
#[case::static_toml_lazylock_inline_runtime_read_clean(
    indoc! {r#"
        static CFG: LazyLock<Cfg> = LazyLock::new(|| {
            toml::from_str(&std::fs::read_to_string("/etc/app.toml").unwrap()).unwrap()
        });
    "#},
    "rust/no-static-toml-lazylock",
    None
)]
#[case::static_toml_lazylock_runtime_file_clean(
    indoc! {r#"
        static CFG: LazyLock<Cfg> = LazyLock::new(|| {
            let raw = std::fs::read_to_string("/etc/app.toml").unwrap();
            toml::from_str(&raw).unwrap()
        });
    "#},
    "rust/no-static-toml-lazylock",
    None
)]
#[case::static_toml_lazylock_runtime_static_ref_clean(
    indoc! {r#"
        static RAW: LazyLock<String> = LazyLock::new(|| {
            std::fs::read_to_string("/etc/app.toml").unwrap()
        });
        static CFG: LazyLock<Cfg> = LazyLock::new(|| {
            toml::from_str(&RAW).unwrap()
        });
    "#},
    "rust/no-static-toml-lazylock",
    None
)]
#[case::static_toml_lazylock_once_cell_lazy_block_clean(
    indoc! {r#"
        fn load() {
            static RAW: once_cell::sync::Lazy<String> = once_cell::sync::Lazy::new(|| {
                std::fs::read_to_string("/etc/app.toml").unwrap()
            });
            static CFG: LazyLock<Cfg> = LazyLock::new(|| {
                toml::from_str(&RAW).unwrap()
            });
        }
    "#},
    "rust/no-static-toml-lazylock",
    None
)]
#[case::static_toml_lazylock_shadowing_inner_const(
    indoc! {r#"
        static RAW: LazyLock<String> = LazyLock::new(|| String::new());
        mod inner {
            const RAW: &str = "a = 1";
            static CFG: LazyLock<Cfg> = LazyLock::new(|| {
                toml::from_str(RAW).unwrap()
            });
        }
    "#},
    "rust/no-static-toml-lazylock",
    Some(Severity::Warn)
)]
#[case::static_toml_lazylock_outer_static_stopped_at_mod(
    indoc! {"
        static RAW: LazyLock<String> = LazyLock::new(|| String::new());
        mod inner {
            use crate::assets::RAW;
            static CFG: LazyLock<Cfg> = LazyLock::new(|| {
                toml::from_str(RAW).unwrap()
            });
        }
    "},
    "rust/no-static-toml-lazylock",
    Some(Severity::Warn)
)]
fn rust_bok_rules_match_positive_and_negative_cases(
    #[case] src: &str,
    #[case] rule_id: &str,
    #[case] expected: Option<Severity>,
) {
    let fixture = Fixture::rust("bok_parity").file("src/lib.rs", src);

    let report = fixture.check();
    let matched: Vec<Severity> = report
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == rule_id)
        .map(|d| d.severity)
        .collect();

    match expected {
        Some(sev) => assert_eq!(matched, vec![sev], "expected {rule_id} at {sev:?}"),
        None => assert_eq!(matched, Vec::<Severity>::new(), "unexpected {rule_id}"),
    }
}

#[rstest]
fn rust_bok_rules_honor_thresholds_and_list_overrides() {
    let fixture = Fixture::with_luau(
        "bok_overrides",
        indoc! {r#"
            repo { default_branch = "main" }
            use { "@std/rust" }
            configure "rust/no-duplicate-serde-bok" { exempt_derives = { "CustomSchema" } }
            configure "rust/no-bok-passthrough-method" { exempt_methods = { "parse" } }
            configure "rust/no-repeated-bok-default" { min_fields = 5 }
            configure "rust/no-manual-enum-str-match" { min_variants = 4, as_str_methods = { "to_tag" } }
            configure "rust/no-manual-with-setter-ladder" { min_methods = 4, prefix = "set_" }
            configure "rust/no-static-toml-lazylock" { embed_parse_fns = { "custom_cfg::parse" } }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {r#"
            #[derive(Debug, Clone, Copy, Serialize, EnumStr, CustomSchema)]
            #[bok(rename_all = "lowercase")]
            pub enum Exempted { A, B }
            #[derive(bok::Builder)]
            pub struct FourDefaults {
                #[bok(default)] pub a: bool,
                #[bok(default)] pub b: bool,
                #[bok(default)] pub c: bool,
                #[bok(default)] pub d: bool,
            }
        "#},
    )
    .file(
        "src/mode.rs",
        indoc! {r#"
            #[derive(bok::EnumStr)]
            pub enum Mode { A, B, C }
            impl Mode {
                pub fn parse(raw: &str) -> Option<Self> { Self::parse_str(raw) }
                pub const fn as_str(self) -> &'static str {
                    match self { Self::A => "a", Self::B => "b", Self::C => "c" }
                }
                pub fn with_a(mut self, a: u32) -> Self { self.a = a; self }
                pub fn with_b(mut self, b: u32) -> Self { self.b = b; self }
                pub fn with_c(mut self, c: u32) -> Self { self.c = c; self }
            }
        "#},
    )
    .file(
        "src/cfg.rs",
        indoc! {r#"
            static CFG: LazyLock<Cfg> = LazyLock::new(|| {
                toml::from_str(include_str!("defaults.toml")).expect("valid")
            });
        "#},
    );

    let report = fixture.check();
    let bok_hits: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .filter(|id| {
            matches!(
                *id,
                "rust/no-duplicate-serde-bok"
                    | "rust/no-bok-passthrough-method"
                    | "rust/no-repeated-bok-default"
                    | "rust/no-manual-enum-str-match"
                    | "rust/no-manual-with-setter-ladder"
                    | "rust/no-static-toml-lazylock"
            )
        })
        .collect();
    assert_eq!(bok_hits, Vec::<&str>::new());
}

#[rstest]
fn rust_bok_rules_match_custom_prefix_and_parse_fn_overrides() {
    let fixture = Fixture::with_luau(
        "bok_custom_lists",
        indoc! {r#"
            repo { default_branch = "main" }
            use { "@std/rust" }
            configure "rust/no-manual-with-setter-ladder" { min_methods = 2, prefix = "set_" }
            configure "rust/no-static-toml-lazylock" { embed_parse_fns = { "custom_cfg::parse" } }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {"
            impl Builder {
                pub fn set_host(mut self, host: String) -> Self { self.host = host; self }
                pub fn set_port(mut self, port: u16) -> Self { self.port = port; self }
            }
        "},
    )
    .file(
        "src/assets.rs",
        indoc! {r#"
            static CFG: LazyLock<Cfg> = LazyLock::new(|| {
                custom_cfg::parse(include_str!("defaults.cfg")).expect("valid")
            });
        "#},
    );

    let report = fixture.check();
    let mut hits: Vec<&str> = report
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect();
    hits.sort_unstable();
    assert_eq!(
        hits,
        vec![
            "rust/no-manual-with-setter-ladder",
            "rust/no-static-toml-lazylock",
        ]
    );
}

#[rstest]
#[case::min_fields_zero(r#"configure "rust/no-repeated-bok-default" { min_fields = 0 }"#)]
#[case::min_variants_zero(r#"configure "rust/no-manual-enum-str-match" { min_variants = 0 }"#)]
#[case::min_methods_zero(r#"configure "rust/no-manual-with-setter-ladder" { min_methods = 0 }"#)]
#[case::empty_prefix(r#"configure "rust/no-manual-with-setter-ladder" { prefix = "  " }"#)]
fn rust_bok_rules_reject_invalid_options(#[context] ctx: Context, #[case] config_line: &str) {
    let fixture = Fixture::with_luau(
        "bok_invalid_opt",
        &formatdoc! {r#"
            repo {{ default_branch = "main" }}
            use {{ "@std/rust" }}
            {config_line}
        "#},
    );
    let err = fixture.expect_plan_err();
    case_settings(&ctx).bind(|| assert_snapshot!(err));
}

#[rstest]
fn semantic_bok_diagnostics_render_across_plain_ansi_markdown_json_and_warm_cache() {
    let suite = Suite::new("bok-semantic-render").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            use { "@std/rust" }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/lib.rs",
        indoc! {r#"
            #[derive(Debug, Clone, Copy, Serialize, Deserialize, EnumStr)]
            #[bok(rename_all = "lowercase")]
            pub enum Mode {
                Fast,
                Slow,
            }
        "#},
    )
    .expect("src/lib.rs");
    repo.file(
        "src/assets.rs",
        indoc! {r#"
            static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
                toml::from_str(include_str!("defaults.toml")).expect("valid")
            });
        "#},
    )
    .expect("src/assets.rs");

    let dir_str = repo.path().display().to_string();
    let cache_str = repo.cache_file().display().to_string();

    let (code_plain, out_plain, err_plain) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--cache-file",
        &cache_str,
        "--color",
        "never",
    ]);
    assert_eq!(code_plain, ExitCode::FAILURE, "stderr={err_plain}");
    assert!(!out_plain.contains('\x1b'), "plain output must omit ANSI");
    assert_snapshot!("bok_semantic_terminal_plain", out_plain);

    let (code_ansi, out_ansi, err_ansi) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--cache-file",
        &cache_str,
        "--color",
        "always",
    ]);
    assert_eq!(code_ansi, ExitCode::FAILURE, "stderr={err_ansi}");
    assert!(
        out_ansi.contains('\x1b'),
        "warm-cache --color always output must keep semantic ANSI styling"
    );
    let visible_ansi = out_ansi.replace('\x1b', "<ESC>");
    assert_snapshot!("bok_semantic_terminal_ansi", visible_ansi);

    let (code_md, out_md, err_md) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--cache-file",
        &cache_str,
        "--format",
        "markdown",
    ]);
    assert_eq!(code_md, ExitCode::FAILURE, "stderr={err_md}");
    assert!(!out_md.contains('\x1b'), "markdown must never contain ANSI");
    assert_snapshot!("bok_semantic_markdown_warm_cache", out_md);

    let (code_json, out_json, err_json) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--cache-file",
        &cache_str,
        "--format",
        "json",
    ]);
    assert_eq!(code_json, ExitCode::FAILURE, "stderr={err_json}");
    let parsed: Value = serde_json::from_str(&out_json).expect("valid check JSON");
    let diags = parsed["diagnostics"].as_array().expect("diagnostics array");
    assert_eq!(diags.len(), 2);
    assert!(
        diags
            .iter()
            .all(|d| d["rich_message"].is_array() && d["rich_note"].is_array()),
        "JSON diagnostics must preserve structured semantic spans: {out_json}"
    );
}
