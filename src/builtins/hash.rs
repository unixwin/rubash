//! hash module.
//!
//! GNU Bash source ownership:
// - builtins/hash.def

use crate::executor::builtin_diag::{Diag, DiagKind, PrologParts};
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::BuiltinRow;
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;
const HASH_TABLE: &str = "__RUBASH_HASH_TABLE";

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

pub(crate) fn execute_with_io_and_functions<'a, W>(
    row: &'a BuiltinRow,
    args: &'a [String],
    env_vars: &mut VarTable,
    unhashable_names: &std::collections::HashSet<String>,
    diag: &mut Diag<'a>,
    stdout: &mut W,
    prolog: &PrologParts,
) -> io::Result<i32>
where
    W: Write,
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
            if unhashable_names.contains(name) {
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

pub(crate) fn set_hashed_path(env_vars: &mut VarTable, name: &str, path: &str) {
    // Keys and stored pathnames are folded (raw-char) forms: the
    // table is a name-consumption boundary (rubash#3076).
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let path = crate::executor::substitution_metadata::fold_literal_char_escapes(path);
    let mut table = hash_table(env_vars);
    table.insert(
        name.to_string(),
        (
            path.to_string(),
            0,
            next_hash_seq(&table),
            // `hash -p`-equivalent insert: BASH_CMDS[key]=value goes
            // through phash_insert(..., 0, 0) at variables.c:1739 —
            // check_dot is always 0 (rubash#3551).
            false,
        ),
    );
    store_hash_table(env_vars, &table);
    // BASH_CMDS[name]=value mirrors `hash -p value name`; keep the internal
    // lookup cache in sync so find_user_command(name) returns value.
    let cached_path = crate::executor::path::shell_path_to_windows(&path, env_vars);
    crate::executor::path::set_command_lookup_cache(&name, Some(cached_path), env_vars);
}

pub(crate) fn remove_hashed_path(env_vars: &mut VarTable, name: &str) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    table.remove(name.as_str());
    store_hash_table(env_vars, &table);
    // unset 'BASH_CMDS[name]' mirrors `hash -d name`; drop the internal cache
    // entry so the next lookup re-scans PATH.
    crate::executor::path::remove_command_lookup_cache(&name, env_vars);
}

/// GNU hashcmd.c:123-191 phash_search: the lookup every consumer of the
/// table performs — `type`, `command -v`, `hash -t`, and command
/// resolution alike. The stored path is served through the CHKDOT/RELPATH
/// arm: `./NAME` (or `./<stored path>`) wins whenever that dotted form is
/// executable (rubash#3551), and a stored `.`-leading path that resolves
/// to `.` itself unexecutably counts as not found (rubash#1361).
pub(crate) fn hashed_path<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> Option<String> {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let (path, _, _, chkdot) = hash_table(env_vars).remove(name.as_str())?;
    phash_search_serve(name.as_str(), &path, chkdot, env_vars)
}

pub(crate) fn hashed_entries<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    let mut entries: Vec<_> = hash_table(env_vars)
        .into_iter()
        .map(|(name, (path, _, _, _))| (name, path))
        .collect();
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries
}

/// Whether no command location is remembered.
pub(crate) fn hash_table_is_empty<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    env_vars.get(HASH_TABLE).is_none_or(String::is_empty)
}

/// GNU hashcmd.c:126 phash_search: the one read of a remembered
/// location, shared by every consumer GNU routes through it — command
/// execution (findcmd.c:365 search_for_command), `type`/`command -v`
/// (type.def:353 describe_command) and `hash -t` (hash.def:284
/// list_hashed_filename_targets). None means "not hashed" to every one
/// of them: no entry, or an entry phash_search refuses (see
/// [`phash_search_serve`]); the table entry itself is kept, as GNU
/// keeps it (rubash#3359).
pub(crate) fn phash_search<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> Option<String> {
    hashed_path(env_vars, name)
}

/// GNU hashcmd.c:146-191 — the CHKDOT/RELPATH arm of phash_search, shared
/// by [`hashed_path`] (exec/type resolution) and `hash -t`. When the
/// entry carries HASH_CHKDOT (a `.` PATH element preceded the recorded
/// hit, findcmd.c:416-426) or HASH_RELPATH (a relative stored spelling,
/// general.h:267), `tail` is the stored path for RELPATH else the command
/// name, and `./tail` is served whenever it is executable. Otherwise a
/// `.`-leading stored path resolving to `.` unexecutably is not found
/// (hashcmd.c:176-187 same_file); anything else keeps the stored path
/// verbatim.
fn phash_search_serve<S: BuildHasher>(
    name: &str,
    path: &str,
    chkdot: bool,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    use crate::executor::path::anchor_at_session_cwd;
    use std::path::PathBuf;
    let relpath = !(path.starts_with('/') || std::path::Path::new(path).is_absolute());
    if chkdot || relpath {
        let tail = if relpath { path } else { name };
        let dotted = if tail.starts_with("./") {
            tail.to_string()
        } else {
            format!("./{tail}")
        };
        // executable_file probes at the session cwd — the same anchoring
        // the PATH walk's own probes use (G-02).
        if crate::executor::path::is_executable_file(&anchor_at_session_cwd(
            PathBuf::from(&dotted),
            env_vars,
        )) {
            return Some(dotted);
        }
        // hashcmd.c:176-187: only when the dotted form is not executable
        // and the stored path starts with '.'.
        if path.starts_with('.') {
            if let Some((dir, _)) = path.rsplit_once('/') {
                let dir = if dir.is_empty() { "." } else { dir };
                let here = anchor_at_session_cwd(PathBuf::from("."), env_vars);
                let there = anchor_at_session_cwd(PathBuf::from(dir), env_vars);
                if same_file(&here, &there) {
                    return None;
                }
            }
        }
    }
    Some(path.to_string())
}

