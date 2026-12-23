#!/usr/bin/env nu
#MISE description="Run consumer fixtures and binary budget checks on a candidate build"

const banned_crates = [tokio reqwest rustls regorus wasmtime]
const clean_fixtures = [rust-workspace shell-and-nix]

const expected_regression_rules = [
    "rust/no-escaped-quote"
    "rust/structure"
    "workflow/pins"
    "mise/no-nested-mise"
    "specs/budget"
]

def fail [message: string] {
    error make --unspanned {msg: $"consumers gate failed: ($message)"}
}

def sandbox-env [xdg_root: string]: nothing -> record {
    let dirs = {
        XDG_CACHE_HOME: ($xdg_root | path join "cache")
        XDG_CONFIG_HOME: ($xdg_root | path join "config")
        XDG_DATA_HOME: ($xdg_root | path join "data")
        XDG_STATE_HOME: ($xdg_root | path join "state")
    }
    $dirs | values | each {|dir| mkdir $dir } | ignore
    $dirs
}

def init-git-repo [repo_dir: string]: nothing -> nothing {
    let steps = [
        [init -q]
        [config user.email "ci@example.com"]
        [config user.name "CI"]
        [add -A]
        [commit -q -m "chore: seed consumer fixture"]
    ]
    for args in $steps {
        let res = do { ^git -C $repo_dir ...$args } | complete
        if $res.exit_code != 0 {
            fail $"git setup failed in ($repo_dir): ($res.stderr)"
        }
    }
}

def check-banned-crates [lockfile: string]: nothing -> nothing {
    let packages = open --raw $lockfile | from toml | get --optional package | default [] | get name
    let found = $banned_crates | where {|crate| $crate in $packages }
    if ($found | is-not-empty) {
        fail $"banned crate ($found | first) found in ($lockfile)"
    }
    print "ok: Cargo.lock omits banned crates"
}

def check-binary-size [bin_path: string, repo_root: string, max_archive_override: string]: nothing -> nothing {
    let args = if ($max_archive_override | is-not-empty) {
        [check-size $bin_path --dir $repo_root --json --compressed-max-bytes $max_archive_override]
    } else {
        [check-size $bin_path --dir $repo_root --json]
    }
    let res = do { ^$bin_path ...$args } | complete
    let report = try { $res.stdout | from json } catch { null }
    if $report != null {
        let unpacked_bytes = $report | get --optional unpacked.actual_bytes | default 0
        let packed_bytes = $report | get --optional compressed.actual_bytes | default 0
        let limit_bytes = $report | get --optional compressed.max_bytes | default 0
        print $"size: unpacked=($unpacked_bytes) bytes, gzip9=($packed_bytes) bytes \(limit=($limit_bytes) bytes\)"
    }
    if $res.exit_code != 0 {
        if $report != null {
            let packed_bytes = $report | get --optional compressed.actual_bytes | default 0
            let limit_bytes = $report | get --optional compressed.max_bytes | default 0
            fail $"archive size ($packed_bytes) bytes exceeds limit ($limit_bytes) bytes"
        }
        fail $"kiban check-size failed: ($res.stderr)"
    }
}

def prepare-fixture [
    fixtures_dir: string
    name: string
    work_root: string
    prefix: string
]: nothing -> record {
    let src = $fixtures_dir | path join $name
    if not ($src | path exists) {
        fail $"missing consumer fixture ($src)"
    }
    let dst = $work_root | path join $"($prefix)-($name)"
    cp --recursive $src $dst
    let env_vars = sandbox-env ($work_root | path join $"xdg-($prefix)-($name)")
    init-git-repo $dst
    {dst: $dst, env: $env_vars}
}

def run-clean-fixture [
    name: string
    bin_path: string
    fixtures_dir: string
    work_root: string
]: nothing -> record {
    let ctx = prepare-fixture $fixtures_dir $name $work_root "clean"
    let dst = $ctx.dst

    with-env $ctx.env {
        let plan = do { ^$bin_path plan --dir $dst --json } | complete
        if $plan.exit_code != 0 {
            fail $"kiban plan failed on ($name): ($plan.stderr)"
        }
        let packs = $plan.stdout | from json | get --optional packs | default []
        if ($packs | is-empty) {
            fail $"kiban plan emitted no active packs on ($name)"
        }

        let tools = do { ^$bin_path plan --dir $dst --profile pre-push --tools } | complete
        if $tools.exit_code != 0 {
            fail $"kiban plan --tools failed on ($name): ($tools.stderr)"
        }

        let checked = do { ^$bin_path check --dir $dst --format json } | complete
        if $checked.exit_code != 0 {
            print --stderr $checked.stdout
            fail $"kiban check failed on clean consumer fixture ($name)"
        }
        let errors = $checked.stdout
            | from json
            | get --optional diagnostics
            | default []
            | where severity == "error"
        if ($errors | is-not-empty) {
            print --stderr $checked.stdout
            fail $"clean consumer fixture ($name) produced ($errors | length) errors"
        }
    }

    print $"ok: clean consumer fixture ($name) passed"
    $ctx
}

