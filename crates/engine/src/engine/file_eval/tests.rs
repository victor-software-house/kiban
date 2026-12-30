//! Tests for shebang and active language checks.

use std::{cell::Cell, path::Path};

use indoc::indoc;
use kiban_core::{
    cache::EvalCache,
    plan::{DisableConfig, OrganizeImportsConfig, Plan, RuleSpec, Severity},
};
use kiban_syntax::{
    dynamic::DynamicGrammarRegistry,
    generated::GeneratedFilterConfig,
    lang::{Language, LanguageId},
};
use rstest::rstest;

use super::{FileEvalContext, ShebangPeek, TaskScanMode, detect_active_language_with_peek};
use crate::{
    engine::options::{DuplicateMode, StructureMode},
    rules::CompiledRules,
};

fn plan_with_custom_rule(lang: Option<&str>) -> Plan {
    let mut plan = Plan::default();
    if let Some(lang) = lang {
        plan.rules.push(RuleSpec {
            id: format!("custom/{lang}-check"),
            lang: Some(lang.to_owned()),
            files: Vec::new(),
            on: Some("identifier".to_owned()),
            pattern: None,
            severity: Severity::Error,
            message: Some("test rule".to_owned()),
            allow: Vec::new(),
            has_callback: false,
            defined_in: ".kiban/init.luau".to_owned(),
        });
    }
    plan
}

#[rstest]
#[case::python_shebang_with_python_rule(
    "bin/tool",
    indoc! {"
        #!/usr/bin/env python3
        print('ok')
    "},
    Some("python"),
    TaskScanMode::Disabled,
    true,
    Some(Language::Python),
)]
#[case::bash_shebang_filtered_when_only_python_rule_active(
    "bin/tool",
    indoc! {"
        #!/usr/bin/env bash
        echo ok
    "},
    Some("python"),
    TaskScanMode::Disabled,
    true,
    None,
)]
#[case::python_shebang_filtered_when_only_bash_rule_active(
    "bin/tool",
    indoc! {"
        #!/usr/bin/env python3
        print('ok')
    "},
    Some("bash"),
    TaskScanMode::Disabled,
    true,
    None,
)]
#[case::bash_shebang_with_bash_rule(
    "bin/tool",
    indoc! {"
        #!/usr/bin/env bash
        echo ok
    "},
    Some("bash"),
    TaskScanMode::Disabled,
    true,
    Some(Language::Bash),
)]
#[case::python_shebang_skips_peek_when_only_rust_rule_active(
    "bin/tool",
    indoc! {"
        #!/usr/bin/env python3
        print('ok')
    "},
    Some("rust"),
    TaskScanMode::Disabled,
    false,
    None,
)]
#[case::extension_file_skips_shebang_peek(
    "notes.txt",
    indoc! {"
        #!/usr/bin/env python3
        print('ok')
    "},
    Some("python"),
    TaskScanMode::Disabled,
    false,
    None,
)]
#[case::task_scan_enables_python_shebang_without_rules(
    "bin/tool",
    indoc! {"
        #!/usr/bin/env python3
        print('ok')
    "},
    None,
    TaskScanMode::Enabled,
    true,
    Some(Language::Python),
)]
fn shebang_detection_gates_each_supported_language(
    #[case] file_name: &str,
    #[case] content: &str,
    #[case] rule_lang: Option<&str>,
    #[case] task_scan_mode: TaskScanMode,
    #[case] expect_peek: bool,
    #[case] expected: Option<Language>,
) {
    let plan = plan_with_custom_rule(rule_lang);
    let rules = CompiledRules::from_plan(&plan).expect("compile rules");
    let dynamic_grammars = DynamicGrammarRegistry::empty();
    let organize_cfg = OrganizeImportsConfig::default();
    let cache = EvalCache::new("test");
    let generated_cfg = GeneratedFilterConfig::default();
    let disable_cfg = DisableConfig::default();
    let ctx = FileEvalContext {
        rules: &rules,
        dynamic_grammars: &dynamic_grammars,
        selectors: &[],
        structure_mode: StructureMode::Disabled,
        duplicate_mode: DuplicateMode::Disabled,
        duplicate_runner: None,
        organize_cfg: &organize_cfg,
        organize_severity: Severity::Warn,
        task_scan_mode,
        cache: &cache,
        generated_cfg: &generated_cfg,
        disable_cfg: &disable_cfg,
        timings: false,
    };

    let peeked = Cell::new(false);
    let detected = detect_active_language_with_peek(Path::new(file_name), file_name, &ctx, || {
        peeked.set(true);
        Ok(ShebangPeek::from_bytes(content.as_bytes()))
    })
    .expect("detect active language");

    assert_eq!(
        peeked.get(),
        expect_peek,
        "unexpected shebang peek for {file_name}"
    );
    assert_eq!(detected, expected.map(LanguageId::Builtin));
}
