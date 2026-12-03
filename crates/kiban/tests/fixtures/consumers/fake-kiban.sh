#!/usr/bin/env sh
case "$1" in
  plan)
    printf '{"packs":["@std/rust"]}\n'
    ;;
  check)
    printf '{"diagnostics":[]}\n'
    ;;
  commit-msg)
    exec grep -q '^feat' "$2"
    ;;
  ide)
    dir="."
    while [ "$#" -gt 0 ]; do
      if [ "$1" = "--dir" ]; then
        dir="$2"
        shift 2
      else
        shift
      fi
    done
    mkdir -p "${dir}/.kiban/.cache"
    printf 'declare proc: any\n' >"${dir}/.kiban/.cache/types.d.luau"
    printf '{"schema_path":"%s/.kiban/.cache/types.d.luau"}\n' "$dir"
    ;;
  lsp)
    printf 'Content-Length: 44\r\n\r\n{"method":"publishDiagnostics","code":"rust/no-escaped-quote"}'
    ;;
esac
exit 0
