//! Completion and autosuggestion builtin: `zsh-pulse-complete`.

use std::sync::Mutex;
use zsh_abi::{guard, raw::CStr};

use crate::{char_offsets_into, engine, zsh};

/// Reusable scratch buffers for `zsh-pulse-complete --autosuggest`.
struct CompleteScratch {
    buffer: Vec<u8>,
    cursor_bytes: Vec<u8>,
    offsets: Vec<u32>,
    ghost_buf: Vec<u8>,
    #[cfg(feature = "autocomplete")]
    ipc_buf: Vec<u8>,
    #[cfg(feature = "autocomplete")]
    ipc_field: Vec<u8>,
}

impl CompleteScratch {
    const fn new() -> Self {
        Self {
            buffer: Vec::new(),
            cursor_bytes: Vec::new(),
            offsets: Vec::new(),
            ghost_buf: Vec::new(),
            #[cfg(feature = "autocomplete")]
            ipc_buf: Vec::new(),
            #[cfg(feature = "autocomplete")]
            ipc_field: Vec::new(),
        }
    }
}

static COMPLETE_SCRATCH: Mutex<CompleteScratch> = Mutex::new(CompleteScratch::new());

/// The completion builtin name: `zsh-pulse-complete`.
pub static BUILTIN_COMPLETE: CStr = CStr::new(c"zsh-pulse-complete");

