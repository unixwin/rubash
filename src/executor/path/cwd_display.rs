use super::*;
use std::path::Component;

/// Windows extended-length ("verbatim") prefixes are an artifact of
/// `std::fs::canonicalize` (`\\?\C:\…`, `\\?\UNC\server\share\…`).
/// GNU's physical path always comes from getcwd after a real chdir
/// (builtins/common.c:592 `get_working_directory`; builtins/cd.def:146
/// bindpwd, cd.def:486 pwd) and getcwd never reports the verbatim
/// form. The G-02 session-cwd probes (cd/pushd/popd) replaced
/// chdir+getcwd with canonicalize, so a probe result must be returned
/// to the getcwd form here, or every consumer of the physical path —
/// the session cwd field, `pwd -P`, cd -P's $PWD — leaks `//?/…`
/// (unixwin/niubash#659).
pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    if !cfg!(windows) {
        return path.to_path_buf();
    }
    let value = path.to_string_lossy();
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// `canonicalize` for the session-cwd probes: the same resolution and
/// the same OS error codes chdir reported, with the result in the
/// plain native form getcwd would have reported (see
/// `strip_verbatim_prefix`).
pub(crate) fn canonicalize_native(path: &Path) -> io::Result<PathBuf> {
    path.canonicalize()
        .map(|resolved| strip_verbatim_prefix(&resolved))
}

/// Whether the kernel would let this process search (chdir into)
/// `path`: access(2) X_OK on a directory. The sibling of
/// `file_is_executable` below, for directories instead of files —
/// the same real-uid access(2) GNU's findcmd.c file_status uses
/// (rubash#3788).
///
/// Unix-only semantics: Windows has no unix permission-bit
/// semantics, so every directory qualifies there.
#[cfg(unix)]
pub(crate) fn directory_has_search_permission(path: &Path) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: access(2) with a NUL-terminated path.
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

#[cfg(not(unix))]
pub(crate) fn directory_has_search_permission(_path: &Path) -> bool {
    true
}

/// The error chdir would have reported for a target that exists but
/// is not a directory (ENOTDIR / ERROR_DIRECTORY), in a form
/// `posix_errors::message` renders as "Not a directory".
fn not_a_directory_error() -> io::Error {
    #[cfg(windows)]
    {
        io::Error::from_raw_os_error(267)
    }
    #[cfg(not(windows))]
    {
        io::Error::from_raw_os_error(20)
    }
}

/// The error chdir would have reported for a target the process may
/// not search (EACCES / ERROR_ACCESS_DENIED), in a form
/// `posix_errors::message` renders as "Permission denied".
fn search_denied_error() -> io::Error {
    #[cfg(windows)]
    {
        io::Error::from_raw_os_error(5)
    }
    #[cfg(not(windows))]
    {
        io::Error::from_raw_os_error(libc::EACCES)
    }
}

/// Probe a directory the way `chdir(2)` would, for the session-cwd
/// moves (G-02): canonicalize (which carries chdir's ENOENT/ENOTDIR/
/// EACCES for every component the walk traverses) + the directory
/// check, PLUS the search-permission check on the target itself.
///
/// GNU builtins/cd.def change_to_directory performs a real chdir,
/// and the kernel refuses a target without the search (execute) bit
/// with EACCES — while realpath(3) and stat(2) both succeed on such
/// a directory, because path resolution only needs search permission
/// on the PARENT components, not on the final component itself. A
/// probe built from canonicalize + is_dir therefore reports success
/// for a directory the shell can never enter (rubash#3788):
/// `cd`/`pushd` bound PWD/DIRSTACK to a directory the process never
/// moved to. The session-cwd model never chdirs the process, so the
/// permission half of chdir's verdict is reproduced here with
/// access(2) X_OK on the resolved directory — root still passes, as
/// with a real chdir, and ACLs are honored because the kernel itself
/// adjudicates. The check is a no-op on Windows (no unix
/// permission-bit semantics there).
pub(crate) fn probe_directory_for_chdir(path: &Path) -> io::Result<PathBuf> {
    probe_directory_verdict(path, canonicalize_native(path))
}

