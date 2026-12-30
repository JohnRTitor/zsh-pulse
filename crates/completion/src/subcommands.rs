//! Dynamic subcommand registry learned passively from Zsh's `compsys` `REC` stream.
//!
//! # Why passive learning?
//!
//! Modern CLIs increasingly generate completions dynamically at runtime (Cobra
//! `__complete`, Clap `COMPLETE=zsh`, Nix `NIX_GET_COMPLETIONS`, Carapace), so
//! neither hardcoded Rust lists nor static `$fpath` scraping can cover them all.
//! Because `zsh-pulse`'s async `zpty` worker *already* invokes `_main_complete`
//! and streams NUL-delimited `REC` records back, this registry learns valid
//! subcommands (including nested trees like `docker compose up` and user aliases
//! / plugins) with **zero extra forks and zero extra completion queries**.
//!
//! Learned entries are persisted to `${XDG_CACHE_HOME:-$HOME/.cache}/zsh-pulse/subcommands.cache`
//! keyed by `(resolved_binary_path, mtime)` so upgrades invalidate stale entries
//! automatically and fresh shells highlight known tools immediately.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write as _,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// File format magic header for `subcommands.cache`.
const CACHE_MAGIC: &str = "ZPSC1";

/// Maximum subcommand nesting depth stored per command.
pub const MAX_PARENT_DEPTH: usize = 3;

/// Minimum and maximum candidate counts accepted for a single subcommand group.
const MIN_SUBCMD_COUNT: usize = 2;
const MAX_SUBCMD_COUNT: usize = 300;

/// Maximum distinct `(cmd, parents)` contexts retained in memory and on disk.
const MAX_CONTEXTS: usize = 512;

/// Reject group/tag names that clearly represent non-subcommand completions.
const REJECT_GROUPS: &[&str] = &[
    "files",
    "file",
    "directories",
    "directory",
    "dirs",
    "hosts",
    "host",
    "hostnames",
    "users",
    "user",
    "groups",
    "processes",
    "process",
    "pids",
    "jobs",
    "job",
    "parameters",
    "parameter",
    "variables",
    "manuals",
    "manual",
    "man pages",
    "signals",
    "signal",
    "options",
    "option",
    "flags",
    "urls",
    "url",
    "packages",
    "package",
    "branches",
    "commits",
    "tags",
    "refs",
    "remote",
    "units",
    "services",
    "containers",
    "images",
    "pods",
    "namespaces",
    "history",
    "corrections",
    "original",
    "warnings",
    "messages",
];

/// Metadata of a single `compadd` `REC` group extracted from the async worker reply.
#[derive(Debug, Clone, Default)]
pub struct RecGroup {
    /// Raw `-X` / `-x` group heading (may contain Zsh `%...` or ANSI escapes).
    pub heading: String,
    /// Raw `-J` / `-V` tag name (e.g. `commands`, `subcommands`, `aliases`).
    pub tag: String,
    /// True if `-f` (file completion) was passed to `compadd`.
    pub has_files_opt: bool,
    /// True if `-d` or `-ld` display descriptions were attached.
    pub has_disp: bool,
    /// Raw candidate match strings.
    pub matches: Vec<String>,
}

/// Cached subcommand set with optional binary fingerprint for invalidation.
#[derive(Debug, Clone)]
pub struct SubcmdEntry {
    pub binary_path: PathBuf,
    pub binary_mtime_secs: u64,
    pub subcommands: HashSet<Box<[u8]>>,
}

/// Bounded dynamic registry of learned CLI subcommands.
///
/// Keyed externally by `cmd: Box<[u8]>` so `lookup()` is strictly
/// **zero-allocation** on both hits and misses (via `Borrow<[u8]>`).
#[derive(Debug, Default)]
pub struct SubcommandRegistry {
    entries: HashMap<Box<[u8]>, Vec<(Vec<Box<[u8]>>, SubcmdEntry)>>,
    context_count: usize,
    dirty: bool,
}

