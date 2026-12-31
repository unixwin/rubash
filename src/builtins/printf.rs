//! `printf` builtin.
//!
//! GNU Bash source ownership:
//! - builtins/printf.def (`printf_builtin`)

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

use crate::shell::VariableStore;

mod escape;
mod float;
mod identifier;
mod longdouble;
mod number;
mod program;
mod spec;
pub(crate) mod time;
mod value;

use crate::builtins::declare::storage::{
    format_assoc_storage, format_indexed_array_storage, indexed_array_entries, parse_assoc_words,
};
use identifier::valid_identifier;
use spec::resolve_dynamic_format_args;
use time::format_time_value;
use value::format_value;

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

#[derive(Debug, Clone, Default)]
struct FormatSpec {
    raw: String,
    left_adjust: bool,
    zero_pad: bool,
    alternate_form: bool,
    explicit_sign: bool,
    leading_space_sign: bool,
    width: Option<usize>,
    width_from_arg: bool,
    precision: Option<usize>,
    precision_from_arg: bool,
    time_format: Option<String>,
    specifier: char,
    /// GNU printf.def:472-477 `longform': the `l' length modifier was seen;
    /// selects the wide (%ls/%lc) unit model when the locale is multibyte.
    wide: bool,
    /// GNU printf.def:897-918 decodeint() reports ERANGE when an inline
    /// (non-`*`) width or precision overflows `int`. The flag is set in
    /// parse_format_spec and surfaced as a diagnostic in render_one_pass;
    /// the digit run is kept because report_erange names the digits alone.
    inline_width_overflow: bool,
    inline_precision_overflow: bool,
    width_digits: Option<String>,
    precision_digits: Option<String>,
}

/// One production-ordered unit of a printf rendering: one write(2)'s
/// worth of final stdout bytes (the modelled stdio flush unit), or a
/// diagnostic for stderr.
#[derive(Debug, Clone)]
enum PrintfSegment {
    /// Final bytes handed to fd 1 in one write — exactly where GNU's
    /// line-buffered stdout would flush (see PrintfOutput::settle).
    Bytes(std::ops::Range<usize>),
    Error(String),
    /// GNU printf.def:819 checks `ferror (stdout)` once per rendering
    /// pass, so a failed fd-1 write aborts the builtin at a PASS
    /// boundary: the failing pass's diagnostics still print while
    /// later passes' renderings die. The ordered-output route needs
    /// those boundaries to fold the same verdict into a buffered
    /// stream (rubash#3453) — one marker per pass after the first.
    PassBoundary,
}

#[derive(Debug, Clone)]
pub(crate) struct RenderedPrintf {
    /// The rendering in production order: stdout flush units and
    /// diagnostics interleaved exactly as GNU emits them. GNU
    /// line-buffers stdout (shell.c:1921-1922 sh_setlinebuf), so a
    /// diagnostic lands after the last FLUSHED byte, not after the last
    /// converted byte: `printf '%d\n' 5 bad 7` -> 5, diagnostic, 0, 7
    /// (rubash#3324), but `printf '%d,' 5 bad 7` -> diagnostic, 5,0,7,
    /// because nothing reached write(2) before the diagnostic.
    segments: Vec<PrintfSegment>,
    /// Stream bytes in production order. Flush segments index this buffer.
    pub(crate) bytes: Vec<u8>,
    /// `-v` mode: the converted text (shell-text transport). Stream mode
    /// leaves it empty.
    var_text: String,
    /// Exit status: EXECUTION_FAILURE when GNU printf.def's global
    /// `conversion_error' was set (printf.def:826-827) or an error-class
    /// stop fired; a %b \c stop alone keeps EXECUTION_SUCCESS.
    pub(crate) status: i32,
    /// Arrays `%n` wrote an element of; their typed cells must follow.
    bound_arrays: Vec<String>,
    /// True when at least one `PrintfSegment::Error` was emitted and `segments`
    /// holds the full interleaved flush/error/pass-boundary stream.
    pub(crate) has_error: bool,
}

impl RenderedPrintf {
    /// The diagnostics alone, in production order (the `-v` route: the
    /// variable gets the output, the diagnostics still go to stderr).
    fn errors(&self) -> impl Iterator<Item = &str> {
        self.segments.iter().filter_map(|segment| match segment {
            PrintfSegment::Error(body) => Some(body.as_str()),
            PrintfSegment::Bytes(_) | PrintfSegment::PassBoundary => None,
        })
    }
}

enum ParsedFormat {
    Spec(FormatSpec),
    Missing(String),
    /// A `%(...` time directive that never validly closes with `)T`:
    /// either the closing paren is missing entirely, or the format ends
    /// right after `)`. GNU printf.def:586-614 (case '(') reports
    /// `warning: `\0': invalid time format specification`, prints the
    /// `%` literally, and RESCANS the rest of the directive as ordinary
    /// format text (rc stays 0). The payload is that rescan text — the
    /// raw directive without its leading `%` (rubash#1490).
    InvalidTime {
        rescan: String,
    },
}

struct ParsedNumber<T> {
    value: T,
    invalid: Option<String>,
}

/// Execute `printf` with arguments after the command name.
pub fn execute(
    args: &[String],
    env_vars: &mut crate::shell::var_table::VarTable,
) -> io::Result<i32> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    execute_with_io(
        args.iter().map(String::as_str),
        env_vars,
        &mut stdout,
        &mut stderr,
    )
}

pub(crate) fn execute_with_io<'a, I, W, E>(
    args: I,
    env_vars: &mut crate::shell::var_table::VarTable,
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
    E: Write,
{
    execute_with_io_and_store(args, env_vars, None, stdout, stderr, None)
}

