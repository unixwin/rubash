//! hash module.
//!
//! GNU Bash source ownership:
// - builtins/hash.def

mod table;

pub(crate) use table::{
    bump_hashed_path_hit, flush_command_hash_table, hashed_entries, hashed_path, phash_search,
    record_command_resolution, record_standard_path_resolution, remove_hashed_path,
    reset_command_hash_table, set_hashed_path,
};
use table::{gnu_hash_bucket, hash_table, next_hash_seq, phash_search_serve, store_hash_table};

use crate::executor::builtin_diag::{Diag, DiagKind, PrologParts};
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::BuiltinRow;
use crate::shell::var_table::VarTable;
use std::io::{self, Write};

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

/// Same as [`execute_with_io_and_functions`], with the names GNU hash.def
/// never hashes — shell builtins and shell functions — supplied by the
/// executor: the bare builtin cannot see either set from the variable
/// table alone (rubash#1215).
///
/// Stage-2 ④ Phase 2: the option scan is the (table row + `BuiltinOpt` +
/// `Diag`) triple (`internal_getopt (list, "dlp:rt")`,
/// builtins/hash.def:95); every diagnostic speaks through `diag`.
/// GNU builtins/hash.def:86-90 — the hash prologue, shared by the
/// handler and the `--help` gate (rubash#3340): when hashing is
/// disabled (`set +h`), the entire `hash` builtin refuses with
/// "hash: hashing disabled" and returns failure, before any option
/// parsing. The gate replays this prologue before the long help, so
/// `set +h; hash --help` refuses with status 1 and prints no help.
/// Returns `true` when the builtin may proceed; when it returns
/// `false` the diagnostic is recorded in `diag` and the caller
/// flushes it and returns `EXECUTION_FAILURE`.
pub(crate) fn check_hashing_enabled(env_vars: &VarTable, diag: &mut Diag<'_>) -> bool {
    if !crate::builtins::set::shell_option_enabled(env_vars, "hashall") {
        diag.free(format_args!("hashing disabled"));
        return false;
    }
    true
}