impl SubcommandRegistry {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of learned `(cmd, parents)` contexts.
    pub fn len(&self) -> usize {
        self.context_count
    }

    /// Whether the registry has no learned entries.
    pub fn is_empty(&self) -> bool {
        self.context_count == 0
    }

    /// Whether new entries were learned since the last successful save.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Zero-allocation O(1) subcommand check used on the interactive redraw hot path.
    #[inline]
    pub fn is_subcommand(&self, cmd: &[u8], parents: &[&[u8]], candidate: &[u8]) -> bool {
        let Some(bucket) = self.entries.get(cmd) else {
            return false;
        };
        for (entry_parents, entry) in bucket {
            if entry_parents.len() == parents.len()
                && entry_parents
                    .iter()
                    .zip(parents.iter())
                    .all(|(a, b)| a.as_ref() == *b)
            {
                return entry.subcommands.contains(candidate);
            }
        }
        false
    }

    /// Fast lookup gated by empty check and depth cap.
    #[inline]
    pub fn lookup(&self, cmd: &[u8], parents: &[&[u8]], candidate: &[u8]) -> bool {
        if self.context_count == 0 || parents.len() > MAX_PARENT_DEPTH {
            return false;
        }
        self.is_subcommand(cmd, parents, candidate)
    }

    /// Apply strict subcommand signal filtering to a `REC` group and learn its
    /// identifier-shaped candidates under `(cmd, parents)`.
    ///
    /// Returns `true` if any new subcommands were added (marking the registry dirty).
    pub fn learn_from_record(
        &mut self,
        cmd: &[u8],
        parents: &[Vec<u8>],
        rec: &RecGroup,
        path_env: Option<&[u8]>,
    ) -> bool {
        if cmd.is_empty() || parents.len() > MAX_PARENT_DEPTH {
            return false;
        }
        if !is_subcommand_group(rec) {
            return false;
        }

        let mut accepted: Vec<Box<[u8]>> = Vec::new();
        for m in &rec.matches {
            let bytes = m.as_bytes();
            if is_valid_subcommand_ident(bytes) {
                accepted.push(Box::from(bytes));
            }
        }
        if accepted.len() < MIN_SUBCMD_COUNT || accepted.len() > MAX_SUBCMD_COUNT {
            return false;
        }

        // Only accept if the group is overwhelmingly identifier-shaped (>= 80%).
        if accepted.len() * 5 < rec.matches.len() * 4 {
            return false;
        }

        let (bin_path, bin_mtime) = path_env
            .and_then(|p| resolve_binary_fingerprint(cmd, p))
            .unwrap_or_else(|| (PathBuf::new(), 0));

        let mut changed = false;
        if let Some(bucket) = self.entries.get_mut(cmd) {
            if let Some((_, existing)) = bucket.iter_mut().find(|(ep, _)| {
                ep.len() == parents.len()
                    && ep
                        .iter()
                        .zip(parents.iter())
                        .all(|(a, b)| a.as_ref() == b.as_slice())
            }) {
                if !bin_path.as_os_str().is_empty()
                    && (existing.binary_path != bin_path || existing.binary_mtime_secs != bin_mtime)
                {
                    existing.binary_path = bin_path;
                    existing.binary_mtime_secs = bin_mtime;
                    existing.subcommands.clear();
                    changed = true;
                }
                for item in accepted {
                    if existing.subcommands.len() >= MAX_SUBCMD_COUNT {
                        break;
                    }
                    if existing.subcommands.insert(item) {
                        changed = true;
                    }
                }
            } else {
                if self.context_count >= MAX_CONTEXTS {
                    self.evict_one();
                }
                let set: HashSet<Box<[u8]>> = accepted.into_iter().collect();
                let owned_parents: Vec<Box<[u8]>> =
                    parents.iter().map(|p| Box::from(p.as_slice())).collect();
                self.entries
                    .entry(Box::from(cmd))
                    .or_default()
                    .push((
                        owned_parents,
                        SubcmdEntry {
                            binary_path: bin_path,
                            binary_mtime_secs: bin_mtime,
                            subcommands: set,
                        },
                    ));
                self.context_count += 1;
                changed = true;
            }
        } else {
            if self.context_count >= MAX_CONTEXTS {
                self.evict_one();
            }
            let set: HashSet<Box<[u8]>> = accepted.into_iter().collect();
            let owned_parents: Vec<Box<[u8]>> =
                parents.iter().map(|p| Box::from(p.as_slice())).collect();
            self.entries.insert(
                Box::from(cmd),
                vec![(
                    owned_parents,
                    SubcmdEntry {
                        binary_path: bin_path,
                        binary_mtime_secs: bin_mtime,
                        subcommands: set,
                    },
                )],
            );
            self.context_count += 1;
            changed = true;
        }

        if changed {
            self.dirty = true;
        }
        changed
    }

