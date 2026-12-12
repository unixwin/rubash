//! rubash#4569 — embedded interactive sessions must not synthesize a spurious
//! `main` frame in `FUNCNAME` when `SessionBuilder::argv0` sets `$0`.

use std::path::PathBuf;
use std::process::Command;

use rubash::api::{RunOptions, Session};

struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_dir(tag: &str) -> ScratchDir {
    let dir = std::env::temp_dir().join(format!(
        "rubash-4569-{tag}-{}-{}",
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
fn embedded_interactive_prompt_command_with_argv0_has_no_main_frame() {
    let mut session = Session::builder()
        .argv0("niu")
        .interactive(true)
        .build()
        .expect("session builds");
    let opts = RunOptions {
        interactive: true,
        ..RunOptions::new()
    };

    let setup = concat!(
        r#"probe_pc() { CAPTURED="FUNCNAME=(${FUNCNAME[*]})|N=${#FUNCNAME[@]}|A0=$0"; }; "#,
        "PROMPT_COMMAND=probe_pc",
    );
    session.run(setup, &opts).expect("define prompt hook");

    assert_eq!(session.run_prompt_command(), Some(0));
    assert_eq!(
        session.variables().resolved_value("CAPTURED").as_deref(),
        Some("FUNCNAME=(probe_pc)|N=1|A0=niu")
    );
}

#[test]
fn embedded_interactive_argv0_survives_sourcing_a_file() {
    let dir = scratch_dir("source");
    let rc_path = dir.0.join("rc.sh");
    std::fs::write(
        &rc_path,
        "from_rc() { RC_SEEN=\"FUNCNAME=(${FUNCNAME[*]})|N=${#FUNCNAME[@]}\"; }\n",
    )
    .expect("write rc file");

    let mut session = Session::builder()
        .argv0("niu")
        .interactive(true)
        .build()
        .expect("session builds");
    let opts = RunOptions {
        interactive: true,
        ..RunOptions::new()
    };

    let rc_text = rc_path.to_string_lossy().replace('\\', "/");
    session
        .run(&format!("source \"{rc_text}\"; from_rc"), &opts)
        .expect("source and call");
    assert_eq!(
        session.variables().resolved_value("RC_SEEN").as_deref(),
        Some("FUNCNAME=(from_rc)|N=1")
    );
}

#[test]
fn script_file_mode_still_contributes_main_frame() {
    // 1. Host rebinding __RUBASH_SCRIPT_NAME for an actual script file
    //    (e.g. `niu demo.sh`) restores the script-file `main` frame.
    let mut session = Session::builder()
        .argv0("niu")
        .build()
        .expect("session builds");
    session.variables().set("__RUBASH_SCRIPT_NAME", "demo.sh");
    session
        .run(
            r#"f() { SEEN="FUNCNAME=(${FUNCNAME[*]})|N=${#FUNCNAME[@]}"; }; f"#,
            &RunOptions::new(),
        )
        .expect("run script");
    assert_eq!(
        session.variables().resolved_value("SEEN").as_deref(),
        Some("FUNCNAME=(f main)|N=2")
    );

    // 2. Standalone script-file execution still pushes `main` and BASH_LINENO `0`.
    let dir = scratch_dir("script");
    let script_path = dir.0.join("probe.sh");
    let script = concat!(
        r#"f() { printf 'FUNCNAME=(%s)|LINENO=(%s)\n' "${FUNCNAME[*]}" "${BASH_LINENO[*]}"; }"#,
        "\nf\n",
    );
    std::fs::write(&script_path, script).expect("write script");

    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&script_path)
        .output()
        .expect("run rubash script");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim(), "FUNCNAME=(f main)|LINENO=(2 0)");
}
