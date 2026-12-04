#!/usr/bin/env nu
# Test stub that returns clean check results and misses seeded regressions.

def flag-value [args: list<string>, flag: string, default: string = "."]: nothing -> string {
    let idx = $args | enumerate | where item == $flag | get --optional 0.index
    if $idx != null and ($idx + 1) < ($args | length) {
        $args | get ($idx + 1)
    } else {
        $default
    }
}

def emit-lsp [payload: record]: nothing -> nothing {
    let body = $payload | to json --raw
    let len = $body | encode utf8 | bytes length
    $"Content-Length: ($len)(char crlf)(char crlf)($body)" | print --no-newline
}

def --wrapped main [...argv: string] {
    let command = $argv | get --optional 0 | default ""
    let rest = $argv | skip 1

    match $command {
        "plan" => {
            {
                packs: ["@std/rust"]
            } | to json --raw | print
        }
        "check" => {
            {
                diagnostics: []
            } | to json --raw | print
        }
        "commit-msg" => {
            let message = open --raw ($rest | first)
            if not ($message | str starts-with "feat") {
                exit 1
            }
        }
        "ide" => {
            let root = flag-value $rest "--dir"
            let cache_dir = $root | path join ".kiban" ".cache"
            mkdir $cache_dir
            $"declare proc: any(char nl)" | save --force ($cache_dir | path join "types.d.luau")
            let schema_path = $cache_dir | path join "baseline.schema.json"
            $"{}(char nl)" | save --force $schema_path
            {schema_path: $schema_path} | to json --raw | print
        }
        "lsp" => {
            emit-lsp {
                jsonrpc: "2.0"
                method: "textDocument/publishDiagnostics"
                params: {
                    diagnostics: [
                        {code: "rust/no-escaped-quote"}
                    ]
                }
            }
        }
        _ => { }
    }
}
