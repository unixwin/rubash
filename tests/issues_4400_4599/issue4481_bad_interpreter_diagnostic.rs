//! rubash#4481 — bad interpreter diagnostics on the fallback/Windows `#!`
//! refusal path must use `sys_error_prefix()` (not hardcoded `bash: `) and
//! include the trailing `: No such file or directory` reason.

use std::path::PathBuf;
use std::process::Command;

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
