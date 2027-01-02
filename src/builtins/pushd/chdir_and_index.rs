//! Directory-stack index resolution, `bindpwd`, and `popd` chdir helpers.

use crate::executor::builtin_diag::Diag;
use crate::executor::types::READONLY_VARS;
use crate::shell::var_table::VarTable;
use std::borrow::Cow;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};

/// Which display slot a `dirs ±N` word names, after GNU's
/// `get_dirstack_index` (pushd.def:600-627) — expressed in rubash's
/// display terms, where slot 0 is the cwd and the list holds the
/// display tail oldest-first, without the cwd.
pub(super) enum DirsIndex {
    /// `+0`, or `-offset`: the cwd itself (index_flag 1, desired 0).
    Cwd,
    /// A display slot (`+N` is N, `-N` is `len - 1 - N`, `+offset`
    /// and `-0` are the oldest entry, `len - 1`).
    Entry(usize),
    /// `N > offset`: `pushd_error` names the digits part `w`.
    OutOfRange,
}

/// GNU pushd.def:600-627 `get_dirstack_index (i, sign, &index_flag)`:
/// `+0` returns 0 with index_flag 1 (cwd); `-0` returns 0 with
/// index_flag 2 (list[0], the oldest); `ind == offset` returns 0
/// with the flag flipped (`+offset` is list[0], `-offset` is the
/// cwd); `0 <= ind <= offset` returns `offset - ind` for `+` and
/// `ind` for `-`; anything else returns -1 (out of range). `len` is
/// the display length (`offset + 1`).
pub(super) fn dirs_display_index(digits: i64, plus: bool, len: usize) -> DirsIndex {
    let offset = len as i64 - 1;
    if digits == 0 && plus {
        return DirsIndex::Cwd;
    }
    if digits == offset {
        return if plus {
            DirsIndex::Entry(len - 1)
        } else {
            DirsIndex::Cwd
        };
    }
    if digits >= 0 && digits <= offset {
        if plus {
            DirsIndex::Entry(digits as usize)
        } else {
            DirsIndex::Entry((offset - digits) as usize)
        }
    } else {
        DirsIndex::OutOfRange
    }
}

/// GNU pushd_error (pushd.def:540-546): an out-of-range operand names
/// "directory stack empty" while the offset is 0 — rubash's stack
/// models the cwd as slot 0, so `len <= 1` — and sh_erange's
/// "<word>: directory stack index out of range" (builtins/common.c:252)
/// otherwise, echoing the offending ±N word itself: the option walks
/// hand the word to pushd_error (pushd.def:242 inline for pushd,
/// pushd.def:382/:414 via which_word for popd), never a trailing
/// option word. `dirs` hands the digits part `w` instead (the loop
/// assigns `w = word + 1` before calling it).
/// GNU pushd.def:540-546 `pushd_error`: "directory stack empty" when the
/// offset is 0, "`{word}`: directory stack index out of range" otherwise.
/// The builtin name is NOT in the body: `Diag::free` already renders
/// `{prolog}{row.name}: {body}` (D3), so repeating it here doubled the
/// name (`dirs: dirs: 4: ...` — caught by the E1 after-run, 2026-11-07).
pub(super) fn pushd_error(offset: usize, word: &str, diag: &mut Diag<'_>) {
    if offset == 0 {
        diag.free(format_args!("directory stack empty"));
    } else {
        diag.free(format_args!("{word}: directory stack index out of range"));
    }
}

fn set_var_in_place(env_vars: &mut VarTable, key: &str, value: &str) {
    if let Some(existing) = env_vars.get_mut(key) {
        existing.clear();
        existing.push_str(value);
    } else {
        env_vars.insert(key.to_string(), value.to_string());
    }
}

