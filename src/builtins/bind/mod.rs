//! bind module — pure parsing and listing formats.
//!
//! GNU Bash source ownership:
//! - builtins/bind.def (option grammar, query_bindings/unbind_command/
//!   unbind_keyseq)
//! - bashline.c:4814 isolate_sequence / :4850 bind_keyseq_to_unix_command
//!   (the `-x` argument grammar)
//! - bashline.c:4720 print_unix_command + print_unix_command_map (`-X`
//!   listing format)
//! - The stateful half lives in the executor (`Executor::execute_bind`,
//!   the registry in `crate::shell::bind_registry`); hosts mirror the
//!   registry into their own line-editor keymaps.
//!
//! Probe evidence (WSL GNU bash 5.3.0, target/issue-suites/results/
//! wt100-i185/): `bind -X` prints `"\C-g" "echo bound-c-g"`; `bind -s`
//! prints `"\C-t": "ins-macro"`; `bind -S` prints `\C-t outputs
//! ins-macro`; `-q` answers `NAME can be invoked via "seq", ...` (rc 0)
//! or `NAME is not bound to any keys.` (rc 1) or
//! ``bind: `NAME': unknown function name`` (rc 1); `-p`/`-P`/`-l`/`-v`
//! print to stdout; `-x noquotes` errors with `first non-whitespace
//! character is not '"'`.

use std::io::{self, Write};

mod inputrc;
#[cfg(test)]
mod tests;

pub use inputrc::{
    parse_inputrc, parse_inputrc_with_env, strip_set_keyword, InputrcDiagnostic, InputrcEnv,
    InputrcParsed,
};

mod default_bindings;
mod default_keymaps;
pub use default_bindings::{
    default_bindings_for_keymap, DEFAULT_FUNCTION_BINDINGS, READLINE_FUNCTIONS,
};
pub use default_keymaps::{
    DEFAULT_BINDINGS_EMACS_CTLX, DEFAULT_BINDINGS_EMACS_META, DEFAULT_BINDINGS_VI_INSERT,
    DEFAULT_BINDINGS_VI_MOVEMENT,
};

/// Translate a written key sequence (`\C-b`, `\eOD`, `\e[D`, plain
/// characters) to the raw bytes it dispatches on — the inverse of
/// readline's `_rl_get_keyname` rendering, used to order sequences the
/// way rl_invoking_keyseqs_in_map's byte scan does (lib/readline/bind.c:
/// keys 0..255, submaps recursed in place, so plain byte order of the
/// translated sequence IS the listing order). Inputrc spellings the
/// dumpers never print are accepted too (`\d` for DEL, `\M-x` for the
/// ESC-prefixed meta form, the C-style letter escapes, `\xHH`), since
/// user-registered sequences arrive in the user's own spelling.
pub fn keyseq_bytes(written: &str) -> Vec<u8> {
    let chars: Vec<char> = written.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    // The base byte of a \C- or \M- argument: one character, or an
    // escape pair when the base is itself backslash/quote (\C-\\).
    let read_base = |chars: &[char], i: &mut usize| -> u32 {
        match chars.get(*i) {
            Some('\\') => {
                let base = match chars.get(*i + 1) {
                    Some('\\') => 0x5c,
                    Some('"') => 0x22,
                    _ => 0x5c,
                };
                *i += 2;
                base
            }
            Some(&c) => {
                *i += 1;
                c as u32
            }
            None => 0,
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            i += 1;
            continue;
        }
        match chars.get(i + 1) {
            Some('C') if chars.get(i + 2) == Some(&'-') => {
                i += 3;
                let base = read_base(&chars, &mut i);
                out.push(if base == '?' as u32 {
                    0x7f
                } else {
                    (base & 0x1f) as u8
                });
            }
            Some('M') if chars.get(i + 2) == Some(&'-') => {
                i += 3;
                let base = read_base(&chars, &mut i);
                out.push(0x1b);
                out.push(base as u8);
            }
            Some('e') => {
                out.push(0x1b);
                i += 2;
            }
            Some('d') => {
                out.push(0x7f);
                i += 2;
            }
            Some('\\') => {
                out.push(0x5c);
                i += 2;
            }
            Some('a') => {
                out.push(0x07);
                i += 2;
            }
            Some('b') => {
                out.push(0x08);
                i += 2;
            }
            Some('f') => {
                out.push(0x0c);
                i += 2;
            }
            Some('n') => {
                out.push(0x0a);
                i += 2;
            }
            Some('r') => {
                out.push(0x0d);
                i += 2;
            }
            Some('t') => {
                out.push(0x09);
                i += 2;
            }
            Some('v') => {
                out.push(0x0b);
                i += 2;
            }
            Some('x') => {
                let hex: String = chars[i + 2..].iter().take(2).collect();
                match u8::from_str_radix(&hex, 16) {
                    Ok(byte) if !hex.is_empty() => {
                        out.push(byte);
                        i += 2 + hex.len();
                    }
                    _ => {
                        out.push(b'x');
                        i += 2;
                    }
                }
            }
            Some(d) if d.is_ascii_digit() => {
                let digits: String = chars[i + 1..]
                    .iter()
                    .take(3)
                    .take_while(|d| d.is_ascii_digit())
                    .collect();
                match u32::from_str_radix(&digits, 8) {
                    Ok(value) => {
                        out.push(value as u8);
                        i += 1 + digits.len();
                    }
                    Err(_) => {
                        out.push(*d as u8);
                        i += 2;
                    }
                }
            }
            Some(&other) => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                i += 2;
            }
            None => {
                out.push(0x5c);
                i += 1;
            }
        }
    }
    out
}

