//! Runs Phase 2 Luau task hooks with CPU and wall-time caps.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use kiban_core::{
    error::KibanError,
    luau_api::phase2::{task_resolver_ctx, task_row},
    pack::PackSource,
    plan::{Plan, ResolvedTaskRow},
};
use mlua::{Error as LuaError, Function, Lua, RegistryKey, Table, Value, VmState};

use super::{
    Phase2Budget,
    host::{bind_phase2_globals, strip_phase2_globals},
    verify_no_plan_drift,
};
use crate::sandbox::{CaptureMode, EvaluatedSandbox, evaluate_sandbox};

/// Inputs for Phase 2 `task_queue { resolve = ... }` hooks.
#[derive(Debug)]
pub struct TaskResolverRequest<'a> {
    /// Repo root folder.
    pub repo_root: &'a Path,
    /// Phase 1 plan checked for drift in the worker.
    pub plan: &'a Plan,
    /// Pack source for loading config files.
    pub pack_source: &'a dyn PackSource,
    /// Local task paths passed on `ctx.sources`.
    pub sources: &'a [String],
    /// CPU and wall-time caps.
    pub budget: Phase2Budget,
}

struct SharedResolverBudget {
    cpu_start: Instant,
    wall_deadline: Instant,
    host_wait_nanos: Arc<AtomicU64>,
}

/// Runs each Phase 2 Luau task hook and returns all task rows.
///
/// Re-runs `.kiban/` in Phase 1, checks for drift, and binds Phase 2 host
/// globals only during the hook call.
///
/// # Errors
///
/// Fails with [`KibanError::Operation`] on drift or timeout, or
/// [`KibanError::Luau`] if a hook errors or returns bad rows.
pub fn run_task_queue_resolvers(
    request: &TaskResolverRequest<'_>,
) -> Result<Vec<ResolvedTaskRow>, KibanError> {
    if !request.plan.task_queue.has_resolver {
        return Ok(Vec::new());
    }
    let evaluated = evaluate_sandbox(
        request.repo_root,
        request.pack_source,
        CaptureMode::WithCallbacks,
    )?;
    verify_no_plan_drift(request.plan, &evaluated.plan)?;
    if evaluated.task_resolvers.is_empty() {
        Ok(Vec::new())
    } else {
        let cpu_start = Instant::now();
        let shared_budget = SharedResolverBudget {
            cpu_start,
            wall_deadline: cpu_start + request.budget.wall_timeout,
            host_wait_nanos: Arc::new(AtomicU64::new(0)),
        };

        let mut rows = Vec::new();
        for key in &evaluated.task_resolvers {
            let emitted = invoke_resolver(&evaluated, key, request, &shared_budget)?;
            rows.extend(emitted);
        }
        Ok(rows)
    }
}

fn invoke_resolver(
    evaluated: &EvaluatedSandbox,
    key: &RegistryKey,
    request: &TaskResolverRequest<'_>,
    shared_budget: &SharedResolverBudget,
) -> Result<Vec<ResolvedTaskRow>, KibanError> {
    if Instant::now() > shared_budget.wall_deadline {
        return Err(KibanError::operation(
            "Phase 2 wall-time budget exceeded",
            format!("{} ms", request.budget.wall_timeout.as_millis()),
        ));
    }

    let lua = &evaluated.lua;
    let func: Function = lua
        .registry_value(key)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let ctx = build_resolver_context(lua, request)?;
    let cpu_cap = request.budget.cpu_cap;
    let wall_timeout = request.budget.wall_timeout;
    let cpu_start = shared_budget.cpu_start;
    let deadline = shared_budget.wall_deadline;

    lua.sandbox(false)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let bind_res = bind_phase2_globals(
        lua,
        request.repo_root,
        deadline,
        &shared_budget.host_wait_nanos,
    );
    let reenable_res = lua
        .sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()));
    bind_res?;
    reenable_res?;

    let wait_for_interrupt = Arc::clone(&shared_budget.host_wait_nanos);
    lua.set_interrupt(move |_| {
        let now = Instant::now();
        if now > deadline {
            return Err(LuaError::external(KibanError::operation(
                "Phase 2 wall-time budget exceeded",
                format!("{} ms", wall_timeout.as_millis()),
            )));
        }
        let excluded = Duration::from_nanos(wait_for_interrupt.load(Ordering::Relaxed));
        let vm_elapsed = now
            .saturating_duration_since(cpu_start)
            .saturating_sub(excluded);
        if vm_elapsed > cpu_cap {
            Err(LuaError::external(KibanError::operation(
                "Phase 2 CPU budget exceeded",
                format!("{} ms", cpu_cap.as_millis()),
            )))
        } else {
            Ok(VmState::Continue)
        }
    });

    let call_result = func.call::<Value>(ctx);

    lua.remove_interrupt();
    lua.sandbox(false)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let strip_res = strip_phase2_globals(lua);
    let lock_res = lua
        .sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()));
    strip_res?;
    lock_res?;

    let returned =
        call_result.map_err(|err| KibanError::luau(None, format!("task_queue.resolve: {err}")))?;
    parse_resolver_rows(returned)
        .map_err(|err| KibanError::luau(None, format!("task_queue.resolve: {err}")))
}

