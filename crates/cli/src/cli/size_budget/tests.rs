use indoc::indoc;
use kiban_core::plan::SizeBudgetConfig;

use super::{BudgetStatus, evaluate_budget, parse_size_sections, validate_config};

#[test]
fn evaluates_pass_warn_and_fail_thresholds() {
    let cfg = SizeBudgetConfig {
        compressed_max_bytes: 1_000,
        unpacked_max_bytes: 2_000,
        compression_level: 9,
        warn_ratio: 0.90,
    };
    let pass = evaluate_budget("bin", &cfg, 800, 1_500, Vec::new());
    assert!(pass.passed, "under warn threshold must pass");
    assert_eq!(pass.compressed.status, BudgetStatus::Pass);
    assert_eq!(pass.compressed.delta_bytes, -200);
    assert!(pass.warnings.is_empty(), "pass must emit no warnings");

    let warn = evaluate_budget("bin", &cfg, 950, 1_900, Vec::new());
    assert!(warn.passed, "warn ratio breach must still pass");
    assert_eq!(warn.compressed.status, BudgetStatus::Warn);
    assert_eq!(warn.unpacked.status, BudgetStatus::Warn);
    assert_eq!(warn.warnings.len(), 2, "both metrics should warn");

    let fail = evaluate_budget("bin", &cfg, 1_050, 1_500, Vec::new());
    assert!(!fail.passed, "over cap must fail");
    assert_eq!(fail.compressed.status, BudgetStatus::Fail);
    assert_eq!(fail.compressed.delta_bytes, 50);
}

#[test]
fn parses_elf_size_output_sorted_descending() {
    let raw = indoc! {"
        bin  :
        section      size   addr
        .rodata   9953424   461824
        .text     4555513  11200704
        .data        7488  16059744
        Total    16069205
    "};
    let sections = parse_size_sections(raw);
    assert_eq!(sections.len(), 3, "only dot-prefixed sections are parsed");
    assert_eq!(
        sections.first().map(|s| s.name.as_str()),
        Some(".rodata"),
        "largest section comes first"
    );
}

#[test]
fn rejects_invalid_compression_level_and_warn_ratio() {
    let bad_level = SizeBudgetConfig {
        compression_level: 0,
        ..SizeBudgetConfig::default()
    };
    assert!(
        validate_config(&bad_level).is_err(),
        "level 0 must be rejected"
    );

    let bad_ratio = SizeBudgetConfig {
        warn_ratio: 1.5,
        ..SizeBudgetConfig::default()
    };
    assert!(
        validate_config(&bad_ratio).is_err(),
        "warn_ratio > 1.0 must be rejected"
    );
}
