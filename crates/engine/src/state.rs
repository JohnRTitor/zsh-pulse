//! Engine state and line snapshots.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A monotonically increasing revision for the current editor line.
///
/// Every request the engine makes carries one. A result whose revision does not
/// match the current line is discarded rather than applied, which is how stale
/// asynchronous results are prevented from corrupting the display.
#[derive(Debug, Default)]
pub struct LineSnapshot {
    revision: AtomicU64,
}

impl LineSnapshot {
    /// Create a snapshot at revision 0.
    pub const fn new() -> Self {
        Self {
            revision: AtomicU64::new(0),
        }
    }

    /// The current revision.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Bump the revision, returning the new value.
    pub fn bump(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Whether a result tagged with `candidate` is still current.
    pub fn accepts(&self, candidate: u64) -> bool {
        candidate == self.revision()
    }
}

/// Whether the engine is running, degraded, or not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineStatus {
    /// Not yet initialised; nothing has been requested.
    Idle,
    /// Working normally.
    Active,
    /// A panic was caught at the boundary, or zsh was missing symbols.
    Degraded,
}

#[cfg(any(feature = "history", feature = "history-navigation"))]
use std::path::Path;
/// The engine's shared state.
///
#[cfg(any(
    feature = "autocomplete",
    feature = "history",
    feature = "history-navigation"
))]
use std::path::PathBuf;
#[cfg(any(feature = "history", feature = "history-navigation"))]
use std::sync::RwLock;

#[cfg(any(
    feature = "autocomplete",
    feature = "history",
    feature = "history-navigation"
))]
use completion::{
    CommandIndex, CompletionCache, CompletionContext, CompletionOutcome, LsColors, RecGroup,
    SubcommandRegistry,
};
#[cfg(any(feature = "history", feature = "history-navigation"))]
use history::HistoryIndex;

/// Deliberately tiny in Stage B. It exists to prove the boundary works before
/// the lexer and completion engines are attached.
#[derive(Debug)]
pub struct EngineState {
    status: EngineStatus,
    line: LineSnapshot,
    /// How many times the highlight entry point has been invoked.
    #[cfg(feature = "highlight")]
    highlight_calls: AtomicU64,
    /// How many times the completion entry point has been invoked.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    completion_calls: AtomicU64,
    /// In-memory history index.
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    history: RwLock<HistoryIndex>,
    /// Set once initial history load has been attempted (avoids per-keystroke stat).
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    history_load_attempted: AtomicBool,
    /// In-memory `$PATH` executable index (for zero-I/O command validation & completion).
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    cmd_index: RwLock<Option<CommandIndex>>,
    /// Whether the `$PATH` executable index has been populated at least once.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    cmd_index_ready: AtomicBool,
    /// Cached native `compsys` completion batches for instant Rust narrowing.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    comp_cache: RwLock<Option<CompletionCache>>,
    /// Cached parsed `$LS_COLORS` / `$ZLS_COLORS` table.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    ls_colors: RwLock<Option<LsColors>>,
    /// Cached `$PWD` updated on `chpwd`/`precmd` (zero keystroke param reads).
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    current_cwd: RwLock<Vec<u8>>,
    /// Most recently executed command in this session (for `match_prev_cmd` boost).
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    last_cmd: RwLock<Vec<u8>>,
    /// Dynamically learned CLI subcommand registry (fed passively by `compsys` REC stream).
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    subcommands: RwLock<Option<SubcommandRegistry>>,
    /// Fast atomic flag indicating whether the registry holds at least one entry.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    subcommands_nonempty: AtomicBool,
}