/// Returns `false` when `format`, `value_args`, and `output_var` are provably
/// locale-independent (pure ASCII, no `\u`/`\U`/`\x`/octal escapes, no float,
/// time, `%b`, wide `%S`/`%C`, or `'` grouping specifiers, and no active
/// case-conversion variable attributes).
fn printf_needs_locale_guard(
    format: &str,
    value_args: &[&str],
    output_var: Option<&str>,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    if !format.is_ascii()
        || !value_args.iter().all(|arg| arg.is_ascii())
        || output_var.is_some_and(|v| !v.is_ascii())
    {
        return true;
    }
    if output_var.is_some()
        && (env_vars.contains_key("__RUBASH_UPPERCASE_VARS")
            || env_vars.contains_key("__RUBASH_LOWERCASE_VARS")
            || env_vars.contains_key("__RUBASH_CAPCASE_VARS"))
    {
        return true;
    }
    // Single-pass scan over ASCII format bytes for escapes and `%` directives.
    let bytes = format.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i < bytes.len() {
                    // Only well-known ASCII single-char escapes are guaranteed
                    // not to emit bytes >= 0x80 or consult locale (`\u`/`\U`).
                    if !matches!(
                        bytes[i],
                        b'a' | b'b'
                            | b'c'
                            | b'e'
                            | b'E'
                            | b'f'
                            | b'n'
                            | b'r'
                            | b't'
                            | b'v'
                            | b'\\'
                            | b'\''
                            | b'"'
                    ) {
                        return true;
                    }
                }
            }
            b'%' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'%' {
                    i += 1;
                    continue;
                }
                // Skip flags, width, precision; bail to locale guard on `'` or `(`.
                while i < bytes.len() {
                    match bytes[i] {
                        b'-' | b'+' | b' ' | b'#' | b'0'..=b'9' | b'.' | b'*' => i += 1,
                        _ => break,
                    }
                }
                if i >= bytes.len() {
                    return true;
                }
                // Only simple ASCII-locale-independent specifiers skip the guard.
                if !matches!(
                    bytes[i],
                    b's' | b'q' | b'Q' | b'c' | b'd' | b'i' | b'u' | b'x' | b'X' | b'o'
                ) {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

pub(crate) fn execute_with_io_and_store<'a, I, W, E>(
    args: I,
    env_vars: &mut crate::shell::var_table::VarTable,
    variables: Option<&mut VariableStore>,
    stdout: &mut W,
    stderr: &mut E,
    pass_boundary: Option<&mut dyn Write>,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
    E: Write,
{
    // GNU resolves printf's locale questions (asciicode's mbrtowc,
    // printf.def:1522-1547) in the shell's CURRENT locale, and the
    // LC_ALL watcher (variables.c sv_lc_all) makes an in-script
    // assignment change it at once. This funnel is the one entry every
    // printf dispatch face flows through (plain, pipeline stage,
    // command substitution), so install the variable-table locale
    // override here for the builtin's duration — the rubash#1488
    // ShellLocaleGuard mechanism the echo paths already use
    // (rubash#2965). On drop it restores any outer guard's value.
    // W_ARRAYREF (in-band ARRAYREF_FLAG) is consumed by the executor's
    // SET_VFLAGS pre-pass (printf.def:305); strip any surviving prefix off
    // the operand text so it never leaks into format/arguments.
    // take_arrayref_flag only strips a prefix, so borrow the operand
    // tails instead of copying every argument string.
    let mut stack_args = [""; 16];
    let mut stack_len = 0usize;
    let mut heap_args: Vec<&str> = Vec::new();
    for raw in args {
        let stripped = crate::builtins::arrayref::take_arrayref_flag(raw).1;
        if heap_args.is_empty() && stack_len < stack_args.len() {
            stack_args[stack_len] = stripped;
            stack_len += 1;
        } else {
            if heap_args.is_empty() {
                heap_args.reserve(stack_len + 8);
                heap_args.extend_from_slice(&stack_args[..stack_len]);
            }
            heap_args.push(stripped);
        }
    }
    let args: &[&str] = if heap_args.is_empty() {
        &stack_args[..stack_len]
    } else {
        &heap_args
    };
    let mut output_var = None;
    let mut index = 0;

    // GNU builtins/bashgetopt.c internal_getopt(list, "v:") +
    // builtins/printf.def:296-337: option words are scanned
    // character-wise. `--` ends options; a bare `-` or a non-dash word
    // stops the scan and becomes the format. `v` requires an argument —
    // the rest of its own word or the next word unconditionally — and
    // the identifier is validated the moment -v is read
    // (printf.def:306-322), before getopt resumes scanning. The first
    // unrecognized char is reported as `-<c>`, so `---` reports `--`
    // and `-%s` reports `-%` (rubash#1100).
    while let Some(&word) = args.get(index) {
        if word == "--help" {
            // ISHELP (builtins/common.h:27) -> CASE_HELPOPT: print this
            // builtin's own help, return EX_USAGE.
            crate::builtins::help::print_builtin_help("printf", stdout)?;
            return Ok(EX_USAGE);
        }
        if word == "--" {
            index += 1;
            break;
        }
        if !word.starts_with('-') || word == "-" {
            break;
        }
        let rest = &word[1..];
        let Some(option) = rest.chars().next() else {
            break;
        };
        if option != 'v' {
            writeln!(
                stderr,
                "{}printf: -{option}: invalid option",
                diagnostic_prefix(env_vars)
            )?;
            writeln!(stderr, "printf: usage: printf [-v var] format [arguments]")?;
            return Ok(EX_USAGE);
        }
        let inline = &rest['v'.len_utf8()..];
        let name = if !inline.is_empty() {
            index += 1;
            inline
        } else {
            let Some(name) = args.get(index + 1) else {
                writeln!(
                    stderr,
                    "{}printf: -v: option requires an argument",
                    diagnostic_prefix(env_vars)
                )?;
                // GNU internal_getopt errors are followed by
                // builtin_usage (builtins/common.c): every sibling
                // option-error arm here prints the usage line; the
                // missing-argument arm dropped it (rubash#1125).
                writeln!(stderr, "printf: usage: printf [-v var] format [arguments]")?;
                return Ok(EX_USAGE);
            };
            index += 2;
            name
        };
        if !valid_identifier(name) && !valid_printf_array_target(name, env_vars) {
            // GNU prints the expanded operand text; decode the
            // marker-encoded assoc key the executor delivered so the
            // diagnostic names `a[80's]`, not its carrier bytes.
            let display = parse_printf_array_target(name)
                .map(|(base, subscript)| {
                    let key = crate::executor::arithmetic::decode_arithmetic_assoc_key(subscript)
                        .unwrap_or_else(|| subscript.to_string());
                    format!("{base}[{key}]")
                })
                .unwrap_or_else(|| name.to_string());
            writeln!(
                stderr,
                "{}printf: `{}': not a valid identifier",
                diagnostic_prefix(env_vars),
                display
            )?;
            return Ok(EX_USAGE);
        }
        output_var = Some(name);
    }

    let Some(format) = args.get(index) else {
        writeln!(stderr, "printf: usage: printf [-v var] format [arguments]")?;
        return Ok(EX_USAGE);
    };

    // Install ShellLocaleGuard lazily: skip when format & arguments are pure
    // ASCII with only locale-independent escapes/specifiers and no case-attr
    // variable is active.
    let _locale_guard = printf_needs_locale_guard(format, &args[index + 1..], output_var, env_vars)
        .then(|| crate::locale::ShellLocaleGuard::new(&*env_vars));
    let rendered = render(format, &args[index + 1..], env_vars, output_var.is_some());
    let mut variables = variables;
    if let Some(store) = variables.as_deref_mut() {
        for name in &rendered.bound_arrays {
            if let Some(mirror) = env_vars.get(name) {
                if is_marked(env_vars, "__RUBASH_ASSOC_VARS", name) {
                    crate::executor::sync_typed_assoc_storage(store, name, mirror);
                } else {
                    crate::executor::sync_typed_indexed_storage(store, name, mirror);
                }
            }
        }
    }
    // GNU line-buffers stdout (shell.c:1921-1922 sh_setlinebuf), so
    // the diagnostics interleave with the output in production
    // order in a merged stream — the segments ARE that order
    // (rubash#3324; the old code emitted all errors first, which
    // was only right for a single conversion: `printf '%d\n' abc`
    // prints the diagnostic, then `0`, either way — rubash#1134).
    // With separate streams the relative order is unobservable.
    if let Some(name) = output_var {
        for error in rendered.errors() {
            writeln!(stderr, "{error}")?;
        }
        let status = rendered.status;
        let assign_status =
            assign_printf_output(env_vars, name, rendered.var_text, variables, stderr)?;
        return Ok(assign_status.unwrap_or(status));
    }

    // Fast path: when no diagnostics were emitted, there is no stderr to
    // interleave with stdout or drop on a later-pass write failure. Emit a
    // single pass-boundary marker for ordered-output callers. GNU printf.def
    // (PC and PRETURN) still flushes each line, full block and final tail.
    // Split the completed buffer directly to avoid allocating segments.
    let mut pass_boundary = pass_boundary;
    if !rendered.has_error {
        if let Some(boundary) = pass_boundary.as_mut() {
            let _ = boundary.write_all(&[0]);
        }
        for line in rendered.bytes.split_inclusive(|&byte| byte == b'\n') {
            for block in line.chunks(STDIO_BUFSIZ) {
                stdout.write_all(block)?;
            }
        }
        return Ok(rendered.status);
    }

    // Each Bytes segment is one modelled stdio flush, so each reaches
    // the sink as one write — where GNU's line-buffered stdout would
    // call write(2) — and a diagnostic that GNU prints while bytes sit
    // unflushed in its buffer precedes them here too.
    for segment in &rendered.segments {
        match segment {
            PrintfSegment::Bytes(range) => {
                stdout.write_all(&rendered.bytes[range.clone()])?;
            }
            PrintfSegment::Error(body) => {
                writeln!(stderr, "{body}")?;
            }
            PrintfSegment::PassBoundary => {
                // A one-byte marker on the boundary channel becomes a
                // pass-boundary chunk in the ordered log (rubash#3453);
                // no boundary sink means no markers.
                if let Some(boundary) = pass_boundary.as_mut() {
                    let _ = boundary.write_all(&[0]);
                }
            }
        }
    }
    Ok(rendered.status)
}

thread_local! {
    static STREAM_BYTES_SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Render a non-`-v`, non-`--help` `printf` invocation directly into a
/// recycled `Vec<u8>` buffer without allocating an `OrderedOutputLog`.
/// Callers handle clean stdout directly when `!rendered.has_error`, or replay
/// `rendered` via `flush_rendered_to_io` on diagnostics / write failure.
pub(crate) fn render_direct_stdout_and_store(
    words: &[String],
    env_vars: &mut crate::shell::var_table::VarTable,
    variables: Option<&mut VariableStore>,
) -> RenderedPrintf {
    let mut stack_args = [""; 16];
    let mut stack_len = 0usize;
    let mut heap_args: Vec<&str> = Vec::new();
    for raw in words {
        let stripped = crate::builtins::arrayref::take_arrayref_flag(raw).1;
        if heap_args.is_empty() && stack_len < stack_args.len() {
            stack_args[stack_len] = stripped;
            stack_len += 1;
        } else {
            if heap_args.is_empty() {
                heap_args.reserve(stack_len + 8);
                heap_args.extend_from_slice(&stack_args[..stack_len]);
            }
            heap_args.push(stripped);
        }
    }
    let args: &[&str] = if heap_args.is_empty() {
        &stack_args[..stack_len]
    } else {
        &heap_args
    };

    let mut index = 0usize;
    if let Some(&word) = args.get(index) {
        if word == "--" {
            index += 1;
        } else if word.starts_with('-') && word != "-" {
            let rest = &word[1..];
            if let Some(option) = rest.chars().next() {
                if option != 'v' {
                    return RenderedPrintf {
                        segments: vec![
                            PrintfSegment::Error(format!(
                                "{}printf: -{option}: invalid option",
                                diagnostic_prefix(env_vars)
                            )),
                            PrintfSegment::Error(
                                "printf: usage: printf [-v var] format [arguments]".to_string(),
                            ),
                        ],
                        bytes: Vec::new(),
                        var_text: String::new(),
                        status: EX_USAGE,
                        bound_arrays: Vec::new(),
                        has_error: true,
                    };
                }
            }
        }
    }

    let Some(&format) = args.get(index) else {
        return RenderedPrintf {
            segments: vec![PrintfSegment::Error(
                "printf: usage: printf [-v var] format [arguments]".to_string(),
            )],
            bytes: Vec::new(),
            var_text: String::new(),
            status: EX_USAGE,
            bound_arrays: Vec::new(),
            has_error: true,
        };
    };

    let value_args = &args[index + 1..];
    let _locale_guard = printf_needs_locale_guard(format, value_args, None, env_vars)
        .then(|| crate::locale::ShellLocaleGuard::new(&*env_vars));
    let reuse_buf = STREAM_BYTES_SCRATCH
        .try_with(|cell| {
            let mut slot = cell.try_borrow_mut().ok()?;
            let mut buf = std::mem::take(&mut *slot);
            buf.clear();
            Some(buf)
        })
        .ok()
        .flatten()
        .unwrap_or_default();
    let rendered = render_with_bytes_buf(format, value_args, env_vars, false, reuse_buf);
    if let Some(store) = variables {
        for name in &rendered.bound_arrays {
            if let Some(mirror) = env_vars.get(name) {
                if is_marked(env_vars, "__RUBASH_ASSOC_VARS", name) {
                    crate::executor::sync_typed_assoc_storage(store, name, mirror);
                } else {
                    crate::executor::sync_typed_indexed_storage(store, name, mirror);
                }
            }
        }
    }
    rendered
}

pub(crate) fn recycle_stream_bytes_buf(mut buf: Vec<u8>) {
    if buf.capacity() > 0 && buf.capacity() <= 4096 {
        buf.clear();
        let _ = STREAM_BYTES_SCRATCH.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = buf;
            }
        });
    }
}