/// `zsh-pulse-complete` — computes completion candidates and ghost text.
///
/// It reads live `BUFFER` and `CURSOR` from ZLE, queries the engine,
/// and writes the results to Zsh parameters:
/// - `_zsh_pulse_matches`: candidate values to insert
/// - `_zsh_pulse_descriptions`: candidate formatted descriptions for menus
/// - `_zsh_pulse_autosuggestion`: inline ghost text suffix
pub unsafe extern "C" fn complete_builtin(
    _nam: *mut std::ffi::c_char,
    args: *mut *mut std::ffi::c_char,
    _ops: zsh_abi::Options,
    _len: std::ffi::c_int,
) -> std::ffi::c_int {
    guard(0, || {
        if zsh_abi::is_degraded() {
            return 0;
        }

        let Some(api) = zsh() else {
            return 0;
        };

        // Parse optional arguments
        let mut max_candidates = 16usize;
        let mut histfile_arg: Option<std::path::PathBuf> = None;
        let mut autosuggest_only = false;
        let mut history_only = false;
        let mut paths_only = false;
        let mut refresh_history = false;
        let mut flush_subcommands = false;
        let mut index_path = false;
        let mut cache_clear = false;
        let mut cache_narrow = false;
        let mut cache_store_file: Option<std::path::PathBuf> = None;
        #[cfg(feature = "autocomplete")]
        let mut ta_ipc_init = false;
        #[cfg(feature = "autocomplete")]
        let mut ta_req_write = false;
        #[cfg(feature = "autocomplete")]
        let mut ta_req_read = false;
        #[cfg(feature = "autocomplete")]
        let mut ta_req_has_newer: Option<u64> = None;
        #[cfg(feature = "autocomplete")]
        let mut ta_reply_reset = false;
        #[cfg(feature = "autocomplete")]
        let mut ta_reply_commit = false;
        #[cfg(feature = "autocomplete")]
        let mut ta_reply_store = false;
        let mut set_cwd = false;
        let mut record_exit: Option<i32> = None;

        if !args.is_null() {
            // Safety: args is handed directly by zsh to the builtin handler.
            let iter = unsafe { crate::RawArgIter::new(args) };
            for arg in iter {
                let bytes = arg.to_bytes();
                if let Some(feat) = bytes.strip_prefix(b"--has-feature=") {
                    let has = (feat == b"highlight" && cfg!(feature = "highlight"))
                        || (feat == b"autocomplete" && cfg!(feature = "autocomplete"))
                        || ((feat == b"history" || feat == b"history-navigation")
                            && cfg!(any(feature = "history", feature = "history-navigation")));
                    return if has { 0 } else { 1 };
                } else if let Some(num) = bytes.strip_prefix(b"--max=") {
                    if let Ok(s) = std::str::from_utf8(num) {
                        if let Ok(n) = s.parse::<usize>() {
                            max_candidates = n.clamp(1, 128);
                        }
                    }
                } else if let Some(path) = bytes.strip_prefix(b"--histfile=") {
                    if let Ok(s) = std::str::from_utf8(path) {
                        histfile_arg = Some(std::path::PathBuf::from(s));
                    }
                } else if bytes == b"--is-menu-active" {
                    return if api.is_menu_active() { 0 } else { 1 };
                } else if bytes == b"--autosuggest" {
                    autosuggest_only = true;
                } else if bytes == b"--history-only" {
                    history_only = true;
                } else if bytes == b"--paths-only" {
                    paths_only = true;
                } else if bytes == b"--refresh-history" {
                    refresh_history = true;
                } else if bytes == b"--flush-subcommands" {
                    flush_subcommands = true;
                } else if bytes == b"--index-path" {
                    index_path = true;
                } else if bytes == b"--cache-clear" {
                    cache_clear = true;
                } else if bytes == b"--cache-narrow" {
                    cache_narrow = true;
                } else if bytes == b"--set-cwd" {
                    set_cwd = true;
                } else if let Some(rc) = bytes.strip_prefix(b"--record-history=") {
                    if let Ok(s) = std::str::from_utf8(rc) {
                        record_exit = s.parse::<i32>().ok();
                    }
                } else if let Some(p) = bytes.strip_prefix(b"--cache-store=") {
                    if let Ok(s) = std::str::from_utf8(p) {
                        cache_store_file = Some(std::path::PathBuf::from(s));
                    }
                } else {
                    #[cfg(feature = "autocomplete")]
                    if bytes == b"--ta-ipc-init" {
                        ta_ipc_init = true;
                    } else if bytes == b"--ta-req-write" {
                        ta_req_write = true;
                    } else if bytes == b"--ta-req-read" {
                        ta_req_read = true;
                    } else if let Some(g) = bytes.strip_prefix(b"--ta-req-has-newer=") {
                        if let Ok(s) = std::str::from_utf8(g) {
                            ta_req_has_newer = s.parse::<u64>().ok();
                        }
                    } else if bytes == b"--ta-reply-reset" {
                        ta_reply_reset = true;
                    } else if bytes == b"--ta-reply-commit" {
                        ta_reply_commit = true;
                    } else if bytes == b"--ta-reply-store" {
                        ta_reply_store = true;
                    }
                }
            }
        }

        if cache_clear {
            engine().clear_completion_cache();
            return 0;
        }

        #[cfg(feature = "autocomplete")]
        {
            if ta_ipc_init {
                let Some((req_fd, reply_fd)) = crate::ipc::init() else {
                    return 1;
                };
                let req_s = std::ffi::CString::new(req_fd.to_string()).unwrap_or_default();
                let reply_s = std::ffi::CString::new(reply_fd.to_string()).unwrap_or_default();
                api.set_param_array(c"_ZSH_PULSE_TA_IPC_FDS", &[&req_s, &reply_s]);
                return 0;
            }
            if ta_req_write {
                let Ok(mut scratch) = COMPLETE_SCRATCH.lock() else {
                    return 1;
                };
                let CompleteScratch {
                    ipc_buf, ipc_field, ..
                } = &mut *scratch;
                ipc_buf.clear();

                let generation = api
                    .read_param_i64(c"_ZSH_PULSE_TA_GEN", ipc_field)
                    .unwrap_or(0)
                    .max(0) as u64;
                if generation == 0 {
                    return 1;
                }

                let mut push_field = |name: &std::ffi::CStr, default: &[u8]| {
                    ipc_field.clear();
                    if api.read_param_bytes(name, ipc_field).is_some() && !ipc_field.is_empty() {
                        ipc_buf.extend_from_slice(ipc_field);
                    } else {
                        ipc_buf.extend_from_slice(default);
                    }
                    ipc_buf.push(0);
                };
                push_field(c"_ZSH_PULSE_TA_GEN", b"0");
                push_field(c"PWD", b"");
                push_field(c"LINES", b"24");
                push_field(c"BUFFERLINES", b"1");
                push_field(c"COLUMNS", b"80");
                push_field(c"CURSOR", b"0");
                push_field(c"BUFFER", b"");
                // Remove trailing NUL separator after the last field.
                let _ = ipc_buf.pop();

                return if crate::ipc::write_req(generation, ipc_buf) {
                    0
                } else {
                    1
                };
            }
            if ta_req_read {
                let Ok(mut scratch) = COMPLETE_SCRATCH.lock() else {
                    return 1;
                };
                if !crate::ipc::read_req(&mut scratch.ipc_buf) {
                    return 1;
                }
                let mut fields: Vec<std::ffi::CString> = Vec::with_capacity(7);
                for part in scratch.ipc_buf.splitn(7, |&b| b == 0) {
                    fields.push(std::ffi::CString::new(part).unwrap_or_default());
                }
                if fields.len() != 7 {
                    return 1;
                }
                let refs: Vec<&std::ffi::CStr> = fields.iter().map(|s| s.as_c_str()).collect();
                api.set_param_array(c"_ZSH_PULSE_TA_REQ_FIELDS", &refs);
                return 0;
            }
            if let Some(last_gen) = ta_req_has_newer {
                return if crate::ipc::has_newer_req(last_gen) {
                    0
                } else {
                    1
                };
            }
            if ta_reply_reset {
                return if crate::ipc::reply_reset() { 0 } else { 1 };
            }
            if ta_reply_commit {
                return if crate::ipc::reply_commit() { 0 } else { 1 };
            }
            if ta_reply_store {
                let Ok(mut scratch) = COMPLETE_SCRATCH.lock() else {
                    return 1;
                };
                if !crate::ipc::reply_read_and_rewind(&mut scratch.ipc_buf) {
                    return 1;
                }
                store_reply_bytes(api, &scratch.ipc_buf);
                return 0;
            }
        }

        if set_cwd {
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            if let Some(pwd) = api.get_param_string(c"PWD") {
                engine().set_current_cwd(pwd.into_bytes());
            }
            return 0;
        }

        if let Some(exit_code) = record_exit {
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            {
                let mut cmd = Vec::new();
                let _ = api.read_param_bytes(c"_ZSH_PULSE_LAST_CMD", &mut cmd);
                let cwd = api
                    .get_param_string(c"PWD")
                    .map(String::into_bytes)
                    .unwrap_or_default();
                if !cmd.is_empty() {
                    engine().record_history_entry(cmd, cwd, exit_code);
                }
            }
            return 0;
        }

        if flush_subcommands {
            engine().flush_subcommands();
            return 0;
        }

        if index_path {
            if let Some(path_env) = api.get_param_string(c"PATH") {
                engine().ensure_command_index(path_env.as_bytes());
            }
            return 0;
        }

        // Store NUL-delimited REC stream from the async zpty worker into Rust cache
        // AND passively feed the dynamic SubcommandRegistry (zero extra forks/queries).
        if let Some(reply_path) = cache_store_file {
            if let Ok(data) = std::fs::read(&reply_path) {
                store_reply_bytes(api, &data);
            }
            return 0;
        }

        // Fast fuzzy narrowing against the cached native compsys batch (< 10 us).
        if cache_narrow {
            let mut scratch = COMPLETE_SCRATCH.lock().unwrap_or_else(|e| e.into_inner());
            let _ = api.read_param_bytes(c"_ZSH_PULSE_TA_CACHE_CTX", &mut scratch.buffer);
            let mut widx_scratch = Vec::new();
            let widx = api
                .read_param_i64(c"_ZSH_PULSE_TA_CACHE_WIDX", &mut widx_scratch)
                .unwrap_or(0)
                .max(0) as usize;
            let mut query = Vec::new();
            let _ = api.read_param_bytes(c"_ZSH_PULSE_TA_CACHE_QUERY", &mut query);
            let cwd = api
                .get_param_string(c"PWD")
                .map(String::into_bytes)
                .unwrap_or_default();
            let Some(hits) = engine().narrow_cached_completions(
                &cwd,
                &scratch.buffer,
                widx,
                &query,
                max_candidates,
            ) else {
                return 1;
            };
            if hits.is_empty() {
                return 1;
            }
            let mut match_cstrs = Vec::with_capacity(hits.len());
            let mut desc_cstrs = Vec::with_capacity(hits.len());
            for item in &hits {
                if let Ok(m) = std::ffi::CString::new(item.value.as_bytes()) {
                    let d = std::ffi::CString::new(item.display.as_bytes()).unwrap_or_default();
                    match_cstrs.push(m);
                    desc_cstrs.push(d);
                }
            }
            let match_refs: Vec<&std::ffi::CStr> = match_cstrs.iter().map(|c| c.as_c_str()).collect();
            let desc_refs: Vec<&std::ffi::CStr> = desc_cstrs.iter().map(|c| c.as_c_str()).collect();
            api.set_param_array(c"_zsh_pulse_matches", &match_refs);
            api.set_param_array(c"_zsh_pulse_descriptions", &desc_refs);
            return 0;
        }

        // Explicit history refresh (called synchronously from precmd/line-init,
        // never from keystrokes or background threads).
        if refresh_history {
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            if let Some(hf) = histfile_arg {
                engine().ensure_history_loaded(&hf);
            } else if let Some(hf_str) = api.get_param_string(c"HISTFILE") {
                engine().ensure_history_loaded(std::path::Path::new(&hf_str));
            }
            return 0;
        }

        // Fast zero-I/O, reused-buffer autosuggestion path.
        #[cfg(feature = "autocomplete")]
        if autosuggest_only {
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            engine().ensure_history_loaded_once(|| {
                histfile_arg
                    .or_else(|| api.get_param_string(c"HISTFILE").map(std::path::PathBuf::from))
            });

            let mut scratch = COMPLETE_SCRATCH.lock().unwrap_or_else(|e| e.into_inner());
            let cursor = api
                .read_param_i64(c"CURSOR", &mut scratch.cursor_bytes)
                .unwrap_or(0);
            let _ = api.read_param_bytes(c"BUFFER", &mut scratch.buffer);
            let c_val = cursor.max(0);
            let cursor_idx = if scratch.buffer.is_ascii() {
                usize::try_from(c_val)
                    .unwrap_or(0)
                    .min(scratch.buffer.len())
            } else {
                let CompleteScratch {
                    buffer, offsets, ..
                } = &mut *scratch;
                char_offsets_into(offsets, buffer);
                offsets
                    .partition_point(|&chars| (chars as i64) < c_val)
                    .min(buffer.len())
            };

            let ghost = engine().autosuggest_history(&scratch.buffer, cursor_idx);
            scratch.ghost_buf.clear();
            if let Some(ref s) = ghost {
                if !s.as_bytes().contains(&0) {
                    scratch.ghost_buf.extend_from_slice(s.as_bytes());
                }
            }
            scratch.ghost_buf.push(0);
            if let Ok(cstr) = std::ffi::CStr::from_bytes_with_nul(&scratch.ghost_buf) {
                api.set_param_string(c"_zsh_pulse_autosuggestion", cstr);
            }
            return 0;
        }

        #[cfg(not(feature = "autocomplete"))]
        if autosuggest_only {
            return 0;
        }

        let mut buffer = Vec::new();
        let _ = api.read_param_bytes(c"BUFFER", &mut buffer);

        let mut scratch = Vec::new();
        let cursor = api.read_param_i64(c"CURSOR", &mut scratch).unwrap_or(0);
        let c_val = cursor.max(0);
        let cursor_idx = if buffer.is_ascii() {
            usize::try_from(c_val).unwrap_or(0).min(buffer.len())
        } else {
            let mut offsets = Vec::new();
            char_offsets_into(&mut offsets, &buffer);
            offsets
                .partition_point(|&chars| (chars as i64) < c_val)
                .min(buffer.len())
        };

        let cwd = api
            .get_param_string(c"PWD")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"))
            });
        let home = api
            .get_param_string(c"HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/home"));

        #[cfg(any(feature = "history", feature = "history-navigation"))]
        if let Some(hf) = histfile_arg {
            engine().ensure_history_loaded(&hf);
        } else if let Some(hf_str) = api.get_param_string(c"HISTFILE") {
            engine().ensure_history_loaded(std::path::Path::new(&hf_str));
        }

        #[cfg(not(any(feature = "history", feature = "history-navigation")))]
        let _ = histfile_arg;

        let outcome = {
            #[cfg(any(feature = "history", feature = "history-navigation"))]
            if history_only {
                engine().complete_history(&buffer, cursor_idx, cwd, home, max_candidates)
            } else {
                #[cfg(feature = "autocomplete")]
                {
                    if paths_only {
                        engine().complete_paths(&buffer, cursor_idx, cwd, home, max_candidates)
                    } else {
                        engine().complete(&buffer, cursor_idx, cwd, home, max_candidates)
                    }
                }
                #[cfg(not(feature = "autocomplete"))]
                {
                    let _ = (paths_only, max_candidates);
                    completion::CompletionOutcome {
                        candidates: Vec::new(),
                        autosuggestion: None,
                        word_start: 0,
                        word_end: 0,
                    }
                }
            }

            #[cfg(not(any(feature = "history", feature = "history-navigation")))]
            {
                let _ = history_only;
                if paths_only {
                    engine().complete_paths(&buffer, cursor_idx, cwd, home, max_candidates)
                } else {
                    engine().complete(&buffer, cursor_idx, cwd, home, max_candidates)
                }
            }
        };

        let mut match_cstrs = Vec::with_capacity(outcome.candidates.len());
        let mut desc_cstrs = Vec::with_capacity(outcome.candidates.len());
        let mut kind_cstrs = Vec::with_capacity(outcome.candidates.len());

        for c in &outcome.candidates {
            if let Ok(m) = std::ffi::CString::new(c.value.as_bytes()) {
                let desc_fmt = format!("{:<20} -- {}", c.display, c.description);
                let d = std::ffi::CString::new(desc_fmt.as_bytes()).unwrap_or_default();
                let k = std::ffi::CString::new(c.kind.as_str()).unwrap_or_default();
                match_cstrs.push(m);
                desc_cstrs.push(d);
                kind_cstrs.push(k);
            }
        }

        let match_refs: Vec<&std::ffi::CStr> = match_cstrs.iter().map(|c| c.as_c_str()).collect();
        let desc_refs: Vec<&std::ffi::CStr> = desc_cstrs.iter().map(|c| c.as_c_str()).collect();
        let kind_refs: Vec<&std::ffi::CStr> = kind_cstrs.iter().map(|c| c.as_c_str()).collect();

        api.set_param_array(c"_zsh_pulse_matches", &match_refs);
        api.set_param_array(c"_zsh_pulse_descriptions", &desc_refs);
        api.set_param_array(c"_zsh_pulse_kinds", &kind_refs);

        let ghost_cstr = match outcome.autosuggestion {
            Some(ref s) => std::ffi::CString::new(s.as_bytes()).unwrap_or_default(),
            None => std::ffi::CString::default(),
        };
        api.set_param_string(c"_zsh_pulse_autosuggestion", &ghost_cstr);

        0
    })
}

