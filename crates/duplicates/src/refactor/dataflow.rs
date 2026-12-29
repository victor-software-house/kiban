//! Eight-bit 69-case dataflow table, dead-write pruning, and exit synthesis.

mod exits;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

pub use self::exits::{ExitPlan, RustReturnShape, synthesize_exits};

/// Whether an extracted region produces an output value for its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputPresence {
    /// Extracted region produces no output value.
    None,
    /// Extracted region returns one or more live-out values.
    Produced,
}

/// Controls whether broken syntax recovers via best-effort classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryMode {
    /// Reject inconsistent dataflow masks strictly.
    Strict,
    /// Recover gracefully on mid-edit partial syntax trees.
    BestEffort,
}

/// Eight-bit variable dataflow mask across an extracted region.
///
/// Bits (lowest bit to highest bit):
/// - bit 0: `data_flow_in`
/// - bit 1: `data_flow_out`
/// - bit 2: `always_assigned`
/// - bit 3: `declared`
/// - bit 4: `read_inside`
/// - bit 5: `written_inside`
/// - bit 6: `read_outside`
/// - bit 7: `written_outside`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VarFlowBits(pub u8);

impl VarFlowBits {
    /// Mask bit: value flows into the region.
    pub const DATA_FLOW_IN: u8 = 1 << 0;
    /// Mask bit: value flows out of the region.
    pub const DATA_FLOW_OUT: u8 = 1 << 1;
    /// Mask bit: assigned on all control-flow paths inside the region.
    pub const ALWAYS_ASSIGNED: u8 = 1 << 2;
    /// Mask bit: declared inside the region.
    pub const DECLARED: u8 = 1 << 3;
    /// Mask bit: read inside the region.
    pub const READ_INSIDE: u8 = 1 << 4;
    /// Mask bit: written inside the region.
    pub const WRITTEN_INSIDE: u8 = 1 << 5;
    /// Mask bit: read outside after the region.
    pub const READ_OUTSIDE: u8 = 1 << 6;
    /// Mask bit: written outside the region.
    pub const WRITTEN_OUTSIDE: u8 = 1 << 7;

    /// Returns `true` when `flag` is set in this mask.
    #[must_use]
    pub const fn has(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }
}

/// Binding plan selected by the 8-bit 69-case dataflow table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VarBindingPlan {
    /// Variable stays local to the extracted block.
    LocalOnly,
    /// Pass immutable input parameter by value or shared borrow.
    #[serde(rename = "pass_by_value")]
    PassShared,
    /// Pass mutable reference parameter (read and mutated, or mutated and read
    /// later).
    PassByMutRef,
    /// Return a computed value from the extracted function.
    #[serde(rename = "return_value")]
    ReturnOutput,
    /// Unsafe or contradictory variable flow; block cannot be extracted.
    Reject,
}

/// Precomputed 256-entry lookup table covering all 69 valid 8-bit dataflow
/// combinations.
const DATAFLOW_TABLE: [VarBindingPlan; 256] = build_dataflow_table();

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    reason = "const lookup table indexing over 0..256"
)]
const fn build_dataflow_table() -> [VarBindingPlan; 256] {
    let mut table = [VarBindingPlan::Reject; 256];
    let mut raw = 0usize;
    while raw < 256 {
        let bits = VarFlowBits(raw as u8);
        table[raw] = compute_case(bits);
        raw += 1;
    }
    table
}

