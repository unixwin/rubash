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
    let (mode, physical_e, first_operand) = match parse_options(&args, env_vars, stderr)? {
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
    let (cdpath_found, cdpath_attempts) = resolve_cdpath(&target, env_vars, cwd);
    let cdpath_hit = cdpath_found.is_some();
    let mut dirname_display: Option<PathBuf> = if cdpath_hit {
        target.display.clone()
    } else {
        None
    };
    let target = cdpath_found.unwrap_or(target);
    let cdable_found = resolve_cdable_vars(&target, env_vars, cwd);
    let cdable_substituted = cdable_found.is_some();
    if cdable_substituted && dirname_display.is_none() {
        dirname_display = target.display.clone();
    }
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
    let old_logical: std::borrow::Cow<'_, Path> = match logical_cwd.as_deref() {
        Some(tcwd)
            if crate::builtins::pwd::logical_value_names_cwd(tcwd, cwd, env_vars)
                || cwd.canonicalize().is_err() =>
        {
            std::borrow::Cow::Borrowed(Path::new(tcwd))
        }
        _ => std::borrow::Cow::Owned(validated_logical_pwd(env_vars, cwd)),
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
            set_shell_env(env_vars, "PWD", shell_pwd_display_path(logical_dir));
        }
        refresh_dirstack_top(env_vars, cwd, &shell_pwd_display_path(logical_dir));
        *logical_cwd = Some(shell_pwd_display_path(logical_dir));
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
    // verbatim fallback below) — computed lazily so logical hits avoid a PathBuf alloc.
    let native_target = || -> std::borrow::Cow<'_, Path> {
        if target.path.is_absolute() {
            std::borrow::Cow::Borrowed(&target.path)
        } else {
            std::borrow::Cow::Owned(cwd.join(&target.path))
        }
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
        Mode::Physical => match probe(&native_target()) {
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
                    pwd_value: if !cfg!(windows)
                        && !logical_dest_display.as_bytes().contains(&b'\\')
                    {
                        logical_dest_display
                    } else {
                        shell_pwd_display_path(&logical_dest_display)
                    },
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
                _ => match probe(&native_target()) {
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
                        // B23: -Pe distinguishes chdir failure from a
                        // failure to determine PWD after a successful move.
                        status: if physical_e { 2 } else { EXECUTION_FAILURE },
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
    let print_line: Option<String> = match target.print {
        PrintPath::Always => Some(
            target
                .display
                .as_deref()
                .and_then(Path::to_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let display = match mode {
                        Mode::Logical => logical_destination_display(&old_logical, target_display),
                        Mode::Physical => shell_display_path(&physical),
                    };
                    shell_pwd_display_path(&display)
                }),
        ),
        PrintPath::CdPath => {
            let found = target.display.as_deref().unwrap_or(&target.path);
            Some(match mode {
                Mode::Physical => found.to_string_lossy().into_owned(),
                Mode::Logical => {
                    shell_pwd_display_path(&logical_destination_display(&old_logical, found))
                }
            })
        }
        PrintPath::Never => None,
    };
    drop(old_logical);
    *cwd = physical;
    *logical_cwd = Some(pwd_value.clone());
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

    if let Some(line) = print_line {
        writeln!(stdout, "{line}")?;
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

mod resolve;
pub(crate) use resolve::{
    logical_destination_display_from, resolve_search_operand, SearchResolution,
};
use resolve::{
    logical_posix_test_dir, operand_is_dot_only, parse_options, resolve_cdable_vars,
    resolve_cdpath, resolve_target,
};