pub(crate) fn flush_rendered_to_io<W: Write, E: Write>(
    rendered: &RenderedPrintf,
    stdout: &mut W,
    stderr: &mut E,
    mut pass_boundary: Option<&mut dyn Write>,
) -> io::Result<()> {
    if !rendered.has_error {
        if let Some(boundary) = pass_boundary.as_mut() {
            let _ = boundary.write_all(&[0]);
        }
        for line in rendered.bytes.split_inclusive(|&byte| byte == b'\n') {
            for block in line.chunks(STDIO_BUFSIZ) {
                stdout.write_all(block)?;
            }
        }
        return Ok(());
    }
    for segment in &rendered.segments {
        match segment {
            PrintfSegment::Bytes(range) => {
                stdout.write_all(&rendered.bytes[range.clone()])?;
            }
            PrintfSegment::Error(body) => {
                writeln!(stderr, "{body}")?;
            }
            PrintfSegment::PassBoundary => {
                if let Some(boundary) = pass_boundary.as_mut() {
                    let _ = boundary.write_all(&[0]);
                }
            }
        }
    }
    Ok(())
}

/// GNU printf.c diagnostics go through builtin_error -> error_prolog, which
/// prefixes `./script: line N:` when running a script file and falls back to
/// the shell name without script context (mirrors builtins/trap.rs).
fn diagnostic_prefix<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    // The single argv[0] carrier chain (builtins::prefix,
    // rubash#2791): the old fallback's "rubash: " literal named
    // every renamed shell "rubash" whenever one arm was missing.
    crate::builtins::prefix::diagnostic_prefix(&|key: &str| env_vars.get(key).cloned())
}

/// GNU variables.c assign_readonly via bind_variable (printf.def -v):
/// the bare `name: readonly variable` is report_error family and honors
/// gnu_errfmt (rubash#1038).
fn readonly_error_prefix<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    // The single argv[0] carrier chain (builtins::prefix,
    // rubash#2791), gnu_errfmt arm included.
    crate::builtins::prefix::readonly_error_prefix(
        &|key: &str| env_vars.get(key).cloned(),
        crate::builtins::shopt::option_enabled(env_vars, "gnu_errfmt"),
    )
}

pub(crate) fn valid_printf_array_target(
    name: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    // GNU printf.def:305: valid_array_reference(vname, arrayflags) with the
    // VA_NOEXPAND flags SET_VFLAGS derives from array_expand_once
    // (builtins/common.h:279) — a malformed quoted subscript (`a[80's]`)
    // is not a valid identifier under the flag-0 matched-pair scan. The
    // executor pre-pass already applied the SET_VFLAGS W_ARRAYREF half and
    // rewrote the operand to its normalized `name[index]`/`name[\x1e..]`
    // form, which the flag-0 scan validates (VA_ONEWORD never applies to
    // the rewritten carrier text).
    let noexpand = crate::builtins::shopt::option_enabled(env_vars, "array_expand_once");
    if !crate::executor::subscript_expansion::valid_array_reference_env(
        name, noexpand, false, env_vars,
    ) {
        return false;
    }

    // GNU valid_array_reference (arrayfunc.c) is purely syntactic: the
    // subscript only has to be non-empty and quote-balanced. `a[@]` is a
    // VALID reference — the `@`: bad array subscript diagnostic fires at
    // bind time inside bind_variable -> assign_array_element, not here.
    parse_printf_array_target(name).is_some()
}

