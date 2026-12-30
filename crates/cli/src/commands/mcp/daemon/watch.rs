//! File watcher and memory trim loop backed by `kiban_core::daemon_os::Poller`.

use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Read as _, Write as _},
    os::{fd::AsFd as _, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread::{Builder as ThreadBuilder, JoinHandle},
    time::Duration,
};

use kiban_core::daemon_os::{
    Event, EventKind, Interest, MemoryPressureLevel, Poller, Token, WatchId, WatchOptions,
    reclaim_memory,
};

use crate::commands::mcp::{
    cache::{ConfigChange, PressureAction, WatchCoverage, WatchTargets, WorkspaceCacheStore},
    callers::DriftCallSiteCache,
};

const WAKE_TOKEN: Token = Token::new(1);
const PRESSURE_TOKEN: Token = Token::new(2);
const FIRST_WATCH_TOKEN: u64 = 10;
const WATCH_DEBOUNCE_MS: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PressureReclaim {
    Enabled,
    Disabled,
}

#[derive(Debug)]
enum WatchCommand {
    SyncWorkspace {
        root: PathBuf,
        targets: WatchTargets,
    },
    UnwatchRoots(Vec<PathBuf>),
    Stop,
}

struct RegisteredWatch {
    root: PathBuf,
    watch_id: WatchId,
    change: ConfigChange,
}

/// Watches repo files and OS memory pressure with no idle CPU use.
#[derive(Debug)]
pub(in crate::commands::mcp) struct WorkspaceWatcher {
    commands: Arc<Mutex<VecDeque<WatchCommand>>>,
    wake_write: Arc<Mutex<UnixStream>>,
    thread: Option<JoinHandle<()>>,
}

impl WorkspaceWatcher {
    pub(super) fn spawn(
        cache: Arc<WorkspaceCacheStore>,
        call_sites: Arc<DriftCallSiteCache>,
        max_watched_paths: usize,
        reclaim: PressureReclaim,
        idle_ttl: Duration,
    ) -> io::Result<Self> {
        let (wake_read, wake_write) = UnixStream::pair()?;
        wake_read.set_nonblocking(true)?;
        wake_write.set_nonblocking(true)?;
        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let wake_write = Arc::new(Mutex::new(wake_write));
        let worker_cmds = Arc::clone(&commands);
        let worker_wake = Arc::clone(&wake_write);

        let handle = ThreadBuilder::new()
            .name("kiban-mcp-watch".to_owned())
            .spawn(move || {
                let mut state = WatcherLoop::new(
                    cache,
                    call_sites,
                    worker_cmds,
                    worker_wake,
                    max_watched_paths,
                    idle_ttl,
                );
                state.run(wake_read, reclaim);
            })?;

        Ok(Self {
            commands,
            wake_write,
            thread: Some(handle),
        })
    }

    pub(in crate::commands::mcp) fn sync_workspace(&self, root: PathBuf, targets: WatchTargets) {
        enqueue_command(
            &self.commands,
            &self.wake_write,
            WatchCommand::SyncWorkspace { root, targets },
        );
    }

    pub(in crate::commands::mcp) fn unwatch_roots(&self, roots: Vec<PathBuf>) {
        if !roots.is_empty() {
            enqueue_command(
                &self.commands,
                &self.wake_write,
                WatchCommand::UnwatchRoots(roots),
            );
        }
    }
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        enqueue_command(&self.commands, &self.wake_write, WatchCommand::Stop);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn enqueue_command(
    commands: &Mutex<VecDeque<WatchCommand>>,
    wake_write: &Mutex<UnixStream>,
    cmd: WatchCommand,
) {
    commands
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(cmd);
    let mut pipe = wake_write.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = pipe.write(&[1u8]);
}

struct WatcherLoop {
    cache: Arc<WorkspaceCacheStore>,
    call_sites: Arc<DriftCallSiteCache>,
    commands: Arc<Mutex<VecDeque<WatchCommand>>>,
    wake_write: Arc<Mutex<UnixStream>>,
    max_watched_paths: usize,
    idle_ttl: Duration,
    next_token: u64,
    by_token: BTreeMap<Token, RegisteredWatch>,
    by_root: BTreeMap<PathBuf, Vec<Token>>,
}

impl WatcherLoop {
    const fn new(
        cache: Arc<WorkspaceCacheStore>,
        call_sites: Arc<DriftCallSiteCache>,
        commands: Arc<Mutex<VecDeque<WatchCommand>>>,
        wake_write: Arc<Mutex<UnixStream>>,
        max_watched_paths: usize,
        idle_ttl: Duration,
    ) -> Self {
        Self {
            cache,
            call_sites,
            commands,
            wake_write,
            max_watched_paths,
            idle_ttl,
            next_token: FIRST_WATCH_TOKEN,
            by_token: BTreeMap::new(),
            by_root: BTreeMap::new(),
        }
    }

