#[allow(unused_imports)]
use super::super::command_spawn::*;
use super::super::shell_root_map::*;
use super::super::*;
#[allow(unused_imports)]
use super::*;
use std::process::Command;

pub(in crate::executor::path) fn dispatcher_command_name(command_name: &str) -> String {
    if let Some(name) = logical_bin_command_name_any_platform(command_name) {
        return name;
    }
    command_name
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(command_name)
        .to_string()
}

pub(in crate::executor::path) fn logical_bin_command_name_any_platform(
    name: &str,
) -> Option<String> {
    let normalized = name.replace('\\', "/");
    let rest = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))
        .or_else(|| normalized.strip_prefix("/usr/local/bin/"))?;
    if rest.is_empty() || rest.contains('/') || rest.contains('\\') {
        return None;
    }
    Some(rest.to_string())
}

pub(in crate::executor::path) fn current_shell_processor() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

pub(in crate::executor::path) fn is_windows_powershell_script(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"))
}

pub(in crate::executor::path) fn is_windows_batch_file(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "bat" | "cmd"))
}

pub(in crate::executor::path) fn windows_powershell_processor<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    find_user_command("pwsh", env_vars)
        .or_else(|| find_user_command("powershell", env_vars))
        .or_else(|| {
            let system_root = env_vars
                .get("SystemRoot")
                .or_else(|| env_vars.get("WINDIR"))
                .cloned()
                .or_else(|| crate::executor::session_env::active_session_env_var("SystemRoot"))
                .or_else(|| crate::executor::session_env::active_session_env_var("WINDIR"))?;
            let path = PathBuf::from(system_root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            path.is_file().then_some(path)
        })
        .unwrap_or_else(|| PathBuf::from("pwsh"))
}

pub(in crate::executor::path) fn windows_command_processor() -> PathBuf {
    crate::executor::session_env::active_session_env_var("ComSpec")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
}

pub(in crate::executor::path) fn is_windows_command_processor(path: &Path) -> bool {
    cfg!(windows)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
}

pub(in crate::executor::path) fn cmd_compatible_windows_path(path: &Path) -> PathBuf {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !cfg!(windows) {
        return path;
    }

    let value = path.to_string_lossy();
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(windows)]
pub fn apply_required_windows_child_environment<S: BuildHasher>(
    process: &mut Command,
    env_vars: &HashMap<String, String, S>,
) {
    for (name, value) in required_windows_child_environment_pairs(env_vars) {
        process.env(name, value);
    }
}

/// The data form of [`apply_required_windows_child_environment`]:
/// the (name, value) pairs it would set on a child, in its order.
/// The two forms share this one body.
#[cfg(windows)]
pub fn required_windows_child_environment_pairs<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for name in ["SystemRoot", "WINDIR", "ComSpec"] {
        let value = env_vars
            .get(name)
            .cloned()
            .or_else(|| crate::executor::session_env::active_session_env_var(name));
        if let Some(value) = value {
            if !value.contains('\0') {
                pairs.push((name.to_string(), value));
            }
        }
    }

    let home = env_vars
        .get("USERPROFILE")
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("USERPROFILE"))
        .or_else(|| {
            env_vars.get("HOME").map(|value| {
                shell_path_to_windows(value, env_vars)
                    .to_string_lossy()
                    .into_owned()
            })
        });

    if let Some(home) = home.filter(|value| !value.trim().is_empty() && !value.contains('\0')) {
        let native_home = home.replace('/', "\\");
        // GNU variables.c make_env_array_from_var_list copies the value cell
        // byte-for-byte: an explicitly exported HOME (any form) wins over
        // any derived default. Fill-if-missing mirrors the env-builtin
        // path's materialize_required_windows_env or_insert semantics — the
        // previous unconditional clobber replaced a user's POSIX-form HOME
        // with the USERPROFILE-derived native form on every spawn (the
        // rubash#329 source-(a) family, niubash#149), and the drive colon
        // then broke child scripts splicing $HOME into s:...: patterns.
        if !env_vars.contains_key("USERPROFILE") {
            pairs.push(("USERPROFILE".to_string(), native_home.clone()));
        }
        if !env_vars.contains_key("HOME") {
            pairs.push(("HOME".to_string(), native_home.clone()));
        }
        if let Some((drive, path)) = windows_drive_and_home_path(&native_home) {
            if !env_vars.contains_key("HOMEDRIVE") {
                pairs.push(("HOMEDRIVE".to_string(), drive));
            }
            if !env_vars.contains_key("HOMEPATH") {
                pairs.push(("HOMEPATH".to_string(), path));
            }
        }
        let base = native_home.trim_end_matches('\\');
        if !env_vars.contains_key("APPDATA") {
            pairs.push(("APPDATA".to_string(), format!("{base}\\AppData\\Roaming")));
        }
        if !env_vars.contains_key("LOCALAPPDATA") {
            pairs.push((
                "LOCALAPPDATA".to_string(),
                format!("{base}\\AppData\\Local"),
            ));
        }
    }
    pairs
}