/// GNU builtins/common.c:949 builtin_bind_variable -> bind_variable:
/// a `-v` operand that is a nameref assigns through the resolved target
/// (variables.c find_variable_nameref_for_assignment). An empty nameref
/// cell assigns the cell itself (the nameref value), matching
/// `declare -n er; printf -v er z` -> `declare -n er="z"`.
fn resolve_printf_bind_name<'a>(
    env_vars: &crate::shell::var_table::VarTable,
    name: &'a str,
) -> std::borrow::Cow<'a, str> {
    if !valid_identifier(name) || !is_marked(env_vars, "__RUBASH_NAMEREF_VARS", name) {
        return std::borrow::Cow::Borrowed(name);
    }
    let mut current = name.to_string();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..8 {
        if !seen.insert(current.clone()) {
            return std::borrow::Cow::Borrowed(name);
        }
        let cell = env_vars.get(&current).cloned().unwrap_or_default();
        if cell.is_empty() {
            return std::borrow::Cow::Owned(current);
        }
        if !valid_identifier(cell.as_str())
            || !is_marked(env_vars, "__RUBASH_NAMEREF_VARS", cell.as_str())
        {
            return std::borrow::Cow::Owned(cell);
        }
        current = cell;
    }
    std::borrow::Cow::Borrowed(name)
}

/// GNU builtin_bind_variable (builtins/common.c:949) -> bind_variable ->
/// make_variable_value (variables.c:2905): a `printf -v` store runs
/// through the TARGET's own attributes, exactly like an ordinary
/// assignment — att_integer evaluates the formatted text with evalexp,
/// otherwise the case attribute converts it (rubash#1616: printf -v
/// stored the raw text for `-i`/`-l`/`-u`/`-c` targets, scalar, element
/// and nameref alike).
fn printf_attribute_value(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
    output: String,
) -> String {
    if is_marked(env_vars, "__RUBASH_INTEGER_VARS", name) {
        return crate::executor::arithmetic::eval_conditional_arith_value(&output, env_vars)
            .unwrap_or(0)
            .to_string();
    }
    if is_marked(env_vars, "__RUBASH_UPPERCASE_VARS", name) {
        crate::locale::simple_uppercase(&output)
    } else if is_marked(env_vars, "__RUBASH_LOWERCASE_VARS", name) {
        crate::locale::simple_lowercase(&output)
    } else if is_marked(env_vars, "__RUBASH_CAPCASE_VARS", name) {
        // GNU sh_modcase CASE_CAPITALIZE: first character
        // simple-uppercased, the rest simple-lowercased (rubash#3790).
        let mut chars = output.chars();
        match chars.next() {
            Some(first) => {
                crate::locale::simple_case_upper(first).to_string()
                    + &crate::locale::simple_lowercase(chars.as_str())
            }
            None => output,
        }
    } else {
        output
    }
}

/// GNU printf.def PRETURN: `builtin_bind_variable (vname, ...)` then
/// `stupidly_hack_special_variables (vname)` — the special-variable
/// consequences key on the literal `-v` OPERAND name, never on the
/// nameref-resolved target. For the locale family the consequence is
/// sv_locale (variables.c:6272 -> locale.c set_locale_var): the
/// process-env mirror every other bind channel runs (rubash#1531) plus
/// the one shared setlocale attempt/warning funnel (rubash#1692,
/// `crate::locale::locale_assignment_warning`). A bind THROUGH a
/// nameref (`declare -n r=LC_ALL; printf -v r <bad>`) stores into
/// LC_ALL silently in GNU precisely because the hack sees `r`; an
/// array-element operand (`LC_ALL[0]`) is not a family name either.
/// rubash#3009: printf's own bind path ran neither consequence.
fn note_printf_locale_bind(
    env_vars: &crate::shell::var_table::VarTable,
    operand: &str,
    stderr: &mut dyn Write,
) -> io::Result<()> {
    if !crate::locale::is_locale_family_name(operand) {
        return Ok(());
    }
    if let Some(value) = env_vars.get(operand).cloned() {
        crate::executor::local_helpers::sync_shell_assignment_session_env(env_vars, operand, value);
    }
    if let Some(warning) = crate::locale::locale_assignment_warning(operand, env_vars) {
        writeln!(
            stderr,
            "{}warning: {}",
            diagnostic_prefix(env_vars),
            warning
        )?;
    }
    Ok(())
}

/// rubash#3921: the rendered output text is TRANSPORT text — the same
/// spelling the write path decodes with `raw_bytes` (format escapes
/// arrive E400-escaped from `unicode_escape_text`, `%s` args verbatim)
/// — so the -v store must NOT re-encode it with
/// `entry_encode_value_text`, which E400-escapes every marker-zone
/// char and would double-escape the pairs
/// (`printf -v v '\uE000\uE001'` stored a double-escaped value;
/// `printf -v v '%s' "$w2"` did the same to the argument). Round-trip
/// through the final bytes instead: identity on well-formed transport,
/// and it normalizes any lone marker char a conversion emitted (`%C`)
/// exactly the way the write path folds it — the variable holds what
/// printf prints. The nameref validation above still keys on the raw
/// output text.
fn printf_output_to_storage(text: String) -> String {
    if text.is_ascii() {
        return text;
    }
    crate::executor::substitution_metadata::bytes_to_shell_text(
        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text),
    )
}

