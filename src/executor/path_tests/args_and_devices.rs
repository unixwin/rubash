use super::*;

#[test]
fn winuxcmd_installation_root_is_derived_from_canonical_and_legacy_paths() {
    let root = std::env::temp_dir().join("rubash-winuxcmd-installation-root");
    assert_eq!(
        winuxcmd_installation_root_from_path(&root.join("usr/bin/winuxcmd.exe")),
        root
    );
    assert_eq!(
        winuxcmd_installation_root_from_path(&root.join("usr/bin")),
        root
    );
    assert_eq!(
        winuxcmd_installation_root_from_path(&root.join("winuxcmd.exe")),
        root
    );
}

#[test]
fn dispatcher_command_name_strips_logical_bin_prefixes() {
    assert_eq!(dispatcher_command_name("head"), "head");
    assert_eq!(dispatcher_command_name("/bin/cat"), "cat");
    assert_eq!(dispatcher_command_name("/usr/bin/cat"), "cat");
    assert_eq!(dispatcher_command_name("/usr/local/bin/cat"), "cat");
}

#[cfg(windows)]
#[test]
fn windows_cmd_switches_are_not_mapped_into_shell_root() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );
    let program = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let args = vec!["/C".to_string(), "echo child".to_string()];
    let (command, _) =
        external_command_for_named_program(&program, Some("cmd.exe"), &args, &env_vars, false);
    let actual = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(actual, args);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_prefers_native_wrapper_before_extensionless_script() {
    let bin_dir = std::env::temp_dir().join("rubash-native-wrapper-before-script");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("code");
    let wrapper = bin_dir.join("code.cmd");
    fs::write(&script, "#!/usr/bin/env sh\n").unwrap();
    fs::write(&wrapper, "@echo off\r\n").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
    env_vars.insert("PATHEXT".to_string(), ".EXE;.PS1".to_string());

    assert_eq!(find_user_command("code", &env_vars), Some(wrapper));

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_prefers_ps1_before_extensionless_script() {
    let bin_dir = std::env::temp_dir().join("rubash-ps1-before-script");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("tool");
    let wrapper = bin_dir.join("tool.ps1");
    fs::write(&script, "#!/usr/bin/env sh\n").unwrap();
    fs::write(&wrapper, "Write-Output tool\r\n").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
    env_vars.insert("PATHEXT".to_string(), ".EXE".to_string());

    assert_eq!(find_user_command("tool", &env_vars), Some(wrapper));

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_extensionless_script_without_sh_falls_back_to_current_shell() {
    let bin_dir = std::env::temp_dir().join("rubash-extensionless-self-shell");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("code");
    fs::write(&script, "#!/usr/bin/env sh\n").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), String::new());

    let (command, used_shell) = external_command_for_program(&script, &[".".into()], &env_vars);
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(used_shell);
    assert_eq!(
        PathBuf::from(command.get_program()),
        std::env::current_exe().unwrap()
    );
    // The wrapper's script argument is the child shell's $0
    // (findcmd.c:395 + execute_cmd.c:6252), carried in forward-slash
    // form — not the resolved Windows backslash path.
    assert_eq!(
        args,
        vec![script.to_string_lossy().replace('\\', "/"), ".".into()]
    );

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_ps1_commands_run_through_powershell_file() {
    let bin_dir = std::env::temp_dir().join("rubash-powershell-bin");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let pwsh = bin_dir.join("pwsh");
    fs::write(&pwsh, "").unwrap();
    let script = bin_dir.join("probe.ps1");
    fs::write(&script, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());

    let (command, used_shell) =
        external_command_for_program(&script, &["one".into(), "two".into()], &env_vars);
    let expected_script = cmd_compatible_windows_path(&script)
        .to_string_lossy()
        .to_string();
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(PathBuf::from(command.get_program()), pwsh);
    assert_eq!(
        args,
        vec![
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            expected_script,
            "one".to_string(),
            "two".to_string(),
        ]
    );

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_translate_shell_display_paths() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("head.exe"),
        &["/c/Users/example/file.txt".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec![r"C:\Users\example\file.txt"]);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_preserve_native_literals_and_options() {
    let root = std::env::temp_dir().join("rubash-native-argv-literals");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("pwsh.exe"),
        &[
            "-Command".to_string(),
            r"Copy-Item full\bin\* smoke -Force".to_string(),
            "repos/nmap/nmap/contents/configure.ac?ref=v7.991".to_string(),
            "--send-only".to_string(),
            "/CN=test".to_string(),
        ],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    // push_external_args wraps wildcard-bearing argv in double quotes so
    // MSYS2/WinuxCmd-hosted children do not re-glob them (niubash#119):
    // `*` and `?` reach the child literally through CommandLineToArgvW.
    assert_eq!(
        args,
        vec![
            "-Command".to_string(),
            r#""Copy-Item full\bin\* smoke -Force""#.to_string(),
            r#""repos/nmap/nmap/contents/configure.ac?ref=v7.991""#.to_string(),
            "--send-only".to_string(),
            "/CN=test".to_string(),
        ]
    );
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_preserve_bare_drive_shaped_patterns() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &["/h/".to_string(), "--literal".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["/h/".to_string(), "--literal".to_string()]);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_translate_drive_shaped_uniformly() {
    // Option B (niubash#124(b)): native children translate drive-shaped
    // `/X/...` operands UNCONDITIONALLY — the pre-Option-B existence
    // gate turned one argv into `D:\a` + `/d/b` mixed dialect and left
    // a native child unable to address a not-yet-existing target (an
    // output file being created). Ambiguous operands (git pathspecs,
    // regexes) belong to POSIX-aware children, which now receive
    // verbatim argv (posix_aware_child); a native git.exe under the
    // MSYS model gets the converted spelling, exactly as Git Bash
    // hands native children converted paths (MSYS_NO_PATHCONV is the
    // documented user-side opt-out there; __RUBASH_ARGV_DIALECT=legacy
    // is ours).
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &["/h/not-a-real-pathspec".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["H:\\not-a-real-pathspec".to_string()]);

    // The legacy escape hatch restores the existence-gated behavior
    // (nonexistent drive-shaped operand stays verbatim).
    let mut legacy_env = HashMap::new();
    legacy_env.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let (command, _) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &["/h/not-a-real-pathspec".to_string()],
        &legacy_env,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(args, vec!["/h/not-a-real-pathspec".to_string()]);
}

#[cfg(windows)]
#[test]
fn issue779_drive_root_forms_stay_verbatim_for_native_children() {
    // niubash#779 (owner ruling 2026-11-01; R0 for the root forms plus
    // the R2 cleanup): root forms (`/X`, `/X/`) reach a native child
    // verbatim on EVERY drive. A root-form token is indistinguishable
    // from a switch in the receiving program's grammar (`/c` is both
    // the C-drive root spelling and cmd.exe's run-and-exit flag), and
    // the #779 experiment round killed every discriminating rule —
    // unconditional translation and the existence gate score
    // identically on the killing rows (`cmd /c`, `xcopy /D`,
    // `robocopy /E`). Drive c's root forms used to be the exception:
    // they fell through the funnel's root-form guard and translated
    // to `C:\`, which also corrupted data-shaped operands (below).
    // With-components forms keep translating (Option B); the
    // spellings that reach a drive root are `/X/.`, `/mnt/X/`, `X:/`.
    let env_vars = HashMap::new();
    let native = PathBuf::from("git.exe");
    for root_form in ["/c", "/c/", "/d", "/d/", "/C/"] {
        assert_eq!(
            child_argv(&native, &[root_form], &env_vars),
            vec![root_form.to_string()],
            "root form {root_form:?} must reach a native child verbatim"
        );
    }
    // Overreach guard: with-components drive forms still translate.
    assert_eq!(
        child_argv(&native, &["/c/Users"], &env_vars),
        vec![r"C:\Users".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/d/x"], &env_vars),
        vec![r"D:\x".to_string()]
    );
    // The data case the old drive-c exception corrupted: `tr` is not
    // one of the grammar-masked tools (grep/sed/awk/find/basename/
    // dirname), so a native tr's SET1 flows through the funnel — and
    // `/c/` as SET1 is data, not a path. It used to arrive as `C:\`.
    let tr = PathBuf::from("tr.exe");
    assert_eq!(
        child_argv(&tr, &["/c/", "X"], &env_vars),
        vec!["/c/".to_string(), "X".to_string()]
    );
}

#[cfg(windows)]
#[test]
fn windows_native_argv_never_mixed_dialect() {
    // Option B class invariant (niubash#124(b)): one invocation, one
    // dialect. A native child receiving a drive-shaped POSIX operand
    // pair (one existing, one missing) must see BOTH in Windows form —
    // never `D:\existing` + `/d/missing` mixed. This is the exact
    // reproducer class from the reopened report (mktemp -p / mv / cp
    // operands), pinned at the funnel boundary.
    let env_vars = HashMap::new();
    let base = std::env::temp_dir().join("rubash-optb-mixed");
    std::fs::create_dir_all(base.join("m")).unwrap();
    let drive = base.to_string_lossy().to_string();
    let drive = drive.trim_end_matches('\\').to_string();
    let drive_letter = drive.chars().next().unwrap().to_ascii_lowercase();
    let posix_existing = format!("/{}{}/m", drive_letter, &drive[2..]).replace('\\', "/");
    let posix_missing = format!("/{}{}/missing/x", drive_letter, &drive[2..]).replace('\\', "/");

    let (command, _) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &[posix_existing.clone(), posix_missing.clone()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(args.len(), 2, "both operands reach the child: {args:?}");
    for arg in &args {
        let bytes = arg.as_bytes();
        assert!(
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/'),
            "native child argv must be uniform Windows form, got {arg:?}"
        );
    }

    // POSIX-aware children now take the SAME uniform Windows form
    // (rubash#592: the per-child verbatim premise died with the
    // toolchain evidence — sed/du had no operand resolution, niugit
    // existence-gates it). One invocation, one dialect, every class:
    // both operands arrive as `D:\...` whether they exist or not.
    let (command, _) = external_command_for_program(
        &PathBuf::from(r"C:\t\winuxcmd\usr\bin\winuxcmd.exe"),
        &[posix_existing.clone(), posix_missing.clone()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(args.len(), 2, "both operands reach the child: {args:?}");
    for arg in &args {
        let bytes = arg.as_bytes();
        assert!(
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/'),
            "POSIX-aware child argv must be uniform Windows form, got {arg:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_repair_host_rewritten_drive_backslashes() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("where.exe"),
        &["C://Windows//System32".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["C:\\Windows\\System32".to_string()]);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_preserve_leading_backslash_data() {
    let root = std::env::temp_dir().join("rubash-preserve-backslash-argument");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("tr.exe"),
        &[" ".to_string(), r"\n".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec![" ".to_string(), r"\n".to_string()]);
}

#[cfg(windows)]
#[test]
fn windows_dispatcher_receives_original_command_name_before_arguments() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_named_program(
        Path::new(r"C:\tools\winuxcmd.exe"),
        Some("head"),
        &["-3000".to_string(), "input.txt".to_string()],
        &env_vars,
        false,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["head", "-3000", "input.txt"]);
}

#[cfg(windows)]
#[test]
fn windows_dispatcher_does_not_re_dispatch_itself() {
    let env_vars = HashMap::new();
    for command_name in ["winuxcmd", "winuxcmd.exe", r"C:\tools\winuxcmd.exe"] {
        let (command, used_shell) = external_command_for_named_program(
            Path::new(r"C:\tools\winuxcmd.exe"),
            Some(command_name),
            &["--version".to_string()],
            &env_vars,
            false,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec!["--version"], "command name: {command_name}");
    }
}

#[cfg(windows)]
#[test]
fn windows_unc_path_with_single_leading_backslash_is_restored() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // After shell backslash escaping, `\\DFDB-A1` becomes `\DFDB-A1`.
    // shell_path_to_windows should restore it to `\\DFDB-A1` (UNC).
    assert_eq!(
        shell_path_to_windows(r"\DFDB-A1", &env_vars),
        PathBuf::from(r"\\DFDB-A1")
    );
}

#[cfg(windows)]
#[test]
fn windows_unc_path_with_share_is_restored() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // `\DFDB-A1\share` after shell escaping should become UNC.
    assert_eq!(
        shell_path_to_windows(r"\DFDB-A1\share", &env_vars),
        PathBuf::from(r"\\DFDB-A1\share")
    );
}

#[cfg(windows)]
#[test]
fn windows_root_relative_drive_path_not_treated_as_unc() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // A path like `\C:\Users` with a drive letter after the first
    // backslash should NOT be treated as UNC.
    assert_eq!(
        shell_path_to_windows(r"\C:\Users", &env_vars),
        PathBuf::from(r"C:\Users")
    );
}

#[cfg(windows)]
#[test]
fn windows_bare_leading_backslash_becomes_unc_root() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // A bare single backslash should become UNC root.
    assert_eq!(shell_path_to_windows(r"\", &env_vars), PathBuf::from(r"\\"));
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_map_to_windows_drives() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // /mnt/c -> C:\
    assert_eq!(
        shell_path_to_windows("/mnt/c", &env_vars),
        PathBuf::from(r"C:\")
    );
    // /mnt/c/some/path -> C:\some\path
    assert_eq!(
        shell_path_to_windows("/mnt/c/some/path", &env_vars),
        PathBuf::from(r"C:\some\path")
    );
    // /mnt/d -> D:\
    assert_eq!(
        shell_path_to_windows("/mnt/d", &env_vars),
        PathBuf::from(r"D:\")
    );
    // /mnt/e/Users -> E:\Users
    assert_eq!(
        shell_path_to_windows("/mnt/e/Users", &env_vars),
        PathBuf::from(r"E:\Users")
    );
    // /mnt/z -> Z:\
    assert_eq!(
        shell_path_to_windows("/mnt/z", &env_vars),
        PathBuf::from(r"Z:\")
    );
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_are_case_insensitive() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // /mnt/C -> C:\ (uppercase drive letter)
    assert_eq!(
        shell_path_to_windows("/mnt/C", &env_vars),
        PathBuf::from(r"C:\")
    );
    // /mnt/D/path -> D:\path
    assert_eq!(
        shell_path_to_windows("/mnt/D/path", &env_vars),
        PathBuf::from(r"D:\path")
    );
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_need_translation() {
    let env_vars = HashMap::new();

    // All /mnt/X paths should need translation
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/c", &env_vars
        )
    );
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/d/some/path",
            &env_vars
        )
    );
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/z", &env_vars
        )
    );

    // Invalid /mnt paths should not need translation
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt", &env_vars
        )
    );
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/", &env_vars
        )
    );
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/123", &env_vars
        )
    );
    // /mnt/cfoo should NOT match (letter not followed by / or end-of-string)
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/cfoo",
            &env_vars
        )
    );
}

#[cfg(windows)]
#[test]
fn windows_bare_root_slash_argument_never_translates() {
    // unixwin/niubash#153: a single "/" is an operand character (expr's
    // division operator, tr's SET1), not a path operand. GNU passes
    // argv verbatim (execute_cmd.c:6126 shell_execve); translating "/"
    // to the configured shell root corrupted `expr 10 / 3` (rc=2 with
    // the root path as the "unexpected argument") and `tr / X` (SET1
    // silently replaced by the root path string). Must hold both with
    // and without a configured root.
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation("/", &env_vars)
    );
    let empty = HashMap::new();
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation("/", &empty)
    );
    // Root-mapped logical dirs keep their (existence-checked)
    // translation so the gnu-compat fixture root still works.
    let root = std::env::temp_dir().join("rubash-logical-root-paths");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let mut rooted = HashMap::new();
    rooted.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().into_owned(),
    );
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation("/bin", &rooted)
    );
}
