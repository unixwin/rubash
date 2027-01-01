//! pushd module.
//!
//! GNU Bash source ownership:
// - builtins/pushd.def

mod parse;
mod stack;

mod chdir_and_index;
pub(crate) use stack::{
    load_stack, load_stack_carrier, save_stack, set_stack_value, stack_value, stack_words,
};

use crate::executor::builtin_diag::Diag;
use crate::executor::builtin_table::BuiltinRow;
use chdir_and_index::{
    bindpwd_write, dirs_display_index, physical_cwd_for, popd_chdir, probe_stack_dir, pushd_error,
    DirsIndex, PopdChdir,
};
use parse::{parse_popd_operand, parse_pushd_operand, ParseOutcome, PopdOperand, PushdOperand};
use stack::{
    dir_operand_error_text, logical_dir_exists, normalize_stack_dir, validated_stack_top, SEP,
};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::path::PathBuf;

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
/// GNU general.c:953 polite_directory_format: when $HOME is longer than one
/// byte and `name` is exactly $HOME or starts with `$HOME/`, the prefix is
/// replaced with `~`. `dirs`/`pushd`/`popd` displays
/// (builtins/pushd.def:493 DIRSTACK_FORMAT, :514 DIRSTACK_ENTRY) apply it
/// unless -l (LONGFORM) is set; the DIRSTACK array itself stays raw
/// (pushd.def:669 get_directory_stack(0) via variables.c get_dirstack).
fn write_polite_dir<W: Write>(stdout: &mut W, name: &str, home: Option<&str>) -> io::Result<()> {
    if let Some(home) = home {
        if home.len() > 1 && name.starts_with(home) {
            let rest = &name[home.len()..];
            if rest.is_empty() || rest.starts_with('/') {
                stdout.write_all(b"~")?;
                return stdout.write_all(rest.as_bytes());
            }
        }
    }
    stdout.write_all(name.as_bytes())
}

/// Write the stack the way the default `dirs` display does: every entry
/// through [`write_polite_dir`] (GNU pushd.def calls
/// `dirs_builtin(NULL)` after pushd/popd, so those trailing listings are
/// polite too).
fn write_display_stack<W: Write, S: BuildHasher>(
    stdout: &mut W,
    stack: &[String],
    env_vars: &std::collections::HashMap<String, String, S>,
) -> io::Result<()> {
    let home = env_vars.get("HOME").map(String::as_str);
    for (i, entry) in stack.iter().enumerate() {
        if i > 0 {
            stdout.write_all(b" ")?;
        }
        write_polite_dir(stdout, entry, home)?;
    }
    stdout.write_all(b"\n")
}

fn write_display_carrier<W: Write, S: BuildHasher>(
    stdout: &mut W,
    carrier: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
) -> io::Result<()> {
    let home = env_vars.get("HOME").map(String::as_str);
    for (i, entry) in carrier.split(SEP).enumerate() {
        if i > 0 {
            stdout.write_all(b" ")?;
        }
        write_polite_dir(stdout, entry, home)?;
    }
    stdout.write_all(b"\n")
}
/// GNU error.h EX_USAGE: a builtin's invalid number / usage error exits 2
/// (builtins/common.c get_numeric_arg -> builtin_error("%s: invalid number")
/// + return EX_USAGE). dirs/popd/pushd share that path for every ±N operand.
const EX_USAGE: i32 = 2;
pub(crate) const DIR_STACK: &str = "__RUBASH_DIR_STACK";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackBuiltin {
    Pushd,
    Popd,
    Dirs,
}