pub(crate) fn assign_printf_output(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    output: String,
    mut variables: Option<&mut VariableStore>,
    stderr: &mut dyn Write,
) -> io::Result<Option<i32>> {
    // The -v operand as written; GNU's special-variable hack keys on
    // it (see note_printf_locale_bind), not on the resolved name.
    let operand = name;
    // GNU printf.def -v: the value is a C string, truncated at the first
    // NUL byte (rubash#1418).
    let output = match output.find('\0') {
        Some(pos) => output[..pos].to_string(),
        None => output,
    };

    // Fast path for plain scalar identifiers with no special attributes:
    // a single `attr_of` lookup replaces 10 separate attribute/marker checks,
    // and `get_mut` updates an existing variable in place without cloning `name`.
    if !name.contains('[') {
        let attrs = env_vars.attr_of(name);
        if !attrs.nameref
            && !attrs.readonly
            && !attrs.integer
            && !attrs.uppercase
            && !attrs.lowercase
            && !attrs.array
            && !attrs.assoc
            && !matches!(
                name,
                "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_LINENO"
                    | "BASH_SOURCE"
                    | "FUNCNAME"
                    | "GROUPS"
                    | "PATH"
            )
            && !crate::locale::is_locale_family_name(name)
            && !is_marked(env_vars, "__RUBASH_CAPCASE_VARS", name)
        {
            let output = printf_output_to_storage(output);
            if let Some(store) = variables {
                let _ = store.set_scalar(name, output.clone());
            }
            if let Some(slot) = env_vars.get_mut(name) {
                *slot = output;
            } else {
                env_vars.insert(name.to_string(), output);
            }
            if attrs.declared_unset {
                env_vars.unmark_name(crate::executor::DECLARED_UNSET_VARS, name);
            }
            return Ok(None);
        }
    }
    // GNU variables.c:2201-2204 find_variable_nameref_for_assignment ->
    // valid_nameref_value: binding a value into a valueless nameref stores
    // it as the new cell, so the output text is validated as a nameref
    // target — `printf -v r /` reports `` printf: `/': not a valid
    // identifier `` and fails (nameref11.sub lines 34/39).
    if valid_identifier(name)
        && is_marked(env_vars, "__RUBASH_NAMEREF_VARS", name)
        && env_vars.get(name).is_none_or(|cell| cell.is_empty())
    {
        if !valid_identifier(&output) && parse_printf_array_target(&output).is_none() {
            writeln!(
                stderr,
                "{}printf: `{}': not a valid identifier",
                diagnostic_prefix(env_vars),
                output
            )?;
            return Ok(Some(1));
        }
        // rubash#3921: the formatted output is DATA, not source — it
        // enters storage via printf_output_to_storage (the transport
        // round-trip; see the helper). The validation above keys on
        // the raw output text, so only the stored spelling is
        // converted here.
        env_vars.insert(name.to_string(), printf_output_to_storage(output));
        // rubash#2905: binding a value retires the declared-unset
        // bit (the state_views bind discipline) — printf -v was the
        // one bind path that left it set, so a `local x` filled by a
        // callee's printf -v still read as unbound to the nounset
        // length forms (${#x[@]} died in _comp__reassemble_words'
        // callers all over bash-completion).
        env_vars.unmark_name(crate::executor::DECLARED_UNSET_VARS, name);
        // rubash#1551 sv_path: binding a nameref cell named PATH is a
        // PATH bind (variables.c:5819/5919 -> phash_flush).
        if name == "PATH" {
            crate::builtins::hash::flush_command_hash_table(env_vars);
        }
        note_printf_locale_bind(env_vars, operand, stderr)?;
        return Ok(None);
    }
    let resolved = resolve_printf_bind_name(env_vars, name);
    let name = resolved.as_ref();
    // GNU printf.def:114 `v == 0 || ASSIGN_DISALLOWED(v, 0)` ->
    // EXECUTION_FAILURE; bind_variable prints the readonly diagnostic
    // naming the resolved variable (variables.c assign_readonly).
    let readonly_name = parse_printf_array_target(name)
        .map(|(base, _)| base)
        .unwrap_or(name);
    if is_marked(env_vars, "__RUBASH_READONLY_VARS", readonly_name) {
        writeln!(
            stderr,
            "{}{}: readonly variable",
            readonly_error_prefix(env_vars),
            readonly_name
        )?;
        return Ok(Some(1));
    }
    // GNU printf.def:114: an att_noassign target (variables.c:1839
    // FUNCNAME, 1886 GROUPS, 1889 BASH_ARGC, 1890 BASH_ARGV, 1892
    // BASH_SOURCE, 1893 BASH_LINENO) fails the same ASSIGN_DISALLOWED
    // test but silently (rubash#2369).
    if matches!(
        readonly_name,
        "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "BASH_SOURCE" | "FUNCNAME" | "GROUPS"
    ) && !is_marked(env_vars, crate::executor::UNSET_DYNAMIC_VARS, readonly_name)
    {
        return Ok(Some(1));
    }
    if let Some((base, subscript)) = parse_printf_array_target(name) {
        if is_marked(env_vars, "__RUBASH_ASSOC_VARS", base) {
            // The executor pre-resolved the operand under ExpandedOnce rules
            // and marker-encoded the resulting key; plain argv text stays
            // literal.
            let key = crate::executor::arithmetic::decode_arithmetic_assoc_key(subscript)
                .unwrap_or_else(|| subscript.to_string());
            // rubash#3921: the transport round-trip (see
            // printf_output_to_storage) applies after the attribute
            // transform, at the last step before storage.
            let output = printf_output_to_storage(printf_attribute_value(env_vars, base, output));
            if let Some(store) = variables.as_deref_mut() {
                let _ = store.set_associative_element(base, &key, output.clone());
            }
            assign_printf_assoc_element(env_vars, base, &key, output);
        } else if let Some(index) = resolve_printf_indexed_subscript(env_vars, base, subscript) {
            // rubash#3921: the transport round-trip (see
            // printf_output_to_storage) applies after the attribute
            // transform, at the last step before storage.
            let output = printf_output_to_storage(printf_attribute_value(env_vars, base, output));
            assign_printf_indexed_element(env_vars, base, index, output);
            // rubash#616 (plan Phase 1a): rebuild the structured cell from
            // the mirror this element write just produced. A direct typed
            // element write would EXTEND whatever cell is present — an empty
            // map or a Scalar storage render left by `declare -i a=(...)`
            // — and the resulting incomplete cell would shadow the mirror
            // count for `${#name[@]}`.
            if let Some(store) = variables.as_deref_mut() {
                if let Some(mirror) = env_vars.get(base) {
                    crate::executor::sync_typed_indexed_storage(store, base, mirror);
                }
            }
        } else {
            // GNU bind_variable -> assign_array_element -> array_expand_index:
            // `@`/`*` (and any subscript the index expansion rejects) reports
            // `name[sub]: bad array subscript` (builtin_error) and fails the
            // assignment with status 1.
            writeln!(
                stderr,
                "{}{name}: bad array subscript",
                diagnostic_prefix(env_vars),
            )?;
            return Ok(Some(1));
        }
        // rubash#2905: the element bind retires the base's
        // declared-unset bit, like every other bind path.
        env_vars.unmark_name(crate::executor::DECLARED_UNSET_VARS, base);
        note_printf_locale_bind(env_vars, operand, stderr)?;
        return Ok(None);
    }

    // rubash#3921: the transport round-trip (see
    // printf_output_to_storage) applies after the attribute transform,
    // at the last step before storage.
    let output = printf_output_to_storage(printf_attribute_value(env_vars, name, output));
    // GNU bind_variable on an array writes element 0 and keeps the others.
    // The typed cell follows the mirror, or `${name[0]}` reads the old array.
    if is_marked(env_vars, "__RUBASH_ASSOC_VARS", name) {
        assign_printf_assoc_element(env_vars, name, "0", output);
        if let (Some(store), Some(mirror)) = (variables, env_vars.get(name)) {
            crate::executor::sync_typed_assoc_storage(store, name, mirror);
        }
    } else if is_marked(env_vars, "__RUBASH_ARRAY_VARS", name) {
        assign_printf_indexed_element(env_vars, name, 0, output);
        if let (Some(store), Some(mirror)) = (variables, env_vars.get(name)) {
            crate::executor::sync_typed_indexed_storage(store, name, mirror);
        }
    } else {
        if let Some(store) = variables {
            let _ = store.set_scalar(name, output.clone());
        }
        env_vars.insert(name.to_string(), output);
    }
    // rubash#2905: the scalar bind retires the declared-unset bit.
    env_vars.unmark_name(crate::executor::DECLARED_UNSET_VARS, name);
    // GNU variables.c:5819/5919 sv_path -> phash_flush (rubash#1551):
    // a printf -v bind of PATH is a bind.
    if name == "PATH" {
        crate::builtins::hash::flush_command_hash_table(env_vars);
    }
    note_printf_locale_bind(env_vars, operand, stderr)?;
    Ok(None)
}

fn parse_printf_array_target(name: &str) -> Option<(&str, &str)> {
    let (base, subscript) = name.split_once('[')?;
    let subscript = subscript.strip_suffix(']')?;
    valid_identifier(base).then_some((base, subscript))
}

