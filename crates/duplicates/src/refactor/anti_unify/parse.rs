//! Site slicing, wrapped Tree-sitter parsing, and leaf-stream validation.

use std::collections::{BTreeMap, BTreeSet};

use kiban_syntax::{Parser, lang::Language};

use super::{
    CloneSite, NotApplicableReason, RefactorOutcome,
    leaves::{TokenLeaf, collect_multiline_literal_spans, collect_range_leaves},
    reject,
};
use crate::refactor::{
    config::RefactorConfig,
    render::wrap_for_parse,
    scope::{collect_ast_declared_locals, collect_declared_local_annotations},
};

pub(super) struct ParsedSites<'a> {
    pub(super) slices: Vec<&'a str>,
    pub(super) leaf_streams: Vec<Vec<TokenLeaf>>,
    pub(super) declared_per_site: Vec<BTreeSet<String>>,
    pub(super) local_annotations_per_site: Vec<BTreeMap<String, String>>,
    pub(super) canonical_multiline_literals: Vec<(usize, usize)>,
}

pub(super) fn extract_and_parse_sites<'a>(
    lang: Language,
    sites: &'a [CloneSite],
    config: &RefactorConfig,
) -> Result<ParsedSites<'a>, Box<RefactorOutcome>> {
    let slices: Vec<&'a str> = sites
        .iter()
        .map(|site| {
            site.source
                .get(site.byte_start..site.byte_end)
                .ok_or_else(|| {
                    reject(
                        NotApplicableReason::IncompatibleStructure,
                        format!("invalid byte range in {}", site.path),
                        0,
                        0,
                    )
                })
        })
        .collect::<Result<_, _>>()?;

    let mut parser = init_refactor_parser(lang)?;
    let mut leaf_streams: Vec<Vec<TokenLeaf>> = Vec::with_capacity(slices.len());
    let mut declared_per_site: Vec<BTreeSet<String>> = Vec::with_capacity(slices.len());
    let mut local_annotations_per_site: Vec<BTreeMap<String, String>> =
        Vec::with_capacity(slices.len());
    let mut canonical_multiline_literals = Vec::new();
    for (idx, slice) in slices.iter().enumerate() {
        let wrapped = wrap_for_parse(lang, slice);
        let tree = parser.parse(&wrapped.code, None).ok_or_else(|| {
            reject(
                NotApplicableReason::SyntaxError,
                format!("failed to parse site {idx}"),
                0,
                0,
            )
        })?;
        if tree.root_node().has_error() && !config.best_effort {
            return Err(reject(
                NotApplicableReason::SyntaxError,
                format!("syntax error in site {idx} under strict mode"),
                0,
                0,
            ));
        }
        let code_bytes = wrapped.code.as_bytes();
        if idx == 0 {
            canonical_multiline_literals = collect_multiline_literal_spans(
                tree.root_node(),
                code_bytes,
                wrapped.start,
                wrapped.end,
            );
        }
        leaf_streams.push(collect_range_leaves(
            lang,
            tree.root_node(),
            code_bytes,
            wrapped.start,
            wrapped.end,
        ));
        declared_per_site.push(collect_ast_declared_locals(
            tree.root_node(),
            code_bytes,
            wrapped.start,
            wrapped.end,
        ));
        local_annotations_per_site.push(collect_declared_local_annotations(
            lang,
            tree.root_node(),
            code_bytes,
            wrapped.start,
            wrapped.end,
        ));
    }

    validate_leaf_streams(&leaf_streams, config)?;
    Ok(ParsedSites {
        slices,
        leaf_streams,
        declared_per_site,
        local_annotations_per_site,
        canonical_multiline_literals,
    })
}

fn init_refactor_parser(lang: Language) -> Result<Parser, Box<RefactorOutcome>> {
    let mut parser = Parser::new();
    let grammar = lang.try_grammar().ok_or_else(|| {
        reject(
            NotApplicableReason::SyntaxError,
            format!("grammar unavailable for {lang:?}"),
            0,
            0,
        )
    })?;
    parser.set_language(&grammar).map_err(|err| {
        reject(
            NotApplicableReason::SyntaxError,
            format!("grammar unavailable for {lang:?}: {err}"),
            0,
            0,
        )
    })?;
    Ok(parser)
}

fn validate_leaf_streams(
    leaf_streams: &[Vec<TokenLeaf>],
    config: &RefactorConfig,
) -> Result<(), Box<RefactorOutcome>> {
    match leaf_streams.first() {
        None => Err(reject(
            NotApplicableReason::TooFewSites,
            "missing leaves".to_owned(),
            0,
            0,
        )),
        Some(base_leaves) if base_leaves.len() < config.min_body_leaves => Err(reject(
            NotApplicableReason::LowRoi,
            format!(
                "body has {} leaves below min_body_leaves {}",
                base_leaves.len(),
                config.min_body_leaves
            ),
            0,
            0,
        )),
        Some(base_leaves)
            if leaf_streams
                .iter()
                .any(|stream| stream.len() != base_leaves.len()) =>
        {
            Err(reject(
                NotApplicableReason::IncompatibleStructure,
                "clone sites differ in token structure and cannot anti-unify".to_owned(),
                0,
                0,
            ))
        }
        Some(_) => Ok(()),
    }
}