#[cfg(not(windows))]
pub fn apply_required_windows_child_environment<S: BuildHasher>(
    _process: &mut Command,
    _env_vars: &HashMap<String, String, S>,
) {
}

#[cfg(not(windows))]
pub fn required_windows_child_environment_pairs<S: BuildHasher>(
    _env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    Vec::new()
}

/// rubash#5189: minimal Windows system variables (`SYSTEMROOT`, `WINDIR`)
/// required by Windows OS libraries (CSPRNG, Winsock, PowerShell) when
/// starting a native Windows child with a cleared environment (`exec -c`
/// or `env -i`). Only fills entries absent (case-insensitively) from
/// `explicit_env`, preserving explicit command-line overrides and keeping
/// `HOME`/`USERPROFILE`/`APPDATA`/`ComSpec` out of clean environments.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn clean_env_native_windows_pairs<S1: BuildHasher, S2: BuildHasher>(
    explicit_env: &HashMap<String, String, S1>,
    fallback_env: &HashMap<String, String, S2>,
) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for (canonical, aliases) in [
        ("SYSTEMROOT", &["SYSTEMROOT", "SystemRoot"][..]),
        ("WINDIR", &["WINDIR", "windir"][..]),
    ] {
        if explicit_env
            .keys()
            .any(|key| key.eq_ignore_ascii_case(canonical))
        {
            continue;
        }
        let value = fallback_env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(canonical))
            .map(|(_, value)| value.clone());
        #[cfg(windows)]
        let value = value.or_else(|| {
            aliases
                .iter()
                .find_map(|alias| crate::executor::session_env::active_session_env_var(alias))
        });
        #[cfg(not(windows))]
        let _ = aliases;
        if let Some(value) = value.filter(|value| !value.is_empty() && !value.contains('\0')) {
            pairs.push((canonical.to_string(), value));
        }
    }
    pairs
}

/// rubash#5189: apply [`clean_env_native_windows_pairs`] to `process` on
/// Windows when `program` is a native Windows executable (not a shell
/// script, namespace bridge, or POSIX-aware applet). No-op on Unix.
#[cfg(windows)]
pub(crate) fn apply_clean_env_native_windows_child_environment<S1: BuildHasher, S2: BuildHasher>(
    process: &mut Command,
    program: &Path,
    explicit_env: &HashMap<String, String, S1>,
    fallback_env: &HashMap<String, String, S2>,
) {
    if !super::external_child_uses_native_env(program, fallback_env) {
        return;
    }
    for (name, value) in clean_env_native_windows_pairs(explicit_env, fallback_env) {
        process.env(name, value);
    }
}

#[cfg(not(windows))]
pub(crate) fn apply_clean_env_native_windows_child_environment<S1: BuildHasher, S2: BuildHasher>(
    _process: &mut Command,
    _program: &Path,
    _explicit_env: &HashMap<String, String, S1>,
    _fallback_env: &HashMap<String, String, S2>,
) {
}

#[cfg(windows)]
pub(in crate::executor::path) fn windows_drive_and_home_path(
    path: &str,
) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}

/// GNU findcmd.c:113 file_status: FS_EXECABLE requires eaccess(name, X_OK)
/// == 0 (the access() fallback branch at findcmd.c:156-157). Real-uid
/// access matches that fallback; the effective-uid variant only differs for
/// setuid shells.
#[cfg(unix)]
pub(in crate::executor::path) fn file_is_executable(path: &Path) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

/// GNU hashcmd.c phash_search: `hash -t` resolves a stored relative path
/// through its `./`-prefixed form when that form is executable.
/// GNU findcmd.c:214-223 `executable_file` requires FS_EXECABLE **and**
/// not a directory: a bare access(X_OK) admits every directory (search
/// permission), which made `phash_search_spelling` return `"./"` for a
/// stored empty path (rubash#3824) and let `hash`/`type -a` accept
/// non-executable files (rubash#3825). `is_dir` stats through symlinks,
/// matching file_status's stat: a symlink to a directory is out, a
/// symlink to an executable file is in, a dangling symlink fails access.
#[cfg(unix)]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    !path.is_dir() && file_is_executable(path)
}