/// `printf -v name[sub]` up to the bind, for the executor's in-place element
/// write: the value in storage form and the builtin's status.
pub(crate) fn render_element_value(
    format: &str,
    args: &[&str],
    env_vars: &mut crate::shell::var_table::VarTable,
    stderr: &mut dyn Write,
) -> io::Result<(String, String, i32)> {
    let _locale_guard = printf_needs_locale_guard(format, args, Some("_"), env_vars)
        .then(|| crate::locale::ShellLocaleGuard::new(&*env_vars));
    let rendered = render(format, args, env_vars, true);
    for error in rendered.errors() {
        writeln!(stderr, "{error}")?;
    }
    let raw_output = rendered.var_text;
    let mut storage_src = raw_output.as_str();
    if let Some(nul) = storage_src.find('\0') {
        storage_src = &storage_src[..nul];
    }
    Ok((
        raw_output.clone(),
        printf_output_to_storage(storage_src.to_string()),
        rendered.status,
    ))
}

pub(crate) fn resolve_printf_indexed_subscript(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
    subscript: &str,
) -> Option<usize> {
    if subscript.is_empty() {
        return None;
    }

    // GNU arrayfunc.c:1373-1377 array_expand_index clears
    // this_command_name around evalexp (rubash#3295).
    let raw_index = {
        let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
        crate::executor::arithmetic::eval_conditional_arith_value(subscript, env_vars)?
    };
    if raw_index >= 0 {
        return usize::try_from(raw_index).ok();
    }

    let current = env_vars.get(name)?;
    let max_index = indexed_array_entries(current).keys().next_back().copied()?;
    let resolved = i128::try_from(max_index)
        .ok()?
        .checked_add(1)?
        .checked_add(raw_index)?;
    usize::try_from(resolved).ok()
}

fn assign_printf_indexed_element(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    index: usize,
    output: String,
) {
    let mut entries = env_vars
        .get(name)
        .map(|value| indexed_array_entries(value))
        .unwrap_or_default();
    entries.insert(index, output);
    env_vars.insert(name.to_string(), format_indexed_array_storage(entries));
    // rubash#3061: the array attribute lives in the VarTable's
    // structured flag map — for the ten attribute keys that map is
    // authoritative and NO serialized string is maintained, so the
    // mark must go through mark_name (as declare/read do). The old
    // raw-string write into the values map was invisible to attr_of,
    // and a scalar read-back of the variable then returned the raw
    // storage render instead of projecting element 0 (GNU
    // printf.def:112 binds via builtin_bind_variable, the same
    // variables.c path as a plain `x[0]=...` assignment).
    env_vars.mark_name(crate::executor::types::ARRAY_VARS, name);
    // rubash#4418: `local w; printf -v "w[0]" %s ab` binds an element on a
    // declared-unset variable; clear DECLARED_UNSET_VARS so `${#w[0]}` under
    // `set -u` sees the bound array instead of reporting `unbound variable`.
    env_vars.unmark_name(crate::executor::types::DECLARED_UNSET_VARS, name);
}

fn assign_printf_assoc_element(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    key: &str,
    output: String,
) {
    let mut entries = env_vars
        .get(name)
        .map(|value| parse_assoc_words(value))
        .unwrap_or_default();
    if let Some((_, value)) = entries
        .iter_mut()
        .rev()
        .find(|(entry_key, _)| entry_key == key)
    {
        *value = output;
    } else {
        entries.push((key.to_string(), output));
    }
    env_vars.insert(name.to_string(), format_assoc_storage(entries));
    env_vars.unmark_name(crate::executor::types::DECLARED_UNSET_VARS, name);
}

fn is_marked(env_vars: &crate::shell::var_table::VarTable, marker: &str, name: &str) -> bool {
    env_vars.is_marked(marker, name)
}

/// GNU's stdout is a line-buffered stdio stream (shell.c:1921-1922
/// sh_setlinebuf). lib/sh/setlinebuf.c hands setvbuf a private
/// LBUF_BUFSIZE buffer of 2016 bytes when bash is built with its own
/// malloc (the upstream configure default); a `--without-bash-malloc`
/// build (most distribution packages) leaves the buffer to glibc, which
/// sizes it from st_blksize (4096 on pipes, regular files and
/// /dev/null). Decision (GNU-compatible option): model the upstream
/// default. The model reproduces where that stream hands bytes to
/// write(2): after every newline, when a byte arrives at a full buffer,
/// and at PRETURN's fflush.
const STDIO_BUFSIZ: usize = 2016;

/// The lazily rendered shell diagnostic prefix. GNU builtin_error calls
/// error_prolog only when a diagnostic is actually printed; the old
/// per-pass `diagnostic_prefix(env_vars)` paid several table lookups and
/// allocations on every pass of every printf, error or not.
struct LazyPrefix(Option<String>);

impl LazyPrefix {
    fn with<S: BuildHasher>(
        &mut self,
        env_vars: &HashMap<String, String, S>,
        body: &str,
    ) -> String {
        let prefix = self.0.get_or_insert_with(|| diagnostic_prefix(env_vars));
        let mut line = String::with_capacity(prefix.len() + body.len());
        line.push_str(prefix);
        line.push_str(body);
        line
    }
}

/// The printf output sink: either the `-v` variable buffer (GNU vbadd —
/// no stdio involved) or the modelled stdout stream.
struct PrintfOutput {
    segments: Vec<PrintfSegment>,
    /// `-v`: the accumulated value, shell-text transport.
    var: Option<String>,
    /// Retain each byte once. A flush records its range without copying
    /// a line into another allocation or shifting the remaining bytes.
    bytes: Vec<u8>,
    /// Deferred pass-boundary byte offsets for pass 1+ recorded while
    /// `has_error` is false (pass 0 always starts at offset 0 and is tracked
    /// by `pass_count`), avoiding a `Vec<usize>` heap allocation on every
    /// single-pass `printf`.
    pass_starts: Vec<usize>,
    pass_count: usize,
    pending_start: usize,
    /// GNU `tw`: bytes produced in the current pass (printf.def:368 resets
    /// it per pass; PC adds 1 per byte, PF adds printf's byte count).
    pass_bytes: usize,
    conversion_error: bool,
    has_error: bool,
    bound_arrays: Vec<String>,
}

impl PrintfOutput {
    fn new_with_buf(to_var: bool, bytes: Vec<u8>, var_cap: usize) -> Self {
        PrintfOutput {
            segments: Vec::new(),
            var: to_var.then(|| String::with_capacity(var_cap)),
            bytes,
            pass_starts: Vec::new(),
            pass_count: 0,
            pending_start: 0,
            pass_bytes: 0,
            conversion_error: false,
            has_error: false,
            bound_arrays: Vec::new(),
        }
    }

    fn begin_pass(&mut self) {
        self.pass_bytes = 0;
        if self.var.is_none() {
            if self.has_error {
                self.segments.push(PrintfSegment::PassBoundary);
            } else {
                if self.pass_count > 0 {
                    self.pass_starts.push(self.bytes.len());
                }
                self.pass_count += 1;
            }
        }
    }

