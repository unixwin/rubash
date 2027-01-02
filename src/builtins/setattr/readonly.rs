use std::io::{self, Write};

use super::apply::apply_readonly_arg;
use super::marks::{mark_exported, mark_readonly};
use super::print::print_readonly;
use super::value::{split_assignment, valid_identifier};
use super::{
    diag_prolog, sync_bash_compat_flags, COMPOUND_ASSIGNMENT_MARKER, EXECUTION_FAILURE,
    EXECUTION_SUCCESS, EX_USAGE,
};
use crate::executor::builtin_diag::Diag;
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::builtin_table_row;
use crate::executor::local_helpers::sync_shell_assignment_session_env;
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::types::ASSOC_128_VARS;

const FAST_INLINE_ARGS: usize = 8;

/// Fast path for plain `readonly` / `readonly -n` operands (scalar variables,
/// no `-a`/`-A`/`-p`, no nameref/array/assoc/integer/readonly error, no
/// `PATH`/`BASH_COMPAT`/locale side effects). Returns `false` to delegate to
/// `apply_readonly_arg` without mutating state.
fn try_fast_readonly_operand(
    arg: &str,
    undo: bool,
    env_vars: &mut crate::shell::var_table::VarTable,
    traced: Option<&mut Vec<(String, bool, String)>>,
) -> bool {
    let (name, append, value) = split_assignment(arg);
    if !valid_identifier(name) {
        return false;
    }
    let attrs = env_vars.attr_of(name);
    if attrs.nameref
        || attrs.array
        || attrs.assoc
        || attrs.integer
        || env_vars.is_marked(ASSOC_128_VARS, name)
    {
        return false;
    }

    let Some(rhs) = value else {
        if let Some(cur) = env_vars.get(name) {
            sync_shell_assignment_session_env(env_vars, name, cur);
            if !undo && !attrs.readonly {
                mark_readonly(env_vars, name);
            }
        } else {
            if crate::builtins::set::shell_option_enabled(env_vars, "allexport") {
                mark_exported(env_vars, name);
            }
            if !undo && !attrs.readonly {
                mark_readonly(env_vars, name);
            }
        }
        return true;
    };

    if attrs.readonly
        || rhs.starts_with(COMPOUND_ASSIGNMENT_MARKER)
        || name == "PATH"
        || name == "BASH_COMPAT"
        || name == "LANG"
        || name.starts_with("LC_")
        || env_vars
            .get(name)
            .is_some_and(|cur| cur.starts_with(STORAGE_WORD_PREFIX))
    {
        return false;
    }

    if let Some(slot) = env_vars.get_mut(name) {
        if !append {
            slot.clear();
        }
        slot.push_str(rhs);
    } else {
        env_vars.insert(name.to_string(), rhs.to_string());
    }
    if let Some(traced) = traced {
        traced.push((name.to_string(), append, rhs.to_string()));
    }
    if let Some(cur) = env_vars.get(name) {
        sync_shell_assignment_session_env(env_vars, name, cur);
    }
    if crate::builtins::set::shell_option_enabled(env_vars, "allexport") {
        mark_exported(env_vars, name);
    }
    if !undo {
        mark_readonly(env_vars, name);
    }
    true
}

