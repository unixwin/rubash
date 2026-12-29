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

// Keep #5378's check of the actual child environment. Supply #5197's
// case-insensitive shell lookup before consulting the session environment.
fn directory_value(
    name: &str,
    shell: &std::collections::HashMap<String, String, impl std::hash::BuildHasher>,
    session: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    shell
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
        .or_else(|| session(name))
        .or_else(|| {
            session(if name == "SystemRoot" {
                "SYSTEMROOT"
            } else {
                "windir"
            })
        })
}

#[cfg(windows)]
pub(crate) fn add_from_shell(child: &mut Command, shell: &crate::shell::var_table::VarTable) {
    add_system_directories(child, |name| {
        directory_value(
            name,
            shell,
            crate::executor::session_env::active_session_env_var,
        )
    });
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

    use std::collections::HashMap;

    fn clean_env_native_windows_pairs(
        explicit: &HashMap<String, String>,
        shell: &HashMap<String, String>,
    ) -> Vec<(String, String)> {
        let mut child = Command::new("node.exe");
        child.env_clear().envs(explicit);
        add_system_directories(&mut child, |name| directory_value(name, shell, |_| None));
        child
            .get_envs()
            .filter(|(key, _)| {
                !explicit
                    .keys()
                    .any(|name| key.to_string_lossy().eq_ignore_ascii_case(name))
            })
            .map(|(key, value)| {
                (
                    key.to_string_lossy().to_ascii_uppercase(),
                    value.unwrap().to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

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
