//! tilde module.
//!
//! GNU Bash source ownership:
// - lib/tilde/tilde.c
// - lib/tilde/tilde.h

use std::collections::HashMap;
use std::hash::BuildHasher;

pub const QUOTED_ASSIGNMENT_VALUE: char = crate::executor::markers::QUOTED_WORD_VALUE_PREFIX;

/// The home directory tilde expansion glues, with GNU's missing-vs-empty
/// distinction preserved. GNU lib/tilde/tilde.c:344-356 (tilde_expand_word):
/// a leading `~` or `~/` is *always* translated to `sh_get_env_value("HOME")`
/// — variables.c get_string_value reads the CURRENT variable cell at every
/// expansion, and an existing-but-EMPTY value is still a value (the glue then
/// yields the bare suffix, so `cd ~` becomes `cd ""` and reports "null
/// directory", builtins/cd.def:338). Only a MISSING variable reaches the
/// fallback chain — tilde.c:349-350 consults APPDATA on _WIN32, and
/// tilde.c:354-356 sh_get_home_dir (variables.c:736) reads the passwd
/// database, which is fixed for the uid and never tracks a reassigned $HOME.
/// Rubash's stand-in for that fallback on Windows is USERPROFILE. On
/// Unix the fallback is the real passwd lookup GNU performs:
/// sh_get_home_dir returns current_user.home_dir, which
/// get_current_user_info (shell.c:1878) fills from
/// `getpwuid (current_user.uid)` — pw_dir when an entry exists, and
/// `"/"` when the uid has no passwd entry at all (rubash#1908).
pub(crate) fn tilde_home<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> Option<String> {
    if let Some(home) = env_vars.get("HOME") {
        return Some(home.clone());
    }
    // USERPROFILE is a Windows-only fallback; it is not a shell variable
    // that can be unset, so the env::var fallback is safe there. Unix
    // never consults it (a stray USERPROFILE exported by cross-platform
    // tooling must not hijack `~`).
    #[cfg(windows)]
    {
        if let Some(home) = env_vars.get("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(home.clone());
        }
        crate::executor::session_env::active_session_env_var("USERPROFILE")
            .filter(|value| !value.is_empty())
    }
    #[cfg(unix)]
    {
        // GNU's chain ends at the passwd database for the CURRENT uid;
        // a uid with no entry still yields a value — "/" (shell.c
        // get_current_user_info's no-entry arm) — so the bare `~` is
        // never left without its GNU home source on unix.
        Some(passwd_home_for_current_user().unwrap_or_else(|| "/".to_string()))
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

/// Same value as `tilde_home`, flattened for callers (readline's ~/.inputrc,
/// the `$(cd`/`pwd` fast path) that want "" when no home source exists.
pub fn home_value<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    tilde_home(env_vars).unwrap_or_default()
}

pub fn expand_word_prefix<S: BuildHasher>(
    word: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    if let Some(rest) = word.strip_prefix("~/") {
        return Some(format!("{}/{}", home_value(env_vars), rest));
    }

    if let Some(expanded) = special_tilde_expansion(word, env_vars) {
        return expanded;
    }

    match word {
        "~" => Some(home_value(env_vars)),
        "~+" => env_vars.get("PWD").cloned(),
        "~-" => env_vars.get("OLDPWD").cloned(),
        _ => expand_user_tilde_word(word, env_vars),
    }
}

/// GNU subst.c:11497-11512 (expand_word_internal, case '~'): tilde
/// expansion is one pass INSIDE the word walk, not a whole-word
/// rewrite. This splits a cooked word into its tilde prefix and the
/// remainder: the prefix ends at the first `/`
/// (general.c:1210 bash_tilde_find_word's scan boundary), the caller
/// joins the resolved prefix as a quoted string
/// ([`protect_tilde_prefix`], subst.c:11862 add_quoted_string) and
/// expands the remainder through the ordinary word pipeline.
///
/// Returns None when the word has no tilde prefix or the prefix does
/// not resolve: GNU's tilde_expand then returns the word unchanged
/// and the walk continues over the whole word (an unresolved `~$u`
/// still expands `$u`), which the caller's fall-through reproduces.
/// The quote veto (a quote character or backslash inside the prefix
/// region makes bash_tilde_find_word return *lenp == 0) is NOT
/// decided here: the cooked word has already lost the quote
/// characters, so the lexer computes the verdict where the raw word
/// exists and carries it in-band as QUOTED_WORD_PREFIX — vetoed words
/// never reach this function.
pub fn tilde_prefix_split<'a, S: BuildHasher>(
    word: &'a str,
    env_vars: &HashMap<String, String, S>,
) -> Option<(String, &'a str)> {
    let rest = word.strip_prefix('~')?;
    let (span, remainder) = match rest.find('/') {
        Some(index) => (&word[..index + 1], &word[index + 1..]),
        None => (word, ""),
    };
    let value = if span == "~" {
        tilde_home(env_vars)?
    } else if let Some(resolved) = special_tilde_expansion(span, env_vars) {
        resolved?
    } else {
        expand_user_tilde_word(span, env_vars)?
    };
    Some((value, remainder))
}

