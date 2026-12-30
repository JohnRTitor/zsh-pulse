//! In-memory `$PATH` executable index for zero-I/O command validation and completion.
//!
//! Used by both:
//! - the syntax highlighter (fallback when Zsh's lazy `cmdnamtab` hasn't hashed a
//!   binary yet, e.g. right after `zsh -f` startup), and
//! - `complete_commands` for fast prefix/fuzzy command completion.

use std::{
    collections::HashSet,
    fs,
    os::unix::ffi::OsStrExt,
    os::unix::fs::PermissionsExt,
    path::Path,
};

use crate::{Candidate, CandidateKind};

/// Maximum entries scanned per directory in `$PATH` to bound worst-case indexing time.
const MAX_PER_PATH_DIR: usize = 8_192;

/// In-memory set of executable command names discovered across `$PATH`.
#[derive(Debug, Default, Clone)]
pub struct CommandIndex {
    /// Raw `$PATH` string this index was built from.
    path_env: Vec<u8>,
    /// Unique executable basenames for O(1) membership checks.
    names: HashSet<Box<[u8]>>,
    /// Sorted list of valid UTF-8 executable names for fast completion iteration.
    completion_names: Vec<Box<str>>,
}

impl CommandIndex {
    /// Create an empty index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build an index from a `:`-separated `$PATH` byte slice.
    pub fn from_path_env(path_env: &[u8]) -> Self {
        let mut names: HashSet<Box<[u8]>> = HashSet::with_capacity(2048);
        let mut completion_names: Vec<Box<str>> = Vec::with_capacity(2048);

        for dir_bytes in path_env.split(|&b| b == b':') {
            if dir_bytes.is_empty() {
                continue;
            }
            let dir = Path::new(std::ffi::OsStr::from_bytes(dir_bytes));
            let Ok(rd) = fs::read_dir(dir) else {
                continue;
            };
            for entry in rd.take(MAX_PER_PATH_DIR).flatten() {
                let fname = entry.file_name();
                let bytes = fname.as_bytes();
                if bytes.is_empty() || names.contains(bytes) {
                    continue;
                }
                // Note: `DirEntry::metadata()` calls `lstat()` on Unix and does NOT
                // follow symlinks, so NixOS/Homebrew symlinked binaries in `$PATH`
                // require `fs::metadata(entry.path())` when `file_type().is_symlink()`.
                let is_exec = match entry.file_type() {
                    Ok(ft) if ft.is_dir() => false,
                    Ok(ft) if ft.is_symlink() => fs::metadata(entry.path())
                        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
                        .unwrap_or(false),
                    Ok(ft) if ft.is_file() => entry
                        .metadata()
                        .map(|m| (m.permissions().mode() & 0o111) != 0)
                        .unwrap_or(false),
                    _ => false,
                };
                if !is_exec {
                    continue;
                }
                let boxed: Box<[u8]> = Box::from(bytes);
                if let Ok(s) = std::str::from_utf8(bytes) {
                    completion_names.push(Box::from(s));
                }
                names.insert(boxed);
            }
        }

        completion_names.sort_unstable();

        Self {
            path_env: path_env.to_vec(),
            names,
            completion_names,
        }
    }

    /// Whether this index was built for the given `$PATH` value.
    pub fn matches_path(&self, path_env: &[u8]) -> bool {
        !self.path_env.is_empty() && self.path_env.as_slice() == path_env
    }

    /// Whether the index is empty (not yet populated).
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Number of indexed unique executables.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// O(1) check whether `name` is an indexed executable on `$PATH`.
    #[inline]
    pub fn contains(&self, name: &[u8]) -> bool {
        self.names.contains(name)
    }

    /// Return up to `limit` executable completion candidates matching `prefix`
    /// (exact prefix matches prioritized, falling back to fuzzy ranking).
    pub fn complete(&self, prefix: &[u8], limit: usize) -> Vec<Candidate> {
        if limit == 0 || self.completion_names.is_empty() {
            return Vec::new();
        }
        let Ok(prefix_str) = std::str::from_utf8(prefix) else {
            return Vec::new();
        };

        let mut out = Vec::with_capacity(limit.min(32));

        // 1. Fast binary-search range scan for exact prefix matches.
        if !prefix_str.is_empty() {
            let start = self
                .completion_names
                .partition_point(|s| s.as_ref() < prefix_str);
            for name in &self.completion_names[start..] {
                if !name.starts_with(prefix_str) || out.len() >= limit {
                    break;
                }
                let score = if name.as_ref() == prefix_str {
                    300
                } else {
                    150_i32.saturating_sub(name.len().saturating_sub(prefix_str.len()) as i32)
                };
                out.push(Candidate {
                    value: name.to_string(),
                    display: name.to_string(),
                    description: "command".to_string(),
                    kind: CandidateKind::Command,
                    score,
                });
            }
        }

        // 2. If prefix produced fewer than `limit` matches, fill with fuzzy matches.
        if out.len() < limit && !prefix.is_empty() {
            let ranked = ranking::rank_top_k(
                self.completion_names.len(),
                |i| self.completion_names[i].as_bytes(),
                prefix,
                limit,
            );
            for sc in ranked {
                if out.len() >= limit {
                    break;
                }
                let name = &self.completion_names[sc.index];
                if out.iter().any(|c| c.value.as_bytes() == name.as_bytes()) {
                    continue;
                }
                out.push(Candidate {
                    value: name.to_string(),
                    display: name.to_string(),
                    description: "command".to_string(),
                    kind: CandidateKind::Command,
                    score: sc.score,
                });
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_temp_dir_executables() {
        let dir = std::env::temp_dir().join(format!("zsh-pulse-cmdidx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("zp-fake-tool");
        fs::write(&bin, b"#!/bin/sh\n").unwrap();
        let mut perms = fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bin, perms).unwrap();

        let nonexec = dir.join("zp-not-exec");
        fs::write(&nonexec, b"text").unwrap();

        let link = dir.join("zp-link-tool");
        std::os::unix::fs::symlink(&bin, &link).unwrap();

        let idx = CommandIndex::from_path_env(dir.as_os_str().as_bytes());
        assert!(idx.contains(b"zp-fake-tool"));
        assert!(idx.contains(b"zp-link-tool"));
        assert!(!idx.contains(b"zp-not-exec"));
        let hits = idx.complete(b"zp-f", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].value, "zp-fake-tool");

        let _ = fs::remove_dir_all(&dir);
    }
}