#[cfg(not(unix))]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// The completion-listing face of command executability — GNU
/// bashline.c:2005 command_word_completion_function lists PATH files
/// through findcmd.c file_status, which requires the execute bit
/// (findcmd.c:104-135). This is NOT [`is_executable_file`]:
///
/// - Unix: access X_OK (symlink-following per rubash#1265) MINUS
///   directories: findcmd.c file_status stats first and returns
///   FS_EXISTS|FS_DIRECTORY for a directory — "not 'executable' in the
///   sense of the shell" — while a bare access(X_OK) admits every
///   directory (search permission), which listed PATH directories as
///   command candidates (rubash#2600; the Windows arm below has
///   always excluded them). `is_dir` stats through symlinks, matching
///   file_status's stat: a symlink to a directory is out, a symlink
///   to an executable file is in, a dangling symlink fails access.
/// - Windows: there is no execute bit, and a bare `is_file()` admits
///   every data file in every PATH directory (C:\Windows\System32 alone
///   contributes ~4700 DLL/PNG/MOF "commands" to `compgen -c`, niubash
///   #803). The Windows executability rule is the spawn rule
///   `executable_candidate` applies: an extension in PATHEXT
///   (exe/com/bat/cmd/ps1, `executable_extensions`), or no extension at
///   all (CreateProcess starts extensionless PE images, and the engine's
///   own resolution accepts the bare file after its PATHEXT probes).
///   Data files (.dll/.png/.mof/.json/...) are not commands.
#[cfg(unix)]
pub(crate) fn completion_executable_qualifies<S: BuildHasher>(
    path: &Path,
    _env_vars: &HashMap<String, String, S>,
) -> bool {
    !path.is_dir() && is_executable_file(path)
}

#[cfg(not(unix))]
pub(crate) fn completion_executable_qualifies<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if path.is_dir() || !path.is_file() {
        return false;
    }
    match path.extension().and_then(|ext| ext.to_str()) {
        None => true,
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            executable_extensions(env_vars)
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&lower))
        }
    }
}

/// Issue #2093: the literal-file existence gate for the registry's
/// `SlashKind::RedirectToBuiltin` spellings (/bin and /usr/bin of
/// echo, printf, pwd). GNU findcmd.c:383-385 treats a slash-bearing
/// word as an absolute program — search_for_command hands it to execve
/// verbatim, so when the path names a real file, that FILE answers
/// (--help/--version banners, no shell-option sensitivity, physical
/// pwd) and the builtin claim must stand down. The probe is exactly
/// the literal resolution `find_user_command_uncached`'s slash branch
/// performs FIRST (anchor_at_session_cwd over shell_path_to_windows,
/// then executable_candidate) — deliberately without that branch's
/// Windows basename-PATH fallbacks, so a PATH-resolvable `echo` with
/// no literal file at the translated spelling keeps the emulated
/// answer (the Windows no-/bin default stays a redirect). An existing
/// but non-executable literal file also keeps the redirect, per the
/// issue's two-clause gate (存在且可执行 -> 真实 exec，缺席 -> 维持改道).
pub(crate) fn literal_executable_file<S: BuildHasher>(
    spelling: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let candidate = anchor_at_session_cwd(shell_path_to_windows(spelling, env_vars), env_vars);
    executable_candidate(&candidate, env_vars).is_some()
}

/// rubash#2717: GNU findcmd.c file_status qualification for a
/// slash-bearing name at the DESCRIBE faces (builtins/type.def
/// describe_command): an absolute_program name is reported only
/// when file_status grants FS_EXECABLE — an existing, executable,
/// non-directory file. file_status never sets FS_EXECABLE for a
/// directory, and a missing or non-executable file earns no report
/// at all — unlike the slash-free PATH walk, whose file_to_lose_on
/// hit IS reported (findcmd.c:591/695); execution keeps that
/// lose-on semantics, only the describe faces qualify here. The
/// probe folds the stored E400 pair (rubash#3076) and anchors at
/// the session cwd, exactly like find_user_command's slash branch.
pub(crate) fn slash_name_is_describable<S: BuildHasher>(
    spelling: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let folded = crate::executor::substitution_metadata::fold_literal_char_escapes(spelling);
    let candidate = anchor_at_session_cwd(shell_path_to_windows(&folded, env_vars), env_vars);
    #[cfg(unix)]
    {
        std::fs::metadata(&candidate)
            .is_ok_and(|meta| meta.is_file() && file_is_executable(&candidate))
    }
    #[cfg(not(unix))]
    {
        executable_candidate(&candidate, env_vars).is_some()
    }
}