pub fn execute_with_io<'a, I, W>(
    row: &'a BuiltinRow,
    builtin: StackBuiltin,
    args: I,
    env_vars: &mut crate::shell::var_table::VarTable,
    cwd: &mut PathBuf,
    diag: &mut Diag<'a>,
    stdout: &mut W,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
{
    let args: Vec<&str> = args.into_iter().collect();
    // CHECK_HELPOPT (pushd.def:183/:330/:433): the FIRST word `--help`
    // prints help and returns EX_USAGE, per the row's `help_entry` bit.
    // The stack family are NoScan rows — the option walks are faithful
    // GNU ISOPTION loops, not BuiltinOpt scans — so the check lives
    // here, not in the scan. A `--help` anywhere else is a loop
    // operand (`dirs +1 --help` is `invalid number`).
    if row.help_entry && args.first().copied() == Some("--help") {
        crate::builtins::help::print_builtin_help(row.name, stdout)?;
        return Ok(EX_USAGE);
    }
    match builtin {
        StackBuiltin::Dirs => {
            // GNU pushd.def:424-464 dirs_builtin: the ISOPTION loop
            // CONTINUES after ±N words (last wins) and after -c anywhere;
            // a non-flag word is `sh_invalidopt`, a ±-shaped non-number
            // is `sh_invalidnum`. CLEARSTAK is checked BEFORE the index
            // print, so `dirs -l -c` clears (rc 0) and `dirs +1 -c`
            // clears instead of printing the entry (rubash#2937).
            // These are NOT internal_getopt loops — a plain BuiltinOpt
            // spec would wrongly accept clusters like `-lv`.
            let mut long_form = false;
            let mut clear = false;
            let mut numbered = false;
            let mut printable = false;
            let mut desired_raw: Option<(i64, bool, &str)> = None;
            let mut index = 0;
            while let Some(word) = args.get(index).copied() {
                match word {
                    "-l" => long_form = true,
                    "-c" => clear = true,
                    "-v" => numbered = true,
                    "-p" => printable = true,
                    // GNU pushd.def:445-448: ISOPTION '-' skips the
                    // word and breaks; the rest is ignored entirely
                    // (rubash#1380: `dirs -- -l`/`-- -c` must not apply).
                    "--" => {
                        break;
                    }
                    _ if word.starts_with('+') || word.starts_with('-') => {
                        // pushd.def:449-461: `valid_number (word + 1)`
                        // else `sh_invalidnum (word)` + usage + EX_USAGE;
                        // `w` keeps the digits part for the range error;
                        // `get_dirstack_index` converts to a display slot
                        // (last ±N word wins).
                        let Ok(digits) = word[1..].parse::<i64>() else {
                            diag.free(format_args!("{word}: invalid number"));
                            diag.usage();
                            return Ok(EX_USAGE);
                        };
                        desired_raw = Some((digits, word.starts_with('+'), &word[1..]));
                    }
                    _ => {
                        diag.free(format_args!("{word}: invalid option"));
                        diag.usage();
                        return Ok(EX_USAGE);
                    }
                }
                index += 1;
            }
            if clear {
                if env_vars.get(DIR_STACK).is_some_and(|v| !v.is_empty()) {
                    save_stack(env_vars, &[]);
                } else {
                    env_vars.note_mirror_write("DIRSTACK");
                }
                return Ok(EXECUTION_SUCCESS);
            }
            let home = if long_form {
                None
            } else {
                env_vars.get("HOME").map(String::as_str)
            };
            let carrier = env_vars
                .get(DIR_STACK)
                .map(String::as_str)
                .filter(|v| !v.is_empty());
            if desired_raw.is_none() {
                if let Some(raw) = carrier {
                    if numbered {
                        for (index, dir) in raw.split(SEP).enumerate() {
                            write!(stdout, "{index:2}  ")?;
                            write_polite_dir(stdout, dir, home)?;
                            stdout.write_all(b"\n")?;
                        }
                    } else if printable {
                        for dir in raw.split(SEP) {
                            write_polite_dir(stdout, dir, home)?;
                            stdout.write_all(b"\n")?;
                        }
                    } else {
                        for (i, dir) in raw.split(SEP).enumerate() {
                            if i > 0 {
                                stdout.write_all(b" ")?;
                            }
                            write_polite_dir(stdout, dir, home)?;
                        }
                        stdout.write_all(b"\n")?;
                    }
                } else {
                    let top = validated_stack_top(env_vars, cwd);
                    if numbered {
                        write!(stdout, "{:2}  ", 0)?;
                    }
                    write_polite_dir(stdout, &top, home)?;
                    stdout.write_all(b"\n")?;
                }
                return Ok(EXECUTION_SUCCESS);
            }
            let fallback_top;
            let entries: Vec<&str> = match carrier {
                Some(raw) => raw.split(SEP).collect(),
                None => {
                    fallback_top = validated_stack_top(env_vars, cwd);
                    vec![fallback_top.as_str()]
                }
            };
            if let Some((digits, plus, w)) = desired_raw {
                let desired = dirs_display_index(digits, plus, entries.len());
                return match desired {
                    DirsIndex::OutOfRange => {
                        pushd_error(entries.len() - 1, w, diag);
                        Ok(EXECUTION_FAILURE)
                    }
                    DirsIndex::Cwd => {
                        if numbered {
                            write!(stdout, "{:2}  ", 0)?;
                        }
                        write_polite_dir(stdout, entries[0], home)?;
                        stdout.write_all(b"\n")?;
                        Ok(EXECUTION_SUCCESS)
                    }
                    DirsIndex::Entry(display_index) => {
                        if numbered {
                            write!(stdout, "{display_index:2}  ")?;
                        }
                        write_polite_dir(stdout, entries[display_index], home)?;
                        stdout.write_all(b"\n")?;
                        Ok(EXECUTION_SUCCESS)
                    }
                };
            }
            if numbered {
                for (index, dir) in entries.iter().enumerate() {
                    write!(stdout, "{index:2}  ")?;
                    write_polite_dir(stdout, dir, home)?;
                    stdout.write_all(b"\n")?;
                }
            } else if printable {
                for dir in &entries {
                    write_polite_dir(stdout, dir, home)?;
                    stdout.write_all(b"\n")?;
                }
            } else {
                for (i, dir) in entries.iter().enumerate() {
                    if i > 0 {
                        stdout.write_all(b" ")?;
                    }
                    write_polite_dir(stdout, dir, home)?;
                }
                stdout.write_all(b"\n")?;
            }
            Ok(EXECUTION_SUCCESS)
        }
        StackBuiltin::Pushd => {
            if let ["-n", dir] = args.as_slice() {
                let plain_dir =
                    !dir.starts_with('-') && !dir.starts_with('+') && !dir.contains(SEP);
                let carrier = plain_dir
                    .then(|| env_vars.get(DIR_STACK).map(String::as_str))
                    .flatten()
                    .filter(|v| !v.is_empty());
                if let Some(raw) = carrier {
                    let sep_len = SEP.len_utf8();
                    let mut updated = String::with_capacity(raw.len() + dir.len() + sep_len);
                    if let Some(pos) = raw.find(SEP) {
                        updated.push_str(&raw[..pos]);
                        updated.push(SEP);
                        updated.push_str(dir);
                        updated.push_str(&raw[pos..]);
                    } else {
                        updated.push_str(raw);
                        updated.push(SEP);
                        updated.push_str(dir);
                    }
                    write_display_carrier(stdout, &updated, env_vars)?;
                    env_vars.insert(DIR_STACK.to_string(), updated);
                    env_vars.note_mirror_write("DIRSTACK");
                    return Ok(EXECUTION_SUCCESS);
                }
            }
            let mut stack = load_stack(env_vars, cwd);
            // The walk already printed any usage/range diagnostic; the
            // outcome only carries the status it implies (EX_USAGE for a
            // usage diagnostic, EXECUTION_FAILURE for pushd_error).
            let operand = match parse_pushd_operand(&args, stack.len() - 1, diag) {
                ParseOutcome::Ok(operand) => operand,
                ParseOutcome::Usage => return Ok(EX_USAGE),
                ParseOutcome::Failed => return Ok(EXECUTION_FAILURE),
            };

            match operand {
                PushdOperand::Swap => {
                    if stack.len() < 2 {
                        diag.free(format_args!("no other directory"));
                        return Ok(EXECUTION_FAILURE);
                    }
                    // pushd.def:203-215: the no-argument swap lands in
                    // pushd_directory_list BEFORE change_to_temp runs, so a
                    // bindpwd readonly failure keeps the swapped list — but
                    // change_to_temp (pushd.def:577-586) displays and succeeds
                    // only behind cd_to_string's EXECUTION_SUCCESS, so the
                    // failed swap prints nothing and returns cd_builtin's
                    // verdict with the cwd moved (the display's cwd slot
                    // follows it).
                    let old_pwd = env_vars
                        .get("PWD")
                        .cloned()
                        .unwrap_or_else(|| "/".to_string());
                    stack.swap(0, 1);
                    let new_pwd = stack[0].clone();
                    // G-02: change_to_temp's chdir moves the session
                    // cwd field; it stands even if bindpwd fails.
                    // rubash#3788: GNU's change_to_temp runs
                    // cd_to_string, so a new top without the search
                    // bit fails with cd_builtin's verdict (rc 1, the
                    // list stays swapped, no dirs print) instead of
                    // moving.
                    match probe_stack_dir(&new_pwd, env_vars, cwd) {
                        Ok(physical) => *cwd = physical,
                        Err(error) => {
                            diag.free(format_args!(
                                "{new_pwd}: {}",
                                crate::posix_errors::message(&error)
                            ));
                            save_stack(env_vars, &stack);
                            return Ok(EXECUTION_FAILURE);
                        }
                    }
                    if bindpwd_write(env_vars, &old_pwd, &new_pwd, diag) {
                        save_stack(env_vars, &stack);
                        return Ok(EXECUTION_FAILURE);
                    }
                }
                PushdOperand::NoOp => {
                    // GNU pushd.def:288-291 `if (list == 0) return
                    // (EXECUTION_SUCCESS)`: consumed options with no operand
                    // left (`pushd -n`, `pushd -n --`) are a silent success —
                    // the stack is untouched and nothing prints.
                    // rubash#859, #896.
                    return Ok(EXECUTION_SUCCESS);
                }
                PushdOperand::TooManyArgs => {
                    // GNU cd.def:326-330 CD_COMPLAINS via pushd.def:298, whose
                    // non-zero verdict pushd maps to EXECUTION_FAILURE
                    // (:310-315): the message only, no usage line, rc 1.
                    diag.free(format_args!("too many arguments"));
                    return Ok(EXECUTION_FAILURE);
                }
                PushdOperand::Index { num, no_cd, .. } => {
                    // The walk already range-checked `num` inline
                    // (pushd.def:235-244), so `num` is in `0..=offset`
                    // and the rotation below cannot fail.
                    if no_cd {
                        // pushd.def:262-286: the rotation lands in the
                        // list even with NOCD — only the rotated-to
                        // entry (temp) is discarded and nothing prints.
                        // In display terms the rotation is a left
                        // rotation by num with slot 0 re-seeded to the
                        // old cwd: `pushd +1 -n` turns
                        // `[d2, d1, d0, W]` into `[d2, d0, W, d2]`
                        // (rubash#2937). The old code skipped the
                        // rotation entirely.
                        let old_pwd = stack[0].clone();
                        stack.rotate_left(num);
                        stack[0] = old_pwd;
                        save_stack(env_vars, &stack);
                        return Ok(EXECUTION_SUCCESS);
                    }
                    // pushd.def:256-286: the rotation lands in the list
                    // before change_to_temp, so a bindpwd readonly failure
                    // keeps the rotated list while the display and the
                    // success status stay behind change_to_temp's
                    // EXECUTION_SUCCESS gate (pushd.def:577-586). In
                    // display terms the rotation is a left rotation by
                    // num: `[d2, d1, d0, W]` rotated by 1 is
                    // `[d1, d0, W, d2]`, which is GNU's
                    // `[temp] ++ reverse (list')` (rubash#2937).
                    let old_pwd = env_vars
                        .get("PWD")
                        .cloned()
                        .unwrap_or_else(|| "/".to_string());
                    stack.rotate_left(num);
                    let new_pwd = stack[0].clone();
                    // G-02: the rotation's chdir moves the session cwd
                    // field; it stands even if bindpwd fails.
                    // rubash#3788: GNU's change_to_temp runs
                    // cd_to_string, so a new top without the search
                    // bit fails with cd_builtin's verdict (rc 1, the
                    // list stays rotated, no dirs print) instead of
                    // moving.
                    match probe_stack_dir(&new_pwd, env_vars, cwd) {
                        Ok(physical) => *cwd = physical,
                        Err(error) => {
                            diag.free(format_args!(
                                "{new_pwd}: {}",
                                crate::posix_errors::message(&error)
                            ));
                            save_stack(env_vars, &stack);
                            return Ok(EXECUTION_FAILURE);
                        }
                    }
                    if bindpwd_write(env_vars, &old_pwd, &new_pwd, diag) {
                        save_stack(env_vars, &stack);
                        return Ok(EXECUTION_FAILURE);
                    }
                }
                PushdOperand::Dir { dir, no_cd } => {
                    // GNU pushd.def:296-302 delegates the Dir operand to
                    // cd_builtin (`j = ((flags & NOCD) == 0) ? cd_builtin
                    // (...) : EXECUTION_SUCCESS`), so an operand that
                    // expanded to the empty string inherits cd.def:335's
                    // verdict — `builtin_error ("null directory")` +
                    // EXECUTION_FAILURE, with the prolog naming pushd, the
                    // executing builtin. (`HOME=; pushd ~` used to silently
                    // succeed as a no-op, rubash#754 family.)
                    if dir.is_empty() && !no_cd {
                        diag.free(format_args!("null directory"));
                        return Ok(EXECUTION_FAILURE);
                    }
                    // The operand is a pathname from here on (the cd
                    // machinery it delegates to owns it): fold a stored
                    // E400 pair to the raw char so the probe, the
                    // diagnostic, and the -n stack store all carry the
                    // real name (rubash#3076).
                    let dir =
                        crate::executor::substitution_metadata::fold_literal_char_escapes(&dir);
                    // GNU pushd.def:223-225: a lone `-` breaks the option walk
                    // as a verbatim Dir operand, and pushd.def:298 routes it
                    // through cd_builtin — whose `cd -` arm (cd.def:339-349)
                    // substitutes $OLDPWD. An unset OLDPWD is `OLDPWD not set`
                    // (rc 1); a set-but-empty one canonicalizes to the cwd
                    // (change_to_directory("") via make_absolute + canon), a
                    // no-op success. LCD_PRINTPATH (cd.def:371-374) echoes the
                    // RAW value on success only — a stale OLDPWD prints no
                    // echo — and the failure diagnostic names the raw value
                    // too (cd.def:427), e.g. `pushd: /gone: No such file...`.
                    // With -n the word stays a raw push (`pushd -n -`
                    // stores "-"), never an OLDPWD lookup.
                    let resolved_dir = if dir == "-" && !no_cd {
                        let Some(oldpwd) = env_vars.get("OLDPWD").cloned() else {
                            diag.free(format_args!("OLDPWD not set"));
                            return Ok(EXECUTION_FAILURE);
                        };
                        // The substituted value is the pathname and
                        // the echoed name (cd.def:371-374, :427): fold
                        // a stored E400 pair in it (rubash#3076).
                        let oldpwd =
                            crate::executor::substitution_metadata::fold_literal_char_escapes(
                                &oldpwd,
                            );
                        let resolved = if oldpwd.is_empty() {
                            stack
                                .first()
                                .cloned()
                                .or_else(|| env_vars.get("PWD").cloned())
                                .unwrap_or_else(|| "/".to_string())
                        } else {
                            normalize_stack_dir(&oldpwd, env_vars, cwd)
                        };
                        if !logical_dir_exists(&resolved, env_vars) {
                            diag.free(format_args!(
                                "{oldpwd}: {}",
                                dir_operand_error_text(&resolved, env_vars)
                            ));
                            return Ok(EXECUTION_FAILURE);
                        }
                        writeln!(stdout, "{oldpwd}")?;
                        resolved
                    // pushd.def:301: with -n, cd_builtin is never called and
                    // `add_dirstack_element (savestring (list->word->word))`
                    // pushes the RAW operand word unconditionally — no
                    // normalization, no existence probe (that probe lives on
                    // the cd path only). An empty expansion therefore stays
                    // "" on the stack (`HOME=; pushd -n ~` yields
                    // `<cwd> ""`), and `pushd -n ./sub` stores "./sub".
                    } else if no_cd {
                        dir.clone()
                    } else {
                        // pushd.def:296-302 delegates this operand to
                        // cd_builtin, so cd's own search funnel decides
                        // the spelling that lands on the stack: the
                        // CDPATH loop first (cd.def:353-388), then the
                        // plain operand, then cdable_vars — all inside
                        // cd::resolve_search_operand (rubash#3196). A
                        // search hit is announced the way cd announces
                        // it, before pushd's dirs listing (cd_builtin
                        // runs before dirs_builtin): a non-empty CDPATH
                        // unit echoes the found directory, cdable_vars
                        // echoes the variable's raw value.
                        let mut verbatim_announce: Option<String> = None;
                        let mut announce_resolved = false;
                        let effective = match crate::builtins::cd::resolve_search_operand(
                            &dir, env_vars, cwd,
                        ) {
                            Some(crate::builtins::cd::SearchResolution::CdPath {
                                candidate,
                                announce,
                            }) => {
                                announce_resolved = announce;
                                candidate
                            }
                            Some(crate::builtins::cd::SearchResolution::CdableVars { value }) => {
                                verbatim_announce = Some(value.clone());
                                value
                            }
                            None => dir.clone(),
                        };
                        let resolved = normalize_stack_dir(&effective, env_vars, cwd);
                        if !logical_dir_exists(&resolved, env_vars) {
                            diag.free(format_args!(
                                "{dir}: {}",
                                dir_operand_error_text(&resolved, env_vars)
                            ));
                            return Ok(EXECUTION_FAILURE);
                        }
                        if announce_resolved {
                            writeln!(stdout, "{resolved}")?;
                        }
                        if let Some(value) = &verbatim_announce {
                            writeln!(stdout, "{value}")?;
                        }
                        resolved
                    };
                    let old_pwd = stack
                        .first()
                        .cloned()
                        .or_else(|| env_vars.get("PWD").cloned())
                        .unwrap_or_else(|| "/".to_string());
                    if stack.is_empty() {
                        stack.push(old_pwd.clone());
                    }
                    if no_cd && !stack.is_empty() {
                        stack.insert(1, resolved_dir);
                    } else {
                        // pushd.def:296-316: cd_builtin runs BEFORE
                        // add_dirstack_element, so a bindpwd readonly failure
                        // (cd.def:136-175) is the whole command's verdict:
                        // the element never joins the stack and dirs_builtin
                        // never runs. The chdir itself stands — GNU's cwd
                        // moved to the operand — so the display's cwd slot
                        // follows it, the same verdict popd inherits.
                        // G-02: that chdir is the session cwd field move.
                        *cwd = physical_cwd_for(&resolved_dir, env_vars, cwd);
                        if bindpwd_write(env_vars, &old_pwd, &resolved_dir, diag) {
                            if stack.is_empty() {
                                stack.push(resolved_dir);
                            } else {
                                stack[0] = resolved_dir;
                            }
                            save_stack(env_vars, &stack);
                            return Ok(EXECUTION_FAILURE);
                        }
                        stack.insert(0, resolved_dir);
                    }
                }
            }

            save_stack(env_vars, &stack);
            write_display_stack(stdout, &stack, env_vars)?;
            Ok(EXECUTION_SUCCESS)
        }
        StackBuiltin::Popd => {
            if args.as_slice() == ["-n"] {
                let carrier = env_vars
                    .get(DIR_STACK)
                    .map(String::as_str)
                    .filter(|v| !v.is_empty());
                if let Some((slot0, after_first)) = carrier.and_then(|raw| raw.split_once(SEP)) {
                    let updated = match after_first.find(SEP) {
                        Some(second_sep) => {
                            let tail = &after_first[second_sep..];
                            let mut out = String::with_capacity(slot0.len() + tail.len());
                            out.push_str(slot0);
                            out.push_str(tail);
                            out
                        }
                        None => slot0.to_string(),
                    };
                    write_display_carrier(stdout, &updated, env_vars)?;
                    env_vars.insert(DIR_STACK.to_string(), updated);
                    env_vars.note_mirror_write("DIRSTACK");
                    return Ok(EXECUTION_SUCCESS);
                }
            }
            let mut stack = load_stack(env_vars, cwd);
            // The walk already printed any usage/range diagnostic; the
            // outcome only carries the status it implies.
            let operand = match parse_popd_operand(&args, stack.len() - 1, diag) {
                ParseOutcome::Ok(operand) => operand,
                ParseOutcome::Usage => return Ok(EX_USAGE),
                ParseOutcome::Failed => return Ok(EXECUTION_FAILURE),
            };

            // GNU pushd.def:383-391 resolves every ±N operand to one array
            // slot before branching, and slot 0 (`popd`, `popd +0`,
            // `popd -N` naming the bottom of the display) is the top-of
            // -stack branch. The empty-stack verdict is pushd_error's
            // (pushd.def:540-546) — the walk already reported it for the
            // empty-stack shapes, so the `len <= 1` guard below is
            // unreachable through the parse; it stays as a defensive
            // bound for the `stack[1]` read.
            let (index, no_cd) = match operand {
                PopdOperand::Top { no_cd } => (0usize, no_cd),
                PopdOperand::Index {
                    display_index,
                    no_cd,
                } => (display_index, no_cd),
            };

            if index == 0 {
                if stack.len() <= 1 {
                    diag.free(format_args!("directory stack empty"));
                    return Ok(EXECUTION_FAILURE);
                }
                // With -n the element is freed and nothing else happens
                // (pushd.def:397: cd_to_string is skipped entirely).
                if no_cd {
                    stack.remove(1);
                    save_stack(env_vars, &stack);
                    write_display_stack(stdout, &stack, env_vars)?;
                    return Ok(EXECUTION_SUCCESS);
                }
                // pushd.def:394-403: cd_to_string(new top) runs BEFORE the
                // element is freed, so a failed chdir leaves the stack, PWD
                // and the display untouched — cd_builtin's diagnostic (under
                // the invoking builtin's prolog: `popd: word: strerror`) and
                // its EXECUTION_FAILURE are the only effects (rubash#830;
                // GNU bash 5.3.0 probes: rc 1, `dirs` still shows the entry).
                let target = stack[1].clone();
                let Some(chdir) = popd_chdir(&target, env_vars, cwd, diag)? else {
                    return Ok(EXECUTION_FAILURE);
                };
                let old_pwd = env_vars
                    .get("PWD")
                    .cloned()
                    .unwrap_or_else(|| "/".to_string());
                // cd_builtin's bindpwd (cd.def:136-175) may fail on a
                // readonly OLDPWD/PWD; pushd.def:400-403 turns cd_to_string's
                // EXECUTION_FAILURE into an early return BEFORE the free.
                // The chdir verdict stands — GNU's cwd physically moved — so
                // the display's cwd slot still promotes to the chdir target
                // while the stack keeps both entries and nothing prints
                // (GNU 5.3.0: `readonly OLDPWD; popd` -> rc 1, dirs shows
                // "<new top> <new top>", $PWD already the target).
                let bind_failed = bindpwd_write(env_vars, &old_pwd, &target, diag);
                match chdir {
                    // A real chdir drops the physical-pwd override so
                    // `pwd -P` follows the real process cwd (cd.rs does the
                    // same after a chdir).
                    PopdChdir::Real => {
                        env_vars.remove("__RUBASH_PHYSICAL_PWD");
                    }
                    // cd's Windows-host bridge for the POSIX system names
                    // (cd.rs logical_posix_test_dir) pins the physical pwd to
                    // the logical name instead of chdir(2); popd's inner cd
                    // inherits that verdict verbatim.
                    PopdChdir::Bridged => {
                        env_vars.insert("__RUBASH_PHYSICAL_PWD".to_string(), target.clone());
                    }
                }
                if bind_failed {
                    stack[0] = target;
                    save_stack(env_vars, &stack);
                    return Ok(EXECUTION_FAILURE);
                }
                // Success: cd_builtin's bindpwd refreshed OLDPWD/PWD and the
                // display promotes the chdir target to the cwd slot — the
                // same net stack the GNU free() of the popped word leaves.
                stack.remove(0);
                save_stack(env_vars, &stack);
                write_display_stack(stdout, &stack, env_vars)?;
                return Ok(EXECUTION_SUCCESS);
            }

            // Any other slot (pushd.def:404-421): the element is freed and
            // the remainder shifted; no chdir ever runs and PWD stays as it
            // was (GNU 5.3.0 probe: `popd +1` leaves pwd -P and $PWD alone).
            stack.remove(index);
            save_stack(env_vars, &stack);
            write_display_stack(stdout, &stack, env_vars)?;
            Ok(EXECUTION_SUCCESS)
        }
    }
}