/// Execute `readonly` with arguments after the command name.
pub fn readonly(
    args: &[String],
    env_vars: &mut crate::shell::var_table::VarTable,
) -> io::Result<i32> {
    let mut stdout = crate::executor::GlobalStdout;
    let mut stderr = io::stderr().lock();
    let mut oob_word = None;
    let status = readonly_with_io(
        args.iter().map(String::as_str),
        env_vars,
        &mut stdout,
        &mut stderr,
        None,
        &mut oob_word,
        None,
        &crate::shell::var_table::TempenvListingUnderlay::new(),
    )?;
    // Same direct-path diagnostic as export above (no Executor to abort).
    if let Some(word) = oob_word {
        let prolog = diag_prolog(env_vars);
        writeln!(stderr, "{}{word}: bad array subscript", prolog.render())?;
        return Ok(EXECUTION_FAILURE);
    }
    Ok(status)
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(crate) fn readonly_with_io<'a, I, W>(
    args: I,
    env_vars: &mut crate::shell::var_table::VarTable,
    stdout: &mut W,
    stderr: &mut dyn crate::executor::builtin_diag::DiagSink,
    context_name: Option<&str>,
    oob_word: &mut Option<String>,
    mut traced: Option<&mut Vec<(String, bool, String)>>,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
{
    // Fast path for the common small-argument invocation (`readonly X`,
    // `readonly -n X=val`, `readonly -- X=val`): collect up to
    // FAST_INLINE_ARGS slices on the stack and bypass Vec<String>/BuiltinOpt/
    // Diag setup unless an unsupported option, listing mode, or complex
    // operand requires the full path.
    let mut iter = args.into_iter();
    let mut raw_buf = [""; FAST_INLINE_ARGS];
    let mut raw_len = 0usize;
    let mut fast_options = true;
    let mut fast_undo = false;
    let mut parsing_opts = true;
    let mut operand_start = 0usize;
    let mut overflow_args: Option<Vec<String>> = None;

    while let Some(arg) = iter.next() {
        if raw_len == FAST_INLINE_ARGS {
            let mut vec = Vec::with_capacity(FAST_INLINE_ARGS + 4);
            vec.extend(raw_buf.iter().map(|s| (*s).to_string()));
            vec.push(arg.to_string());
            vec.extend(iter.map(str::to_string));
            overflow_args = Some(vec);
            fast_options = false;
            break;
        }
        raw_buf[raw_len] = arg;
        if parsing_opts {
            if arg == "--" {
                parsing_opts = false;
                operand_start = raw_len + 1;
            } else if arg == "-n" {
                fast_undo = true;
                operand_start = raw_len + 1;
            } else if arg == "-f" {
                operand_start = raw_len + 1;
            } else if arg.starts_with('-') && arg.len() > 1 {
                fast_options = false;
                parsing_opts = false;
            } else {
                parsing_opts = false;
            }
        }
        raw_len += 1;
    }

    if fast_options && operand_start < raw_len {
        let operands = &raw_buf[operand_start..raw_len];
        let mut fallback_at = None;
        for (idx, &arg) in operands.iter().enumerate() {
            if !try_fast_readonly_operand(arg, fast_undo, env_vars, traced.as_deref_mut()) {
                fallback_at = Some(idx);
                break;
            }
        }
        let Some(start_idx) = fallback_at else {
            return Ok(EXECUTION_SUCCESS);
        };
        let Some(row) = builtin_table_row("readonly") else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "readonly row missing from BUILTIN_TABLE",
            ));
        };
        let mut diag = Diag::new(row, stderr);
        let remaining = &operands[start_idx..];
        let mut status = EXECUTION_SUCCESS;
        for &arg in remaining {
            if apply_readonly_arg(
                arg,
                false,
                false,
                fast_undo,
                env_vars,
                &mut diag,
                context_name,
                oob_word,
                traced.as_deref_mut(),
            )? != EXECUTION_SUCCESS
            {
                status = EXECUTION_FAILURE;
            }
            if oob_word.is_some() {
                return Ok(EXECUTION_FAILURE);
            }
        }
        sync_bash_compat_flags(env_vars, remaining, &mut diag)?;
        diag.flush_with(|| diag_prolog(env_vars));
        return Ok(status);
    }

    // Same Diag-over-caller's-stderr shape as export_with_io above.
    let Some(row) = builtin_table_row("readonly") else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "readonly row missing from BUILTIN_TABLE",
        ));
    };
    let mut diag = Diag::new(row, stderr);
    let args: Vec<String> = overflow_args.unwrap_or_else(|| {
        raw_buf[..raw_len]
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    });
    let mut print = false;
    let mut array = false;
    let mut assoc = false;
    // GNU setattr.def:112 ATTROPTS "aAfnp" + :174-176: `-n' says to
    // remove the attribute from the remaining names — and for
    // readonly the removal itself is silently disallowed, so the
    // attribute is dropped from the request: an assignment still
    // binds (plainly), a name-only operand marks nothing, and an
    // already-readonly variable keeps its mark. The old code treated
    // `-n` as a no-op and marked readonly anyway (`readonly -n
    // rv=6` wrongly left `rv` readonly, oracle-verified).
    let mut undo = false;
    let operands: Vec<&str> = {
        let mut opt = BuiltinOpt::new(row, &args, &mut diag, false);
        loop {
            match opt.next() {
                OptEvent::Help => {
                    crate::builtins::help::print_builtin_help(row.name, stdout)?;
                    return Ok(EX_USAGE);
                }
                OptEvent::End => break,
                OptEvent::Opt(c) => match c {
                    b'p' => print = true,
                    b'a' => array = true,
                    b'A' => assoc = true,
                    // The -f face is diverted by the executor
                    // (whole-word lookup) before this builtin runs.
                    b'f' => {}
                    b'n' => undo = true,
                    _ => {}
                },
                OptEvent::OptArg(_, _) => {}
            }
        }
        let operands: Vec<&str> = opt.operands().iter().map(String::as_str).collect();
        if diag.status() != 0 {
            diag.usage();
            diag.flush_with(|| diag_prolog(env_vars));
            return Ok(diag.status());
        }
        operands
    };

    // GNU setattr.def set_or_show_attributes: with operand names the -p
    // flag is ignored — the operand branch (setattr.def:174-291) only calls
    // set_var_attribute, which never prints. Only the nameless invocation
    // (the else arm at :291-345) lists; without names, -a/-A restrict the
    // printed set to readonly indexed/associative arrays.
    if operands.is_empty() {
        let _ = print;
        print_readonly(
            env_vars,
            array,
            assoc,
            env_vars.get("__RUBASH_POSIX_MODE").map(String::as_str) == Some("1"),
            underlay,
            stdout,
        )?;
        return Ok(EXECUTION_SUCCESS);
    }

    let mut status = EXECUTION_SUCCESS;
    for arg in &operands {
        if apply_readonly_arg(
            arg,
            array,
            assoc,
            undo,
            env_vars,
            &mut diag,
            context_name,
            oob_word,
            traced.as_deref_mut(),
        )? != EXECUTION_SUCCESS
        {
            status = EXECUTION_FAILURE;
        }
        // Same nested-declare DISCARD stop as the export loop above.
        if oob_word.is_some() {
            return Ok(EXECUTION_FAILURE);
        }
    }
    sync_bash_compat_flags(env_vars, &operands, &mut diag)?;
    diag.flush_with(|| diag_prolog(env_vars));
    Ok(status)
}
