//! Shell environment, filesystem, and display-path helpers for `cd`.

use crate::executor::path::shell_path_to_windows;
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::{Component, Path, PathBuf};

pub(in crate::builtins::cd) fn shell_var<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> Option<String> {
    // HOME and OLDPWD are shell variables managed by the shell itself
    // (unset removes them from env_vars). On Windows, env::var still
    // returns the original process value after unset because
    // apply_required_windows_child_environment re-adds HOME from
    // USERPROFILE. So for HOME and OLDPWD, only check env_vars.
    if name == "HOME" || name == "OLDPWD" {
        return env_vars
            .get(name)
            .cloned()
            .filter(|value| !value.is_empty());
    }
    env_vars
        .get(name)
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var(name))
        .filter(|value| !value.is_empty())
}

pub(in crate::builtins::cd) fn filesystem_path_for_display<S: BuildHasher>(
    dir: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows(dir, env_vars)
}

/// rubash#3372: the filesystem path for a cd operand that may carry
/// raw-byte transport. The operand is folded before this point, so a
/// raw byte 0x9C and a genuine U+009C reach here as the same folded
/// string — and `shell_path_to_windows` would open the UTF-8 spelling
/// (C2 9C) for both, where GNU's change_to_directory (builtins/cd.def,
/// chdir on the verbatim bytes) enters the raw-byte directory. When
/// the pre-fold word carried transport, `byte_spelling` holds its exact
/// bytes (`transport_name_spelling_bytes`, computed before the fold —
/// the same pre-fold spelling the redirect faces record); on unix those
/// bytes ARE the path (the redirect faces' `transport_spelling_path`
/// rule: no mapping is applied to a recorded byte spelling). Without
/// transport the folded road is unchanged, so a genuine non-ASCII name
/// keeps its UTF-8 bytes. Off unix the folded string is already the
/// WTF-8 spelling, so the spelling is ignored there.
pub(in crate::builtins::cd) fn cd_filesystem_path<S: BuildHasher>(
    byte_spelling: Option<&[u8]>,
    folded: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    #[cfg(unix)]
    if let Some(spelling) = byte_spelling {
        use std::os::unix::ffi::OsStrExt;
        return PathBuf::from(std::ffi::OsStr::from_bytes(spelling));
    }
    let _ = byte_spelling;
    filesystem_path_for_display(folded, env_vars)
}

pub(in crate::builtins::cd) fn set_shell_env(env_vars: &mut VarTable, name: &str, value: String) {
    // Gated like every other mirror (#916): PWD/OLDPWD are always special,
    // so behavior is unchanged, but future callers inherit the gate.
    env_vars.insert(name.to_string(), value.clone());
    crate::executor::local_helpers::set_session_env(name, &value);
}

pub(in crate::builtins::cd) fn shell_display_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if value.is_empty() {
        "/".to_string()
    } else {
        windows_slash_drive_display_to_native(&value).unwrap_or(value)
    }
}

/// OLDPWD carries the previous *logical* PWD value verbatim (builtins/cd.def:
/// `set_working_directory` stores the old `$PWD` string). It must not be
/// routed through `shell_display_path`, whose slash-drive→native bridge
/// would rewrite `/c/Users/...` into `C:/Users/...` and desynchronize
/// `OLDPWD` from the value `$PWD` held.
pub(in crate::builtins::cd) fn logical_pwd_var_display(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if value.is_empty() {
        "/".to_string()
    } else {
        value
    }
}

pub(super) fn windows_slash_drive_display_to_native(path: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }

    let bytes = path.as_bytes();
    if bytes.len() == 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
        let drive = char::from(bytes[1]).to_ascii_uppercase();
        return Some(format!("{drive}:/"));
    }
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[2] == b'/' && bytes[1].is_ascii_alphabetic() {
        let drive = char::from(bytes[1]).to_ascii_uppercase();
        return Some(format!("{drive}:{}", &path[2..]));
    }

    None
}

pub(super) fn normalize_logical_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::RootDir | Component::Prefix(_) | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        normalized
    }
}

pub(super) fn normalize_logical_display(path: &str) -> String {
    let mut parts = Vec::new();
    let absolute = path.starts_with('/');

    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }

    let normalized = parts.join("/");
    if absolute {
        format!("/{normalized}")
    } else if normalized.is_empty() {
        ".".to_string()
    } else {
        normalized
    }
}

pub(super) fn path_display_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
