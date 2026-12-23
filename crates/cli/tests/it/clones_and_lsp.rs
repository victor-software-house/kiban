use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use indoc::indoc;
use kiban::core::diagnostic::Diagnostic;
use kiban::core::error::KibanError;
use kiban::core::pack::CompositePackSource;
use kiban::core::plan::Plan;
use kiban::engine::engine::{CheckOptions, CheckReport, run_check};
use kiban::engine::files::FileScope;
use kiban::luau::sandbox::evaluate_plan;
use serde_json::{Value, json};

use crate::common::Suite;

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

fn run_git(dir: &Path, args: &[&str]) -> io::Result<()> {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Kiban Test")
        .env("GIT_AUTHOR_EMAIL", "kiban-test@example.com")
        .env("GIT_COMMITTER_NAME", "Kiban Test")
        .env("GIT_COMMITTER_EMAIL", "kiban-test@example.com")
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("git {args:?} failed: {status}")));
    }
    Ok(())
}

fn check_repo(root: &Path, options: &CheckOptions) -> Result<CheckReport, KibanError> {
    let pack_source = CompositePackSource::for_repo(root);
    let plan: Plan = evaluate_plan(root, &pack_source)?;
    run_check(root, &plan, options)
}

#[test]
fn spst_preserves_distinct_callees_and_detects_commutative_and_mirrored_twins() {
    let suite = Suite::new("s2-spst").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "duplicates" {
              warn_tokens = 12,
              warn_lines = 3,
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file(
        "src/distinct.rs",
        indoc! {r"
            pub fn alpha(left: i32, right: i32) -> i32 {
                let first = load_one(left);
                let second = load_two(right);
                let combined = first + second;
                finalize_alpha(combined)
            }

            pub fn beta(left: i32, right: i32) -> i32 {
                let first = fetch_one(left);
                let second = fetch_two(right);
                let combined = first + second;
                finalize_beta(combined)
            }
        "},
    )
    .expect("write distinct.rs");
    repo.file(
        "src/algebraic.rs",
        indoc! {r"
            pub fn check_left(price: i32, tax: i32, cap: i32) -> i32 {
                let total = price + tax;
                if total > cap {
                    return cap;
                }
                total * 2
            }

            pub fn check_right(cost: i32, fee: i32, limit: i32) -> i32 {
                let sum = fee + cost;
                if limit < sum {
                    return limit;
                }
                2 * sum
            }
        "},
    )
    .expect("write algebraic.rs");

    let report = check_repo(repo.path(), &CheckOptions::default()).expect("check repo");

    let distinct_dups: Vec<&Diagnostic> = report
        .diagnostics
        .iter()
        .filter(|diag| diag.rule_id == "duplicates" && diag.path == "src/distinct.rs")
        .collect();
    assert!(
        distinct_dups.is_empty(),
        "distinct callees must not collide under default callee preservation: {distinct_dups:?}"
    );

    let algebraic_dups: Vec<&Diagnostic> = report
        .diagnostics
        .iter()
        .filter(|diag| diag.rule_id == "duplicates" && diag.path == "src/algebraic.rs")
        .collect();
    assert!(
        !algebraic_dups.is_empty(),
        "commutative addition/multiplication and mirrored >/< must match as SPST twins"
    );
    assert!(
        algebraic_dups.iter().any(|diag| diag
            .note
            .as_deref()
            .is_some_and(|n| n.contains("canonical copy"))),
        "duplicate diagnostics must include canonical-copy guidance note"
    );
    assert!(
        algebraic_dups.iter().any(|diag| !diag.related.is_empty()),
        "duplicate diagnostics must attach structured related peer locations"
    );
}

#[test]
fn unlimited_windows_detect_clones_in_blocks_over_256_statements() {
    let suite = Suite::new("s2-big-block").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    let mut big_a = String::from(indoc! {"
        pub fn huge_alpha(seed: i32) -> i32 {
            let mut acc = seed;
    "});
    let mut big_b = String::from(indoc! {"
        pub fn huge_beta(start: i32) -> i32 {
            let mut total = start;
    "});
    for idx in 0..270 {
        let _ = writeln!(big_a, "    acc = acc.wrapping_add({idx});");
        let _ = writeln!(big_b, "    total = total.wrapping_add({idx});");
    }
    big_a.push_str(indoc! {"
            acc
        }
    "});
    big_b.push_str(indoc! {"
            total
        }
    "});

    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "duplicates" {
              warn_tokens = 25,
              warn_lines = 5,
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file("src/big_a.rs", big_a).expect("write big_a.rs");
    repo.file("src/big_b.rs", big_b).expect("write big_b.rs");

    let report = check_repo(repo.path(), &CheckOptions::default()).expect("check repo");
    let dup_hits: Vec<&Diagnostic> = report
        .diagnostics
        .iter()
        .filter(|diag| diag.rule_id == "duplicates")
        .collect();
    assert!(
        dup_hits.len() >= 2,
        "blocks with > 256 statements must still emit cross-file clone diagnostics: {dup_hits:?}"
    );
}

#[test]
fn tier2_gapped_and_tier3_reordered_clones_are_detected() {
    let suite = Suite::new("s2-tiers").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "duplicates" {
              warn_tokens = 18,
              warn_lines = 4,
              max_gap_stmts = 2,
              tier3_enabled = true,
              tier3_min_sim = 0.65,
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file(
        "src/gapped_a.rs",
        indoc! {r"
            pub fn pipeline_one(input: i32) -> i32 {
                let stepped = normalize_step(input);
                let checked = validate_step(stepped);
                let scaled = scale_step(checked, 3);
                let bounded = clamp_step(scaled, 100);
                let tagged = tag_step(bounded, 7);
                finalize_step(tagged)
            }
        "},
    )
    .expect("write gapped_a.rs");
    repo.file(
        "src/gapped_b.rs",
        indoc! {r"
            pub fn pipeline_two(raw: i32) -> i32 {
                let stepped = normalize_step(raw);
                let checked = validate_step(stepped);
                let extra_audit = audit_trace(checked);
                let scaled = scale_step(extra_audit, 3);
                let bounded = clamp_step(scaled, 100);
                let tagged = tag_step(bounded, 7);
                finalize_step(tagged)
            }
        "},
    )
    .expect("write gapped_b.rs");

    let report = check_repo(repo.path(), &CheckOptions::default()).expect("check repo");
    let dup_hits: Vec<&Diagnostic> = report
        .diagnostics
        .iter()
        .filter(|diag| diag.rule_id == "duplicates")
        .collect();
    assert!(
        dup_hits.len() >= 2,
        "near-miss gapped twin across files must be flagged by Tier-2/Tier-3: {dup_hits:?}"
    );
}

#[test]
fn changed_scope_detects_cross_file_clones_and_baseline_from_ref_filters_old_findings() {
    let suite = Suite::new("s2-changed-ref").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "duplicates" {
              warn_tokens = 16,
              warn_lines = 4,
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file(
        "src/original.rs",
        indoc! {r"
            pub fn compute_metric(base: i32, factor: i32) -> i32 {
                let stepped = base.saturating_mul(factor);
                let adjusted = stepped.saturating_add(17);
                let masked = adjusted ^ 0x55;
                masked.saturating_mul(3)
            }
        "},
    )
    .expect("write original.rs");

    let root = repo.path();
    run_git(root, &["init", "-b", "main"]).expect("git init");
    run_git(root, &["add", "."]).expect("git add");
    run_git(root, &["commit", "-m", "initial commit"]).expect("git commit");

    let clone_source = indoc! {r"
        pub fn compute_metric_copy(seed: i32, weight: i32) -> i32 {
            let stepped = seed.saturating_mul(weight);
            let adjusted = stepped.saturating_add(17);
            let masked = adjusted ^ 0x55;
            masked.saturating_mul(3)
        }
    "};
    repo.file("src/cloned.rs", clone_source)
        .expect("write cloned.rs");

    let changed_report = check_repo(
        root,
        &CheckOptions {
            scope: FileScope::Changed {
                base_branch: Some("main".to_owned()),
            },
            ..CheckOptions::default()
        },
    )
    .expect("changed check");
    let changed_dups: Vec<&Diagnostic> = changed_report
        .diagnostics
        .iter()
        .filter(|diag| diag.rule_id == "duplicates")
        .collect();
    assert!(
        changed_dups.iter().any(|diag| diag.path == "src/cloned.rs"),
        "changed-scope check must catch cross-file clones against unchanged peers: {changed_dups:?}"
    );

    run_git(root, &["add", "src/cloned.rs"]).expect("git add clone");
    run_git(root, &["commit", "-m", "add clone"]).expect("git commit clone");
    let ref_filtered = check_repo(
        root,
        &CheckOptions {
            baseline_from_ref: Some("HEAD".to_owned()),
            ..CheckOptions::default()
        },
    )
    .expect("ref baseline check");
    let remaining_dups: Vec<&Diagnostic> = ref_filtered
        .diagnostics
        .iter()
        .filter(|diag| diag.rule_id == "duplicates")
        .collect();
    assert!(
        remaining_dups.is_empty(),
        "findings identical to HEAD ref must be filtered by --baseline-from-ref: {remaining_dups:?}"
    );
}

struct LiveLspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl LiveLspClient {
    fn spawn(repo_root: &Path) -> io::Result<Self> {
        let mut child = Command::new(KIBAN_BIN)
            .args([
                "lsp",
                "--dir",
                &repo_root.display().to_string(),
                "--debounce-ms",
                "30",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout"))?,
        );
        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let root_uri = format!("file://{}", repo_root.display());
        let resp = client.request(
            "initialize",
            &json!({
                "capabilities": {},
                "workspaceFolders": [{ "uri": root_uri, "name": "repo" }]
            }),
        )?;
        if resp.get("result").is_none() {
            return Err(io::Error::other(format!("initialize failed: {resp}")));
        }
        client.notify("initialized", &json!({}))?;
        Ok(client)
    }

    fn send(&mut self, msg: &Value) -> io::Result<()> {
        let body = serde_json::to_string(msg)?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
        self.stdin.flush()
    }

    fn read_message(&mut self) -> io::Result<Value> {
        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            let read = self.stdout.read_line(&mut line)?;
            if read == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "lsp eof"));
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some(rest) = line.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse().unwrap_or(0);
            }
        }
        let mut buf = vec![0u8; content_len];
        self.stdout.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(io::Error::other)
    }

    fn request(&mut self, method: &str, params: &Value) -> io::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        loop {
            let msg = self.read_message()?;
            if msg.get("id").and_then(Value::as_i64) == Some(id) {
                return Ok(msg);
            }
        }
    }

    fn notify(&mut self, method: &str, params: &Value) -> io::Result<()> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn wait_for_publish_matching(
        &mut self,
        target_uri: &str,
        predicate: impl Fn(&[Value]) -> bool,
    ) -> io::Result<Vec<Value>> {
        for _ in 0..32 {
            let msg = self.read_message()?;
            if msg.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics")
            {
                continue;
            }
            let Some(params) = msg.get("params") else {
                continue;
            };
            if params.get("uri").and_then(Value::as_str) != Some(target_uri) {
                continue;
            }
            let list = params
                .get("diagnostics")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if predicate(&list) {
                return Ok(list);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "expected publishDiagnostics did not arrive",
        ))
    }

    fn shutdown(mut self) {
        let _ = self.request("shutdown", &json!(null));
        let _ = self.notify("exit", &json!(null));
        let _ = self.child.wait();
    }
}

#[test]
fn lsp_publishes_cross_file_clones_with_related_information_and_debounced_updates() {
    let twin_body = indoc! {r"
        pub fn shared_logic(alpha: i32, beta: i32) -> i32 {
            let first = alpha.saturating_mul(beta);
            let second = first.saturating_add(41);
            let third = second ^ 0x2A;
            third.saturating_mul(5)
        }
    "};
    let suite = Suite::new("s2-live-lsp").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "duplicates" {
              warn_tokens = 14,
              warn_lines = 4,
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file("src/peer_a.rs", twin_body)
        .expect("write peer_a.rs");
    repo.file("src/peer_b.rs", "pub fn empty_placeholder() -> i32 { 0 }\n")
        .expect("write peer_b.rs");

    let mut client = LiveLspClient::spawn(repo.path()).expect("spawn lsp");
    let edited_uri = format!("file://{}/src/peer_b.rs", repo.path().display());
    let origin_uri = format!("file://{}/src/peer_a.rs", repo.path().display());

    client
        .notify(
            "textDocument/didOpen",
            &json!({
                "textDocument": {
                    "uri": edited_uri,
                    "languageId": "rust",
                    "version": 1,
                    "text": "pub fn empty_placeholder() -> i32 { 0 }\n"
                }
            }),
        )
        .expect("didOpen");

    client
        .notify(
            "textDocument/didChange",
            &json!({
                "textDocument": { "uri": edited_uri, "version": 2 },
                "contentChanges": [{ "text": twin_body }]
            }),
        )
        .expect("didChange with clone");

    let published = client
        .wait_for_publish_matching(&edited_uri, |diags| {
            diags.iter().any(|diag| {
                diag.get("code").and_then(Value::as_str) == Some("duplicates")
                    && diag
                        .get("relatedInformation")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| !arr.is_empty())
            })
        })
        .expect("debounced cross-file clone diagnostic must publish with relatedInformation");

    let has_origin_link = published.iter().any(|diag| {
        diag.get("relatedInformation")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|entry| {
                    entry
                        .get("location")
                        .and_then(|loc| loc.get("uri"))
                        .and_then(Value::as_str)
                        == Some(origin_uri.as_str())
                })
            })
    });
    assert!(
        has_origin_link,
        "LSP relatedInformation must link to peer_a.rs: {published:?}"
    );

    // Reload config and close peer_b.
    let cfg_uri = format!("file://{}/kiban.luau", repo.path().display());
    client
        .notify(
            "textDocument/didSave",
            &json!({ "textDocument": { "uri": cfg_uri } }),
        )
        .expect("didSave config reload");
    client
        .notify(
            "textDocument/didClose",
            &json!({ "textDocument": { "uri": edited_uri } }),
        )
        .expect("didClose peer_b");

    client.shutdown();
}
