//! rubash#4660: combined output redirections (`> word 2>&1`, `>> word 2>&1`,
//! `&> word`, `&>> word`) must expand `word` exactly once, matching GNU bash
//! (where `2>&1` duplicates fd 1 without re-expanding any filename and `&>` /
//! `&>>` expand their single target once). Separate user redirections
//! (`> word 2> word`) must continue to expand independently.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn combined_output_redirections_expand_target_once() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4660-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let dir_shell = dir.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
cd "{dir_shell}" || exit 99

k=0
for i in 1 2 3; do
    echo "line-$i" > "loop.$((++k))" 2>&1
done
echo "loop_k=$k"

k=0; echo out > "simple.$((++k))" 2>&1; echo "simple=$k"
k=0; echo out >> "append.$((++k))" 2>&1; echo "append=$k"
k=0; echo out &> "comb.$((++k))"; echo "comb=$k"
k=0; echo out &>> "combapp.$((++k))"; echo "combapp=$k"
k=0; true > "true.$((++k))" 2>&1; echo "true=$k"
k=0; [[ 1 == 1 ]] > "dblbrk.$((++k))" 2>&1; echo "dblbrk=$k"
k=0; > "bare.$((++k))" 2>&1; echo "bare=$k"
k=0; {{ echo o; echo e >&2; }} > "group.$((++k))" 2>&1; echo "group=$k"
k=0; ( echo o; echo e >&2 ) > "subshell.$((++k))" 2>&1
k=0; for x in 1; do echo o; done > "for.$((++k))" 2>&1; echo "for=$k"
k=0; if true; then echo o; fi > "if.$((++k))" 2>&1; echo "if=$k"
k=0; case x in x) echo o;; esac > "case.$((++k))" 2>&1; echo "case=$k"
f() {{ echo o; echo e >&2; }}; k=0; f > "func.$((++k))" 2>&1; echo "func=$k"
k=0; echo o | cat > "pipe.$((++k))" 2>&1
k=0; (exec > "exec.$((++k))" 2>&1; echo o; echo e >&2; echo "exec=$k" >&3) 3>&1

# Separate user-written redirects with identical text must still expand twice.
k=0; echo o > "sep.$((++k))" 2> "sep.$((++k))"; echo "sep=$k"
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

    let stdout = String::from_utf8_lossy(&out.stdout);
    let expected_lines = [
        "loop_k=3",
        "simple=1",
        "append=1",
        "comb=1",
        "combapp=1",
        "true=1",
        "dblbrk=1",
        "bare=1",
        "group=1",
        "for=1",
        "if=1",
        "case=1",
        "func=1",
        "exec=1",
        "sep=2",
    ];
    for expected in expected_lines {
        assert!(
            stdout.lines().any(|l| l == expected),
            "missing {expected:?} in stdout:\n{stdout}"
        );
    }

    // Verify exact file set: no spurious .2 files for any single-expand case,
    // and both sep.1 and sep.2 exist for the separate-redirect case.
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("read temp dir")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let expected_files = vec![
        "append.1",
        "bare.1",
        "case.1",
        "comb.1",
        "combapp.1",
        "dblbrk.1",
        "exec.1",
        "for.1",
        "func.1",
        "group.1",
        "if.1",
        "loop.1",
        "loop.2",
        "loop.3",
        "pipe.1",
        "sep.1",
        "sep.2",
        "simple.1",
        "subshell.1",
        "true.1",
    ];
    assert_eq!(names, expected_files);

    // Verify both stdout and stderr landed in the single combined file.
    for combined in ["group.1", "subshell.1", "func.1", "exec.1"] {
        let content = std::fs::read_to_string(dir.join(combined)).expect("read combined file");
        assert!(
            content.contains("o\n") && content.contains("e\n"),
            "expected both stdout and stderr in {combined}, got {content:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
