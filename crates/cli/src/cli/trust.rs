use anyhow::{Result, anyhow};
use kiban_core::trust::{TrustStore, default_trust_file};

use super::args::TrustArgs;
use super::output::{CliOutput, TrustOutcome};
use super::resolve_root;

pub(super) fn run_trust_cmd(args: TrustArgs) -> Result<CliOutput> {
    let state_file =
        default_trust_file().ok_or_else(|| anyhow!("cannot resolve XDG_STATE_HOME or HOME"))?;
    let mut store = TrustStore::load(&state_file);

    if args.list {
        return Ok(CliOutput::Trust(TrustOutcome::List {
            roots: store.roots(),
        }));
    }

    let repo_root = resolve_root(args.dir)?;

    if args.status {
        let trusted = store.is_trusted(&repo_root);
        return Ok(CliOutput::Trust(TrustOutcome::Status {
            root: repo_root.display().to_string(),
            trusted,
        }));
    }

    if args.revoke {
        let removed = store.revoke(&repo_root);
        store.save(&state_file)?;
        return Ok(CliOutput::Trust(TrustOutcome::Revoke {
            root: repo_root.display().to_string(),
            removed,
        }));
    }

    let key = store.trust(&repo_root);
    store.save(&state_file)?;
    Ok(CliOutput::Trust(TrustOutcome::Grant { root: key }))
}
