use std::io::{self, Write};

use super::apply::apply_readonly_arg;
use super::print::print_readonly;
use super::{diag_prolog, sync_bash_compat_flags, EXECUTION_FAILURE, EXECUTION_SUCCESS, EX_USAGE};
use crate::executor::builtin_diag::Diag;
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::builtin_table_row;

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
    traced: Option<&mut Vec<(String, bool, String)>>,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
{
    // Same Diag-over-caller's-stderr shape as export_with_io above.
    let Some(row) = builtin_table_row("readonly") else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "readonly row missing from BUILTIN_TABLE",
        ));
    };
    let mut diag = Diag::new(row, stderr);
    let args: Vec<String> = args.into_iter().map(str::to_string).collect();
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
    let mut traced = traced;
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
