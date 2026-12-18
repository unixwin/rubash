//! `printf` builtin.
//!
//! GNU Bash source ownership:
//! - builtins/printf.def (`printf_builtin`)

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;
use std::io::{self, Write};

use crate::shell::VariableStore;

mod escape;
mod float;
mod identifier;
mod longdouble;
mod number;
mod spec;
pub(crate) mod time;
mod value;

use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::markers::STORAGE_WORD_PREFIX_STR;
use escape::expand_format_escape;
use identifier::valid_identifier;
use spec::{parse_format_spec, resolve_dynamic_format_args, valid_format_specifier};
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

/// One production-ordered unit of a printf rendering: converted text
/// for stdout, or a diagnostic for stderr.
#[derive(Debug, Clone)]
enum PrintfSegment {
    Text(String),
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
struct RenderedPrintf {
    /// The rendering in production order: converted text and
    /// diagnostics interleaved exactly as GNU emits them. GNU
    /// line-buffers stdout (shell.c:1921-1922 sh_setlinebuf), so a
    /// diagnostic for one conversion lands between the values of
    /// the conversions around it in a merged stream
    /// (`printf '%d\n' 5 bad 7` -> 5, diagnostic, 0, 7 —
    /// rubash#3324), not before all the output the way the old
    /// separate output/errors pair implied.
    segments: Vec<PrintfSegment>,
    status: i32,
    stop_output: bool,
    /// GNU printf.def's global `conversion_error': any printf_erange /
    /// sh_invalidnum / EOVERFLOW diagnostic makes the builtin exit status 1
    /// even though processing continues (printf.def:826-827). Warnings
    /// (invalid time format, tescape missing-digit) never set it.
    conversion_error: bool,
}

impl RenderedPrintf {
    /// The converted text alone (all Text segments concatenated),
    /// for the `-v` assignment: the variable gets the output, the
    /// diagnostics still go to stderr.
    fn output_text(&self) -> String {
        let mut output = String::new();
        for segment in &self.segments {
            if let PrintfSegment::Text(text) = segment {
                output.push_str(text);
            }
        }
        output
    }

