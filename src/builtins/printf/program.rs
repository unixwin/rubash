//! Compiled printf format.
//!
//! GNU builtins/printf.def:368-370 rescans the whole format string at the
//! top of every pass (`do { tw = 0; for (fmt = format; *fmt; fmt++) ...`).
//! Only Unicode escapes consult the locale while compiling. Everything
//! else in the op list depends solely on the format text. Replay the list
//! per pass, resolving `*` width/precision, conversions and `%n` each time.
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

// Reuse only the parse, never values, diagnostics with a shell prefix,
// dynamic widths, or per-pass state. Bound retained memory per thread, even
// for a caller that generates an unbounded number of different formats.
struct Program {
    format: String,
    ops: Vec<Op>,
}

thread_local! {
    static PROGRAMS: std::cell::RefCell<Vec<Program>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn with_compiled<T>(format: &str, mut run: impl FnMut(&[Op]) -> T) -> T {
    const SLOTS: usize = 4;
    const MAX_BYTES: usize = 256;
    const MAX_OPS: usize = 64;

    if format.len() <= MAX_BYTES {
        let result = PROGRAMS.try_with(|cell| {
            let mut programs = cell.try_borrow_mut().ok()?;
            if let Some(hit) = programs.iter().rev().find(|p| p.format == format) {
                return Some(run(&hit.ops));
            }
            let ops = compile(format);
            let result = run(&ops);
            // GNU printf.def:1132-1140 tescape calls u32cconv under the
            // current locale. Never retain that expansion across invocations.
            if ops.capacity() <= MAX_OPS && !format.contains(r"\u") && !format.contains(r"\U") {
                let mut key = if programs.len() == SLOTS {
                    programs.remove(0).format
                } else {
                    String::new()
                };
                key.clear();
                key.push_str(format);
                programs.push(Program { format: key, ops });
            }
            Some(result)
        });
        if let Ok(Some(result)) = result {
            return result;
        }
    }
    // Reentrant use, TLS teardown, or a large format.
    run(&compile(format))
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
