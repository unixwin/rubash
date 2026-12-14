//! Issue rubash#4446 regression (modernish NONFORKSUBSH capability probe,
//! @sanitychecks.t 003 "NONFORKSUBSH on non-ksh93", split from rubash#2902
//! row L7): a spawned shell child's `$PPID` must name the enclosing
//! subshell layer — what GNU's fork tree makes getpid(2) answer inside the
//! layer — not the single hosting process.
//!
//! The probe (lib/modernish/cap/NONFORKSUBSH.t) spawns
//! `$MSH_SHELL -u -c 'echo $PPID'` directly and again from inside
//! `( ...;:)` and declares the NONFORKSUBSH capability when the two pids
//! are equal. Rubash runs subshell layers in-process, so both spawns used
//! to share the hosting process as their real parent, the pids matched,
//! and modernish treated the engine as a non-ksh93 shell with virtual
//! subshells — a fatal combination for the suite.
//!
//! GNU oracle (bash 5.3.20, msys fork-visible spawn path, 2026-12-14):
//! a child spawned from a fork-keeping subshell layer (`( ...;:)`,
//! non-tail) reports the layer's own fork pid — the same value the layer's
//! `$BASHPID` carries — while the exec-collapsed shapes (`( cmd )`,
//! `( ( cmd ) )`: GNU execs the body's single/whole command inside the
//! subshell fork itself) keep reporting the shell pid. Pins below hold
//! both halves of that parity, plus the transport's hygiene rules.

use std::process::{Command, Stdio};

fn rubash_stdout(script: &str) -> String {
    let shell = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(shell)
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("MSH_SHELL", shell)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("spawn rubash");
    assert!(
        output.status.success(),
        "probe script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn labeled_field(output: &str, label: &str) -> String {
    let line = output
        .lines()
        .find(|line| line.starts_with(label))
        .unwrap_or_else(|| panic!("missing {label} line in output: {output}"));
    line[label.len()..].to_string()
}

/// The probe matrix in one `-c` run:
/// - `A=` the direct spawned child's `$PPID` (the hosting process's pid);
/// - `LB=`/`LC=` a fork-keeping layer's own `$BASHPID` and the `$PPID` a
///   shell child spawned from that layer (non-tail) reports;
/// - `S=`/`N=` the exec-collapsed shapes — single-command subshell and
///   nested whole-body `( ( cmd ) )` — report;
/// - `F=` what a planted (forged) `__RUBASH_SPAWN_PPID` stamp yields;
/// - `K=`/`KP=` the transport key's variable-table visibility inside the
///   stamped child and inside a parent-side layer.
const PROBE_SCRIPT: &str = r#"
a=$("$MSH_SHELL" -u -c 'echo $PPID')
echo "A=$a"
( echo "LB=$BASHPID"; "$MSH_SHELL" -u -c 'echo "LC=$PPID"'; : )
( "$MSH_SHELL" -u -c 'echo "S=$PPID"' )
( ( "$MSH_SHELL" -u -c 'echo "N=$PPID"' ) )
__RUBASH_SPAWN_PPID="1:1" "$MSH_SHELL" -u -c 'echo "F=$PPID"'
( "$MSH_SHELL" -u -c 'echo "K=${__RUBASH_SPAWN_PPID-ABSENT}"'; : )
( echo "KP=${__RUBASH_SPAWN_PPID-ABSENT}"; : )
"#;

#[test]
fn subshell_spawned_child_ppid_names_the_layer_not_the_host() {
    let output = rubash_stdout(PROBE_SCRIPT);

    let direct = labeled_field(&output, "A=");
    let layer_bashpid = labeled_field(&output, "LB=");
    let spawned_child_ppid = labeled_field(&output, "LC=");
    let single = labeled_field(&output, "S=");
    let nested = labeled_field(&output, "N=");
    let forged = labeled_field(&output, "F=");
    let key_in_child = labeled_field(&output, "K=");
    let key_in_layer = labeled_field(&output, "KP=");

    // The NONFORKSUBSH verdict: the subshell-spawned child's pid must
    // differ from the direct child's (equal pids are the cap detection).
    assert_ne!(
        spawned_child_ppid, direct,
        "subshell spawn shares the direct child's $PPID — NONFORKSUBSH \
         detected on non-ksh93"
    );
    // GNU parity: the fork-keeping layer's spawned child names the layer's
    // own process identity — its $BASHPID (the value GNU's fork would
    // answer for getpid inside the layer).
    assert_eq!(
        spawned_child_ppid, layer_bashpid,
        "spawned child's $PPID must equal the enclosing layer's $BASHPID"
    );
    // The exec-collapsed shapes keep the host observable: GNU execs the
    // single/whole command in the subshell fork itself, so its child still
    // reports the shell pid.
    assert_eq!(
        single, direct,
        "single-command subshell must keep the host $PPID (GNU exec collapse)"
    );
    assert_eq!(
        nested, direct,
        "nested whole-body subshell must keep the host $PPID (GNU exec collapse)"
    );
    // A planted transport stamp with a wrong spawner field is residue: the
    // child's real getppid does not testify for it, so $PPID stays real.
    assert_eq!(
        forged, direct,
        "forged __RUBASH_SPAWN_PPID must not move $PPID"
    );
    // The transport key is consumed at entry: it never surfaces as a shell
    // variable inside the stamped child nor inside a parent-side layer.
    assert_eq!(key_in_child, "ABSENT", "stamp leaked into the child table");
    assert_eq!(key_in_layer, "ABSENT", "stamp leaked into the layer table");
}