fn build_resolver_context(
    lua: &Lua,
    request: &TaskResolverRequest<'_>,
) -> Result<Table, KibanError> {
    let ctx = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    ctx.set(
        task_resolver_ctx::ROOT,
        request.repo_root.display().to_string(),
    )
    .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let sources_tbl = lua
        .create_table_with_capacity(request.sources.len(), 0)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    for (idx, src) in request.sources.iter().enumerate() {
        sources_tbl
            .set(idx + 1, src.as_str())
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
    }
    ctx.set(task_resolver_ctx::SOURCES, sources_tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    Ok(ctx)
}

fn parse_resolver_rows(value: Value) -> mlua::Result<Vec<ResolvedTaskRow>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "mlua::Value has many non-table variants rejected uniformly"
    )]
    match value {
        Value::Nil => Ok(Vec::new()),
        Value::Table(tbl) => {
            let mut rows = Vec::new();
            for item in tbl.sequence_values::<Table>() {
                rows.push(parse_one_row(&item?)?);
            }
            Ok(rows)
        }
        other => Err(LuaError::external(KibanError::invalid_setting(
            "task_queue.resolve return value",
            other.type_name(),
            "array of task row tables",
        ))),
    }
}

fn parse_one_row(tbl: &Table) -> mlua::Result<ResolvedTaskRow> {
    let id = parse_task_id(tbl.get::<Value>(task_row::ID)?)?;
    let status: String = tbl.get(task_row::STATUS)?;
    if status.trim().is_empty() {
        return Err(LuaError::external(KibanError::invalid_option(
            "task_queue.resolve",
            "status",
            "must not be empty",
        )));
    }
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only Value::Nil falls back to acceptance_criteria"
    )]
    let criteria_val = match tbl.get::<Value>(task_row::CRITERIA)? {
        Value::Nil => tbl.get::<Value>(task_row::ACCEPTANCE_CRITERIA)?,
        present => present,
    };
    let criteria_text = read_criteria_text(criteria_val)?;
    let source_path = tbl
        .get::<Option<String>>(task_row::SOURCE)?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "luau-resolver".to_owned());
    let line = tbl
        .get::<Option<i64>>(task_row::LINE)?
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n > 0);
    Ok(ResolvedTaskRow {
        id,
        status: status.trim().to_owned(),
        criteria_text,
        source_path,
        line,
    })
}

fn parse_task_id(val: Value) -> mlua::Result<String> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "mlua::Value has many non-scalar variants rejected uniformly"
    )]
    match val {
        Value::String(text) => {
            let trimmed = text.to_str()?.trim().to_owned();
            if trimmed.is_empty() {
                return Err(LuaError::RuntimeError(
                    "task row `id` must not be empty".to_owned(),
                ));
            }
            Ok(trimmed)
        }
        Value::Integer(num) => Ok(num.to_string()),
        other => Err(LuaError::external(KibanError::invalid_setting(
            "task row id",
            other.type_name(),
            "string or integer",
        ))),
    }
}

fn read_criteria_text(val: Value) -> mlua::Result<String> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "mlua::Value has many non-string/table variants rejected uniformly"
    )]
    match val {
        Value::Nil => Ok(String::new()),
        Value::String(text) => Ok(text.to_str()?.to_owned()),
        Value::Table(list) => {
            let mut lines = Vec::new();
            for entry in list.sequence_values::<String>() {
                lines.push(entry?);
            }
            Ok(lines.join("\n"))
        }
        other => Err(LuaError::external(KibanError::invalid_setting(
            "task row criteria",
            other.type_name(),
            "string, list of strings, or nil",
        ))),
    }
}