impl Default for EngineState {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineState {
    /// Construct an idle engine.
    pub const fn new() -> Self {
        Self {
            status: EngineStatus::Idle,
            line: LineSnapshot::new(),
            #[cfg(feature = "highlight")]
            highlight_calls: AtomicU64::new(0),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            completion_calls: AtomicU64::new(0),
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            history: RwLock::new(HistoryIndex::new()),
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            history_load_attempted: AtomicBool::new(false),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            cmd_index: RwLock::new(None),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            cmd_index_ready: AtomicBool::new(false),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            comp_cache: RwLock::new(None),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            ls_colors: RwLock::new(None),
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            current_cwd: RwLock::new(Vec::new()),
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            last_cmd: RwLock::new(Vec::new()),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            subcommands: RwLock::new(None),
            #[cfg(any(
                feature = "autocomplete",
                feature = "history",
                feature = "history-navigation"
            ))]
            subcommands_nonempty: AtomicBool::new(false),
        }
    }

    /// Current status.
    pub fn status(&self) -> EngineStatus {
        self.status
    }

    /// The live line revision.
    pub fn line(&self) -> &LineSnapshot {
        &self.line
    }

    /// Mark the engine active.
    pub fn activate(&mut self) {
        self.status = EngineStatus::Active;
    }

    /// Mark the engine degraded; it will no longer be trusted.
    pub fn degrade(&mut self) {
        self.status = EngineStatus::Degraded;
    }

    /// Record a highlight invocation and advance the line revision.
    #[cfg(feature = "highlight")]
    pub fn record_highlight(&self) -> u64 {
        self.highlight_calls.fetch_add(1, Ordering::Relaxed);
        self.line.bump()
    }

    /// Total highlight invocations.
    #[cfg(feature = "highlight")]
    pub fn highlight_calls(&self) -> u64 {
        self.highlight_calls.load(Ordering::Relaxed)
    }

    /// Total completion invocations.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn completion_calls(&self) -> u64 {
        self.completion_calls.load(Ordering::Relaxed)
    }

    /// Trigger background `$PATH` executable indexing on `zshpulse-wrk`
    /// without blocking the interactive ZLE thread.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn warm_command_index_async(
        &'static self,
        path_env: Vec<u8>,
    ) -> bool {
        {
            let guard = self.cmd_index.read().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|idx| idx.matches_path(&path_env)) {
                return true;
            }
        }
        if let Some(worker) = crate::worker::shared() {
            worker.submit_bg(Box::new(move || {
                let built = CommandIndex::from_path_env(&path_env);
                self.set_command_index(built);
            }))
        } else {
            self.ensure_command_index(&path_env);
            false
        }
    }

    /// Refresh history in the background on `zshpulse-wrk` without blocking ZLE.
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    pub fn refresh_history_async(&'static self, path: std::path::PathBuf) {
        if let Some(worker) = crate::worker::shared() {
            worker.submit_bg(Box::new(move || {
                self.ensure_history_loaded(&path);
            }));
        } else {
            self.ensure_history_loaded(&path);
        }
    }

    /// Load history at most once without touching the filesystem on subsequent calls.
    ///
    /// Intended for the keystroke hot path: after the first attempt, this is a
    /// single relaxed/acquire atomic load (no `RwLock::write`, no `stat(2)`).
    /// Use [`Self::refresh_history`] from `precmd` / line-init to pick up new entries.
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    pub fn ensure_history_loaded_once(&self, path: impl FnOnce() -> Option<std::path::PathBuf>) {
        if self.history_load_attempted.load(Ordering::Acquire) {
            return;
        }
        if let Some(p) = path() {
            let mut hist = self.history.write().unwrap_or_else(|e| e.into_inner());
            if hist.is_empty() {
                if let Ok(loaded) = HistoryIndex::load_from_file(&p) {
                    *hist = loaded;
                }
            }
        }
        self.history_load_attempted.store(true, Ordering::Release);
    }

    /// Lazily load or refresh history index from a file path.
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    pub fn ensure_history_loaded(&self, path: &Path) {
        let mut hist = self.history.write().unwrap_or_else(|e| e.into_inner());
        if hist.is_empty() {
            if let Ok(loaded) = HistoryIndex::load_from_file(path) {
                *hist = loaded;
            }
        } else {
            let _ = hist.refresh();
        }
        self.history_load_attempted.store(true, Ordering::Release);
    }

    /// Replace the in-memory `$PATH` executable index.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn set_command_index(&self, index: CommandIndex) {
        let mut guard = self.cmd_index.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(index);
        self.cmd_index_ready.store(true, Ordering::Release);
    }

    /// Check whether `name` is an indexed executable on `$PATH`.
    /// Returns `None` if the index has not been populated yet.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn is_path_executable(&self, name: &[u8]) -> Option<bool> {
        if !self.cmd_index_ready.load(Ordering::Acquire) {
            return None;
        }
        let guard = self.cmd_index.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|idx| idx.contains(name))
    }

    /// Ensure the `$PATH` executable index matches `path_env`.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn ensure_command_index(&self, path_env: &[u8]) {
        {
            let guard = self.cmd_index.read().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|idx| idx.matches_path(path_env)) {
                return;
            }
        }
        let built = CommandIndex::from_path_env(path_env);
        self.set_command_index(built);
    }

    /// Store a batch of native completion items for instant Rust narrowing.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn cache_completions(
        &self,
        cwd: Vec<u8>,
        context_prefix: Vec<u8>,
        word_index: usize,
        items: Vec<completion::CachedItem>,
    ) {
        let mut guard = self.comp_cache.write().unwrap_or_else(|e| e.into_inner());
        guard
            .get_or_insert_with(CompletionCache::new)
            .store(cwd, context_prefix, word_index, items);
    }

    /// Fuzzy-narrow cached completion items for `(cwd, context_prefix, word_index)`.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn narrow_cached_completions(
        &self,
        cwd: &[u8],
        context_prefix: &[u8],
        word_index: usize,
        word_query: &[u8],
        max_items: usize,
    ) -> Option<Vec<completion::CachedItem>> {
        let guard = self.comp_cache.read().unwrap_or_else(|e| e.into_inner());
        let cache = guard.as_ref()?;
        cache
            .narrow(cwd, context_prefix, word_index, word_query, max_items)
            .map(|items| items.into_iter().cloned().collect())
    }

    /// Fast check whether `candidate` is a learned subcommand for `(cmd, parents)`.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    #[inline]
    pub fn is_subcommand(&self, cmd: &[u8], parents: &[&[u8]], candidate: &[u8]) -> bool {
        if !self.subcommands_nonempty.load(Ordering::Acquire) {
            return false;
        }
        let guard = self.subcommands.read().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|reg| reg.lookup(cmd, parents, candidate))
    }

    /// Passively learn subcommands from a `compadd` `REC` group under `(cmd, parents)`.
    /// Returns `true` if new subcommands were learned.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn learn_subcommands(
        &self,
        cmd: &[u8],
        parents: &[Vec<u8>],
        rec: &RecGroup,
        path_env: Option<&[u8]>,
    ) -> bool {
        let mut guard = self.subcommands.write().unwrap_or_else(|e| e.into_inner());
        let reg = guard.get_or_insert_with(SubcommandRegistry::new);
        let changed = reg.learn_from_record(cmd, parents, rec, path_env);
        if !reg.is_empty() {
            self.subcommands_nonempty.store(true, Ordering::Release);
        }
        changed
    }

    /// Load the persisted subcommand cache asynchronously on `zshpulse-wrk`.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn load_subcommands_async(&'static self) -> bool {
        let Some(cache_path) = SubcommandRegistry::default_cache_path() else {
            return false;
        };
        if let Some(worker) = crate::worker::shared() {
            worker.submit_bg(Box::new(move || {
                let loaded = SubcommandRegistry::load_from_file(&cache_path);
                if !loaded.is_empty() {
                    let mut guard = self.subcommands.write().unwrap_or_else(|e| e.into_inner());
                    let reg = guard.get_or_insert_with(SubcommandRegistry::new);
                    if reg.is_empty() {
                        *reg = loaded;
                    }
                    self.subcommands_nonempty.store(true, Ordering::Release);
                }
            }))
        } else {
            false
        }
    }

    /// Persist the subcommand registry synchronously if dirty (used during clean module unload).
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn flush_subcommands(&self) {
        let Some(cache_path) = SubcommandRegistry::default_cache_path() else {
            return;
        };
        let mut guard = self.subcommands.write().unwrap_or_else(|e| e.into_inner());
        if let Some(reg) = guard.as_mut() {
            if reg.is_dirty() {
                let _ = reg.save_to_file(&cache_path);
            }
        }
    }

    /// Persist the subcommand registry asynchronously on `zshpulse-wrk` if dirty.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn save_subcommands_async(&'static self) {
        let Some(cache_path) = SubcommandRegistry::default_cache_path() else {
            return;
        };
        if let Some(worker) = crate::worker::shared() {
            worker.submit_bg(Box::new(move || {
                let mut guard = self.subcommands.write().unwrap_or_else(|e| e.into_inner());
                if let Some(reg) = guard.as_mut() {
                    if reg.is_dirty() {
                        let _ = reg.save_to_file(&cache_path);
                    }
                }
            }));
        }
    }

    /// Clear cached completion batches (e.g. on `chpwd`).
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn clear_completion_cache(&self) {
        let mut guard = self.comp_cache.write().unwrap_or_else(|e| e.into_inner());
        if let Some(cache) = guard.as_mut() {
            cache.clear();
        }
    }

    /// Complete executables from the indexed `$PATH` (if ready).
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn complete_path_commands(&self, prefix: &[u8], limit: usize) -> Vec<completion::Candidate> {
        let guard = self.cmd_index.read().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(idx) => idx.complete(prefix, limit),
            None => Vec::new(),
        }
    }

    /// Return parsed `$LS_COLORS` / `$ZLS_COLORS`, re-parsing only if `spec` changed.
    #[cfg(any(
        feature = "autocomplete",
        feature = "history",
        feature = "history-navigation"
    ))]
    pub fn colorize_with_ls_colors(
        &self,
        spec: &str,
        text: &str,
        name: &str,
        is_dir: bool,
        is_symlink: bool,
        is_exec: bool,
    ) -> String {
        {
            let guard = self.ls_colors.read().unwrap_or_else(|e| e.into_inner());
            if let Some(ls) = guard.as_ref() {
                if ls.matches_raw(spec) {
                    return ls.colorize(text, name, is_dir, is_symlink, is_exec);
                }
            }
        }
        let parsed = LsColors::parse(spec);
        let colored = parsed.colorize(text, name, is_dir, is_symlink, is_exec);
        let mut guard = self.ls_colors.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(parsed);
        colored
    }

    /// Record a live command executed in this session with context metadata.
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    pub fn record_history_entry(&self, cmd: Vec<u8>, cwd: Vec<u8>, exit_code: i32) {
        let prev = {
            let guard = self.last_cmd.read().unwrap_or_else(|e| e.into_inner());
            if guard.is_empty() {
                None
            } else {
                Some(guard.clone())
            }
        };
        let cwd_opt = if cwd.is_empty() { None } else { Some(cwd.clone()) };
        {
            let mut hist = self.history.write().unwrap_or_else(|e| e.into_inner());
            hist.record(cmd.clone(), cwd_opt, prev, Some(exit_code));
        }
        {
            let mut last = self.last_cmd.write().unwrap_or_else(|e| e.into_inner());
            *last = cmd;
        }
        if !cwd.is_empty() {
            let mut cur = self.current_cwd.write().unwrap_or_else(|e| e.into_inner());
            *cur = cwd;
        }
    }

    /// Update the cached working directory (called from `chpwd`/`precmd`).
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    pub fn set_current_cwd(&self, cwd: Vec<u8>) {
        let mut cur = self.current_cwd.write().unwrap_or_else(|e| e.into_inner());
        *cur = cwd;
    }

    /// Compute ghost text extension strictly from in-memory history (zero disk I/O).
    #[cfg(feature = "autocomplete")]
    pub fn autosuggest_history(&self, line: &[u8], cursor: usize) -> Option<String> {
        #[cfg(any(feature = "history", feature = "history-navigation"))]
        {
            let hist_guard = self.history.read().unwrap_or_else(|e| e.into_inner());
            let cwd_guard = self.current_cwd.read().unwrap_or_else(|e| e.into_inner());
            let prev_guard = self.last_cmd.read().unwrap_or_else(|e| e.into_inner());
            let cwd_ref = if cwd_guard.is_empty() {
                None
            } else {
                Some(cwd_guard.as_slice())
            };
            let prev_ref = if prev_guard.is_empty() {
                None
            } else {
                Some(prev_guard.as_slice())
            };
            completion::autosuggest_with_context(line, cursor, Some(&*hist_guard), cwd_ref, prev_ref)
        }
        #[cfg(not(any(feature = "history", feature = "history-navigation")))]
        {
            completion::autosuggest_only(line, cursor, None)
        }
    }

    /// Compute ghost text extension for the given line and cursor.
    #[cfg(feature = "autocomplete")]
    pub fn autosuggest(
        &self,
        line: &[u8],
        cursor: usize,
        _cwd: PathBuf,
        _home: PathBuf,
    ) -> Option<String> {
        self.autosuggest_history(line, cursor)
    }

    /// Compute ranked completion candidates for the given line and cursor.
    #[cfg(feature = "autocomplete")]
    pub fn complete(
        &self,
        line: &[u8],
        cursor: usize,
        cwd: PathBuf,
        home: PathBuf,
        max_candidates: usize,
    ) -> CompletionOutcome {
        self.completion_calls.fetch_add(1, Ordering::Relaxed);
        #[cfg(any(feature = "history", feature = "history-navigation"))]
        let hist_guard = self.history.read().unwrap_or_else(|e| e.into_inner());
        #[cfg(any(feature = "history", feature = "history-navigation"))]
        let hist_ref = Some(&*hist_guard);
        #[cfg(not(any(feature = "history", feature = "history-navigation")))]
        let hist_ref: Option<&completion::HistoryIndex> = None;

        let ctx = CompletionContext::new(line, cursor, cwd, home);
        let mut outcome = completion::complete(&ctx, hist_ref, max_candidates);
        if ctx.is_command_position && !ctx.prefix.is_empty() {
            let path_cmds = self.complete_path_commands(&ctx.prefix, max_candidates);
            for pc in path_cmds {
                if outcome.candidates.len() >= max_candidates {
                    break;
                }
                if !outcome.candidates.iter().any(|c| c.value == pc.value) {
                    outcome.candidates.push(pc);
                }
            }
        }
        outcome
    }

    /// Compute history-only candidates for interactive history search.
    #[cfg(any(feature = "history", feature = "history-navigation"))]
    pub fn complete_history(
        &self,
        line: &[u8],
        cursor: usize,
        cwd: PathBuf,
        home: PathBuf,
        max_candidates: usize,
    ) -> CompletionOutcome {
        self.completion_calls.fetch_add(1, Ordering::Relaxed);
        let hist_guard = self.history.read().unwrap_or_else(|e| e.into_inner());
        let ctx = CompletionContext::new(line, cursor, cwd, home);
        completion::complete_history(&ctx, Some(&*hist_guard), max_candidates)
    }

    /// Compute bounded path candidates only.
    #[cfg(feature = "autocomplete")]
    pub fn complete_paths(
        &self,
        line: &[u8],
        cursor: usize,
        cwd: PathBuf,
        home: PathBuf,
        max_candidates: usize,
    ) -> CompletionOutcome {
        self.completion_calls.fetch_add(1, Ordering::Relaxed);
        let ctx = CompletionContext::new(line, cursor, cwd, home);
        completion::complete_paths(&ctx, max_candidates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_starts_at_zero_and_advances() {
        let s = LineSnapshot::new();
        assert_eq!(s.revision(), 0);
        assert_eq!(s.bump(), 1);
        assert_eq!(s.revision(), 1);
    }

    #[test]
    fn stale_revision_is_rejected() {
        let s = LineSnapshot::new();
        let issued = s.bump();
        assert!(s.accepts(issued));
        s.bump();
        assert!(!s.accepts(issued), "an out-of-date result must be refused");
    }

    #[test]
    fn revisions_are_unique_and_monotonic() {
        let s = LineSnapshot::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..10_000 {
            assert!(seen.insert(s.bump()), "revisions must never repeat");
        }
    }

    #[test]
    #[cfg(feature = "highlight")]
    fn recording_a_highlight_advances_the_revision() {
        let mut e = EngineState::new();
        e.activate();
        assert_eq!(e.status(), EngineStatus::Active);
        let r = e.record_highlight();
        assert_eq!(e.line().revision(), r);
        assert_eq!(e.highlight_calls(), 1);
    }

    #[test]
    fn degraded_is_distinct_from_active() {
        let mut e = EngineState::new();
        e.activate();
        e.degrade();
        assert_eq!(e.status(), EngineStatus::Degraded);
        assert_ne!(e.status(), EngineStatus::Active);
    }
}
