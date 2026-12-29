//! rubash#4635: `cd -P` must collapse 3+ leading slashes (`/////dev` -> `/dev`)
//! matching GNU/MSYS bash (modernish `BUG_CDPCANON` capability probe), while
//! preserving Windows UNC double-slash prefixes (`//server/share`, `\\...`).

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn cd_physical_collapses_multiple_leading_slashes_on_dev_and_tmp() {
    let script = r#"
cd -P /////dev || exit 11
printf 'dev:%s|%s\n' "$PWD" "$(pwd -P)"
cd -P ///dev/ || exit 12
printf 'dev_trail:%s|%s\n' "$PWD" "$(pwd -P)"
cd -P /////tmp || exit 13
printf 'tmp:%s\n' "$PWD"
cd -P /// || exit 14
printf 'root:%s\n' "$PWD"
"#;
    let out = run_script(script);
    assert!(
        out.status.success(),
        "cd -P multi-slash failed: status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "dev:/dev|/dev");
    assert_eq!(lines[1], "dev_trail:/dev|/dev");
    assert!(
        !lines[2].starts_with("tmp://"),
        "expected /tmp without multiple leading slashes, got {:?}",
        lines[2]
    );
    assert_eq!(lines[3], "root:/");
}

#[test]
fn cd_physical_multi_slash_modernish_bug_cdpcanon_probe() {
    // Exact shape of modernish BUG_CDPCANON: `cd -P /////dev` must succeed and
    // leave `$PWD` collapsed to `/dev`.
    let out = run_script(r#"cd -P /////dev && test "$PWD" = "/dev" && printf 'PASS\n'"#);
    assert!(
        out.status.success(),
        "modernish BUG_CDPCANON probe failed: stderr={:?}",
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "PASS\n");
}
