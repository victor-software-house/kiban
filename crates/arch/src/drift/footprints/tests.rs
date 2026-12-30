use std::collections::BTreeSet;

use indoc::indoc;
use kiban_syntax::{
    Parser,
    lang::{Language, LanguageId},
};
use rstest::rstest;

use super::{FunctionFootprint, collect_source_footprints};
use crate::drift::DriftConfig;

fn footprints_for(lang: Language, path: &str, src: &str) -> Vec<FunctionFootprint> {
    let mut parser = Parser::new();
    let mut out = Vec::new();
    collect_source_footprints(
        &mut parser,
        path,
        &LanguageId::Builtin(lang),
        src,
        &DriftConfig::default(),
        &mut out,
    );
    out
}

#[rstest]
#[case::hasher_byte_newline(
    Language::Rust,
    "src/hash.rs",
    indoc! {r#"
        fn hash_line(hasher: &mut Hasher) {
            hasher.update(b"\n");
        }
    "#}
)]
#[case::self_hasher_byte_literal(
    Language::Rust,
    "src/hash.rs",
    indoc! {r#"
        fn hash_name(&mut self) {
            self.hasher.update(b"orders");
        }
    "#}
)]
#[case::sha256_raw_byte_literal(
    Language::Rust,
    "src/hash.rs",
    indoc! {r##"
        fn digest(sha256: &mut Sha256) {
            sha256.update(br#"orders"#);
        }
    "##}
)]
#[case::map_insert_short_key(
    Language::Rust,
    "src/cache.rs",
    indoc! {r#"
        fn put(map: &mut Map, v: i32) {
            map.insert("k", v);
        }
    "#}
)]
#[case::map_insert_table_like_key(
    Language::Rust,
    "src/cache.rs",
    indoc! {r#"
        fn put(map: &mut Map, v: i32) {
            map.insert("orders", v);
        }
    "#}
)]
#[case::ts_usermap_delete(
    Language::TypeScript,
    "src/store.ts",
    indoc! {"
        function dropKey(userMap: Map<string, number>) {
          userMap.delete('orders');
        }
    "}
)]
#[case::unknown_receiver_byte_newline(
    Language::Rust,
    "src/raw.rs",
    indoc! {r#"
        fn feed(sink: &mut Sink) {
            sink.update(b"\n");
        }
    "#}
)]
#[case::unknown_receiver_escaped_newline(
    Language::Rust,
    "src/raw.rs",
    indoc! {r#"
        fn feed(sink: &mut Sink) {
            sink.update("\n");
        }
    "#}
)]
#[case::unknown_receiver_single_char_key(
    Language::Rust,
    "src/raw.rs",
    indoc! {r#"
        fn put(sink: &mut Sink, v: i32) {
            sink.insert("k", v);
        }
    "#}
)]
#[case::db_map_stays_non_db_collection(
    Language::Rust,
    "src/cache.rs",
    indoc! {r#"
        fn cache_order(db_map: &mut Map, v: i32) {
            db_map.insert("orders", v);
        }
    "#}
)]
#[case::sql_buf_stays_non_db_buffer(
    Language::Rust,
    "src/query.rs",
    indoc! {r#"
        fn append_sql(sql_buf: &mut Buffer) {
            sql_buf.update("orders");
        }
    "#}
)]
#[case::collection_field_insert_stays_non_db(
    Language::Rust,
    "src/exits.rs",
    indoc! {r#"
        fn record_return(scan: &mut ExitScan) {
            scan.jumps.insert("return".to_owned());
        }
    "#}
)]
#[case::logger_info_from_phrase_emits_no_table(
    Language::Rust,
    "src/log.rs",
    indoc! {r#"
        fn boot(logger: &Logger) {
            logger.info("loaded config from disk");
        }
    "#}
)]
#[case::logger_info_update_phrase_emits_no_table(
    Language::Rust,
    "src/log.rs",
    indoc! {r#"
        fn notify(logger: &Logger) {
            logger.info("update available");
        }
    "#}
)]
#[case::session_state_insert_stays_non_db(
    Language::Rust,
    "src/session.rs",
    indoc! {r#"
        fn remember(session_state: &mut State, id: &str) {
            session_state.insert("user_id", id);
        }
    "#}
)]
#[case::execute_english_from_phrase_emits_no_table(
    Language::Rust,
    "src/cli.rs",
    indoc! {r#"
        fn run(runner: &Runner) {
            runner.execute("loaded config from disk");
        }
    "#}
)]
#[case::session_prompt_select_prose_emits_no_table(
    Language::Rust,
    "src/prompt.rs",
    indoc! {r#"
        fn ask(session: &Session) {
            session.prompt("select a branch from the list");
        }
    "#}
)]
#[case::db_update_only_unclosed_paren_emits_no_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn broken(db: &Db) {
            db.query("UPDATE ONLY (orders SET status = ?");
        }
    "#}
)]
fn non_db_receivers_and_byte_strings_emit_no_table_resources(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
) {
    let fps = footprints_for(lang, path, src);
    let table_tags: Vec<&str> = fps
        .iter()
        .flat_map(|fp| fp.resources.iter().map(String::as_str))
        .filter(|tag| tag.starts_with("table:"))
        .collect();
    let written: Vec<&str> = fps
        .iter()
        .flat_map(|fp| fp.written_tables.iter().map(String::as_str))
        .collect();
    assert!(
        table_tags.is_empty(),
        "unexpected table tags: {table_tags:?}"
    );
    assert!(written.is_empty(), "unexpected written tables: {written:?}");
}

