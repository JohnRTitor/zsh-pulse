//! In-memory cache of native Zsh `compsys` completion batches for instant narrowing.
//!
//! When the async `zpty` worker finishes running `_main_complete` for a context
//! `(cwd, context_prefix, word_index)`, its candidates are stored here. On
//! subsequent keystrokes within the same word (e.g. `git c` -> `git ch` -> `git che`),
//! Rust fuzzy-filters the cached candidates in microseconds with zero debounce
//! wait and zero `zpty` round-trips.

use std::time::{Duration, Instant};

/// Default TTL for cached completion batches.
pub const CACHE_TTL: Duration = Duration::from_secs(5);

/// Maximum number of cached contexts retained.
pub const MAX_CACHE_ENTRIES: usize = 16;

/// One cached completion item from a native `compsys` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedItem {
    /// Text inserted on selection.
    pub value: String,
    /// Display string shown in the completion menu.
    pub display: String,
    /// Group header (if any).
    pub group: String,
}

/// A cached batch of completion items for one `(cwd, prefix, word_index)` context.
#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub cwd: Vec<u8>,
    pub context_prefix: Vec<u8>,
    pub word_index: usize,
    pub base_query: Vec<u8>,
    pub created_at: Instant,
    pub items: Vec<CachedItem>,
}

/// Delimiters that commonly trigger a different completer stage (e.g. Nix flake
/// refs `github:nixos/nixpkgs#hello`, paths `/etc/`, `user@host:`, `--flag=val`).
fn contains_stage_delimiter(bytes: &[u8]) -> bool {
    bytes.iter().any(|&b| {
        matches!(
            b,
            b'/' | b':' | b'#' | b'@' | b'=' | b',' | b'~' | b'$' | b'\\' | b'\'' | b'"'
        )
    })
}

/// Bounded in-memory LRU-like cache of completion candidate batches.
#[derive(Debug, Default)]
pub struct CompletionCache {
    entries: Vec<CacheEntry>,
}

