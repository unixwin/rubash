use super::*;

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

mod miss_cache_and_pwd;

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
