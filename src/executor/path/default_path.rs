//! Platform standard `PATH` and compatible-shell discovery helpers.

use super::shell_root_map::configured_shell_root;
#[cfg(unix)]
use super::windows_argv::find_standard_unix_shell;
use super::*;

pub fn standard_path<S: BuildHasher>(_env_vars: &HashMap<String, String, S>) -> String {
    if cfg!(windows) {
        if configured_shell_root(_env_vars).is_some() {
            return "/usr/local/bin:/usr/bin:/bin".to_string();
        }
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut dirs = vec![
            PathBuf::from(r"C:\Windows\System32"),
            PathBuf::from(r"C:\Windows"),
        ];
        // command.def: `command -p` must guarantee a PATH that finds the
        // standard utilities (confstr _CS_PATH). Windows has no system
        // POSIX bin directory — the standard utilities live wherever the
        // host keeps its toolset (Git usr/bin, WinuxCmd links), discovered
        // from the real PATH as the first directory holding a full set.
        #[cfg(windows)]
        if let Some(dir) = windows_posix_tools_dir(_env_vars) {
            dirs.push(dir);
        }
        return dirs
            .into_iter()
            .map(|path| path.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(";");
    }

    // GNU general.c:1414 conf_standard_path(): try confstr(_CS_PATH) — the
    // POSIX.2 value "guaranteed to find all of the standard utilities"
    // (WSL glibc: /bin:/usr/bin, so `command -p -v ls` finds /bin/ls) —
    // and fall back to STANDARD_UTILS_PATH from config-top.h:70-73 when
    // confstr reports nothing. findcmd.c:391 feeds exactly this string to
    // find_user_command_in_path for CMDSRCH_STDPATH lookups.
    // bionic (android) has no confstr(), so it skips straight to the
    // STANDARD_UTILS_PATH fallback.
    #[cfg(all(unix, not(target_os = "android")))]
    {
        if let Some(path) = confstr_cs_path() {
            return path;
        }
        "/bin:/usr/bin:/sbin:/usr/sbin".to_string()
    }

    #[cfg(all(unix, target_os = "android"))]
    {
        // GNU-on-Android has no confstr(); Termux bash resolves `command -p`
        // against the Termux prefix, not /bin (probed GNU 5.3.20:
        // `command -p` finds $PREFIX/bin tools like ls/sh/python3, but NOT
        // /bin/getconf or /system/bin/toybox — rubash#1172; and a clean
        // `env -i` shell reports PATH=$PREFIX/bin:.). Mirror that exactly:
        // $PREFIX/bin plus trailing dot when the environment provides
        // PREFIX, else the generic fallback (better than nothing on
        // non-Termux bionic).
        if let Some(prefix) = _env_vars.get("PREFIX").filter(|prefix| !prefix.is_empty()) {
            return format!("{prefix}/bin:.");
        }
        "/bin:/usr/bin:/sbin:/usr/sbin".to_string()
    }

    // Non-windows, non-unix target of last resort (none today).
    #[cfg(not(unix))]
    "/usr/local/bin:/usr/bin:/bin".to_string()
}

/// confstr(_CS_PATH) ported from general.c:1419-1430 conf_standard_path():
/// first call sizes the buffer, second fills it (NUL included in the
/// returned length). len == 0 means "no value" and selects the
/// STANDARD_UTILS_PATH fallback, matching GNU's `len > 0` guard.
// bionic (android) has no confstr(); the caller's STANDARD_UTILS_PATH
// fallback covers it.
#[cfg(all(unix, not(target_os = "android")))]
fn confstr_cs_path() -> Option<String> {
    unsafe {
        let len = libc::confstr(libc::_CS_PATH, std::ptr::null_mut(), 0);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let written = libc::confstr(libc::_CS_PATH, buf.as_mut_ptr().cast(), buf.len());
        if written == 0 {
            return None;
        }
        // confstr NUL-terminates the buffer; take bytes up to the NUL.
        let value = buf.split(|&byte| byte == 0).next().unwrap_or_default();
        let value = String::from_utf8_lossy(value);
        (!value.is_empty()).then(|| value.into_owned())
    }
}

pub fn find_shell<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> Option<PathBuf> {
    if let Some(shell) = configured_compatible_shell(env_vars) {
        return Some(shell);
    }

    if cfg!(windows) {
        return None;
    }

    ["sh", "bash"]
        .into_iter()
        .find_map(|name| find_user_command(name, env_vars))
        .or_else(find_standard_unix_shell)
}

fn configured_compatible_shell<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    let value = env_vars
        .get(COMPATIBLE_SHELL_PATH_ENV)
        .filter(|value| !value.is_empty())?;
    let candidate = shell_path_to_windows(value, env_vars);
    executable_candidate(&candidate, env_vars)
}
