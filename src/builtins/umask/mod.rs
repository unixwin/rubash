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

#[inline]
fn encode_octal_4(mask: u32) -> [u8; 4] {
    [
        b'0' + ((mask >> 9) & 7) as u8,
        b'0' + ((mask >> 6) & 7) as u8,
        b'0' + ((mask >> 3) & 7) as u8,
        b'0' + (mask & 7) as u8,
    ]
}

#[inline]
fn write_octal_mask<W: Write>(mask: u32, reusable: bool, stdout: &mut W) -> io::Result<()> {
    let digits = encode_octal_4(mask);
    if reusable {
        let buf = [
            b'u', b'm', b'a', b's', b'k', b' ', digits[0], digits[1], digits[2], digits[3], b'\n',
        ];
        stdout.write_all(&buf)
    } else {
        let buf = [digits[0], digits[1], digits[2], digits[3], b'\n'];
        stdout.write_all(&buf)
    }
}

/// Fast option recognizer for the common 0-, 1-, and 2-word `umask`
/// invocations without spinning up `BuiltinOpt`. Returns `None` for any
/// `--`, `--help`, invalid option, bare `-` mode, or 3+ word call so
/// `BuiltinOpt` handles diagnostics and edge cases verbatim.
#[inline]
fn fast_parse_umask_args(args: &[String]) -> Option<(bool, bool, Option<&str>)> {
    match args {
        [] => Some((false, false, None)),
        [a] => match a.as_str() {
            "-S" => Some((true, false, None)),
            "-p" => Some((false, true, None)),
            "-pS" | "-Sp" => Some((true, true, None)),
            s if !s.starts_with('-') => Some((false, false, Some(s))),
            _ => None,
        },
        [a, b] => match (a.as_str(), b.as_str()) {
            ("-p", "-S") | ("-S", "-p") => Some((true, true, None)),
            ("-S", m) if !m.starts_with('-') => Some((true, false, Some(m))),
            ("-p", m) if !m.starts_with('-') => Some((false, true, Some(m))),
            ("-pS" | "-Sp", m) if !m.starts_with('-') => Some((true, true, Some(m))),
            _ => None,
        },
        _ => None,
    }
}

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
    let (symbolic, reusable, mode) = if let Some(fast) = fast_parse_umask_args(args) {
        fast
    } else {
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
        (symbolic, reusable, mode)
    };

    if let Some(mode) = mode {
        let mask = if mode.as_bytes().first().is_some_and(u8::is_ascii_digit) {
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
        let digits = encode_octal_4(mask);
        let formatted = std::str::from_utf8(&digits).expect("ASCII octal digits");
        if let Some(slot) = env_vars.get_mut("__RUBASH_UMASK") {
            slot.clear();
            slot.push_str(formatted);
        } else {
            env_vars.insert("__RUBASH_UMASK".to_string(), formatted.to_string());
        }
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
            write_symbolic_mask(mask, false, stdout)?;
        }
        return Ok(EXECUTION_SUCCESS);
    }

    let mask = current_mask(env_vars);
    if symbolic {
        // GNU umask -p -S prints a reusable command including the -S flag
        // (umask -p -S -> "umask -S u=...,g=...,o=...").
        write_symbolic_mask(mask, reusable, stdout)?;
    } else {
        write_octal_mask(mask, reusable, stdout)?;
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
        .and_then(|value| parse_mask(value))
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

#[inline]
fn parse_mask(mode: &str) -> Option<u32> {
    let bytes = mode.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !(b'0'..=b'7').contains(&b) {
            return None;
        }
        acc = acc.checked_mul(8)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

mod symbolic;
use symbolic::{parse_symbolic_mask, write_symbolic_mask, SymbolicModeError};

#[cfg(test)]
mod tests;
