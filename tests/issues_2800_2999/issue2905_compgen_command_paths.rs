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
