//! Regression tests for rubash#4742:
//! Nested shells (both spawned child processes via `compose_child_environment`
//! and in-process direct shell scripts via `child_shell_environment`) must
//! inherit configured `__RUBASH_SHELL_ROOT` and `__RUBASH_MACHINE_SHELL_ROOT`
//! without leaking them into user-visible `export -p` / `declare -x`.

use std::path::PathBuf;
use std::process::Command;

use rubash::api::Session;

fn temp_dir_for(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4742-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn issue4742_shell_roots_stay_out_of_user_exports() {
    let base = temp_dir_for("exports");
    let root = base.join("user-root");
    let machine_root = base.join("machine-root");
    std::fs::create_dir_all(root.join("work")).expect("create virtual /work");
    std::fs::create_dir_all(&machine_root).expect("create machine root");

    let mut session = Session::builder()
        .shell_root(root.clone())
        .machine_shell_root(machine_root.clone())
        .build()
        .expect("session builds");

    assert!(
        session
            .environment()
            .iter()
            .all(|(k, _)| k != "__RUBASH_SHELL_ROOT" && k != "__RUBASH_MACHINE_SHELL_ROOT"),
        "internal shell-root markers must not become user-exported variables"
    );

    let outcome = session
        .run_line("export -p > /work/exports.txt")
        .expect("run export -p");
    assert_eq!(outcome.status, 0);
    let exports =
        std::fs::read_to_string(root.join("work").join("exports.txt")).expect("read exports");
    assert!(
        !exports.contains("__RUBASH_SHELL_ROOT")
            && !exports.contains("__RUBASH_MACHINE_SHELL_ROOT"),
        "internal shell-root markers must not leak into `export -p`: {exports}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn issue4742_direct_shell_script_inherits_shell_root_and_machine_root() {
    let base = temp_dir_for("direct-script");
    let root = base.join("user-root");
    let machine_root = base.join("machine-root");
    std::fs::create_dir_all(root.join("etc")).expect("create virtual /etc");
    std::fs::create_dir_all(root.join("work")).expect("create virtual /work");
    std::fs::create_dir_all(&machine_root).expect("create machine root");

    // A shebangless executable script takes `execute_direct_shell_script`
    // -> `child_shell_environment()` on every platform.
    let script_path = root.join("work").join("probe.sh");
    std::fs::write(
        &script_path,
        "test -d /etc && echo ETC_OK || echo ETC_FAIL\nprintf '%s|%s\\n' \"$__RUBASH_SHELL_ROOT\" \"$__RUBASH_MACHINE_SHELL_ROOT\"\nexport -p\n",
    )
    .expect("write probe script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
    }

    let mut session = Session::builder()
        .shell_root(root.clone())
        .machine_shell_root(machine_root.clone())
        .build()
        .expect("session builds");

    let outcome = session
        .run_line("/work/probe.sh > /work/out.txt")
        .expect("exec direct script");
    assert_eq!(outcome.status, 0);

    let stdout =
        std::fs::read_to_string(root.join("work").join("out.txt")).expect("read captured output");
    let expected_roots = format!(
        "{}|{}",
        root.to_string_lossy(),
        machine_root.to_string_lossy()
    );
    let mut lines = stdout.lines();
    assert_eq!(
        lines.next().unwrap_or(""),
        "ETC_OK",
        "direct shell script must resolve virtual /etc"
    );
    assert_eq!(
        lines.next().unwrap_or(""),
        expected_roots,
        "direct shell script must inherit __RUBASH_SHELL_ROOT and __RUBASH_MACHINE_SHELL_ROOT"
    );
    for line in lines {
        assert!(
            !line.contains("__RUBASH_SHELL_ROOT") && !line.contains("__RUBASH_MACHINE_SHELL_ROOT"),
            "internal shell-root markers must not leak into `export -p`: {line}"
        );
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn issue4742_nested_rubash_process_preserves_inherited_shell_roots() {
    let base = temp_dir_for("nested-proc");
    let root = base.join("user-root");
    let machine_root = base.join("machine-root");
    std::fs::create_dir_all(root.join("etc")).expect("create virtual /etc");
    std::fs::create_dir_all(root.join("work")).expect("create virtual /work");
    std::fs::create_dir_all(&machine_root).expect("create machine root");

    let script_path = root.join("work").join("nested.sh");
    std::fs::write(
        &script_path,
        "test -d /etc && echo ETC_OK || echo ETC_FAIL\nprintf '%s|%s\\n' \"$__RUBASH_SHELL_ROOT\" \"$__RUBASH_MACHINE_SHELL_ROOT\"\nexport -p\n",
    )
    .expect("write nested script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
    }

    // Outer rubash inherits __RUBASH_SHELL_ROOT / __RUBASH_MACHINE_SHELL_ROOT
    // from process env (the exact startup path of a nested niu/rubash) and
    // spawns a real child rubash process via `compose_child_environment()`.
    let rubash_bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(rubash_bin)
        .arg("-c")
        .arg("/work/nested.sh")
        .env("__RUBASH_SHELL_ROOT", &root)
        .env("__RUBASH_MACHINE_SHELL_ROOT", &machine_root)
        .output()
        .expect("spawn outer rubash");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let expected_roots = format!(
        "{}|{}",
        root.to_string_lossy(),
        machine_root.to_string_lossy()
    );
    let mut lines = stdout.lines();
    assert_eq!(lines.next().unwrap_or(""), "ETC_OK");
    assert_eq!(lines.next().unwrap_or(""), expected_roots);
    for line in lines {
        assert!(
            !line.contains("__RUBASH_SHELL_ROOT") && !line.contains("__RUBASH_MACHINE_SHELL_ROOT"),
            "internal shell-root markers must not leak into nested `export -p`: {line}"
        );
    }

    let _ = std::fs::remove_dir_all(&base);
}