    /// The diagnostics alone, in production order.
    fn errors(&self) -> Vec<String> {
        self.segments
            .iter()
            .filter_map(|segment| match segment {
                PrintfSegment::Error(body) => Some(body.clone()),
                PrintfSegment::Text(_) | PrintfSegment::PassBoundary => None,
            })
            .collect()
    }
}

/// Append converted text to the ordered segments, coalescing with a
/// trailing Text segment so the log stays one chunk per write.
fn push_printf_text(segments: &mut Vec<PrintfSegment>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(PrintfSegment::Text(last)) = segments.last_mut() {
        last.push_str(text);
    } else {
        segments.push(PrintfSegment::Text(text.to_string()));
    }
}

fn push_printf_error(segments: &mut Vec<PrintfSegment>, body: String) {
    segments.push(PrintfSegment::Error(body));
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
    let _locale_guard = crate::locale::ShellLocaleGuard::new(&*env_vars);
    // W_ARRAYREF (in-band ARRAYREF_FLAG) is consumed by the executor's
    // SET_VFLAGS pre-pass (printf.def:305); strip any surviving prefix off
    // the operand text so it never leaks into format/arguments.
    let stripped_args: Vec<String> = args
        .into_iter()
        .map(|arg| {
            crate::builtins::arrayref::take_arrayref_flag(arg)
                .1
                .to_string()
        })
        .collect();
    let args: Vec<&str> = stripped_args.iter().map(String::as_str).collect();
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

    let rendered = render(format, &args[index + 1..], env_vars);
    // GNU line-buffers stdout (shell.c:1921-1922 sh_setlinebuf), so
    // the diagnostics interleave with the output in production
    // order in a merged stream — the segments ARE that order
    // (rubash#3324; the old code emitted all errors first, which
    // was only right for a single conversion: `printf '%d\n' abc`
    // prints the diagnostic, then `0`, either way — rubash#1134).
    // With separate streams the relative order is unobservable.
    let mut assign_status = None;
    if let Some(name) = output_var {
        for error in rendered.errors() {
            writeln!(stderr, "{error}")?;
        }
        assign_status =
            assign_printf_output(env_vars, name, rendered.output_text(), variables, stderr)?;
    } else {
        let mut pass_boundary = pass_boundary;
        // GNU line-buffers stdout (shell.c:1921-1922 sh_setlinebuf):
        // stdout text stays buffered until a newline or the end-of-builtin
        // flush, while stderr diagnostics emit immediately. That keeps
        // multi-line conversions interleaved (`printf '%d\n' 5 bad 7` ->
        // 5, diag, 0, 7; rubash#3324) while placing all diagnostics on a
        // single line ahead of that line's formatted text (`printf '%d %d\n'
        // 08 09 2>&1` -> diag 08, diag 09, `0 0`; rubash#4726).
        let mut pending_stdout: Vec<u8> = Vec::new();
        for segment in &rendered.segments {
            match segment {
                PrintfSegment::Text(text) => {
                    pending_stdout.extend_from_slice(&escape::raw_bytes(text));
                    if let Some(last_nl) = pending_stdout.iter().rposition(|&b| b == b'\n') {
                        stdout.write_all(&pending_stdout[..=last_nl])?;
                        pending_stdout.drain(..=last_nl);
                    }
                }
                PrintfSegment::Error(body) => {
                    writeln!(stderr, "{body}")?;
                }
                PrintfSegment::PassBoundary => {
                    // A one-byte marker on the boundary channel becomes
                    // a pass-boundary chunk in the ordered log
                    // (rubash#3453); no boundary sink means no markers.
                    if let Some(boundary) = pass_boundary.as_mut() {
                        let _ = boundary.write_all(&[0]);
                    }
                }
            }
        }
        if !pending_stdout.is_empty() {
            stdout.write_all(&pending_stdout)?;
        }
    }

    Ok(assign_status.unwrap_or(rendered.status))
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

fn valid_printf_array_target(name: &str, env_vars: &crate::shell::var_table::VarTable) -> bool {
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
fn resolve_printf_bind_name(env_vars: &crate::shell::var_table::VarTable, name: &str) -> String {
    if !valid_identifier(name) || !is_marked(env_vars, "__RUBASH_NAMEREF_VARS", name) {
        return name.to_string();
    }
    let mut current = name.to_string();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..8 {
        if !seen.insert(current.clone()) {
            return name.to_string();
        }
        let cell = env_vars.get(&current).cloned().unwrap_or_default();
        if cell.is_empty() {
            return current;
        }
        if !valid_identifier(cell.as_str())
            || !is_marked(env_vars, "__RUBASH_NAMEREF_VARS", cell.as_str())
        {
            return cell;
        }
        current = cell;
    }
    name.to_string()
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
fn printf_output_to_storage(text: &str) -> String {
    crate::executor::substitution_metadata::bytes_to_shell_text(
        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(text),
    )
}

fn assign_printf_output(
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
        env_vars.insert(name.to_string(), printf_output_to_storage(&output));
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
    let name = resolved.as_str();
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
            let output = printf_output_to_storage(&printf_attribute_value(env_vars, base, output));
            if let Some(store) = variables.as_deref_mut() {
                let _ = store.set_associative_element(base, &key, output.clone());
            }
            assign_printf_assoc_element(env_vars, base, &key, output);
        } else if let Some(index) = resolve_printf_indexed_subscript(env_vars, base, subscript) {
            // rubash#3921: the transport round-trip (see
            // printf_output_to_storage) applies after the attribute
            // transform, at the last step before storage.
            let output = printf_output_to_storage(&printf_attribute_value(env_vars, base, output));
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
    let output = printf_output_to_storage(&printf_attribute_value(env_vars, name, output));
    if let Some(store) = variables {
        let _ = store.set_scalar(name, output.clone());
    }
    env_vars.insert(name.to_string(), output);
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

fn resolve_printf_indexed_subscript(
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
    let max_index = indexed_entries(current).keys().next_back().copied()?;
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
        .map(|value| indexed_entries(value))
        .unwrap_or_default();
    entries.insert(index, output);
    env_vars.insert(name.to_string(), format_indexed_storage(entries));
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
        .map(|value| assoc_entries(value))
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

fn indexed_entries(value: &str) -> BTreeMap<usize, String> {
    let Some(rendered) = value.strip_prefix(STORAGE_WORD_PREFIX) else {
        return value
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
            .map(split_storage_words)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let value = value
                    .split_once('=')
                    .map(|(_, value)| value)
                    .unwrap_or(&value);
                (index, unquote_storage_value(value))
            })
            .collect();
    };

    let Some(inner) = rendered
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return BTreeMap::new();
    };

    split_storage_words(inner)
        .into_iter()
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            let index = key
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<usize>()
                .ok()?;
            Some((index, unquote_storage_value(value)))
        })
        .collect()
}

fn assoc_entries(value: &str) -> Vec<(String, String)> {
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Vec::new();
    };