/// The errno text GNU's `bind -f` failure prints: `strerror(errno)`
/// (bind.def:274-276). std's io::Error Display appends ` (os error N)`
/// to that same text; strip the suffix so the diagnostic is GNU's
/// (rubash#2338 item 4).
pub fn cannot_read_reason(err: &std::io::Error) -> String {
    let text = err.to_string();
    match text.rfind(" (os error ") {
        Some(pos) if text.ends_with(')') => text[..pos].to_string(),
        _ => text,
    }
}

/// GNU 5.3's readline variable table in `bind -v` output order, with each
/// variable's default value (WT probe: WSL GNU bash 5.3.0 `bind -v`,
/// 48 lines). Booleans hold `on`/`off`, numbers decimal integers, strings
/// verbatim. `editing-mode` and `keymap` are the two variables GNU keeps
/// cross-consistent: `set editing-mode vi` also switches `keymap` to
/// `vi-insert` (GNU probe) — [`apply_readline_variable`] maintains that.
///
/// Two entries the WT probe recorded as `off` are `on` by the C
/// defaults — lib/readline/bind.c:1874 binds `bind-tty-special-chars`
/// to `_rl_bind_stty_chars` and bind.c:1883 binds `convert-meta` to
/// `_rl_convert_meta_chars_to_ascii`, both initialized to 1 in
/// lib/readline/readline.c — and the GNU bash 5.3.20 oracle's
/// `bind -v` (clean env) prints both `on` (rubash#2418).
pub const READLINE_VARIABLE_DEFAULTS: &[(&str, &str)] = &[
    ("bind-tty-special-chars", "on"),
    ("blink-matching-paren", "off"),
    ("byte-oriented", "off"),
    ("colored-completion-prefix", "off"),
    ("colored-stats", "off"),
    ("completion-ignore-case", "off"),
    ("completion-map-case", "off"),
    ("convert-meta", "on"),
    ("disable-completion", "off"),
    ("echo-control-characters", "on"),
    ("enable-active-region", "off"),
    ("enable-bracketed-paste", "off"),
    ("enable-keypad", "off"),
    ("enable-meta-key", "on"),
    ("expand-tilde", "off"),
    ("force-meta-prefix", "off"),
    ("history-preserve-point", "off"),
    ("horizontal-scroll-mode", "off"),
    ("input-meta", "on"),
    ("mark-directories", "on"),
    ("mark-modified-lines", "off"),
    ("mark-symlinked-directories", "off"),
    ("match-hidden-files", "on"),
    ("menu-complete-display-prefix", "off"),
    ("meta-flag", "on"),
    ("output-meta", "on"),
    ("page-completions", "on"),
    ("prefer-visible-bell", "on"),
    ("print-completions-horizontally", "off"),
    ("revert-all-at-newline", "off"),
    ("search-ignore-case", "off"),
    ("show-all-if-ambiguous", "off"),
    ("show-all-if-unmodified", "off"),
    ("show-mode-in-prompt", "off"),
    ("skip-completed-text", "off"),
    ("visible-stats", "off"),
    ("bell-style", "audible"),
    ("comment-begin", "#"),
    ("completion-display-width", "-1"),
    ("completion-prefix-display-length", "0"),
    ("completion-query-items", "100"),
    ("editing-mode", "emacs"),
    ("emacs-mode-string", "@"),
    ("history-size", "-1"),
    ("keymap", "emacs"),
    ("keyseq-timeout", "500"),
    ("vi-cmd-mode-string", "(cmd)"),
    ("vi-ins-mode-string", "(ins)"),
];

mod variables;
use variables::store_variable;
pub use variables::{apply_readline_variable, canonical_keymap_variable_value, SetVariableOutcome};

mod spec_parse;
pub use spec_parse::{
    format_cannot_read, format_function_plain, format_function_plain_unbound,
    format_function_readable, format_function_readable_unbound, format_invalid_keymap,
    format_macro_plain, format_macro_readable, format_query, format_query_unbound,
    format_unix_command_readable, format_unknown_function, format_variable_plain,
    format_variable_readable, is_known_function, parse_binding_line, parse_old_style_binding,
    parse_positional_binding, parse_unix_command_spec, unescape_keyseq, unescape_macro_text,
    unquoted_spec_diagnostic, untranslate_macro_value, usage_line, write_usage, BindSpecError,
    BindingSpec, OldStyleSpec, ParsedBinding,
};
