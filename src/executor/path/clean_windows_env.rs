//! Native Windows startup needs the system directories even when the
//! caller requests an empty export list (exec.def:202 exec_builtin).
use std::process::Command;

/// Classify the image selected after shebang rewriting. Namespace bridges
/// preserve POSIX path values but still start through the Win32 loader.
/// Shell wrappers and WinuxCmd applets retain their clean POSIX environment.
#[cfg(windows)]
pub(crate) fn child_needs_windows_system_directories<S: std::hash::BuildHasher>(
    child: &Command,
    used_shell: bool,
    shell_env: &std::collections::HashMap<String, String, S>,
) -> bool {
    !used_shell
        && !super::command_spawn::posix_aware_child(
            std::path::Path::new(child.get_program()),
            shell_env,
        )
}

// The session view can mask both inherited names after an unset. Query
// the OS independently of shell exports for the native loader defaults.
#[cfg(windows)]
pub(crate) fn apply_system_directories(child: &mut Command) {
    add_system_directories(
        child,
        system_directory().as_deref(),
        crate::executor::session_env::active_session_env_var,
    );
}

#[cfg(windows)]
fn system_directory() -> Option<String> {
    use windows_sys::Win32::Foundation::MAX_PATH;
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

    let mut buffer = [0u16; MAX_PATH as usize + 1];
    // SAFETY: the buffer holds the advertised number of writable WCHARs.
    let len =
        unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len > 0 && len < buffer.len() {
        return String::from_utf16(&buffer[..len]).ok();
    }
    None
}

fn add_system_directories(
    child: &mut Command,
    directory: Option<&str>,
    fallback: impl Fn(&str) -> Option<String>,
) {
    for name in ["SystemRoot", "WINDIR"] {
        // env -i assignments have already been installed. Even an explicit
        // empty value wins, regardless of the case used for its name.
        if child
            .get_envs()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if let Some(value) = directory {
            child.env(name, value);
        } else if let Some(value) = fallback(name).filter(|s| !s.is_empty() && !s.contains('\0')) {
            child.env(name, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue5189_clean_native_child_only_gets_system_directories() {
        let mut child = Command::new("node.exe");
        child.env_clear();
        add_system_directories(&mut child, Some(r"C:\Windows"), |_| {
            panic!("session lookup")
        });
        assert_eq!(child.get_envs().count(), 2);
        for name in ["SystemRoot", "WINDIR"] {
            assert!(child
                .get_envs()
                .any(|(k, v)| k == name && v == Some(std::ffi::OsStr::new(r"C:\Windows"))));
        }
    }

    #[test]
    fn issue5189_partial_override_keeps_empty_value_and_supplies_missing_root() {
        let mut child = Command::new("node.exe");
        child.env_clear().env("WinDir", "");
        add_system_directories(&mut child, Some(r"D:\Windows"), |_| None);
        assert_eq!(child.get_envs().count(), 2);
        assert!(child
            .get_envs()
            .any(|(key, value)| key == "WinDir" && value == Some(std::ffi::OsStr::new(""))));
        assert!(child.get_envs().any(|(key, value)| key == "SystemRoot"
            && value == Some(std::ffi::OsStr::new(r"D:\Windows"))));
    }

    #[test]
    fn issue5189_explicit_env_assignments_win_case_insensitively() {
        let mut child = Command::new("node.exe");
        child
            .env_clear()
            .env("SYSTEMROOT", "custom")
            .env("WinDir", "");
        add_system_directories(&mut child, None, |_| panic!("explicit variable"));
        assert_eq!(child.get_envs().count(), 2);
    }
}
