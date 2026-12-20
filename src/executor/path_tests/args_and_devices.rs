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

#[cfg(windows)]
#[test]
fn windows_path_parameter_arguments_never_empty_or_quoted() {
    // unixwin/niubash#124 (reopened): the reported symptom was `mktemp -p
    // "$d"` failing with template `""/x.XXXXXX`, which is exactly what a
    // child sees when the -p value arrives as two literal `"` characters
    // (byte-verified against GNU coreutils mktemp 8.32: `mktemp -p '""'
    // x.XXXXXX` prints that very message). GNU hands argv verbatim to
    // execve (execute_cmd.c:6126 shell_execve); the Windows adaptation
    // may translate a path-shaped operand to drive form, but it must
    // never empty it or let quoting leak into the value. Pin the whole
    // path-parameter family (mktemp -p/--tmpdir=, tar -C/-o, cp/mv
    // operands) across existing/missing targets, Windows-form input,
    // relative operands, and comsub-captured round-trips: every output
    // keeps the full value with no `"` byte.
    let env = {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );
        env_vars
    };
    let base = std::env::temp_dir().join("rubash-p124-path-params");
    std::fs::create_dir_all(base.join("m")).unwrap();
    let drive = base.to_string_lossy().to_string();
    let drive = drive.trim_end_matches('\\').to_string();
    let drive_letter = drive.chars().next().unwrap().to_ascii_lowercase();
    let posix = format!("/{}{}", drive_letter, &drive[2..]).replace('\\', "/");
    let posix_existing = format!("{}/m", posix);
    let posix_missing = format!("{}/missing", posix);
    let win_existing = format!("{}/m", drive);
    let win_missing = format!("{}/missing", drive);

    let attached_tmpdir = format!("--tmpdir={posix_existing}");
    let attached_p = format!("-p{posix_existing}");
    let shapes = [
        // (label, argument)
        ("-p existing POSIX", posix_existing.as_str()),
        ("-p existing Windows", win_existing.as_str()),
        ("-p missing POSIX", posix_missing.as_str()),
        ("-p missing Windows", win_missing.as_str()),
        ("--tmpdir= attached", attached_tmpdir.as_str()),
        ("-p attached", attached_p.as_str()),
        ("relative operand", "m"),
        ("comsub-captured Windows form", win_existing.as_str()),
    ];
    for (label, arg) in shapes {
        let translated = external_argument_path(arg, &env);
        assert!(!translated.is_empty(), "{label}: emptied {arg:?}");
        assert!(
            !translated.contains('"'),
            "{label}: literal quote leaked into {translated:?}"
        );
        // The value must survive whole: it either stays verbatim or maps
        // onto the same drive with the same tail components.
        if translated != arg {
            let normalized = translated.replace('\\', "/");
            assert!(
                normalized.starts_with(&win_existing.replace('\\', "/"))
                    || normalized.starts_with(&win_missing.replace('\\', "/")),
                "{label}: value changed meaning: {arg:?} -> {translated:?}"
            );
        }
    }
    // Empty-string operand (host-boundary quote collapse can reduce
    // `d="..."` to empty): stays empty, never gains `""` payload bytes.
    assert_eq!(external_argument_path("", &env), "");
}

// ---- rubash#1506: /dev/null for native children ------------------------

#[test]
fn native_null_device_argument_value_positions() {
    // The reporter's shapes: a standalone operand, and the value of
    // curl's separate `-o` (translated word-by-word at the funnel, so
    // the pair is `-o` verbatim + the token rewritten).
    assert_eq!(
        native_null_device_argument("/dev/null").as_deref(),
        Some("nul")
    );
    let pair: Vec<String> = ["-s", "-o", "/dev/null"]
        .into_iter()
        .map(|arg| native_null_device_argument(arg).unwrap_or_else(|| arg.to_string()))
        .collect();
    assert_eq!(pair, ["-s", "-o", "nul"]);
    // Short-option attached value, plain and bundled.
    assert_eq!(
        native_null_device_argument("-o/dev/null").as_deref(),
        Some("-onul")
    );
    assert_eq!(
        native_null_device_argument("-so/dev/null").as_deref(),
        Some("-sonul")
    );
    assert_eq!(
        native_null_device_argument("-o=/dev/null").as_deref(),
        Some("-o=nul")
    );
    // Assignment-shaped and long-option attached values.
    assert_eq!(
        native_null_device_argument("FOO=/dev/null").as_deref(),
        Some("FOO=nul")
    );
    assert_eq!(
        native_null_device_argument("--output=/dev/null").as_deref(),
        Some("--output=nul")
    );
}

