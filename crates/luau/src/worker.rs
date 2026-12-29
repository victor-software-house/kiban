//! Parallel Phase 2 Luau worker pool with drift checks and callback budgets.

mod host;
mod proc;
mod task_queue;

use std::{
    cell::RefCell,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use kiban_core::{
    diagnostic::{Diagnostic, Span, sort_diagnostics},
    error::KibanError,
    luau_api::phase2::{check_ctx, diag_input},
    pack::PackSource,
    plan::{Plan, Severity},
};
use mlua::{Error as LuaError, Function, Lua, Table, VmState};

use self::host::{bind_phase2_globals, strip_phase2_globals};
pub use self::task_queue::{TaskResolverRequest, run_task_queue_resolvers};
use crate::sandbox::{CaptureMode, EvaluatedSandbox, evaluate_sandbox};

const DEFAULT_PHASE2_CPU_CAP: Duration = Duration::from_secs(2);
const DEFAULT_PHASE2_WALL_TIMEOUT: Duration = Duration::from_secs(20);

/// Execution limits applied to each Phase 2 Luau check callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phase2Budget {
    /// Maximum Luau runtime execution time per callback (default `2 s`).
    pub cpu_cap: Duration,
    /// Maximum wall-clock time per spawned child process (default `20 s`).
    pub wall_timeout: Duration,
}

impl Default for Phase2Budget {
    fn default() -> Self {
        Self {
            cpu_cap: DEFAULT_PHASE2_CPU_CAP,
            wall_timeout: DEFAULT_PHASE2_WALL_TIMEOUT,
        }
    }
}

/// Inputs for running custom Phase 2 Luau check callbacks.
#[derive(Debug)]
pub struct LuauCheckRequest<'a> {
    /// Repository root directory.
    pub repo_root: &'a Path,
    /// Phase 1 plan validated against each worker's re-evaluation.
    pub plan: &'a Plan,
    /// Pack source used when re-evaluating config chunks.
    pub pack_source: &'a dyn PackSource,
    /// Ordered check IDs whose `run` callbacks should execute.
    pub check_ids: &'a [String],
    /// Repository-relative paths available to callbacks in `ctx.files`.
    pub repo_files: &'a [String],
    /// CPU and subprocess wall-time caps.
    pub budget: Phase2Budget,
}

/// Executes custom Luau check callbacks across parallel worker threads.
///
/// Each worker re-runs `.kiban/` chunks under the Phase 1 sandbox. It aborts
/// if registered check or rule IDs drift from `request.plan`, and exposes
/// Phase 2 globals only during callbacks.
///
/// # Errors
///
/// Fails with [`KibanError::Eval`] on plan drift, or [`KibanError::Luau`] if a
/// callback errors or exceeds its CPU cap.
pub fn run_luau_checks(request: &LuauCheckRequest<'_>) -> Result<Vec<Diagnostic>, KibanError> {
    if request.check_ids.is_empty() {
        return Ok(Vec::new());
    }

    let max_threads = thread::available_parallelism().map_or(1, usize::from);
    let worker_count = request.check_ids.len().min(max_threads).max(1);
    let next_index = AtomicUsize::new(0);

    let mut all_diagnostics = Vec::new();
    let per_worker: Vec<Result<Vec<Diagnostic>, KibanError>> = if worker_count == 1 {
        vec![run_worker(request, &next_index)]
    } else {
        thread::scope(|scope| {
            let handles: Vec<_> = (0..worker_count)
                .map(|_| scope.spawn(|| run_worker(request, &next_index)))
                .collect();
            let mut results = Vec::with_capacity(handles.len());
            for handle in handles {
                let res = handle
                    .join()
                    .unwrap_or_else(|_| Err(KibanError::Eval("Luau worker thread failed".into())));
                results.push(res);
            }
            results
        })
    };

    for result in per_worker {
        all_diagnostics.extend(result?);
    }

    sort_diagnostics(&mut all_diagnostics);
    Ok(all_diagnostics)
}

fn run_worker(
    request: &LuauCheckRequest<'_>,
    next_index: &AtomicUsize,
) -> Result<Vec<Diagnostic>, KibanError> {
    let evaluated = evaluate_sandbox(
        request.repo_root,
        request.pack_source,
        CaptureMode::WithCallbacks,
    )?;
    verify_no_plan_drift(request.plan, &evaluated.plan)?;

    let mut worker_diags = Vec::new();
    loop {
        let idx = next_index.fetch_add(1, Ordering::Relaxed);
        let Some(check_id) = request.check_ids.get(idx) else {
            break;
        };
        let emitted = invoke_check_callback(&evaluated, check_id, request)?;
        worker_diags.extend(emitted);
    }
    Ok(worker_diags)
}

