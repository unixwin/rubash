//! rubash#4446 — a child shell spawned inside a `( )` subshell reported
//! $PPID equal to a direct child's $PPID, so modernish's NONFORKSUBSH
//! cap probe (compare $PPID of a direct spawn vs a spawn inside
//! `( ...;: )`; equal means the subshell did not fork) falsely detected
//! a non-forking subshell.
//!
//! rubash's subshell layers are in-process: BASHPID is fabricated per
//! layer, but a spawned grandchild's real getppid() always names the
//! single hosting process, so every spawn shape used to collapse to the
//! outer pid. The fix transports the emulated parent pid to a spawned
//! shell child (__RUBASH_SPAWN_PPID, adopted only when the child's real
//! parent is the process that stamped it):
//!
//! - an ordinary spawn is a child of the CURRENT layer: its $PPID is
//!   the layer's BASHPID;
//! - a fork-suppressed spawn takes the slot of the nearest real
//!   (actually forked) ancestor frame: its $PPID is that frame's
//!   parent. GNU marks a body's sole command (simple or subshell —
//!   the mark recurses through `( ( cmd ) )`) and a connection's tail
//!   command (should_suppress_fork / optimize_subshell_command /
//!   optimize_connection_fork, evalstring.c + execute_cmd.c), all
//!   expectations below verified against the GNU bash 5.3.20 oracle.

use std::process::Command;

fn run(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("RUBASH_UNDER_TEST", env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    assert!(
        output.status.success(),
        "script failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn field(stdout: &str, name: &str) -> i64 {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("missing {name} in {stdout:?}"))
        .parse()
        .unwrap_or_else(|_| panic!("unparsable {name} in {stdout:?}"))
}

/// The modernish cap-probe differential, plus the parentage of every
/// spawn shape around it. `$$` of the outer shell is the fabrication
/// base: layer N's BASHPID is outer+N.
#[test]
fn subshell_spawn_ppid_names_the_subshell_layer() {
    let stdout = run(r#"
R=$RUBASH_UNDER_TEST
echo "outer=$$"
"$R" -c 'echo "direct=$PPID"'
( echo "subpid=$BASHPID"; "$R" -c 'echo "subchild=$PPID"'; : )
( "$R" -c 'echo "single=$PPID"' )
( echo x; "$R" -c 'echo "tail=$PPID"' )
( ( "$R" -c 'echo "nest_a=$PPID"' ) )
( ( "$R" -c 'echo "nest_b=$PPID"'; echo x ) )
echo "comsub=$( "$R" -c 'echo $PPID' )"
echo "comsub2=$( echo x >/dev/null; "$R" -c 'echo $PPID' )"
( x=$( "$R" -c 'echo $PPID' ); echo "comsub_in_sub=$x" )
"$R" -c 'echo "pipe=$PPID"' | cat
( "$R" -c 'echo "pipe_stage=$PPID"' ) | cat
( "$R" -c 'echo "pipe_sub=$PPID"'; : ) | cat
"#);
    let outer = field(&stdout, "outer");
    let direct = field(&stdout, "direct");
    let subpid = field(&stdout, "subpid");
    let subchild = field(&stdout, "subchild");
    let single = field(&stdout, "single");
    let tail = field(&stdout, "tail");
    let nest_a = field(&stdout, "nest_a");
    let nest_b = field(&stdout, "nest_b");
    let comsub = field(&stdout, "comsub");
    let comsub2 = field(&stdout, "comsub2");
    let comsub_in_sub = field(&stdout, "comsub_in_sub");
    let pipe = field(&stdout, "pipe");
    let pipe_stage = field(&stdout, "pipe_stage");
    let pipe_sub = field(&stdout, "pipe_sub");

    // A direct spawn's parent is the outer shell itself.
    assert_eq!(direct, outer, "{stdout}");
    // The subshell layer has its own fabricated pid, one above outer.
    assert_eq!(subpid, outer + 1, "{stdout}");
    // The cap differential: a non-tail spawn inside ( ) names the
    // subshell layer as its parent — NOT the outer pid a direct spawn
    // reports, so NONFORKSUBSH is not detected.
    assert_eq!(subchild, subpid, "{stdout}");
    assert_ne!(subchild, direct, "{stdout}");
    // A subshell whose body is a single command never forks: the
    // command takes the frame's slot, so its parent is the outer
    // shell…
    assert_eq!(single, outer, "{stdout}");
    // …as does the tail command of a multi-command body.
    assert_eq!(tail, outer, "{stdout}");
    // The whole-body mark recurses through nested parens.
    assert_eq!(nest_a, outer, "{stdout}");
    // But when the inner body is not a single command, the inner
    // subshell is a real layer and the spawn names it.
    assert_eq!(nest_b, outer + 2, "{stdout}");
    // A command substitution's child is likewise fork-suppressed:
    // single-command and connection-tail forms both name the
    // launching layer's parent…
    assert_eq!(comsub, outer, "{stdout}");
    assert_eq!(comsub2, outer, "{stdout}");
    // …which, inside a subshell, is the subshell layer.
    assert_eq!(comsub_in_sub, subpid, "{stdout}");
    // Pipeline stages are children of the launching layer.
    assert_eq!(pipe, outer, "{stdout}");
    // A pipeline stage whose command is a single-command subshell
    // suppresses the same way (the command takes the stage's slot)…
    assert_eq!(pipe_stage, outer, "{stdout}");
    // …while a non-tail spawn inside a subshell stage names the
    // subshell layer.
    assert_eq!(pipe_sub, subpid, "{stdout}");
}
