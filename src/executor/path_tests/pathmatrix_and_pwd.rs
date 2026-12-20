#[cfg(windows)]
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
