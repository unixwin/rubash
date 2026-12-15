//! `cd` builtin.
//!
//! GNU Bash source ownership:
//! - builtins/cd.def (`cd_builtin`)

use std::collections::HashMap;
use std::hash::BuildHasher;

// `paths` is crate-visible so the directory-stack accessors can consume
// the ONE validated logical cwd (paths::validated_logical_pwd — the
// cd.def:610 validation, rubash#2143) for their synthesized element 0
// instead of trusting a possibly-forged $PWD (rubash#2408).
pub(crate) mod paths;

use super::diagnostic::{diagnostic_prefix, readonly_error_prefix};
use crate::builtins::pushd::{load_stack, save_stack, DIR_STACK};
use crate::expand::tilde::tilde::expand_tilde_segment;

use paths::{
    cd_filesystem_path, current_logical_pwd, filesystem_path_for_display,
    logical_canon_erased_components_exist, logical_destination_display, logical_pwd_var_display,
    set_shell_env, shell_display_path, shell_pwd_display_path, shell_var,
    starts_with_dot_component, validated_logical_pwd,
};
use std::env;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

// The diagnostic prefixes are the shared builders in
// super::diagnostic (GNU builtins/common.c:83-94 builtin_error_prolog
// and the error.c:453 err_readonly twin), which name the frame's
// definition file (rubash#3035).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Logical,
    Physical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrintPath {
    Never,
    CdPath,
    Always,
}

#[derive(Debug, Clone)]
struct Target {
    path: PathBuf,
    display: Option<PathBuf>,
    print: PrintPath,
    /// rubash#3372: the operand carried pre-fold byte transport, so
    /// `path` is the raw-byte spelling (unix; `cd_filesystem_path`
    /// ignores the spelling off unix). The logical-mode probe must
    /// join THAT onto the logical base — GNU change_to_directory's
    /// make_absolute hands chdir the operand's verbatim bytes —
    /// not the folded display's UTF-8 re-encoding, which names the
    /// genuine-char sibling.
    byte_spelling: bool,
}

/// Execute `cd` with arguments after the command name.
///
/// Standalone entry (no session): the move lands in a throwaway cwd
/// slot seeded from the process cwd. Session callers must use
/// [`execute_with_io`] with the ShellState cwd slot so the move
/// persists in the session (G-02: the process cwd is not session
/// state).
pub fn execute(
    args: &[String],
    env_vars: &mut crate::shell::var_table::VarTable,
) -> io::Result<i32> {
    let mut stdout = crate::executor::WriteFileStdout;
    let mut stderr = crate::executor::WriteFileStderr;
    let mut cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    // Standalone entry (no session): a one-shot process is a fresh
    // shell, so its logical cwd is the set_pwd adoption of the
    // inherited $PWD (variables.c:907), or the process cwd itself.
    let mut logical_cwd = crate::builtins::pwd::adopted_logical_pwd(env_vars, &cwd)
        .or_else(|| Some(shell_pwd_display_path(&shell_display_path(&cwd))));
    execute_with_io(
        args.iter().map(String::as_str),
        env_vars,
        &mut cwd,
        None,
        &mut logical_cwd,
        &mut stdout,
        &mut stderr,
    )
}

/// rubash#3268: the executor's cwd-anchor route for cd's verbatim
/// fallback, lent by the session call sites. GNU change_to_directory
/// (builtins/cd.def:522) falls back to chdir'ing the operand VERBATIM
/// when the canonicalized chdir fails — a walk relative to the
/// process cwd INODE, which stays valid after the directory is
/// unlinked. Under G-02 the session's inode handle is the cwd anchor;
/// the resolver answers Some(Ok(physical path)) when the operand
/// names a directory from that inode, Some(Err) with the kernel's
/// verdict when the anchor applied but the walk failed, and None
/// when the anchor does not apply (live cwd, no anchor, non-Unix) —
/// the probe's own error then stands, exactly as before.
pub(crate) type CwdAnchorResolver<'a> = &'a dyn Fn(&Path) -> Option<io::Result<PathBuf>>;

/// Outcome of running the `cd` builtin.
///
/// `path_adopting_move` is `true` when `change_to_directory`
/// (`builtins/cd.def:522`) successfully `chdir`ed through a namespace path
/// resolution, so the session may adopt the inode that path names now — even
/// if `bindpwd` subsequently failed on a readonly `PWD`/`OLDPWD` or the new
/// path string equals the previous `cwd` (a directory deleted and recreated
/// at the same path). It is `false` when the EFFECTIVE chdir operand is a
/// relative dot-only spelling: that chdir re-selects the current cwd inode
/// itself rather than re-entering it by path. Physical mode always uses the
/// verbatim operand
/// (`builtins/cd.def:600` `chdir (nolinks ? newdir : tdir)`); in logical mode
/// the same inode-preserving form is the canon-failed verbatim fallback, or a
/// poisoned entry whose NULL `the_current_working_directory` makes
/// `make_absolute` return the relative operand unchanged (`general.c:885-902`).
pub(crate) struct CdOutcome {
    pub(crate) status: i32,
    pub(crate) path_adopting_move: bool,
}

pub(crate) fn execute_with_io<'a, I, W, E>(
    args: I,
    env_vars: &mut crate::shell::var_table::VarTable,
    cwd: &mut PathBuf,
    anchor_resolver: Option<CwdAnchorResolver<'_>>,
    logical_cwd: &mut Option<String>,
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
    E: Write,
{
    execute_with_io_outcome(
        args,
        env_vars,
        cwd,
        anchor_resolver,
        logical_cwd,
        stdout,
        stderr,
    )
    .map(|outcome| outcome.status)
}

