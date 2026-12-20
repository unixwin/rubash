use super::*;

// ---- pathmatrix section 7 item 1: namespace bridges cross verbatim ----

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_wsl_argv_crosses_verbatim() {
    // Final ruling 2026-10-27 item (a): wsl is a namespace bridge —
    // its argv is interpreted inside the WSL guest's filesystem
    // namespace, so every word crosses the spawn boundary
    // byte-for-byte. The pre-exclusion funnel rewrote the /home word
    // through the home map (section 3 bridge_wsl cell: /home/user/...
    // became C:/users\user\...). The token set gives every funnel rule
    // a representative — home map, /tmp map, a root-mapped virtual
    // root, a drive form, the /dev/null rewrite — so the pin guards
    // the whole exclusion, not just the one rule the matrix caught.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let wsl = PathBuf::from(r"C:\Windows\System32\wsl.exe");

    let args = [
        "-d",
        "Ubuntu",
        "cat",
        "/home/user/PM_PAYLOAD_HOME_MARKER.txt",
        "/tmp/x",
        "/usr/bin",
        "/c/Windows/win.ini",
        "/dev/null",
    ];
    assert_eq!(
        child_argv(&wsl, &args, &env_vars),
        args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_ssh_argv_crosses_verbatim() {
    // The remote command words name files on the SSH server, not on
    // this machine: the pre-exclusion funnel prefixed /var/log/x with
    // the enclave root (section 3 bridge_ssh cell:
    // C:\niu-payload\var\log\x). Host word and command word are not
    // path-shaped and stay untouched either way; the three path-shaped
    // words are the discriminating ones.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let ssh = PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe");

    let args = [
        "deploy@build-box",
        "cat",
        "/var/log/x",
        "/tmp/x",
        "/c/Windows/win.ini",
    ];
    assert_eq!(
        child_argv(&ssh, &args, &env_vars),
        args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_openssh_family_members_cross_verbatim() {
    // Class membership is the platform property, not the two headline
    // names: scp/sftp operands are remote-namespace paths by the same
    // property and cross verbatim too.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    for program in [
        PathBuf::from(r"C:\Windows\System32\OpenSSH\scp.exe"),
        PathBuf::from(r"C:\Windows\System32\OpenSSH\sftp.exe"),
    ] {
        for operand in ["/tmp/x", "/home/u/x", "/usr/bin"] {
            assert_eq!(
                child_argv(&program, &[operand], &env_vars),
                vec![operand.to_string()],
                "bridge operand {operand:?} must stay verbatim for {program:?}"
            );
        }
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_mosh_argv_crosses_verbatim() {
    // rubash#4747 (ruling 2026-12-18): mosh joins the bridge class by
    // the same platform property as ssh — its trailing command words
    // are interpreted on the remote host, so whitelist-root shapes in
    // them name files in the REMOTE namespace (`mosh host cat
    // /etc/hosts` must not land on the local tree's etc\hosts). The
    // token set mirrors the ssh pin's discriminating shapes: the
    // /etc quartet face, the /tmp map, a root-mapped virtual root and
    // the /mnt drive form all cross byte-for-byte.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mosh = PathBuf::from(r"C:\Program Files\Mosh\mosh.exe");

    let args = [
        "deploy@build-box",
        "cat",
        "/etc/hosts",
        "/tmp/x",
        "/var/log/syslog",
        "/mnt/c/Windows/win.ini",
    ];
    assert_eq!(
        child_argv(&mosh, &args, &env_vars),
        args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_exclusion_docker_still_translates() {
    // rubash#4747 boundary pin: docker is NOT a namespace bridge and
    // stays out of the class — its argv mixes namespaces in a single
    // command line (the -v host side and the image operand are local,
    // only some words belong to the container), so no uniform
    // namespace owns the whole argv the way it does for wsl/ssh/mosh.
    // The same whitelist-root shapes therefore take the native funnel
    // exactly as for any other native child (expectations mirror the
    // class-scoped sibling pin). This guards the class boundary
    // against widening by individual-tool requests.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mut env_with_home = env_vars.clone();
    env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());
    let docker = PathBuf::from(r"C:\Program Files\Docker\docker.exe");

    assert_eq!(
        child_argv(&docker, &["/tmp/x"], &env_vars),
        vec![std::env::temp_dir()
            .join("x")
            .to_string_lossy()
            .into_owned()]
    );
    assert_eq!(
        child_argv(&docker, &["/home/u/x"], &env_with_home),
        vec![r"C:\Users\u\x".to_string()]
    );
    assert_eq!(
        child_argv(&docker, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&docker, &["/c/Windows"], &env_vars),
        vec![r"C:\Windows".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_exclusion_is_class_scoped_native_still_translates() {
    // The exclusion is scoped to the bridge class: a native child
    // takes the same shapes through the funnel exactly as before
    // (expectations mirror the #164/#592 sibling pins).
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mut env_with_home = env_vars.clone();
    env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());
    let native = PathBuf::from("git.exe");

    assert_eq!(
        child_argv(&native, &["/tmp/x"], &env_vars),
        vec![std::env::temp_dir()
            .join("x")
            .to_string_lossy()
            .into_owned()]
    );
    assert_eq!(
        child_argv(&native, &["/home/u/x"], &env_with_home),
        vec![r"C:\Users\u\x".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&native, &["/c/Windows"], &env_vars),
        vec![r"C:\Windows".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_legacy_dialect_restores_funnel() {
    // __RUBASH_ARGV_DIALECT=legacy is the internal field rollback for
    // the whole Option B dialect; the bridge class rides the same
    // hatch, so the rollback restores the pre-exclusion funnel for
    // bridge children too (an existing root target translates through
    // the native funnel, a missing one stays verbatim — the legacy
    // existence gate of the sibling pins).
    let root = i164_fixture_root();
    let mut env_vars = i164_rooted_env(&root);
    env_vars.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let wsl = PathBuf::from(r"C:\Windows\System32\wsl.exe");

    assert_eq!(
        child_argv(&wsl, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&wsl, &["/usr/definitely/missing"], &env_vars),
        vec!["/usr/definitely/missing".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_arguments_keep_option_b_shapes_verbatim() {
    // niubash#164 does NOT widen translation past the root class: the
    // regression guards for the sibling shapes must hold for the applet
    // child. "/" is an operand character (niubash#153); /dev/* belongs
    // to the child's descriptor map (rubash#120); /cygdrive/d/x folds
    // in the applet's own native layer (normalize_api_operand_w, the
    // one drive form the #568 four-way probe confirmed resolves
    // in-child); switches, relative words and leading-backslash data
    // never enter the root class. /c/Windows is NOT in this list
    // anymore: drive forms translate for the applet too since
    // rubash#592 — the toolchain's self-resolution is partial (sed/du
    // had none, WinuxCmd#1178; niugit existence-gates it), so the
    // engine funnel owns the form.
    //
    // /mnt/c and the virtual roots (/usr, /etc, /tmp, /home) joined the
    // verbatim class with niubash#346: the bundled coreutils resolve the
    // whole shell tree in-child (WinuxCmd native_path.cppm
    // shell_tree_to_native_w, which owns a /mnt arm), so they are no
    // longer translated engine-side for the applet. The coreutils pins
    // live in
    // shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others
    // and windows_mnt_drive_argument_translates_for_non_coreutils_children.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    let verbatim = [
        "/cygdrive/d/x",
        "/",
        "/dev/null",
        "/dev/stdout",
        "/nologo",
        "/CN=test",
        "relative/file",
        r"\n",
        "--flag=/usr/bin",
    ];
    for operand in verbatim {
        assert_eq!(
            child_argv(&dispatcher, &[operand], &env_vars),
            vec![operand.to_string()],
            "operand {operand:?} must stay verbatim for the applet"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn drive_form_arguments_translate_for_the_posix_aware_child() {
    // rubash#592: the Option-B verbatim premise ("the child's own layer
    // resolves /d/x") is false for the shipped toolchain — sed/du had
    // no operand resolution at all (WinuxCmd#1178) and niugit
    // existence-gates it (`git -C /d/existing` worked while
    // `worktree add /d/new` landed at D:\d\new). The engine funnel now
    // hands the applet the same Windows spelling a native child gets:
    // unconditional in execution context, argument position and target
    // existence.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
    let applet = root.join("usr").join("bin").join("ls.exe");

    for program in [&dispatcher, &applet] {
        // Positional operand, existing or to-be-created: same form.
        assert_eq!(
            child_argv(program, &["/d/repo/x"], &env_vars),
            vec![r"D:\repo\x".to_string()],
        );
        assert_eq!(
            child_argv(program, &["/d/repo/wt-new"], &env_vars),
            vec![r"D:\repo\wt-new".to_string()],
            "a to-be-created target must translate like an existing one"
        );
        // /c/... keeps its always-translated display-path spelling.
        assert_eq!(
            child_argv(program, &["/c/Windows"], &env_vars),
            vec![r"C:\Windows".to_string()],
        );
        // A flag-consumed value (-C-style position) is a positional
        // word to the funnel and translates by shape.
        assert_eq!(
            child_argv(program, &["-C", "/d/repo"], &env_vars),
            vec!["-C".to_string(), r"D:\repo".to_string()],
        );
        // Bare drive roots stay verbatim (the native funnel's rule).
        assert_eq!(
            child_argv(program, &["/d"], &env_vars),
            vec!["/d".to_string()]
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn data_primary_operands_stay_verbatim_for_the_applet() {
    // rubash#592 rule table: the shape cannot tell a path from pattern
    // data (niubash#62), so the four tools whose grammar puts DATA in a
    // slash-shaped operand keep those words verbatim while their real
    // path operands translate.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let applet = root.join("usr").join("bin").join("ls.exe");

    let named = |command: &str, args: &[&str]| {
        let (command, _) = external_command_for_named_program(
            &applet,
            Some(command),
            &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
            &env_vars,
            false,
        );
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };

    // grep: the first positional is the PATTERN; with -e it moves into
    // the option value (masked there) and the positional is a file.
    assert_eq!(
        named("grep", &["-F", "/d/pat", "/d/file"]),
        vec![
            "-F".to_string(),
            "/d/pat".to_string(),
            r"D:\file".to_string()
        ],
        "grep pattern stays verbatim, file operand translates"
    );
    assert_eq!(
        named("grep", &["-e", "/d/pat", "/d/file"]),
        vec![
            "-e".to_string(),
            "/d/pat".to_string(),
            r"D:\file".to_string()
        ],
    );
    // sed: the first positional is the SCRIPT (`/n/d` is an address, not
    // a path); with -f the script comes via the option value (masked)
    // and the positional is a file.
    assert_eq!(
        named("sed", &["/n/d", "/d/file"]),
        vec!["/n/d".to_string(), r"D:\file".to_string()],
        "sed script text stays verbatim, file operand translates"
    );
    assert_eq!(
        named("sed", &["-f", "/d/script.sed", "/d/file"]),
        vec![
            "-f".to_string(),
            r"D:\script.sed".to_string(),
            r"D:\file".to_string()
        ],
    );
    // awk: first positional is the program; -f flips it to a file.
    assert_eq!(
        named("awk", &["{print}", "/d/file"]),
        vec!["{print}".to_string(), r"D:\file".to_string()],
    );
    assert_eq!(
        named("awk", &["-f", "/d/prog.awk", "/d/file"]),
        vec![
            "-f".to_string(),
            r"D:\prog.awk".to_string(),
            r"D:\file".to_string()
        ],
    );
    // find: start paths translate (WinuxCmd#1170's engine-side half),
    // pattern-primary values stay verbatim.
    assert_eq!(
        named("find", &["/d/repo", "-name", "/d/pat"]),
        vec![
            r"D:\repo".to_string(),
            "-name".to_string(),
            "/d/pat".to_string()
        ],
    );
    // basename/dirname are filesystem-blind string transforms (GNU
    // dirname.c/basename.c never stat their operand): their operands —
    // name and SUFFIX alike — are display text and stay verbatim so
    // `dirname /a/b/c.txt` keeps printing `/a/b` (issue71).
    assert_eq!(
        named("dirname", &["/a/b/c.txt"]),
        vec!["/a/b/c.txt".to_string()],
        "dirname operand is display text, not an FS operand"
    );
    assert_eq!(
        named("basename", &["/a/b/c.txt", ".txt"]),
        vec!["/a/b/c.txt".to_string(), ".txt".to_string()],
    );
    // Without a command name (external_command_for_program route) the
    // grammar keys on the program's own file stem (rubash#2063); `ls`
    // is not a grammar tool, so nothing is masked, shapes translate.
    assert_eq!(
        child_argv(&applet, &["/d/repo/x"], &env_vars),
        vec![r"D:\repo\x".to_string()],
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn data_primary_positions_hold_for_native_children() {
    // rubash#2063 (dsh-bash-native patch 0001, SpookyWaste): a
    // third-party suite is never `posix_aware`, so its operands
    // still take the native funnel; the pattern/script/program
    // positions are grammar properties of the tool and must stay
    // verbatim for this child class too.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    // The production spawn routes hand the typed command word to
    // the funnel and the table keys on it; this name-less helper
    // hands in no word, so the executable's own file stem
    // identifies the grammar instead.
    let argv_for = |program: &Path, args: &[&str]| {
        let owned = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let (command, _) = external_command_for_program(program, &owned, &env_vars);
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };

    let grep = PathBuf::from(r"C:\tools\grep.exe");
    let argv = argv_for(&grep, &["-F", "/tmp/pat", "/tmp/file.txt"]);
    assert_eq!(argv[0], "-F");
    assert_eq!(argv[1], "/tmp/pat", "the grep pattern stays verbatim");
    assert_ne!(
        argv[2], "/tmp/file.txt",
        "the file operand still translates"
    );

    let sed = PathBuf::from(r"C:\tools\sed.exe");
    let argv = argv_for(&sed, &["-n", "/tmp/x/p", "/tmp/file.txt"]);
    assert_eq!(argv[1], "/tmp/x/p", "the sed script stays verbatim");

    let awk = PathBuf::from(r"C:\tools\awk.exe");
    let argv = argv_for(&awk, &["/tmp/x/{print}", "/tmp/file.txt"]);
    assert_eq!(argv[0], "/tmp/x/{print}", "the awk program stays verbatim");

    // `-e` carries data; `-f` carries a path, so only the former
    // stays verbatim.
    let argv = argv_for(&grep, &["-e", "/tmp/pat", "/tmp/file.txt"]);
    assert_eq!(
        argv[1], "/tmp/pat",
        "a -e pattern is data and stays verbatim"
    );
    assert_ne!(
        argv[2], "/tmp/file.txt",
        "the file operand still translates"
    );
    let argv = argv_for(&grep, &["-f", "/tmp/pats.txt", "/tmp/file.txt"]);
    assert_ne!(
        argv[1], "/tmp/pats.txt",
        "a pattern file is a path and translates"
    );

    // Drive-shaped data skips the second (native) funnel verbatim
    // too, while a drive-shaped file operand still translates.
    let argv = argv_for(&grep, &["-F", "/c/pat", "/c/file.txt"]);
    assert_eq!(argv[1], "/c/pat", "the drive-shaped pattern stays verbatim");
    assert_eq!(argv[2], r"C:\file.txt", "the file operand still translates");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn legacy_dialect_reverts_drive_form_translation_for_the_applet() {
    // __RUBASH_ARGV_DIALECT=legacy restores the pre-#592 behavior for
    // the whole widening: the applet class rejoins the native funnel's
    // existence-gated half-translation (an existing drive target still
    // translates, a missing one stays verbatim).
    let root = i164_fixture_root();
    let existing = root.join("etc").join("i164.conf");
    let existing_native = existing.to_string_lossy().into_owned();
    // The drive designator is the path's first CHAR (ASCII on any
    // Windows temp path); rebuild the POSIX spelling from the tail.
    let drive_letter = existing_native.chars().next().unwrap().to_ascii_lowercase();
    let drive_form = format!("/{drive_letter}{}", &existing_native[2..]).replace('\\', "/");
    let mut legacy = i164_rooted_env(&root);
    legacy.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // Existing target under legacy: the native funnel translates.
    assert_eq!(
        child_argv(&dispatcher, &[drive_form.as_str()], &legacy),
        vec![existing_native],
    );
    // Missing target under legacy: verbatim (the pre-#592 gate).
    assert_eq!(
        child_argv(&dispatcher, &["/d/repo/missing-592"], &legacy),
        vec!["/d/repo/missing-592".to_string()],
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_argument_translates_for_non_coreutils_children() {
    // WSL drive forms are resolved engine-side for every NON-coreutils
    // child: before the /mnt pin, `cd /mnt/c` worked (the builtin
    // resolves through shell_path_to_windows, which owns a /mnt branch)
    // while `ls /mnt/c` and every other external command failed — the
    // form only reached a child verbatim. niubash#346 moved the coreutils
    // class to the child side: WinuxCmd's native_path shell-tree layer
    // now owns a /mnt arm, so the bundled applets receive /mnt/X verbatim
    // (see the assertions below).
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // Shape class: only /mnt/X and /mnt/X/... are drive forms.
    for drive_form in [
        "/mnt/c",
        "/mnt/c/Users",
        "/mnt/D",
        "/mnt/d/repo/x",
        "/mnt/z",
    ] {
        assert!(
            windows_mnt_drive_argument(drive_form),
            "{drive_form:?} is a /mnt drive form"
        );
    }
    for ordinary in [
        "/mnt",
        "/mnt/",
        "/mnt/cfoo",
        "/mnt/123",
        "/mntx/c",
        "/usr/bin",
    ] {
        assert!(
            !windows_mnt_drive_argument(ordinary),
            "{ordinary:?} is not a /mnt drive form"
        );
    }
    // Only ONE letter is a drive designator: /mnt/CD is not a drive form,
    // and neither is a bare /mnt/<letter> with a second letter behind it.
    assert!(!windows_mnt_drive_argument("/mnt/CD"));
    // An uppercase letter is a valid drive designator (the resolver
    // upper-cases it; the shape test is case-insensitive by construction).
    assert!(windows_mnt_drive_argument("/mnt/D"));

    // Coreutils class (niubash#346): the applet resolves /mnt/X in its own
    // shell-tree layer, so it receives the spelling verbatim.
    for drive_form in ["/mnt/c", "/mnt/d/repo/x"] {
        assert_eq!(
            child_argv(&dispatcher, &[drive_form], &env_vars),
            vec![drive_form.to_string()],
            "{drive_form:?} must stay verbatim for the applet"
        );
    }
    // Non-shell classes still get the engine translation.
    let native = PathBuf::from("git.exe");
    assert_eq!(
        child_argv(&native, &["/mnt/c"], &env_vars),
        vec![r"C:\".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/mnt/d/repo/x"], &env_vars),
        vec![r"D:\repo\x".to_string()]
    );

    // The bare MSYS shapes: /cygdrive/d/x folds in the applet's own
    // native layer (normalize_api_operand_w, #568 probe) and stays
    // verbatim; /d/x joined the engine translation with rubash#592 —
    // the applet receives the same Windows spelling a native child
    // gets, target existence regardless.
    let argv = child_argv(&dispatcher, &["/d/repo/x"], &env_vars);
    assert_eq!(argv, vec![r"D:\repo\x".to_string()]);
    let argv = child_argv(&dispatcher, &["/cygdrive/d/x"], &env_vars);
    assert_eq!(argv, vec!["/cygdrive/d/x".to_string()]);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_arguments_shell_wrapped_children_verbatim() {
    // A child SHELL (ENOEXEC re-entry, execute_cmd.c:6252) resolves
    // /usr/... through its own identical root map and must see the
    // words verbatim — GNU hands the child shell argv raw. argv[0] is
    // the child shell's script word ($0), not an operand.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let script = root.join("i164script.sh");
    fs::write(&script, b"#!/bin/sh\n").unwrap();

    let argv = child_argv(&script, &["/usr/bin", "/etc/i164.conf"], &env_vars);
    assert_eq!(argv.len(), 3, "shell-wrapped child: $0 + two operands");
    assert_eq!(argv[0], script.to_string_lossy().replace('\\', "/"));
    assert_eq!(argv[1], "/usr/bin");
    assert_eq!(argv[2], "/etc/i164.conf");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_arguments_legacy_dialect_reverts() {
    // __RUBASH_ARGV_DIALECT=legacy is the field rollback hatch for the
    // argv dialect: it must also revert the #164 translation, landing
    // on the pre-fix behavior (existence-gated translation through the
    // native funnel: an EXISTING root target still translates, a
    // missing one stays verbatim).
    let root = i164_fixture_root();
    let mut env_vars = i164_rooted_env(&root);
    env_vars.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // Missing root target under legacy: verbatim (pre-Option-B gate).
    assert_eq!(
        child_argv(&dispatcher, &["/usr/definitely/missing"], &env_vars),
        vec!["/usr/definitely/missing".to_string()]
    );
    // Existing root target under legacy: still translated.
    assert_eq!(
        child_argv(&dispatcher, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );

    let _ = fs::remove_dir_all(&root);
}

// ---- unixwin/niubash#177: operand spelling resolution ----------------

/// Fixture install tree for the operand-resolution family:
/// <root>/usr/bin/{winuxcmd.exe marker,seq.exe} (NO plain `seq`),
/// <root>/usr/bin/{dirboth/ directory + dirboth.exe file} (collision),
/// <root>/etc/i177.conf (existing as-spelled text operand).
#[cfg(windows)]
fn i177_fixture_root() -> PathBuf {
    let root = std::env::temp_dir().join("rubash-i177-root");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(usr_bin.join("dirboth")).unwrap();
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("seq.exe")).unwrap();
    fs::write(usr_bin.join("dirboth.exe"), b"MZ").unwrap();
    fs::write(root.join("etc").join("i177.conf"), b"one\n").unwrap();
    root
}

#[cfg(windows)]
#[test]
fn windows_operand_file_path_prefers_existing_spelling_then_exe() {
    // The MSYS open/exec order, pinned directly: (1) an existing
    // as-spelled path (file OR directory) is handed out verbatim — a
    // directory `dirboth` is never swapped for a coincidental
    // `dirboth.exe`; (2) a name absent as-spelled resolves to the
    // existing `seq.exe` spelling (niubash#177: `head -1 /usr/bin/seq`
    // must open what `test -f /usr/bin/seq` says exists); (3) a name
    // missing under BOTH spellings keeps the as-spelled form — never a
    // blind append (the child reports the original operand, as before).
    let root = i177_fixture_root();
    let env_vars = i164_rooted_env(&root);

    let seq = root.join("usr").join("bin").join("seq");
    assert_eq!(
        windows_operand_file_path(seq.clone(), &env_vars),
        root.join("usr").join("bin").join("seq.exe"),
        "missing as-spelled + seq.exe on disk resolves to the exe"
    );

    let conf = root.join("etc").join("i177.conf");
    assert_eq!(
        windows_operand_file_path(conf.clone(), &env_vars),
        conf,
        "existing as-spelled file is handed out verbatim"
    );

    let dir = root.join("usr").join("bin").join("dirboth");
    assert_eq!(
        windows_operand_file_path(dir.clone(), &env_vars),
        dir,
        "existing directory wins over the .exe sibling"
    );

    let missing = root.join("usr").join("bin").join("nope");
    assert_eq!(
        windows_operand_file_path(missing.clone(), &env_vars),
        missing,
        "neither spelling exists: as-spelled stands, no blind append"
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn shell_tree_file_operands_verbatim_for_coreutils_resolve_for_others() {
    // niubash#346: the argv funnel used to hand every non-shell child the
    // RESOLVED spelling for a file operand that exists only as
    // `<name>.exe` (`head -1 /usr/bin/seq` used to fail with "cannot open
    // ...\usr\bin\seq", niubash#177). The coreutils class now resolves
    // that spelling in-child (WinuxCmd native_path.cppm
    // shell_tree_to_native_w applies the same open order), so the engine
    // hands them the shell-tree spelling VERBATIM; every other child class
    // still gets the resolved native spelling.
    let root = i177_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
    let applet = root.join("usr").join("bin").join("seq.exe");
    let native = PathBuf::from("git.exe");

    let seq_exe = root.join("usr").join("bin").join("seq.exe");
    let usr_bin = root.join("usr").join("bin");
    let conf = root.join("etc").join("i177.conf");
    let missing = root.join("usr").join("bin").join("nope");

    // Coreutils class: verbatim shell-tree spellings (winuxcmd resolves
    // the `.exe` leaf itself, and `ls -d` keeps the operand spelling).
    for program in [&dispatcher, &applet] {
        for operand in [
            "/usr/bin/seq",
            "/usr/bin",
            "/etc/i177.conf",
            "/usr/bin/nope",
        ] {
            assert_eq!(
                child_argv(program, &[operand], &env_vars),
                vec![operand.to_string()],
                "{program:?}: coreutils operand {operand:?} stays verbatim"
            );
        }
    }

    // Non-shell class: the resolved native spelling.
    assert_eq!(
        child_argv(&native, &["/usr/bin/seq"], &env_vars),
        vec![seq_exe.to_string_lossy().into_owned()],
        "native child must receive the resolved .exe spelling"
    );
    assert_eq!(
        child_argv(&native, &["/usr/bin"], &env_vars),
        vec![usr_bin.to_string_lossy().into_owned()],
        "native child: directory operand keeps the plain form"
    );
    assert_eq!(
        child_argv(&native, &["/etc/i177.conf"], &env_vars),
        vec![conf.to_string_lossy().into_owned()],
        "native child: existing file operand keeps the plain form"
    );
    assert_eq!(
        child_argv(&native, &["/usr/bin/nope"], &env_vars),
        vec![missing.to_string_lossy().into_owned()],
        "native child: missing under both spellings keeps the original"
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn virtual_system_root_operand_resolution_keeps_option_b_and_legacy_verbatim() {
    // The resolution rides ONLY on the root-map translation (#164):
    // drive forms, /dev/*, "/" and switches never enter the class, and
    // the legacy dialect hatch reverts the whole translation unchanged.
    let root = i177_fixture_root();
    let mut legacy = i164_rooted_env(&root);
    legacy.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // /mnt/c is not listed here; its coreutils-verbatim contract is pinned
    // by
    // shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others
    // and windows_mnt_drive_argument_translates_for_non_coreutils_children.
    // /c/Windows moved out with rubash#592 (drive forms translate for the
    // applet class too); /cygdrive/d/x stays — it folds in-child.
    for verbatim in [
        "/cygdrive/d/x",
        "/",
        "/dev/null",
        "/nologo",
        "relative/file",
    ] {
        assert_eq!(
            child_argv(&dispatcher, &[verbatim], &i164_rooted_env(&root)),
            vec![verbatim.to_string()],
            "{verbatim:?} must stay verbatim for the applet"
        );
    }

    // Legacy dialect: the #164 translation never applies, so neither
    // does the operand resolution (pre-fix behavior byte-for-byte).
    assert_eq!(
        child_argv(&dispatcher, &["/usr/bin/seq"], &legacy),
        vec!["/usr/bin/seq".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_argument_shape_class() {
    // The admission predicate owns the class boundary: install-tree
    // components under a configured root, the temp namespaces, and
    // /home. Drive forms, /dev, switches, relative words and the empty
    // string are not in the class.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    for shape in [
        "/usr",
        "/usr/bin",
        "/bin",
        "/etc",
        "/etc/passwd",
        "/lib",
        "/lib64",
        "/opt",
        "/sbin",
        "/var/log",
        "/var/tmp",
        "/tmp",
        "/tmp/x",
        "/home",
        "/home/u",
    ] {
        assert!(
            windows_virtual_system_root_argument(shape, &env_vars),
            "{shape:?} is a virtual system root"
        );
    }
    for shape in [
        "/c/Windows",
        "/d",
        "/mnt/c",
        "/cygdrive/d/x",
        "/dev/null",
        "/",
        "/nologo",
        "/CN=test",
        "usr/bin",
        "",
    ] {
        assert!(
            !windows_virtual_system_root_argument(shape, &env_vars),
            "{shape:?} is not a virtual system root"
        );
    }

    // Without a configured shell root the install-tree components have
    // no root-map entry (the tools-dir fallback belongs to command
    // lookup, not argv), while the temp namespaces still do.
    let unrooted = HashMap::new();
    assert!(!windows_virtual_system_root_argument("/usr/bin", &unrooted));
    assert!(!windows_virtual_system_root_argument("/etc", &unrooted));
    assert!(windows_virtual_system_root_argument("/tmp", &unrooted));
    assert!(windows_virtual_system_root_argument(
        "/var/tmp/x",
        &unrooted
    ));

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_shell_namespace_argument_shape_class() {
    // niubash#346: the predicate that hands the bundled coreutils the
    // spelling verbatim is the shell-tree class — virtual system roots,
    // the temp namespaces, /home, the /mnt/X WSL drive form, the bare "/"
    // and /dev/* — and nothing else. Drive forms (/d/x, /cygdrive/d/x)
    // stay outside: they keep rubash#592's engine translation.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    for shape in [
        "/usr",
        "/usr/bin",
        "/etc/passwd",
        "/tmp",
        "/tmp/x",
        "/var/tmp",
        "/home",
        "/home/u",
        "/mnt/c",
        "/mnt/d/repo/x",
        "/",
        "/dev",
        "/dev/null",
    ] {
        assert!(
            windows_shell_namespace_argument(shape, &env_vars),
            "{shape:?} is a shell-tree spelling"
        );
    }
    for shape in [
        "/c/Windows",
        "/d",
        "/cygdrive/d/x",
        "/nologo",
        "/CN=test",
        "relative/file",
        r"\n",
        "",
    ] {
        assert!(
            !windows_shell_namespace_argument(shape, &env_vars),
            "{shape:?} is not a shell-tree spelling"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_merged_listing_scan_preserves_path_and_extension_order() {
    // rubash#159 merged scan must match the per-candidate stat walk it
    // replaced (GNU findcmd.c:623 find_user_command_in_path: first
    // match wins in PATH order; executable_candidate order within a
    // directory: PATHEXT extensions before the bare extensionless
    // file). Case policy since rubash#799: the command stem matches
    // byte-for-byte (GNU's findcmd walk is a literal join+stat — WSL
    // 5.3 oracle), only the appended extension folds ASCII case.
    let dir_a = std::env::temp_dir().join("rubash-merged-scan-a");
    let dir_b = std::env::temp_dir().join("rubash-merged-scan-b");
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    fs::write(dir_a.join("toolA.exe"), b"").unwrap();
    fs::write(dir_b.join("toolA.exe"), b"").unwrap(); // later PATH dir loses
    fs::write(dir_b.join("TOOLB.exe"), b"").unwrap(); // stem-exact hit only
    let wrapper = dir_b.join("code.cmd");
    let script = dir_b.join("code");
    fs::write(&wrapper, b"").unwrap();
    fs::write(&script, b"").unwrap(); // extension probe wins over bare file

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "PATH".to_string(),
        format!(
            "{};{};C:/definitely/missing-dir",
            dir_a.display(),
            dir_b.display()
        ),
    );
    env_vars.insert("PATHEXT".to_string(), ".COM;.EXE;.BAT;.CMD".to_string());

    assert_eq!(
        find_user_command("toolA", &env_vars),
        Some(dir_a.join("toolA.exe"))
    );
    // rubash#799 as relaxed by #1283: lowercase `toolb` reaches
    // on-disk `TOOLB.exe` through the ASCII stem fold and reports the
    // ON-DISK spelling, and so does `TOOLB` (byte-equal and folded
    // spellings converge on the same file on a case-folding volume).
    assert_eq!(
        find_user_command("toolb", &env_vars),
        Some(dir_b.join("TOOLB.exe"))
    );
    assert_eq!(
        find_user_command("TOOLB", &env_vars),
        Some(dir_b.join("TOOLB.exe"))
    );
    assert_eq!(find_user_command("code", &env_vars), Some(wrapper));
    // A miss in every listed directory stays a miss.
    assert_eq!(find_user_command("no_such_tool_xyz", &env_vars), None);

    let _ = fs::remove_dir_all(dir_a);
    let _ = fs::remove_dir_all(dir_b);
}

#[cfg(windows)]
#[test]
fn windows_listing_cache_finds_files_that_appear_but_not_ghosts() {
    // rubash#392: before a miss is concluded every candidate name is
    // stat'ed directly (GNU find_in_path_element -> file_status
    // semantics — no timestamp oracle, which on Windows cannot prove
    // an entry set did not move), so a file created inside an
    // already-listed PATH directory (the `wpm` unlink+create window,
    // WinuxCmd#1188/#1206) is found on the next lookup instead of
    // staying "command not found" for the life of the process. A name
    // with no file behind it stays a miss, and `hash -r`
    // (phash_flush, builtins/hash.def:150) still drops everything.
    let dir = std::env::temp_dir().join("rubash-listing-negative-boundary");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());

    assert_eq!(find_user_command("late_tool", &env_vars), None);
    assert_eq!(find_user_command("late_tool2", &env_vars), None);

    fs::write(dir.join("late_tool.exe"), b"").unwrap();
    fs::write(dir.join("late_tool2.exe"), b"").unwrap();

    // The files appeared: both names resolve now, including the
    // never-seen-before `late_tool2` -- the listing staleness is gone.
    assert_eq!(
        find_user_command("late_tool", &env_vars),
        Some(dir.join("late_tool.exe"))
    );
    assert_eq!(
        find_user_command("late_tool2", &env_vars),
        Some(dir.join("late_tool2.exe"))
    );
    // ...while a name with no file behind it is still a miss, and
    // stays findable the moment its file appears.
    assert_eq!(find_user_command("late_tool3", &env_vars), None);
    fs::write(dir.join("late_tool3.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("late_tool3", &env_vars),
        Some(dir.join("late_tool3.exe"))
    );

    // A probe hit is a staleness signal, never a match: the
    // filesystem folds case, so `ghost_tool` stats true against
    // on-disk `GHOST_TOOL.exe`; the rescan refreshes the listing and
    // the stem fold then resolves it (rubash#799 as relaxed by
    // #1283), reporting the on-disk spelling.
    fs::write(dir.join("GHOST_TOOL.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("ghost_tool", &env_vars),
        Some(dir.join("GHOST_TOOL.exe"))
    );
    assert_eq!(
        find_user_command("GHOST_TOOL", &env_vars),
        Some(dir.join("GHOST_TOOL.exe"))
    );

    // `hash -r` drops everything; the fresh listing sees the files.
    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(
        find_user_command("late_tool", &env_vars),
        Some(dir.join("late_tool.exe"))
    );

    // A PATH change still resets the scan scaffold (fingerprint
    // mismatch), and the newly created file is visible either way.
    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(find_user_command("late_tool4", &env_vars), None);
    fs::write(dir.join("late_tool4.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("late_tool4", &env_vars),
        Some(dir.join("late_tool4.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", std::env::temp_dir().display(), dir.display()),
    );
    assert_eq!(
        find_user_command("late_tool4", &env_vars),
        Some(dir.join("late_tool4.exe"))
    );

    let _ = fs::remove_dir_all(dir);
}

#[cfg(windows)]
#[test]
fn windows_nohash_mode_memoizes_misses_with_probe_gate() {
    // GNU findcmd.c:348-427 search_for_command with hashing disabled
    // (`set +h`): no phash_search / phash_insert, every lookup
    // re-walks PATH. rubash#159 memoized that walk per fingerprint;
    // rubash#392 keeps the walk cache and rubash#1723 memoizes misses
    // again but gates every memoized-miss serve on the candidate probe
    // grid, so GNU's re-scan semantics hold for a command that appears
    // mid-session -- in a later directory or in the same one.
    let dir0 = std::env::temp_dir().join("rubash-nohash-memo-0");
    let dir1 = std::env::temp_dir().join("rubash-nohash-memo-1");
    let _ = fs::remove_dir_all(&dir0);
    let _ = fs::remove_dir_all(&dir1);
    fs::create_dir_all(&dir0).unwrap();
    fs::create_dir_all(&dir1).unwrap();
    let later = dir1.join("memo_tool.exe");
    fs::write(&later, b"").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir0.display(), dir1.display()),
    );
    env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

    // Positive: NOT memoized in the results map. Deletion is observed
    // on the next lookup because every listing hit is confirmed with
    // a live is_file() -- with hashing on, the stale cached path
    // would be returned instead (GNU phash without checkhash).
    assert_eq!(
        find_user_command("memo_tool", &env_vars),
        Some(later.clone())
    );
    fs::remove_file(&later).unwrap();
    assert_eq!(find_user_command("memo_tool", &env_vars), None);

    // Positives track a PATH reorder (fingerprint change resets the
    // scan scaffold): the now-first directory wins.
    fs::write(dir1.join("memo_hit.exe"), b"").unwrap();
    fs::write(dir0.join("memo_hit.exe"), b"").unwrap();
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir1.display(), dir0.display()),
    );
    assert_eq!(
        find_user_command("memo_hit", &env_vars),
        Some(dir1.join("memo_hit.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir0.display(), dir1.display()),
    );
    assert_eq!(
        find_user_command("memo_hit", &env_vars),
        Some(dir0.join("memo_hit.exe"))
    );

    // Miss: NOT memoized (rubash#392). GNU finds the file on the next
    // lookup and so must we -- with or without a fingerprint change.
    assert_eq!(find_user_command("memo_missing", &env_vars), None);
    fs::write(dir1.join("memo_missing.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("memo_missing", &env_vars),
        Some(dir1.join("memo_missing.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir1.display(), dir0.display()),
    );
    assert_eq!(
        find_user_command("memo_missing", &env_vars),
        Some(dir1.join("memo_missing.exe"))
    );

    let _ = fs::remove_dir_all(dir0);
    let _ = fs::remove_dir_all(dir1);
}

#[cfg(windows)]
#[test]
fn windows_memoized_miss_self_heals_via_probe_grid() {
    // rubash#1723: GNU never remembers a failed search — a memoized
    // miss (the `set +h` / tempenv-PATH bypass) is served only after
    // the rubash#392 probe grid re-stats every candidate spelling
    // under every PATH dir, so a command that appears inside an
    // already-listed directory (the `wpm` unlink+create window) is
    // found on the next lookup WITHOUT `hash -r` or a PATH change —
    // findcmd.c:348-380 re-stats hashed entries and findcmd.c:623-697
    // re-walks $PATH for every unhashed lookup.
    let dir = std::env::temp_dir().join("rubash-memoized-miss-gate");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());
    env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    // The miss is memoized (rubash#159)...
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "")
                .results
                .get("gate_tool")
                .cloned()
        },
        Some(None)
    );
    // ...and a still-absent repeat stays absent WITHOUT growing the
    // listings: the bounded probe grid (stat walk) ran, not the full
    // directory re-scan (rubash#159 miss-cost contract).
    let listings_before = {
        let mut stores = command_lookup_stores();
        session_lookup_slice(&mut stores, "").listings.len()
    };
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "").listings.len()
        },
        listings_before
    );

    // The wpm window: create inside the already-listed directory; the
    // next lookup drops the stale memo and resolves the file.
    fs::write(dir.join("gate_tool.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("gate_tool", &env_vars),
        Some(dir.join("gate_tool.exe"))
    );
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "")
                .results
                .get("gate_tool")
                .cloned()
        },
        None
    );

    let _ = fs::remove_dir_all(dir);
    clear_command_lookup_cache(&HashMap::new());
}

// unixwin/niubash#659: std::fs::canonicalize on Windows returns
// extended-length verbatim paths (\\?\C:\..., \\?\UNC\...). GNU's
// physical path always comes from getcwd after a real chdir
// (builtins/common.c:592 get_working_directory), which never
// carries that prefix, so neither a session-cwd probe result nor
// the PWD display form may keep it (1.4.4 regression via G-02).
#[cfg(windows)]
#[test]
fn issue659_strip_verbatim_prefix_restores_getcwd_form() {
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\C:\Users\cmx\AppData\Local\Temp")),
        PathBuf::from(r"C:\Users\cmx\AppData\Local\Temp")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
        PathBuf::from(r"\\server\share\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"C:\plain\dir")),
        PathBuf::from(r"C:\plain\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\server\share")),
        PathBuf::from(r"\\server\share")
    );
}

#[cfg(windows)]
#[test]
fn issue659_canonicalize_native_reports_getcwd_form() {
    let resolved = canonicalize_native(&std::env::temp_dir()).unwrap();
    let text = resolved.to_string_lossy();
    assert!(!text.starts_with(r"\\?\"), "{text}");
}

#[cfg(windows)]
#[test]
fn issue659_pwd_display_of_verbatim_physical_path_is_posix() {
    assert_eq!(
        shell_pwd_display_path(r"\\?\C:\Users\cmx\AppData\Local\Temp"),
        "/c/Users/cmx/AppData/Local/Temp"
    );
    assert_eq!(shell_pwd_display_path("//?/C:/Users/cmx"), "/c/Users/cmx");
    assert_eq!(
        shell_pwd_display_path(r"\\?\UNC\server\share\dir"),
        "//server/share/dir"
    );
}

#[cfg(windows)]
#[test]
fn hash_consult_returns_spawnable_fs_path_for_display_spelling() {
    // rubash#3845 (introduced by #3554's verbatim-served return):
    // the hash-table consult must hand back the FILESYSTEM path of
    // the served spelling. The table stores the shell-domain
    // display form (/x/...) for `hash -t` fidelity; feeding that
    // spelling to Command::new spawn routes ENOENTs — the
    // issue1230 comsub pipeline-stage diagnostic on stderr.
    // GNU execute_cmd.c:6133 shell_execve execve()s the recorded
    // string, which on unix already IS the fs path; on Windows the
    // fs form comes from shell_path_to_windows, the same funnel
    // record_command_resolution used to build the mirror.
    let dir = std::env::temp_dir().join(format!("rubash-3845-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let tool = dir.join("rubash3845tool.exe");
    fs::write(&tool, b"MZ").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().into_owned());
    env_vars.insert("PWD".to_string(), dir.to_string_lossy().into_owned());
    // The recorded spelling is the shell-domain display form,
    // exactly what record_command_resolution stores for a
    // PATH-walk hit; the mirror entry is its fs-path twin.
    let display = crate::executor::execution_misc::shell_display_path(
        &tool.to_string_lossy().replace('\\', "/"),
    );
    let sep = crate::executor::markers::HASH_ENV_FIELD_SEP;
    env_vars.insert(
        "__RUBASH_HASH_TABLE".to_string(),
        format!("rubash3845tool={display}{sep}1{sep}0{sep}0"),
    );
    set_command_lookup_cache("rubash3845tool", Some(tool.clone()), &env_vars);

    let found = find_user_command("rubash3845tool", &env_vars).expect("hashed command resolves");
    assert!(
        found.is_file(),
        "hash consult must return the spawnable fs path, got {}",
        found.display()
    );
    assert_eq!(found.canonicalize().unwrap(), tool.canonicalize().unwrap());

    let _ = fs::remove_dir_all(&dir);
}

#[allow(dead_code)]
pub(super) fn windows_shell_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    let bytes = value.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        format!(
            "/{}/{}",
            char::from(bytes[0].to_ascii_lowercase()),
            &value[3..]
        )
    } else {
        value
    }
}

#[test]
fn collapse_posix_leading_slashes_preserves_double_slash_and_unc() {
    assert_eq!(collapse_posix_leading_slashes("/////dev", false), "/dev");
    assert_eq!(collapse_posix_leading_slashes("///tmp/a", false), "/tmp/a");
    assert_eq!(
        collapse_posix_leading_slashes("////c/Users", false),
        "/c/Users"
    );
    assert_eq!(collapse_posix_leading_slashes("/////", false), "/");
    // Exactly two leading slashes stay intact (UNC root / POSIX //).
    assert_eq!(
        collapse_posix_leading_slashes("//server/share", false),
        "//server/share"
    );
    assert_eq!(collapse_posix_leading_slashes("//dev", false), "//dev");
    // Backslash-led UNC / device paths are never collapsed.
    assert_eq!(
        collapse_posix_leading_slashes("///server/share", true),
        "///server/share"
    );
    assert_eq!(collapse_posix_leading_slashes("//./CON", true), "//./CON");
    assert_eq!(collapse_posix_leading_slashes("/dev", false), "/dev");
    assert_eq!(
        collapse_posix_leading_slashes("rel/path", false),
        "rel/path"
    );
}

#[test]
fn issue4743_root_multi_slash_normalization_and_unc_preservation() {
    let root = Path::new("/virtual-niu-root");
    // /test/test.txt -> <root>/test/test.txt
    assert_eq!(
        super::shell_root_map::map_logical_path(
            &normalize_external_posix_path("/test/test.txt"),
            root
        ),
        Some(root.join("test").join("test.txt"))
    );
    // //test/test.txt -> preserved as UNC (never mapped under shell root)
    assert_eq!(
        normalize_external_posix_path("//test/test.txt"),
        "//test/test.txt"
    );
    assert_eq!(
        super::shell_root_map::map_logical_path(
            &normalize_external_posix_path("//test/test.txt"),
            root
        ),
        None
    );
    // /////test/test.txt -> collapsed to /test/test.txt -> <root>/test/test.txt
    assert_eq!(
        normalize_external_posix_path("/////test/test.txt"),
        "/test/test.txt"
    );
    assert_eq!(
        super::shell_root_map::map_logical_path(
            &normalize_external_posix_path("/////test/test.txt"),
            root
        ),
        Some(root.join("test").join("test.txt"))
    );
    // Virtual roots and /mnt/X with 3+ leading slashes classify identically to single slash.
    let env: HashMap<String, String> = HashMap::new();
    for (multi, single) in [
        ("/////tmp/a", "/tmp/a"),
        ("///etc/hosts", "/etc/hosts"),
        ("////mnt/c/foo", "/mnt/c/foo"),
    ] {
        let norm = normalize_external_posix_path(multi);
        assert_eq!(norm, single);
        assert!(
            super::windows_argv::windows_external_absolute_argument_needs_translation(&norm, &env)
        );
    }
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            &normalize_external_posix_path("//test/test.txt"),
            &env
        )
    );
}
