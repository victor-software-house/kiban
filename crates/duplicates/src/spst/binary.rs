//! Binary op order and mirror rules for syntax tree walks.

use blake3::Hasher;
use kiban_syntax::{Node, lang::Language};

use super::{
    SpstToken, collect_spst_tokens_view,
    syntax::{extract_binary_parts, node_bytes},
};
use crate::{config::DuplicateConfig, profile::ProfileView};

enum BinaryNormalization {
    Mirror(&'static [u8]),
    Canonical(&'static [u8]),
    Commutative,
}

fn classify_binary_op(op_str: &str, config: &DuplicateConfig) -> Option<BinaryNormalization> {
    config
        .relational_mirrors
        .iter()
        .find(|(_, mirror)| mirror == op_str)
        .map(|(canon, _)| BinaryNormalization::Mirror(canonical_op_bytes(canon)))
        .or_else(|| {
            config
                .relational_mirrors
                .iter()
                .find(|(canon, _)| canon == op_str)
                .map(|(canon, _)| BinaryNormalization::Canonical(canonical_op_bytes(canon)))
        })
        .or_else(|| {
            config
                .commutative_ops
                .iter()
                .any(|op| op == op_str)
                .then_some(BinaryNormalization::Commutative)
        })
}

pub(super) fn emit_normalized_binary<'a>(
    node: Node<'_>,
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) -> bool {
    let Some((left_node, op_node, right_node, op_raw, op_norm)) = extract_binary_parts(node)
        .and_then(|(l, op, r)| {
            let raw = node_bytes(op, source);
            let op_str = str::from_utf8(raw).ok()?;
            let norm = classify_binary_op(op_str, config)?;
            Some((l, op, r, raw, norm))
        })
    else {
        return false;
    };

    match op_norm {
        BinaryNormalization::Mirror(op_bytes) => {
            emit_relational_pair(
                right_node,
                left_node,
                op_bytes,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                out,
            );
        }
        BinaryNormalization::Canonical(op_bytes) => {
            emit_relational_pair(
                left_node,
                right_node,
                op_bytes,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                out,
            );
        }
        BinaryNormalization::Commutative => {
            let mut lhs = Vec::new();
            let mut rhs = Vec::new();
            collect_spst_tokens_view(
                left_node,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                &mut lhs,
            );
            collect_spst_tokens_view(
                right_node,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                &mut rhs,
            );
            let lhs_key = operand_order_key(&lhs);
            let rhs_key = operand_order_key(&rhs);
            let op_tok = SpstToken::Exact {
                syntax_id: op_node.kind_id(),
                raw: op_raw,
                weight: 1,
            };
            if rhs_key < lhs_key {
                out.extend(rhs);
                out.push(op_tok);
                out.extend(lhs);
            } else {
                out.extend(lhs);
                out.push(op_tok);
                out.extend(rhs);
            }
        }
    }
    true
}

fn canonical_op_bytes(op: &str) -> &'static [u8] {
    match op {
        "<" => b"<",
        "<=" => b"<=",
        ">" => b">",
        ">=" => b">=",
        _ => b"~",
    }
}

fn operand_order_key(tokens: &[SpstToken<'_>]) -> (usize, u64) {
    let mut h = Hasher::new();
    let mut weight = 0usize;
    for tok in tokens {
        weight += tok.weight();
        match *tok {
            SpstToken::Spaced { space, raw: _ } => {
                h.update(&[1u8, space.as_tag()]);
            }
            SpstToken::Literal(_) => {
                h.update(&[2u8]);
            }
            SpstToken::Exact {
                syntax_id,
                raw,
                weight: w,
            } if w > 0 => {
                h.update(&[3u8]);
                h.update(&syntax_id.to_le_bytes());
                h.update(raw);
            }
            SpstToken::Exact {
                syntax_id: _,
                raw: _,
                weight: _,
            } => {}
        }
    }
    let digest = h.finalize();
    let mut out = [0u8; 8];
    if let Some(head) = digest.as_bytes().get(..8) {
        out.copy_from_slice(head);
    }
    (weight, u64::from_le_bytes(out))
}

#[expect(
    clippy::too_many_arguments,
    reason = "forwards SPST walk state without allocating a wrapper struct"
)]
fn emit_relational_pair<'a>(
    first: Node<'_>,
    second: Node<'_>,
    op_bytes: &'static [u8],
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) {
    collect_spst_tokens_view(first, lang, profile, source, config, enclosing_name, out);
    out.push(SpstToken::Exact {
        syntax_id: 0,
        raw: op_bytes,
        weight: 1,
    });
    collect_spst_tokens_view(second, lang, profile, source, config, enclosing_name, out);
}
