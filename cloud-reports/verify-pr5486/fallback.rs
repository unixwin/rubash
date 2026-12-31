// Append this file to clean_windows_env.rs on stdin for rustc --test.
// Exercise the real portable helper with injected lookup results.
#[cfg(test)]
mod verification_5486 {
    use super::{add_system_directories, Command};
    use std::ffi::OsStr;

    fn prepared() -> Command {
        let mut command = Command::new("recorder.exe");
        command.env_clear();
        command
    }

    #[test]
    fn failed_query_uses_each_session_name_separately() {
        let mut cmd = prepared();
        add_system_directories(&mut cmd, None, |key| {
            Some(
                match key {
                    "SystemRoot" => "D:/root",
                    "WINDIR" => "E:/windows",
                    _ => panic!("unexpected key {key}"),
                }
                .into(),
            )
        });
        assert_eq!(cmd.get_envs().count(), 2);
        for (key, val) in [("SystemRoot", "D:/root"), ("WINDIR", "E:/windows")] {
            assert!(cmd
                .get_envs()
                .any(|(k, v)| k == key && v == Some(OsStr::new(val))));
        }
    }

    #[test]
    fn failed_query_rejects_invalid_fallbacks_independently() {
        for bad in [None, Some(""), Some("a\0b")] {
            for rejected in ["WINDIR", "SystemRoot"] {
                let mut cmd = prepared();
                add_system_directories(&mut cmd, None, |key| {
                    if key == rejected {
                        bad.map(str::to_owned)
                    } else {
                        Some("good".into())
                    }
                });
                let entries: Vec<_> = cmd.get_envs().collect();
                assert_eq!(entries.len(), 1);
                assert_ne!(entries[0].0, rejected);
                assert_eq!(entries[0].1, Some(OsStr::new("good")));
            }
        }
    }

    #[test]
    fn failed_query_respects_explicit_empty_override() {
        let mut cmd = prepared();
        cmd.env("sYsTeMrOoT", "");
        add_system_directories(&mut cmd, None, |key| {
            assert_eq!(key, "WINDIR");
            Some("W:/session".into())
        });
        assert_eq!(cmd.get_envs().count(), 2);
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "sYsTeMrOoT" && v == Some(OsStr::new(""))));
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "WINDIR" && v == Some(OsStr::new("W:/session"))));
    }
}