pub(super) fn verify_no_plan_drift(expected: &Plan, actual: &Plan) -> Result<(), KibanError> {
    let expected_checks: Vec<&str> = expected.checks.iter().map(|c| c.id.as_str()).collect();
    let actual_checks: Vec<&str> = actual.checks.iter().map(|c| c.id.as_str()).collect();
    let expected_rules: Vec<&str> = expected.rules.iter().map(|r| r.id.as_str()).collect();
    let actual_rules: Vec<&str> = actual.rules.iter().map(|r| r.id.as_str()).collect();
    match (
        expected_checks == actual_checks,
        expected_rules == actual_rules,
    ) {
        (false, _) => Err(KibanError::operation(
            "Phase 2 Plan drift detected",
            format!("check IDs changed from {expected_checks:?} to {actual_checks:?}"),
        )),
        (true, false) => Err(KibanError::operation(
            "Phase 2 Plan drift detected",
            format!("rule IDs changed from {expected_rules:?} to {actual_rules:?}"),
        )),
        (true, true) => Ok(()),
    }
}

fn invoke_check_callback(
    evaluated: &EvaluatedSandbox,
    check_id: &str,
    request: &LuauCheckRequest<'_>,
) -> Result<Vec<Diagnostic>, KibanError> {
    let Some(run_key) = evaluated
        .check_callbacks
        .get(check_id)
        .and_then(|cb| cb.run.as_ref())
    else {
        return Ok(Vec::new());
    };

    let lua = &evaluated.lua;
    let func: Function = lua
        .registry_value(run_key)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let collected = Rc::new(RefCell::new(Vec::new()));
    let ctx = build_callback_context(lua, check_id, request, &collected)?;
    let host_wait_nanos = Arc::new(AtomicU64::new(0));
    let cpu_cap = request.budget.cpu_cap;
    let wall_timeout = request.budget.wall_timeout;
    let cpu_start = Instant::now();
    let deadline = cpu_start + wall_timeout;

    lua.sandbox(false)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let bind_res = bind_phase2_globals(lua, request.repo_root, deadline, &host_wait_nanos);
    let reenable_res = lua
        .sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()));
    bind_res?;
    reenable_res?;

    let wait_for_interrupt = Arc::clone(&host_wait_nanos);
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

    let call_result = func.call::<()>(ctx);

    lua.remove_interrupt();
    lua.sandbox(false)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    let strip_res = strip_phase2_globals(lua);
    let lock_res = lua
        .sandbox(true)
        .map_err(|err| KibanError::luau(None, err.to_string()));
    strip_res?;
    lock_res?;

    call_result.map_err(|err| KibanError::luau(None, format!("check {check_id:?}: {err}")))?;
    let out = collected.borrow().clone();
    Ok(out)
}

fn build_callback_context(
    lua: &Lua,
    check_id: &str,
    request: &LuauCheckRequest<'_>,
    collected: &Rc<RefCell<Vec<Diagnostic>>>,
) -> Result<Table, KibanError> {
    let ctx = lua
        .create_table()
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    ctx.set(check_ctx::ROOT, request.repo_root.display().to_string())
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    ctx.set(check_ctx::CHECK_ID, check_id)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let files_tbl = lua
        .create_table_with_capacity(request.repo_files.len(), 0)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    for (idx, rel) in request.repo_files.iter().enumerate() {
        files_tbl
            .set(idx + 1, rel.as_str())
            .map_err(|err| KibanError::luau(None, err.to_string()))?;
    }
    ctx.set(check_ctx::FILES, files_tbl)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    let out_ref = Rc::clone(collected);
    let default_rule = check_id.to_owned();
    let report_fn = lua
        .create_function(move |_, tbl: Table| {
            let path: String = tbl.get(diag_input::PATH)?;
            let message: String = tbl.get(diag_input::MESSAGE)?;
            let line = tbl
                .get::<Option<usize>>(diag_input::LINE)?
                .unwrap_or(1)
                .max(1);
            let col = tbl
                .get::<Option<usize>>(diag_input::COL)?
                .unwrap_or(1)
                .max(1);
            let end_line = tbl
                .get::<Option<usize>>(diag_input::END_LINE)?
                .unwrap_or(line)
                .max(line);
            let end_col = tbl
                .get::<Option<usize>>(diag_input::END_COL)?
                .unwrap_or(col)
                .max(1);
            let severity = match tbl.get::<Option<String>>(diag_input::SEVERITY)? {
                Some(raw) => {
                    Severity::parse(&raw).map_err(|err| LuaError::RuntimeError(err.to_string()))?
                }
                None => Severity::Error,
            };
            let rule_id = tbl
                .get::<Option<String>>(diag_input::RULE_ID)?
                .unwrap_or_else(|| default_rule.clone());
            let note: Option<String> = tbl.get(diag_input::NOTE)?;
            out_ref.borrow_mut().push(Diagnostic {
                rule_id,
                path,
                span: Span {
                    line,
                    column: col,
                    end_line,
                    end_column: end_col,
                    byte_start: 0,
                    byte_end: 0,
                },
                severity,
                message,
                note,
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
            Ok(())
        })
        .map_err(|err| KibanError::luau(None, err.to_string()))?;
    ctx.set(check_ctx::REPORT, report_fn)
        .map_err(|err| KibanError::luau(None, err.to_string()))?;

    Ok(ctx)
}