    fn run(&mut self, mut wake_read: UnixStream, reclaim: PressureReclaim) {
        let Some(mut poller) = Poller::new().ok().and_then(|mut poller| {
            poller
                .register(wake_read.as_fd(), WAKE_TOKEN, Interest::READ)
                .ok()
                .map(|()| poller)
        }) else {
            return;
        };
        if reclaim == PressureReclaim::Enabled {
            let _ = poller.watch_memory_pressure(PRESSURE_TOKEN);
            let cache_cb = Arc::clone(&self.cache);
            let calls_cb = Arc::clone(&self.call_sites);
            let cmds_cb = Arc::clone(&self.commands);
            let wake_cb = Arc::clone(&self.wake_write);
            let ttl = self.idle_ttl;
            poller.on_memory_pressure(move |level| {
                let action = match level {
                    MemoryPressureLevel::Warn => PressureAction::Warn,
                    MemoryPressureLevel::Critical => PressureAction::Critical,
                };
                calls_cb.clear();
                let (_stats, evicted) = cache_cb.reclaim(action, ttl);
                if !evicted.is_empty() {
                    enqueue_command(&cmds_cb, &wake_cb, WatchCommand::UnwatchRoots(evicted));
                }
                reclaim_memory();
            });
        }

        let mut events: Vec<Event> = Vec::with_capacity(16);
        loop {
            events.clear();
            if poller.wait(&mut events, None).is_err() {
                break;
            }
            let mut should_stop = false;
            for event in &events {
                if event.token == WAKE_TOKEN {
                    drain_pipe(&mut wake_read);
                    if self.drain_commands(&mut poller) {
                        should_stop = true;
                    }
                } else if event.kind == EventKind::FileChanged
                    && let Some(entry) = self.by_token.get(&event.token)
                {
                    self.cache.mark_dirty(&entry.root, entry.change);
                }
            }
            if should_stop {
                break;
            }
        }
    }

    fn drain_commands(&mut self, poller: &mut Poller) -> bool {
        let pending: Vec<WatchCommand> = {
            let mut guard = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
            guard.drain(..).collect()
        };
        for cmd in pending {
            match cmd {
                WatchCommand::Stop => return true,
                WatchCommand::SyncWorkspace { root, targets } => {
                    self.replace_workspace_watches(poller, &root, &targets);
                }
                WatchCommand::UnwatchRoots(roots) => {
                    for root in roots {
                        self.clear_workspace_watches(poller, &root);
                        self.cache
                            .set_watch_coverage(&root, WatchCoverage::Unwatched);
                    }
                }
            }
        }
        false
    }

    fn replace_workspace_watches(
        &mut self,
        poller: &mut Poller,
        root: &Path,
        targets: &WatchTargets,
    ) {
        self.clear_workspace_watches(poller, root);
        let remaining_budget = self.max_watched_paths.saturating_sub(self.by_token.len());
        let Some(paths) = (match targets {
            WatchTargets::Paths(paths)
                if self.max_watched_paths > 0 && paths.len() <= remaining_budget =>
            {
                Some(paths.as_slice())
            }
            WatchTargets::Paths(_) | WatchTargets::Truncated => None,
        }) else {
            self.cache
                .set_watch_coverage(root, WatchCoverage::Overflowed);
            return;
        };

        let opts = WatchOptions::default().with_debounce(Duration::from_millis(WATCH_DEBOUNCE_MS));
        let mut tokens = Vec::with_capacity(paths.len());
        let mut all_ok = true;
        for path in paths {
            let token = Token::new(self.next_token);
            self.next_token = self.next_token.saturating_add(1);
            match poller.watch_file(path, token, opts) {
                Ok(watch_id) => {
                    let change = classify_watch_path(root, path);
                    self.by_token.insert(
                        token,
                        RegisteredWatch {
                            root: root.to_path_buf(),
                            watch_id,
                            change,
                        },
                    );
                    tokens.push(token);
                }
                Err(_) => {
                    all_ok = false;
                }
            }
        }
        self.by_root.insert(root.to_path_buf(), tokens);
        let coverage = if all_ok { WatchCoverage::Complete } else { WatchCoverage::Overflowed };
        self.cache.set_watch_coverage(root, coverage);
        // Edits between the initial scan and watch registration emit no event,
        // so force one rescan now that watches are armed.
        self.cache.mark_dirty(root, ConfigChange::ConfigOrGit);
    }

    fn clear_workspace_watches(&mut self, poller: &mut Poller, root: &Path) {
        if let Some(tokens) = self.by_root.remove(root) {
            for token in tokens {
                if let Some(entry) = self.by_token.remove(&token) {
                    poller.unwatch_file(entry.watch_id);
                }
            }
        }
    }
}

fn classify_watch_path(root: &Path, path: &Path) -> ConfigChange {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let rel_str = rel.to_string_lossy();
    let is_config = rel_str.is_empty()
        || rel.starts_with(".kiban")
        || rel.starts_with(".config/kiban")
        || matches!(
            rel_str.as_ref(),
            "kiban.luau" | ".config" | ".config/kiban.luau" | ".git" | ".git/HEAD" | ".git/index"
        );
    if is_config { ConfigChange::ConfigOrGit } else { ConfigChange::CodeOnly }
}

fn drain_pipe(pipe: &mut UnixStream) {
    let mut buf = [0u8; 64];
    while matches!(pipe.read(&mut buf), Ok(n) if n > 0) {}
}