    fn evict_one(&mut self) {
        if let Some(key) = self.entries.keys().next().cloned() {
            if let Some(bucket) = self.entries.get_mut(&key) {
                if bucket.pop().is_some() {
                    self.context_count = self.context_count.saturating_sub(1);
                }
                if bucket.is_empty() {
                    self.entries.remove(&key);
                }
            }
        }
    }

    /// Resolve the default persistent cache path:
    /// `${XDG_CACHE_HOME:-$HOME/.cache}/zsh-pulse/subcommands.cache`.
    pub fn default_cache_path() -> Option<PathBuf> {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            if !xdg.is_empty() {
                return Some(PathBuf::from(xdg).join("zsh-pulse").join("subcommands.cache"));
            }
        }
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join(".cache")
                .join("zsh-pulse")
                .join("subcommands.cache")
        })
    }

    /// Load persisted entries from disk, automatically discarding any entry whose
    /// recorded binary path no longer exists or has a different `mtime`.
    pub fn load_from_file(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::new();
        };
        let mut lines = content.lines();
        if lines.next() != Some(CACHE_MAGIC) {
            return Self::new();
        }

        let mut reg = Self::new();
        for line in lines {
            if reg.context_count >= MAX_CONTEXTS {
                break;
            }
            // Format: cmd \t parent1/parent2 \t bin_path \t mtime_secs \t sub1,sub2,...
            let mut cols = line.split('\t');
            let (Some(cmd_s), Some(parents_s), Some(bin_s), Some(mtime_s), Some(subs_s)) =
                (cols.next(), cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            if cmd_s.is_empty() {
                continue;
            }
            let bin_path = PathBuf::from(bin_s);
            let cached_mtime = mtime_s.parse::<u64>().unwrap_or(0);

            // Validate binary mtime on disk to drop stale caches after upgrades.
            if !bin_s.is_empty() && cached_mtime > 0 {
                let current_mtime = file_mtime_secs(&bin_path);
                if current_mtime != Some(cached_mtime) {
                    continue;
                }
            }

            let parents: Vec<Box<[u8]>> = if parents_s.is_empty() {
                Vec::new()
            } else {
                parents_s
                    .split('/')
                    .filter(|p| !p.is_empty())
                    .take(MAX_PARENT_DEPTH)
                    .map(|p| Box::from(p.as_bytes()))
                    .collect()
            };

            let subcommands: HashSet<Box<[u8]>> = subs_s
                .split(',')
                .filter(|s| is_valid_subcommand_ident(s.as_bytes()))
                .take(MAX_SUBCMD_COUNT)
                .map(|s| Box::from(s.as_bytes()))
                .collect();

            if subcommands.len() < MIN_SUBCMD_COUNT {
                continue;
            }

            reg.entries
                .entry(Box::from(cmd_s.as_bytes()))
                .or_default()
                .push((
                    parents,
                    SubcmdEntry {
                        binary_path: bin_path,
                        binary_mtime_secs: cached_mtime,
                        subcommands,
                    },
                ));
            reg.context_count += 1;
        }

        reg.dirty = false;
        reg
    }

    /// Atomically persist the registry to disk via write-to-temp + rename.
    pub fn save_to_file(&mut self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = String::with_capacity(4096);
        out.push_str(CACHE_MAGIC);
        out.push('\n');

        for (cmd, bucket) in &self.entries {
            let Ok(cmd_s) = std::str::from_utf8(cmd) else {
                continue;
            };
            if cmd_s.contains(['\t', '\n', '\r']) {
                continue;
            }
            for (parents, entry) in bucket {
                let bin_s = entry.binary_path.to_string_lossy();
                if bin_s.contains(['\t', '\n', '\r']) {
                    continue;
                }
                out.push_str(cmd_s);
                out.push('\t');
                for (i, p) in parents.iter().enumerate() {
                    if i > 0 {
                        out.push('/');
                    }
                    if let Ok(ps) = std::str::from_utf8(p) {
                        if !ps.contains(['/', '\t', '\n', '\r']) {
                            out.push_str(ps);
                        }
                    }
                }
                out.push('\t');
                out.push_str(&bin_s);
                out.push('\t');
                out.push_str(&entry.binary_mtime_secs.to_string());
                out.push('\t');
                let mut first = true;
                for sub in &entry.subcommands {
                    if let Ok(ss) = std::str::from_utf8(sub) {
                        if !first {
                            out.push(',');
                        }
                        first = false;
                        out.push_str(ss);
                    }
                }
                out.push('\n');
            }
        }

        let tmp = path.with_extension("cache.tmp");
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(out.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }
}