/// Check whether a `compadd` option token carries `-f` (file completion),
/// accounting for combined short flags like `-fQ` or `-Qf`.
fn opt_has_file_flag(opt: &[u8]) -> bool {
    if opt == b"-f" {
        return true;
    }
    if opt.len() < 2 || opt[0] != b'-' || opt[1] == b'-' {
        return false;
    }
    for &b in &opt[1..] {
        // Stop scanning at flags that consume the remainder of the token as an argument.
        if matches!(
            b,
            b'P' | b'S'
                | b'p'
                | b's'
                | b'i'
                | b'I'
                | b'd'
                | b'J'
                | b'V'
                | b'X'
                | b'x'
                | b'r'
                | b'R'
                | b'W'
                | b'F'
                | b'M'
                | b'E'
                | b'O'
                | b'D'
                | b'A'
        ) {
            return false;
        }
        if b == b'f' {
            return true;
        }
    }
    false
}

/// Returns `true` when `bytes` contain no quotes, escapes, or shell control
/// operators that would make simple space-based cache context splitting unsafe.
fn is_safe_cache_text(bytes: &[u8]) -> bool {
    !bytes.iter().any(|&b| {
        matches!(
            b,
            b'\'' | b'"' | b'\\' | b'$' | b'`' | b';' | b'|' | b'&' | b'('
        )
    })
}

