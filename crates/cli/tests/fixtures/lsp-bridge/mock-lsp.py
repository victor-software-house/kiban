#!/usr/bin/env python3
import json
import sys

if len(sys.argv) > 1 and sys.argv[1] in ("--version", "--help"):
    print("mock-lsp 1.0")
    sys.exit(0)


def send(obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    sys.stdout.buffer.write(header + body)
    sys.stdout.buffer.flush()


while True:
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        line = line.decode("ascii").strip()
        if not line:
            break
        k, v = line.split(":", 1)
        headers[k.lower()] = v.strip()
    length = int(headers.get("content-length", "0"))
    msg = json.loads(sys.stdin.buffer.read(length).decode("utf-8"))
    if msg.get("method") == "exit":
        sys.exit(0)
    if "id" not in msg:
        continue
    mid = msg["id"]
    method = msg.get("method", "")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {"capabilities": {"positionEncoding": "utf-8"}},
        })
    elif method == "textDocument/hover":
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "contents": {
                    "kind": "markdown",
                    "value": "```rust\n&str\n```",
                }
            },
        })
    elif method == "textDocument/references":
        send({"jsonrpc": "2.0", "id": mid, "result": []})
    elif method == "textDocument/prepareCallHierarchy":
        send({"jsonrpc": "2.0", "id": mid, "result": []})
    elif method == "textDocument/diagnostic":
        send({"jsonrpc": "2.0", "id": mid, "result": {"kind": "full", "items": []}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": None})
