//! fc module.
//!
//! GNU Bash source ownership:
//! - builtins/fc.def (fc_builtin, fc_gethnum, fc_list)

use std::io::{self, Write};

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

/// Result of running the fc builtin: either a plain status, or a
/// re-execution request (`fc -s`) whose substituted command the executor
/// must run (fc.def:308 echoes it to stderr, then parse_and_execute runs it).
pub enum FcResult {
    Status(i32),
    Reexec {
        command: String,
    },
    /// fc -e: open the selected entries in an editor, then execute the
    /// edited result (fc.def edit_and_execute_command). `start`/`end`
    /// index the history list AFTER the fc-line entry has been dropped
    /// (fc.def:403-421); `drop_last_entry` tells the executor to perform
    /// that deletion on the live session before selecting.
    EditWith {
        editor: Option<String>,
        start: usize,
        end: usize,
        rev: bool,
        drop_last_entry: bool,
        /// -D removes the edited selection only after the editor succeeds.
        delete_selection: bool,
    },
}

enum SpecErr {
    NotFound,
    /// HIST_INVALID (fc.def:91). HIST_ERANGE is never produced by
    /// fc_gethnum; fc_builtin renders both sentinels with the same
    /// "history specification out of range" diagnostic (fc.def:379-388).
    Invalid,
}

/// GNU `strsub` (bash stringlib.c:136-173) with global=1, as called by
/// fc.def `fc_dosubs` (fc.def:754) for every `fc -s` substitution.
///
/// Two deviations from a plain `str::replace`, both from the same C
/// function:
///
/// 1. Empty pattern (rubash#3645): `str::replace("", rep)` inserts `rep`
///    at every char boundary, while strsub consumes one byte per match
///    (`i += patlen ? patlen : 1`, stringlib.c:159), so each byte of the
///    command is replaced by one copy of `rep` -- `fc -s =x` turns
///    `true` into `xxxx`.
/// 2. `temp` stays NULL -> return the ORIGINAL string (rubash#3391):
///    strsub only allocates `temp` when it appends replacement bytes
///    (`if (replen)`, stringlib.c:148-149) or copies a non-matching
///    character (stringlib.c:164-165). When the pattern eats the WHOLE
///    string with an empty replacement nothing is ever appended, so
///    `fc -s true=` on `true` re-executes `true`. With `rep` empty, an
///    empty `str::replace` result on a non-empty command is exactly that
///    case; a partial eat (`echo xtruex` -> `echo xx`) still copies a
///    character, so `temp` is non-NULL and the substituted string stands.
fn fc_strsub(command: &str, pat: &str, rep: &str) -> String {
    if pat.is_empty() {
        if rep.is_empty() {
            // Every byte matches and appends nothing: temp stays NULL,
            // strsub returns savestring(string) -- the identity.
            return command.to_string();
        }
        // One copy of `rep` per byte consumed, matching strsub's byte
        // walk (verified against GNU: multibyte e-acute becomes `xx`).
        return rep.repeat(command.len());
    }
    let replaced = command.replace(pat, rep);
    if replaced.is_empty() && !command.is_empty() {
        command.to_string()
    } else {
        replaced
    }
}