/// Parse a `context_prefix` (e.g. `"sudo docker compose "`) into `(cmd_basename, parents)`,
/// stripping leading assignments, redirections, operators, and precommand wrappers.
pub fn parse_command_and_parents(
    context_prefix: &[u8],
    extra_wrappers: &[&[u8]],
) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    const BUILTIN_WRAPPERS: &[&[u8]] = &[
        b"sudo",
        b"env",
        b"command",
        b"builtin",
        b"noglob",
        b"nocorrect",
        b"exec",
        b"nice",
        b"time",
        b"watch",
        b"strace",
    ];

    // Take only the segment after the last unquoted command separator (`|`, `;`, `&&`, `||`).
    let mut seg_start = 0usize;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while i < context_prefix.len() {
        let b = context_prefix[i];
        match b {
            b'\\' if !in_single => {
                i += 2;
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'|' | b';' | b'&' if !in_single && !in_double => seg_start = i + 1,
            _ => {}
        }
        i += 1;
    }

    let segment = &context_prefix[seg_start..];
    let mut cmd: Option<Vec<u8>> = None;
    let mut parents: Vec<Vec<u8>> = Vec::new();
    let mut after_wrapper = false;

    for raw in segment.split(|b| b.is_ascii_whitespace()) {
        if raw.is_empty() {
            continue;
        }
        if cmd.is_none() || after_wrapper {
            // Skip VAR=val assignments.
            if looks_like_env_assignment(raw) {
                continue;
            }
            // Skip options after a wrapper (e.g. `sudo -u root git`).
            if after_wrapper && raw.starts_with(b"-") {
                continue;
            }
            if BUILTIN_WRAPPERS.contains(&raw) || extra_wrappers.contains(&raw) {
                after_wrapper = true;
                continue;
            }
            let base = raw
                .iter()
                .rposition(|&b| b == b'/')
                .map_or(raw, |idx| &raw[idx + 1..]);
            if base.is_empty() || base.starts_with(b"-") {
                return None;
            }
            cmd = Some(base.to_vec());
            after_wrapper = false;
            continue;
        }
        // Skip flags between command and subcommand (e.g. `git -C dir`).
        if raw.starts_with(b"-") {
            continue;
        }
        if !is_valid_subcommand_ident(raw) {
            return None;
        }
        if parents.len() >= MAX_PARENT_DEPTH {
            return None;
        }
        parents.push(raw.to_vec());
    }

    cmd.map(|c| (c, parents))
}

