//! rubash#4481 — bad interpreter diagnostics on the fallback/Windows `#!`
//! refusal path must use `sys_error_prefix()` (not hardcoded `bash: `) and
//! include the trailing `: No such file or directory` reason.
//!
//! GNU ownership: `execute_cmd.c:6184` reports the refusal via
//! `sys_error("%s: %s: %s", command, interp, "bad interpreter")` — using
//! the shell/script error prefix (`error_prolog(0)`, no `line N:`) and
//! appending `: <strerror>`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_dir(tag: &str) -> ScratchDir {
    let dir = std::env::temp_dir().join(format!(
        "rubash-4481-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    ScratchDir(dir)
}

fn write_bad_interp_script(dir: &Path) {
    let script = dir.join("badinterp.sh");
    std::fs::write(&script, "#!/nonexistent/interp_xyz\necho hi\n").expect("write badinterp.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod badinterp.sh");
    }
}

#[test]
fn issue4481_bad_interpreter_uses_shell_prefix_and_trailing_reason() {
    let dir = scratch_dir("diag");
    let script = dir.0.join("badinterp.sh");
    std::fs::write(&script, "#!/nonexistent/interp_4481\necho hi\n").expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");
    }

    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir.0)
        .args(["-c", "./badinterp.sh", "mysh"])
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(126));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with("mysh: "),
        "expected argv0 prefix 'mysh: ', got: {stderr:?}"
    );
    assert!(
        stderr.contains(
            "./badinterp.sh: /nonexistent/interp_4481: bad interpreter: No such file or directory"
        ),
        "expected GNU bad interpreter diagnostic with reason, got: {stderr:?}"
    );
}

#[test]
fn issue4481_bad_interpreter_uses_script_prefix_and_includes_reason() {
    let guard = scratch_dir("script");
    let dir = &guard.0;
    write_bad_interp_script(dir);
    std::fs::write(dir.join("driver.sh"), "./badinterp.sh\n").expect("write driver.sh");

    let out = Command::new(BIN)
        .arg("driver.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("run rubash driver.sh");
    let _ = std::fs::remove_dir_all(&dir);

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(126), "stderr: {stderr}");
    assert_eq!(
        stderr,
        "driver.sh: ./badinterp.sh: /nonexistent/interp_xyz: bad interpreter: No such file or directory\n"
    );
}

#[test]
fn issue4481_bad_interpreter_dash_c_does_not_hardcode_bash_prefix() {
    let guard = scratch_dir("dash-c");
    let dir = &guard.0;
    write_bad_interp_script(dir);

    let out = Command::new(BIN)
        .args(["-c", "./badinterp.sh"])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .expect("run rubash -c");
    let _ = std::fs::remove_dir_all(&dir);

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(126), "stderr: {stderr}");
    assert!(
        stderr.ends_with(
            ": ./badinterp.sh: /nonexistent/interp_xyz: bad interpreter: No such file or directory\n"
        ),
        "stderr: {stderr}"
    );
    assert!(
        !stderr.starts_with("bash: "),
        "bad-interpreter diagnostic must not hardcode `bash:`: {stderr}"
    );
}