    // Fold transient duplicated segments to one binding per key (rubash#618:
    // the element-write path appends instead of re-rendering, so repeats can
    // be in flight) — same first-slot / last-value contract as the other two
    // storage parsers, via the single shared helper.
    crate::executor::assignment_helpers::dedupe_assoc_entries(
        split_storage_words(inner)
            .into_iter()
            .filter_map(|part| {
                let (key, value) = part.split_once('=')?;
                Some((
                    unquote_storage_value(key.trim_start_matches('[').trim_end_matches(']')),
                    unquote_storage_value(value),
                ))
            })
            .collect(),
    )
}

fn format_indexed_storage(entries: BTreeMap<usize, String>) -> String {
    let rendered = entries
        .into_iter()
        .map(|(index, value)| format!("[{index}]={}", quote_storage_value(&value)))
        .collect::<Vec<_>>()
        .join(" ");
    format!("{STORAGE_WORD_PREFIX_STR}({rendered})")
}

fn format_assoc_storage(entries: Vec<(String, String)>) -> String {
    format!(
        "({})",
        entries
            .into_iter()
            .map(|(key, value)| format!(
                "[{}]={}",
                quote_assoc_key(&key),
                quote_storage_value(&value)
            ))
            .collect::<Vec<_>>()
            .join(" ")
    )
}

fn quote_assoc_key(key: &str) -> String {
    // The storage form is re-parsed by split_storage_words on every
    // read: a bare `'` opens a single-quote span that swallows the
    // rest of the pair list (assoc9.sub printf -v a[$b] with
    // b="80's" stored key `80s`), so it forces quoting like
    // whitespace, `"`, `\`, `]`, backtick and `$` — matching the
    // executor/declare quoters.
    if !key.is_empty()
        && !key
            .chars()
            .any(|ch| ch.is_ascii_whitespace() || matches!(ch, '\'' | '"' | '\\' | ']' | '`' | '$'))
    {
        return key.to_string();
    }
    quote_storage_value(key)
}

