//! `umask` builtin.
//!
//! GNU Bash source ownership:
//! - builtins/umask.def (`umask_builtin`)

use crate::executor::builtin_diag::Diag;
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::BuiltinRow;
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

/// Stage-2 ④ Phase 2: the option scan is the (table row + `BuiltinOpt` +
/// `Diag`) triple (`internal_getopt (list, "Sp")`,
/// builtins/umask.def:82-83); every diagnostic speaks through `diag`.
pub(crate) fn execute_with_io<'a, W>(
    row: &'a BuiltinRow,
    args: &'a [String],
    env_vars: &mut VarTable,
    diag: &mut Diag<'a>,
    stdout: &mut W,
) -> io::Result<i32>
where
    W: Write,
{
    // TODO(builtins/umask.def): GNU Bash reads and mutates the process umask.
    // This internal shell value preserves shell semantics without changing the
    // host process mask.
    let (symbolic, reusable, help, mode) = {
        let mut opt = BuiltinOpt::new(row, args, diag, false);
        let mut symbolic = false;
        let mut reusable = false;
        let mut help = false;
        loop {
            match opt.next() {
                OptEvent::Opt(b'S') => symbolic = true,
                OptEvent::Opt(b'p') => reusable = true,
                OptEvent::Help => {
                    help = true;
                    break;
                }
                OptEvent::End => break,
                // The row's spec is `"Sp"`: no other option character
                // (and no argument-taking option) can ever arrive.
                OptEvent::Opt(_) | OptEvent::OptArg(_, _) => {
                    unreachable!("umask spec is \"Sp\"")
                }
            }
        }
        // GNU builtins/umask.def umask_builtin takes the first word after
        // getopt as the mode, whatever it looks like: a bare `-` is a
        // symbolic mode, and words after `--` are modes too (a `-S` there
        // reaches the symbolic parser, not the flag set). Extra operands
        // after the first are ignored — the FIRST mode wins
        // (rubash#1292, #1381).
        let mode = opt.operands().first().map(String::as_str);
        (symbolic, reusable, help, mode)
    };
    if help {
        crate::builtins::help::print_builtin_help(row.name, stdout)?;
        return Ok(EX_USAGE);
    }
    if diag.status() != 0 {
        diag.usage();
        return Ok(diag.status());
    }

    if let Some(mode) = mode {
        let mask = if mode.starts_with(|ch: char| ch.is_ascii_digit()) {
            match parse_mask(mode) {
                // GNU builtins/umask.def umask_builtin hands the parsed
                // value to umask(2), which keeps only the low 9 bits
                // (mode & 0777); the value read back for display is the
                // masked one (`umask 7777` -> 0777, rubash#1486). The
                // in-process __RUBASH_UMASK store must mask identically.
                // Values above 07777 are the builtin's own range error
                // (GNU probe: 10000/12345 rejected, state unchanged).
                Some(mask) if mask <= 0o7777 => mask & 0o777,
                _ => {
                    diag.free(format_args!("{mode}: octal number out of range"));
                    return Ok(EXECUTION_FAILURE);
                }
            }
        } else {
            match parse_symbolic_mask(mode, current_mask(env_vars)) {
                Ok(mask) => mask,
                Err(SymbolicModeError::Operator(ch)) => {
                    diag.free(format_args!("`{ch}': invalid symbolic mode operator"));
                    return Ok(EXECUTION_FAILURE);
                }
                Err(SymbolicModeError::Character(ch)) => {
                    diag.free(format_args!("`{ch}': invalid symbolic mode character"));
                    return Ok(EXECUTION_FAILURE);
                }
            }
        };
        env_vars.insert("__RUBASH_UMASK".to_string(), format!("{mask:04o}"));
        // GNU builtins/umask.def umask_builtin applies the mask to the
        // process (so children inherit it for file creation), not just to
        // the display value (rubash#1014 set-side: `umask 022; touch f`
        // must make 644). Unix-only: Windows has no process umask.
        #[cfg(unix)]
        {
            unsafe {
                libc::umask(mask as libc::mode_t);
            }
        }
        if symbolic {
            // Bash's symbolic form is already human-readable; `-p` only
            // changes the octal form into a reusable command and is ignored
            // when `-S` is also present.
            writeln!(stdout, "{}", symbolic_mask(mask))?;
        }
        return Ok(EXECUTION_SUCCESS);
    }

    let mask = current_mask(env_vars);
    if symbolic {
        // GNU umask -p -S prints a reusable command including the -S flag
        // (umask -p -S -> "umask -S u=...,g=...,o=...").
        if reusable {
            writeln!(stdout, "umask -S {}", symbolic_mask(mask))?;
        } else {
            writeln!(stdout, "{}", symbolic_mask(mask))?;
        }
    } else if reusable {
        writeln!(stdout, "umask {mask:04o}")?;
    } else {
        writeln!(stdout, "{mask:04o}")?;
    }

    Ok(EXECUTION_SUCCESS)
}

/// Snapshot the PROCESS umask — the save half of the fork boundary's
/// umask handling (rubash#1907). The builtin applies the mask to the
/// process (see the set path above), and this engine's subshells are
/// flat (no fork), so a mask set inside `( )` would stay applied to
/// the process after the region ends unless the boundary restores it.
/// GNU gets this for free from fork (execute_cmd.c:1576
/// execute_in_subshell): the child's mask dies with the child. The
/// flat boundary therefore records the process mask in the saved
/// state at `clone_for_child_save` and re-applies it at restore.
/// Returns None where there is no process umask (Windows), which
/// makes the restore a no-op there.
pub(crate) fn snapshot_process_umask() -> Option<u32> {
    #[cfg(unix)]
    {
        // umask(0) reveals the current mask; restore it immediately
        // (the same read-restore dance as current_mask).
        unsafe {
            let mask = libc::umask(0);
            libc::umask(mask);
            Some(mask as u32)
        }
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The restore half: put the process umask back to the value
/// `snapshot_process_umask` recorded before the region ran.
pub(crate) fn apply_process_umask(mask: u32) {
    #[cfg(unix)]
    {
        unsafe {
            libc::umask(mask as libc::mode_t);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = mask;
    }
}

fn current_mask<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> u32 {
    if let Some(mask) = env_vars
        .get("__RUBASH_UMASK")
        .and_then(|value| u32::from_str_radix(value, 8).ok())
    {
        return mask;
    }
    // No explicit `umask <mode>` seen yet: inherit the real process mask
    // (GNU builtins/umask.def reads the process umask; rubash#1014).
    // umask(0) reveals the current mask; restore it immediately.
    // SAFETY: same read-restore dance as GNU/C libraries; the value is
    // only used for display here, never to gate file creation.
    // Unix-only (libc is a unix-only dependency): Windows has no process
    // umask and keeps the previous default.
    #[cfg(unix)]
    {
        unsafe {
            let mask = libc::umask(0);
            libc::umask(mask);
            mask as u32
        }
    }
    #[cfg(not(unix))]
    {
        0o022
    }
}

fn parse_mask(mode: &str) -> Option<u32> {
    if mode.chars().all(|ch| matches!(ch, '0'..='7')) {
        return u32::from_str_radix(mode, 8).ok();
    }

    None
}

mod symbolic;
use symbolic::{parse_symbolic_mask, symbolic_mask, SymbolicModeError};

#[cfg(test)]
mod tests;