pub(crate) fn execute_with_io_outcome<'a, I, W, E>(
    args: I,
    env_vars: &mut crate::shell::var_table::VarTable,
    cwd: &mut PathBuf,
    anchor_resolver: Option<CwdAnchorResolver<'_>>,
    logical_cwd: &mut Option<String>,
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<CdOutcome>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
    E: Write,
{
    let args: Vec<&str> = args.into_iter().collect();
    let (mode, first_operand) = match parse_options(&args, env_vars, stderr)? {
        Ok(parsed) => parsed,
        Err(status) => {
            return Ok(CdOutcome {
                status,
                path_adopting_move: false,
            })
        }
    };

    if args.len().saturating_sub(first_operand) > 1 {
        writeln!(
            stderr,
            "{}cd: too many arguments",
            diagnostic_prefix(env_vars)
        )?;
        // GNU builtins/cd.def:329-330: the too-many-arguments refusal is
        // `builtin_error` + `return (EX_USAGE)` — status 2. An earlier
        // pass of this fix recorded EXECUTION_FAILURE (1) from a mis-read
        // probe; the bash 5.3.0 source AND a direct probe of the
        // 5.3.0(1)-release binary both give 2 (`bash -c 'cd a b'` exits
        // 2, 2026-10-18). The diagnostic itself was being dropped by the
        // executor's buffered-stdout flush (printf_path_builtins.rs),
        // fixed there.
        return Ok(CdOutcome {
            status: EX_USAGE,
            path_adopting_move: false,
        });
    }

    let Some(target) = resolve_target(args.get(first_operand).copied(), env_vars, cwd, stderr)?
    else {
        return Ok(CdOutcome {
            status: EXECUTION_FAILURE,
            path_adopting_move: false,
        });
    };

    // GNU builtins/cd.def (cd_builtin error tail): when every attempt
    // has failed, the diagnostic names `dirname` — the operand as given.
    // resolve_target's $HOME/$OLDPWD substitutions already rewrote it,
    // exactly as cd.def reassigns dirname for those two cases; the
    // CDPATH and cdable_vars attempts below work on candidates (temp)
    // and never reassign it — only the errno comes from the last
    // attempt. Keep the operand's display name aside before the
    // candidate substitutions replace it (rubash#2221: the substituted
    // target's display leaked into the error tail, so a failed
    // cdable_vars lookup reported the variable's VALUE, where GNU
    // reports the operand).
    let dirname_display = target.display.clone();
    let (cdpath_found, cdpath_attempts) = resolve_cdpath(&target, env_vars, cwd);
    let cdpath_hit = cdpath_found.is_some();
    let target = cdpath_found.unwrap_or(target);
    let cdable_found = resolve_cdable_vars(&target, env_vars, cwd);
    let cdable_substituted = cdable_found.is_some();
    let target = cdable_found.unwrap_or(target);

    // rubash#3574: GNU builtins/cd.def:529-534 change_to_directory —
    // when the_current_working_directory is NULL, the entry
    // re-derives through get_working_directory ("chdir")
    // (builtins/common.c:592-624): a failing getcwd prints
    // `chdir: error retrieving current directory: ...` and the move
    // proceeds; a succeeding one silently restores the cached value,
    // which then bases make_absolute. The session's logical cache is
    // poisoned exactly when logical_cwd is None
    // (pwd_loop_builtins rubash#3349: a failed physical pwd
    // resolution clears it, mirroring resetpwd cd.def:183-191).
    // The session cwd field is this port's getcwd truth (G-02), so
    // canonicalize is the gate. The entry fires once per
    // change_to_directory call — the CDPATH candidates in order,
    // then the plain operand, then the cdable_vars value (oracle:
    // 1 failed CDPATH unit + hit = 2 lines; 2 failed units + plain
    // fail = 3; cdable_vars success = plain + cdable_vars = 2) — so
    // the count is the attempts the stages above performed or stand
    // for. The early returns above (bad options, too many arguments,
    // unset HOME/OLDPWD, null directory) never reach
    // change_to_directory, so they owe no line (oracle p8/p9).
    let entry_poisoned = logical_cwd.is_none();
    if entry_poisoned {
        // Attempts owed: the CDPATH candidates probed; a hit ends
        // the sequence there (cd.def:371-388 returns after the
        // successful candidate), otherwise the plain operand's
        // attempt, plus the cdable_vars attempt when its value was
        // substituted (cd.def:397-405 — reached only after the plain
        // attempt failed).
        let chdir_attempts = if cdpath_hit {
            cdpath_attempts
        } else {
            cdpath_attempts + 1 + usize::from(cdable_substituted)
        };
        match cwd.canonicalize() {
            Ok(physical) => {
                // Re-derivation succeeded: GNU leaves
                // the_current_working_directory set to the getcwd
                // spelling (a directory recreated at the path after
                // the poison), so restore the stored logical cwd —
                // the make_absolute base below is the physical
                // spelling, as in GNU.
                *logical_cwd = Some(shell_pwd_display_path(&physical.to_string_lossy()));
            }
            Err(error) => {
                for _ in 0..chdir_attempts {
                    writeln!(
                        stderr,
                        "chdir: error retrieving current directory: getcwd: \
                         cannot access parent directories: {}",
                        crate::posix_errors::message(&error)
                    )?;
                }
            }
        }
    }

    // OLDPWD records the RAW old $PWD variable (bindpwd, cd.def:136:
    // get_string_value("PWD") — a forged variable lands there verbatim),
    // but the logical destination is built from the VALIDATED logical
    // cwd (change_to_directory's the_current_working_directory base,
    // rubash#2143): the two reads are deliberately different values
    // once a user assignment has desynchronized $PWD.
    let old_pwd = current_logical_pwd(env_vars, cwd);
    // GNU change_to_directory builds the destination from
    // the_current_working_directory — the shell's stored logical cwd
    // (builtins/common.c:589) — never from the $PWD variable, which a
    // user assignment can desynchronize. The session stores that
    // value in `logical_cwd`; when it still names the session cwd it
    // is the base. Otherwise (a mover outside the cd family, e.g.
    // pushd, changed the cwd without maintaining it) fall back to the
    // derived validated value (rubash#2143).
    //
    // rubash#3335: in a DELETED cwd the stored value cannot be
    // disproven — canonicalize fails for every spelling there, so
    // both the names-cwd check and the validated fallback collapse
    // onto the physical cwd and the logical spelling (a symlinked
    // entry, "$D/link") is lost. GNU never re-validates tcwd: it is
    // a stored string, and change_to_directory uses it as the
    // make_absolute base unconditionally. Trust the stored value
    // whenever the cwd itself no longer canonicalizes.
    let old_logical = match logical_cwd.as_deref() {
        Some(tcwd)
            if crate::builtins::pwd::logical_value_names_cwd(tcwd, cwd, env_vars)
                || cwd.canonicalize().is_err() =>
        {
            PathBuf::from(tcwd)
        }
        _ => validated_logical_pwd(env_vars, cwd),
    };
    if let Some(logical_dir) = logical_posix_test_dir(&target, env_vars) {
        // G-02: the bridge rewrites the logical state only — the session
        // cwd field stays where it was, exactly as the process cwd used
        // to stay put on this branch (the bridged names have no physical
        // directory to move to).
        // TODO(builtins/cd.def): This is a Windows-host bridge for the GNU
        // Bash upstream tests that use POSIX system directories. A complete
        // shell should keep logical and physical directory state separately.
        // GNU cd.def:136-175 bindpwd: check readonly for OLDPWD and PWD.
        let pwd_readonly = env_vars.is_marked(crate::executor::types::READONLY_VARS, "PWD");
        let oldpwd_readonly = env_vars.is_marked(crate::executor::types::READONLY_VARS, "OLDPWD");
        let mut failed = false;
        if oldpwd_readonly {
            writeln!(
                stderr,
                "{}OLDPWD: readonly variable",
                readonly_error_prefix(env_vars)
            )?;
            failed = true;
        } else {
            set_shell_env(env_vars, "OLDPWD", logical_pwd_var_display(&old_pwd));
        }
        if pwd_readonly {
            writeln!(
                stderr,
                "{}PWD: readonly variable",
                readonly_error_prefix(env_vars)
            )?;
            failed = true;
        } else {
            set_shell_env(env_vars, "PWD", shell_pwd_display_path(&logical_dir));
        }
        refresh_dirstack_top(env_vars, cwd, &shell_pwd_display_path(&logical_dir));
        *logical_cwd = Some(shell_pwd_display_path(&logical_dir));
        env_vars.insert("__RUBASH_PHYSICAL_PWD".to_string(), logical_dir.to_string());
        match target.print {
            PrintPath::Always | PrintPath::CdPath => writeln!(stdout, "{logical_dir}")?,
            PrintPath::Never => {}
        }
        if failed {
            return Ok(CdOutcome {
                status: EXECUTION_FAILURE,
                path_adopting_move: false,
            });
        }
        return Ok(CdOutcome {
            status: EXECUTION_SUCCESS,
            path_adopting_move: false,
        });
    }

    // G-02: the move itself is a session-state change, not a process
    // chdir (builtins/cd.def cd_builtin -> chdir moves the SHELL; here
    // the shell is the session). The probe goes through
    // canonicalize_native so the stored form is the getcwd form, not
    // canonicalize's extended-length verbatim form (unixwin/niubash#659),
    // and its failures carry the same OS error codes chdir reported
    // (ENOENT for a missing target, ENOTDIR through a file prefix).
    //
    // GNU builtins/cd.def change_to_directory: the operand is made
    // absolute against the_current_working_directory — the LOGICAL
    // value (make_absolute(newdir, tcwd)) — and in logical mode the
    // move target is sh_canonpath's TEXTUAL canonicalization of that
    // join (`.`/`..` processed on the logical spelling, symlinks NOT
    // resolved first); only -P uses sh_physpath (symlinks resolved
    // before `..`). Probing the physical join instead landed `cd ..`
    // from a symlinked directory in the physical parent while bindpwd
    // rebound $PWD by logical truncation, desyncing the landing spot
    // from `pwd -L`/`pwd -P` (rubash#2796). So the mode decides WHAT
    // is probed: logical mode probes the logical destination's
    // physical referent; physical mode probes the physical join, as
    // before.
    let target_display = target.display.as_deref().unwrap_or(&target.path);
    // The physical join (physical mode's probe, and logical mode's
    // verbatim fallback below).
    let native_target = if target.path.is_absolute() {
        target.path.clone()
    } else {
        cwd.join(&target.path)
    };
    // rubash#3788: the probe is the chdir verdict itself — canonicalize
    // + directory + the search-permission check on the target
    // (executor::path::probe_directory_for_chdir). canonicalize and
    // is_dir alone both succeed on a directory without the search bit
    // (path resolution needs search permission only on the PARENT
    // components), so the old probe reported success for a directory
    // the shell could never enter and cd/pushd bound PWD/DIRSTACK to
    // a move that never happened. GNU builtins/cd.def
    // change_to_directory performs a real chdir and refuses with
    // EACCES.
    let probe = |path: &Path| -> Result<PathBuf, io::Error> {
        crate::executor::path::probe_directory_for_chdir(path)
    };
    // A completed move: the session cwd field's new physical value,
    // the value bindpwd binds into $PWD (and the new stored logical
    // cwd), and — for GNU's canon-failed `cd .` in a deleted cwd —
    // the getcwd error whose diagnostic the move owes on stderr.
    struct Move {
        physical: PathBuf,
        pwd_value: String,
        stayed_deleted_dot: Option<io::Error>,
        /// Whether the effective chdir reached the destination through a
        /// namespace path. The one successful form for which this is false
        /// is a relative dot-only effective operand: `chdir(".")` (or its
        /// `./` spellings) re-selects the cwd inode itself, so refreshing
        /// the G-02 anchor by path would cross into a recreated ghost the
        /// real chdir never entered.
        path_adopting: bool,
    }
    // The GNU verbatim-chdir success shared by BOTH modes
    // (builtins/cd.def:522 change_to_directory): a dot-only operand
    // resolves through the cwd inode itself, so the move stands even
    // when the cwd is deleted; resetpwd's getcwd then fails (the
    // diagnostic), and the bound value is the uncanonicalized
    // make_absolute form — the LOGICAL base in -L, the PHYSICAL base
    // in -P (the stored value is already the physical spelling
    // there). -P tries the verbatim chdir FIRST (`chdir (nolinks ?
    // newdir : tdir)`), so the arm is checked before the anchor
    // fallback in both modes (rubash#3335: the -P form used to fall
    // through to the anchor and silently rebind the physical path
    // with no diagnostic).
    let deleted_dot_move = |base_display: String, error: io::Error| -> Result<Move, io::Error> {
        let cwd_error = cwd.canonicalize().err();
        if operand_is_dot_only(target_display) {
            if let Some(cwd_error) = cwd_error {
                let bind = format!("{base_display}/{}", target_display.to_string_lossy());
                return Ok(Move {
                    physical: cwd.clone(),
                    pwd_value: shell_pwd_display_path(&bind),
                    // rubash#3574: in the poisoned state GNU's
                    // make_absolute base is NULL, so the canon of a
                    // dot-only operand cannot fail on a deleted
                    // component and the verbatim chdir's resetpwd arm
                    // (the `cd:` line this field owes) never runs —
                    // the entry re-derivation's `chdir:` line above
                    // is the only diagnostic (oracle p5/p12).
                    stayed_deleted_dot: if entry_poisoned {
                        None
                    } else {
                        Some(cwd_error)
                    },
                    path_adopting: false,
                });
            }
        }
        Err(error)
    };
    let probed = match mode {
        Mode::Physical => match probe(&native_target) {
            Ok(physical) => Ok(Move {
                pwd_value: shell_pwd_display_path(&physical.to_string_lossy()),
                physical,
                stayed_deleted_dot: None,
                // Physical mode's chdir uses `newdir`, not the physical
                // canonicalization (`builtins/cd.def:600`): a dot-only
                // operand is resolved inside the current cwd inode even
                // when its old path spelling now names a recreated ghost.
                path_adopting: !operand_is_dot_only(target_display),
            }),
            Err(error) => deleted_dot_move(shell_pwd_display_path(&cwd.to_string_lossy()), error),
        },
        Mode::Logical => {
            let logical_dest_display = logical_destination_display(&old_logical, target_display);
            // rubash#3372: a byte-spelling operand probes the spelling
            // joined onto the logical base — the same operand bytes
            // GNU's make_absolute hands chdir — not the folded
            // display's UTF-8 re-encoding, which names the
            // genuine-char sibling directory.
            #[cfg(unix)]
            let logical_probe_path = if target.byte_spelling {
                paths::logical_destination(&old_logical, &target.path)
            } else {
                filesystem_path_for_display(&logical_dest_display, env_vars)
            };
            #[cfg(not(unix))]
            let logical_probe_path = filesystem_path_for_display(&logical_dest_display, env_vars);
            // The textual destination is only sh_canonpath's result
            // when canon itself succeeds, and canon carries an
            // existence half the text cannot show: with
            // PATH_CHECKEXISTS | PATH_CHECKDOTDOT
            // (lib/sh/pathcanon.c) every component erased by a later
            // `..` must still name an existing directory, or canon
            // returns NULL and change_to_directory adjudicates by the
            // verbatim chdir — the fallthrough arm below — instead of
            // the canonical form. So the canonical probe stands only
            // when every erased component checks out; on a canon
            // failure the verbatim arm is the whole adjudication,
            // exactly as in GNU (rubash#2796).
            let logical_probe =
                if logical_canon_erased_components_exist(&old_logical, target_display, env_vars) {
                    Some(probe(&logical_probe_path))
                } else {
                    None
                };
            match logical_probe {
                Some(Ok(physical)) => Ok(Move {
                    // GNU builtins/cd.def:136-175 bindpwd stores ONE
                    // canonical logical PWD string that `pwd` then
                    // echoes verbatim (pwd.def). Rubash's canonical
                    // form is the POSIX /<drive>/... spelling
                    // (rubash#537), so the value renders through
                    // shell_pwd_display_path.
                    pwd_value: shell_pwd_display_path(&logical_dest_display),
                    physical,
                    stayed_deleted_dot: None,
                    // With a stored logical base, GNU's make_absolute turns
                    // even `cd .` into an absolute spelling; when canon
                    // succeeds, chdir(tdir) re-enters that path and adopts
                    // the directory it names now (cd.def:535-542, 600). A
                    // poisoned entry is different: getcwd could not restore
                    // the_current_working_directory in the dead cwd, so
                    // make_absolute returns the relative operand unchanged
                    // (general.c:889-902). sh_canonpath then strips the dot
                    // components without an existence check
                    // (lib/sh/pathcanon.c:145-150, 193-207), and the
                    // successful chdir is still `chdir(".")` in the dead
                    // inode — not an adoption of the recreated path.
                    path_adopting: !(entry_poisoned && operand_is_dot_only(target_display)),
                }),
                _ => match probe(&native_target) {
                    // GNU's canon-failed fallback: chdir(newdir)
                    // verbatim succeeds, resetpwd re-reads the
                    // position with getcwd, and bindpwd binds that
                    // PHYSICAL value — the logical spelling is lost
                    // exactly as in GNU.
                    Ok(physical) => Ok(Move {
                        pwd_value: shell_pwd_display_path(&physical.to_string_lossy()),
                        physical,
                        stayed_deleted_dot: None,
                        // This is the verbatim-chdir fallback. A non-dot
                        // operand walks away from the current inode (and may
                        // legitimately re-enter a recreated sibling such as
                        // `../a`); a dot-only operand re-selects the inode.
                        path_adopting: !operand_is_dot_only(target_display),
                    }),
                    Err(error) => deleted_dot_move(logical_pwd_var_display(&old_logical), error),
                },
            }
        }
    };
    let Move {
        physical,
        pwd_value,
        stayed_deleted_dot,
        path_adopting,
    } = match probed {
        Ok(move_outcome) => move_outcome,
        Err(error) => {
            // rubash#3268: GNU's tail (builtins/cd.def
            // change_to_directory, POSIX step 9): when the
            // canonicalized chdir fails — and sh_canonpath's
            // PATH_CHECKEXISTS makes it fail whenever a component of
            // the joined spelling is gone, the deleted cwd itself
            // included — cd chdirs the operand VERBATIM, relative to
            // the cwd inode. Spend the anchor for that walk when the
            // executor lent a resolver and the operand is relative
            // (an absolute spelling keeps the string verdict: GNU's
            // verbatim chdir of it dies at the same dead component).
            // The anchor walk's own error is the verdict it reports —
            // it is the error GNU's verbatim chdir raises.
            let anchored = if target.path.is_absolute() {
                None
            } else {
                anchor_resolver.and_then(|resolve| resolve(&target.path))
            };
            match anchored {
                // The anchor walk landed: the move's physical
                // directory is the walked path, and the value bindpwd
                // binds is the physical form — the same binding the
                // verbatim-chdir fallback above produces, since the
                // anchor walk IS that chdir performed through the
                // cwd inode (review-3249 resolution R8: master's
                // anchor arm returned the bare path when `probed`
                // was a plain path result; with the ported Move
                // struct it must construct the whole move).
                Some(Ok(path)) => Move {
                    pwd_value: shell_pwd_display_path(&path.to_string_lossy()),
                    physical: path,
                    stayed_deleted_dot: None,
                    path_adopting: !operand_is_dot_only(target_display),
                },
                verdict => {
                    let error = match verdict {
                        Some(Err(anchor_error)) => anchor_error,
                        _ => error,
                    };
                    // GNU builtins/cd.def:427: builtin_error("%s: %s", printable_filename(dirname), strerror(e))
                    // reports the user-given path, not the Windows-converted path.
                    // general.c printable_filename: non-printing bytes render through
                    // ansic_quote ($'5\247@3\231+\306S8\237\242\352\263' in unicode3.sub).
                    // `dirname` here is the pre-substitution operand name kept in
                    // dirname_display (rubash#2221), not the attempted candidate.
                    let display_path = dirname_display
                        .as_deref()
                        .or(target.display.as_deref())
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_else(|| target.path.to_string_lossy().to_string());
                    let display_path = if crate::executor::ansic_shouldquote(&display_path) {
                        crate::executor::ansic_quote(&display_path)
                    } else {
                        display_path
                    };
                    writeln!(
                        stderr,
                        "{}cd: {}: {}",
                        diagnostic_prefix(env_vars),
                        display_path,
                        crate::posix_errors::message(&error)
                    )?;
                    stderr.flush()?;
                    return Ok(CdOutcome {
                        status: EXECUTION_FAILURE,
                        path_adopting_move: false,
                    });
                }
            }
        }
    };
    // The canon-failed `cd .` in a deleted cwd owes the getcwd
    // diagnostic (resetpwd("cd") -> get_working_directory, whose
    // caller name is the literal "cd", builtins/common.c:592) BEFORE
    // bindpwd binds the uncanonicalized value; the move itself
    // succeeds.
    if let Some(error) = &stayed_deleted_dot {
        writeln!(
            stderr,
            "cd: error retrieving current directory: getcwd: \
             cannot access parent directories: {}",
            crate::posix_errors::message(error)
        )?;
    }
    // The move stands from here on — as with chdir, a readonly-bind
    // failure below does not move the shell back (cd.def bindpwd runs
    // after the chdir). The stored logical cwd follows the bound
    // value: bindpwd binds $PWD from the_current_working_directory
    // (or its physical form under -P), so the two are one value here.
    *cwd = physical.clone();
    *logical_cwd = Some(pwd_value.clone());
    let new_pwd_display = match mode {
        Mode::Logical => logical_destination_display(&old_logical, target_display),
        Mode::Physical => shell_display_path(&physical),
    };
    // The move has committed (the session cwd field above), so the
    // directory stack's top slot follows it now — even when a readonly
    // bind below fails, since GNU's chdir stands in that case too.
    refresh_dirstack_top(env_vars, cwd, &pwd_value);
    // GNU builtins/cd.def:136-175 bindpwd: if PWD or OLDPWD is readonly,
    // bind_variable/setpwd fails and cd returns EXECUTION_FAILURE.
    // The error is emitted by err_readonly (error.c:455) via report_error,
    // which uses the error_prolog format: "shell: line N: VAR: readonly variable".
    let pwd_readonly = env_vars.is_marked(crate::executor::types::READONLY_VARS, "PWD");
    let oldpwd_readonly = env_vars.is_marked(crate::executor::types::READONLY_VARS, "OLDPWD");
    let mut failed = false;
    if oldpwd_readonly {
        writeln!(
            stderr,
            "{}OLDPWD: readonly variable",
            readonly_error_prefix(env_vars)
        )?;
        failed = true;
    } else {
        set_shell_env(env_vars, "OLDPWD", logical_pwd_var_display(&old_pwd));
    }
    if pwd_readonly {
        writeln!(
            stderr,
            "{}PWD: readonly variable",
            readonly_error_prefix(env_vars)
        )?;
        failed = true;
    } else {
        set_shell_env(env_vars, "PWD", pwd_value);
    }
    env_vars.remove("__RUBASH_PHYSICAL_PWD");

    match target.print {
        // GNU builtins/cd.def prints the operand VALUE verbatim for the
        // LCD_PRINTPATH/cdable_vars success cases: cd.def:397-400
        // `printf ("%s\n", temp)` where temp is get_string_value(dirname)
        // — the variable's raw string, `./` components included — and
        // cd.def:377-378 prints dirname, the raw $OLDPWD value for `cd -`.
        // Verified against WSL GNU 5.3.0: `v=$PWD/./real; cd v > f` puts
        // "..././real" in f on both paths.
        PrintPath::Always => {
            let verbatim = target
                .display
                .as_deref()
                .and_then(Path::to_str)
                .map(str::to_string)
                .unwrap_or_else(|| shell_pwd_display_path(&new_pwd_display));
            writeln!(stdout, "{verbatim}")?
        }
        // GNU builtins/cd.def:370 `path = no_symlinks ? temp :
        // the_current_working_directory`: under -P the announcement is
        // `temp` itself — the sh_makepath join of the CDPATH unit and the
        // operand, verbatim (a relative unit stays relative, `./` and
        // `..` components stay; rubash#3395) — never the resolved
        // physical directory (rubash#1329). Under -L it is the new
        // logical cwd, the canonical absolute destination.
        PrintPath::CdPath => {
            let found = target.display.as_deref().unwrap_or(&target.path);
            let announced = match mode {
                Mode::Physical => found.to_string_lossy().into_owned(),
                Mode::Logical => {
                    shell_pwd_display_path(&logical_destination_display(&old_logical, found))
                }
            };
            writeln!(stdout, "{announced}")?
        }
        _ => {}
    }

    let status = if failed {
        EXECUTION_FAILURE
    } else {
        EXECUTION_SUCCESS
    };

    Ok(CdOutcome {
        status,
        path_adopting_move: path_adopting,
    })
}

