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
use std::cell::Cell;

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
    const SLOTS: usize = 16;
    const MAX_BYTES: usize = 256;
    const MAX_OPS: usize = 64;

    if format.len() <= MAX_BYTES {
        let result = PROGRAMS.try_with(|cell| {
            let mut programs = cell.try_borrow_mut().ok()?;
            if let Some(pos) = programs.iter().rposition(|p| p.format == format) {
                let last = programs.len() - 1;
                if pos != last {
                    let entry = programs.remove(pos);
                    programs.push(entry);
                }
                return Some(run(&programs[last].ops));
            }
            let ops = compile(format);
            let result = run(&ops);
            // GNU printf.def:1132-1140 tescape calls u32cconv under the
            // current locale. Never retain that expansion across invocations.
            let has_unicode_escape = format.as_bytes().contains(&b'\\')
                && (format.contains(r"\u") || format.contains(r"\U"));
            if ops.capacity() <= MAX_OPS && !has_unicode_escape {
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
    if format.is_empty() {
        return Vec::new();
    }
    if !format.as_bytes().iter().any(|&b| b == b'\\' || b == b'%') {
        return vec![Op::Text(format.to_string())];
    }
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

/// Byte-offset-tracking `Chars` adapter so `Peekable<TrackedChars>` can
/// delegate complex escapes and format specs while reporting exact bytes
/// consumed back to the slice scanner.
struct TrackedChars<'a, 'c> {
    inner: std::str::Chars<'a>,
    consumed: &'c Cell<usize>,
}

impl Iterator for TrackedChars<'_, '_> {
    type Item = char;

    #[inline]
    fn next(&mut self) -> Option<char> {
        let ch = self.inner.next()?;
        self.consumed.set(self.consumed.get() + ch.len_utf8());
        Some(ch)
    }
}

#[inline]
fn peekable_consumed(
    chars: &mut std::iter::Peekable<TrackedChars<'_, '_>>,
    consumed: &Cell<usize>,
) -> usize {
    let buffered = chars.peek().map_or(0, |ch| ch.len_utf8());
    consumed.get() - buffered
}

#[inline]
fn fast_simple_specifier(byte: u8) -> Option<char> {
    match byte {
        b's' | b'S' | b'b' | b'q' | b'Q' | b'c' | b'C' | b'd' | b'i' | b'u' | b'x' | b'X'
        | b'o' | b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' | b'n' => Some(byte as char),
        _ => None,
    }
}

fn compile_into(format: &str, ops: &mut Vec<Op>) {
    let bytes = format.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let lit_start = i;
        while i < len && bytes[i] != b'\\' && bytes[i] != b'%' {
            i += 1;
        }
        if i > lit_start {
            push_text(ops, &format[lit_start..i]);
            if i >= len {
                break;
            }
        }

        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= len {
                    push_text(ops, "\\");
                    break;
                }
                match bytes[i] {
                    b'n' => {
                        push_text(ops, "\n");
                        i += 1;
                    }
                    b't' => {
                        push_text(ops, "\t");
                        i += 1;
                    }
                    b'r' => {
                        push_text(ops, "\r");
                        i += 1;
                    }
                    b'\\' => {
                        push_text(ops, "\\");
                        i += 1;
                    }
                    b'"' => {
                        push_text(ops, "\"");
                        i += 1;
                    }
                    b'\'' => {
                        push_text(ops, "'");
                        i += 1;
                    }
                    b'a' => {
                        push_text(ops, "\x07");
                        i += 1;
                    }
                    b'b' => {
                        push_text(ops, "\x08");
                        i += 1;
                    }
                    b'e' | b'E' => {
                        push_text(ops, "\x1b");
                        i += 1;
                    }
                    b'f' => {
                        push_text(ops, "\x0c");
                        i += 1;
                    }
                    b'v' => {
                        push_text(ops, "\x0b");
                        i += 1;
                    }
                    b'?' => {
                        push_text(ops, "?");
                        i += 1;
                    }
                    b'x' | b'u' | b'U' | b'0'..=b'7' => {
                        let consumed = Cell::new(0usize);
                        let mut chars = TrackedChars {
                            inner: format[i..].chars(),
                            consumed: &consumed,
                        }
                        .peekable();
                        let (expanded, diagnostic) = expand_format_escape(&mut chars);
                        i += peekable_consumed(&mut chars, &consumed);
                        push_text(ops, &expanded);
                        if let Some(body) = diagnostic {
                            ops.push(Op::Warn(body));
                        }
                    }
                    // Unrecognized escape: emit literal `\` and leave the
                    // following byte to be reprocessed as ordinary format text.
                    _ => {
                        push_text(ops, "\\");
                    }
                }
            }
            b'%' => {
                i += 1;
                if let Some(&next) = bytes.get(i) {
                    if next == b'%' {
                        push_text(ops, "%");
                        i += 1;
                        continue;
                    }
                    if let Some(specifier) = fast_simple_specifier(next) {
                        ops.push(Op::Conv(FormatSpec {
                            specifier,
                            ..FormatSpec::default()
                        }));
                        i += 1;
                        continue;
                    }
                }
                let consumed = Cell::new(0usize);
                let mut chars = TrackedChars {
                    inner: format[i..].chars(),
                    consumed: &consumed,
                }
                .peekable();
                let spec = match parse_format_spec(&mut chars) {
                    ParsedFormat::Spec(spec) => spec,
                    ParsedFormat::Missing(missing) => {
                        ops.push(Op::Fatal(format!(
                            "printf: `{missing}': missing format character"
                        )));
                        return;
                    }
                    ParsedFormat::InvalidTime { rescan } => {
                        let adv = peekable_consumed(&mut chars, &consumed);
                        // printf.def:609-614: warning naming the NUL, `%`
                        // printed, scan resumes right after the `%`.
                        ops.push(Op::Warn(
                            "printf: warning: `\0': invalid time format specification".to_string(),
                        ));
                        push_text(ops, "%");
                        let tail = &format[i + adv..];
                        let mut rest = String::with_capacity(rescan.len() + tail.len());
                        rest.push_str(&rescan);
                        rest.push_str(tail);
                        compile_into(&rest, ops);
                        return;
                    }
                };
                let adv = peekable_consumed(&mut chars, &consumed);
                i += adv;
                if spec.time_format.is_some() && spec.specifier != 'T' {
                    // printf.def:609-614: the char after `)` is not `T`.
                    ops.push(Op::Warn(format!(
                        "printf: warning: `{}': invalid time format specification",
                        spec.specifier
                    )));
                    push_text(ops, "%");
                    let tail = &format[i..];
                    let rescan = &spec.raw[1..];
                    let mut rest = String::with_capacity(rescan.len() + tail.len());
                    rest.push_str(rescan);
                    rest.push_str(tail);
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
            _ => unreachable!(),
        }
    }
}