def encode-rpc [payload: record]: nothing -> binary {
    let body = $payload | to json --raw | encode utf8
    let header = $"Content-Length: ($body | bytes length)(char crlf)(char crlf)" | encode ascii
    $header | bytes add --end $body
}

def decode-rpc-frames [stream: binary]: nothing -> list<record> {
    let sep = $"(char crlf)(char crlf)" | encode ascii
    mut rest = $stream
    mut frames: list<record> = []

    while ($rest | bytes length) > 0 {
        let idx = $rest | bytes index-of $sep
        if $idx == -1 {
            fail "malformed LSP frame header in output"
        }
        let headers = $rest | bytes at ..<$idx | decode ascii | lines
        let len_line = $headers
        | where {|line| $line | str lowercase | str starts-with "content-length:" }
        | get --optional 0
        if $len_line == null {
            fail $"missing Content-Length header in LSP output: ($headers | str join '; ')"
        }
        let length = $len_line | split row ":" | get 1 | str trim | into int
        let body_start = $idx + 4
        let body_end = $body_start + $length
        if $body_end > ($rest | bytes length) {
            fail $"truncated LSP frame body: expected ($length) bytes"
        }
        let frame = $rest | bytes at $body_start..<$body_end | decode utf8 | from json
        $frames = ($frames | append $frame)
        $rest = ($rest | bytes at $body_end..)
    }

    $frames
}

