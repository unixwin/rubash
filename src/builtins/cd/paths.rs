use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::{Component, Path, PathBuf};

pub(super) fn starts_with_dot_component(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::CurDir | Component::ParentDir)
    )
}

pub(super) fn current_logical_pwd<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> PathBuf {
    if let Some(pwd) = shell_var(env_vars, "PWD") {
        if cfg!(windows) && pwd.starts_with('/') {
            return PathBuf::from(pwd);
        }

        let path = PathBuf::from(pwd);
        if path.is_absolute() {
            return path;
        }
    }

    // G-02: the no-$PWD fallback is the session's physical cwd, not the
    // process cwd.
    cwd.to_path_buf()
}

/// The shell's VALIDATED logical cwd — the base `cd` builds a logical
/// destination from. GNU builtins/cd.def change_to_directory makes the
/// new path absolute against the_current_working_directory, never
/// against the raw $PWD variable: a user assignment to $PWD
/// desynchronizes the variable, and bash keeps building from the
/// validated value until the next successful cd rebinds the variable
/// from it (bindpwd, cd.def:136 — which still records the RAW old
/// variable in OLDPWD, so current_logical_pwd keeps that job). rubash
/// keeps no separate validated store, so the value is recomputed here
/// with the same same-directory judgment pwd's logical face uses
/// (logical_pwd_if_current) — itself the runtime form of the check
/// variables.c set_pwd applies to an imported $PWD at startup
/// (ABSPATH + same_file(temp_string, ".")): $PWD when it names the
/// session's current directory, the physical session cwd otherwise
/// (rubash#2143).
pub(crate) fn validated_logical_pwd<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> PathBuf {
    if let Some(logical) = crate::builtins::pwd::logical_pwd_if_current(cwd, env_vars) {
        return PathBuf::from(logical);
    }

    if cfg!(windows) && env_vars.contains_key("__RUBASH_PHYSICAL_PWD") {
        // Bridge state (see logical_posix_test_dir in cd.rs): the
        // session's logical names have no physical directory to
        // validate against, so a '/'-spelled $PWD stays the logical
        // truth exactly as current_logical_pwd has always treated it.
        if let Some(pwd) = shell_var(env_vars, "PWD") {
            if pwd.starts_with('/') {
                return PathBuf::from(pwd);
            }
        }
    }

    cwd.to_path_buf()
}

pub(super) fn logical_destination(old_pwd: &Path, target: &Path) -> PathBuf {
    let combined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        old_pwd.join(target)
    };

    normalize_logical_path(&combined)
}

fn is_clean_unix_abs_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'/') {
        return false;
    }
    if bytes.len() == 1 {
        return true;
    }
    if bytes[bytes.len() - 1] == b'/' {
        return false;
    }
    // Reject `//`, `\`, `/.` (covers `/.` and `/..`).
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            return false;
        }
        if b == b'/' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'/' || next == b'.' {
                return false;
            }
        }
        i += 1;
    }
    true
}

pub(super) fn logical_destination_display(old_pwd: &Path, target: &Path) -> String {
    if !cfg!(windows) {
        if let Some(t) = target.to_str() {
            if is_clean_unix_abs_path(t) {
                return t.to_string();
            }
        }
        let target_display = path_display_text(target);
        let absolute_target = target.is_absolute() || target_display.starts_with('/');
        let slash_evidence_owned;
        let slash_evidence = if absolute_target {
            target_display.as_str()
        } else {
            slash_evidence_owned = path_display_text(old_pwd);
            slash_evidence_owned.as_str()
        };
        return preserve_leading_double_slash(
            slash_evidence,
            &shell_display_path(&logical_destination(old_pwd, target)),
        );
    }

    let target_display = path_display_text(target);
    let old_display = path_display_text(old_pwd);
    // The raw combined text is the only place the exactly-two-slashes
    // prefix survives; both Path::components and split('/') erase it.
    let absolute_target = target.is_absolute() || target_display.starts_with('/');
    let slash_evidence = if absolute_target {
        target_display.as_str()
    } else {
        old_display.as_str()
    };

    let normalized = if absolute_target {
        normalize_logical_display(&target_display)
    } else {
        let combined_raw = format!("{old_display}/{target_display}");
        normalize_logical_display(&combined_raw)
    };
    let normalized = windows_slash_drive_display_to_native(&normalized).unwrap_or(normalized);
    preserve_leading_double_slash(slash_evidence, &normalized)
}

