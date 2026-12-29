use indoc::indoc;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::{
    RULE_AXIS_COVERAGE, RULE_ERROR_CLEANUP, RULE_IMPL_SYMMETRY, check_axis_coverage,
    check_error_cleanup, check_impl_symmetry,
};
use crate::drift::{
    DriftConfig,
    footprints::{cluster_resource_footprints, extract_resource_footprints_from_sources},
};

#[test]
fn transitive_guard_propagation_eliminates_false_axis_drift_up_to_two_hops() {
    let src = indoc! {r#"
        fn prepare_context(user: &str) {
            authorize(user);
        }
        fn gate_request(user: &str) {
            prepare_context(user);
        }
        fn create_order(db: &Db, user: &str) {
            gate_request(user);
            db.insert("orders");
        }
        fn update_order(db: &Db, user: &str) {
            authorize(user);
            db.update("orders");
        }
        fn cancel_order(db: &Db, user: &str) {
            authorize(user);
            db.delete("orders");
        }
    "#};

    let cfg_transitive = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(
        &[("src/orders.rs", Language::Rust, src)],
        &cfg_transitive,
    );
    let clusters = cluster_resource_footprints(&fps, &cfg_transitive);
    let diags = check_axis_coverage(&clusters, &fps, &cfg_transitive);
    assert!(
        diags.is_empty(),
        "2-hop guard propagation via gate_request -> prepare_context must suppress false axis-coverage alert: {diags:?}"
    );

    let cfg_zero_hops = DriftConfig {
        transitive_guard_hops: 0,
        ..DriftConfig::default()
    };
    let fps_direct = extract_resource_footprints_from_sources(
        &[("src/orders.rs", Language::Rust, src)],
        &cfg_zero_hops,
    );
    let clusters_direct = cluster_resource_footprints(&fps_direct, &cfg_zero_hops);
    let diags_direct = check_axis_coverage(&clusters_direct, &fps_direct, &cfg_zero_hops);
    assert_eq!(
        diags_direct.len(),
        1,
        "disabling transitive_guard_hops=0 must flag create_order"
    );
    assert_eq!(diags_direct[0].rule_id, RULE_AXIS_COVERAGE);
}

#[test]
fn ambiguous_callee_does_not_falsely_propagate_guard_tags() {
    let helper_a = indoc! {"
        pub fn validate_input(v: &str) {
            authorize(v);
        }
    "};
    let helper_b = indoc! {"
        pub fn validate_input(v: &str) {
            format_only(v);
        }
    "};
    let handlers = indoc! {r#"
        fn create_item(db: &Db, v: &str) {
            authorize(v);
            db.insert("items");
        }
        fn update_item(db: &Db, v: &str) {
            authorize(v);
            db.update("items");
        }
        fn import_item(db: &Db, v: &str) {
            validate_input(v);
            db.insert("items");
        }
    "#};
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(
        &[
            ("src/a.rs", Language::Rust, helper_a),
            ("src/b.rs", Language::Rust, helper_b),
            ("src/items.rs", Language::Rust, handlers),
        ],
        &cfg,
    );
    let clusters = cluster_resource_footprints(&fps, &cfg);
    let diags = check_axis_coverage(&clusters, &fps, &cfg);
    assert_eq!(
        diags.len(),
        1,
        "ambiguous cross-file callee where one definition lacks auth must not propagate auth"
    );
}

#[rstest]
#[case::rust_trait_impls(
    "src/handlers.rs",
    Language::Rust,
    indoc! {"
        impl RequestHandler for Billing {
            fn handle(&self, req: &Req) {
                authorize(req);
                process_billing(req);
            }
        }
        impl RequestHandler for Auth {
            fn handle(&self, req: &Req) {
                authorize(req);
                process_auth(req);
            }
        }
        impl RequestHandler for Reports {
            fn handle(&self, req: &Req) {
                process_reports(req);
            }
        }
    "},
    "`RequestHandler::handle` omits `auth` guard used by 2/3 sibling impls"
)]
#[case::typescript_interface_impls(
    "src/handlers.ts",
    Language::TypeScript,
    indoc! {"
        class BillingHandler implements RouteHandler {
          handle(req: Req) {
            authorize(req);
            runBilling(req);
          }
        }
        class AuthHandler implements RouteHandler {
          handle(req: Req) {
            authorize(req);
            runAuth(req);
          }
        }
        class ReportHandler implements RouteHandler {
          handle(req: Req) {
            runReports(req);
          }
        }
    "},
    "`RouteHandler::handle` omits `auth` guard used by 2/3 sibling impls"
)]
fn impl_symmetry_flags_missing_guard_and_honors_disable(
    #[case] path: &str,
    #[case] lang: Language,
    #[case] src: &str,
    #[case] expected_msg: &str,
) {
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(&[(path, lang, src)], &cfg);
    let diags = check_impl_symmetry(&fps, &cfg);
    assert_eq!(diags.len(), 1, "expected 1 impl-symmetry diag: {diags:?}");
    assert_eq!(diags[0].rule_id, RULE_IMPL_SYMMETRY);
    assert_eq!(diags[0].message, expected_msg);

    let disabled = DriftConfig {
        impl_symmetry_min_peers: 0,
        ..DriftConfig::default()
    };
    assert_eq!(check_impl_symmetry(&fps, &disabled), Vec::new());
}

#[rstest]
#[case::rust_error_rollback(
    "src/tx.rs",
    Language::Rust,
    indoc! {r#"
        fn create_order(db: &Db) -> Result<(), Err> {
            db.insert("orders").inspect_err(|_| db.rollback())?;
            Ok(())
        }
        fn update_order(db: &Db) -> Result<(), Err> {
            db.update("orders").map_err(|e| { db.rollback(); e })?;
            Ok(())
        }
        fn cancel_order(db: &Db) -> Result<(), Err> {
            db.delete("orders")?;
            Ok(())
        }
    "#},
    "`cancel_order` handles `table:orders` errors without `cleanup:rollback` used by 2/3 peers"
)]
#[case::go_error_rollback(
    "pkg/tx.go",
    Language::Go,
    indoc! {r#"
        package p
        func createOrder(db *Db) error {
            err := db.Insert("orders")
            if err != nil { db.Rollback(); return err }
            return nil
        }
        func updateOrder(db *Db) error {
            err := db.Update("orders")
            if err != nil { db.Rollback(); return err }
            return nil
        }
        func cancelOrder(db *Db) error {
            err := db.Delete("orders")
            if err != nil { return err }
            return nil
        }
    "#},
    "`cancelOrder` handles `table:orders` errors without `cleanup:rollback` used by 2/3 peers"
)]
#[case::ts_catch_rollback(
    "src/tx.ts",
    Language::TypeScript,
    indoc! {r#"
        function createOrder(db: Db) {
          try { db.insert("orders"); } catch (e) { db.rollback(); throw e; }
        }
        function updateOrder(db: Db) {
          try { db.update("orders"); } catch (e) { db.rollback(); throw e; }
        }
        function cancelOrder(db: Db) {
          try { db.delete("orders"); } catch (e) { throw e; }
        }
    "#},
    "`cancelOrder` handles `table:orders` errors without `cleanup:rollback` used by 2/3 peers"
)]
fn error_cleanup_flags_missing_rollback_and_honors_disable(
    #[case] path: &str,
    #[case] lang: Language,
    #[case] src: &str,
    #[case] expected_msg: &str,
) {
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(&[(path, lang, src)], &cfg);
    let clusters = cluster_resource_footprints(&fps, &cfg);
    let diags = check_error_cleanup(&clusters, &fps, &cfg);
    assert_eq!(diags.len(), 1, "expected 1 error-cleanup diag: {diags:?}");
    assert_eq!(diags[0].rule_id, RULE_ERROR_CLEANUP);
    assert_eq!(diags[0].message, expected_msg);

    let disabled = DriftConfig {
        error_cleanup_min_peers: 0,
        ..DriftConfig::default()
    };
    assert_eq!(check_error_cleanup(&clusters, &fps, &disabled), Vec::new());
}