def run-ide-and-lsp-smoke [bin_path: string, dst: string, env_vars: record]: nothing -> nothing {
    let tombi_path = $dst | path join "tombi.toml"
    let tombi_before = open --raw $tombi_path

    with-env $env_vars {
        let ide = do { ^$bin_path ide setup --dir $dst --json } | complete
        if $ide.exit_code != 0 {
            fail $"kiban ide setup failed: ($ide.stderr)"
        }
        let ide_data = $ide.stdout | from json
        let types_path = $dst | path join ".kiban" ".cache" "types.d.luau"
        if not ($types_path | path exists) {
            fail "kiban ide setup did not write .kiban/.cache/types.d.luau"
        }
        let schema_path = $ide_data | get --optional schema_path | default ""
        if ($schema_path | is-empty) or not ($schema_path | path exists) {
            fail $"kiban ide setup did not write ($schema_path)"
        }
        if (open --raw $tombi_path) != $tombi_before {
            fail "kiban ide setup changed repo-root tombi.toml"
        }

        let canonical_dst = $dst | path expand
        let root_uri = $"file://($canonical_dst)"
        let file_uri = $"($root_uri)/src/lib.rs"
        let broken_source = (r##'pub fn bad() -> &'static str { "a \"b\"" }'##) + (char nl)
        let messages = [
            {
                jsonrpc: "2.0"
                id: 1
                method: "initialize"
                params: {
                    capabilities: {}
                    workspaceFolders: [
                        {uri: $root_uri, name: "repo"}
                    ]
                }
            }
            {jsonrpc: "2.0", method: "initialized", params: {}}
            {
                jsonrpc: "2.0"
                method: "textDocument/didOpen"
                params: {
                    textDocument: {
                        uri: $file_uri
                        languageId: "rust"
                        version: 1
                        text: $broken_source
                    }
                }
            }
            {jsonrpc: "2.0", id: 2, method: "shutdown", params: null}
            {jsonrpc: "2.0", method: "exit", params: null}
        ]
        let lsp_input = $messages
            | each {|msg| encode-rpc $msg }
            | reduce --fold 0x[] {|chunk, acc| $acc | bytes add --end $chunk }

        let lsp = do { $lsp_input | ^$bin_path lsp --dir $dst } | complete
        if $lsp.exit_code != 0 {
            fail $"kiban lsp smoke check exited ($lsp.exit_code): ($lsp.stderr)"
        }
        let frames = decode-rpc-frames ($lsp.stdout | into binary)
        let found_rule = $frames | any {|frame|
            let method = $frame | get --optional method
            let diags = $frame | get --optional params.diagnostics | default []
            $method == "textDocument/publishDiagnostics" and ($diags | any {|d| ($d | get --optional code) == "rust/no-escaped-quote" })
        }
        if not $found_rule {
            print --stderr $lsp.stdout
            fail "kiban lsp did not publish rust/no-escaped-quote diagnostic"
        }
    }

    print "ok: kiban ide setup and kiban lsp smoke checks passed"
}

def run-commit-msg-smoke [bin_path: string, work_root: string]: nothing -> nothing {
    let good_msg = $work_root | path join "good-msg.txt"
    let bad_msg = $work_root | path join "bad-msg.txt"
    $"feat\(cli\): add consumer gate(char nl)" | save --force $good_msg
    $"bad commit message(char nl)" | save --force $bad_msg

    let good = do { ^$bin_path commit-msg $good_msg } | complete
    if $good.exit_code != 0 {
        fail "kiban commit-msg rejected valid message"
    }
    let bad = do { ^$bin_path commit-msg $bad_msg } | complete
    if $bad.exit_code == 0 {
        fail "kiban commit-msg accepted invalid message"
    }
    print "ok: kiban commit-msg smoke check passed"
}

def run-regression-fixture [bin_path: string, fixtures_dir: string, work_root: string]: nothing -> nothing {
    let ctx = (prepare-fixture
        $fixtures_dir
        "seeded-regression"
        $work_root
        "regression"
    )
    let dst = $ctx.dst
    let baseline_path = $dst | path join ".kiban" "baseline.toml"
    let baseline_before = open --raw $baseline_path

    let checked = with-env $ctx.env {
        do { ^$bin_path check --dir $dst --format json } | complete
    }
    if $checked.exit_code == 0 {
        fail "candidate binary exited 0 on seeded-regression fixture"
    }
    if (open --raw $baseline_path) != $baseline_before {
        fail "kiban check mutated .kiban/baseline.toml"
    }

    let reported_rules = $checked.stdout
    | from json
    | get --optional diagnostics
    | default []
    | get --optional rule_id
    | compact
    let missing = $expected_regression_rules | where {|rule| $rule not-in $reported_rules }
    if ($missing | is-not-empty) {
        print --stderr $checked.stdout
        fail $"candidate binary missed seeded regression rule ($missing | first)"
    }

    print "ok: seeded regression fixture failed with all expected rules"
}

def resolve-candidate-binary [repo_root: string]: nothing -> string {
    let env_bin = $env.KIBAN_BIN? | default ""
    let bin_path = if ($env_bin | is-not-empty) {
        $env_bin
    } else {
        let build = do { ^cargo build --locked --release -p kiban } | complete
        if $build.exit_code != 0 {
            print --stderr $build.stderr
            fail "cargo build --locked --release -p kiban failed"
        }
        $repo_root | path join "target" "release" "kiban"
    }
    if not ($bin_path | path exists) {
        fail $"candidate binary is missing: ($bin_path)"
    }
    $bin_path
}

def main [] {
    let repo_root = pwd
    let fixtures_dir = $env.CONSUMERS_FIXTURES_DIR?
    | default ($repo_root | path join "crates" "cli" "tests" "fixtures" "consumers")
    let lockfile = $env.CARGO_LOCK_PATH? | default ($repo_root | path join "Cargo.lock")
    let max_archive_override = $env.KIBAN_MAX_ARCHIVE_BYTES? | default ""
    let skip_size_check = ($env.KIBAN_SKIP_SIZE_CHECK? | default "0") == "1"

    check-banned-crates $lockfile
    let bin_path = resolve-candidate-binary $repo_root
    let work_root = mktemp --directory

    let outcome = try {
        if not $skip_size_check {
            (check-binary-size
                $bin_path
                $repo_root
                $max_archive_override
            )
        }

        let rust_ctx = (run-clean-fixture
            ($clean_fixtures | get 0)
            $bin_path
            $fixtures_dir
            $work_root
        )
        (run-clean-fixture
            ($clean_fixtures | get 1)
            $bin_path
            $fixtures_dir
            $work_root
        ) | ignore
        run-ide-and-lsp-smoke $bin_path $rust_ctx.dst $rust_ctx.env
        run-commit-msg-smoke $bin_path $work_root
        run-regression-fixture $bin_path $fixtures_dir $work_root
        null
    } catch {|err|
        $err.msg
    }

    rm --recursive --force $work_root
    if $outcome != null {
        print --stderr $outcome
        exit 1
    }
    print "ok: all consumer release gate checks passed"
}
