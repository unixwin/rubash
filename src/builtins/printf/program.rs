//! Compiled printf format.
//!
//! GNU builtins/printf.def:368-370 rescans the whole format string at the
//! top of every pass (`do { tw = 0; for (fmt = format; *fmt; fmt++) ...`).
//! The scan itself is pure: escape decoding, flag/width/precision parsing
//! and the static verdicts (missing or invalid format character, bad
//! `%(...)` time directive) depend only on the format text, never on the
//! arguments. rubash therefore scans the format ONCE per invocation into a
//! flat op list and replays it per pass; only `*` width/precision, the
//! conversions themselves and `%n` run per pass.
//!
//! The invalid-time-format rescan (printf.def:609-614) is GNU resetting
//! `fmt` to just after the `%` and continuing the SAME loop, so it is
//! compiled inline: warning, literal `%`, then the rest of the format
//! (directive text included) compiled as ordinary format text.

use super::escape::expand_format_escape;
use super::spec::{parse_format_spec, valid_format_specifier};
use super::{FormatSpec, ParsedFormat};

/// One step of a compiled format pass.
pub(super) enum Op {
    /// Literal format text in shell-text transport (raw bytes carried as
    /// markers). GNU emits it through the PC macro (putchar per byte).
    Text(String),
    /// A non-fatal builtin_error body without the shell prefix: tescape's
    /// missing-digit messages and the invalid time format warning.
    Warn(String),
    /// A conversion; `*` arguments, overflow verdicts and the conversion
    /// run per pass.
    Conv(FormatSpec),
    /// A fatal directive (missing / invalid format character, bare `%T`):
    /// the diagnostic, then PRETURN (EXECUTION_FAILURE).
    Fatal(String),
}

pub(super) fn compile(format: &str) -> Vec<Op> {
    let mut ops = Vec::new();
    compile_into(format, &mut ops);
    ops
}

fn push_text(ops: &mut Vec<Op>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Op::Text(last)) = ops.last_mut() {
        last.push_str(text);
    } else {
        ops.push(Op::Text(text.to_string()));
    }
}

fn compile_into(format: &str, ops: &mut Vec<Op>) {
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let (expanded, diagnostic) = expand_format_escape(&mut chars);
                push_text(ops, &expanded);
                if let Some(body) = diagnostic {
                    ops.push(Op::Warn(body));
                }
            }
            '%' => {
                if chars.peek() == Some(&'%') {
                    chars.next();
                    push_text(ops, "%");
                    continue;
                }
                let spec = match parse_format_spec(&mut chars) {
                    ParsedFormat::Spec(spec) => spec,
                    ParsedFormat::Missing(format) => {
                        ops.push(Op::Fatal(format!(
                            "printf: `{format}': missing format character"
                        )));
                        return;
                    }
                    ParsedFormat::InvalidTime { rescan } => {
                        // printf.def:609-614: warning naming the NUL, `%`
                        // printed, scan resumes right after the `%`.
                        ops.push(Op::Warn(
                            "printf: warning: `\0': invalid time format specification".to_string(),
                        ));
                        push_text(ops, "%");
                        let rest: String = rescan.chars().chain(chars).collect();
                        compile_into(&rest, ops);
                        return;
                    }
                };
                if spec.time_format.is_some() && spec.specifier != 'T' {
                    // printf.def:609-614: the char after `)` is not `T`.
                    ops.push(Op::Warn(format!(
                        "printf: warning: `{}': invalid time format specification",
                        spec.specifier
                    )));
                    push_text(ops, "%");
                    let rest: String = spec.raw[1..].chars().chain(chars).collect();
                    compile_into(&rest, ops);
                    return;
                }
                if !valid_format_specifier(spec.specifier) {
                    ops.push(Op::Fatal(format!(
                        "printf: `{}': invalid format character",
                        spec.specifier
                    )));
                    return;
                }
                // printf.def:811 default arm: a bare %T is not a conversion.
                if spec.specifier == 'T' && spec.time_format.is_none() {
                    ops.push(Op::Fatal(
                        "printf: `T': invalid format character".to_string(),
                    ));
                    return;
                }
                ops.push(Op::Conv(spec));
            }
            other => {
                let mut encoded = [0u8; 4];
                push_text(ops, other.encode_utf8(&mut encoded));
            }
        }
    }
}
