//! rubash#4661: `sleep 0 > f` must create `f`, and `sleep 0 > no/f` must
//! report the open failure and exit 1 even when `sleep` takes the in-process
//! fast path (Windows, or any host where `sleep` does not stand down).

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn sleep_zero_creates_redirect_targets_and_reports_open_errors() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4661-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::write(dir.join("existing"), "old content\n").expect("seed existing");

    let dir_shell = dir.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
cd "{dir_shell}" || exit 99
sleep 0 > out_new
rc_out=$?
sleep 0 2> err_new
rc_err=$?
sleep 0 >> app_new
rc_app=$?
sleep 0 &> both_new
rc_both=$?
sleep 0 3> fd3_new
rc_fd3=$?
sleep 0 > existing
rc_trunc=$?
sleep 0 > no/such_file
rc_fail=$?
printf 'rcs:%s,%s,%s,%s,%s,%s,%s\n' "$rc_out" "$rc_err" "$rc_app" "$rc_both" "$rc_fd3" "$rc_trunc" "$rc_fail"
"#
    );
    let out = run_script(&script);
    assert!(
        out.status.success(),
        "script failed: status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rcs:0,0,0,0,0,0,1\n");

    for name in ["out_new", "err_new", "app_new", "both_new", "fd3_new"] {
        assert!(
            dir.join(name).exists(),
            "expected sleep redirection to create {name}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("existing")).expect("read existing"),
        "",
        "expected existing file to be truncated"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("no/such_file"),
        "expected missing-dir diagnostic on stderr, got {stderr:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