/// Returns true if arg looks like a history number (possibly negative),
/// matching bash's fc_number() so that e.g. "-1" is not misread as an option.
fn is_number_arg(arg: &str) -> bool {
    let s = if arg.starts_with('-') && arg.len() > 1 {
        &arg[1..]
    } else {
        arg
    };
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Verbatim port of fc.def fc_gethnum: resolve a numeric or prefix-string
/// history specification to a 0-based index. Positive numbers are absolute
/// history numbers (offsets from history_base); negative numbers are offsets
/// from the most recent entry; strings are most-recent prefix matches.
///
/// The return is signed because fc.def:599-600 returns the ordinary integer
/// -1 — not HIST_INVALID — when last_hist is negative. That distinction is
/// the sole-current-entry case: fc_builtin clamps negative resolved indices
/// to zero for the list/edit form (fc.def:395-399), while fc_gethist accepts
/// only non-negative indices for `fc -s` (fc.def:679-684).
fn fc_gethnum(
    spec: &str,
    entries: &[String],
    history_base: usize,
    last_hist: i64,
    real_last: usize,
    listing: bool,
    hn_first: bool,
) -> Result<i64, SpecErr> {
    if last_hist < 0 {
        return Ok(-1);
    }
    let mut s = spec;
    let mut sign: i128 = 1;
    if let Some(rest) = spec.strip_prefix('-') {
        sign = -1;
        s = rest;
    }
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        let mag = s.parse::<i128>().unwrap_or(i128::from(i64::MAX) + 1);
        let n = (mag * sign).clamp(i128::from(i64::MIN), i128::from(i64::MAX));
        if n < 0 {
            // fc.def: "If the value is negative or zero, then it is an
            // offset from the current history item."
            let shifted = n + i128::from(last_hist) + 1;
            return Ok(if shifted < 0 { 0 } else { shifted as i64 });
        } else if n == 0 {
            return if sign == -1 {
                if listing {
                    Ok(real_last as i64)
                } else {
                    Err(SpecErr::Invalid)
                }
            } else {
                Ok(last_hist)
            };
        }
        let rel = n - history_base as i128;
        if rel < 0 {
            return Ok(if hn_first { 0 } else { last_hist });
        }
        if rel >= i128::from(last_hist) {
            return Ok(if hn_first { 0 } else { last_hist });
        }
        return Ok(rel as i64);
    }
    // String prefix search, most recent match first (fc.def STREQN loop).
    let mut j: i64 = last_hist;
    while j >= 0 {
        if entries[j as usize].starts_with(spec) {
            return Ok(j);
        }
        j -= 1;
    }
    Err(SpecErr::NotFound)
}

