//! Thread-local pooled structural template matcher and pure sandboxed Luau
//! hooks (`where_fn` and `transform`).

#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use kiban_core::error::KibanError;
use kiban_syntax::{Node, Tree};
use mlua::{Error as LuaError, Function, Lua, Table, Value, VmState};
use serde::Serialize;

const LUAU_SANDBOX_MEMORY_LIMIT_BYTES: usize = 8 * 1024 * 1024;

use crate::{
    config::{StmConfig, VariadicBounds},
    template::{CompiledTemplate, PatternNode, is_list_punctuation},
};

/// Captured span for a single or variadic metavariable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CaptureSpan {
    /// Start byte offset in source.
    pub byte_start: usize,
    /// End byte offset in source.
    pub byte_end: usize,
    /// Raw UTF-8 slice captured from source.
    pub text: String,
    /// True when this binding came from a variadic list slot.
    pub is_variadic: bool,
    /// Individual element texts for variadic list slots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<String>,
}

/// One structural template match in a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchResult {
    /// Match start byte offset.
    pub byte_start: usize,
    /// Match end byte offset.
    pub byte_end: usize,
    /// 1-based start line.
    pub line: usize,
    /// 1-based start column.
    pub column: usize,
    /// Bound metavariables keyed by slot name.
    pub captures: BTreeMap<String, CaptureSpan>,
}

impl MatchResult {
    /// Returns the half-open byte range of this match in source.
    #[must_use]
    pub const fn byte_range(&self) -> Range<usize> {
        self.byte_start..self.byte_end
    }
}

/// Summary returned by [`find_matches_with_hooks`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MatchSearchReport {
    /// Matched spans in source order.
    pub matches: Vec<MatchResult>,
    /// True when any variadic match hit `max_backtrack_steps`.
    pub backtrack_budget_exceeded: bool,
}

#[derive(Default)]
struct MatchScratch {
    bindings: Vec<(String, CaptureSpan)>,
    steps: usize,
    budget_exceeded: bool,
}

thread_local! {
    static SCRATCH_POOL: RefCell<MatchScratch> = RefCell::new(MatchScratch::default());
}

/// Finds all matches of `template` in `tree` using thread-local pooled scratch
/// tables for lock-free Rayon and LSP execution.
#[must_use]
pub fn find_matches(
    template: &CompiledTemplate,
    tree: &Tree,
    source: &str,
    config: &StmConfig,
) -> MatchSearchReport {
    let mut report = MatchSearchReport::default();
    let source_bytes = source.as_bytes();
    let mut cursor = tree.walk();

    SCRATCH_POOL.with(|cell| {
        let mut scratch = cell.borrow_mut();
        scratch.budget_exceeded = false;

        loop {
            let node = cursor.node();
            scratch.bindings.clear();
            scratch.steps = 0;

            if match_node(
                &template.root,
                node,
                source_bytes,
                config.max_backtrack_steps,
                &mut scratch,
            ) {
                let mut captures = BTreeMap::new();
                for (name, span) in scratch.bindings.drain(..) {
                    captures.insert(name, span);
                }
                let start_pos = node.start_position();
                report.matches.push(MatchResult {
                    byte_start: node.start_byte(),
                    byte_end: node.end_byte(),
                    line: start_pos.row + 1,
                    column: start_pos.column + 1,
                    captures,
                });
            }

            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    report.backtrack_budget_exceeded = scratch.budget_exceeded;
                    return;
                }
            }
        }
    });

    report
}

/// Finds matches and filters them with an optional pure sandboxed Luau
/// `where_fn` expression (receiving `captures`).
///
/// # Errors
///
/// Fails with [`KibanError`] when the Luau predicate fails, hits its CPU
/// budget, or tries to access stripped I/O globals.
pub fn find_matches_with_hooks(
    template: &CompiledTemplate,
    tree: &Tree,
    source: &str,
    config: &StmConfig,
    where_luau: Option<&str>,
) -> Result<MatchSearchReport, KibanError> {
    let mut report = find_matches(template, tree, source, config);
    if let Some(predicate) = where_luau
        && !report.matches.is_empty()
    {
        let (lua, deadline) = new_pure_sandbox(config.luau_predicate_timeout_ms)?;
        let func = compile_luau_chunk(&lua, predicate, "@stm_where")?;
        let mut kept = Vec::with_capacity(report.matches.len());
        for matched in report.matches {
            let env = new_match_env(&lua, &matched.captures)?;
            func.set_environment(env)
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
            deadline.set(Instant::now());
            let val: Value = func
                .call(())
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
            if is_truthy(&val) {
                kept.push(matched);
            }
        }
        report.matches = kept;
    }
    Ok(report)
}

/// Evaluates a pure sandboxed Luau boolean predicate with `captures` in scope.
///
/// # Errors
///
/// Returns [`KibanError`] on syntax error, runtime error, blocked I/O access,
/// memory limit exceeded, or CPU timeout.
pub fn eval_luau_predicate(
    luau_expr: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    timeout_ms: u64,
) -> Result<bool, KibanError> {
    let (lua, deadline) = new_pure_sandbox(timeout_ms)?;
    let func = compile_luau_chunk(&lua, luau_expr, "@stm_where")?;
    let env = new_match_env(&lua, captures)?;
    func.set_environment(env)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    deadline.set(Instant::now());
    let val: Value = func
        .call(())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    Ok(is_truthy(&val))
}