/// Keep the directory stack's top slot bound to the directory a cd
/// commit just moved to (rubash#2391).
///
/// GNU never stores the current directory in the stack list: the top
/// slot is the working directory itself, produced at every read face —
/// builtins/pushd.def:669 get_directory_stack appends
/// get_working_directory after the pushed entries, dirs_builtin prints
/// it first ("The first directory printed is always the current
/// working directory"), and variables.c:1619 get_dirstack rebuilds the
/// DIRSTACK array from get_directory_stack. rubash serializes the
/// stack with the cwd occupying slot 0 (__RUBASH_DIR_STACK), so each
/// cd commit must re-bind slot 0; without this, a stack built by
/// pushd keeps displaying the pre-cd top while $PWD has moved on.
/// Only a stored stack is touched — with none, load_stack's [PWD]
/// fallback already tracks every move. pushd/popd maintain their own
/// slot 0 through their own stack surgery and never pass through here.
/// (rubash#2408: the no-carrier fallback is the validated logical cwd,
/// not the raw $PWD variable.)
fn refresh_dirstack_top(
    env_vars: &mut crate::shell::var_table::VarTable,
    cwd: &Path,
    new_pwd: &str,
) {
    if env_vars.get(DIR_STACK).is_none_or(|value| value.is_empty()) {
        return;
    }
    let mut stack = load_stack(env_vars, cwd);
    match stack.first_mut() {
        Some(top) => *top = new_pwd.to_string(),
        None => stack.push(new_pwd.to_string()),
    }
    save_stack(env_vars, &stack);
}

