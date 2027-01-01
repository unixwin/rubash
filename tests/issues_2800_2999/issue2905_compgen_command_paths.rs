//! The bash-completion command helper uses -c -o plusdirs on the typed
//! path. A PATH scan cannot produce the "./bin/" spelling expected by
//! TestValgrind::test_5. These fixtures are only listed, never executed.

use std::fs;
use std::process::Command;

#[test]
fn issue2905_compgen_command_path_lists_runnable_files_and_dirs() {
    let root = std::env::temp_dir().join(format!("rubash-2905-cmdpath-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(bin.join("subdir")).unwrap();
    let app = bin.join("app.exe");
    fs::write(&app, b"").unwrap();
    fs::write(bin.join("about.txt"), b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "--noprofile",
            "--norc",
            "-c",
            r#"compgen -c -o plusdirs -- ./bin/a
compgen -A command -- bin/s
compgen -c -- ./bin/about
echo status=$?
compgen -f -- ./bin/about"#,
        ])
        .current_dir(&root)
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .env_remove("GLOBIGNORE")
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "./bin/app.exe\nbin/subdir\nstatus=1\n./bin/about.txt\n"
    );
}

#[test]
fn issue2905_compgen_command_path_includes_exact_cwd_directory_before_path() {
    let root = std::env::temp_dir().join(format!("rubash-2905-bare-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("bin")).unwrap();
    fs::create_dir(root.join("bin/tool")).unwrap();
    let path = root.join("commands");
    fs::create_dir(&path).unwrap();
    let app = path.join("binary.exe");
    fs::write(&app, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "--noprofile",
            "--norc",
            "-c",
            r#"compgen -c -- bi
compgen -c -o plusdirs -- bin
cd bin
compgen -c -- too
echo status=$?
compgen -A command -- tool"#,
        ])
        .current_dir(&root)
        .env("PATH", path)
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "bind\nbinary.exe\nbind\nbin\nbinary.exe\nbin\nstatus=1\ntool\n"
    );
}

#[test]
fn issue2905_compgen_command_path_globs_keep_only_runnable_matches() {
    let root = std::env::temp_dir().join(format!("rubash-2905-glob-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(bin.join("adir")).unwrap();
    let app = bin.join("app.exe");
    fs::write(&app, b"").unwrap();
    fs::write(bin.join("about.txt"), b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "--noprofile",
            "--norc",
            "-c",
            r#"compgen -c -- 'bin/a*'
compgen -A command -P pre -S post -X '*dir' -- 'bin/a*'
compgen -c -W 'bin/other' -- 'bin/none*'
echo status=$?
set -f
compgen -c -- 'bin/a[p]?.exe'"#,
        ])
        .current_dir(&root)
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .env_remove("GLOBIGNORE")
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "bin/adir\nbin/app.exe\nprebin/app.exepost\nstatus=1\nbin/app.exe\n"
    );
}

/// Readline filters the directory stream in place. Neither the two special
/// names nor the other dot entries have fixed positions across filesystems.
#[cfg(target_os = "linux")]
#[test]
fn issue2905_compgen_command_path_preserves_explicit_dot_order() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("rubash-2905-dots-{}", std::process::id()));
    let bin = root.join("bin");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&bin).unwrap();
    for name in [".zed", "..more", ".a", "visible"] {
        fs::create_dir(bin.join(name)).unwrap();
    }
    for (name, mode) in [(".cmd", 0o700), (".data", 0o600)] {
        let path = bin.join(name);
        fs::write(&path, b"").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    // Read the directory stream with libc::opendir/readdir64 directly so the
    // oracle matches explicit_dot_entries and GNU readline (ls -aU1 can reorder
    // `.` and `..` relative to raw readdir64 on some filesystems).
    let names: Vec<String> = {
        use std::ffi::{CStr, CString};
        use std::os::unix::ffi::OsStrExt;

        let c_bin = CString::new(bin.as_os_str().as_bytes()).unwrap();
        let mut entries = Vec::new();
        // SAFETY: c_bin is a valid NUL-terminated path; dir is checked non-null
        // before readdir64 and closed unconditionally with closedir.
        unsafe {
            let dir = libc::opendir(c_bin.as_ptr());
            assert!(!dir.is_null(), "opendir failed for {}", bin.display());
            loop {
                let ent = libc::readdir64(dir);
                if ent.is_null() {
                    break;
                }
                let raw = CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes();
                entries.push(String::from_utf8(raw.to_vec()).unwrap());
            }
            libc::closedir(dir);
        }
        entries
    };
    let expected = |dir: &str, prefix: &str, exclude: &[&str]| {
        names
            .iter()
            .map(String::as_str)
            .filter(|name| name.starts_with(prefix) && !exclude.contains(name))
            .map(|name| format!("{dir}{name}\n"))
            .collect::<String>()
    };
    let commands = expected("bin/", ".", &[".data"]);
    let dirs = expected("bin/", ".", &[".cmd", ".data"]);
    for (cwd, action, output) in [
        (&root, "-c -- bin/.", commands.clone()),
        (&root, "-c -o plusdirs -- bin/.", commands + &dirs),
        (&root, "-c -- bin/..", expected("bin/", "..", &[])),
        (
            &root,
            "-c -- bin/",
            expected("bin/", "", &[".", "..", ".data"]),
        ),
        (&root, "-f -- bin/.", expected("bin/", ".", &[])),
        (&root, "-d -- bin/.", dirs),
        (&bin, "-f -- .", expected("", ".", &[])),
        (&bin, "-d -- .", expected("", ".", &[".cmd", ".data"])),
        (&bin, "-f -- ..", expected("", "..", &[])),
        (&bin, "-d -- ..", expected("", "..", &[])),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .args(["--noprofile", "--norc", "-c", &format!("compgen {action}")])
            .current_dir(cwd)
            .env("LC_ALL", "C")
            .env_remove("BASH_ENV")
            .output()
            .unwrap();
        assert!(out.status.success(), "{action}: {out:?}");
        assert!(out.stderr.is_empty(), "{action}: {out:?}");
        assert_eq!(out.stdout, output.as_bytes(), "{action}");
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn issue2905_compgen_command_path_bounds_home_expansion() {
    let root = std::env::temp_dir().join(format!("rubash-2905-home-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("~/bin/app")).unwrap();
    fs::create_dir_all(root.join("~/sub/bin/another")).unwrap();
    fs::create_dir_all(root.join("~/sub/sub/bin/also")).unwrap();
    let run = |home: &str| {
        Command::new(env!("CARGO_BIN_EXE_rubash"))
            .args([
                "--noprofile",
                "--norc",
                "-c",
                "compgen -c -- '~/bin/a'; compgen -d -- '~/bin/a'; compgen -f -- '~/bin/a'",
            ])
            .current_dir(&root)
            .env("HOME", home)
            .env_remove("BASH_ENV")
            .output()
            .unwrap()
    };
    let literal = run("~");
    let nested = run("~/sub");
    let missing = run("~/missing");
    fs::remove_dir_all(&root).unwrap();
    for out in [&literal, &nested, &missing] {
        assert!(out.stderr.is_empty(), "{out:?}");
    }
    assert!(literal.status.success());
    assert_eq!(literal.stdout, b"~/bin/app\n~/bin/app\n~/bin/app\n");
    assert!(nested.status.success());
    assert_eq!(nested.stdout, b"~/bin/also\n~/bin/another\n~/bin/another\n");
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
}
