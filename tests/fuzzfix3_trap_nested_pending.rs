//! trap.c run_pending_traps: traps nest, and each pending signal runs once in number order.
//! Expected output is GNU bash 5.3.20's.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "script: {script}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_signal_raised_in_a_handler_runs_nested() {
    check(
        r#"trap 'echo a; kill -USR2 $$; echo b' USR1; trap 'echo c' USR2; kill -USR1 $$; echo d"#,
        "a\nc\nb\nd\n",
    );
    check(
        r#"n=0; trap 'echo in $((++n)); ((n<3)) && kill -USR1 $$; echo out $n' USR1; kill -USR1 $$; echo end"#,
        "in 1\nin 2\nin 3\nout 3\nout 3\nout 3\nend\n",
    );
    check(
        r#"trap 'echo c=$BASH_TRAPSIG' USR2; trap 'echo a=$BASH_TRAPSIG; kill -USR2 $$; echo b=$BASH_TRAPSIG' USR1; kill -USR1 $$; echo d=${BASH_TRAPSIG-unset}"#,
        "a=10\nc=12\nb=10\nd=unset\n",
    );
    check(
        r#"trap 'echo u; kill -USR2 $$' USR1; trap 'echo v; return 4' USR2; h(){ kill -USR1 $$; echo no; }; h; echo h=$?"#,
        "u\nv\nh=4\n",
    );
}

#[test]
fn a_signal_delivered_twice_before_the_handler_runs_once() {
    check(
        r#"trap 'echo u' USR1; kill -USR1 $$ $$; echo end"#,
        "u\nend\n",
    );
    check(
        r#"trap 'echo 2' USR2; kill -USR2 $$ $$ $$; echo end"#,
        "2\nend\n",
    );
}

#[test]
fn the_chld_trap_is_not_re_entered() {
    check(
        r#"n=0; trap 'echo chld; /bin/true; echo c2; ((n++>3)) && exit 9' CHLD; /bin/true; echo end"#,
        "chld\nc2\nend\n",
    );
}

#[test]
fn children_reaped_inside_the_chld_trap_run_after_the_next_child() {
    check(
        r#"trap 'echo chld; /bin/true; echo after' CHLD; /bin/true; echo one; /bin/true; echo two"#,
        "chld\nafter\none\nchld\nafter\nchld\nafter\ntwo\n",
    );
    check(
        r#"n=0; trap 'n=$((n+1)); if [ $n = 1 ]; then /bin/true & wait $!; fi' CHLD; /bin/true; :; :; echo n=$n; /bin/true; :; echo n=$n"#,
        "n=1\nn=3\n",
    );
}

#[test]
fn the_chld_trap_runs_inside_other_signal_traps() {
    check(
        r#"trap 'echo c' CHLD; trap '/bin/true; echo u' USR1; kill -USR1 $$; echo done"#,
        "c\nu\ndone\n",
    );
}