#[test]
fn native_null_device_argument_rejects_lookalikes() {
    for arg in [
        // Case variants: the existing device table matches /dev/null
        // exactly (only the native name NUL folds case).
        "/DEV/NULL",
        "/Dev/Null",
        "/dev/NULL",
        // Trailing slash / doubled separators are not the token.
        "/dev/null/",
        "/dev/null//",
        "/dev//null",
        // Paths that merely contain the component, and relatives.
        "/foo/dev/null",
        "/dev/null/x",
        "/dev/nullfoo",
        "/dev/null.bak",
        "dev/null",
        "./dev/null",
        // Quoted literals: the quote bytes are data, not a path word
        // (quote removal happens in the lexer, before this funnel).
        "\"/dev/null\"",
        "'/dev/null'",
        "\"FOO=/dev/null\"",
        // The token embedded in script/sentence data.
        "open('/dev/null')",
        "send it to /dev/null please",
        "a=/dev/null b",
        // Assignment-shaped data whose prefix is not a name/switch:
        // empty, path-shaped, or whitespace-bearing.
        "=/dev/null",
        "/tmp/x=/dev/null",
        "my file=/dev/null",
        // The fd-bound siblings keep the rubash#120 verbatim rule:
        // they name the child's descriptors, not a sink.
        "/dev/stdin",
        "/dev/stdout",
        "/dev/stderr",
        "/dev/fd/0",
        "/dev/fd/1",
        "/dev/tty",
        "/dev",
        // Already-native spellings and non-operands pass through.
        "nul",
        "NUL",
        "",
        "-",
        "--",
        "-o",
        "/",
    ] {
        assert_eq!(
            native_null_device_argument(arg),
            None,
            "{arg:?} must not be rewritten"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_external_argument_path_translates_null_device() {
    // The funnel itself: on Windows a native child receives `nul`,
    // while the #120 fd-bound devices and lookalike paths stay
    // verbatim. (Off Windows the funnel is the identity, so the
    // cross-platform tests above pin the pure function instead.)
    let env = HashMap::new();
    assert_eq!(external_argument_path("/dev/null", &env), "nul");
    assert_eq!(external_argument_path("-o/dev/null", &env), "-onul");
    assert_eq!(external_argument_path("FOO=/dev/null", &env), "FOO=nul");
    assert_eq!(
        external_argument_path("--output=/dev/null", &env),
        "--output=nul"
    );
    assert_eq!(external_argument_path("/dev/stdout", &env), "/dev/stdout");
    assert_eq!(external_argument_path("/dev/fd/1", &env), "/dev/fd/1");
    assert_eq!(
        external_argument_path("/foo/dev/null", &env),
        "/foo/dev/null"
    );
    assert_eq!(external_argument_path("/dev/null/", &env), "/dev/null/");
}

// ---- Option B (niubash#124(b)): per-child argv dialect -------------------

#[test]
fn argv_dialect_legacy_escape_hatch() {
    let mut env = HashMap::new();
    assert!(!argv_dialect_legacy(&env), "unset must mean Option B");
    env.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    assert!(argv_dialect_legacy(&env));
    env.insert("__RUBASH_ARGV_DIALECT".to_string(), "LEGACY".to_string());
    assert!(argv_dialect_legacy(&env), "match is case-insensitive");
    env.insert("__RUBASH_ARGV_DIALECT".to_string(), "optionb".to_string());
    assert!(!argv_dialect_legacy(&env));
}

#[cfg(windows)]
#[test]
fn posix_aware_child_detection_routes() {
    // Route 1: the winuxcmd dispatcher itself (name match; no file needed).
    assert!(posix_aware_child(
        Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"),
        &HashMap::new()
    ));
    assert!(posix_aware_child(
        Path::new(r"C:\t\WINUXCMD.exe"),
        &HashMap::new()
    ));

    // Route 2: under the env-configured WinuxCmd root (WINUXCMD_HOME is
    // set by Executor::set_winuxcmd_path). Only hardlinks of winuxcmd.exe
    // count as applets; a separate third-party file in the same tree is
    // native (D6: rg/bat/fd have no shell-tree layer).
    let home_root = std::env::temp_dir().join("rubash-optb-wcmd-home");
    let _ = fs::remove_dir_all(&home_root);
    let home_bin = home_root.join("usr").join("bin");
    fs::create_dir_all(&home_bin).unwrap();
    fs::write(home_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(home_bin.join("winuxcmd.exe"), home_bin.join("ls.exe")).unwrap();
    fs::write(home_bin.join("rg.exe"), b"third-party").unwrap();

    let mut env = HashMap::new();
    env.insert(
        "WINUXCMD_HOME".to_string(),
        home_root.to_string_lossy().into_owned(),
    );
    assert!(posix_aware_child(&home_bin.join("ls.exe"), &env));
    assert!(
        !posix_aware_child(&home_bin.join("rg.exe"), &env),
        "third-party tree member must not be POSIX-aware"
    );
    assert!(!posix_aware_child(
        &home_root.join("winuxcmd-other").join("x.exe"),
        &env
    ));
    assert!(!posix_aware_child(
        Path::new(r"D:\elsewhere\node.exe"),
        &env
    ));

    // Route 3: the per-tree winuxcmd.exe marker probe — a WinuxCmd
    // installation reached through PATH without any env configuration.
    let root = std::env::temp_dir().join("rubash-optb-wcmd-tree");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("printf.exe")).unwrap();
    fs::write(usr_bin.join("fd.exe"), b"third-party").unwrap();
    assert!(posix_aware_child(
        &usr_bin.join("printf.exe"),
        &HashMap::new()
    ));
    assert!(!posix_aware_child(&usr_bin.join("fd.exe"), &HashMap::new()));

    // Flat (legacy) installation layout: marker directly in the root.
    let flat = std::env::temp_dir().join("rubash-optb-wcmd-flat");
    let _ = fs::remove_dir_all(&flat);
    fs::create_dir_all(&flat).unwrap();
    fs::write(flat.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(flat.join("winuxcmd.exe"), flat.join("printf.exe")).unwrap();
    assert!(posix_aware_child(&flat.join("printf.exe"), &HashMap::new()));

    // A plain directory without the marker stays native.
    let plain = std::env::temp_dir().join("rubash-optb-plain-tree");
    let _ = fs::remove_dir_all(&plain);
    let plain_bin = plain.join("usr").join("bin");
    fs::create_dir_all(&plain_bin).unwrap();
    fs::write(plain_bin.join("node.exe"), b"MZ").unwrap();
    assert!(!posix_aware_child(
        &plain_bin.join("node.exe"),
        &HashMap::new()
    ));

    let _ = fs::remove_dir_all(&home_root);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&flat);
    let _ = fs::remove_dir_all(&plain);
}

#[cfg(windows)]
#[test]
fn issue2225_fifo_marker_aware_classification() {
    // The dispatcher itself bridges markers (name match; no file
    // needed) — its runtime owns open_fifo_read_handle.
    assert!(winuxcmd_fifo_marker_aware(
        Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"),
        &HashMap::new()
    ));

    // Under the env-configured WinuxCmd root: only hardlinks of the
    // tree's winuxcmd.exe are the runtime binary. A separate file in
    // the same tree (third-party package, or a plain COPY of the
    // dispatcher) contains no bridging runtime and must classify as
    // not aware — tree membership alone is not awareness (D6).
    let home_root = std::env::temp_dir().join("rubash-2225-wcmd-home");
    let _ = fs::remove_dir_all(&home_root);
    let home_bin = home_root.join("usr").join("bin");
    fs::create_dir_all(&home_bin).unwrap();
    fs::write(home_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(home_bin.join("winuxcmd.exe"), home_bin.join("cat.exe")).unwrap();
    fs::write(home_bin.join("rg.exe"), b"third-party").unwrap();
    fs::copy(home_bin.join("winuxcmd.exe"), home_bin.join("head.exe")).unwrap();

    let mut env = HashMap::new();
    env.insert(
        "WINUXCMD_HOME".to_string(),
        home_root.to_string_lossy().into_owned(),
    );
    assert!(winuxcmd_fifo_marker_aware(&home_bin.join("cat.exe"), &env));
    assert!(
        !winuxcmd_fifo_marker_aware(&home_bin.join("rg.exe"), &env),
        "third-party tree member must not receive marker operands"
    );
    assert!(
        !winuxcmd_fifo_marker_aware(&home_bin.join("head.exe"), &env),
        "a plain copy of the dispatcher is not the runtime binary"
    );
    assert!(!winuxcmd_fifo_marker_aware(
        Path::new(r"C:\Windows\System32\findstr.exe"),
        &env
    ));
    assert!(!winuxcmd_fifo_marker_aware(
        Path::new(r"D:\elsewhere\node.exe"),
        &env
    ));

    // No env configuration: a hardlink applet in a tree carrying the
    // winuxcmd.exe marker still classifies aware via the per-tree
    // probe (a PATH-reached install).
    let root = std::env::temp_dir().join("rubash-2225-wcmd-tree");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("cat.exe")).unwrap();
    assert!(winuxcmd_fifo_marker_aware(
        &usr_bin.join("cat.exe"),
        &HashMap::new()
    ));

    let _ = fs::remove_dir_all(&home_root);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn third_party_tree_member_translates_shell_tree_operands() {
    // D6: rg/bat/fd live under the WinuxCmd tree as standalone binaries.
    // They must take the native funnel: `/tmp/f` and `/mnt/c/...` become
    // Windows spellings before CreateProcess, not verbatim POSIX words.
    let root = std::env::temp_dir().join("rubash-d6-third-party");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("ls.exe")).unwrap();
    fs::write(usr_bin.join("rg.exe"), b"third-party").unwrap();

    let env_vars = i164_rooted_env(&root);
    let rg = usr_bin.join("rg.exe");
    let ls = usr_bin.join("ls.exe");

    // Applet keeps the shell-tree spelling verbatim.
    assert_eq!(
        child_argv(&ls, &["/tmp"], &env_vars),
        vec!["/tmp".to_string()]
    );

    // Third-party gets a native path for the same operand.
    let rg_tmp = child_argv(&rg, &["/tmp"], &env_vars);
    assert_eq!(rg_tmp.len(), 1);
    assert!(
        !rg_tmp[0].starts_with('/'),
        "third-party /tmp must translate, got {}",
        rg_tmp[0]
    );

    let rg_mnt = child_argv(&rg, &["/mnt/c/Windows"], &env_vars);
    assert_eq!(rg_mnt, vec![r"C:\Windows".to_string()]);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn path_prefix_match_ignores_case_and_components() {
    assert!(path_starts_with_ignore_case(
        Path::new(r"C:\Tools\WinuxCmd\usr\bin\ls.exe"),
        Path::new(r"c:\tools\winuxcmd")
    ));
    assert!(path_starts_with_ignore_case(
        Path::new(r"C:/Tools/WinuxCmd/ls.exe"),
        Path::new(r"c:\tools\winuxcmd")
    ));
    assert!(!path_starts_with_ignore_case(
        Path::new(r"C:\Tools\WinuxCmd2\ls.exe"),
        Path::new(r"c:\tools\winuxcmd")
    ));
    assert!(!path_starts_with_ignore_case(
        Path::new(r"C:\tools"),
        Path::new(r"c:\tools\winuxcmd")
    ));
}

#[cfg(windows)]
#[test]
fn under_winuxcmd_tree_marker_probe() {
    // NOTE: the probe is memoized per process — use distinct trees so
    // this test cannot read another test's cache entry (and vice
    // versa). The program file must exist: the root derivation treats
    // an existing file's parent as the bin directory.
    let root = std::env::temp_dir().join("rubash-optb-marker-probe");
    let usr_bin = root.join("usr").join("bin");
    std::fs::create_dir_all(&usr_bin).unwrap();
    std::fs::write(usr_bin.join("cat.exe"), b"MZ").unwrap();
    // No marker yet: native.
    assert!(!under_winuxcmd_tree(&usr_bin.join("cat.exe")));
    let marked = std::env::temp_dir().join("rubash-optb-marker-probe-marked");
    let marked_bin = marked.join("usr").join("bin");
    std::fs::create_dir_all(&marked_bin).unwrap();
    std::fs::write(marked_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    std::fs::write(marked_bin.join("cat.exe"), b"MZ").unwrap();
    assert!(under_winuxcmd_tree(&marked_bin.join("cat.exe")));
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_do_not_false_positive() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // /mnt/cfoo should NOT map to C:\foo — it should fall through to shell root
    let result = shell_path_to_windows("/mnt/cfoo", &env_vars);
    let root_str = std::env::temp_dir().to_string_lossy().to_string();
    assert!(result.starts_with(&root_str));
    assert!(result.ends_with("mnt\\cfoo"));

    // /mnt/c without trailing slash maps correctly
    assert_eq!(
        shell_path_to_windows("/mnt/c", &env_vars),
        PathBuf::from(r"C:\")
    );
    // /mnt/c/ with trailing slash also maps correctly
    assert_eq!(
        shell_path_to_windows("/mnt/c/", &env_vars),
        PathBuf::from(r"C:\")
    );
}

// ---- unixwin/niubash#164: virtual system roots for every child class ----

/// Fixture install tree: <root>/usr/bin/{winuxcmd.exe marker,ls.exe},
/// <root>/etc/i164.conf. __RUBASH_SHELL_ROOT points at <root> so the
/// root map
/// (/usr -> <root>\usr etc.) is active, mirroring the niu host.
#[cfg(windows)]
pub(super) fn i164_fixture_root() -> PathBuf {
    let root = std::env::temp_dir().join("rubash-i164-root");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("ls.exe")).unwrap();
    fs::write(root.join("etc").join("i164.conf"), b"i164\n").unwrap();
    root
}

#[cfg(windows)]
pub(super) fn i164_rooted_env(root: &Path) -> HashMap<String, String> {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().into_owned(),
    );
    env_vars
}

#[cfg(windows)]
pub(super) fn child_argv(
    program: &Path,
    args: &[&str],
    env_vars: &HashMap<String, String>,
) -> Vec<String> {
    let (command, _) = external_command_for_program(
        program,
        &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
        env_vars,
    );
    command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
}

#[cfg(windows)]
#[test]
fn shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others() {
    // niubash#346 ("coreutils own the shell tree") x niubash#164 matrix:
    // the bundled coreutils — the winuxcmd dispatcher and every applet
    // under its tree (`posix_aware`) — resolve {/usr, /usr/bin, /etc/...,
    // /tmp, /home, /mnt/X} through their own shell-tree layer
    // (WinuxCmd native_path.cppm shell_tree_to_native_w), so those
    // spellings reach them VERBATIM and render the POSIX face.
    //
    // Every other child class (native exes, cmd, MSYS/Cygwin tools) still
    // resolves the same roots through the engine map (shell_path_to_windows
    // — the map `cd` uses), so `ls /usr/bin | wc -l` lists the bundled tree
    // instead of failing with rc=2 on the verbatim POSIX spelling. MSYS
    // model evidence: Git Bash hands native children `D:/Git/usr/bin` for
    // /usr/bin and the %TEMP% spelling for /tmp.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mut env_with_home = env_vars.clone();
    env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());

    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
    let applet = root.join("usr").join("bin").join("ls.exe");
    let native = PathBuf::from("git.exe");
    let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");

    let usr_bin = root.join("usr").join("bin").to_string_lossy().into_owned();
    let usr = root.join("usr").to_string_lossy().into_owned();
    let etc_conf = root
        .join("etc")
        .join("i164.conf")
        .to_string_lossy()
        .into_owned();

    // Coreutils class: the shell-tree spelling stays verbatim, in the
    // dispatcher route and for an under-tree applet exe alike.
    for operand in [
        "/usr",
        "/usr/bin",
        "/etc/i164.conf",
        "/tmp",
        "/tmp/x",
        "/home",
        "/home/u/x",
        "/mnt/c",
        "/mnt/c/Users",
    ] {
        // Applet class 1: the winuxcmd dispatcher route (prepends the
        // dispatch name, then the verbatim operand).
        let (command, _) = external_command_for_named_program(
            &dispatcher,
            Some("ls"),
            &[operand.to_string()],
            &env_vars,
            false,
        );
        let argv = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(argv, vec!["ls".to_string(), operand.to_string()]);

        // Applet class 2: an applet executable under the WinuxCmd tree.
        assert_eq!(
            child_argv(&applet, &[operand], &env_vars),
            vec![operand.to_string()],
            "coreutils operand {operand:?} must stay verbatim"
        );
    }

    // Non-shell classes: the engine map still owns the same roots.
    for (operand, expected) in [
        ("/usr", usr.as_str()),
        ("/usr/bin", usr_bin.as_str()),
        ("/etc/i164.conf", etc_conf.as_str()),
    ] {
        assert_eq!(child_argv(&native, &[operand], &env_vars), vec![expected]);
        assert_eq!(
            child_argv(&cmd, &["/C", "echo", operand], &env_vars),
            vec!["/C".to_string(), "echo".to_string(), expected.to_string()]
        );
    }

    // /tmp maps to the per-user temp base (niubash#94), not the install
    // tree — exactly the target MSYS uses for native children.
    assert_eq!(
        child_argv(&native, &["/tmp"], &env_vars),
        vec![std::env::temp_dir().to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&native, &["/tmp/x"], &env_vars),
        vec![std::env::temp_dir()
            .join("x")
            .to_string_lossy()
            .into_owned()]
    );

    // /home maps to the real home's parent (HOME/USERPROFILE map).
    assert_eq!(
        child_argv(&native, &["/home"], &env_with_home),
        vec![r"C:\Users".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/home/u/x"], &env_with_home),
        vec![r"C:\Users\u\x".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}