fn quote_storage_value(value: &str) -> String {
    if value.contains(['\n', '\r', '\'']) {
        return format!(
            "$'{}'",
            value
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\'', "\\'")
        );
    }

    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`")
    )
}

fn unquote_storage_value(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        return inner
            .replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\'", "'")
            .replace("\\\\", "\\");
    }

    if let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    {
        return unescape_double_quoted_storage(inner);
    }

    value.to_string()
}

fn unescape_double_quoted_storage(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                output.push(escaped);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

fn split_storage_words(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut chars = value.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(quote_ch) => {
                current.push(ch);
                if ch == '\\' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else if ch == quote_ch {
                    quote = None;
                }
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }

    if !current.is_empty() {
        parts.push(current);
    }

    parts
}

fn is_marked(env_vars: &crate::shell::var_table::VarTable, marker: &str, name: &str) -> bool {
    env_vars.is_marked(marker, name)
}

fn render(
    format: &str,
    args: &[&str],
    env_vars: &mut crate::shell::var_table::VarTable,
) -> RenderedPrintf {
    let mut segments = Vec::new();
    let mut arg_index = 0;
    let mut conversion_error = false;

    // printf.def:819's ferror abort is pass-granular — one PassBoundary
    // segment per pass so the ordered-output route can both locate the
    // failing pass and tell a printf log from an unmarked builtin's
    // (rubash#3453). The marker precedes each pass's own segments, so
    // even a single-pass render carries it.
    if args.is_empty() {
        segments.push(PrintfSegment::PassBoundary);
        return render_one_pass(format, args, &mut arg_index, segments, env_vars);
    }

    while arg_index < args.len() {
        let before_arg = arg_index;
        segments.push(PrintfSegment::PassBoundary);
        let rendered = render_one_pass(format, args, &mut arg_index, segments, env_vars);
        segments = rendered.segments;
        conversion_error |= rendered.conversion_error;
        if rendered.stop_output {
            return RenderedPrintf {
                segments,
                // GNU printf.def: a stop is not itself an error — the %b
                // \c stop (printstr -> PRETURN) ends output with the status
                // the conversions earned, which is SUCCESS unless a
                // conversion error occurred (rubash#1200). The error-class
                // stops inside render_one_pass already carry FAILURE.
                status: if conversion_error {
                    EXECUTION_FAILURE
                } else {
                    rendered.status
                },
                stop_output: true,
                conversion_error,
            };
        }

        if arg_index == before_arg {
            break;
        }
    }

    RenderedPrintf {
        segments,
        status: if conversion_error {
            EXECUTION_FAILURE
        } else {
            EXECUTION_SUCCESS
        },
        stop_output: false,
        conversion_error,
    }
}

fn render_one_pass(
    format: &str,
    args: &[&str],
    arg_index: &mut usize,
    mut segments: Vec<PrintfSegment>,
    env_vars: &mut crate::shell::var_table::VarTable,
) -> RenderedPrintf {
    let mut chars = format.chars().peekable();
    let mut conversion_error = false;
    let prefix = diagnostic_prefix(env_vars);

    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let (expanded, diagnostic) = expand_format_escape(&mut chars);
                push_printf_text(&mut segments, &expanded);
                if let Some(body) = diagnostic {
                    push_printf_error(&mut segments, format!("{prefix}{body}"));
                }
            }
            '%' => {
                if chars.peek() == Some(&'%') {
                    chars.next();
                    push_printf_text(&mut segments, "%");
                    continue;
                }

                let mut spec = match parse_format_spec(&mut chars) {
                    ParsedFormat::Spec(spec) => spec,
                    ParsedFormat::Missing(format) => {
                        push_printf_error(
                            &mut segments,
                            format!("{prefix}printf: `{format}': missing format character"),
                        );
                        return RenderedPrintf {
                            segments,
                            status: EXECUTION_FAILURE,
                            stop_output: true,
                            conversion_error: false,
                        };
                    }
                    ParsedFormat::InvalidTime { rescan } => {
                        // GNU printf.def:609-614: warning naming the NUL
                        // terminator, `%` printed literally, then the scan
                        // restarts just after the `%` — the directive text
                        // is reprocessed as ordinary format (escapes and
                        // any later directives still apply), rc unaffected
                        // (rubash#1490).
                        push_printf_error(
                            &mut segments,
                            format!(
                                "{prefix}printf: warning: `\0': invalid time format specification"
                            ),
                        );
                        push_printf_text(&mut segments, "%");
                        let inner = render_one_pass(&rescan, args, arg_index, Vec::new(), env_vars);
                        segments.extend(inner.segments);
                        conversion_error |= inner.conversion_error;
                        if inner.stop_output || inner.status != EXECUTION_SUCCESS {
                            return RenderedPrintf {
                                segments,
                                status: inner.status,
                                stop_output: true,
                                conversion_error,
                            };
                        }
                        continue;
                    }
                };

                if spec.time_format.is_some() && spec.specifier != 'T' {
                    // GNU printf.def:609-614: the char after `)` is not
                    // `T` — warning naming THAT char, `%` printed, and the
                    // directive rescanned as ordinary format text (the
                    // old arm printed the raw spec verbatim, which skipped
                    // escape/directive processing inside the parens).
                    push_printf_error(
                        &mut segments,
                        format!(
                            "{prefix}printf: warning: `{}': invalid time format specification",
                            spec.specifier
                        ),
                    );
                    push_printf_text(&mut segments, "%");
                    let inner =
                        render_one_pass(&spec.raw[1..], args, arg_index, Vec::new(), env_vars);
                    segments.extend(inner.segments);
                    conversion_error |= inner.conversion_error;
                    if inner.stop_output || inner.status != EXECUTION_SUCCESS {
                        return RenderedPrintf {
                            segments,
                            status: inner.status,
                            stop_output: true,
                            conversion_error,
                        };
                    }
                    continue;
                }

                if !valid_format_specifier(spec.specifier) {
                    push_printf_error(
                        &mut segments,
                        format!(
                            "{prefix}printf: `{}': invalid format character",
                            spec.specifier
                        ),
                    );
                    return RenderedPrintf {
                        segments,
                        status: EXECUTION_FAILURE,
                        stop_output: true,
                        conversion_error: false,
                    };
                };

                // GNU printf.def: the time conversion is the `(' case
                // (printf.def:586) — only %(...)T is a conversion at all.
                // A bare %T reaches the default arm (printf.def:811) and
                // dies with "`T': invalid format character" + PRETURN
                // (rc 1, no output for the directive), instead of printing
                // the current time (rubash#1116).
                if spec.specifier == 'T' && spec.time_format.is_none() {
                    push_printf_error(
                        &mut segments,
                        format!("{prefix}printf: `T': invalid format character"),
                    );
                    return RenderedPrintf {
                        segments,
                        status: EXECUTION_FAILURE,
                        stop_output: true,
                        conversion_error: false,
                    };
                }
                let dynamic = resolve_dynamic_format_args(&mut spec, args, arg_index);
                // GNU getint/chk_converror: every diagnostic from a `*'
                // width/precision argument is a conversion error (rc 1),
                // but processing continues with the clamped fallback.
                conversion_error |= !dynamic.is_empty();
                for body in dynamic {
                    push_printf_error(&mut segments, format!("{prefix}{body}"));
                }

                // Inline (non-`*') width/precision overflow splits along
                // GNU's two output engines:
                //   * the PF macro hands the directive to the C library,
                //     whose printf fails with EOVERFLOW: builtin_error
                //     prints strerror(errno), the directive's output is
                //     lost, and PRETURN stops the whole builtin (rc 1);
                //   * printstr/printwidestr re-parse the digit run with
                //     decodeint(diagnose=1): report_erange names the
                //     digits, conversion_error is set (rc 1), and the
                //     remaining format keeps processing.
                let wide_form = spec.wide || matches!(spec.specifier, 'S' | 'C');
                let printstr_form = wide_form || matches!(spec.specifier, 'b' | 'q' | 'Q' | 'T');
                if spec.specifier != 'n'
                    && (spec.inline_width_overflow || spec.inline_precision_overflow)
                {
                    if printstr_form {
                        let digits = spec
                            .precision_digits
                            .clone()
                            .or_else(|| spec.width_digits.clone())
                            .unwrap_or_default();
                        push_printf_error(
                            &mut segments,
                            format!("{prefix}printf: {digits}: Numerical result out of range"),
                        );
                        conversion_error = true;
                    } else {
                        push_printf_error(
                            &mut segments,
                            format!("{prefix}printf: Value too large for defined data type"),
                        );
                        return RenderedPrintf {
                            segments,
                            status: EXECUTION_FAILURE,
                            stop_output: true,
                            conversion_error: true,
                        };
                    }
                }

                if spec.specifier == 'n' {
                    // GNU printf.def:654-671: %n binds the character count
                    // written so far; an operand that is not a valid
                    // identifier is sh_invalidid + PRETURN(EXECUTION_FAILURE).
                    let name = next_arg(args, arg_index);
                    if name.is_empty() {
                        // `if (var && *var)': an empty operand binds nothing.
                    } else if valid_identifier(name) {
                        let written: usize = segments
                            .iter()
                            .filter_map(|segment| match segment {
                                PrintfSegment::Text(text) => Some(text.chars().count()),
                                PrintfSegment::Error(_) | PrintfSegment::PassBoundary => None,
                            })
                            .sum();
                        env_vars.insert(name.to_string(), written.to_string());
                    } else {
                        push_printf_error(
                            &mut segments,
                            format!("{prefix}printf: `{name}': not a valid identifier"),
                        );
                        return RenderedPrintf {
                            segments,
                            status: EXECUTION_FAILURE,
                            stop_output: true,
                            conversion_error: true,
                        };
                    }
                } else if spec.specifier == 'T' {
                    let value = if *arg_index < args.len() {
                        next_arg(args, arg_index)
                    } else {
                        "-1"
                    };
                    let (rendered, error) = format_time_value(value, &spec, env_vars);
                    if let Some(error) = error {
                        // GNU printf.def getintmax + chk_converror: an
                        // invalid time argument is a conversion error —
                        // the formatted value (0 for garbage) still prints
                        // but the builtin's status is EXECUTION_FAILURE
                        // (rubash#1116).
                        conversion_error = true;
                        push_printf_error(&mut segments, format!("{prefix}{error}"));
                    }
                    push_printf_text(&mut segments, &rendered);
                } else {
                    // GNU getstr/getintmax distinguish a MISSING argument
                    // (treated as ""/0 without complaint) from a PRESENT
                    // empty-string argument (strtoimax leaves ep==s ->
                    // chk_converror -> sh_invalidnum: `printf: : invalid
                    // number', value 0). printf.tests line 388.
                    let arg_present = args.get(*arg_index).is_some();
                    let value = next_arg(args, arg_index);
                    let (rendered, stop_output, diagnostics) =
                        format_value(value, &spec, arg_present);
                    for (body, fatal) in diagnostics {
                        if fatal {
                            conversion_error = true;
                        }
                        push_printf_error(&mut segments, format!("{prefix}{body}"));
                    }
                    push_printf_text(&mut segments, &rendered);
                    if stop_output {
                        return RenderedPrintf {
                            segments,
                            // %b \c (printf.def printstr: the \c ends the
                            // string AND all further output via PRETURN)
                            // stops without failing: status follows the
                            // conversion-error flag only (rubash#1200).
                            status: if conversion_error {
                                EXECUTION_FAILURE
                            } else {
                                EXECUTION_SUCCESS
                            },
                            stop_output: true,
                            conversion_error,
                        };
                    }
                }
            }
            other => push_printf_text(&mut segments, &other.to_string()),
        }
    }
    RenderedPrintf {
        segments,
        status: if conversion_error {
            EXECUTION_FAILURE
        } else {
            EXECUTION_SUCCESS
        },
        stop_output: false,
        conversion_error,
    }
}

fn next_arg<'a>(args: &'a [&str], arg_index: &mut usize) -> &'a str {
    let value = args.get(*arg_index).copied().unwrap_or("");
    *arg_index += 1;
    value
}

#[cfg(test)]
#[path = "printf_tests.rs"]
mod tests;
