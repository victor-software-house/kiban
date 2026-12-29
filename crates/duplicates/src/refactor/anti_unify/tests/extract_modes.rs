use indoc::indoc;
use kiban_syntax::{Parser, lang::Language};
use rstest::rstest;

use crate::refactor::{CloneSite, PlacementCandidate, RefactorConfig, plan_extract_refactor};

fn assert_parses_cleanly(lang: Language, source: &str) {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    let tree = parser.parse(source, None).expect("parse updated file");
    assert!(
        !tree.root_node().has_error(),
        "updated {lang:?} source must parse cleanly without syntax errors: {source}"
    );
}

const RUST_BILLING_FIXTURE: &str = indoc! {"
    pub fn price_order(items: &[(i64, i64)], rate: i64, discount: i64) -> i64 {
        let mut subtotal = 0;
        for &(price, qty) in items {
            if qty <= 0 {
                continue;
            }
            subtotal += price * qty;
        }
        let discounted = (subtotal - discount).max(0);
        discounted + (discounted * rate) / 10_000
    }
"};

const RUST_INVOICING_FIXTURE: &str = indoc! {"
    pub fn price_invoice(rows: &[(i64, i64)], tax_bps: i64, coupon: i64) -> i64 {
        let mut sum = 0;
        for &(unit, count) in rows {
            if count <= 0 {
                continue;
            }
            sum += unit * count;
        }
        let net = (sum - coupon).max(0);
        net + (net * tax_bps) / 10_000
    }
"};

#[test]
fn whole_function_rust_clones_extract_with_renamed_params_and_loop_continue() {
    let src_billing = RUST_BILLING_FIXTURE;
    let src_invoicing = RUST_INVOICING_FIXTURE;

    let sites = vec![
        CloneSite {
            path: "src/billing.rs".to_owned(),
            lang: Language::Rust,
            source: src_billing.to_owned(),
            byte_start: 0,
            byte_end: src_billing.trim_end().len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/invoicing.rs".to_owned(),
            lang: Language::Rust,
            source: src_invoicing.to_owned(),
            byte_start: 0,
            byte_end: src_invoicing.trim_end().len(),
            post_region_source: String::new(),
        },
    ];
    let placements = vec![
        PlacementCandidate {
            path: "src/billing.rs".to_owned(),
            fan_in: 4,
            introduces_cycle: false,
        },
        PlacementCandidate {
            path: "src/invoicing.rs".to_owned(),
            fan_in: 1,
            introduces_cycle: false,
        },
    ];

    let outcome = plan_extract_refactor(
        "extracted_shared_helper",
        &sites,
        &placements,
        &RefactorConfig::default(),
    )
    .expect("plan whole-function refactor");
    assert!(
        outcome.applicable,
        "whole-function clone must be extractable: {}",
        outcome.message
    );
    assert_eq!(
        outcome.divergence_params, 0,
        "positional params unify cleanly"
    );
    assert_eq!(outcome.total_params, 3, "three positional params forwarded");
    assert_eq!(
        outcome.target_module.as_deref(),
        Some("src/billing.rs"),
        "billing module selected as target"
    );
    let exit_plan = outcome.exit_plan.expect("exit plan present");
    assert!(
        exit_plan.jump_targets.is_empty(),
        "loop-local continue must not leak as jump target: {exit_plan:?}"
    );

    let plan = outcome.edit_plan.expect("edit plan present");
    let billing_plan = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == "src/billing.rs")
        .expect("billing edit plan");
    let invoicing_plan = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == "src/invoicing.rs")
        .expect("invoicing edit plan");

    let billing_updated = billing_plan
        .apply_to_str(src_billing)
        .expect("apply billing");
    let invoicing_updated = invoicing_plan
        .apply_to_str(src_invoicing)
        .expect("apply invoicing");
    assert_parses_cleanly(Language::Rust, &billing_updated);
    assert_parses_cleanly(Language::Rust, &invoicing_updated);

    let expected_invoicing = indoc! {"
        use crate::billing::extracted_shared_helper;
        pub fn price_invoice(rows: &[(i64, i64)], tax_bps: i64, coupon: i64) -> i64 {
            extracted_shared_helper(rows, tax_bps, coupon)
        }
    "};
    assert_eq!(
        invoicing_updated, expected_invoicing,
        "invoicing file must import and delegate cleanly"
    );
    let expected_billing_prefix = indoc! {"
        pub fn price_order(items: &[(i64, i64)], rate: i64, discount: i64) -> i64 {
            extracted_shared_helper(items, rate, discount)
        }

        pub fn extracted_shared_helper(items: &[(i64, i64)], rate: i64, discount: i64) -> i64 {
    "};
    assert!(
        billing_updated.starts_with(expected_billing_prefix),
        "billing file must delegate and declare typed helper: {billing_updated}"
    );
}

#[test]
fn whole_function_typescript_clones_forward_return_value() {
    let src_a = indoc! {"
        export function priceOrder(items: number[], rate: number): number {
          let subtotal = 0;
          for (const price of items) {
            if (price <= 0) { continue; }
            subtotal += price;
          }
          return subtotal * rate;
        }
    "};
    let src_b = indoc! {"
        export function priceInvoice(rows: number[], tax: number): number {
          let sum = 0;
          for (const amount of rows) {
            if (amount <= 0) { continue; }
            sum += amount;
          }
          return sum * tax;
        }
    "};
    let sites = vec![
        CloneSite {
            path: "src/billing.ts".to_owned(),
            lang: Language::TypeScript,
            source: src_a.to_owned(),
            byte_start: 0,
            byte_end: src_a.trim_end().len(),
            post_region_source: String::new(),
        },
        CloneSite {
            path: "src/invoicing.ts".to_owned(),
            lang: Language::TypeScript,
            source: src_b.to_owned(),
            byte_start: 0,
            byte_end: src_b.trim_end().len(),
            post_region_source: String::new(),
        },
    ];
    let outcome = plan_extract_refactor("computePrice", &sites, &[], &RefactorConfig::default())
        .expect("plan ts whole-fn refactor");
    assert!(outcome.applicable, "{}", outcome.message);
    let plan = outcome.edit_plan.expect("edit plan");
    let invoicing_plan = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == "src/invoicing.ts")
        .expect("invoicing ts plan");
    let billing_plan = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == "src/billing.ts")
        .expect("billing ts plan");
    let invoicing_updated = invoicing_plan.apply_to_str(src_b).expect("apply ts b");
    let billing_updated = billing_plan.apply_to_str(src_a).expect("apply ts a");
    assert_parses_cleanly(Language::TypeScript, &invoicing_updated);
    assert_parses_cleanly(Language::TypeScript, &billing_updated);
    let expected_invoicing = indoc! {r#"
        import { computePrice } from "./billing";
        export function priceInvoice(rows: number[], tax: number): number {
          return computePrice(rows, tax);
        }
    "#};
    assert_eq!(invoicing_updated, expected_invoicing);
}

#[rstest]
#[case::rust_immutable_binding(
    indoc! {"
        pub fn summarize_a(items: &[i64]) -> i64 {
            let mut subtotal: i64 = 0;
            for &val in items {
                if val > 0 {
                    subtotal += val;
                }
            }
            subtotal + 10
        }
    "},
    indoc! {"
        pub fn summarize_b(items: &[i64]) -> i64 {
            let mut sum: i64 = 0;
            for &row in items {
                if row > 0 {
                    sum += row;
                }
            }
            sum + 20
        }
    "},
    "let subtotal = sum_positive(items);",
    "let sum = sum_positive(items);"
)]
#[case::rust_mutable_post_binding(
    indoc! {"
        pub fn summarize_a(items: &[i64]) -> i64 {
            let mut subtotal: i64 = 0;
            for &val in items {
                if val > 0 {
                    subtotal += val;
                }
            }
            subtotal += 10;
            subtotal
        }
    "},
    indoc! {"
        pub fn summarize_b(items: &[i64]) -> i64 {
            let mut sum: i64 = 0;
            for &row in items {
                if row > 0 {
                    sum += row;
                }
            }
            sum += 20;
            sum
        }
    "},
    "let mut subtotal = sum_positive(items);",
    "let mut sum = sum_positive(items);"
)]
fn single_typed_output_inner_local_extracts_cleanly(
    #[case] src_a: &str,
    #[case] src_b: &str,
    #[case] expected_call_a: &str,
    #[case] expected_call_b: &str,
) {
    let start_a = src_a.find("let mut subtotal").expect("start a");
    let end_a = src_a.rfind("    subtotal +").expect("end a");
    let post_a = &src_a[end_a..];

    let start_b = src_b.find("let mut sum").expect("start b");
    let end_b = src_b.rfind("    sum +").expect("end b");
    let post_b = &src_b[end_b..];

    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: post_a.to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: post_b.to_owned(),
        },
    ];
    let outcome = plan_extract_refactor("sum_positive", &sites, &[], &RefactorConfig::default())
        .expect("plan single-output refactor");
    assert!(
        outcome.applicable,
        "single typed output local must extract: {}",
        outcome.message
    );
    let plan = outcome.edit_plan.expect("edit plan");
    let a_plan = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == "src/a.rs")
        .expect("a edit plan");
    let b_plan = plan
        .files
        .iter()
        .find(|f| f.file_path.to_string_lossy() == "src/b.rs")
        .expect("b edit plan");
    let a_updated = a_plan.apply_to_str(src_a).expect("apply a");
    let b_updated = b_plan.apply_to_str(src_b).expect("apply b");
    assert_parses_cleanly(Language::Rust, &a_updated);
    assert_parses_cleanly(Language::Rust, &b_updated);
    assert_eq!(
        a_updated
            .lines()
            .find(|line| line.trim() == expected_call_a)
            .map(str::trim),
        Some(expected_call_a),
        "site a must bind output local: {a_updated}"
    );
    assert_eq!(
        b_updated
            .lines()
            .find(|line| line.trim() == expected_call_b)
            .map(str::trim),
        Some(expected_call_b),
        "site b must bind output local: {b_updated}"
    );
}