/// device+inode identity (hashcmd.c same_file); canonicalized-path
/// comparison is close enough for the directory-identity test here.
fn same_file(first: &std::path::Path, second: &std::path::Path) -> bool {
    match (std::fs::canonicalize(first), std::fs::canonicalize(second)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// GNU hashlib.c:208-222 hash_string — the FNV-1 variant
/// (`i += (i<<1)+(i<<4)+(i<<7)+(i<<8)+(i<<24); i ^= c`) — reduced to the
/// hashed_filenames bucket index by `& (FILENAME_HASH_BUCKETS-1)` =
/// `& 255` (hashcmd.h:24 + hashlib.c:51 HASH_BUCKET).
fn gnu_hash_bucket(name: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in name.bytes() {
        hash = hash.wrapping_add(
            (hash << 1)
                .wrapping_add(hash << 4)
                .wrapping_add(hash << 7)
                .wrapping_add(hash << 8)
                .wrapping_add(hash << 24),
        );
        hash ^= u32::from(byte);
    }
    hash & 255
}

/// The next bucket-chain position: hash_search inserts at the bucket head
/// (hashlib.c:267-269), so a later insert prints before earlier entries in
/// the same bucket — seq tracks insertion order for that LIFO sort.
fn next_hash_seq(table: &HashMap<String, (String, u32, u64, bool)>) -> u64 {
    table.values().map(|(_, _, seq, _)| *seq).max().unwrap_or(0) + 1
}

fn hash_table<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> HashMap<String, (String, u32, u64, bool)> {
    env_vars
        .get(HASH_TABLE)
        .map(|value| {
            value
                .split(DATA_DOLLAR)
                .filter_map(|entry| {
                    let (name, rest) = entry.split_once('=')?;
                    let (path, tail) = rest
                        .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
                        .unwrap_or((rest, "0"));
                    let (hits, tail) = tail
                        .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
                        .unwrap_or((tail, "0"));
                    let (seq, chkdot) = tail
                        .split_once(crate::executor::markers::HASH_ENV_FIELD_SEP)
                        .unwrap_or((tail, "0"));
                    Some((
                        name.to_string(),
                        (
                            path.to_string(),
                            hits.parse().unwrap_or(0),
                            seq.parse().unwrap_or(0),
                            chkdot == "1",
                        ),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn store_hash_table(env_vars: &mut VarTable, table: &HashMap<String, (String, u32, u64, bool)>) {
    env_vars.insert(
        HASH_TABLE.to_string(),
        table
            .iter()
            .map(|(name, (path, hits, seq, chkdot))| {
                format!(
                    "{name}={path}{s}{hits}{s}{seq}{s}{chk}",
                    s = crate::executor::markers::HASH_ENV_FIELD_SEP,
                    chk = u8::from(*chkdot)
                )
            })
            .collect::<Vec<_>>()
            .join(DATA_DOLLAR_STR),
    );
}

/// Empty the command hash table in this shell state (rubash#1551).
///
/// GNU variables.c:5819 registers an assignment function for PATH —
/// `{ "PATH", sv_path }` — and sv_path (variables.c:5919) is exactly
/// `phash_flush()` (hashcmd.c:57): ANY operation that binds a value to
/// PATH or unbinds it empties the whole remembered-location table,
/// even a same-value bind. Attribute-only operations (`export PATH`,
/// `readonly PATH`, `declare -p PATH`) never bind and do not flush.
/// Every bind funnel calls this next to its store, mirroring the
/// #1531 sv_locale funnel discipline: the executor assignment funnel
/// (plain, `+=`, temp-prefix, read/for/select/getopts binds), the
/// declare/typeset/local operand path, export/readonly value binds,
/// `unset`, and the temp-assignment / function-local restore paths
/// (a restore is a re-bind of the saved value in GNU's model).
/// Drop the remembered command hash table and clear the lookup cache.
/// Mirrors `hash -r` with no operands once `hashall` has been verified.
pub(crate) fn reset_command_hash_table(env_vars: &mut VarTable) {
    env_vars.remove(HASH_TABLE);
    // The internal lookup cache holds the same remembered locations,
    // so it must be dropped too or misses/hits stay stale.
    crate::executor::path::clear_command_lookup_cache(env_vars);
}

pub(crate) fn flush_command_hash_table(env_vars: &mut VarTable) {
    env_vars.remove(HASH_TABLE);
    // The process-global lookup cache mirrors this table in its
    // `hashed` map; both stores must die together or the next lookup
    // would serve the stale location the flush just forgot.
    crate::executor::path::flush_command_lookup_cache_hashed(env_vars);
}

/// GNU hashlib.c:254: a hash_search hit increments times_found — every
/// phash_search (`type`, `command -v`, exec resolution, `hash -t`) counts.
pub(crate) fn bump_hashed_path_hit(env_vars: &mut VarTable, name: &str) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    if let Some((_, hits, _, _)) = table.get_mut(name.as_str()) {
        *hits += 1;
        store_hash_table(env_vars, &table);
    }
}

/// GNU execute_cmd.c:5808 + findcmd.c:416-426: a `command -p` lookup
/// that finds a pathname inserts it into the hash table (CMDSRCH_HASH
/// is passed alongside CMDSRCH_STDPATH), overwriting any poisoned or
/// stale entry with times_found=1 — the -p walk never consulted the
/// table, so the insert is unconditional and the next plain lookup
/// serves the standard-path result (rubash#1648). The internal lookup
/// cache mirror is synced alongside, or the next plain lookup would
/// still serve the stale hashed entry it consults first.
pub(crate) fn record_standard_path_resolution(
    env_vars: &mut VarTable,
    name: &str,
    shell_path: &str,
) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    table.insert(
        name.to_string(),
        (
            shell_path.to_string(),
            1,
            next_hash_seq(&table),
            // The standard PATH (/usr/bin:/bin) never contains a `.`
            // element, so its find_user_command_in_path call leaves
            // dot_found_in_search at 0 for the phash_insert at
            // findcmd.c:416-426 (rubash#3551).
            false,
        ),
    );
    store_hash_table(env_vars, &table);
    let cached_path = crate::executor::path::shell_path_to_windows(shell_path, env_vars);
    crate::executor::path::set_command_lookup_cache(&name, Some(cached_path), env_vars);
}

/// GNU findcmd.c:365-426: a command resolution that hits hashed_filenames
/// bumps times_found (phash_search -> hashlib.c:254); one resolved through
/// PATH enters the table with times_found=1 (phash_insert found=1).
/// Called from the external-command dispatch once `find_user_command`
/// resolved `name` to `shell_path`.
pub(crate) fn record_command_resolution(env_vars: &mut VarTable, name: &str, shell_path: &str) {
    let name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let mut table = hash_table(env_vars);
    let fresh_seq = next_hash_seq(&table);
    let recorded = if let Some((stored, hits, seq, chkdot)) = table.get_mut(name.as_str()) {
        // GNU splits this: a phash_search hit bumps times_found and
        // keeps the entry's spelling (hashlib.c:254 via hashcmd.c:146),
        // while a PATH-walk resolution phash_insert REPLACES the entry
        // (findcmd.c:416-426). The resolution that just ran was a hash
        // hit only when the stored entry's own serve arm still produces
        // the path being recorded — a dead stored entry (e.g.
        // `hash -p ./gone NAME`, whose RELPATH serve reports not-found
        // after `.`-dir identity, rubash#3551) means the resolution fell
        // through to a walk and the walk's spelling replaces it.
        let serve_hit =
            phash_search_serve(name.as_str(), stored, *chkdot, env_vars).is_some_and(|served| {
                crate::executor::path::anchor_at_session_cwd(
                    std::path::PathBuf::from(&served),
                    env_vars,
                ) == crate::executor::path::anchor_at_session_cwd(
                    std::path::PathBuf::from(shell_path),
                    env_vars,
                )
            });
        if serve_hit {
            *hits += 1;
            stored.clone()
        } else {
            *stored = shell_path.to_string();
            *hits = 1;
            *seq = fresh_seq;
            *chkdot = crate::executor::path::dot_found_in_search(env_vars);
            shell_path.to_string()
        }
    } else {
        table.insert(
            name.to_string(),
            (
                shell_path.to_string(),
                1,
                fresh_seq,
                // phash_insert(found=1) carries the walk's
                // dot_found_in_search verdict (findcmd.c:416-426).
                crate::executor::path::dot_found_in_search(env_vars),
            ),
        );
        shell_path.to_string()
    };
    store_hash_table(env_vars, &table);
    // GNU search_for_command consults hashed_filenames FIRST on the
    // next lookup (findcmd.c:367-380) and shell_execve executes the
    // recorded string verbatim — the lookup mirror must serve the
    // same recorded spelling, or execution re-walks PATH under the
    // new cwd and a relative spelling (`./rel1/foo`) is lost after
    // `cd` (rubash#2696). record_standard_path_resolution syncs its
    // mirror entry for the same reason (rubash#1648).
    let cached_path = crate::executor::path::shell_path_to_windows(&recorded, env_vars);
    crate::executor::path::set_command_lookup_cache(&name, Some(cached_path), env_vars);
}
