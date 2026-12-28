use anyhow::{Result, anyhow};
use kiban_core::trust::{TrustStore, default_trust_file};

use super::{
    args::TrustArgs,
    output::{CliOutput, TrustOutcome},
    resolve_root,
};

pub(super) fn run_trust_cmd(args: TrustArgs) -> Result<CliOutput> {
    let state_file =
        default_trust_file().ok_or_else(|| anyhow!("cannot resolve XDG_STATE_HOME or HOME"))?;
    let mut store = TrustStore::load(&state_file);

    let outcome = match (args.list, args.status, args.revoke) {
        (true, _, _) => TrustOutcome::List {
            roots: store.roots(),
        },
        (false, true, _) => {
            let repo_root = resolve_root(args.dir)?;
            let trusted = store.is_trusted(&repo_root);
            TrustOutcome::Status {
                root: repo_root.display().to_string(),
                trusted,
            }
        }
        (false, false, true) => {
            let repo_root = resolve_root(args.dir)?;
            let removed = store.revoke(&repo_root);
            store.save(&state_file)?;
            TrustOutcome::Revoke {
                root: repo_root.display().to_string(),
                removed,
            }
        }
        (false, false, false) => {
            let repo_root = resolve_root(args.dir)?;
            let key = store.trust(&repo_root);
            store.save(&state_file)?;
            TrustOutcome::Grant { root: key }
        }
    };
    Ok(CliOutput::Trust(outcome))
}
