use std::io::{self, Write};

use super::{CompletionBuiltin, Compspec, COMPACTS, COMPOPTS, EXECUTION_FAILURE, EX_USAGE};

pub(super) fn execute_compopt<E>(
    args: &[String],
    diagnostic_prefix: &str,
    stderr: &mut E,
) -> io::Result<i32>
where
    E: Write,
{
    if let Err(status) = parse_compopt_options(args, diagnostic_prefix, stderr)? {
        return Ok(status);
    }
    // Only the bare form reaches this builtin-level entry (no loptend words,
    // no -D/-E/-I): complete.def:862-869 reports the completion-state error.
    // The NAME forms need the completion registry and run in the executor
    // arm (job_builtins execute_completion_builtin).
    writeln!(
        stderr,
        "{diagnostic_prefix}compopt: not currently executing completion function"
    )?;
    Ok(EXECUTION_FAILURE)
}

/// Parse complete/compgen arguments the way complete.def build_actions does
/// (internal_getopt over "abcdefgjko:prsuvA:G:W:P:S:X:F:C:V:DEI" with the
/// builtin-specific validity rules). Ok(parsed) on success; Err(status) with
/// diagnostics already written to stderr on the EX_USAGE paths.
pub(crate) fn parse_completion_options<E>(
    builtin: CompletionBuiltin,
    args: &[String],
    diagnostic_prefix: &str,
    stderr: &mut E,
) -> io::Result<Result<ParsedCompletionOptions, i32>>
where
    E: Write,
{
    let name = builtin.name();
    let flag_options = builtin.flag_options();
    let arg_options = builtin.arg_options();
    let mut index = 0;
    let mut parsed = ParsedCompletionOptions::default();
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }

        let mut chars = arg[1..].chars().peekable();
        while let Some(option) = chars.next() {
            if flag_options.contains(option) {
                parsed.opt_given = true;
                match option {
                    'p' => parsed.pflag = true,
                    'r' => parsed.rflag = true,
                    'D' => parsed.dflag = true,
                    'E' => parsed.eflag = true,
                    'I' => parsed.iflag = true,
                    // Short action letter: OR the action bit in (build_actions
                    // cases a/b/c/d/e/f/g/j/k/s/u/v).
                    _ => {
                        if let Some(bit) =
                            COMPACTS.iter().find(|c| c.2 == Some(option)).map(|c| c.1)
                        {
                            parsed.actions |= bit;
                        }
                    }
                }
                continue;
            }
            if arg_options.contains(option) {
                parsed.opt_given = true;
                let inline_arg = chars.peek().is_some();
                let value = if inline_arg {
                    chars.collect::<String>()
                } else {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}{name}: -{option}: option requires an argument"
                        )?;
                        write_usage(builtin, stderr)?;
                        return Ok(Err(EX_USAGE));
                    };
                    value.clone()
                };
                match option {
                    'o' => match find_compopt(&value) {
                        Some(bit) => parsed.options |= bit,
                        // complete.def:276-278: sh_invalidoptname, no usage.
                        None => {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: {value}: invalid option name"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                    },
                    'A' => match find_compact(&value) {
                        Some(bit) => parsed.actions |= bit,
                        // complete.def:285: builtin_error, no usage line.
                        None => {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: {value}: invalid action name"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                    },
                    'G' => parsed.globpat = Some(value),
                    'W' => parsed.words = Some(value),
                    'P' => parsed.prefix = Some(value),
                    'S' => parsed.suffix = Some(value),
                    'X' => parsed.filterpat = Some(value),
                    'C' => parsed.command = Some(value),
                    // complete.def:329-337: -F argument must be a FUNCTION
                    // name. GNU accepts dashed/dotted names (bash function
                    // definitions are not restricted to valid_identifier;
                    // e.g. `complete -F _dirs-complete dirs` from oh-my-bash),
                    // so this uses the relaxed function-name rule, not the
                    // variable-identifier rule.
                    'F' => {
                        if !valid_function_name(&value) {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: `{value}': not a valid identifier"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                        parsed.funcname = Some(value);
                    }
                    // complete.def:347-365: -V only when a varname out-param
                    // exists (compgen); the argument must be an identifier.
                    'V' => {
                        if !valid_identifier(&value) {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: `{value}': not a valid identifier"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                        parsed.varname = Some(value);
                    }
                    _ => {}
                }
                break;
            }

            writeln!(
                stderr,
                "{diagnostic_prefix}{name}: -{option}: invalid option"
            )?;
            write_usage(builtin, stderr)?;
            return Ok(Err(EX_USAGE));
        }
        index += 1;
    }

    parsed.operands = args[index..].to_vec();
    Ok(Ok(parsed))
}

fn find_compact(name: &str) -> Option<u64> {
    COMPACTS.iter().find(|c| c.0 == name).map(|c| c.1)
}

fn find_compopt(name: &str) -> Option<u64> {
    COMPOPTS.iter().find(|c| c.0 == name).map(|c| c.1)
}

/// bash valid_identifier: [A-Za-z_][A-Za-z0-9_]*.
pub(super) fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// bash function-name rule for `complete -F`/`compgen -F`: any non-empty name
/// made of [A-Za-z0-9_.-]. Bash function definitions are words, not
/// identifiers (parse.y accepts `_dirs-complete { ...; }` verbatim, and the
/// oh-my-bash completion assets rely on dashed helper names), so the -F
/// argument admits the superset that valid_identifier rejects.
fn valid_function_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Result of parsing complete/compgen words (complete.def build_actions).
#[derive(Default)]
pub(crate) struct ParsedCompletionOptions {
    pub(crate) actions: u64,
    pub(crate) options: u64,
    pub(crate) globpat: Option<String>,
    pub(crate) words: Option<String>,
    pub(crate) prefix: Option<String>,
    pub(crate) suffix: Option<String>,
    pub(crate) filterpat: Option<String>,
    pub(crate) command: Option<String>,
    pub(crate) funcname: Option<String>,
    pub(crate) varname: Option<String>,
    pub(crate) pflag: bool,
    pub(crate) rflag: bool,
    pub(crate) dflag: bool,
    pub(crate) eflag: bool,
    pub(crate) iflag: bool,
    pub(crate) opt_given: bool,
    pub(crate) operands: Vec<String>,
}

impl ParsedCompletionOptions {
    pub(crate) fn word(&self) -> &str {
        self.operands
            .first()
            .map(String::as_str)
            .unwrap_or_default()
    }
}

/// compopt_builtin's parsed state (complete.def:817-861): the -o/+o option
/// bits, the -D/-E/-I pseudo-target flags, and loptend (the trailing words).
#[derive(Default)]
pub(crate) struct ParsedCompopt {
    /// compopts[] bits requested with `-o name` (list_opttype '-').
    pub(crate) on_options: u64,
    /// compopts[] bits requested with `+o name` (list_opttype '+').
    pub(crate) off_options: u64,
    pub(crate) dflag: bool,
    pub(crate) eflag: bool,
    pub(crate) iflag: bool,
    /// loptend: operand words after the options.
    pub(crate) operands: Vec<String>,
}

/// compopt option parser: internal_getopt("+o:DEI") over complete.def:826-857.
/// Ok(parsed) on success; Err(status) with diagnostics already written on the
/// EX_USAGE paths (invalid option letter / unknown -o name / missing value).
pub(crate) fn parse_compopt_options<E>(
    args: &[String],
    diagnostic_prefix: &str,
    stderr: &mut E,
) -> io::Result<Result<ParsedCompopt, i32>>
where
    E: Write,
{
    let mut parsed = ParsedCompopt::default();
    let mut index = 0usize;
    while let Some(arg) = args.get(index) {
        // `--` ends option processing (and is skipped); a bare `-` or any
        // word without a leading -/+ is the first loptend operand — bash's
        // internal_getopt does not permute, so parsing stops there.
        if arg == "--" {
            index += 1;
            break;
        } else if arg == "-" || !(arg.starts_with('-') || arg.starts_with('+')) {
            break;
        } else {
            let sign = &arg[..1];
            let on = sign == "-";
            let mut chars = arg[1..].chars().peekable();
            while let Some(option) = chars.next() {
                match option {
                    'D' => parsed.dflag = true,
                    'E' => parsed.eflag = true,
                    'I' => parsed.iflag = true,
                    'o' => {
                        let option_name = if chars.peek().is_some() {
                            chars.by_ref().collect::<String>()
                        } else {
                            index += 1;
                            let Some(option_name) = args.get(index) else {
                                writeln!(
                                    stderr,
                                    "{diagnostic_prefix}compopt: {sign}o: option requires an argument"
                                )?;
                                write_usage(CompletionBuiltin::Compopt, stderr)?;
                                return Ok(Err(EX_USAGE));
                            };
                            option_name.clone()
                        };
                        // find_compopt (complete.def:833-839): the name must
                        // be one of compopts[].
                        let Some(&(_, bit)) =
                            COMPOPTS.iter().find(|(name, _)| *name == option_name)
                        else {
                            // sh_invalidoptname: "compopt: name: invalid option name"
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}compopt: {option_name}: invalid option name"
                            )?;
                            return Ok(Err(EX_USAGE));
                        };
                        if on {
                            parsed.on_options |= bit;
                        } else {
                            parsed.off_options |= bit;
                        }
                    }
                    other => {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}compopt: {sign}{other}: invalid option"
                        )?;
                        write_usage(CompletionBuiltin::Compopt, stderr)?;
                        return Ok(Err(EX_USAGE));
                    }
                }
            }
        }
        index += 1;
    }
    parsed.operands = args[index..].to_vec();
    Ok(Ok(parsed))
}