pub fn execute_with_io<E>(
    args: &[String],
    diagnostic_prefix: &str,
    stderr: &mut E,
) -> io::Result<FcResult>
where
    E: Write,
{
    execute_with_history(
        args,
        diagnostic_prefix,
        Vec::new(),
        1,
        false,
        false,
        false,
        &mut io::sink(),
        stderr,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_with_history<E, O>(
    args: &[String],
    diagnostic_prefix: &str,
    mut entries: Vec<String>,
    history_base: usize,
    last_line_added: bool,
    remember_on_history: bool,
    posix_mode: bool,
    stdout: &mut O,
    stderr: &mut E,
) -> io::Result<FcResult>
where
    E: Write,
    O: Write,
{
    let mut index = 0;
    let mut numbering = true;
    let mut reverse = false;
    let mut listing = false;
    let mut delete_selection = false;
    let mut editor: Option<String> = None;
    let mut execute = false;

    while let Some(arg) = args.get(index) {
        if arg == "--" {
            // loptend points PAST the "--"; a bare "--" is not a spec.
            index += 1;
            break;
        }
        if arg == "--help" {
            // Historical hand-rolled face, kept for direct callers:
            // through the shell, the dispatch gate (rubash#2753)
            // intercepts `--help` in option position before this
            // parser runs and prints the long help with EX_USAGE,
            // per CASE_HELPOPT (builtins/common.h:38-41). GNU has
            // no `-h` option for fc (fc.def's spec is ":e:lnrs"),
            // so `-h` is deliberately NOT aliased here — it falls
            // into the cluster scan below and reports the invalid
            // option with EX_USAGE, as GNU does.
            write_help(stdout)?;
            return Ok(FcResult::Status(EXECUTION_SUCCESS));
        }
        if !arg.starts_with('-') || arg == "-" || is_number_arg(arg) {
            break;
        }

        for (offset, option) in arg[1..].char_indices() {
            match option {
                'D' => delete_selection = true,
                'l' => {
                    listing = true;
                }
                'n' => {
                    numbering = false;
                }
                'r' => {
                    reverse = true;
                }
                's' => {
                    execute = true;
                }
                'e' => {
                    let value_start = 1 + offset + option.len_utf8();
                    if value_start < arg.len() {
                        editor = Some(arg[value_start..].to_string());
                        break;
                    }
                    if value_start < arg.len() {
                        break;
                    }
                    index += 1;
                    editor = args.get(index).cloned();
                    if args.get(index).is_none() {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}fc: -e: option requires an argument"
                        )?;
                        write_usage(stderr)?;
                        return Ok(FcResult::Status(EX_USAGE));
                    }
                }
                other => {
                    writeln!(stderr, "{diagnostic_prefix}fc: -{other}: invalid option")?;
                    write_usage(stderr)?;
                    return Ok(FcResult::Status(EX_USAGE));
                }
            }
        }
        index += 1;
    }

    // fc.def: "fc -e -" means execute without an editor -- same as fc -s.
    if editor.as_deref() == Some("-") {
        execute = true;
        editor = None;
    }

    let count = entries.len();
    if count == 0 {
        // GNU fc.def splits the empty-history verdict by form: the
        // EXECUTE form (fc -s, and fc -e - which the conversion above
        // already turned into execute=1, fc.def:243-246) resolves its
        // command through fc_gethist (fc.def:280-286), which returns
        // NULL over an empty list — "fc: no command found",
        // EXECUTION_FAILURE (rubash#1123, rubash#1178). The list/edit
        // forms instead check history_list() itself (fc.def:317-319:
        // `if (hlist == 0) return (EXECUTION_SUCCESS)`) and succeed
        // silently, for `fc -l` and the editor path alike.
        if execute {
            writeln!(stderr, "{diagnostic_prefix}fc: no command found")?;
            return Ok(FcResult::Status(EXECUTION_FAILURE));
        }
        return Ok(FcResult::Status(EXECUTION_SUCCESS));
    }

    // fc.def:334-348 (fc_builtin) and fc.def:593-600 (fc_gethnum):
    // last_hist = i - rh - hist_last_line_added, where rh is
    // remember_on_history (set -o history / interactive). With rh == 0
    // and the current line not added, last_hist lands one past the end
    // and backs up over the empty tail slot to the last real entry
    // (#1117). fc_gethnum uses the raw value and returns plain -1 when
    // it is negative; fc_builtin separately clamps its own copy to zero
    // "per POSIX" (fc.def:349-350).
    let mut raw_last_hist: i64 = count as i64 - remember_on_history as i64 - last_line_added as i64;
    if raw_last_hist >= count as i64 {
        raw_last_hist = count as i64 - 1;
    }
    let last_hist: i64 = raw_last_hist.max(0);
    let real_last: usize = count.saturating_sub(1);

    let pos: Vec<&String> = args[index..].iter().collect();

    // fc -s: leading pat=rep arguments are global substitutions; the first
    // argument without '=' is the command specification (fc.def fc -s).
    if execute {
        let mut subs: Vec<(String, String)> = Vec::new();
        let mut spec: Option<&String> = None;
        let mut spec_index: Option<usize> = None;
        for (position, a) in pos.iter().enumerate() {
            if spec.is_none() {
                // fc.def (execute form): any argument containing `=` is a
                // substitution -- including `=x`, whose pattern is empty
                // (rubash#3645). The old `eq > 0` gate read `=x` as a
                // command specification and reported "no command found".
                if let Some(eq) = a.find('=') {
                    subs.push((a[..eq].to_string(), a[eq + 1..].to_string()));
                    continue;
                }
                spec = Some(a);
                spec_index = Some(position);
            }
        }
        // GNU builtins/fc.def (POSIX mode, bash posix-mode notes item 56):
        // operands after the command specification are an error ("fc: too
        // many arguments", EXECUTION_FAILURE) instead of being ignored the
        // way the default mode treats them.
        if posix_mode && spec_index.is_some_and(|index| index + 1 < pos.len()) {
            writeln!(stderr, "{diagnostic_prefix}fc: too many arguments")?;
            return Ok(FcResult::Status(EXECUTION_FAILURE));
        }
        let resolved = match spec {
            // fc.def:605-607: no specification defaults to the most recent
            // command, but only after the fc.def:596-600 negative-last_hist
            // early return. In the sole-current-entry shape that value is
            // plain -1, which fc_gethist rejects (fc.def:679-684).
            None => Ok(raw_last_hist),
            Some(s) => fc_gethnum(
                s,
                &entries,
                history_base,
                raw_last_hist,
                real_last,
                false,
                false,
            ),
        };
        let idx = match resolved {
            Ok(i) if i >= 0 => i as usize,
            // fc_gethist returns NULL for every negative resolution: the
            // ordinary -1 of the sole-current-entry shape and the negative
            // HIST_INVALID / HIST_NOTFOUND sentinels alike (fc.def:679-684),
            // so fc -s reports "no command found" for all of them.
            Ok(_) | Err(SpecErr::NotFound) | Err(SpecErr::Invalid) => {
                writeln!(stderr, "{diagnostic_prefix}fc: no command found")?;
                return Ok(FcResult::Status(EXECUTION_FAILURE));
            }
        };
        let idx = idx.min(count - 1);
        let mut command = entries[idx].clone();
        for (pat, rep) in &subs {
            command = fc_strsub(&command, pat, rep);
        }
        // fc.def:308: the substituted command is echoed to stderr.
        writeln!(stderr, "{command}")?;
        return Ok(FcResult::Reexec { command });
    }

    // fc.def:345-360: resolve histbeg/histend from one or two arguments.
    // fc_gethnum receives the raw last_hist: its negative value produces
    // the ordinary -1 resolution that fc_builtin clamps below.
    let resolved: Result<(i64, i64), SpecErr> = match (pos.first(), pos.get(1)) {
        (Some(f), Some(l)) => fc_gethnum(
            f,
            &entries,
            history_base,
            raw_last_hist,
            real_last,
            listing,
            true,
        )
        .and_then(|b| {
            fc_gethnum(
                l,
                &entries,
                history_base,
                raw_last_hist,
                real_last,
                listing,
                false,
            )
            .map(|e| (b, e))
        }),
        (Some(f), None) => fc_gethnum(
            f,
            &entries,
            history_base,
            raw_last_hist,
            real_last,
            listing,
            true,
        )
        .map(|b| {
            let e = if b == real_last as i64 {
                if listing {
                    real_last as i64
                } else {
                    b
                }
            } else if listing {
                last_hist
            } else {
                b
            };
            (b, e)
        }),
        (None, _) => {
            if listing {
                // fc.def: "The default for listing is the last 16 history items."
                let e = last_hist;
                let b = (e - 16 + 1).max(0);
                Ok((b, e))
            } else {
                // For editing it is the last history command.
                let e = last_hist;
                Ok((e, e))
            }
        }
    };
    let (mut histbeg, mut histend) = match resolved {
        Ok(pair) => pair,
        Err(SpecErr::NotFound) => {
            writeln!(stderr, "{diagnostic_prefix}fc: no command found")?;
            return Ok(FcResult::Status(EXECUTION_FAILURE));
        }
        Err(SpecErr::Invalid) => {
            writeln!(
                stderr,
                "{diagnostic_prefix}fc: history specification out of range"
            )?;
            return Ok(FcResult::Status(EXECUTION_FAILURE));
        }
    };

    // fc.def:395-399: "We don't throw an error for line specifications
    // out of range, per POSIX" — the plain -1 returned by fc_gethnum in
    // the sole-current-entry shape becomes index zero here, after the
    // sentinel checks above.
    if histbeg < 0 {
        histbeg = 0;
    }
    if histend < 0 {
        histend = 0;
    }
    let (mut histbeg, mut histend) = (histbeg as usize, histend as usize);

    // fc.def:403-421: when not listing and the current line was added,
    // "the fc command that caused the editing shall not be entered into
    // the history list" -- the last entry is deleted BEFORE the edited
    // text is produced, and a range that pointed at the deleted slot
    // backs off to the new last entry (hlist[last_hist] == 0 after the
    // delete). This is why `history -s X; fc -e :` edits an empty file
    // in a non-interactive shell: the -s entry is the deleted slot and
    // the range collapses onto the (empty) remainder (#1117).
    let mut drop_last_entry = false;
    if !listing && last_line_added && !entries.is_empty() {
        entries.pop();
        drop_last_entry = true;
        let mut beg = histbeg as i64;
        let mut end = histend as i64;
        let mut last = last_hist;
        // hlist[last_hist] == 0 once the slot at last_hist was deleted.
        if beg == end && end == last && last >= entries.len() as i64 {
            last -= 1;
            end -= 1;
            beg = end;
        }
        if last >= entries.len() as i64 || last < 0 {
            last -= 1;
        }
        if end >= last {
            end = last;
        } else if beg >= last {
            beg = last;
        }
        histbeg = beg.max(0) as usize;
        histend = end.max(0) as usize;
    }

    // fc.def: an inverted range swaps and forces reverse order.
    let mut rev = reverse;
    if histend < histbeg {
        std::mem::swap(&mut histbeg, &mut histend);
        rev = true;
    }

    // fc.def:476-483: a bare number (i + history_base), then when listing
    // a tab plus the continuation marker ("*" when the entry carries
    // multi-line histdata, else a space); posix mode prints a bare tab.
    let emit = |stdout: &mut O, history_num: usize, entry: &str| -> io::Result<()> {
        if numbering {
            write!(stdout, "{}", history_num)?;
        }
        if listing {
            if posix_mode {
                write!(stdout, "\t")?;
            } else {
                // histdata(i) is only set for interactive continuation
                // entries; script-recorded entries always print a space marker.
                write!(stdout, "\t ")?;
            }
        }
        writeln!(stdout, "{}", entry)
    };

    let indices: Vec<usize> = if rev {
        (histbeg..=histend).rev().collect()
    } else {
        (histbeg..=histend).collect()
    };
    if !listing {
        // fc.def: the edit path opens the range in the editor instead of
        // printing it.
        return Ok(FcResult::EditWith {
            editor,
            start: histbeg,
            end: histend,
            rev,
            drop_last_entry,
            delete_selection,
        });
    }

    for idx in indices {
        if idx >= count {
            continue; // fc.def: hlist[i] == 0 -> continue
        }
        emit(stdout, idx + history_base, &entries[idx])?;
    }

    Ok(FcResult::Status(EXECUTION_SUCCESS))
}

fn write_usage<E>(stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    writeln!(
        stderr,
        "fc: usage: fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]"
    )
}

fn write_help<O>(stdout: &mut O) -> io::Result<()>
where
    O: Write,
{
    writeln!(
        stdout,
        "fc: display or execute commands from the history list"
    )?;
    writeln!(stdout)?;
    writeln!(stdout, "Usage: fc [-e ename] [-lnr] [first] [last]")?;
    writeln!(stdout, "       fc -s [pat=rep ...] [command]")?;
    writeln!(stdout)?;
    writeln!(stdout, "Display or execute commands from the history list.")?;
    writeln!(stdout)?;
    writeln!(stdout, "Options:")?;
    writeln!(stdout, "  -e ename    Select which editor to use.")?;
    writeln!(stdout, "  -l          List lines instead of editing.")?;
    writeln!(stdout, "  -n          Omit line numbers when listing.")?;
    writeln!(stdout, "  -r          Reverse the order of the lines.")?;
    writeln!(
        stdout,
        "  -s          Re-execute command after substitution."
    )?;
    writeln!(stdout)?;
    writeln!(stdout, "FIRST and LAST can be numbers or strings.")?;
    writeln!(
        stdout,
        "Negative numbers count back from the most recent command."
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