/// The protection GNU gives the expanded tilde prefix:
/// add_quoted_string (subst.c:11862) runs it through quote_string
/// (subst.c:4773), CTLESC-protecting every character, so the prefix
/// neither field-splits nor pathname-expands. Rubash splits that
/// protection across its two carriers exactly as it does for quoted
/// literal text: IFS characters take IFS_GLUE (the field splitter's
/// carrier, via markers::protect_ifs_chars) and glob metacharacters
/// take CTLESC (the glob layer's carrier).
pub fn protect_tilde_prefix(value: &str, ifs: &str) -> String {
    let protected = crate::executor::markers::protect_ifs_chars(value, ifs);
    if !protected.contains(['*', '?', '[']) {
        return protected;
    }
    let mut output = String::with_capacity(protected.len() + 4);
    let mut prev_glued = false;
    for ch in protected.chars() {
        if ch == crate::executor::markers::IFS_GLUE {
            prev_glued = true;
            output.push(ch);
            continue;
        }
        // A glue-preceded char is already spoken for: the splitter
        // consumes the glue on this char, and a CTLESC behind it
        // would reach the field as data.
        if matches!(ch, '*' | '?' | '[') && !prev_glued {
            output.push(crate::executor::markers::CTLESC);
        }
        prev_glued = false;
        output.push(ch);
    }
    output
}

/// GNU general.c:1120 bash_special_tilde_expansions (the tilde
/// preexpansion hook) + builtins/pushd.def:620 get_dirstack_from_string:
/// the special tilde prefixes are `+` ($PWD), `-` ($OLDPWD), and a
/// sign-or-digit-leading ALL-DIGIT prefix resolved against the
/// directory stack (`+N` and bare `N` count from the top — index 0
/// binds $PWD itself, not the stored top — and `-N` counts from the
/// bottom, so `-0` is the oldest entry and the count that reaches the
/// list's far end binds $PWD again). The whole prefix up to the first `/` must be the
/// sign+digits form; an out-of-range index fails the expansion and the
/// caller keeps the word verbatim (get_dirstack_from_string returns
/// NULL exactly like a failed getpwnam).
///
/// Returns Some(Some(value)) when the prefix resolves, Some(None) when
/// the prefix is a special form that cannot resolve (keep the word
/// verbatim), and None when the prefix is not a special form at all
/// (the caller falls through to the `~user` lookup).
pub fn special_tilde_expansion<S: BuildHasher>(
    word: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<Option<String>> {
    let rest = word.strip_prefix('~')?;
    // Integration merge (k2 #1232 + k3 #1244): GNU also ends the special
    // prefix at a ':' and glues the rest verbatim in word position
    // (`~+1:sub` -> "<stack[1]>:sub", `~2:y` -> "<stack[2]>:y" — verified
    // against GNU bash 5.3.20). Assignment values reach this function one
    // ':'-separated segment at a time, so a ':' here is always a word tail.
    let (head, tail) = match rest.find(['/', ':']) {
        Some(index) => (&rest[..index], Some(&rest[index..])),
        None => (rest, None),
    };
    let value = match head {
        "+" => env_vars.get("PWD").cloned(),
        "-" => env_vars.get("OLDPWD").cloned(),
        _ => {
            let (from_right, digits) = if let Some(digits) = head.strip_prefix('-') {
                (true, digits)
            } else if let Some(digits) = head.strip_prefix('+') {
                (false, digits)
            } else {
                (false, head)
            };
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let count: usize = digits.parse().ok()?;
            // GNU get_dirstack_from_string (builtins/pushd.def:620)
            // walks pushd_directory_list plus $PWD — never the working
            // directory: an index landing on element 0 (ind==0 from the
            // top, or ind==directory_list_offset counting the stored
            // list from the bottom) binds $PWD verbatim, and only the
            // pushed elements in between come from the stored list.
            // Composing from the carrier + $PWD (rather than from
            // load_stack's validated element 0) keeps a forged $PWD
            // visible exactly where GNU shows it — ~+0 after
            // `PWD=/elsewhere` expands to /elsewhere while dirs still
            // shows the real cwd (rubash#2408).
            let carrier = crate::builtins::pushd::load_stack_carrier(env_vars);
            // The virtual stack: the carrier when one exists, else
            // just the (unstored) current directory.
            let stack_len = if carrier.is_empty() { 1 } else { carrier.len() };
            let dir = if (count == 0 && !from_right) || (from_right && count == stack_len - 1) {
                env_vars.get("PWD")
            } else if from_right && count < stack_len - 1 {
                // list[count] read oldest-first is virtual index
                // stack_len-1-count.
                carrier.get(stack_len - 1 - count)
            } else if !from_right {
                carrier.get(count)
            } else {
                None
            };
            match dir {
                Some(dir) => Some(dir.clone()),
                None => return Some(None),
            }
        }
    };
    match value {
        Some(value) => Some(Some(match tail {
            Some(tail) => format!("{value}{tail}"),
            None => value,
        })),
        None => Some(None),
    }
}

/// GNU lib/tilde/tilde.c:361-410: `~user` and `~user/rest` resolve the user
/// through getpwnam and glue the passwd home directory with the rest of the
/// word. The user name ends at the first unquoted `/` or `:`, and the
/// remainder glues verbatim (GNU: `echo ~root:sub` prints `/root:sub`). A
/// user that cannot be found returns None, and the caller keeps the word
/// verbatim (GNU savestring(filename)).
fn expand_user_tilde_word<S: BuildHasher>(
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

mod assignment;

pub(crate) use assignment::expand_tilde_segment;
pub use assignment::{
    assignment_value_needs_tilde_expansion, expand_assignment_tilde_value, expand_assignment_value,
    expand_assignment_value_protected, expand_unquoted_tildes_in_raw_assignment_rhs,
    strip_assignment_quote_marker,
};

#[cfg(test)]
#[path = "../tests.rs"]
mod tests;
