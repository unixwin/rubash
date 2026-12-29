use std::collections::HashMap;
use std::hash::BuildHasher;

/// GNU lib/tilde/tilde.c:361-410: `~user` and `~user/rest` resolve the user
/// through getpwnam and glue the passwd home directory with the rest of the
/// word. The user name ends at the first unquoted `/` or `:`, and the
/// remainder glues verbatim (GNU: `echo ~root:sub` prints `/root:sub`). A
/// user that cannot be found returns None, and the caller keeps the word
/// verbatim (GNU savestring(filename)).
pub(super) fn expand_user_tilde_word<S: BuildHasher>(
    word: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    let rest = word.strip_prefix('~')?;
    let (user, tail) = match rest.find(['/', ':']) {
        Some(index) => (&rest[..index], Some(&rest[index..])),
        None => (rest, None),
    };
    if user.is_empty() {
        return None;
    }

    let home = passwd_home_for_user(user, env_vars)?;
    Some(match tail {
        Some(tail) => format!("{home}{tail}"),
        None => home,
    })
}

/// Resolve a `~user` prefix to the user's home directory.
///
/// GNU lib/tilde/tilde.c:329 tilde_expand_word(): after the `~`/`~/`
/// fast path, isolate_tilde_prefix extracts the name and tilde.c:379
/// `getpwnam (username)` supplies pw_dir (tilde.c:403 glues it to the
/// rest of the word). No passwd entry -> the expansion fails and the
/// caller keeps the word verbatim (tilde.c:398 savestring(filename)).
///
/// Unix uses the real passwd database via getpwnam_r (the thread-safe
/// spelling of getpwnam). Non-unix/embedded builds keep the winuxcmd
/// `/etc/passwd` file convention below.
#[cfg(unix)]
pub fn passwd_home_for_user<S: BuildHasher>(
    user: &str,
    _env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    use std::ffi::CString;

    // A name with an embedded NUL cannot exist in the passwd database.
    let name = CString::new(user).ok()?;

    pw_dir_from_lookup(|pwd, buf, len, result| unsafe {
        libc::getpwnam_r(name.as_ptr(), pwd, buf, len, result)
    })
}

/// The current user's passwd home directory — the bare-`~` fallback
/// when HOME is missing.
///
/// GNU lib/tilde/tilde.c:354-356: with no HOME variable the expansion
/// consults sh_get_home_dir (variables.c:736), i.e. current_user.home_dir
/// as filled by get_current_user_info (shell.c:1878) from
/// `getpwuid (current_user.uid)`. Uses getpwuid_r, the thread-safe
/// spelling of getpwuid, mirroring the named lookup's getpwnam_r.
#[cfg(unix)]
pub fn passwd_home_for_current_user() -> Option<String> {
    let uid = unsafe { libc::getuid() };
    pw_dir_from_lookup(|pwd, buf, len, result| unsafe {
        libc::getpwuid_r(uid, pwd, buf, len, result)
    })
}

/// Shared buffer dance for the reentrant passwd lookups above:
/// sysconf(_SC_GETPW_R_SIZE_MAX) sizes the caller buffer, doubling on
/// ERANGE covers hosts reporting -1/undersized. A successful lookup
/// yields pw_dir; any failure (including "no such entry") yields None.
#[cfg(unix)]
fn pw_dir_from_lookup(
    lookup: impl Fn(*mut libc::passwd, *mut libc::c_char, usize, *mut *mut libc::passwd) -> libc::c_int,
) -> Option<String> {
    use std::ffi::CStr;

    let mut buf_len = unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) };
    if buf_len < 1024 {
        buf_len = 1024;
    }

    for _ in 0..8 {
        let mut buf = vec![0u8; buf_len as usize];
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let status = lookup(&mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut result);
        if status == libc::ERANGE {
            buf_len = buf_len.saturating_mul(2);
            continue;
        }
        if status != 0 || result.is_null() {
            // No entry: the caller decides the fallback (GNU failure
            // path keeps the word for `~user`; "/" for the bare `~`).
            return None;
        }
        let dir = unsafe { CStr::from_ptr(pwd.pw_dir) };
        return Some(dir.to_string_lossy().into_owned());
    }
    None
}

/// Windows has no system passwd database, so `~user` reads the winuxcmd
/// `/etc/passwd` convention: the file resolves through the same
/// shell_path_to_windows mapping the cd builtin uses, which means
/// `__RUBASH_SHELL_ROOT` / `RUBASH_ROOT` decide where
/// `/etc` lives. No passwd file ships with the repository — tests create
/// their own fixture under a temporary root and delete it afterwards.
#[cfg(not(unix))]
pub fn passwd_home_for_user<S: BuildHasher>(
    user: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    let path = crate::executor::path::shell_path_to_windows("/etc/passwd", env_vars);
    let content = std::fs::read_to_string(path).ok()?;
    passwd_home_from_content(&content, user)
}

/// passwd(5) line shape: name:password:uid:gid:gecos:home:shell. The home
/// field is index 5. Comment and empty lines are skipped. A matching entry
/// wins even with an empty home field, mirroring getpwnam handing back
/// whatever pw_dir holds.
#[cfg_attr(not(windows), allow(dead_code))]
fn passwd_home_from_content(content: &str, user: &str) -> Option<String> {
    content
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .find_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let _password = fields.next()?;
            let _uid = fields.next()?;
            let _gid = fields.next()?;
            let _gecos = fields.next()?;
            let home = fields.next()?;
            (name == user).then(|| home.to_string())
        })
}
