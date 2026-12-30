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
    pub created_at: Instant,
    pub items: Vec<CachedItem>,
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
        items: Vec<CachedItem>,
    ) {
        self.store_at(cwd, context_prefix, word_index, items, Instant::now());
    }

    pub fn store_at(
        &mut self,
        cwd: Vec<u8>,
        context_prefix: Vec<u8>,
        word_index: usize,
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
            created_at: now,
            items,
        });
    }

    /// Fuzzy-filter the cached batch matching `(cwd, context_prefix, word_index)`
    /// against `word_query`, returning up to `max_items` ranked items.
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
        })?;

        if max_items == 0 {
            return Some(Vec::new());
        }

        if word_query.is_empty() {
            return Some(entry.items.iter().take(max_items).collect());
        }

        let ranked = ranking::rank_top_k(
            entry.items.len(),
            |i| entry.items[i].value.as_bytes(),
            word_query,
            max_items,
        );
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

        // Expired entry is ignored.
        assert!(
            cache
                .narrow_at(b"/repo", b"git ", 1, b"ch", 5, now + CACHE_TTL + Duration::from_secs(1))
                .is_none()
        );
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