/// The probe's adjudication, split from the canonicalize call so a
/// test can force canonicalize's verdict (rubash#5637).
///
/// A canonicalize FAILURE is not a chdir verdict. GNU's
/// change_to_directory (builtins/cd.def) canonicalizes with
/// sh_canonpath — bash's own per-component stat walk — and even when
/// that fails it chdirs the non-canonical form ("if canonicalization
/// failed, use the non-canonical form"): the chdir itself
/// adjudicates. This port's canonicalize is realpath(3), whose
/// failure modes are the FILESYSTEM's, not the kernel's: on iSH's
/// fakefs (Alpine/musl on iOS) realpath returns ENOENT for existing
/// directories under the mapped /workspace and /tmp trees while
/// stat/mkdir/chdir on the same paths succeed, so treating
/// realpath's error as the verdict refused every cd into them
/// (rubash#5637). The Err arm therefore adjudicates the path the
/// way the kernel would — stat for the traversal and the directory
/// check, access(2) X_OK for the search half — and only that
/// verdict stands. On a conforming filesystem the two arms agree
/// (realpath fails only where the traversal fails too), so the
/// fallback is reachable exactly where realpath disagrees with the
/// kernel. The #3788 guarantee is preserved in both arms: the
/// search-permission check runs on whichever spelling adjudicates,
/// so success still means the directory can actually be entered.
fn probe_directory_verdict(
    path: &Path,
    canon: io::Result<PathBuf>,
) -> io::Result<PathBuf> {
    match canon {
        Ok(resolved) => {
            if !resolved.is_dir() {
                return Err(not_a_directory_error());
            }
            if !directory_has_search_permission(&resolved) {
                return Err(search_denied_error());
            }
            Ok(resolved)
        }
        Err(error) => probe_directory_verbatim(path, error),
    }
}

/// rubash#5637: the adjudication for a target whose canonicalize
/// failed — stat + access(2) on the path as given (the callers pass
/// absolute spellings: cd joins the operand onto the session cwd,
/// pushd/popd join stack words the same way). Success yields the
/// textually normalized absolute spelling: no physical form exists
/// to report on a filesystem whose realpath is broken, and GNU's
/// canon-failed chdir binds the position getcwd reports, which on
/// such a filesystem is that same textual path. Failure reports
/// the traversal's own error — the errno chdir would have raised.
fn probe_directory_verbatim(path: &Path, _canon_error: io::Error) -> io::Result<PathBuf> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_dir() {
        return Err(not_a_directory_error());
    }
    if !directory_has_search_permission(path) {
        return Err(search_denied_error());
    }
    Ok(textually_absolute(path))
}

/// Textual absolutization for the rubash#5637 fallback: join a
/// relative spelling onto the process cwd (the base canonicalize
/// itself would have used), then fold `.`/`..` components
/// textually — sh_canonpath's half of GNU's algorithm, the only
/// normalization available where realpath cannot run.
fn textually_absolute(path: &Path) -> PathBuf {
    let joined;
    let absolute = if path.is_absolute() {
        path
    } else {
        joined = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path);
        &joined
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(Path::new("/"));
    }
    out
}

/// The canonical PWD display form: always the POSIX `/<drive>/…` spelling
/// (`/d/…`) on Windows, exactly what GNU Bash on MSYS reports for `$PWD` /
/// `pwd` / cd's bindpwd value (builtins/cd.def:136-175 bindpwd stores one
/// value; pwd.def echoes it) — there is no host switch that makes msys
/// bash report `D:/…` (rubash#537). The drive form is not a display
/// variant: it is shell semantics scripts consume (`nvm.sh` nvm_find_up's
/// `${path_%/*}` walk never shortens `X:` and death-loops; bashdb's
/// _Dbg_is_file classifies by a leading `/`), so the pre-#537
/// WINUXSH_SHELL_PATH_STYLE native-spelling escape hatch is retired.
pub fn shell_pwd_display_path(path: &str) -> String {
    let value = path.replace('\\', "/");
    // unixwin/niubash#659: a canonicalize-derived physical path can
    // still arrive at this exit in extended-length form (`//?/C:/…`,
    // `//?/UNC/…`). The display form is a getcwd form, so the prefix
    // goes here too — this is the one display exit every PWD producer
    // (cd bindpwd, pwd, the startup PWD) shares.
    let value = if cfg!(windows) {
        if let Some(rest) = value.strip_prefix("//?/UNC/") {
            format!("//{rest}")
        } else if let Some(rest) = value.strip_prefix("//?/") {
            rest.to_string()
        } else {
            value
        }
    } else {
        value
    };
    if cfg!(windows)
        && value.len() >= 3
        && value.as_bytes()[1] == b':'
        && value.as_bytes()[2] == b'/'
    {
        let drive = (value.as_bytes()[0] as char).to_ascii_lowercase();
        // niubash#993 S2: the drive ROOT renders `/c`, not `/c/` —
        // GNU's canonpath strips the trailing separator of every
        // non-`/` root and Git Bash prints `cd /c; pwd` -> `/c`.
        let tail = &value[3..];
        if tail.is_empty() {
            return format!("/{drive}");
        }
        return format!("/{drive}/{tail}");
    }
    // unixwin/niubash#481: the bare drive-root display `D:` — produced by
    // the display normalization of a `D:/` operand, which drops the
    // trailing separator — is the same drive root the `D:/` arm above
    // renders `/d`; folding it here keeps the canonical persona form
    // instead of leaking the designator into $PWD.
    if cfg!(windows)
        && value.len() == 2
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.as_bytes()[1] == b':'
    {
        let drive = (value.as_bytes()[0] as char).to_ascii_lowercase();
        return format!("/{drive}");
    }
    if value.is_empty() {
        "/".to_string()
    } else {
        value
    }
}

