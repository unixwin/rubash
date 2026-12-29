use super::*;

fn run(args: &[&str]) -> (i32, String, String) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let status = execute_with_io(args.iter().copied(), &mut stdout, &mut stderr).unwrap();

    (
        status,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[test]
#[cfg(unix)]
fn same_file_compares_device_and_inode() {
    // rubash#3575: the POSIX arm's judgment — the same directory
    // (even spelled through a symlink) is true; a different
    // directory or any unstatable side is false.
    let base = env::temp_dir().join(format!("rubash-pwd-samefile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("a")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    let env_vars = HashMap::new();
    let a = base.join("a").to_string_lossy().into_owned();
    let b = base.join("b").to_string_lossy().into_owned();
    let gone = base.join("gone").to_string_lossy().into_owned();
    assert!(same_file(base.join("a").as_path(), &a, &env_vars));
    assert!(!same_file(base.join("a").as_path(), &b, &env_vars));
    assert!(!same_file(base.join("a").as_path(), &gone, &env_vars));
    assert!(!same_file(base.join("gone").as_path(), &a, &env_vars));
    std::os::unix::fs::symlink("a", base.join("link")).unwrap();
    let link = base.join("link").to_string_lossy().into_owned();
    assert!(same_file(base.join("a").as_path(), &link, &env_vars));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn accepts_logical_and_physical_options() {
    assert_eq!(run(&["-L"]).0, EXECUTION_SUCCESS);
    assert_eq!(run(&["-P"]).0, EXECUTION_SUCCESS);
    assert_eq!(run(&["-LP"]).0, EXECUTION_SUCCESS);
}

#[test]
fn rejects_invalid_options() {
    let (status, stdout, stderr) = run(&["-x"]);

    assert_eq!(status, EX_USAGE);
    assert!(stdout.is_empty());
    assert!(stderr.contains("invalid option"));
}

#[cfg(windows)]
#[test]
fn issue659_physical_mode_strips_verbatim_cwd_prefix() {
    // unixwin/niubash#659: the session cwd field can hold
    // canonicalize's extended-length form (\\?\C:\...) when a probe
    // result reaches it; `pwd -P` must still print the POSIX
    // /<drive>/... getcwd form, never `//?/...`.
    let native = env::temp_dir();
    let verbatim = std::path::PathBuf::from(format!(r"\\?\{}", native.to_string_lossy()));
    let env_vars = HashMap::new();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let outcome = execute_with_env_and_io(
        ["-P"].iter().copied(),
        &env_vars,
        &verbatim,
        None,
        &mut stdout,
        &mut stderr,
    )
    .unwrap();
    assert_eq!(outcome.status, EXECUTION_SUCCESS);
    let printed = String::from_utf8(stdout).unwrap();
    assert!(!printed.contains('?'), "{printed}");
    assert!(printed.starts_with('/'), "{printed}");
}

#[cfg(windows)]
#[test]
fn physical_mode_reports_physical_cwd() {
    // Physical mode prints get_working_directory in the one canonical
    // POSIX /<drive>/... form (GNU pwd.def, rubash#537).
    let old_pwd = env::var_os("PWD");
    env::set_var("PWD", "/usr");
    let expected = crate::executor::path::shell_pwd_display_path(&shell_display_path(
        &env::current_dir().unwrap(),
    ));

    let (_, stdout, _) = run(&["-P"]);

    assert_eq!(stdout, format!("{expected}\n"));
    match old_pwd {
        Some(value) => env::set_var("PWD", value),
        None => env::remove_var("PWD"),
    }
}

#[cfg(windows)]
#[test]
fn logical_mode_prints_bridged_name_in_bridge_state() {
    // After cd's Windows bridge branch (`cd /` with no configured
    // shell root; popd's bridged inner cd is the twin), the
    // session's logical position is the bridged POSIX name: $PWD
    // and the stored logical cwd hold it, __RUBASH_PHYSICAL_PWD
    // marks the state, and the physical cwd field deliberately
    // stayed in the real directory. Logical pwd must print the
    // bridged name, not the physical directory — the shape the
    // redir goldens slice records (redir6.sub: `cd /`, `pwd`).
    let cwd = env::temp_dir();
    let mut env_vars = HashMap::new();
    env_vars.insert("PWD".to_string(), "/".to_string());
    env_vars.insert("__RUBASH_PHYSICAL_PWD".to_string(), "/".to_string());
    for args in [&["-L"][..], &[][..]] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let outcome = execute_with_env_and_io(
            args.iter().copied(),
            &env_vars,
            &cwd,
            Some("/"),
            &mut stdout,
            &mut stderr,
        )
        .unwrap();
        assert_eq!(outcome.status, EXECUTION_SUCCESS);
        assert_eq!(String::from_utf8(stdout).unwrap(), "/\n");
    }

    // Negative control: the same values WITHOUT the bridge marker
    // are a desynchronized $PWD, not a bridge state — the face
    // must not print the stored spelling; it derives the physical
    // directory instead (rubash#2797).
    env_vars.remove("__RUBASH_PHYSICAL_PWD");
    let expected = crate::executor::path::shell_pwd_display_path(&shell_display_path(&cwd));
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let outcome = execute_with_env_and_io(
        ["-L"].iter().copied(),
        &env_vars,
        &cwd,
        Some("/"),
        &mut stdout,
        &mut stderr,
    )
    .unwrap();
    assert_eq!(outcome.status, EXECUTION_SUCCESS);
    assert_eq!(String::from_utf8(stdout).unwrap(), format!("{expected}\n"));
}

#[cfg(windows)]
#[test]
fn logical_mode_resolves_pwd_against_executor_shell_root() {
    let root = env::temp_dir().join("rubash-pwd-logical-root");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("etc")).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PWD".to_string(), "/etc".to_string());
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    assert_eq!(
        logical_pwd_if_current(&root.join("etc"), &env_vars),
        Some("/etc".to_string())
    );

    // /tmp is the per-user temp namespace even with a shell root set
    // (unixwin/niubash#94): with no TMPDIR it resolves to the process
    // temp dir, so a PWD of /tmp stays logical from there.
    env_vars.insert("PWD".to_string(), "/tmp".to_string());
    assert_eq!(
        logical_pwd_if_current(&env::temp_dir(), &env_vars),
        Some("/tmp".to_string())
    );

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn logical_mode_reports_posix_drive_pwd() {
    // GNU pwd.def echoes $PWD verbatim, in the ONE canonical POSIX
    // /<drive>/... spelling shared with the startup PWD and cd's
    // bindpwd value (rubash#537: no host path-style variable changes
    // this — the native D:/ spelling is retired from the engine).
    let old_pwd = env::var_os("PWD");
    let current = env::current_dir().unwrap();
    env::set_var("PWD", host_path_to_slash_drive(&current));

    let (_, stdout, _) = run(&[]);

    assert_eq!(stdout, format!("{}\n", host_path_to_slash_drive(&current)));
    match old_pwd {
        Some(value) => env::set_var("PWD", value),
        None => env::remove_var("PWD"),
    }
}
