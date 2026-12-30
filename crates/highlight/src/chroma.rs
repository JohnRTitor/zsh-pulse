//! Zero-allocation shell grammar invariants and dynamic subcommand styling.
//!
//! Contains **no hardcoded per-CLI subcommand lists**. Only language-level
//! Zsh/POSIX invariants live here:
//! - reserved/compound keywords (`if`, `then`, `elif`, `else`, `do`, `while`, ...)
//! - precommand modifiers (`sudo`, `env`, `command`, `builtin`, `exec`, ...),
//!   extensible at runtime via `ZSH_PULSE_WRAPPERS`.
//!
//! Subcommand recognition is delegated through [`SubcommandLookup`], which is
//! fed dynamically from Zsh's own completion output (and optionally external
//! declarative specs such as `carapace-spec` or `usage`).

use lexer::{Token, TokenKind};

use crate::{HighlightSpan, StyleId};

/// Built-in precommand wrappers whose following non-flag word is still a command.
pub const PRECOMMAND_WRAPPERS: &[&[u8]] = &[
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

/// Compound shell keywords after which the next word is in command position.
pub const COMPOUND_KEYWORDS: &[&[u8]] = &[
    b"if", b"then", b"elif", b"else", b"do", b"while", b"until", b"select", b"!",
];

/// Maximum subcommand nesting depth queried per command segment.
/// Covers deep trees like `docker compose up` or `nix flake check` without
/// scanning arbitrarily long argument lists.
pub const MAX_SUBCOMMAND_DEPTH: usize = 3;

/// Dynamic provider for subcommand validation.
///
/// Implementations must be fast (O(1) in-memory lookup) and never block on I/O
/// or spawn processes, as [`apply_chromas`] runs on the interactive redraw path.
pub trait SubcommandLookup {
    /// Returns `true` if `candidate` is a known subcommand of `cmd` given the
    /// preceding nested subcommand path `parents` (e.g. `("docker", &["compose"], "up")`).
    fn is_subcommand(&self, cmd: &[u8], parents: &[&[u8]], candidate: &[u8]) -> bool;
}

/// No-op [`SubcommandLookup`] used when no dynamic registry is attached.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSubcommands;

impl SubcommandLookup for NoSubcommands {
    #[inline]
    fn is_subcommand(&self, _cmd: &[u8], _parents: &[&[u8]], _candidate: &[u8]) -> bool {
        false
    }
}

/// Return the command basename (e.g. `/usr/bin/git` -> `git`).
#[inline]
pub fn command_basename(cmd: &[u8]) -> &[u8] {
    cmd.iter()
        .rposition(|&b| b == b'/')
        .map_or(cmd, |idx| &cmd[idx + 1..])
}

/// Whether `word` is a built-in or user-configured precommand wrapper.
#[inline]
pub fn is_wrapper(word: &[u8], extra_wrappers: &[&[u8]]) -> bool {
    PRECOMMAND_WRAPPERS.contains(&word) || extra_wrappers.contains(&word)
}

/// Apply shell grammar invariants and dynamic subcommand highlights onto `spans`.
///
/// Updates existing spans in place with zero heap allocations:
/// - compound keywords (`if`, `then`, `elif`, `else`, `do`, `while`, `until`,
///   `select`, `!`) style as [`StyleId::ReservedWord`],
/// - precommand modifiers (`sudo`, `env`, `command`, ..., plus `extra_wrappers`)
///   preserve command context for the wrapped command,
/// - nested subcommands confirmed by `lookup` style as [`StyleId::Subcommand`],
///   stopping as soon as a non-subcommand argument is encountered.
pub fn apply_chromas<L: SubcommandLookup + ?Sized>(
    spans: &mut [HighlightSpan],
    buffer: &[u8],
    tokens: &[Token],
    extra_wrappers: &[&[u8]],
    lookup: &L,
) {
    let mut active_cmd: Option<&[u8]> = None;
    let mut parents: [&[u8]; MAX_SUBCOMMAND_DEPTH] = [&[]; MAX_SUBCOMMAND_DEPTH];
    let mut parent_len: usize = 0;
    let mut expect_subcmd = false;
    let mut after_wrapper = false;

    for t in tokens {
        if t.kind == TokenKind::Operator {
            active_cmd = None;
            parent_len = 0;
            expect_subcmd = false;
            after_wrapper = false;
            continue;
        }
        let Some(text) = t.bytes(buffer) else {
            continue;
        };

        if t.kind == TokenKind::Command || after_wrapper {
            if t.kind == TokenKind::Option {
                continue;
            }
            if COMPOUND_KEYWORDS.contains(&text) {
                restyle_span(spans, t.start, t.end, StyleId::ReservedWord);
                active_cmd = None;
                parent_len = 0;
                expect_subcmd = false;
                after_wrapper = true;
                continue;
            }
            if is_wrapper(text, extra_wrappers) {
                active_cmd = None;
                parent_len = 0;
                expect_subcmd = false;
                after_wrapper = true;
                continue;
            }
            after_wrapper = false;
            active_cmd = Some(command_basename(text));
            parent_len = 0;
            expect_subcmd = true;
            continue;
        }

        if expect_subcmd && t.kind == TokenKind::Word {
            if let Some(cmd) = active_cmd {
                if lookup.is_subcommand(cmd, &parents[..parent_len], text) {
                    restyle_span(spans, t.start, t.end, StyleId::Subcommand);
                    if parent_len < MAX_SUBCOMMAND_DEPTH {
                        parents[parent_len] = text;
                        parent_len += 1;
                    } else {
                        expect_subcmd = false;
                    }
                    continue;
                }
            }
            // Stop probing after the first non-subcommand positional word so
            // later arguments (e.g. `git commit -m add`) are never misclassified.
            expect_subcmd = false;
        }
    }
}

/// Restyle any span that matches `[start, end)` exactly.
fn restyle_span(spans: &mut [HighlightSpan], start: u32, end: u32, style: StyleId) {
    for span in spans.iter_mut() {
        if span.start == start && span.end == end {
            span.style = style;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpanSet;
    use lexer::lex;

    struct FakeLookup;

    impl SubcommandLookup for FakeLookup {
        fn is_subcommand(&self, cmd: &[u8], parents: &[&[u8]], candidate: &[u8]) -> bool {
            matches!(
                (cmd, parents, candidate),
                (b"docker", &[], b"compose")
                    | (b"docker", &[b"compose"], b"up")
                    | (b"git", &[], b"checkout")
                    | (b"nix", &[], b"flake")
                    | (b"nix", &[b"flake"], b"check")
            )
        }
    }

    #[test]
    fn highlights_nested_subcommands_via_lookup_trait() {
        let line = b"docker compose up -d";
        let lexed = lex(line).unwrap();
        let mut spans = SpanSet::from_tokens(&lexed.tokens).spans().to_vec();
        apply_chromas(&mut spans, line, &lexed.tokens, &[], &FakeLookup);
        assert!(
            spans
                .iter()
                .any(|s| s.start == 7 && s.end == 14 && s.style == StyleId::Subcommand)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.start == 15 && s.end == 17 && s.style == StyleId::Subcommand)
        );
    }

    #[test]
    fn stops_probing_after_non_subcommand_argument() {
        let line = b"git main checkout";
        let lexed = lex(line).unwrap();
        let mut spans = SpanSet::from_tokens(&lexed.tokens).spans().to_vec();
        apply_chromas(&mut spans, line, &lexed.tokens, &[], &FakeLookup);
        assert!(
            !spans.iter().any(|s| s.style == StyleId::Subcommand),
            "argument after non-subcommand word must not be styled as subcommand: {spans:?}"
        );
    }

    #[test]
    fn supports_builtin_and_extra_precommand_wrappers() {
        let line = b"mywrap nix flake check";
        let lexed = lex(line).unwrap();
        let mut spans = SpanSet::from_tokens(&lexed.tokens).spans().to_vec();
        apply_chromas(&mut spans, line, &lexed.tokens, &[b"mywrap"], &FakeLookup);
        assert!(
            spans
                .iter()
                .any(|s| s.start == 11 && s.end == 16 && s.style == StyleId::Subcommand)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.start == 17 && s.end == 22 && s.style == StyleId::Subcommand)
        );
    }

    #[test]
    fn compound_keyword_is_reserved_word() {
        let line = b"if true; then echo hi; fi";
        let lexed = lex(line).unwrap();
        let mut spans = SpanSet::from_tokens(&lexed.tokens).spans().to_vec();
        apply_chromas(&mut spans, line, &lexed.tokens, &[], &NoSubcommands);
        assert!(
            spans
                .iter()
                .any(|s| s.start == 0 && s.end == 2 && s.style == StyleId::ReservedWord)
        );
    }

    #[test]
    fn no_subcommands_never_highlights_arbitrary_words() {
        let line = b"git checkout -b feat";
        let lexed = lex(line).unwrap();
        let mut spans = SpanSet::from_tokens(&lexed.tokens).spans().to_vec();
        apply_chromas(&mut spans, line, &lexed.tokens, &[], &NoSubcommands);
        assert!(!spans.iter().any(|s| s.style == StyleId::Subcommand));
    }
}
