//! Fast pure-Rust parser for `$LS_COLORS` / `$ZLS_COLORS` (inspired by `fzftab`).
//!
//! Used to apply native ANSI colors to Rust filesystem completions without
//! running shell glob loops or spawning external binaries.

use std::collections::HashMap;

/// Parsed `$LS_COLORS` / `$ZLS_COLORS` style table.
#[derive(Debug, Default, Clone)]
pub struct LsColors {
    raw: String,
    dir: Option<String>,
    symlink: Option<String>,
    exec: Option<String>,
    fifo: Option<String>,
    sock: Option<String>,
    orphan: Option<String>,
    /// Map of lowercase extension (without leading `*.`, e.g. `"rs"`) to ANSI SGR code.
    exts: HashMap<String, String>,
}

impl LsColors {
    /// Parse an `$LS_COLORS` or `$ZLS_COLORS` specification string.
    pub fn parse(spec: &str) -> Self {
        let mut out = Self {
            raw: spec.to_string(),
            ..Default::default()
        };

        for part in spec.split(':') {
            let Some((key, val)) = part.split_once('=') else {
                continue;
            };
            if val.is_empty() || val == "0" || val == "00" {
                continue;
            }
            match key {
                "di" => out.dir = Some(val.to_string()),
                "ln" => out.symlink = Some(val.to_string()),
                "ex" => out.exec = Some(val.to_string()),
                "pi" => out.fifo = Some(val.to_string()),
                "so" => out.sock = Some(val.to_string()),
                "or" => out.orphan = Some(val.to_string()),
                _ => {
                    if let Some(ext) = key.strip_prefix("*.") {
                        out.exts.insert(ext.to_ascii_lowercase(), val.to_string());
                    }
                }
            }
        }
        out
    }

    /// Whether this table was parsed from the exact same raw spec string.
    pub fn matches_raw(&self, spec: &str) -> bool {
        self.raw == spec
    }

    /// Return the ANSI SGR code (e.g. `"01;34"`) for a filesystem entry, if any.
    pub fn sgr_for(&self, name: &str, is_dir: bool, is_symlink: bool, is_exec: bool) -> Option<&str> {
        if is_dir {
            return self.dir.as_deref();
        }
        if is_symlink {
            return self.symlink.as_deref();
        }
        if is_exec {
            return self.exec.as_deref();
        }
        if let Some(dot) = name.rfind('.') {
            let ext = name[dot + 1..].to_ascii_lowercase();
            if let Some(code) = self.exts.get(&ext) {
                return Some(code.as_str());
            }
        }
        None
    }

    /// Convert a parsed table into a Zsh `list-colors` array entry specification
    /// for a single entry display string (wrapped in ANSI `\x1b[...m...\x1b[0m`).
    pub fn colorize(&self, text: &str, name: &str, is_dir: bool, is_symlink: bool, is_exec: bool) -> String {
        if let Some(code) = self.sgr_for(name, is_dir, is_symlink, is_exec) {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_types_and_extensions() {
        let ls = LsColors::parse("di=01;34:ln=01;36:ex=01;32:*.rs=38;5;208:*.tar.gz=01;31:");
        assert_eq!(ls.sgr_for("src", true, false, false), Some("01;34"));
        assert_eq!(ls.sgr_for("link", false, true, false), Some("01;36"));
        assert_eq!(ls.sgr_for("run", false, false, true), Some("01;32"));
        assert_eq!(ls.sgr_for("main.rs", false, false, false), Some("38;5;208"));
        assert_eq!(ls.sgr_for("notes.txt", false, false, false), None);
        assert_eq!(
            ls.colorize("src/", "src", true, false, false),
            "\x1b[01;34msrc/\x1b[0m"
        );
    }
}