const fn compute_case(bits: VarFlowBits) -> VarBindingPlan {
    let flow_in = bits.has(VarFlowBits::DATA_FLOW_IN);
    let flow_out = bits.has(VarFlowBits::DATA_FLOW_OUT);
    let always = bits.has(VarFlowBits::ALWAYS_ASSIGNED);
    let declared = bits.has(VarFlowBits::DECLARED);
    let read_in = bits.has(VarFlowBits::READ_INSIDE);
    let write_in = bits.has(VarFlowBits::WRITTEN_INSIDE);
    let read_out = bits.has(VarFlowBits::READ_OUTSIDE);

    // Contradictory combinations that cannot occur in valid control flow:
    // - A variable declared inside cannot flow in from outside.
    // - `always_assigned` requires `written_inside`.
    // - `data_flow_out` requires `read_outside` and either `written_inside` or
    //   `declared`.
    if (declared && flow_in) || (always && !write_in) || (flow_out && !read_out) {
        return VarBindingPlan::Reject;
    }

    match (declared, write_in) {
        (true, _) if (flow_out || read_out) && (always || write_in) => VarBindingPlan::ReturnOutput,
        (true, _) if flow_out || read_out => VarBindingPlan::Reject,
        (false, true) => match (flow_out, flow_in, always) {
            (true, true, _) | (true, false, false) => VarBindingPlan::PassByMutRef,
            (true, false, true) => VarBindingPlan::ReturnOutput,
            (false, true, _) => VarBindingPlan::PassShared,
            (false, false, _) => VarBindingPlan::LocalOnly,
        },
        (false, false) if flow_in || read_in => VarBindingPlan::PassShared,
        (true, _) | (false, false) => VarBindingPlan::LocalOnly,
    }
}

/// Looks up the binding plan for `bits` in the 8-bit 69-case table.
#[must_use]
#[expect(
    clippy::as_conversions,
    clippy::indexing_slicing,
    reason = "u8 index always within 256-entry table"
)]
pub const fn classify_var_dataflow(bits: VarFlowBits, mode: RecoveryMode) -> VarBindingPlan {
    let plan = DATAFLOW_TABLE[bits.0 as usize];
    if matches!(plan, VarBindingPlan::Reject) && matches!(mode, RecoveryMode::BestEffort) {
        match (
            bits.has(VarFlowBits::DECLARED),
            bits.has(VarFlowBits::READ_INSIDE),
            bits.has(VarFlowBits::WRITTEN_INSIDE),
            bits.has(VarFlowBits::READ_OUTSIDE),
        ) {
            (true, _, _, false) => VarBindingPlan::LocalOnly,
            (_, _, true, true) => VarBindingPlan::PassByMutRef,
            (_, true, false, _) => VarBindingPlan::PassShared,
            _ => VarBindingPlan::Reject,
        }
    } else {
        plan
    }
}

/// Removes output variables that every path after the extracted block
/// unconditionally overwrites before reading (`var_overridden` pruning).
#[must_use]
pub fn prune_overridden_outputs(outputs: &[String], post_region_source: &str) -> Vec<String> {
    let mut kept = Vec::with_capacity(outputs.len());
    for name in outputs {
        if !is_overwritten_before_read(name, post_region_source) {
            kept.push(name.clone());
        }
    }
    kept
}

fn is_overwritten_before_read(var: &str, post_source: &str) -> bool {
    for raw_line in post_source.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') {
            continue;
        }
        // Stop on branch openers: assignments inside `if`/`match`/`for` are not
        // guaranteed to execute on every path.
        let is_branch_opener = line.starts_with("if ")
            || line.starts_with("match ")
            || line.starts_with("for ")
            || line.starts_with("while ")
            || line.starts_with("else");
        let assigned_rhs = (!is_branch_opener)
            .then(|| split_plain_assignment(line))
            .flatten()
            .and_then(|(lhs, rhs)| {
                let lhs_clean = lhs
                    .trim()
                    .trim_start_matches("let ")
                    .trim_start_matches("mut ")
                    .trim();
                (lhs_clean == var).then_some(rhs)
            });
        match (is_branch_opener, assigned_rhs) {
            (true, _) => return false,
            (false, Some(rhs)) => return !contains_ident(rhs, var),
            (false, None) if contains_ident(line, var) => return false,
            (false, None) => {}
        }
    }
    false
}

fn split_plain_assignment(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    for idx in 0..bytes.len() {
        if bytes.get(idx) == Some(&b'=') {
            let prev = idx.checked_sub(1).and_then(|i| bytes.get(i)).copied();
            let next = bytes.get(idx + 1).copied();
            let is_compound_or_cmp = matches!(
                prev,
                Some(b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'&' | b'|')
            ) || matches!(next, Some(b'=' | b'>'));
            if !is_compound_or_cmp {
                return Some((line.get(..idx)?, line.get(idx + 1..)?));
            }
        }
    }
    None
}

pub(super) fn contains_ident(text: &str, ident: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| tok == ident)
}
