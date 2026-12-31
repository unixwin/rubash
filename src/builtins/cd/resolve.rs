//! Option parsing, CDPATH/cdable_vars target resolution, POSIX virtual-dir helpers, and unit tests.

use super::*;

pub(super) fn parse_options<W, S: BuildHasher>(
    args: &[&str],
    env_vars: &HashMap<String, String, S>,
    stderr: &mut W,
) -> io::Result<Result<(Mode, bool, usize), i32>>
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
    let mut eflag = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        if *arg == "--" {
            index += 1;
            break;
        }

        if !arg.starts_with('-') || *arg == "-" {
            break;
        }

        for (idx, &byte) in arg.as_bytes()[1..].iter().enumerate() {
            match byte {
                b'L' => mode = Mode::Logical,
                b'P' => mode = Mode::Physical,
                b'e' => eflag = true,
                _ => {
                    let other = arg[1 + idx..].chars().next().unwrap_or('?');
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

    // cd.def:311: only the final -L/-P choice determines whether -e applies.
    Ok(Ok((mode, eflag && mode == Mode::Physical, index)))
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

pub(super) fn resolve_target<W, S: BuildHasher>(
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
pub(super) fn operand_is_dot_only(path: &Path) -> bool {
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
pub(super) fn resolve_cdpath<S: BuildHasher>(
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

pub(super) fn resolve_cdable_vars<S: BuildHasher>(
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

pub(super) fn logical_posix_test_dir<S: BuildHasher>(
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
    fn cd_physical_e_only_changes_the_status_of_a_failed_move() {
        let mut env = crate::shell::var_table::VarTable::default();
        let mut cwd = std::env::current_dir().unwrap();
        let mut logical = None;
        for (opts, status) in [
            ("-Pe", 2),
            ("-eP", 2),
            ("-e -P --", 2),
            ("-PeL", 1),
            ("-P", 1),
            ("-e", 1),
        ] {
            let mut err = Vec::new();
            let result = super::execute_with_io(
                opts.split_whitespace().chain(["rubash-c96-missing-dir"]),
                &mut env,
                &mut cwd,
                None,
                &mut logical,
                &mut Vec::new(),
                &mut err,
            )
            .unwrap();
            assert_eq!(result, status, "{opts}");
            assert!(err.ends_with(b"cd: rubash-c96-missing-dir: No such file or directory\n"));
        }
    }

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