/// Returns `true` when a `compadd` option token consumes the next argument token
/// (handles standalone flags like `-S` as well as combined short flags like `-fS`).
fn opt_takes_next_arg(opt: &[u8]) -> bool {
    if opt == b"-ld" {
        return true;
    }
    if opt.len() < 2 || opt[0] != b'-' || opt[1] == b'-' {
        return false;
    }
    let last = opt[opt.len() - 1];
    matches!(
        last,
        b'P' | b'S'
            | b'p'
            | b's'
            | b'i'
            | b'I'
            | b'd'
            | b'r'
            | b'R'
            | b'W'
            | b'F'
            | b'M'
            | b'E'
            | b'O'
            | b'D'
            | b'A'
    ) && !opt[1..opt.len() - 1].iter().any(|&b| {
        matches!(
            b,
            b'P' | b'S'
                | b'p'
                | b's'
                | b'i'
                | b'I'
                | b'd'
                | b'J'
                | b'V'
                | b'X'
                | b'x'
                | b'r'
                | b'R'
                | b'W'
                | b'F'
                | b'M'
                | b'E'
                | b'O'
                | b'D'
                | b'A'
        )
    })
}

/// Parse NUL-delimited `REC` records written by `_zsh_pulse_ta_record_compadd`
/// into cached completion items (capped at 512), raw `RecGroup` records for
/// passive subcommand learning, and whether the item cache cap was hit.
fn parse_rec_stream(data: &[u8]) -> (Vec<completion::CachedItem>, Vec<completion::RecGroup>, bool) {
    let mut fields = data.split(|&b| b == 0);
    let mut items = Vec::new();
    let mut groups = Vec::new();
    let mut truncated = false;
    while let Some(tag) = fields.next() {
        if tag.is_empty() {
            continue;
        }
        if tag != b"REC" {
            break;
        }
        let n_opts: usize = fields
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut group = String::new();
        let mut tag_name = String::new();
        let mut has_files_opt = false;
        let mut expect_kind: u8 = 0; // 1 = -X/-x heading, 2 = -J/-V tag, 3 = skip value
        for _ in 0..n_opts {
            let Some(opt) = fields.next() else {
                return (items, groups, truncated);
            };
            match expect_kind {
                1 => {
                    group = String::from_utf8_lossy(opt).into_owned();
                    expect_kind = 0;
                    continue;
                }
                2 => {
                    tag_name = String::from_utf8_lossy(opt).into_owned();
                    expect_kind = 0;
                    continue;
                }
                3 => {
                    expect_kind = 0;
                    continue;
                }
                _ => {}
            }
            if opt == b"-X" || opt == b"-x" {
                expect_kind = 1;
            } else if opt == b"-J" || opt == b"-V" {
                expect_kind = 2;
            } else if let Some(rest) = opt.strip_prefix(b"-X").or_else(|| opt.strip_prefix(b"-x")) {
                group = String::from_utf8_lossy(rest).into_owned();
            } else if let Some(rest) = opt.strip_prefix(b"-J").or_else(|| opt.strip_prefix(b"-V")) {
                tag_name = String::from_utf8_lossy(rest).into_owned();
            } else {
                if opt_has_file_flag(opt) {
                    has_files_opt = true;
                }
                if opt_takes_next_arg(opt) {
                    expect_kind = 3;
                }
            }
        }
        let disp_flag = fields.next().unwrap_or(&[]);
        let has_disp = !disp_flag.is_empty();
        let n_disp: usize = fields
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut disps = Vec::with_capacity(n_disp.min(128));
        for _ in 0..n_disp {
            let Some(d) = fields.next() else {
                return (items, groups, truncated);
            };
            disps.push(String::from_utf8_lossy(d).into_owned());
        }
        let n_matches: usize = fields
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut rec_matches = Vec::with_capacity(n_matches.min(300));
        for idx in 0..n_matches {
            let Some(m) = fields.next() else {
                return (items, groups, truncated);
            };
            let value = String::from_utf8_lossy(m).into_owned();
            if items.len() < 512 {
                let display = disps.get(idx).cloned().unwrap_or_else(|| value.clone());
                items.push(completion::CachedItem {
                    value: value.clone(),
                    display,
                    group: group.clone(),
                });
            } else {
                truncated = true;
            }
            if rec_matches.len() <= 300 {
                rec_matches.push(value);
            }
        }
        if !rec_matches.is_empty() {
            groups.push(completion::RecGroup {
                heading: group,
                tag: tag_name,
                has_files_opt,
                has_disp,
                matches: rec_matches,
            });
        }
    }
    (items, groups, truncated)
}

