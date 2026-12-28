use std::{
    fs,
    io::{self, BufRead, BufReader, Error, ErrorKind, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use serde_json::{Value, json};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

pub(crate) fn file_uri(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", canon.display())
}

pub(crate) struct LspTestClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    init_result: Value,
}

impl LspTestClient {
    pub(crate) fn spawn(repo_root: &Path) -> io::Result<Self> {
        Self::spawn_with_args_and_env(repo_root, &[], &[])
    }

    pub(crate) fn spawn_with_debounce(repo_root: &Path, debounce_ms: u64) -> io::Result<Self> {
        let ms = debounce_ms.to_string();
        Self::spawn_with_args_and_env(repo_root, &["--debounce-ms", &ms], &[])
    }

    pub(crate) fn spawn_with_xdg(repo_root: &Path, xdg_root: &Path) -> io::Result<Self> {
        let envs = [
            (
                "XDG_CACHE_HOME",
                xdg_root.join("cache").display().to_string(),
            ),
            (
                "XDG_CONFIG_HOME",
                xdg_root.join("config").display().to_string(),
            ),
            ("XDG_DATA_HOME", xdg_root.join("data").display().to_string()),
            (
                "XDG_STATE_HOME",
                xdg_root.join("state").display().to_string(),
            ),
        ];
        let pairs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Self::spawn_with_args_and_env(repo_root, &[], &pairs)
    }

    pub(crate) fn spawn_with_state_home(repo_root: &Path, xdg_state: &Path) -> io::Result<Self> {
        let state = xdg_state.display().to_string();
        Self::spawn_with_args_and_env(repo_root, &[], &[("XDG_STATE_HOME", &state)])
    }

    pub(crate) fn spawn_with_env_pairs(
        repo_root: &Path,
        envs: &[(&str, &str)],
    ) -> io::Result<Self> {
        Self::spawn_with_args_and_env(repo_root, &[], envs)
    }

    fn spawn_with_args_and_env(
        repo_root: &Path,
        extra_args: &[&str],
        envs: &[(&str, &str)],
    ) -> io::Result<Self> {
        let mut cmd = Command::new(KIBAN_BIN);
        cmd.args(["lsp", "--dir", &repo_root.display().to_string()])
            .args(extra_args)
            .env_remove("GITHUB_ACTIONS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, val) in envs {
            cmd.env(key, val);
        }
        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::other("missing lsp stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| Error::other("missing lsp stdout"))?,
        );
        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            init_result: Value::Null,
        };
        let uri = file_uri(repo_root);
        let init_resp = client.request(
            "initialize",
            &json!({
                "capabilities": {},
                "workspaceFolders": [{ "uri": uri, "name": "repo" }]
            }),
        )?;
        let Some(result) = init_resp.get("result").cloned() else {
            return Err(Error::other(format!("initialize failed: {init_resp}")));
        };
        client.init_result = result;
        client.notify("initialized", &json!({}))?;
        Ok(client)
    }

    pub(crate) const fn init_result(&self) -> &Value {
        &self.init_result
    }

    pub(crate) fn send(&mut self, msg: &Value) -> io::Result<()> {
        let payload = serde_json::to_string(msg).map_err(Error::other)?;
        write!(
            self.stdin,
            "Content-Length: {}\r\n\r\n{payload}",
            payload.len()
        )?;
        self.stdin.flush()
    }

    pub(crate) fn read_msg(&mut self) -> io::Result<Value> {
        let mut content_len: Option<usize> = None;
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line)? == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "unexpected LSP EOF"));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse::<usize>().ok();
            }
        }
        let len = content_len.ok_or_else(|| Error::other("missing Content-Length"))?;
        let mut buf = vec![0u8; len];
        self.stdout.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(Error::other)
    }

    pub(crate) fn request(&mut self, method: &str, params: &Value) -> io::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        loop {
            let msg = self.read_msg()?;
            if msg.get("id").and_then(Value::as_i64) == Some(id) {
                return Ok(msg);
            }
        }
    }

    pub(crate) fn notify(&mut self, method: &str, params: &Value) -> io::Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    pub(crate) fn did_open(&mut self, uri: &str, lang: &str, text: &str) -> io::Result<Vec<Value>> {
        self.notify(
            "textDocument/didOpen",
            &json!({
                "textDocument": { "uri": uri, "languageId": lang, "version": 1, "text": text }
            }),
        )?;
        self.wait_diagnostics(uri)
    }

    pub(crate) fn wait_diagnostics(&mut self, expected_uri: &str) -> io::Result<Vec<Value>> {
        loop {
            let msg = self.read_msg()?;
            if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && msg["params"]["uri"].as_str() == Some(expected_uri)
            {
                return Ok(msg["params"]["diagnostics"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default());
            }
        }
    }

    pub(crate) fn wait_publish_matching(
        &mut self,
        expected_uri: &str,
        predicate: impl Fn(&[Value]) -> bool,
    ) -> io::Result<Vec<Value>> {
        for _ in 0..32 {
            let msg = self.read_msg()?;
            if msg.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics")
            {
                continue;
            }
            if msg["params"]["uri"].as_str() != Some(expected_uri) {
                continue;
            }
            let list = msg["params"]["diagnostics"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if predicate(&list) {
                return Ok(list);
            }
        }
        Err(Error::new(
            ErrorKind::TimedOut,
            "expected publishDiagnostics did not arrive",
        ))
    }

    pub(crate) fn format_document(&mut self, uri: &str) -> io::Result<String> {
        let resp = self.request(
            "textDocument/formatting",
            &json!({
                "textDocument": { "uri": uri },
                "options": { "tabSize": 2, "insertSpaces": true }
            }),
        )?;
        resp["result"][0]["newText"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::other(format!("missing formatted text: {resp}")))
    }

    pub(crate) fn shutdown(mut self) -> io::Result<()> {
        let resp = self.request("shutdown", &Value::Null)?;
        if resp.get("error").is_some() {
            return Err(Error::other(format!("shutdown error: {resp}")));
        }
        self.notify("exit", &Value::Null)?;
        drop(self.stdin);
        let status = self.child.wait()?;
        if !status.success() {
            return Err(Error::other(format!("kiban lsp exited with {status}")));
        }
        Ok(())
    }
}