fn parse_options<W, S: BuildHasher>(
    args: &[&str],
    env_vars: &HashMap<String, String, S>,
    stderr: &mut W,
) -> io::Result<Result<(Mode, usize), i32>>
where
    W: Write,
{
    // GNU builtins/cd.def cd_builtin: with no -L/-P flag the mode comes
    // from the `physical` shell option (set -P); rubash#1039 accepted
    // the flag in `set -o` but never consulted it here.
    let mut mode = if crate::builtins::set::shell_option_enabled(env_vars, "physical") {
        Mode::Physical
    } else {
        Mode::Logical
    };
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        if *arg == "--" {
            return Ok(Ok((mode, index + 1)));
        }

        if !arg.starts_with('-') || *arg == "-" {
            break;
        }

        for option in arg[1..].chars() {
            match option {
                'L' => mode = Mode::Logical,
                'P' => mode = Mode::Physical,
                'e' => {}
                other => {
                    writeln!(
                        stderr,
                        "{}cd: -{}: invalid option",
                        diagnostic_prefix(env_vars),
                        other
                    )?;
                    writeln!(stderr, "cd: usage: cd [-L|[-P [-e]]] [-@] [dir]")?;
                    return Ok(Err(EX_USAGE));
                }
            }
        }

        index += 1;
    }

    Ok(Ok((mode, index)))
}