fn store_reply_bytes(api: &zsh_abi::Api, data: &[u8]) {
    let cwd = api
        .get_param_string(c"PWD")
        .map(String::into_bytes)
        .unwrap_or_default();
    let mut ctx_buf = Vec::new();
    let _ = api.read_param_bytes(c"_ZSH_PULSE_TA_CACHE_CTX", &mut ctx_buf);
    let mut widx_scratch = Vec::new();
    let widx = api
        .read_param_i64(c"_ZSH_PULSE_TA_CACHE_WIDX", &mut widx_scratch)
        .unwrap_or(0)
        .max(0) as usize;
    let (items, groups, truncated) = parse_rec_stream(data);
    let mut partial_scratch = Vec::new();
    let partial = api
        .read_param_i64(c"_ZSH_PULSE_TA_APPLY_PARTIAL", &mut partial_scratch)
        .unwrap_or(0);
    let mut base_query = Vec::new();
    let _ = api.read_param_bytes(c"_ZSH_PULSE_TA_CACHE_QUERY", &mut base_query);
    let cache_eligible = partial == 0
        && !truncated
        && !items.is_empty()
        && groups.len() == 1
        && !groups[0].has_files_opt
        && is_safe_cache_text(&ctx_buf)
        && is_safe_cache_text(&base_query);
    if cache_eligible {
        engine().cache_completions(cwd, ctx_buf.clone(), widx, base_query, items);
    }
    if !groups.is_empty() {
        let wrapper_refs = crate::extra_wrappers();
        if let Some((cmd, parents)) = completion::parse_command_and_parents(&ctx_buf, wrapper_refs)
        {
            let path_env = api.get_param_string(c"PATH").map(String::into_bytes);
            for grp in &groups {
                engine().learn_subcommands(&cmd, &parents, grp, path_env.as_deref());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rec_stream_skips_values_for_value_taking_flags() {
        // REC \0 5 \0 -S \0 -f \0 -P \0 -J \0 -fQ \0 "" \0 0 \0 1 \0 foo \0
        let stream = b"REC\05\0-S\0-f\0-P\0-J\0-fS\0\00\01\0foo\0";
        let (items, groups, truncated) = parse_rec_stream(stream);
        assert!(!truncated);
        assert_eq!(items.len(), 1);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].tag.is_empty(), "-J consumed by -P must not set tag");
        assert!(groups[0].has_files_opt, "-fS must still detect -f");

        let no_file = b"REC\04\0-S\0-f\0-P\0-J\0\00\01\0foo\0";
        let (_, groups2, _) = parse_rec_stream(no_file);
        assert!(!groups2[0].has_files_opt, "-f consumed by -S must not set has_files_opt");
        assert!(groups2[0].tag.is_empty());
    }

    #[test]
    fn parse_rec_stream_marks_truncated_when_over_item_cap() {
        let mut stream = Vec::new();
        stream.extend_from_slice(b"REC\00\0\00\0520\0");
        for i in 0..520 {
            stream.extend_from_slice(format!("item{i}\0").as_bytes());
        }
        let (items, _, truncated) = parse_rec_stream(&stream);
        assert_eq!(items.len(), 512);
        assert!(truncated);
    }

    #[test]
    fn safe_cache_text_rejects_quotes_and_operators() {
        assert!(is_safe_cache_text(b"nix build "));
        assert!(is_safe_cache_text(b"git"));
        assert!(!is_safe_cache_text(b"ls \"my dir/"));
        assert!(!is_safe_cache_text(b"ls foo\\ "));
        assert!(!is_safe_cache_text(b"echo $HOME"));
        assert!(!is_safe_cache_text(b"a | b"));
    }
}