impl CompletionBuiltin {
    fn name(self) -> &'static str {
        match self {
            CompletionBuiltin::Complete => "complete",
            CompletionBuiltin::Compgen => "compgen",
            CompletionBuiltin::Compopt => "compopt",
        }
    }

    /// build_actions internal_getopt option letters. -p/-r/-D/-E/-I exist
    /// for complete only (complete.def:205 "abcdefgjko:prsuvA:G:W:P:S:X:F:C:
    /// V:DEI" with p/r/D/E/I rejected when no optflags out-param exists, i.e.
    /// for compgen); -V takes an argument and is only valid for compgen.
    pub(super) fn flag_options(self) -> &'static str {
        match self {
            CompletionBuiltin::Complete => "abcdefgjksuvprDEI",
            CompletionBuiltin::Compgen => "abcdefgjksuv",
            CompletionBuiltin::Compopt => "",
        }
    }

    pub(super) fn arg_options(self) -> &'static str {
        match self {
            CompletionBuiltin::Complete => "oAGWFCXPS",
            CompletionBuiltin::Compgen => "oAGWFCXPSV",
            CompletionBuiltin::Compopt => "",
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical spec printing (complete.def print_one_completion:537-599).
// ---------------------------------------------------------------------------

/// print_compoptions: -o names in compopts[] order. print_compactions: short
/// flags first, then -A names, in compacts[] order. Then the quoted args
/// -G -W -P -S -X, -C, -F (quoted only when it contains shell metas), then
/// the command name.
pub(crate) fn print_compspec_line<E>(name: &str, cs: &Compspec, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    write!(out, "complete ")?;
    for &(optname, bit) in COMPOPTS {
        if cs.options & bit != 0 {
            write!(out, "-o {optname} ")?;
        }
    }
    for &(_, bit, short) in COMPACTS {
        if let Some(c) = short {
            if cs.actions & bit != 0 {
                write!(out, "-{c} ")?;
            }
        }
    }
    for &(actname, bit, short) in COMPACTS {
        if short.is_none() && cs.actions & bit != 0 {
            write!(out, "-A {actname} ")?;
        }
    }
    print_arg(cs.globpat.as_deref(), "-G", true, out)?;
    print_arg(cs.words.as_deref(), "-W", true, out)?;
    print_arg(cs.prefix.as_deref(), "-P", true, out)?;
    print_arg(cs.suffix.as_deref(), "-S", true, out)?;
    print_arg(cs.filterpat.as_deref(), "-X", true, out)?;
    print_arg(cs.command.as_deref(), "-C", true, out)?;
    if let Some(funcname) = cs.funcname.as_deref() {
        print_arg(Some(funcname), "-F", sh_contains_shell_metas(funcname), out)?;
    }
    write!(out, "{}", print_cmd_name(name))?;
    writeln!(out)
}

/// print_compopts (complete.def:602-610) with print_compoptions full=1
/// (:554-565): "compopt " then every compopts[] entry as `-o name ` when its
/// bit is set or `+o name ` when clear, then the command name.
pub(crate) fn print_compopts_line<E>(name: &str, cs: &Compspec, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    write!(out, "compopt ")?;
    for &(optname, bit) in COMPOPTS {
        if cs.options & bit != 0 {
            write!(out, "-o {optname} ")?;
        } else {
            write!(out, "+o {optname} ")?;
        }
    }
    write!(out, "{}", print_cmd_name(name))?;
    writeln!(out)
}

/// complete.def print_arg: print "FLAG ARG " with sh_single_quote when quote.
fn print_arg<E>(arg: Option<&str>, flag: &str, quote: bool, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    if let Some(arg) = arg {
        let rendered = if quote {
            sh_single_quote(arg)
        } else {
            arg.to_string()
        };
        write!(out, "{flag} {rendered} ")?;
    }
    Ok(())
}

/// complete.def print_cmd_name: -D/-E/-I pseudo names pass through, the empty
/// name prints as '', other names single-quote when they contain metas.
fn print_cmd_name(cmd: &str) -> String {
    match cmd {
        "-D" | "-E" | "-I" => cmd.to_string(),
        "" => "''".to_string(),
        _ => {
            if sh_contains_shell_metas(cmd) {
                sh_single_quote(cmd)
            } else {
                cmd.to_string()
            }
        }
    }
}

/// lib/sh/shquote.c sh_single_quote: wrap in single quotes, rendering each
/// embedded quote as '\''.
fn sh_single_quote(s: &str) -> String {
    let mut result = String::with_capacity(s.len() + 2);
    result.push('\'');
    for c in s.chars() {
        if c == '\'' {
            result.push_str("'\\''");
        } else {
            result.push(c);
        }
    }
    result.push('\'');
    result
}

/// lib/sh/shquote.c sh_contains_shell_metas.
fn sh_contains_shell_metas(s: &str) -> bool {
    const METAS: &str = " \t\n'\"\\|&;()<>!{}*[]?]^$`";
    for (index, c) in s.char_indices() {
        if METAS.contains(c) {
            return true;
        }
        if c == '~' {
            if index == 0 {
                return true;
            }
            let prev = s[..index].chars().last();
            if prev == Some('=') || prev == Some(':') {
                return true;
            }
        }
        if c == '#' && index == 0 {
            return true;
        }
    }
    false
}

pub(crate) fn write_usage<E>(builtin: CompletionBuiltin, stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    let usage = match builtin {
        CompletionBuiltin::Complete => {
            "complete: usage: complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]"
        }
        CompletionBuiltin::Compgen => {
            "compgen: usage: compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]"
        }
        CompletionBuiltin::Compopt => {
            "compopt: usage: compopt [-o|+o option] [-DEI] [name ...]"
        }
    };
    writeln!(stderr, "{usage}")
}