/// Evaluates a pure sandboxed Luau transform returning replacement text.
///
/// # Errors
///
/// Returns [`KibanError`] when evaluation fails, times out, or returns a
/// non-string value.
pub fn eval_luau_transform(
    luau_body: &str,
    captures: &BTreeMap<String, CaptureSpan>,
    timeout_ms: u64,
) -> Result<String, KibanError> {
    let (lua, deadline) = new_pure_sandbox(timeout_ms)?;
    let func = compile_luau_chunk(&lua, luau_body, "@stm_transform")?;
    let env = new_match_env(&lua, captures)?;
    func.set_environment(env)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    deadline.set(Instant::now());
    let val: Value = func
        .call(())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    match val {
        Value::String(s) => s
            .to_str()
            .map(|borrowed| borrowed.to_owned())
            .map_err(|err| KibanError::luau(None, err.to_string())),
        other @ (Value::Nil
        | Value::Boolean(_)
        | Value::LightUserData(_)
        | Value::Integer(_)
        | Value::Number(_)
        | Value::Vector(_)
        | Value::Table(_)
        | Value::Function(_)
        | Value::Thread(_)
        | Value::UserData(_)
        | Value::Buffer(_)
        | Value::Error(_)
        | Value::Other(_)) => Err(KibanError::luau(
            None,
            format!(
                "stm transform must return a string, got {}",
                other.type_name()
            ),
        )),
    }
}

fn compile_luau_chunk(lua: &Lua, body: &str, name: &str) -> Result<Function, KibanError> {
    let trimmed = body.trim();
    if let Ok(expr_fn) = lua
        .load(format!("return ({trimmed})"))
        .set_name(name)
        .into_function()
    {
        return Ok(expr_fn);
    }
    lua.load(trimmed)
        .set_name(name)
        .into_function()
        .map_err(|err| KibanError::luau(None, err.to_string()))
}

const fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Boolean(flag) => *flag,
        Value::Nil => false,
        Value::LightUserData(_)
        | Value::Integer(_)
        | Value::Number(_)
        | Value::Vector(_)
        | Value::String(_)
        | Value::Table(_)
        | Value::Function(_)
        | Value::Thread(_)
        | Value::UserData(_)
        | Value::Buffer(_)
        | Value::Error(_)
        | Value::Other(_) => true,
    }
}

fn new_pure_sandbox(timeout_ms: u64) -> Result<(Lua, Rc<Cell<Instant>>), KibanError> {
    let lua = Lua::new();
    let _ = lua
        .set_memory_limit(LUAU_SANDBOX_MEMORY_LIMIT_BYTES)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let globals = lua.globals();
    for blocked in [
        "os",
        "io",
        "dofile",
        "loadfile",
        "collectgarbage",
        "require",
    ] {
        globals
            .set(blocked, Value::Nil)
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
    }
    lua.sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let limit = Duration::from_millis(timeout_ms.max(1));
    let start = Rc::new(Cell::new(Instant::now()));
    let timer = Rc::clone(&start);
    lua.set_interrupt(move |_| {
        if timer.get().elapsed() > limit {
            Err(LuaError::external(KibanError::operation(
                "stm Luau hook",
                format!("CPU timeout exceeded ({timeout_ms} ms)"),
            )))
        } else {
            Ok(VmState::Continue)
        }
    });
    Ok((lua, start))
}