/// rubash#3372: the pre-fold byte spelling of a cd pathname, when it
/// carried raw-byte transport — the exact bytes
/// `transport_name_spelling_bytes` computes from the word the fold
/// receives. None when the word carried no transport, so the caller
/// keeps the folded road (a genuine non-ASCII name keeps UTF-8 bytes).
fn cd_operand_spelling(word: &str) -> Option<Vec<u8>> {
    if crate::executor::markers::contains_decodable_transport(word) {
        Some(crate::executor::substitution_metadata::transport_name_spelling_bytes(word))
    } else {
        None
    }
}

fn resolve_target<W, S: BuildHasher>(
    operand: Option<&str>,
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
    stderr: &mut W,
) -> io::Result<Option<Target>>
where
    W: Write,
{
    match operand {
        None => match shell_var(env_vars, "HOME") {
            // The substituted value IS the pathname (cd.def step 1):
            // fold a stored E400 pair in it like an operand's
            // (rubash#3076).
            Some(home) => {
                let home_spelling = cd_operand_spelling(&home);
                let home = crate::executor::substitution_metadata::fold_literal_char_escapes(&home);
                Ok(Some(Target {
                    path: cd_filesystem_path(home_spelling.as_deref(), &home, env_vars),
                    display: Some(PathBuf::from(home)),
                    print: PrintPath::Never,
                    byte_spelling: home_spelling.is_some(),
                }))
            }
            // GNU builtins/cd.def:316-322: the operand-less refusal is
            // `dirname == 0` (POSIX cd step 1) — a MISSING variable only. A
            // set-but-EMPTY HOME flows on through make_absolute, glues the
            // cwd onto the empty name, and the chdir is a same-directory
            // success: rc 0, no diagnostic, PWD unchanged. (An empty
            // OPERAND still trips cd.def:331-336's "null directory" — that
            // is the `cd ~` path, not this one.)
            None if env_vars.contains_key("HOME") => Ok(Some(Target {
                path: cwd.to_path_buf(),
                display: None,
                print: PrintPath::Never,
                byte_spelling: false,
            })),
            None => {
                writeln!(stderr, "{}cd: HOME not set", diagnostic_prefix(env_vars))?;
                Ok(None)
            }
        },
        Some("") => {
            writeln!(stderr, "{}cd: null directory", diagnostic_prefix(env_vars))?;
            Ok(None)
        }
        Some("-") => match shell_var(env_vars, "OLDPWD") {
            Some(old_pwd) => {
                let old_pwd_spelling = cd_operand_spelling(&old_pwd);
                let old_pwd =
                    crate::executor::substitution_metadata::fold_literal_char_escapes(&old_pwd);
                Ok(Some(Target {
                    path: cd_filesystem_path(old_pwd_spelling.as_deref(), &old_pwd, env_vars),
                    display: Some(PathBuf::from(old_pwd)),
                    print: PrintPath::Always,
                    byte_spelling: old_pwd_spelling.is_some(),
                }))
            }
            None => {
                writeln!(stderr, "{}cd: OLDPWD not set", diagnostic_prefix(env_vars))?;
                Ok(None)
            }
        },
        Some(dir) => {
            // unixwin/niubash#481: a bare drive designator (`D:` — letter
            // + colon, no separator) is the same drive-root operand the
            // host fast-path normalizer rewrites `cd D:` into (`/d/` —
            // niubash-runtime shell.rs windows_drive_path_to_slash_drive).
            // GNU has no drive designators — cd.def's dirname reaches
            // make_absolute/chdir verbatim — so this is persona territory
            // owned by the Windows `/x/` funnel arm (executor/path.rs
            // shell_path_to_windows_inner). Folding the operand here keeps
            // the grouped-reader and stdin drivers — which never run the
            // host normalizers (niubash#483) — on the same resolution.
            // `D:rel` drive-relative spellings stay untouched: a mid-word
            // colon past position 1 is filename data, not a designator.
            // The operand is a pathname from here on: fold a stored
            // E400 pair to the raw char so the probe, the CDPATH joins
            // downstream, and the failure diagnostic all name the real
            // directory (rubash#3076). rubash#3372: the byte spelling
            // is taken before the fold, so a raw-byte directory is
            // probed by its bytes, not its UTF-8 re-encoding.
            let dir_spelling = cd_operand_spelling(dir);
            let dir = crate::executor::substitution_metadata::fold_literal_char_escapes(dir);
            let dir = windows_bare_drive_operand(&dir);
            Ok(Some(Target {
                path: cd_filesystem_path(dir_spelling.as_deref(), &dir, env_vars),
                display: Some(PathBuf::from(dir)),
                print: PrintPath::Never,
                byte_spelling: dir_spelling.is_some(),
            }))
        }
    }
}

