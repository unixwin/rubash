use super::*;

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
    static NEXT_ROOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("rubash-i164-root-{}-{seq}", std::process::id()));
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

#[cfg(windows)]
#[test]
fn i164_fixture_root_uses_unique_directory_per_call() {
    let first = i164_fixture_root();
    let second = i164_fixture_root();
    assert_ne!(
        first, second,
        "parallel callers must not share a fixture root"
    );
    assert!(first.join("usr").join("bin").join("ls.exe").exists());
    assert!(second.join("usr").join("bin").join("ls.exe").exists());
    let _ = fs::remove_dir_all(&first);
    let _ = fs::remove_dir_all(&second);
}