impl CompletionCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all cached batches (e.g. on `chpwd`).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Store (or replace) a batch of candidates for `(cwd, context_prefix, word_index)`.
    pub fn store(
        &mut self,
        cwd: Vec<u8>,
        context_prefix: Vec<u8>,
        word_index: usize,
        base_query: Vec<u8>,
        items: Vec<CachedItem>,
    ) {
        self.store_at(
            cwd,
            context_prefix,
            word_index,
            base_query,
            items,
            Instant::now(),
        );
    }

    pub fn store_at(
        &mut self,
        cwd: Vec<u8>,
        context_prefix: Vec<u8>,
        word_index: usize,
        base_query: Vec<u8>,
        items: Vec<CachedItem>,
        now: Instant,
    ) {
        self.entries.retain(|e| {
            !(e.cwd == cwd && e.context_prefix == context_prefix && e.word_index == word_index)
        });
        if self.entries.len() >= MAX_CACHE_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push(CacheEntry {
            cwd,
            context_prefix,
            word_index,
            base_query,
            created_at: now,
            items,
        });
    }

    /// Fuzzy-filter the cached batch matching `(cwd, context_prefix, word_index)`
    /// against `word_query`, returning up to `max_items` ranked items.
    ///
    /// Returns `None` unless the entry is fresh, `word_query` strictly extends
    /// `base_query` without introducing a stage delimiter, and at least one item
    /// matches — ensuring the caller falls back to the native `zpty` worker.
    pub fn narrow(
        &self,
        cwd: &[u8],
        context_prefix: &[u8],
        word_index: usize,
        word_query: &[u8],
        max_items: usize,
    ) -> Option<Vec<&CachedItem>> {
        self.narrow_at(
            cwd,
            context_prefix,
            word_index,
            word_query,
            max_items,
            Instant::now(),
        )
    }

    pub fn narrow_at(
        &self,
        cwd: &[u8],
        context_prefix: &[u8],
        word_index: usize,
        word_query: &[u8],
        max_items: usize,
        now: Instant,
    ) -> Option<Vec<&CachedItem>> {
        let entry = self.entries.iter().rev().find(|e| {
            e.cwd == cwd
                && e.context_prefix == context_prefix
                && e.word_index == word_index
                && now.duration_since(e.created_at) < CACHE_TTL
                && word_query.starts_with(&e.base_query)
                && !contains_stage_delimiter(&word_query[e.base_query.len()..])
        })?;

        if max_items == 0 {
            return None;
        }

        if word_query.is_empty() {
            let items: Vec<&CachedItem> = entry.items.iter().take(max_items).collect();
            return (!items.is_empty()).then_some(items);
        }

        let ranked = ranking::rank_top_k(
            entry.items.len(),
            |i| entry.items[i].value.as_bytes(),
            word_query,
            max_items,
        );
        if ranked.is_empty() {
            return None;
        }
        Some(ranked.into_iter().map(|sc| &entry.items[sc.index]).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_fuzzy_narrows_candidates() {
        let mut cache = CompletionCache::new();
        let now = Instant::now();
        cache.store_at(
            b"/repo".to_vec(),
            b"git ".to_vec(),
            1,
            b"".to_vec(),
            vec![
                CachedItem {
                    value: "checkout".into(),
                    display: "checkout -- switch branches".into(),
                    group: "main commands".into(),
                },
                CachedItem {
                    value: "commit".into(),
                    display: "commit -- record changes".into(),
                    group: "main commands".into(),
                },
                CachedItem {
                    value: "status".into(),
                    display: "status -- show working tree".into(),
                    group: "main commands".into(),
                },
            ],
            now,
        );

        let hits = cache
            .narrow_at(b"/repo", b"git ", 1, b"ch", 5, now)
            .expect("cache hit");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].value, "checkout");

        // Zero-match fuzzy filter must return None so the worker runs.
        assert!(
            cache
                .narrow_at(b"/repo", b"git ", 1, b"zzzzz", 5, now)
                .is_none()
        );

        // Expired entry is ignored.
        assert!(
            cache
                .narrow_at(
                    b"/repo",
                    b"git ",
                    1,
                    b"ch",
                    5,
                    now + CACHE_TTL + Duration::from_secs(1)
                )
                .is_none()
        );
    }

    #[test]
    fn requires_base_query_extension_and_rejects_stage_delimiters() {
        let mut cache = CompletionCache::new();
        let now = Instant::now();
        cache.store_at(
            b"/repo".to_vec(),
            b"nix build ".to_vec(),
            2,
            b"g".to_vec(),
            vec![
                CachedItem {
                    value: "github".into(),
                    display: "github".into(),
                    group: "nix".into(),
                },
                CachedItem {
                    value: "gitlab".into(),
                    display: "gitlab".into(),
                    group: "nix".into(),
                },
            ],
            now,
        );

        // Strict extension without stage delimiter hits.
        assert!(
            cache
                .narrow_at(b"/repo", b"nix build ", 2, b"git", 5, now)
                .is_some()
        );
        // Switching to a different prefix or shortening below base_query misses.
        assert!(
            cache
                .narrow_at(b"/repo", b"nix build ", 2, b"l", 5, now)
                .is_none()
        );
        assert!(
            cache
                .narrow_at(b"/repo", b"nix build ", 2, b"", 5, now)
                .is_none()
        );
        // Introducing stage delimiters (:, /, #) misses so the worker re-evaluates.
        for q in [
            b"github:".as_slice(),
            b"github/foo".as_slice(),
            b"github#hello".as_slice(),
        ] {
            assert!(
                cache
                    .narrow_at(b"/repo", b"nix build ", 2, q, 5, now)
                    .is_none(),
                "expected miss for {q:?}"
            );
        }
    }

    #[test]
    fn evicts_oldest_when_full() {
        let mut cache = CompletionCache::new();
        let now = Instant::now();
        for i in 0..(MAX_CACHE_ENTRIES + 4) {
            cache.store_at(
                b"/".to_vec(),
                format!("cmd{i} ").into_bytes(),
                1,
                Vec::new(),
                vec![CachedItem {
                    value: format!("item{i}"),
                    display: format!("item{i}"),
                    group: String::new(),
                }],
                now,
            );
        }
        assert_eq!(cache.entries.len(), MAX_CACHE_ENTRIES);
        assert!(cache.narrow_at(b"/", b"cmd0 ", 1, b"", 5, now).is_none());
        assert!(
            cache
                .narrow_at(
                    b"/",
                    format!("cmd{} ", MAX_CACHE_ENTRIES + 3).as_bytes(),
                    1,
                    b"",
                    5,
                    now
                )
                .is_some()
        );
    }
}