/// GNU cd.def:136-175 bindpwd: cd_builtin's post-chdir refresh binds OLDPWD
/// to the pre-cd $PWD and PWD to the new directory; a readonly variable fails
/// its bind with err_readonly's "VAR: readonly variable" (error.c:453-456,
/// reached from bind_variable, variables.c:3131-3136 — one diagnostic per
/// variable, OLDPWD first) and the failure surfaces as cd_builtin's
/// EXECUTION_FAILURE. pushd.def routes every cd through cd_builtin —
/// cd_to_string (pushd.def:562-574), change_to_temp (pushd.def:577-586) and
/// the Dir branch's direct call (pushd.def:301) — so popd/pushd inherit the
/// verdict: the chdir stands, the diagnostic names the readonly variable
/// under the invoking builtin's prolog, and the caller skips its stack
/// mutation. Returns true when any bind failed.
///
/// Stage-2 ④ Phase 2: the readonly diagnostics write through the
/// `Diag` sink (`Diag::sink`), NOT through `Diag::free` — they are
/// `err_readonly` lines (`{prefix}VAR: readonly variable`, error.c:453)
/// with no builtin name and a gnu_errfmt-aware prefix of their own.
pub(super) fn bindpwd_write(
    env_vars: &mut crate::shell::var_table::VarTable,
    old_pwd: &str,
    new_pwd: &str,
    diag: &mut Diag<'_>,
) -> bool {
    // GNU error.c:453 err_readonly (report_error family): the bare
    // `VAR: readonly variable` bind diagnostic honors gnu_errfmt
    // (rubash#1038), unlike the builtin_error lines sharing this file.
    // Every arm derives from the single argv[0] carrier chain
    // (builtins::prefix, rubash#2791): the old no-pair arm's literal
    // "bash: " discarded a present script/line arm and named every
    // renamed shell "bash".
    let oldpwd_ro = var_is_readonly(env_vars, "OLDPWD");
    let pwd_ro = var_is_readonly(env_vars, "PWD");
    if !oldpwd_ro && !pwd_ro {
        set_var_in_place(env_vars, "OLDPWD", old_pwd);
        set_var_in_place(env_vars, "PWD", new_pwd);
        return false;
    }
    let error_prefix = crate::builtins::prefix::readonly_error_prefix(
        &|key: &str| env_vars.get(key).cloned(),
        crate::builtins::shopt::option_enabled(env_vars, "gnu_errfmt"),
    );
    if oldpwd_ro {
        diag.sink()
            .write_str(&format!("{error_prefix}OLDPWD: readonly variable\n"));
    } else {
        set_var_in_place(env_vars, "OLDPWD", old_pwd);
    }
    if pwd_ro {
        diag.sink()
            .write_str(&format!("{error_prefix}PWD: readonly variable\n"));
    } else {
        set_var_in_place(env_vars, "PWD", new_pwd);
    }
    true
}

/// The same readonly-marker membership cd.rs reads for its own bindpwd mirror
/// (`__RUBASH_READONLY_VARS`, DATA_DOLLAR-separated names).
fn var_is_readonly(env_vars: &crate::shell::var_table::VarTable, name: &str) -> bool {
    env_vars.is_marked(READONLY_VARS, name)
}

fn native_path<'a, S: BuildHasher>(
    word: &'a str,
    env_vars: &std::collections::HashMap<String, String, S>,
) -> Cow<'a, Path> {
    if !cfg!(windows) && !crate::executor::path::shell_root_configured(env_vars) {
        Cow::Borrowed(Path::new(word))
    } else {
        Cow::Owned(crate::executor::path::shell_path_to_windows(word, env_vars))
    }
}

/// How the top-of-stack popd's inner cd (GNU cd_to_string) resolved.
pub(super) enum PopdChdir {
    /// The session cwd field moved to the target.
    Real,
    /// cd's Windows-host bridge (cd.rs logical_posix_test_dir): with no
    /// configured logical root, `/bin`-class POSIX names are not physical
    /// directories, so cd rewrites PWD and pins __RUBASH_PHYSICAL_PWD
    /// without a chdir — popd's inner cd inherits the same verdict.
    Bridged,
}