/// Whether the operand consists solely of `.` components (`.`,
/// `./`, `./.`): GNU change_to_directory's verbatim fallback
/// chdir(newdir) resolves such an operand through the current
/// directory's inode itself, so it succeeds even when the current
/// directory has been deleted — the one canon-failed shape whose
/// move stands in a deleted cwd (rubash#2796).
fn operand_is_dot_only(path: &Path) -> bool {
    let mut any = false;
    for component in path.components() {
        match component {
            Component::CurDir => any = true,
            _ => return false,
        }
    }
    any
}

/// The logical destination display the real cd/pwd pair produces for
/// `target` from the given session state: logical_destination_display
/// built on the session's STORED logical cwd — the same chain
/// cd_builtin binds into $PWD (builtins/cd.def bindpwd) and
/// pwd_builtin prints verbatim. Exposed for the `$(cd X && pwd)` fast
/// path (rubash#2220) so its bare-`pwd` rendering is the builtin's own
/// chain rather than a parallel implementation that could drift from
/// it.
///
/// rubash#3348: the base is the stored value, not a re-derivation
/// from $PWD — GNU's change_to_directory builds from
/// the_current_working_directory (builtins/cd.def:535), never from
/// the variable, which a user assignment can desynchronize. The
/// stored value is used when it still names the session cwd (the
/// reader protocol pwd's logical face and cd's old_logical share);
/// otherwise — a mover outside the cd family changed the cwd without
/// maintaining it — the validated derivation stands in, exactly as
/// before.
pub(crate) fn logical_destination_display_from<S: BuildHasher>(
    logical_cwd: Option<&str>,
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
    target: &Path,
) -> String {
    let base = match logical_cwd {
        Some(tcwd) if crate::builtins::pwd::logical_value_names_cwd(tcwd, cwd, env_vars) => {
            PathBuf::from(tcwd)
        }
        _ => paths::validated_logical_pwd(env_vars, cwd),
    };
    paths::logical_destination_display(&base, target)
}

