use std::io::{self, Write};

use super::super::{CompletionBuiltin, Compspec, COMPACTS, COMPOPTS};
use crate::builtins::quoting::quote_multiline;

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
    // -D/-E/-I denote the special specs in the registry, not operands.
    if name.starts_with('-') && !matches!(name, "-D" | "-E" | "-I") {
        write!(out, "-- ")?;
    }
    let name = quote_multiline(name).unwrap_or_else(|| print_cmd_name(name));
    writeln!(out, "{name}")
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

/// complete.def print_arg: quoted arguments must survive re-reading the spec.
fn print_arg<E>(arg: Option<&str>, flag: &str, quote: bool, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    if let Some(arg) = arg {
        let rendered = if quote {
            quote_multiline(arg).unwrap_or_else(|| sh_single_quote(arg))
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