pub(in crate::executor::path) fn executable_candidate<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // Extensionless names probe every PATHEXT candidate before the bare file
    // (native wrappers like `code.cmd` win over an extensionless `code`).
    // The post-is_file pass below must not repeat that same scan on a miss.
    let probed_extensions = cfg!(windows) && path.extension().is_none();
    if probed_extensions {
        if let Some(candidate) = executable_extension_candidate(path, env_vars) {
            return Some(candidate);
        }
    }

    if path.is_file() {
        return Some(path.to_path_buf());
    }

    if cfg!(windows) && !probed_extensions {
        return executable_extension_candidate(path, env_vars);
    }

    None
}

pub(in crate::executor::path) fn executable_extension_candidate<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    for ext in executable_extensions(env_vars) {
        let candidate = path.with_extension(ext);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(in crate::executor::path) fn executable_extensions<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    let mut exts = env_vars
        .get("PATHEXT")
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("PATHEXT"))
        .map(|value| {
            value
                .split(';')
                .filter_map(|ext| ext.trim().trim_start_matches('.').split_whitespace().next())
                .filter(|ext| !ext.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .unwrap_or_else(|| vec!["exe".into(), "com".into(), "bat".into(), "cmd".into()]);

    for ext in ["exe", "com", "bat", "cmd", "ps1"] {
        if !exts
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        {
            exts.push(ext.into());
        }
    }
    exts
}

/// unixwin/niubash#177: the DATA-OPERAND form of the Win32 executable
/// extension resolution — the read-side counterpart of
/// `executable_candidate` above, which already covers command NAMES (PATH
/// lookup, `test -x`) and `shell_path_to_windows_for_lookup`.
///
/// GNU opens what it is handed verbatim: execve gets the word bytes
/// (execute_cmd.c:6128 `execve (command, args, env)` inside shell_execve)
/// and redir_open opens the expanded filename without rewriting
/// (redir.c:675, redir.c:702). On POSIX a `/usr/bin/seq` operand IS the
/// file; on Windows the Win32/NTFS namespace stores it as `seq.exe`, and
/// the POSIX layer must bridge that at its Win32 boundary — which is what
/// MSYS does: its runtime resolves an absent as-spelled name to the
/// existing `<name>.exe` (live probe on this machine, 2026-10-02: Git
/// Bash's MSYS head.exe, handed `D:\...\usr\bin\seq` with only
/// `seq.exe` on disk, opens it and reads the exe bytes — the fallback is
/// in the MSYS runtime, not in coreutils). WinuxCmd applets have no such
/// runtime layer, so the translation layer must hand them the resolved
/// spelling itself: `head -1 /usr/bin/seq` under the root map used to
/// open `...\usr\bin\seq` and fail with "cannot open" (niubash#177) while
/// `test -f /usr/bin/seq` answered YES through the lookup form above —
/// one namespace, two contradictory views.
///
/// Order is the MSYS open/exec order, existence-checked both ways:
/// 1. as-spelled exists (file, directory, symlink): hand exactly that
///    spelling. A directory `seq` is the operand — it is never swapped
///    for a coincidental `seq.exe` (directory operands `ls /usr/bin`,
///    `cp x /etc` keep working with NO suffix appended);
/// 2. else the shell's own candidate set (`executable_candidate` — the
///    same resolution `test`/hash/PATH lookup apply, so children see the
///    namespace the shell's internal lookups see) picks the first
///    existing PATHEXT spelling;
/// 3. else the AS-SPELLED form stands — never a blind append: a name
///    missing under both spellings errors in the child exactly as it did
///    before this resolution existed.
pub(crate) fn windows_operand_file_path<S: BuildHasher>(
    path: PathBuf,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    if path.exists() {
        return path;
    }
    executable_candidate(&path, env_vars).unwrap_or(path)
}

pub(in crate::executor::path) fn find_standard_unix_shell() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }

    ["/bin/sh", "/usr/bin/sh", "/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

pub(crate) fn has_path_separator(name: &str) -> bool {
    // GNU general.c:843 absolute_program(): only `/` makes a name absolute,
    // except under __MSYS__ where `\\` counts too — exactly the Windows /
    // unix split below. On unix `foo\bar` is an ordinary filename looked up
    // in PATH, not a path-bearing name.
    if cfg!(windows) {
        name.contains('/') || name.contains('\\')
    } else {
        name.contains('/')
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor::path) fn is_standard_unix_bash_path(name: &str) -> bool {
    matches!(
        name.replace('\\', "/").as_str(),
        "/bin/bash" | "/usr/bin/bash"
    )
}

/// Basename of a single-component `/bin/X` or `/usr/bin/X` absolute path.
/// Deeper paths (`/bin/foo/bar`) return None: they are real filesystem
/// locations, not entries in the system tool namespace.
#[cfg(windows)]
pub(in crate::executor::path) fn unix_bin_basename(name: &str) -> Option<&str> {
    let normalized = name.replace('\\', "/");
    let base = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))?;
    if base.is_empty() || base.contains('/') {
        return None;
    }
    // `normalized` is a local String; return the basename taken from
    // `name` itself so the borrowed tail outlives the function.
    name.rsplit(['/', '\\'])
        .next()
        .filter(|base| !base.is_empty())
}

#[cfg(test)]
mod clean_env_tests {
    use super::clean_env_native_windows_pairs;
    use std::collections::HashMap;

    #[test]
    fn issue5189_fills_only_systemroot_and_windir_case_insensitively() {
        let explicit: HashMap<String, String> = HashMap::new();
        let mut fallback = HashMap::new();
        fallback.insert("SystemRoot".to_string(), r"C:\WINDOWS".to_string());
        fallback.insert("windir".to_string(), r"C:\WINDOWS".to_string());
        fallback.insert(
            "ComSpec".to_string(),
            r"C:\WINDOWS\system32\cmd.exe".to_string(),
        );
        fallback.insert("USERPROFILE".to_string(), r"C:\Users\alice".to_string());
        fallback.insert("HOME".to_string(), "/c/Users/alice".to_string());
        fallback.insert(
            "APPDATA".to_string(),
            r"C:\Users\alice\AppData\Roaming".to_string(),
        );

        let pairs = clean_env_native_windows_pairs(&explicit, &fallback);
        assert_eq!(
            pairs,
            vec![
                ("SYSTEMROOT".to_string(), r"C:\WINDOWS".to_string()),
                ("WINDIR".to_string(), r"C:\WINDOWS".to_string()),
            ]
        );
    }

    #[test]
    fn issue5189_respects_explicit_case_insensitive_override() {
        let mut explicit = HashMap::new();
        explicit.insert("SystemRoot".to_string(), r"D:\CustomWin".to_string());
        let mut fallback = HashMap::new();
        fallback.insert("SYSTEMROOT".to_string(), r"C:\WINDOWS".to_string());
        fallback.insert("WINDIR".to_string(), r"C:\WINDOWS".to_string());

        let pairs = clean_env_native_windows_pairs(&explicit, &fallback);
        assert_eq!(
            pairs,
            vec![("WINDIR".to_string(), r"C:\WINDOWS".to_string())]
        );
    }

    #[test]
    fn issue5189_skips_empty_or_nul_values() {
        let explicit: HashMap<String, String> = HashMap::new();
        let mut fallback = HashMap::new();
        fallback.insert("SYSTEMROOT".to_string(), String::new());
        fallback.insert("WINDIR".to_string(), "C:\\WINDOWS\0bad".to_string());

        let pairs = clean_env_native_windows_pairs(&explicit, &fallback);
        assert!(pairs.is_empty(), "expected empty pairs, got {pairs:?}");
    }

    // The Windows CI lane runs library tests and only compiles the issue
    // suites. Exercise both clean-env paths against the native child here.
    #[cfg(windows)]
    #[test]
    fn issue5189_native_clean_env_and_explicit_override() {
        let shell = crate::executor::test_rubash_binary_from_env()
            .or_else(crate::executor::test_rubash_binary_from_current_exe)
            .expect("build rubash before running Windows library tests");
        for (script, override_root) in [
            ("(exec -c cmd.exe /d /c set)", None),
            ("env -i cmd.exe /d /c set", None),
            (
                r"env -i SYSTEMROOT='C:\CustomRoot' cmd.exe /d /c set",
                Some(r"C:\CustomRoot"),
            ),
        ] {
            let output = std::process::Command::new(&shell)
                .args(["-c", script])
                .env("APPDATA", r"C:\MustNotLeak")
                .output()
                .expect("run rubash");
            assert!(output.status.success(), "{script}: {output:?}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let lookup = |name: &str| {
                stdout
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
            };
            for key in ["SYSTEMROOT", "WINDIR"] {
                assert!(
                    lookup(key).is_some_and(|value| !value.is_empty()),
                    "{script}: missing {key}"
                );
            }
            assert_eq!(lookup("APPDATA"), None, "{script}");
            if let Some(root) = override_root {
                assert_eq!(lookup("SYSTEMROOT"), Some(root), "{script}");
            }
        }
    }
}