#[rstest]
#[case::rust_db_update(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn save_order(db: &Db, row: &Row) {
            db.update("orders", row);
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_query_sql_update(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE orders SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_insert_schema_qualified(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn create_order(db: &Db, row: &Row) {
            db.insert("public.orders", row);
        }
    "#},
    &["table:public.orders"],
    &["table:public.orders"]
)]
#[case::rust_db_select_is_read_only(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_orders(db: &Db) {
            db.query("SELECT * FROM orders");
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::ts_db_update(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function saveOrder(db: Db, row: Row) {
          db.update('orders', row);
        }
    "},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_writer_overrides_non_db_token(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn write_order(db_writer: &DbWriter, row: &Row) {
            db_writer.insert("orders", row);
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::ts_state_db_overrides_non_db_token(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function updateOrder(stateDb: Db, row: Row) {
          stateDb.update('orders', row);
        }
    "},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_conn_insert_is_db_table_write(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn write_order(conn: &Conn, row: &Row) {
            conn.insert("orders", row);
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::go_db_exec_insert_records_write(
    Language::Go,
    "pkg/orders.go",
    indoc! {r#"
        package orders
        func createOrder(db *DB, row Row) {
            db.Exec("INSERT INTO orders VALUES ($1)", row)
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_conn_prepare_multiline_select_records_read(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_order(conn: &Conn) {
            conn.prepare("SELECT
                id
            FROM
                orders");
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::rust_db_aliased_update_records_write(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE orders AS o SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_short_aliased_update_records_write(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE orders o SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::go_db_query_escaped_newline_select(
    Language::Go,
    "pkg/orders.go",
    indoc! {r#"
        package orders
        func loadOrder(db *DB) {
            db.Query("SELECT\nid\nFROM\norders")
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::rust_db_update_only_modifier(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE ONLY orders SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_update_stacked_modifiers(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE LOW_PRIORITY IGNORE orders SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_update_only_parenthesized_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE ONLY (orders) SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_update_only_parenthesized_aliased_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE ONLY (orders) AS o SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_update_only_tight_parenthesized_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE ONLY(orders) SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_db_update_only_spaced_parenthesized_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn mark_paid(db: &Db) {
            db.query("UPDATE ONLY ( orders ) SET status = ?");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::ts_pg_promise_one_select(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function loadOrder(db: Db) {
          db.one('SELECT id FROM orders');
        }
    "},
    &["table:orders"],
    &[]
)]
#[case::ts_pg_promise_one_or_none_select(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function maybeOrder(db: Db) {
          db.oneOrNone('SELECT id FROM orders');
        }
    "},
    &["table:orders"],
    &[]
)]
#[case::ts_pg_promise_none_update(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function markPaid(db: Db) {
          db.none('UPDATE orders SET status = $1');
        }
    "},
    &["table:orders"],
    &["table:orders"]
)]
#[case::ts_pg_promise_result_update(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function archiveOrders(db: Db) {
          db.result('UPDATE orders SET status = $1');
        }
    "},
    &["table:orders"],
    &["table:orders"]
)]
#[case::ts_sqlite_each_select(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function scanOrders(db: Db) {
          db.each('SELECT id FROM orders');
        }
    "},
    &["table:orders"],
    &[]
)]
#[case::py_sqlalchemy_scalar_select(
    Language::Python,
    "src/orders.py",
    indoc! {"
        def count_orders(session):
            return session.scalar('SELECT id FROM orders')
    "},
    &["table:orders"],
    &[]
)]
#[case::ts_pg_promise_multi_selects(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function loadAll(db: Db) {
          db.multi('SELECT * FROM users; SELECT * FROM orders');
        }
    "},
    &["table:users", "table:orders"],
    &[]
)]
#[case::ts_pg_promise_multi_updates(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function syncBoth(db: Db) {
          db.multi('UPDATE users SET a = 1; UPDATE orders SET b = 2');
        }
    "},
    &["table:users", "table:orders"],
    &["table:users", "table:orders"]
)]
#[case::ts_pg_promise_multi_result_read_and_write_same_table(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function readThenUpdate(db: Db) {
          db.multiResult('SELECT id FROM orders; UPDATE orders SET status = 1');
        }
    "},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_insert_select_tracks_write_and_read_tables(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn archive(db: &Db) {
            db.execute("INSERT INTO archive SELECT * FROM orders");
        }
    "#},
    &["table:archive", "table:orders"],
    &["table:archive"]
)]
#[case::rust_select_with_semicolon_inside_literal(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_literal(db: &Db) {
            db.query("SELECT 'a;b' FROM orders");
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::rust_select_constant_before_update_with_from_prose(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn ping_and_update(db: &Db) {
            db.execute("SELECT 1; UPDATE orders SET note = 'from disk'");
        }
    "#},
    &["table:orders"],
    &["table:orders"]
)]
#[case::rust_insert_method_select_keeps_source_read_only(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn archive(db: &Db) {
            db.insert("INSERT INTO archive SELECT * FROM orders");
        }
    "#},
    &["table:archive", "table:orders"],
    &["table:archive"]
)]
#[case::rust_cte_alias_excluded_from_table_reads(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_recent(db: &Db) {
            db.query("WITH recent AS (SELECT * FROM orders) SELECT * FROM recent");
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::rust_select_join_collects_both_tables(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_joined(db: &Db) {
            db.query("SELECT * FROM orders JOIN users ON orders.user_id = users.id");
        }
    "#},
    &["table:orders", "table:users"],
    &[]
)]
#[case::rust_scalar_subquery_and_outer_from_both_recorded(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_nested(db: &Db) {
            db.query("SELECT (SELECT max(id) FROM a) FROM b");
        }
    "#},
    &["table:a", "table:b"],
    &[]
)]
#[case::rust_extract_from_does_not_add_column_as_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_years(db: &Db) {
            db.query("SELECT EXTRACT(YEAR FROM created_at) FROM orders");
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::rust_string_literal_semicolon_keyword_keeps_from_table(
    Language::Rust,
    "src/orders.rs",
    indoc! {r#"
        fn load_quoted(db: &Db) {
            db.query("SELECT 'a; delete b' FROM orders");
        }
    "#},
    &["table:orders"],
    &[]
)]
#[case::ts_template_string_sql_query(
    Language::TypeScript,
    "src/orders.ts",
    indoc! {"
        function loadOrders(db: Db) {
          db.query(`SELECT * FROM orders`);
        }
    "},
    &["table:orders"],
    &[]
)]
fn db_calls_emit_table_resources_and_written_tables(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
    #[case] expected_resources: &[&str],
    #[case] expected_writes: &[&str],
) {
    let fps = footprints_for(lang, path, src);
    assert_eq!(fps.len(), 1, "expected one function footprint: {fps:?}");
    let fp = fps.first().expect("footprint present");
    let got_resources: BTreeSet<&str> = fp.resources.iter().map(String::as_str).collect();
    let got_writes: BTreeSet<&str> = fp.written_tables.iter().map(String::as_str).collect();
    let want_resources: BTreeSet<&str> = expected_resources.iter().copied().collect();
    let want_writes: BTreeSet<&str> = expected_writes.iter().copied().collect();
    assert_eq!(got_resources, want_resources, "resources={got_resources:?}");
    assert_eq!(got_writes, want_writes, "written_tables={got_writes:?}");
}