    /// Emit converted or literal text (shell-text transport).
    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(var) = self.var.as_mut() {
            self.pass_bytes += if text.is_ascii() {
                text.len()
            } else {
                escape::raw_text_len(text)
            };
            var.push_str(text);
            return;
        }
        let start = self.bytes.len();
        if text.is_ascii() {
            self.bytes.extend_from_slice(text.as_bytes());
        } else {
            escape::append_raw_bytes(&mut self.bytes, text);
        }
        self.pass_bytes += self.bytes.len() - start;
        if self.has_error {
            self.settle_up_to(start, self.bytes.len());
        }
    }

    /// Hand the buffer to write(2) wherever glibc's line-buffered putc
    /// would: a newline flushes through itself, and a byte arriving at a
    /// full buffer flushes the full buffer first. `start` is where the
    /// newly appended bytes begin and `len` is the active prefix length.
    fn settle_up_to(&mut self, start: usize, len: usize) {
        let mut cut = self.pending_start;
        let mut index = start;
        while index < len {
            let limit = cut + STDIO_BUFSIZ;
            let scan_end = len.min(limit);
            if let Some(offset) = self.bytes[index..scan_end]
                .iter()
                .position(|&byte| byte == b'\n')
            {
                let newline = index + offset;
                self.segments.push(PrintfSegment::Bytes(cut..newline + 1));
                cut = newline + 1;
                index = cut;
                continue;
            }
            if len > limit {
                self.segments.push(PrintfSegment::Bytes(cut..limit));
                cut = limit;
                index = limit;
                continue;
            }
            break;
        }
        self.pending_start = cut;
    }

    /// Materialize the deferred `PassBoundary` and `Bytes` segments up to the
    /// current byte offset so the first diagnostic lands at the exact modelled
    /// line-buffered boundary.
    fn materialize_deferred_segments(&mut self) {
        if self.has_error {
            return;
        }
        self.has_error = true;
        if self.var.is_some() {
            return;
        }
        let total = self.bytes.len();
        let starts = std::mem::take(&mut self.pass_starts);
        if self.pass_count > 0 {
            self.segments.push(PrintfSegment::PassBoundary);
            let pass0_end = starts.first().copied().unwrap_or(total);
            if pass0_end > 0 {
                self.settle_up_to(0, pass0_end);
            }
            for (i, &pass_start) in starts.iter().enumerate() {
                self.segments.push(PrintfSegment::PassBoundary);
                let pass_end = starts.get(i + 1).copied().unwrap_or(total);
                if pass_end > pass_start {
                    self.settle_up_to(pass_start, pass_end);
                }
            }
        }
    }

    /// PRETURN's fflush (printf.def:127-128).
    fn finish(&mut self) {
        if self.has_error && self.pending_start < self.bytes.len() {
            self.segments
                .push(PrintfSegment::Bytes(self.pending_start..self.bytes.len()));
            self.pending_start = self.bytes.len();
        }
    }

    fn error(&mut self, line: String) {
        self.materialize_deferred_segments();
        self.segments.push(PrintfSegment::Error(line));
    }
}

fn render(
    format: &str,
    args: &[&str],
    env_vars: &mut crate::shell::var_table::VarTable,
    to_var: bool,
) -> RenderedPrintf {
    render_with_bytes_buf(format, args, env_vars, to_var, Vec::new())
}

fn render_with_bytes_buf(
    format: &str,
    args: &[&str],
    env_vars: &mut crate::shell::var_table::VarTable,
    to_var: bool,
    bytes_buf: Vec<u8>,
) -> RenderedPrintf {
    let var_cap = if to_var { format.len().max(32) } else { 0 };
    // An empty format still starts one pass but has no ops to cache.
    if format.is_empty() {
        return render_program(&[], args, env_vars, to_var, bytes_buf, 0);
    }
    let mut bytes_buf = Some(bytes_buf);
    program::with_compiled(format, |ops| {
        render_program(
            ops,
            args,
            env_vars,
            to_var,
            bytes_buf.take().unwrap_or_default(),
            var_cap,
        )
    })
}

fn render_program(
    ops: &[program::Op],
    args: &[&str],
    env_vars: &mut crate::shell::var_table::VarTable,
    to_var: bool,
    bytes_buf: Vec<u8>,
    var_cap: usize,
) -> RenderedPrintf {
    let mut out = PrintfOutput::new_with_buf(to_var, bytes_buf, var_cap);
    let mut prefix = LazyPrefix(None);
    let mut arg_index = 0;
    let mut stopped = None;

    // printf.def:825: at least one pass; repeat while arguments remain and
    // the pass consumed some (a format with no conversions runs once).
    // printf.def:819's ferror abort is pass-granular — one PassBoundary
    // segment per pass so the ordered-output route can both locate the
    // failing pass and tell a printf log from an unmarked builtin's
    // (rubash#3453).
    loop {
        let before_arg = arg_index;
        out.begin_pass();
        if let Some(status) = run_pass(ops, args, &mut arg_index, &mut out, &mut prefix, env_vars) {
            stopped = Some(status);
            break;
        }
        if arg_index >= args.len() || arg_index == before_arg {
            break;
        }
    }
    out.finish();

    // A stop is not itself an error: the %b \c stop ends output with the
    // status the conversions earned (rubash#1200); error-class stops carry
    // EXECUTION_FAILURE themselves.
    let status = if out.conversion_error {
        EXECUTION_FAILURE
    } else {
        stopped.unwrap_or(EXECUTION_SUCCESS)
    };
    RenderedPrintf {
        segments: out.segments,
        bytes: out.bytes,
        var_text: out.var.unwrap_or_default(),
        bound_arrays: out.bound_arrays,
        status,
        has_error: out.has_error,
    }
}