/// Strip Zsh prompt formatting (`%B`, `%b`, `%F{...}`, `%f`, `%K{...}`, `%k`)
/// and ANSI CSI escapes (`\x1b[...m`) from a `-X` group heading.
fn clean_heading(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 2;
            while i < bytes.len() && !bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if matches!(next, b'B' | b'b' | b'f' | b'k' | b'U' | b'u' | b'S' | b's') {
                i += 2;
                continue;
            }
            if matches!(next, b'F' | b'K') && i + 2 < bytes.len() && bytes[i + 2] == b'{' {
                i += 3;
                while i < bytes.len() && bytes[i] != b'}' {
                    i += 1;
                }
                i += 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim().trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase()
}

/// Strict subcommand signal filter to avoid misclassifying files, PIDs, hosts,
/// man pages, branches, or flags as subcommands.
pub fn is_subcommand_group(rec: &RecGroup) -> bool {
    if rec.has_files_opt {
        return false;
    }
    if rec.matches.len() < MIN_SUBCMD_COUNT || rec.matches.len() > MAX_SUBCMD_COUNT {
        return false;
    }

    let heading = clean_heading(&rec.heading);
    let tag = rec.tag.trim().to_ascii_lowercase();

    for label in [heading.as_str(), tag.as_str()] {
        if label.is_empty() {
            continue;
        }
        for bad in REJECT_GROUPS {
            if label == *bad
                || label.starts_with(&format!("{bad} "))
                || label.ends_with(&format!(" {bad}"))
            {
                return false;
            }
        }
    }

    let matches_subcmd_convention = |label: &str| {
        label.contains("command")
            || label.contains("subcommand")
            || label == "aliases"
            || label == "nix"
            || label.starts_with("nix-")
    };

    if matches_subcmd_convention(&heading) || matches_subcmd_convention(&tag) {
        return true;
    }

    // Cobra (`_docker`, `_gh`) and Clap (`_devenv`) dynamic completers emit
    // generic `completions` / `values` groups accompanied by `-d` descriptions.
    if rec.has_disp
        && (heading == "completions"
            || heading == "values"
            || tag == "completions"
            || tag == "values")
    {
        return true;
    }

    false
}

/// Check `^[a-zA-Z0-9][a-zA-Z0-9_:-]*$`, rejecting all-digit strings (PIDs, ports).
pub fn is_valid_subcommand_ident(bytes: &[u8]) -> bool {
    let Some(&first) = bytes.first() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() || bytes.len() > 64 {
        return false;
    }
    let mut all_digits = first.is_ascii_digit();
    for &b in &bytes[1..] {
        if !(b.is_ascii_alphanumeric() || b == b'_' || b == b':' || b == b'-') {
            return false;
        }
        if !b.is_ascii_digit() {
            all_digits = false;
        }
    }
    !all_digits
}

fn looks_like_env_assignment(word: &[u8]) -> bool {
    let Some(eq) = word.iter().position(|&b| b == b'=') else {
        return false;
    };
    if eq == 0 {
        return false;
    }
    let name = &word[..eq];
    (name[0].is_ascii_alphabetic() || name[0] == b'_')
        && name[1..].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn resolve_binary_fingerprint(cmd: &[u8], path_env: &[u8]) -> Option<(PathBuf, u64)> {
    for dir in path_env.split(|&b| b == b':') {
        if dir.is_empty() {
            continue;
        }
        let candidate = Path::new(std::ffi::OsStr::from_bytes(dir))
            .join(std::ffi::OsStr::from_bytes(cmd));
        if let Some(mtime) = file_mtime_secs(&candidate) {
            return Some((candidate, mtime));
        }
    }
    None
}

fn file_mtime_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_command_and_cobra_groups_and_rejects_files_and_pids() {
        let git = RecGroup {
            heading: "%B%F{yellow}[main commands]%f%b".into(),
            tag: "commands".into(),
            has_files_opt: false,
            has_disp: true,
            matches: vec!["add".into(), "commit".into(), "checkout".into()],
        };
        assert!(is_subcommand_group(&git));

        let cobra = RecGroup {
            heading: "".into(),
            tag: "completions".into(),
            has_files_opt: false,
            has_disp: true,
            matches: vec!["pr".into(), "issue".into(), "repo".into()],
        };
        assert!(is_subcommand_group(&cobra));

        let files = RecGroup {
            heading: "files".into(),
            tag: "commands".into(),
            has_files_opt: true,
            has_disp: false,
            matches: vec!["foo".into(), "bar".into()],
        };
        assert!(!is_subcommand_group(&files));

        let pids = RecGroup {
            heading: "processes".into(),
            tag: "pids".into(),
            has_files_opt: false,
            has_disp: true,
            matches: vec!["123".into(), "456".into()],
        };
        assert!(!is_subcommand_group(&pids));
    }

    #[test]
    fn rejects_all_digits_and_slashes_in_identifiers() {
        assert!(is_valid_subcommand_ident(b"checkout"));
        assert!(is_valid_subcommand_ident(b"cherry-pick"));
        assert!(is_valid_subcommand_ident(b"foo:bar"));
        assert!(!is_valid_subcommand_ident(b"12345"));
        assert!(!is_valid_subcommand_ident(b"src/main.rs"));
        assert!(!is_valid_subcommand_ident(b"-flag"));
        assert!(!is_valid_subcommand_ident(b""));
    }

    #[test]
    fn learns_nested_subcommands_and_persists_with_mtime_validation() {
        let dir = std::env::temp_dir().join(format!("zsh-pulse-subcmd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake_bin = dir.join("mytool");
        fs::write(&fake_bin, b"#!/bin/sh\n").unwrap();
        let cache_file = dir.join("subcommands.cache");

        let mut reg = SubcommandRegistry::new();
        let rec = RecGroup {
            heading: "[subcommands]".into(),
            tag: "subcommands".into(),
            has_files_opt: false,
            has_disp: true,
            matches: vec!["start".into(), "stop".into(), "status".into()],
        };
        assert!(reg.learn_from_record(
            b"mytool",
            &[b"service".to_vec()],
            &rec,
            Some(dir.as_os_str().as_bytes())
        ));
        assert!(reg.lookup(b"mytool", &[b"service"], b"start"));
        assert!(!reg.lookup(b"mytool", &[], b"start"));

        reg.save_to_file(&cache_file).unwrap();
        assert!(!reg.is_dirty());

        let loaded = SubcommandRegistry::load_from_file(&cache_file);
        assert!(loaded.lookup(b"mytool", &[b"service"], b"status"));

        // Removing the binary invalidates the cached entry on next load.
        fs::remove_file(&fake_bin).unwrap();
        let invalidated = SubcommandRegistry::load_from_file(&cache_file);
        assert!(!invalidated.lookup(b"mytool", &[b"service"], b"status"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_command_and_nested_parents_skipping_wrappers() {
        assert_eq!(
            parse_command_and_parents(b"sudo /usr/bin/docker compose ", &[]),
            Some((b"docker".to_vec(), vec![b"compose".to_vec()]))
        );
        assert_eq!(
            parse_command_and_parents(b"FOO=1 mywrap nix flake ", &[b"mywrap"]),
            Some((b"nix".to_vec(), vec![b"flake".to_vec()]))
        );
        assert_eq!(
            parse_command_and_parents(b"ls | git ", &[]),
            Some((b"git".to_vec(), vec![]))
        );
    }
}