#[rstest]
#[case::exact_error_method(
    Language::Rust,
    "src/h.rs",
    indoc! {"
        fn handle(res: Result<(), E>, logger: &Logger) {
            if let Err(e) = res { logger.error(e); }
        }
    "},
    true
)]
#[case::exact_warn_macro(
    Language::Rust,
    "src/h.rs",
    indoc! {r#"
        fn handle(res: Result<(), E>) {
            if let Err(e) = res { warn!("{e}"); }
        }
    "#},
    true
)]
#[case::eprintln_macro(
    Language::Rust,
    "src/h.rs",
    indoc! {r#"
        fn handle(res: Result<(), E>) {
            if let Err(e) = res { eprintln!("{e}"); }
        }
    "#},
    true
)]
#[case::log_prefix_camel(
    Language::TypeScript,
    "src/h.ts",
    indoc! {"
        function handle() {
          try { run(); } catch (err) { logException(err); }
        }
    "},
    true
)]
#[case::log_suffix_snake(
    Language::Rust,
    "src/h.rs",
    indoc! {"
        fn handle(res: Result<(), E>) {
            if let Err(e) = res { audit_log(e); }
        }
    "},
    true
)]
#[case::error_response_snake_not_log(
    Language::Rust,
    "src/h.rs",
    indoc! {"
        fn handle(res: Result<(), E>) {
            if let Err(e) = res { error_response(e); }
        }
    "},
    false
)]
#[case::error_response_camel_not_log(
    Language::TypeScript,
    "src/h.ts",
    indoc! {"
        function handle() {
          try { run(); } catch (err) { errorResponse(err); }
        }
    "},
    false
)]
#[case::warn_threshold_not_log(
    Language::Rust,
    "src/h.rs",
    indoc! {"
        fn handle(res: Result<(), E>) {
            if let Err(e) = res { warn_threshold(e); }
        }
    "},
    false
)]
fn error_cleanup_log_classification_avoids_error_response_false_positives(
    #[case] lang: Language,
    #[case] path: &str,
    #[case] src: &str,
    #[case] expected_log: bool,
) {
    let fps = footprints_for(lang, path, src);
    let has_log = fps
        .first()
        .is_some_and(|fp| fp.error_cleanup_actions.contains("cleanup:log"));
    assert_eq!(has_log, expected_log, "footprints={fps:?}");
}