fn new_match_env(lua: &Lua, captures: &BTreeMap<String, CaptureSpan>) -> Result<Table, KibanError> {
    let env = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let mt = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    mt.set("__index", lua.globals())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    mt.set("__metatable", false)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    env.set_metatable(Some(mt))
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let tbl = build_captures_table(lua, captures)?;
    env.set("captures", tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    Ok(env)
}

fn build_captures_table(
    lua: &Lua,
    captures: &BTreeMap<String, CaptureSpan>,
) -> Result<Table, KibanError> {
    let tbl: Table = lua
        .create_table_with_capacity(0, captures.len())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    for (name, span) in captures {
        if span.is_variadic {
            let seq = lua
                .create_table_with_capacity(span.elements.len(), 0)
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
            for (idx, element) in span.elements.iter().enumerate() {
                seq.set(idx + 1, element.as_str())
                    .map_err(|err| KibanError::luau(None, err.to_string()))?;
            }
            tbl.set(name.as_str(), seq)
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
        } else {
            tbl.set(name.as_str(), span.text.as_str())
                .map_err(|err| KibanError::luau(None, err.to_string()))?;
        }
    }
    Ok(tbl)
}

fn match_node(
    pattern: &PatternNode,
    node: Node<'_>,
    source: &[u8],
    max_steps: usize,
    scratch: &mut MatchScratch,
) -> bool {
    match pattern {
        PatternNode::Wildcard => true,
        PatternNode::SingleSlot { name } => bind_or_verify_single(name, node, source, scratch),
        PatternNode::VariadicSlot { name, bounds } => {
            if bounds.min_occurs <= 1 && bounds.max_occurs.is_none_or(|m| m >= 1) {
                let text = node_text(node, source);
                scratch.bindings.push((
                    name.clone(),
                    CaptureSpan {
                        byte_start: node.start_byte(),
                        byte_end: node.end_byte(),
                        text: text.clone(),
                        is_variadic: true,
                        elements: vec![text],
                    },
                ));
                true
            } else {
                false
            }
        }
        PatternNode::Literal { node_name, text } => {
            node.kind() == *node_name && node_text(node, source) == *text
        }
        PatternNode::Branch {
            node_name,
            children,
        } => {
            if node.kind() != *node_name {
                return false;
            }
            let actual = collect_non_punct_children(node, source);
            match_sequence(children, &actual, source, max_steps, scratch)
        }
    }
}

fn match_sequence(
    patterns: &[PatternNode],
    nodes: &[Node<'_>],
    source: &[u8],
    max_steps: usize,
    scratch: &mut MatchScratch,
) -> bool {
    scratch.steps += 1;
    if scratch.steps > max_steps {
        scratch.budget_exceeded = true;
        return false;
    }

    match patterns.split_first() {
        None => nodes.is_empty(),
        Some((first_pat, rest_pats)) => {
            if let PatternNode::VariadicSlot { name, bounds } = first_pat {
                match_variadic_slot(name, *bounds, rest_pats, nodes, source, max_steps, scratch)
            } else {
                nodes.split_first().is_some_and(|(first_node, rest_nodes)| {
                    let saved_len = scratch.bindings.len();
                    let matched = match_node(first_pat, *first_node, source, max_steps, scratch)
                        && match_sequence(rest_pats, rest_nodes, source, max_steps, scratch);
                    if !matched {
                        scratch.bindings.truncate(saved_len);
                    }
                    matched
                })
            }
        }
    }
}

fn match_variadic_slot(
    name: &str,
    bounds: VariadicBounds,
    rest_pats: &[PatternNode],
    nodes: &[Node<'_>],
    source: &[u8],
    max_steps: usize,
    scratch: &mut MatchScratch,
) -> bool {
    let min_take = bounds.min_occurs;
    let max_take = bounds
        .max_occurs
        .map_or(nodes.len(), |m| m.min(nodes.len()));
    if min_take > max_take {
        return false;
    }

    let try_take = |take: usize, scratch: &mut MatchScratch| -> bool {
        let saved_len = scratch.bindings.len();
        let slice = nodes.get(..take).unwrap_or(&[]);
        let rest_nodes = nodes.get(take..).unwrap_or(&[]);
        let elements: Vec<String> = slice.iter().map(|n| node_text(*n, source)).collect();
        let (byte_start, byte_end, text) =
            if let (Some(first), Some(last)) = (slice.first(), slice.last()) {
                let full = source
                    .get(first.start_byte()..last.end_byte())
                    .and_then(|b| str::from_utf8(b).ok())
                    .unwrap_or("")
                    .to_owned();
                (first.start_byte(), last.end_byte(), full)
            } else {
                (0, 0, String::new())
            };
        scratch.bindings.push((
            name.to_owned(),
            CaptureSpan {
                byte_start,
                byte_end,
                text,
                is_variadic: true,
                elements,
            },
        ));
        if match_sequence(rest_pats, rest_nodes, source, max_steps, scratch) {
            return true;
        }
        scratch.bindings.truncate(saved_len);
        false
    };

    let mut step_take = |take: usize| -> Option<bool> {
        if scratch.steps > max_steps {
            scratch.budget_exceeded = true;
            Some(false)
        } else {
            try_take(take, scratch).then_some(true)
        }
    };
    if bounds.greedy {
        (min_take..=max_take)
            .rev()
            .find_map(&mut step_take)
            .unwrap_or(false)
    } else {
        (min_take..=max_take)
            .find_map(&mut step_take)
            .unwrap_or(false)
    }
}

fn bind_or_verify_single(
    name: &str,
    node: Node<'_>,
    source: &[u8],
    scratch: &mut MatchScratch,
) -> bool {
    let text = node_text(node, source);
    if let Some((_, existing)) = scratch.bindings.iter().find(|(k, _)| k == name) {
        return normalize_ws(&existing.text) == normalize_ws(&text);
    }
    scratch.bindings.push((
        name.to_owned(),
        CaptureSpan {
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            text,
            is_variadic: false,
            elements: Vec::new(),
        },
    ));
    true
}

fn collect_non_punct_children<'a>(node: Node<'a>, source: &[u8]) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.is_extra() {
            continue;
        }
        let raw = node_text(child, source);
        if !child.is_named() && is_list_punctuation(&raw) {
            continue;
        }
        out.push(child);
    }
    out
}

fn node_text(node: Node<'_>, source: &[u8]) -> String {
    source
        .get(node.start_byte()..node.end_byte())
        .and_then(|b| str::from_utf8(b).ok())
        .unwrap_or("")
        .to_owned()
}

fn normalize_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}
