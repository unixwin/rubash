use std::process::Command;

#[cfg(unix)]
#[test]
fn issue5189_unix_clean_env_stays_empty() {
    if !std::path::Path::new("/usr/bin/env").is_file() {
        return;
    }
    for script in ["(exec -c /usr/bin/env)", "env -i /usr/bin/env", "env -i"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .arg("-c")
            .arg(script)
            .env("SYSTEMROOT", "C:\\WINDOWS")
            .env("WINDIR", "C:\\WINDOWS")
            .output()
            .expect("run rubash");
        assert!(
            output.status.success(),
            "script {script:?} failed: {:?}",
            output.status.code()
        );
        // Runners may have high fds open that rubash forwards via internal
        // __RUBASH_FD_* carriers during `(exec -c ...)`; ensure no ordinary
        // env var (especially SYSTEMROOT or WINDIR) leaks into clean env.
        let stdout = String::from_utf8_lossy(&output.stdout);
        let leaked: Vec<&str> = stdout
            .lines()
            .filter(|line| !line.starts_with("__RUBASH_FD_"))
            .collect();
        assert_eq!(
            leaked,
            Vec::<&str>::new(),
            "Unix clean env must remain empty for {script:?}, got {stdout:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn issue5189_windows_clean_env_provides_systemroot_and_windir_to_native_child() {
    for script in [
        r#"(exec -c cmd.exe /d /c "echo SR=%SYSTEMROOT% WD=%WINDIR% AP=%APPDATA%")"#,
        r#"env -i cmd.exe /d /c "echo SR=%SYSTEMROOT% WD=%WINDIR% AP=%APPDATA%""#,
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .arg("-c")
            .arg(script)
            .output()
            .expect("run rubash");
        assert!(
            output.status.success(),
            "script {script:?} failed: stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("SR=%SYSTEMROOT%") && !stdout.contains("WD=%WINDIR%"),
            "expected SYSTEMROOT and WINDIR to be set for {script:?}, got {stdout:?}"
        );
        assert!(
            stdout.contains("AP=%APPDATA%"),
            "APPDATA must not be injected into clean env for {script:?}, got {stdout:?}"
        );
    }

    let override_out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(r#"env -i SYSTEMROOT='C:\CustomRoot' cmd.exe /d /c "echo SR=%SYSTEMROOT%""#)
        .output()
        .expect("run rubash");
    assert!(override_out.status.success());
    assert!(
        String::from_utf8_lossy(&override_out.stdout).contains(r"SR=C:\CustomRoot"),
        "explicit SYSTEMROOT override must win, got {:?}",
        String::from_utf8_lossy(&override_out.stdout)
    );
}
