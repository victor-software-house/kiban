//! Sans-IO type lookup used when syntax trees lack a type.

use kiban_syntax::lang::Language;

use super::{
    anti_unify::CloneSite,
    scope::{any_site_in_generic_context, is_concrete_rust_annotation},
};

/// Looks up a type when syntax trees lack a concrete type.
pub trait TypeOracle {
    /// Returns a type string at `byte_offset` in `rel_path`.
    fn resolve_type(
        &mut self,
        lang: Language,
        rel_path: &str,
        source: &str,
        byte_offset: usize,
    ) -> Option<String>;
}

/// Queries `oracle` at each site offset and returns the shared type.
pub(super) fn query_shared_oracle_annotation(
    oracle: Option<&mut (dyn TypeOracle + '_)>,
    lang: Language,
    sites: &[CloneSite],
    byte_offsets: &[usize],
) -> Option<String> {
    let oracle = oracle?;
    if sites.is_empty()
        || sites.len() != byte_offsets.len()
        || (lang == Language::Rust && any_site_in_generic_context(lang, sites))
    {
        return None;
    }
    let mut resolved = Vec::with_capacity(sites.len());
    for (site, &offset) in sites.iter().zip(byte_offsets) {
        let raw = oracle.resolve_type(lang, &site.path, &site.source, offset)?;
        let clean = normalize_oracle_annotation(lang, &raw)?;
        resolved.push(clean);
    }
    let first = resolved.first()?;
    resolved.iter().all(|ty| ty == first).then(|| first.clone())
}

fn normalize_oracle_annotation(lang: Language, raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches(':')
        .trim()
        .trim_end_matches([';', ','])
        .trim();
    if trimmed.is_empty() || matches!(trimmed, "unknown" | "any" | "{unknown}" | "!") {
        return None;
    }
    match lang {
        Language::Rust => is_concrete_rust_annotation(trimmed).then(|| trimmed.to_owned()),
        Language::Go | Language::TypeScript | Language::Tsx | Language::Luau => {
            Some(trimmed.to_owned())
        }
        Language::Swift | Language::Nix | Language::Bash | Language::Toml | Language::Yaml => None,
    }
}