/// The CDPATH resolution `cd_builtin` performs (builtins/cd.def:353-388):
/// each colon-unit join is a `change_to_directory` candidate, tried
/// in order until one moves (an empty unit is the cwd itself).
///
/// Returns the found target (if any) together with the number of
/// candidates probed — the CDPATH leg of rubash#3574's per-attempt
/// count: in the poisoned state every `change_to_directory` call
/// re-derives through get_working_directory ("chdir") and prints one
/// `chdir:` line, so each probed candidate (failed or found) owes one.
fn resolve_cdpath<S: BuildHasher>(
    target: &Target,
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> (Option<Target>, usize) {
    if target
        .display
        .as_ref()
        .and_then(|path| path.to_str())
        .is_some_and(|path| path.starts_with('/'))
    {
        return (None, 0);
    }

    if target.path.is_absolute() || starts_with_dot_component(&target.path) {
        return (None, 0);
    }

    let Some(cdpath) = shell_var(env_vars, "CDPATH") else {
        return (None, 0);
    };
    let mut attempted = 0;
    for unit in cdpath.split(':') {
        let base = if unit.is_empty() { "." } else { unit };
        // rubash#3394: GNU tilde-expands each CDPATH element before
        // the join (builtins/cd.def:360 `sh_makepath (path, dirname,
        // MP_DOTILDE)`; lib/sh/makepath.c:98 expands a `~`-led path
        // with bash_tilde_expand). `expand_tilde_segment` is that
        // expansion: `~`/`~/` glue $HOME (an empty HOME still glues,
        // lib/tilde/tilde.c:304-317), `~+`/`~-`/`~N` take the stack,
        // `~user` takes the passwd home, and an unresolvable prefix
        // keeps the unit verbatim (tilde.c:398 savestring fallback) —
        // so one call covers the whole GNU rule, not just `~/`.
        // The expanded base feeds BOTH the filesystem probe and the
        // display spelling: GNU announces the found (joined, expanded)
        // path (cd.def:375-377) and binds $PWD from it.
        let expanded_base;
        let base = if base.starts_with('~') {
            expanded_base = expand_tilde_segment(base, env_vars);
            expanded_base.as_str()
        } else {
            base
        };
        let candidate = filesystem_path_for_display(base, env_vars).join(&target.path);
        // GNU builtins/cd.def:360 `temp = sh_makepath (path, dirname,
        // MP_DOTILDE)` — lib/sh/makepath.c:66 sh_makepath glues the unit
        // and the operand AS SPELLED with one `/` (none when the unit
        // already ends in one). That string is both the chdir target and,
        // under -P, the announcement (cd.def:370), so it is built
        // textually here rather than through Path::join, whose separator
        // is the host's (rubash#3395).
        let operand = target
            .display
            .as_deref()
            .unwrap_or(&target.path)
            .to_string_lossy();
        let display = if base.ends_with('/') {
            PathBuf::from(format!("{base}{operand}"))
        } else {
            PathBuf::from(format!("{base}/{operand}"))
        };

        // G-02: CDPATH units are relative to the SESSION cwd, not the
        // process cwd; the returned candidate keeps its as-spelled form
        // (the caller's move probe joins it onto the session cwd).
        let probed = if candidate.is_absolute() {
            candidate.clone()
        } else {
            cwd.join(&candidate)
        };
        // rubash#3574: every candidate probed is a
        // change_to_directory call in GNU (builtins/cd.def:360-371),
        // and each owes one entry diagnostic while the cache is
        // poisoned — count the failed ones as well as the hit.
        attempted += 1;
        // rubash#3788: the hit test is the chdir verdict, not a
        // bare existence probe — a candidate without the search bit
        // fails GNU's change_to_directory with EACCES, so cd.def's
        // loop moves on to the next unit instead of taking it.
        if crate::executor::path::probe_directory_for_chdir(&probed).is_ok() {
            return (
                Some(Target {
                    print: if unit.is_empty() {
                        PrintPath::Never
                    } else {
                        PrintPath::CdPath
                    },
                    display: Some(display),
                    path: candidate,
                    byte_spelling: target.byte_spelling,
                }),
                attempted,
            );
        }
    }

    (None, attempted)
}

/// The directory-search resolution `pushd` inherits from `cd_builtin`:
/// GNU `pushd_builtin` routes its Dir operand through `cd_builtin`
/// (builtins/pushd.def:296-302), so the CDPATH loop (cd.def:353-388)
/// and the cdable_vars fallback (cd.def, LCD_DOVARS) are pushd's own
/// resolution too, in cd's order — CDPATH first, then the plain
/// operand, then cdable_vars. This wrapper runs the same two private
/// stages `execute_with_io` runs, over a Target built the way
/// `resolve_target` builds a plain operand, so pushd shares the one
/// funnel instead of carrying a second CDPATH implementation
/// (rubash#3196).
pub(crate) enum SearchResolution {
    /// A CDPATH unit produced the directory: `candidate` is the found
    /// display spelling (the unit joined with the operand); `announce`
    /// is cd's PrintPath::CdPath verdict — a hit through a NON-empty
    /// unit echoes the found directory, an empty-unit (cwd) hit is
    /// silent.
    CdPath { candidate: String, announce: bool },
    /// cdable_vars produced the directory: `value` is the variable's
    /// raw value, which cd echoes verbatim on success.
    CdableVars { value: String },
}

pub(crate) fn resolve_search_operand<S: BuildHasher>(
    operand: &str,
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> Option<SearchResolution> {
    let target = Target {
        path: filesystem_path_for_display(operand, env_vars),
        display: Some(PathBuf::from(operand)),
        print: PrintPath::Never,
        byte_spelling: false,
    };
    if let (Some(found), _) = resolve_cdpath(&target, env_vars, cwd) {
        return Some(SearchResolution::CdPath {
            candidate: found
                .display
                .as_deref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            announce: found.print == PrintPath::CdPath,
        });
    }
    if let Some(found) = resolve_cdable_vars(&target, env_vars, cwd) {
        return Some(SearchResolution::CdableVars {
            value: found
                .display
                .as_deref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        });
    }
    None
}

fn resolve_cdable_vars<S: BuildHasher>(
    target: &Target,
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> Option<Target> {
    // G-02: the "is it a real directory here" probe anchors at the
    // session cwd, not the process cwd.
    let here = if target.path.is_absolute() {
        target.path.clone()
    } else {
        cwd.join(&target.path)
    };
    // rubash#3788: GNU tries the cdable_vars value only when the
    // plain operand's change_to_directory FAILED (builtins/cd.def
    // LCD_DOVARS, cd.def:397-405). A directory without the search bit
    // fails that chdir with EACCES, so it must NOT block the variable
    // step the way a chdir-able directory does — the guard is "the
    // operand names a directory the shell could enter", not a bare
    // existence probe. The deleted-cwd dot-only shape keeps its old
    // verdict: is_dir still holds on the deleted inode and its search
    // bit still reads, so GNU's verbatim-chdir success there still
    // skips the variable step.
    if (here.is_dir() && crate::executor::path::directory_has_search_permission(&here))
        || !crate::builtins::shopt::cdable_vars_enabled(env_vars)
    {
        return None;
    }

    let name = target.display.as_ref()?.to_str()?;
    if name.contains('/') || name.contains('\\') || !is_shell_name(name) {
        return None;
    }

    let value = shell_var(env_vars, name)?;
    // The variable's VALUE becomes the pathname (cd.def LCD_DOVARS):
    // fold a stored E400 pair in it (rubash#3076).
    // rubash#3372: byte spelling before the fold, as in resolve_target.
    let value_spelling = cd_operand_spelling(&value);
    let value = crate::executor::substitution_metadata::fold_literal_char_escapes(&value);
    Some(Target {
        path: cd_filesystem_path(value_spelling.as_deref(), &value, env_vars),
        display: Some(PathBuf::from(value)),
        print: PrintPath::Always,
        byte_spelling: value_spelling.is_some(),
    })
}

/// unixwin/niubash#481/#483: on Windows the bare `D:` operand spells the
/// drive root; fold it to the `/d/` slash-drive form the rest of the cd
/// machinery (and the host fast-path normalizer) already produces.
fn windows_bare_drive_operand(dir: &str) -> String {
    if cfg!(windows) {
        let bytes = dir.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return format!("/{}/", (bytes[0] as char).to_ascii_lowercase());
        }
    }
    dir.to_string()
}

fn is_shell_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };

    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// Canonicalize a POSIX virtual directory spelling for Windows `cd` bridging
/// (rubash#4635). Three or more leading `/` collapse to a single `/` and
/// trailing `/` are stripped (`/////dev` -> `/dev`, `///tmp/` -> `/tmp`,
/// `///` -> `/`), while exactly two leading slashes (`//dev`, `//server`) are
/// left alone to preserve UNC root semantics.
fn canonicalize_posix_virtual_dir(display: &str) -> Option<&'static str> {
    if !display.starts_with('/') || (display.starts_with("//") && !display.starts_with("///")) {
        return None;
    }
    let rest = display.trim_start_matches('/').trim_end_matches('/');
    match rest {
        "" => Some("/"),
        "dev" => Some("/dev"),
        "bin" => Some("/bin"),
        "etc" => Some("/etc"),
        "tmp" => Some("/tmp"),
        "usr" => Some("/usr"),
        _ => None,
    }
}