/// Probe a stack word the way the swap/rotation chdir would (GNU
/// pushd.def change_to_temp -> cd_to_string -> cd_builtin): map to
/// the native form, join the session cwd for relative words, and run
/// cd's probe (canonicalize + directory + search permission).
/// rubash#3788: the swap/rotation arms moved the session cwd field
/// unconditionally through physical_cwd_for — a stack entry that had
/// lost its search bit since being pushed still "moved" with rc 0,
/// while GNU's cd_to_string refuses it with EACCES.
pub(super) fn probe_stack_dir<S: BuildHasher>(
    word: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
) -> io::Result<PathBuf> {
    // cd.rs's Windows-host bridge, same predicate and match list as
    // logical_dir_exists / popd_chdir: on an unconfigured host the
    // POSIX system names have no physical directory, so the move
    // stands on the logical spelling without a probe.
    if cfg!(windows)
        && !crate::executor::path::shell_root_configured(env_vars)
        && matches!(word, "/" | "/bin" | "/etc" | "/tmp" | "/usr")
    {
        return Ok(physical_cwd_for(word, env_vars, cwd));
    }
    let native = native_path(word, env_vars);
    let joined: Cow<'_, Path> = if native.is_absolute() {
        native
    } else {
        Cow::Owned(cwd.join(&*native))
    };
    crate::executor::path::probe_directory_for_chdir(&joined)
}

/// G-02: the physical session-cwd value for a stack directory word
/// (the logical display form the stack and $PWD carry): map to the
/// native form, join the session cwd for relative words, canonicalize
/// — the same physical resolution cd's move probe performs.
pub(super) fn physical_cwd_for<S: BuildHasher>(
    word: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
) -> PathBuf {
    let native = native_path(word, env_vars);
    let joined: Cow<'_, Path> = if native.is_absolute() {
        native
    } else {
        Cow::Owned(cwd.join(&*native))
    };
    crate::executor::path::canonicalize_native(&joined).unwrap_or_else(|_| joined.into_owned())
}

/// The top-of-stack popd chdir, GNU cd_to_string (pushd.def:559-572): a
/// cd_builtin call with the raw stack word. Returns None when the chdir
/// failed (diagnostic already printed).
pub(super) fn popd_chdir(
    target: &str,
    env_vars: &mut VarTable,
    cwd: &mut PathBuf,
    diag: &mut Diag<'_>,
) -> io::Result<Option<PopdChdir>> {
    if target.is_empty() {
        // cd.def:331-336 judges an operand that expanded to "" before any
        // path work; through cd_to_string the prolog names popd.
        diag.free(format_args!("null directory"));
        return Ok(None);
    }
    // cd.rs's Windows-host bridge, same predicate and same match list: on an
    // unconfigured host the POSIX system names have no physical directory,
    // and cd reports success by rewriting the logical state only.
    if cfg!(windows)
        && !crate::executor::path::shell_root_configured(env_vars)
        && matches!(target, "/" | "/bin" | "/etc" | "/tmp" | "/usr")
    {
        return Ok(Some(PopdChdir::Bridged));
    }
    let native = native_path(target, env_vars);
    // G-02: the chdir is a session cwd field move, probed the way cd
    // probes (canonicalize carries chdir's error codes; a plain file
    // canonicalizes fine but is ENOTDIR to chdir). Raw stack words can
    // be relative (`pushd -n ./sub` stores them verbatim) — they anchor
    // at the session cwd.
    let joined: Cow<'_, Path> = if native.is_absolute() {
        native
    } else {
        Cow::Owned(cwd.join(&*native))
    };
    // rubash#3788: the probe is the chdir verdict itself — see
    // executor::path::probe_directory_for_chdir. A stack word without
    // the search bit fails GNU's cd_to_string with EACCES.
    match crate::executor::path::probe_directory_for_chdir(&joined) {
        Ok(next_cwd) => {
            *cwd = next_cwd;
            Ok(Some(PopdChdir::Real))
        }
        Err(error) => {
            // cd.def:427: builtin_error("%s: %s", dirname, strerror(e)) reports
            // the stored word, not the Windows-mapped path.
            diag.free(format_args!(
                "{target}: {}",
                crate::posix_errors::message(&error)
            ));
            Ok(None)
        }
    }
}
