//! Trust cache, config path checks, and diagnostic helpers for `kiban lsp`.

use std::{fs, path::Path, time::SystemTime};

use kiban_core::{
    error::KibanError,
    pack::CompositePackSource,
    plan::{LspPolicyConfig, NestedIgnoreOverride, Plan, TargetOs},
    trust::{TrustLevel, TrustStore, default_trust_file},
};
use kiban_luau::sandbox::evaluate_plan;
use lsp_server::{Connection, Message, Notification};

use super::proto::{LspDiagnostic, METHOD_PUBLISH_DIAGNOSTICS, PublishDiagnosticsParams, Uri};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrustStamp {
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    ino: u64,
}

pub(super) struct CachedTrust {
    stamp: Option<TrustStamp>,
    store: TrustStore,
}

impl CachedTrust {
    pub(super) fn load(path: Option<&Path>) -> Self {
        let stamp = path.and_then(read_trust_stamp);
        let store = match (path, stamp) {
            (Some(file), Some(_)) => TrustStore::load(file),
            _ => TrustStore::new(),
        };
        Self { stamp, store }
    }

    pub(super) fn level_for(&mut self, trust_file: Option<&Path>, repo_root: &Path) -> TrustLevel {
        let owned = trust_file.is_none().then(default_trust_file).flatten();
        let path = trust_file.or(owned.as_deref());
        let stamp = path.and_then(read_trust_stamp);
        if stamp != self.stamp {
            *self = Self::load(path);
        }
        self.store.level_for(repo_root)
    }
}

pub(super) fn resolve_lsp_policy(
    plan: &Plan,
    cli_debounce_ms: Option<u64>,
    cli_skip_peers_on_syntax_error: Option<bool>,
) -> LspPolicyConfig {
    let mut cfg = plan.resolve_lsp_policy();
    if let Some(ms) = cli_debounce_ms {
        cfg.debounce_ms = ms;
    }
    if let Some(skip) = cli_skip_peers_on_syntax_error {
        cfg.skip_peers_on_syntax_error = skip;
    }
    cfg
}

pub(super) fn active_callback_ids(plan: &Plan, host_os: Option<TargetOs>) -> Vec<String> {
    plan.active_callback_checks(host_os)
        .map(|check| check.id.clone())
        .collect()
}

pub(super) fn publish_diagnostics(
    connection: &Connection,
    uri: Uri,
    version: Option<i32>,
    diagnostics: Vec<LspDiagnostic>,
) -> Result<(), KibanError> {
    let params = PublishDiagnosticsParams {
        uri,
        diagnostics,
        version,
    };
    let encoded = serde_json::to_value(params)
        .map_err(|err| KibanError::serialization("publishDiagnostics", err))?;
    let note = Notification::new(METHOD_PUBLISH_DIAGNOSTICS.to_owned(), encoded);
    connection
        .sender
        .send(Message::Notification(note))
        .map_err(|err| KibanError::lsp("notify", err))
}

pub(super) fn load_workspace_plan(
    repo_root: &Path,
    nested_override: &NestedIgnoreOverride,
) -> (CompositePackSource, Plan) {
    let pack_source = CompositePackSource::for_repo(repo_root);
    let mut plan = evaluate_plan(repo_root, &pack_source).unwrap_or_default();
    plan.ignore.apply_nested_override(nested_override);
    (pack_source, plan)
}

pub(super) fn is_kiban_config_path(rel_path: &str) -> bool {
    rel_path == "kiban.luau"
        || rel_path == ".config/kiban.luau"
        || rel_path == ".luaurc"
        || rel_path.starts_with(".kiban/")
        || rel_path.starts_with(".config/kiban/")
        || rel_path.starts_with(".pm/kiban/")
}

fn read_trust_stamp(path: &Path) -> Option<TrustStamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(TrustStamp {
            modified,
            len: meta.len(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        Some(TrustStamp {
            modified,
            len: meta.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::is_kiban_config_path;

    #[rstest]
    #[case::root("kiban.luau", true)]
    #[case::dot_config_file(".config/kiban.luau", true)]
    #[case::dir(".kiban/init.luau", true)]
    #[case::dot_config_dir(".config/kiban/init.luau", true)]
    #[case::pm(".pm/kiban/a/init.luau", true)]
    #[case::luaurc(".luaurc", true)]
    #[case::source("src/lib.rs", false)]
    fn config_path_matching(#[case] path: &str, #[case] expected: bool) {
        assert_eq!(is_kiban_config_path(path), expected);
    }
}