fn logical_posix_test_dir<S: BuildHasher>(
    target: &Target,
    env_vars: &HashMap<String, String, S>,
) -> Option<&'static str> {
    if !cfg!(windows) {
        return None;
    }

    let display = target.display.as_ref()?.to_str()?;
    let canonical = canonicalize_posix_virtual_dir(display)?;

    // `/dev` is a capability namespace on Windows: `shell_path_to_windows_inner`
    // intercepts it ahead of `shell_root` and maps it to a non-existent device
    // sentinel, so it has no physical backing directory even when `RUBASH_ROOT`
    // is configured. Bridge `/dev` (and collapsed spellings like `/////dev`)
    // unconditionally so `cd -P /////dev` matches GNU/MSYS (rubash#4635).
    if canonical == "/dev" {
        return Some("/dev");
    }

    // With a configured logical root the remaining names are real directories
    // backed by that root and must go through the normal cd path. The
    // compatibility shortcut remains only for an unconfigured Windows host
    // where `/bin` and friends do not exist as physical directories.
    if crate::executor::path::shell_root_configured(env_vars) {
        return None;
    }

    Some(canonical)
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::resolve_target;

    #[test]
    fn cd_d_remains_invalid_bash_option() {
        let mut stderr = Vec::new();
        let env = std::collections::HashMap::new();

        let parsed = super::parse_options(&["-d"], &env, &mut stderr).unwrap();

        assert_eq!(parsed, Err(super::EX_USAGE));
        assert!(String::from_utf8(stderr)
            .unwrap()
            .contains("-d: invalid option"));
    }

    #[cfg(windows)]
    #[test]
    fn logical_cd_writes_logical_root_to_pwd() {
        use super::execute_with_io;

        let root =
            std::env::temp_dir().join(format!("rubash-cd-logical-root-{}", std::process::id()));
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let previous = std::env::current_dir().unwrap();
        let mut env_vars = crate::shell::var_table::VarTable::default();
        env_vars.insert(
            "RUBASH_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );
        env_vars.insert("PWD".to_string(), "C:/Users/Administrator".to_string());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        let mut cwd_slot = std::path::PathBuf::from("/");
        let mut logical_slot = None;
        assert_eq!(
            execute_with_io(
                ["/"],
                &mut env_vars,
                &mut cwd_slot,
                None,
                &mut logical_slot,
                &mut stdout,
                &mut stderr
            )
            .unwrap(),
            0
        );
        assert_eq!(env_vars.get("PWD").map(String::as_str), Some("/"));
        assert_eq!(
            execute_with_io(
                ["/bin"],
                &mut env_vars,
                &mut cwd_slot,
                None,
                &mut logical_slot,
                &mut stdout,
                &mut stderr
            )
            .unwrap(),
            0
        );
        assert_eq!(env_vars.get("PWD").map(String::as_str), Some("/bin"));
        let _ = std::env::set_current_dir(previous);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn cd_dash_resolves_oldpwd_through_configured_shell_root() {
        let root = std::env::temp_dir().join("rubash-cd-oldpwd-root");
        let mut env_vars = crate::shell::var_table::VarTable::default();
        env_vars.insert(
            "RUBASH_ROOT".to_string(),
            root.to_string_lossy().to_string(),
        );
        env_vars.insert("OLDPWD".to_string(), "/etc".to_string());
        let mut stderr = Vec::new();

        let target = resolve_target(Some("-"), &env_vars, std::path::Path::new("/"), &mut stderr)
            .unwrap()
            .unwrap();

        assert_eq!(target.path, root.join("etc"));
        assert!(stderr.is_empty());
    }

    #[test]
    fn canonicalize_posix_virtual_dir_collapses_three_or_more_slashes_and_preserves_unc() {
        assert_eq!(super::canonicalize_posix_virtual_dir("/dev"), Some("/dev"));
        assert_eq!(
            super::canonicalize_posix_virtual_dir("///dev"),
            Some("/dev")
        );
        assert_eq!(
            super::canonicalize_posix_virtual_dir("/////dev"),
            Some("/dev")
        );
        assert_eq!(
            super::canonicalize_posix_virtual_dir("/////dev/"),
            Some("/dev")
        );
        assert_eq!(
            super::canonicalize_posix_virtual_dir("/////tmp///"),
            Some("/tmp")
        );
        assert_eq!(super::canonicalize_posix_virtual_dir("///"), Some("/"));
        assert_eq!(super::canonicalize_posix_virtual_dir("/////"), Some("/"));
        // Exactly two leading slashes are UNC root on Windows — must not collapse.
        assert_eq!(super::canonicalize_posix_virtual_dir("//dev"), None);
        assert_eq!(super::canonicalize_posix_virtual_dir("//tmp"), None);
        assert_eq!(super::canonicalize_posix_virtual_dir("//"), None);
        // Subpaths under /dev are not virtual directory roots.
        assert_eq!(super::canonicalize_posix_virtual_dir("/dev/null"), None);
        assert_eq!(super::canonicalize_posix_virtual_dir("/dev/shm"), None);
        assert_eq!(super::canonicalize_posix_virtual_dir("dev"), None);
    }
}