/// One pass over the compiled format. `Some(status)` stops the builtin
/// (PRETURN), `None` finishes the pass normally.
fn run_pass(
    ops: &[program::Op],
    args: &[&str],
    arg_index: &mut usize,
    out: &mut PrintfOutput,
    prefix: &mut LazyPrefix,
    env_vars: &mut crate::shell::var_table::VarTable,
) -> Option<i32> {
    for op in ops {
        let template = match op {
            program::Op::Text(text) => {
                out.text(text);
                continue;
            }
            program::Op::Warn(body) => {
                let line = prefix.with(env_vars, body);
                out.error(line);
                continue;
            }
            program::Op::Fatal(body) => {
                let line = prefix.with(env_vars, body);
                out.error(line);
                return Some(EXECUTION_FAILURE);
            }
            program::Op::Conv(spec) => spec,
        };

        // Only a `*` width/precision mutates the spec; every other
        // conversion borrows the compiled one (the old path cloned the
        // whole spec, strings included, per conversion).
        let dynamic_spec;
        let spec: &FormatSpec = if template.width_from_arg || template.precision_from_arg {
            let mut owned = template.clone();
            let dynamic = resolve_dynamic_format_args(&mut owned, args, arg_index);
            // GNU getint/chk_converror: every diagnostic from a `*'
            // width/precision argument is a conversion error (rc 1),
            // but processing continues with the clamped fallback.
            if !dynamic.is_empty() {
                out.conversion_error = true;
            }
            for body in dynamic {
                let line = prefix.with(env_vars, &body);
                out.error(line);
            }
            dynamic_spec = owned;
            &dynamic_spec
        } else {
            template
        };

        // Inline (non-`*') width/precision overflow splits along GNU's
        // two output engines:
        //   * the PF macro hands the directive to the C library, whose
        //     printf fails with EOVERFLOW: builtin_error prints
        //     strerror(errno), the directive's output is lost, and
        //     PRETURN stops the whole builtin (rc 1);
        //   * printstr/printwidestr re-parse the digit run with
        //     decodeint(diagnose=1): report_erange names the digits,
        //     conversion_error is set (rc 1), and the remaining format
        //     keeps processing.
        let wide_form = spec.wide || matches!(spec.specifier, 'S' | 'C');
        let printstr_form = wide_form || matches!(spec.specifier, 'b' | 'q' | 'Q' | 'T');
        if spec.specifier != 'n' && (spec.inline_width_overflow || spec.inline_precision_overflow) {
            if printstr_form {
                let digits = spec
                    .precision_digits
                    .as_deref()
                    .or(spec.width_digits.as_deref())
                    .unwrap_or_default();
                let line = prefix.with(
                    env_vars,
                    &format!("printf: {digits}: Numerical result out of range"),
                );
                out.error(line);
                out.conversion_error = true;
            } else {
                let line = prefix.with(env_vars, "printf: Value too large for defined data type");
                out.error(line);
                out.conversion_error = true;
                return Some(EXECUTION_FAILURE);
            }
        }

        match spec.specifier {
            'n' => {
                // GNU printf.def:654-671: %n binds `tw`, the BYTE count
                // written in the CURRENT pass (tw is reset at the top of
                // every pass, printf.def:368); an operand that is not a
                // valid identifier is sh_invalidid + PRETURN.
                let name = next_arg(args, arg_index);
                if name.is_empty() {
                    // `if (var && *var)': an empty operand binds nothing.
                } else if valid_identifier(name) {
                    // GNU bind_variable on an array writes element 0.
                    // Storing a bare scalar left the typed cell holding
                    // the old array.
                    let count = out.pass_bytes.to_string();
                    if is_marked(env_vars, "__RUBASH_ASSOC_VARS", name) {
                        assign_printf_assoc_element(env_vars, name, "0", count);
                        out.bound_arrays.push(name.to_string());
                    } else if is_marked(env_vars, "__RUBASH_ARRAY_VARS", name) {
                        assign_printf_indexed_element(env_vars, name, 0, count);
                        out.bound_arrays.push(name.to_string());
                    } else {
                        env_vars.insert(name.to_string(), count);
                    }
                } else {
                    let line = prefix.with(
                        env_vars,
                        &format!("printf: `{name}': not a valid identifier"),
                    );
                    out.error(line);
                    out.conversion_error = true;
                    return Some(EXECUTION_FAILURE);
                }
            }
            'T' => {
                let value = if *arg_index < args.len() {
                    next_arg(args, arg_index)
                } else {
                    "-1"
                };
                let (rendered, error) = format_time_value(value, spec, env_vars);
                if let Some(error) = error {
                    // GNU getintmax + chk_converror: an invalid time
                    // argument is a conversion error; the value still
                    // prints (rubash#1116).
                    out.conversion_error = true;
                    let line = prefix.with(env_vars, &error);
                    out.error(line);
                }
                out.text(&rendered);
            }
            _ => {
                // GNU getstr/getintmax distinguish a MISSING argument
                // (""/0 without complaint) from a PRESENT empty one
                // (sh_invalidnum, value 0). printf.tests line 388.
                let arg_present = *arg_index < args.len();
                let value = next_arg(args, arg_index);
                let mut scratch = [0; 64];
                let (rendered, stop_output, diagnostics) =
                    format_value(value, spec, arg_present, &mut scratch);
                for (body, fatal) in diagnostics {
                    if fatal {
                        out.conversion_error = true;
                    }
                    let line = prefix.with(env_vars, &body);
                    out.error(line);
                }
                out.text(&rendered);
                if stop_output {
                    // %b \c (printstr -> PRETURN) stops without failing.
                    return Some(EXECUTION_SUCCESS);
                }
            }
        }
    }
    None
}

fn next_arg<'a>(args: &'a [&str], arg_index: &mut usize) -> &'a str {
    let value = args.get(*arg_index).copied().unwrap_or("");
    *arg_index += 1;
    value
}

#[cfg(test)]
#[path = "printf_tests.rs"]
mod tests;

#[cfg(test)]
mod printf_fastpath_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    #[test]
    fn locale_guard_predicate_classifies_ascii_vs_locale_sensitive() {
        let mut env =
            crate::shell::var_table::VarTable::from_values(std::collections::HashMap::new());
        assert!(!printf_needs_locale_guard(
            "%s-%d\n",
            &["foo", "42"],
            None,
            &env
        ));
        assert!(!printf_needs_locale_guard(
            "%q",
            &["hello world"],
            None,
            &env
        ));
        assert!(!printf_needs_locale_guard(
            "%04x %o %u",
            &["255", "8", "9"],
            Some("out"),
            &env
        ));
        // Must require locale guard for floats, time, %b, \u, octal/hex escapes, non-ASCII, case attrs.
        assert!(printf_needs_locale_guard("%.2f", &["3.14"], None, &env));
        assert!(printf_needs_locale_guard("%(%Y)T", &["0"], None, &env));
        assert!(printf_needs_locale_guard("%b", &["hi"], None, &env));
        assert!(printf_needs_locale_guard("\\u0041", &[], None, &env));
        assert!(printf_needs_locale_guard("\\x80", &[], None, &env));
        assert!(printf_needs_locale_guard("%s", &["café"], None, &env));
        assert!(printf_needs_locale_guard("%s", &["hi"], Some("a[é]"), &env));
        env.insert("__RUBASH_UPPERCASE_VARS".to_string(), "out".to_string());
        assert!(printf_needs_locale_guard("%s", &["hi"], Some("out"), &env));
    }

    #[test]
    fn printf_v_and_stdout_match_legacy_always_guarded_path() {
        let cases: &[&[&str]] = &[
            &["-v", "out", "%s-%04d", "item", "7"],
            &["-vout", "%q", "a b'c"],
            &["%s %d %x\n", "hi", "42", "255"],
            &["%q\n", "hello world"],
            &["%d\n", "not_a_number"],
            &["%.2f\n", "3.5"],
        ];
        for args in cases {
            let mut env_fast =
                crate::shell::var_table::VarTable::from_values(std::collections::HashMap::new());
            let mut vars_fast = VariableStore::from_var_table(&env_fast);
            let mut out_fast = Vec::new();
            let mut err_fast = Vec::new();
            let status_fast = execute_with_io_and_store(
                args.iter().copied(),
                &mut env_fast,
                Some(&mut vars_fast),
                &mut out_fast,
                &mut err_fast,
                None,
            )
            .unwrap();

            // Legacy reference: always install ShellLocaleGuard and clone args.
            let mut env_ref =
                crate::shell::var_table::VarTable::from_values(std::collections::HashMap::new());
            let mut vars_ref = VariableStore::from_var_table(&env_ref);
            let mut out_ref = Vec::new();
            let mut err_ref = Vec::new();
            let status_ref = {
                let _guard = crate::locale::ShellLocaleGuard::new(&env_ref);
                let cloned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
                execute_with_io_and_store(
                    cloned.iter().map(String::as_str),
                    &mut env_ref,
                    Some(&mut vars_ref),
                    &mut out_ref,
                    &mut err_ref,
                    None,
                )
                .unwrap()
            };

            assert_eq!(status_fast, status_ref, "status mismatch for {args:?}");
            assert_eq!(out_fast, out_ref, "stdout mismatch for {args:?}");
            assert_eq!(err_fast, err_ref, "stderr mismatch for {args:?}");
            assert_eq!(
                env_fast.get("out"),
                env_ref.get("out"),
                "var mismatch for {args:?}"
            );
        }
    }

    #[test]
    fn executor_printf_v_array_and_posixly_correct_parity() {
        let mut exec = crate::executor::Executor::new();
        let script = r#"
            a=(x y z)
            printf -v 'a[1]' '%s-%d' mid 2
            printf -v plain '%q' 'hello world'
            printf -v POSIXLY_CORRECT '%s' 1
        "#;
        let tokens = tokenize(script);
        let ast = parse(&tokens);
        exec.execute_ast(&ast).unwrap();
        assert_eq!(exec.last_exit_code(), 0);
        assert_eq!(
            exec.shell_state.env_vars.get("plain").map(String::as_str),
            Some(r"hello\ world")
        );
        assert!(exec.shell_state.env_vars.shell_option_enabled("posix"));
    }
}
