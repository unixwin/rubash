//! Native Windows startup needs the system directories even when the
//! caller requests an empty export list (exec.def:202 exec_builtin).
use std::process::Command;

pub(crate) fn add_system_directories(child: &mut Command, lookup: impl Fn(&str) -> Option<String>) {
    for name in ["SystemRoot", "WINDIR"] {
        // env -i assignments have already been installed. Even an explicit
        // empty value wins, regardless of the case used for its name.
        if child
            .get_envs()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if let Some(value) = lookup(name).filter(|s| !s.is_empty() && !s.contains('\0')) {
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
        add_system_directories(&mut child, |_| Some(r"C:\Windows".into()));
        assert_eq!(child.get_envs().count(), 2);
        for name in ["SystemRoot", "WINDIR"] {
            assert!(child
                .get_envs()
                .any(|(k, v)| k == name && v == Some(std::ffi::OsStr::new(r"C:\Windows"))));
        }
    }

    #[test]
    fn issue5189_explicit_env_assignments_win_case_insensitively() {
        let mut child = Command::new("node.exe");
        child
            .env_clear()
            .env("SYSTEMROOT", "custom")
            .env("WinDir", "");
        add_system_directories(&mut child, |_| panic!("explicit variable"));
        assert_eq!(child.get_envs().count(), 2);
    }
}