/// GNU variables.c:776 get_bash_name: the `$BASH` seed is the INVOCATION
/// path, never the resolved binary — an absolute argv[0] survives
/// verbatim (symlinks kept), a `./name` spelling joins $PWD textually, a
/// bare name resolves through the PATH walk (the join as written), and
/// any other slash-bearing relative spelling absolutizes onto $PWD —
/// versus rubash's former `std::env::current_exe`, which canonicalizes
/// `/tmp/linkbash` to the real binary (rubash#3318). None when nothing
/// resolves: GNU falls back to the login shell there, and the caller
/// keeps its existing fallback.
pub fn bash_invocation_name<S: BuildHasher>(
    argv0: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    // set_shell_name (shell.c:1795) keeps argv[0] verbatim including a
    // `-` login mark; for get_bash_name's purposes the mark only ever
    // precedes the bare name (`-bash`), so strip it for resolution.
    let name = argv0.strip_prefix('-').unwrap_or(argv0);
    if name.is_empty() {
        return None;
    }
    if invocation_path_is_absolute(name) {
        return Some(name.to_string());
    }
    // GNU set_pwd() (shell.c) validates an inherited $PWD against getcwd
    // and resets it when they are not the same file, so a stale PWD must
    // not feed the textual joins below.
    let pwd = || -> Option<String> {
        let cwd = std::env::current_dir()
            .ok()
            .map(|dir| dir.to_string_lossy().into_owned())?;
        let env_pwd = env_vars.get("PWD").filter(|value| !value.is_empty());
        match env_pwd {
            Some(env_pwd)
                if std::fs::canonicalize(env_pwd)
                    .map(|resolved| resolved == std::path::Path::new(&cwd))
                    .unwrap_or(false) =>
            {
                Some(env_pwd.clone())
            }
            _ => Some(cwd),
        }
    };
    if let Some(rest) = name.strip_prefix("./") {
        // variables.c:790-799: the `./` fast path joins PWD literally.
        return pwd().map(|pwd| format!("{pwd}/{rest}"));
    }
    if name.contains('/') {
        // `dir/name` and `../dir/name`: find_user_command does not
        // PATH-search slash spellings, so GNU lands on file_status +
        // make_absolute — a textual $PWD join with `.`/`..` components
        // normalized (full_pathname's contract; symlinks untouched).
        let joined = format!("{}/{}", pwd()?, name);
        return Some(
            std::path::Path::new(&joined)
                .components()
                .collect::<std::path::PathBuf>()
                .to_string_lossy()
                .into_owned(),
        );
    }
    find_user_command(name, env_vars).map(|path| {
        let joined = path.to_string_lossy().into_owned();
        if invocation_path_is_absolute(&joined) {
            joined
        } else {
            // full_pathname (general.c) absolutizes a relative join
            // against $PWD.
            pwd().map(|pwd| format!("{pwd}/{joined}")).unwrap_or(joined)
        }
    })
}

