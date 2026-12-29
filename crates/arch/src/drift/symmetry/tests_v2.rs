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
#[case::python_base_class_impls(
    "pkg/handlers.py",
    Language::Python,
    indoc! {"
        class BillingHandler(RouteHandler):
            def handle(self, req):
                authorize(req)
                run_billing(req)

        class AuthHandler(RouteHandler):
            def handle(self, req):
                authorize(req)
                run_auth(req)

        class ReportHandler(RouteHandler):
            def handle(self, req):
                run_reports(req)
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
#[case::python_except_rollback(
    "pkg/tx.py",
    Language::Python,
    indoc! {r#"
        def create_order(db):
            try:
                db.insert("orders")
            except Exception:
                db.rollback()
                raise

        def update_order(db):
            try:
                db.update("orders")
            except Exception:
                db.rollback()
                raise

        def cancel_order(db):
            try:
                db.delete("orders")
            except Exception:
                raise
    "#},
    "`cancel_order` handles `table:orders` errors without `cleanup:rollback` used by 2/3 peers"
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

#[test]
fn impl_symmetry_tracks_all_interfaces_abstract_classes_and_skips_private_or_nested() {
    let ts_src = indoc! {r#"
        abstract class A implements Disposable, RouteHandler {
          constructor() { logger.info("a"); }
          private helper() { logger.info("priv"); }
          handle() { authorize(); }
        }
        class B implements RouteHandler {
          constructor() { logger.info("b"); }
          private helper() { logger.info("priv"); }
          handle() { authorize(); }
        }
        class C implements RouteHandler {
          constructor() {}
          private helper() {}
          handle() {
            function nested() { logger.info("inner"); }
            return nested;
          }
        }
    "#};
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(
        &[("src/routes.ts", Language::TypeScript, ts_src)],
        &cfg,
    );
    let diags = check_impl_symmetry(&fps, &cfg);
    let msgs: Vec<&str> = diags.iter().map(|d| d.message.as_str()).collect();
    assert_eq!(
        msgs,
        vec!["`RouteHandler::handle` omits `auth` guard used by 2/3 sibling impls"]
    );
}

#[test]
fn error_cleanup_honors_finally_defer_option_unwrap_and_exact_log_names() {
    let ts_finally = indoc! {r#"
        function a(db: Db) { try { db.insert("orders"); } catch (e) { db.release(); throw e; } }
        function b(db: Db) { try { db.update("orders"); } catch (e) { db.release(); throw e; } }
        function c(db: Db) { try { db.delete("orders"); } catch (e) { redirectToLogin(); throw e; } finally { db.release(); } }
    "#};
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(
        &[("src/fin.ts", Language::TypeScript, ts_finally)],
        &cfg,
    );
    let clusters = cluster_resource_footprints(&fps, &cfg);
    assert_eq!(check_error_cleanup(&clusters, &fps, &cfg), Vec::new());

    let rust_opt = indoc! {r#"
        fn a(db: &Db) -> Result<(), Err> { db.insert("orders").map_err(|e| { db.rollback(); e }) }
        fn b(db: &Db) -> Result<(), Err> { db.update("orders").map_err(|e| { db.rollback(); e }) }
        fn c(db: &Db, opt: Option<Vec<i32>>) -> Vec<i32> {
            db.select("orders");
            opt.unwrap_or_else(Vec::new)
        }
    "#};
    let opt_fps =
        extract_resource_footprints_from_sources(&[("src/opt.rs", Language::Rust, rust_opt)], &cfg);
    let opt_clusters = cluster_resource_footprints(&opt_fps, &cfg);
    assert_eq!(
        check_error_cleanup(&opt_clusters, &opt_fps, &cfg),
        Vec::new()
    );
}

#[test]
fn call_free_ambiguous_callee_blocks_false_guard_propagation() {
    let a = indoc! {"
        pub fn check_in(v: &str) { authorize(v); }
    "};
    let b = indoc! {"
        pub fn check_in(v: &str) -> bool { !v.is_empty() }
    "};
    let handlers = indoc! {r#"
        fn create_row(db: &Db, v: &str) { check_in(v); db.insert("rows"); }
        fn update_row(db: &Db, v: &str) { authorize(v); db.update("rows"); }
        fn delete_row(db: &Db, v: &str) { authorize(v); db.delete("rows"); }
    "#};
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(
        &[
            ("src/a.rs", Language::Rust, a),
            ("src/b.rs", Language::Rust, b),
            ("src/h.rs", Language::Rust, handlers),
        ],
        &cfg,
    );
    let clusters = cluster_resource_footprints(&fps, &cfg);
    let diags = check_axis_coverage(&clusters, &fps, &cfg);
    assert_eq!(
        diags.len(),
        1,
        "call-free ambiguous check_in must prevent false auth propagation: {diags:?}"
    );
}

#[test]
fn python_classes_skip_metaclasses_keep_dunders_and_credit_camel_logs() {
    let py_a = indoc! {r#"
        class A(Handler, metaclass=ABCMeta):
            def __init__(self):
                pass
            def _internal(self):
                self.db.insert("orders")
            def __call__(self, req):
                authorize(req)
                try:
                    self.db.insert("orders")
                except RuntimeError:
                    logException("failed")
    "#};
    let py_b = indoc! {r#"
        class B(Handler, metaclass=ABCMeta):
            def __call__(self, req):
                authorize(req)
                try:
                    self.db.update("orders")
                except RuntimeError:
                    logException("failed")
        class C(Handler, metaclass=ABCMeta):
            def __call__(self, req):
                try:
                    self.db.delete("orders")
                except RuntimeError:
                    logException("failed")
    "#};
    let cfg = DriftConfig::default();
    let fps = extract_resource_footprints_from_sources(
        &[
            ("pkg/a.py", Language::Python, py_a),
            ("pkg/b.py", Language::Python, py_b),
        ],
        &cfg,
    );
    assert!(
        fps.iter()
            .all(|fp| !fp.impl_traits.iter().any(|t| t == "metaclass")),
        "metaclass keyword argument must never appear as base class: {fps:?}"
    );
    let sym_diags = check_impl_symmetry(&fps, &cfg);
    assert_eq!(
        sym_diags.len(),
        1,
        "dunder __call__ must be checked for Handler symmetry: {sym_diags:?}"
    );
    let clusters = cluster_resource_footprints(&fps, &cfg);
    let cleanup_diags = check_error_cleanup(&clusters, &fps, &cfg);
    assert_eq!(
        cleanup_diags,
        Vec::new(),
        "camelCase logException must credit cleanup:log across Python except clauses"
    );

    let ts_dup = indoc! {"
        class H1 implements Alpha, Beta {
            run(req: Req) { authorize(req); return 1; }
        }
        class H2 implements Alpha, Beta {
            run(req: Req) { authorize(req); return 2; }
        }
        class H3 implements Alpha, Beta {
            run(req: Req) { return 3; }
        }
    "};
    let ts_fps = extract_resource_footprints_from_sources(
        &[("src/dup.ts", Language::TypeScript, ts_dup)],
        &cfg,
    );
    let ts_sym = check_impl_symmetry(&ts_fps, &cfg);
    assert_eq!(
        ts_sym.len(),
        1,
        "shared missing axis across two implemented interfaces must deduplicate: {ts_sym:?}"
    );
}