/// The existence half of GNU's logical canonicalization, which the
/// textual destination above cannot express: lib/sh/pathcanon.c
/// sh_canonpath runs cd's logical mode with PATH_CHECKEXISTS |
/// PATH_CHECKDOTDOT — every real component is stat-checked as a
/// directory the moment it is appended, and the accumulated path is
/// stat-checked again before a `..` chops its last component, so a
/// component the textual walk ERASES must still name an existing
/// directory or canonpath returns NULL. change_to_directory
/// (builtins/cd.def) then adjudicates by the verbatim chdir, never by
/// the canonical form. The surviving components need no check here —
/// the destination probe's canonicalize walks them through the
/// kernel — so this walk replays only the erasures: it rebuilds the
/// combined spelling's component stack exactly as
/// logical_destination_display does, and each time a `..` would pop a
/// component, the accumulated prefix (that component included) must
/// resolve to an existing directory. A `..` at the stack floor pops
/// nothing and checks nothing (canonpath's dotdot watermark: the root
/// of a rooted spelling, or the leading `..` run of an unrooted one,
/// which canon keeps verbatim).
pub(super) fn logical_canon_erased_components_exist<S: BuildHasher>(
    old_pwd: &Path,
    target: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    // Fast path: without any `..` segment, sh_canonpath erases nothing.
    let target_may_have_dotdot = target.to_str().is_none_or(|s| s.contains(".."));
    let old_may_have_dotdot =
        !target.is_absolute() && old_pwd.to_str().is_none_or(|s| s.contains(".."));
    if !target_may_have_dotdot && !old_may_have_dotdot {
        return true;
    }
    let target_display = path_display_text(target);
    let old_display = path_display_text(old_pwd);
    let absolute_target = target.is_absolute() || target_display.starts_with('/');
    let combined_raw = if absolute_target {
        target_display.clone()
    } else {
        format!("{old_display}/{target_display}")
    };
    let rooted = combined_raw.starts_with('/');
    let mut stack: Vec<&str> = Vec::new();
    let mut floor = 0usize;
    for part in combined_raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if stack.len() > floor {
                    let prefix = if rooted {
                        format!("/{}", stack.join("/"))
                    } else {
                        stack.join("/")
                    };
                    let fs_path = filesystem_path_for_display(&prefix, env_vars);
                    if !std::fs::metadata(&fs_path)
                        .map(|meta| meta.is_dir())
                        .unwrap_or(false)
                    {
                        return false;
                    }
                    stack.pop();
                } else if !rooted {
                    stack.push("..");
                    floor = stack.len();
                }
            }
            other => stack.push(other),
        }
    }
    true
}

/// POSIX leaves the meaning of exactly two leading slashes
/// implementation-defined, and GNU bash preserves them through logical
/// path normalization — `cd //tmp` binds PWD=`//tmp`, and the prefix
/// behaves like a root of its own (`cd ..` from there yields `//`, not
/// `/`); three or more slashes collapse to one. On Windows this prefix
/// is the UNC root (rubash#1415). The component-wise normalizers cannot
/// represent it, so re-apply it from the raw combined text.
pub(crate) fn preserve_leading_double_slash(raw: &str, normalized: &str) -> String {
    let exactly_two = raw.starts_with("//") && !raw.starts_with("///");
    if exactly_two && normalized.starts_with('/') && !normalized.starts_with("//") {
        format!("/{normalized}")
    } else {
        normalized.to_string()
    }
}

#[path = "paths_display.rs"]
mod display;

pub(super) use crate::executor::path::shell_pwd_display_path;
pub(super) use display::{
    cd_filesystem_path, filesystem_path_for_display, logical_pwd_var_display, set_shell_env,
    shell_display_path, shell_var,
};
use display::{
    normalize_logical_display, normalize_logical_path, path_display_text,
    windows_slash_drive_display_to_native,
};

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::{logical_destination_display, shell_display_path};
    #[cfg(windows)]
    use std::path::Path;

    #[cfg(windows)]
    #[test]
    fn logical_destination_display_converts_slash_drive_to_native() {
        assert_eq!(
            logical_destination_display(Path::new("/c/Users/example"), Path::new("repo")),
            "C:/Users/example/repo"
        );
        assert_eq!(
            logical_destination_display(Path::new("/c/Users/example/repo"), Path::new("..")),
            "C:/Users/example"
        );
        assert_eq!(
            logical_destination_display(Path::new("C:/Users/example"), Path::new("repo")),
            "C:/Users/example/repo"
        );
    }

    #[cfg(windows)]
    #[test]
    fn shell_display_path_preserves_posix_bridge_but_not_slash_drive() {
        assert_eq!(
            shell_display_path(Path::new("/c/Users/example")),
            "C:/Users/example"
        );
        assert_eq!(shell_display_path(Path::new("/usr")), "/usr");
    }
}