pub(crate) fn execute_with_io_and_functions<'a, W, F>(
    row: &'a BuiltinRow,
    args: &'a [String],
    env_vars: &mut VarTable,
    is_unhashable: F,
    diag: &mut Diag<'a>,
    stdout: &mut W,
    prolog: &PrologParts,
) -> io::Result<i32>
where
    W: Write,
    F: Fn(&str) -> bool,
{
    if !check_hashing_enabled(env_vars, diag) {
        return Ok(EXECUTION_FAILURE);
    }

    let (delete, reset, pathname, translate, reusable, help, names) = {
        let mut opt = BuiltinOpt::new(row, args, diag, false);
        let mut delete = false;
        let mut reset = false;
        let mut pathname: Option<&str> = None;
        let mut translate = false;
        let mut reusable = false;
        let mut help = false;
        loop {
            match opt.next() {
                // GNU builtins/hash.def:107-109: `-r` only SETS
                // expunge_hash_table — option parsing continues and
                // any operands are processed AFTER the flush
                // (hash.def:150-151 phash_flush, then the name loop
                // rehashes each name). Returning here made
                // `hash -r name` silently delete just that entry
                // with rc 0; GNU clears the table, then rehashes
                // the name and reports `hash: name: not found`
                // (rc 1) when it does not resolve (rubash#1489).
                // The flush itself is applied below, after the
                // needarg/usage checks, so `hash -r ls` still
                // hashes `ls` and `hash -r -d` still reports the
                // -d needarg error (rubash#1382).
                OptEvent::Opt(b'r') => reset = true,
                OptEvent::Opt(b'd') => delete = true,
                OptEvent::Opt(b't') => translate = true,
                OptEvent::Opt(b'l') => reusable = true,
                // GNU: `-p` takes the rest of the word or the next
                // word as its pathname argument (bashgetopt.c).
                OptEvent::OptArg(b'p', value) => pathname = Some(value),
                OptEvent::Help => {
                    help = true;
                    break;
                }
                OptEvent::End => break,
                // The row's spec is `"dlp:rt"`: no other option
                // character (and no other argument-taking option)
                // can ever arrive.
                OptEvent::Opt(_) | OptEvent::OptArg(_, _) => {
                    unreachable!("hash spec is \"dlp:rt\"")
                }
            }
        }
        let names: Vec<&str> = opt.operands().iter().map(String::as_str).collect();
        (delete, reset, pathname, translate, reusable, help, names)
    };
    if help {
        crate::builtins::help::print_builtin_help(row.name, stdout)?;
        return Ok(EX_USAGE);
    }
    if diag.status() != 0 {
        diag.usage();
        return Ok(diag.status());
    }

    // GNU builtins/hash.def:124-128: hash -d/-t with no arguments reports
    // "hash: -d: option requires an argument" via sh_needarg — rc 1, NO
    // usage line (the diagnostic is reported, not errored, so the status
    // stays EXECUTION_FAILURE).
    if names.is_empty() && (delete || translate) {
        let opt = if delete { "-d" } else { "-t" };
        diag.report(DiagKind::NeedArg(opt.to_string()));
        return Ok(EXECUTION_FAILURE);
    }

    // GNU builtins/hash.def:131-135: `hash -p pathname` with no name is a
    // usage error (EX_USAGE), not a table print (rubash#1360) — and it
    // is reported BEFORE the -r expunge below (hash.def's checks precede
    // phash_flush), so the table survives a malformed `hash -r -p path`;
    // it also precedes the restricted-shell pathname checks, matching
    // hash_builtin's order (rubash#1382).
    if pathname.is_some() && names.is_empty() {
        diag.usage();
        return Ok(EX_USAGE);
    }

    // GNU builtins/hash.def:150-151: with expunge set, the whole table is
    // flushed before the name loop (and before -t target listing); with
    // no names at all the builtin then ends silently at rc 0 — the table
    // print above-all is skipped whenever expunge was requested
    // (rubash#1489; ordering cross-checked for rubash#1382).
    if reset {
        reset_command_hash_table(env_vars);
        if names.is_empty() {
            return Ok(EXECUTION_SUCCESS);
        }
    }

    let mut table = hash_table(env_vars);
    // GNU builtins/hash.def hash_builtin: list_targets is handled
    // before the pathname/delete/add name loop (and before the
    // restricted-shell pathname checks), so `hash -t -p /bin/ls n`
    // looks `n` up instead of inserting it, and `hash -d -t ls`
    // prints the target instead of deleting it (rubash#1382).
    if translate {
        let mut status = EXECUTION_SUCCESS;
        // GNU builtins/hash.def list_hashed_filename_targets: with several
        // names each line is prefixed with `name\t`.
        let multiple = names.len() > 1;
        for name in names {
            // GNU phash_search -> hash_search bumps times_found on a hit
            // (hashlib.c:254).
            if let Some((path, hits, seq, chkdot)) = table.get_mut(name) {
                *hits += 1;
                let (path, chkdot) = (path.clone(), *chkdot);
                let _ = (hits, seq);
                // GNU hashcmd.c:146-191 phash_search: the CHKDOT arm
                // serves `./NAME` when that form is executable (a `.`
                // element preceded the recorded hit, rubash#3551), and a
                // stored relative path prints `./`-prefixed the same way
                // — or reports not-found when it resolves to `.` itself
                // unexecutably (rubash#1361).
                match phash_search_serve(name, &path, chkdot, env_vars) {
                    Some(target) => {
                        // rubash#4677: flush pending diagnostics before writing
                        // the next translated path so merged streams (`2>&1`)
                        // preserve operand order (cf. rubash#3408).
                        diag.flush_with(|| prolog.build(env_vars));
                        // niubash#993 S7: Git Bash/MSYS never shows the
                        // .exe probe suffix — same display rule as the
                        // describe faces.
                        let target = crate::executor::path::drop_exe_probe_suffix(name, target);
                        let target = if crate::executor::ansic_shouldquote(&target) {
                            crate::executor::ansic_quote(&target)
                        } else {
                            target
                        };
                        if reusable {
                            writeln!(stdout, "builtin hash -p {target} {name}")?;
                        } else {
                            if multiple {
                                write!(stdout, "{name}\t")?;
                            }
                            writeln!(stdout, "{target}")?;
                        }
                    }
                    None => {
                        diag.free(format_args!("{name}: not found"));
                        status = EXECUTION_FAILURE;
                    }
                }
            } else {
                diag.free(format_args!("{name}: not found"));
                status = EXECUTION_FAILURE;
            }
        }
        store_hash_table(env_vars, &table);
        return Ok(status);
    }

    if let Some(pathname) = pathname {
        // The pathname operand names a real file: fold a stored E400
        // pair to the raw char for the probes, the stored value, and
        // every diagnostic below (rubash#3076).
        let folded_pathname =
            crate::executor::substitution_metadata::fold_literal_char_escapes(pathname);
        let pathname = folded_pathname.as_str();
        // GNU builtins/hash.def:156-176: in a restricted shell `hash -p`
        // refuses an absolute pathname (sh_restricted -> "hash: <path>:
        // restricted") and requires a relative one to resolve through $PATH
        // (sh_notfound -> "hash: <name>: not found"); both fail the builtin.
        if crate::builtins::set::shell_option_enabled(env_vars, "restricted") {
            if pathname.contains('/') || pathname.contains('\\') {
                diag.free(format_args!("{pathname}: restricted"));
                return Ok(EXECUTION_FAILURE);
            }
            if crate::executor::path::find_user_command(pathname, env_vars).is_none() {
                diag.free(format_args!("{pathname}: not found"));
                return Ok(EXECUTION_FAILURE);
            }
        }
        // (The no-name usage check for `-p` now lives above, before the
        // expunge flush, in hash_builtin's order — rubash#1382. The
        // directory check itself lives in the insert loop below:
        // GNU tests file_isdir(pathname) per name, after the
        // absolute_program skip — rubash#1360.)
        // GNU builtins/hash.def:190-196: with `-p`, every name is inserted
        // via phash_insert; a name containing '/' is silently skipped
        // (absolute_program → continue), never stored (rubash#1360 #1362).
        // GNU hash.def `hash -p PATH NAME`: phash_insert(name, pathname)
        // makes subsequent lookups of `name` return `pathname` without a
        // PATH scan. Mirror that in the in-memory lookup cache so
        // find_user_command(name) returns the same path external_inner
        // would execute. Convert through shell_path_to_windows so the
        // cached PathBuf matches the Windows-native form produced by
        // find_user_command_uncached.
        // GNU builtins/hash.def hash_builtin name loop: with a pathname,
        // file_isdir(pathname) is tested per name (after the slash skip):
        // a directory pathname reports "<pathname>: Is a directory",
        // sets failure and stores nothing for that name — for ANY
        // directory, not just "/" (rubash#1360).
        let mut status = EXECUTION_SUCCESS;
        for name in &names {
            // Table keys are folded names (rubash#3076).
            let folded_name =
                crate::executor::substitution_metadata::fold_literal_char_escapes(name);
            let name = folded_name.as_str();
            if name.contains('/') {
                continue;
            }
            if std::path::Path::new(pathname).is_dir() {
                diag.free(format_args!("{pathname}: Is a directory"));
                status = EXECUTION_FAILURE;
                continue;
            }
            table.insert(
                (*name).to_string(),
                (
                    pathname.to_string(),
                    0,
                    next_hash_seq(&table),
                    // GNU hash.def:195 `hash -p` passes a literal 0 for
                    // check_dot — user-pinned paths never carry the
                    // walk's dot-element verdict (rubash#3551).
                    false,
                ),
            );
            let cached_path = crate::executor::path::shell_path_to_windows(pathname, env_vars);
            crate::executor::path::set_command_lookup_cache(name, Some(cached_path), env_vars);
        }
        store_hash_table(env_vars, &table);
        return Ok(status);
    }

    if delete {
        let mut status = EXECUTION_SUCCESS;
        for name in names {
            // Table keys are folded names (rubash#3076).
            let folded_name =
                crate::executor::substitution_metadata::fold_literal_char_escapes(name);
            let name = folded_name.as_str();
            // GNU builtins/hash.def hash_builtin name loop: the
            // absolute_program(w) → continue check is the loop's first
            // statement, ahead of the delete branch — a slash name is
            // silently skipped by `hash -d` too, never reported and never
            // removed (rubash#1362 delete facet).
            if name.contains('/') {
                continue;
            }
            if table.remove(name).is_none() {
                diag.free(format_args!("{name}: not found"));
                status = EXECUTION_FAILURE;
            } else {
                // GNU hash.def `hash -d NAME`: phash_remove(w) drops the entry
                // from the hash table. The internal lookup cache holds the
                // same information and must be invalidated in lockstep or the
                // next `find_user_command(name)` returns the stale path.
                crate::executor::path::remove_command_lookup_cache(name, env_vars);
            }
        }
        store_hash_table(env_vars, &table);
        return Ok(status);
    }

    // GNU builtins/hash.def:138-146: the table print happens only when no
    // names were given (`list == 0`) and the table was not just expunged;
    // `-l` with names goes through the name loop above (rubash#1368).
    if names.is_empty() {
        if !table.is_empty() {
            if !reusable {
                writeln!(stdout, "hits\tcommand")?;
                // GNU hash.def print_hashed_commands -> hash_walk iterates
                // bucket_array in index order (hashlib.c:397-415), each
                // bucket's chain newest-first (hash_search inserts at the
                // head, hashlib.c:267-269). The bucket is
                // hash_string(name) & (FILENAME_HASH_BUCKETS-1) = &255
                // (hashcmd.h:24), and `hits` is times_found — a real
                // counter that stays 0 for -p/BASH_CMDS inserts.
                let mut entries: Vec<_> = table.into_iter().collect();
                entries.sort_by(|left, right| {
                    gnu_hash_bucket(&left.0)
                        .cmp(&gnu_hash_bucket(&right.0))
                        .then(right.1 .2.cmp(&left.1 .2))
                });
                for (name, (path, hits, _, _)) in entries {
                    let path = crate::executor::path::drop_exe_probe_suffix(&name, path);
                    writeln!(stdout, "{hits:4}\t{path}")?;
                }
                return Ok(EXECUTION_SUCCESS);
            }
            // GNU print_hashed_commands walks the same bucket order for
            // the portable (-l) form (hash_walk over bucket_array); the
            // raw HashMap order is process-random and scrambles the
            // listing (rubash#1382, whose repro diffs `hash -l` output
            // for the two entries `n` and `-l`).
            let mut entries: Vec<_> = table.into_iter().collect();
            entries.sort_by(|left, right| {
                gnu_hash_bucket(&left.0)
                    .cmp(&gnu_hash_bucket(&right.0))
                    .then(right.1 .2.cmp(&left.1 .2))
            });
            for (name, (path, _, _, _)) in entries {
                let path = crate::executor::path::drop_exe_probe_suffix(&name, path);
                writeln!(stdout, "builtin hash -p {path} {name}")?;
            }
            return Ok(EXECUTION_SUCCESS);
        }
        // GNU builtins/hash.def:141-144: the empty-table message prints
        // only for the plain form — with -l (list_portably) it is
        // suppressed once shell_compatibility_level > 50 (bash 5.3 runs
        // at 51), so `hash -l` on an empty table is silent (rubash#1052);
        // it is likewise suppressed in posix mode, where an empty table
        // prints nothing (bash posix-mode notes; rubash#1054).
        if !reusable && !crate::builtins::set::shell_option_enabled(env_vars, "posix") {
            writeln!(stdout, "hash: hash table empty")?;
        }
        return Ok(EXECUTION_SUCCESS);
    }

    // GNU hash.def bare-name form: `hash NAME...` re-resolves each NAME
    // against PATH and re-inserts the result. The flow is phash_remove(name)
    // + find_user_command(name) + phash_insert(name, path); a name that does
    // not resolve reports "hash: NAME: not found" and sets failure.
    if !names.is_empty() {
        let mut status = EXECUTION_SUCCESS;
        for name in names {
            // Table keys are folded names (rubash#3076).
            let folded_name =
                crate::executor::substitution_metadata::fold_literal_char_escapes(name);
            let name = folded_name.as_str();
            // GNU builtins/hash.def:192-193: absolute_program(w) → continue.
            // A name containing '/' is never hashed and never reported
            // (rubash#1362); general.c:864 defines it as containing a slash.
            if name.contains('/') {
                continue;
            }
            // GNU builtins/hash.def hash_builtin: a name that resolves to
            // a shell builtin or a shell function is skipped silently —
            // builtins and functions are never hashed, so `hash echo`
            // succeeds with no entry created and `hash -t echo` afterwards
            // reports not found (rubash#1215). Reserved words are NOT
            // skipped: GNU reports `hash: if: not found` for them, which
            // the PATH search below produces naturally.
            if is_unhashable(name) {
                continue;
            }
            // Drop any stale remembered location so the PATH scan is
            // authoritative.
            crate::executor::path::remove_command_lookup_cache(name, env_vars);
            match crate::executor::path::find_user_command(name, env_vars) {
                Some(path) => {
                    // GNU hash.def:214-230 add_hashed_command: the lookup
                    // result is stored only when executable_file
                    // (full_path) holds (findcmd.c:214-223: FS_EXECABLE
                    // and not a directory). The PATH walk is
                    // FS_EXEC_PREFERRED, so a non-executable hit is the
                    // file_to_lose_on fallback — correct for execution
                    // (the exec then fails EACCES) and for the lenient
                    // faces, but not for hashing: a non-executable file
                    // is not stored and the builtin reports not found
                    // (rubash#3825).
                    if !crate::executor::path::is_executable_file(&path) {
                        table.remove(name);
                        diag.free(format_args!("{name}: not found"));
                        status = EXECUTION_FAILURE;
                        continue;
                    }
                    // GNU hash.def:213-225 add_hashed_command:
                    // phash_insert(w, find_user_command(w), ...) stores the
                    // search's as-written join (`./mycmd` for a `.` PATH
                    // element), exactly what an execution records
                    // (rubash#2696) — not the session-anchored path, which
                    // hid the RELPATH re-validation from every later read
                    // (rubash#3359). The mirror carries the same spelling so
                    // the next lookup consults the table first. The PATH
                    // walk just ran, so its dot-element verdict is in the
                    // dot_found_in_search side channel (findcmd.c:416-426
                    // phash_insert writes HASH_CHKDOT, rubash#3551).
                    let recorded =
                        crate::executor::path::recorded_resolution_spelling(name, &path, env_vars);
                    table.insert(
                        name.to_string(),
                        (
                            recorded.clone(),
                            0,
                            next_hash_seq(&table),
                            crate::executor::path::dot_found_in_search(env_vars),
                        ),
                    );
                    let cached_path =
                        crate::executor::path::shell_path_to_windows(&recorded, env_vars);
                    crate::executor::path::set_command_lookup_cache(
                        name,
                        Some(cached_path),
                        env_vars,
                    );
                }
                None => {
                    table.remove(name);
                    diag.free(format_args!("{name}: not found"));
                    status = EXECUTION_FAILURE;
                }
            }
        }
        store_hash_table(env_vars, &table);
        return Ok(status);
    }

    Ok(EXECUTION_SUCCESS)
}