/// The absolute-path test for an invocation spelling — the ABSPATH macro
/// behind variables.c:785 get_bash_name. POSIX (general.h:266) is
/// `x[0] == '/'` only; the __CYGWIN__ port (general.h:269) — the Windows
/// spellings get_bash_name must recognize — counts a drive-letter
/// designator (`C:` anything, including the drive-relative `C:name`) or
/// a leading directory separator of EITHER spelling (general.h:279
/// ISDIRSEP), so `C:\…`, `C:/…`, `\dir\…`, `\\?\…` and `\\server\…` are
/// all already absolute and keep verbatim instead of falling into the
/// PATH walk or the textual $PWD join (rubash#3318 rework).
fn invocation_path_is_absolute(name: &str) -> bool {
    let bytes = name.as_bytes();
    if cfg!(windows) {
        matches!(bytes.first(), Some(b'/') | Some(b'\\'))
            || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    } else {
        bytes.first() == Some(&b'/')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory under the system temp dir, removed on drop.
    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "rubash-probe-verdict-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir");
            ScratchDir(dir)
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// realpath's verdict on the iSH fakefs (rubash#5637): ENOENT
    /// for a directory that exists. Forced here, since a conforming
    /// filesystem never disagrees with its own traversal this way.
    #[cfg(unix)]
    fn forced_canon_failure() -> io::Result<PathBuf> {
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    }

    /// rubash#5637 fail-first pin: canonicalize reports ENOENT for
    /// a directory that exists and can be entered. The verdict must
    /// come from the traversal, not from realpath: the move succeeds
    /// and yields the target's textual absolute spelling.
    #[cfg(unix)]
    #[test]
    fn canon_failure_enters_existing_directory() {
        let scratch = ScratchDir::new("enter");
        let target = scratch.0.join("sub");
        std::fs::create_dir(&target).expect("target dir");
        let got = probe_directory_verdict(&target, forced_canon_failure())
            .expect("cd into an existing directory must survive a realpath failure");
        assert_eq!(got, target);
    }

    /// rubash#5637 + rubash#3788: the fallback must not reopen the
    /// false-success hole — a directory without the search bit is
    /// refused with EACCES even when canonicalize failed first.
    #[cfg(unix)]
    #[test]
    fn canon_failure_still_refuses_unsearchable_directory() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = ScratchDir::new("noexec");
        let target = scratch.0.join("locked");
        std::fs::create_dir(&target).expect("target dir");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 000");
        if directory_has_search_permission(&target) {
            // Root (or an ACL) bypasses the bits: the kernel would
            // let the chdir through, so EACCES is not the verdict
            // to pin here.
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
                .expect("chmod restore");
            return;
        }
        let error = probe_directory_verdict(&target, forced_canon_failure())
            .expect_err("an unsearchable directory must be refused");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
            .expect("chmod restore");
        assert_eq!(error.raw_os_error(), Some(libc::EACCES));
    }

    /// rubash#5637: a target that does not exist still fails, with
    /// the traversal's ENOENT — the fallback is not a success arm.
    #[cfg(unix)]
    #[test]
    fn canon_failure_missing_directory_still_fails() {
        let scratch = ScratchDir::new("missing");
        let target = scratch.0.join("gone");
        let error = probe_directory_verdict(&target, forced_canon_failure())
            .expect_err("a missing directory must fail");
        assert_eq!(error.raw_os_error(), Some(libc::ENOENT));
    }

    /// rubash#5637: a regular file is ENOTDIR to chdir; the
    /// fallback reports the traversal's verdict, not realpath's.
    #[cfg(unix)]
    #[test]
    fn canon_failure_file_target_is_enotdir() {
        let scratch = ScratchDir::new("file");
        let target = scratch.0.join("plain");
        std::fs::write(&target, b"x").expect("file");
        let error = probe_directory_verdict(&target, forced_canon_failure())
            .expect_err("a file target must fail");
        assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
    }

    /// rubash#5637: a `..`-bearing spelling that reaches the
    /// fallback is stored in its folded textual form — the session
    /// cwd field never carries raw dot components out of the probe.
    #[cfg(unix)]
    #[test]
    fn canon_failure_folds_dotdot_spelling() {
        let scratch = ScratchDir::new("fold");
        let sub = scratch.0.join("sub");
        std::fs::create_dir(&sub).expect("sub dir");
        let spelling = sub.join("..").join("sub");
        let got = probe_directory_verdict(&spelling, forced_canon_failure())
            .expect("the folded spelling names the same directory");
        assert_eq!(got, sub);
    }

    /// The canonicalize-success arm is unchanged (rubash#3788's
    /// probe): a real directory probes to its canonical form.
    #[test]
    fn canon_success_still_probes() {
        let scratch = ScratchDir::new("main");
        let got = probe_directory_for_chdir(&scratch.0).expect("probe a real directory");
        assert_eq!(got, canonicalize_native(&scratch.0).expect("canonicalize"));
    }
}
