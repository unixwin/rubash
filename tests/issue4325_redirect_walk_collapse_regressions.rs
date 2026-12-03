//! Issue unixwin/rubash#4325: redirect setup charged ~24 µs and ~17
//! syscalls per redirected command because the same redirect entry
//! was processed by three successive walks (pregate validation, the
//! builtin apply walk, the mirror applier), each re-running the full
//! battery — an uncached getrlimit per gate consultation, a FIFO
//! probe stat per walk, and a create-open per walk whose File was
//! discarded in the first two rounds.
//!
//! The fix shares one per-command snapshot of the raw RLIMIT_NOFILE
//! value across every consultation of a command dispatch, records
//! each entry's probe verdict so later walks of the same command
//! skip the probe battery, and memoizes the cwd-anchor identity
//! verdict per command. These pins guard the load-bearing faces the
//! collapse must not move: the limit gate reads the CURRENT
//! command's limit (a snapshot that leaked across commands would
//! fail the first pin), the pregate's creation/undo interplay for
//! state-mutating builtins, the probe's truncation side effect, the
//! FIFO rendezvous (the mirror still performs the one real open),
//! dup endpoint sharing, and the {var} allocator's below-limit
//! invariant.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4325-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    dir
}

fn run_script_file(dir: &Path, name: &str, body: &str) -> (String, String, Option<i32>) {
    let script = dir.join(name);
    std::fs::write(&script, body).expect("write script");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&script)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    // Watchdog: a broken FIFO rendezvous (a probe consuming the
    // pairing the bind open needs) hangs the script forever; fail
    // the pin instead of the whole suite.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let status = loop {
        match child.try_wait().expect("poll rubash") {
            Some(status) => break status,
            None => {
                if std::time::Instant::now() > deadline {
                    let _ = child.kill();
                    panic!("rubash script {name} exceeded 30s (rendezvous deadlock?)");
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    };
    let out = child.stdout.take().expect("stdout pipe");
    let err = child.stderr.take().expect("stderr pipe");
    let read = |mut pipe: std::process::ChildStdout| -> String {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    };
    let read_err = |mut pipe: std::process::ChildStderr| -> String {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    };
    (read(out), read_err(err), status.code())
}

/// The per-command limit snapshot must be re-read for the NEXT
/// command: lowering the limit with `ulimit` makes the following
/// command's over-limit redirector fail EBADF at its list position
/// (rubash#2635), and restoring the limit restores service. A
/// snapshot cached beyond the command would keep serving the old
/// value in one of the two directions.
#[test]
fn issue4325_limit_snapshot_is_per_command() {
    let dir = test_dir("limit-freshness");
    let (stdout, stderr, code) = run_script_file(
        &dir,
        "probe.sh",
        "old=$(ulimit -Sn)\n\
         : 10>/dev/null; echo before=$?\n\
         ulimit -Sn 10\n\
         : 10>/dev/null; echo after=$?\n\
         ulimit -Sn $old\n\
         : 10>/dev/null; echo restored=$?\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "before=0\nafter=1\nrestored=0\n");
    assert_eq!(stderr.matches("10: Bad file descriptor").count(), 1);
}

/// The pregate walk's probe of a state-mutating builtin's redirect
/// must not eat the creation the command exists to perform
/// (rubash#2692): the file is created, the builtin's effect stands,
/// and arming noclobber with the redirect itself does not refuse
/// the file the probe just made.
#[test]
fn issue4325_pregate_creation_survives() {
    let dir = test_dir("pregate-creation");
    let (stdout, _, code) = run_script_file(
        &dir,
        "probe.sh",
        "export MARK4325=on > made.txt\n\
         echo mark=$MARK4325\n\
         test -f made.txt && echo exists\n\
         set -C > armed.txt\n\
         echo set_rc=$?\n\
         test -f armed.txt && echo armed_exists\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "mark=on\nexists\nset_rc=0\narmed_exists\n");
}

/// The one probe open that stands for a plain file is the entry's
/// open: its truncation side effect must survive the walk collapse
/// (the mirror skipping its re-open must not resurrect content).
#[test]
fn issue4325_probe_truncation_stands() {
    let dir = test_dir("truncate");
    let (stdout, _, code) = run_script_file(
        &dir,
        "probe.sh",
        "echo content > t.txt\n: >t.txt\nwc -c < t.txt\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "0");
}

/// The FIFO carve-out (rubash#1820) survives the collapse: probes
/// validate by access only, and the mirror's one real open still
/// rendezvouses with the reader — for a null builtin's open and for
/// a writer's payload alike.
#[test]
fn issue4325_fifo_rendezvous_survives() {
    let dir = test_dir("fifo");
    let (stdout, _, code) = run_script_file(
        &dir,
        "probe.sh",
        "mkfifo p\n\
         ( cat p > got1.txt ) &\n\
         : >p\n\
         echo colon_rc=$?\n\
         ( cat p > got2.txt ) &\n\
         echo hello >p\n\
         wait\n\
         echo got2=$(cat got2.txt)\n",
    );
    assert_eq!(code, Some(0));
    assert!(stdout.contains("colon_rc=0"), "stdout: {stdout}");
    assert!(stdout.contains("got2=hello"), "stdout: {stdout}");
}

/// `>file 2>&1` keeps sharing ONE open file description in the
/// virtual fd table: the two streams' writes land in order, neither
/// overwriting the other (the dup entry's verdict must never turn
/// the mirror's materialization into a second open).
#[test]
fn issue4325_dup_endpoints_still_share() {
    let dir = test_dir("dup-share");
    let (stdout, _, code) = run_script_file(
        &dir,
        "probe.sh",
        "f() { echo out; echo err >&2; }\n\
         f >g.txt 2>&1\n\
         cat g.txt\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "out\nerr\n");
}

/// The {var} allocator still stays below the soft limit and the
/// allocated fd carries real writes (the allocator consults the
/// same per-command snapshot as the gates).
#[test]
fn issue4325_var_allocator_below_limit() {
    let dir = test_dir("var-alloc");
    let (stdout, _, code) = run_script_file(
        &dir,
        "probe.sh",
        "ulimit -Sn 12\n\
         exec {fd}>vf.txt\n\
         echo fd=$fd\n\
         echo hello >&$fd\n\
         exec {fd}>&-\n\
         cat vf.txt\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "fd=10\nhello\n");
}

/// The cwd-anchor identity verdict is memoized per command, never
/// beyond it: from a deleted cwd the relative redirect keeps the
/// verdict GNU's joined-path open gives (the anchor does not apply
/// to this shape on either shell — both report ENOENT), and the
/// memo must not turn it into a success or a different error.
#[test]
fn issue4325_dead_cwd_verdict_unchanged() {
    let dir = test_dir("dead-cwd");
    let (stdout, stderr, code) = run_script_file(
        &dir,
        "probe.sh",
        "mkdir dd\ncd dd\nrmdir ../dd\n: >relfile; echo rc=$?\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=1\n");
    assert!(
        stderr.contains("relfile: No such file or directory"),
        "stderr: {stderr}"
    );
}

/// Round 2: a redirect list with no `{var}` entry no longer runs the
/// `{var}` applier's per-entry probe walk (it bound nothing, and its
/// creations were undone again). The plain entries' open side effects
/// must still land exactly where GNU's single do_redirections walk
/// lands them — truncation and creation for every command class, on
/// success and when a LATER entry fails, and for the fork-first
/// classes (command not found, pipeline element). Expectations are
/// GNU bash 5.3.20 output for the same script.
#[test]
fn issue4325_plain_list_side_effects_without_var_walk() {
    let dir = test_dir("plain-side-effects");
    let (stdout, _, code) = run_script_file(
        &dir,
        "probe.sh",
        "sz() { if test -s \"$1\"; then echo full; else echo empty; fi; }\n\
         echo data > ex1; : >ex1 <missing; echo \"colon-existing $(sz ex1)\"\n\
         echo data > ex2; cat >ex2 <missing; echo \"cat-existing $(sz ex2)\"\n\
         : >new1 <missing; test -e new1 && echo colon-new-created\n\
         f() { :; }; echo data > ex3; f >ex3 <missing; echo \"func-existing $(sz ex3)\"\n\
         echo data > ex4; nonexist_cmd_4325 >ex4 2>/dev/null; echo \"notfound rc=$? $(sz ex4)\"\n\
         nonexist_cmd_4325 >new4 2>/dev/null; test -e new4 && echo notfound-new-created\n\
         echo data > ex5; >ex5; echo \"null $(sz ex5)\"\n\
         echo data > ex6; : >ex6 | cat; echo \"pipe $(sz ex6)\"\n\
         echo data > ex7; : >ex7 2>&9; echo \"dupfail-existing $(sz ex7)\"\n\
         echo data > ex8; set -C; : >ex8; echo \"noclobber rc=$? $(sz ex8)\"; set +C\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        "colon-existing empty\n\
         cat-existing empty\n\
         colon-new-created\n\
         func-existing empty\n\
         notfound rc=127 empty\n\
         notfound-new-created\n\
         null empty\n\
         pipe empty\n\
         dupfail-existing empty\n\
         noclobber rc=1 full\n"
    );
}

/// Round 2: with the `{var}` applier no longer pre-expanding a plain
/// list, a redirect word first expands in the reject gate — after the
/// command's xtrace line, which is GNU's order (execute_cmd.c:4649
/// xtrace_print_word_list runs before execute_builtin_or_function's
/// do_redirections, execute_cmd.c:5606). Baseline rubash printed the
/// substitution's trace and output BEFORE `+ :`. GNU bash 5.3.20
/// stderr for this script, byte for byte.
#[test]
fn issue4325_redirect_word_expands_after_xtrace() {
    let dir = test_dir("xtrace-order");
    let (_, stderr, code) = run_script_file(
        &dir,
        "probe.sh",
        "f() { :; }\n\
         set -x\n\
         : > $(echo hi >&2; echo /dev/null)\n\
         f > $(echo fn >&2; echo /dev/null)\n\
         set +x\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stderr,
        "+ :\n\
         ++ echo hi\n\
         hi\n\
         ++ echo /dev/null\n\
         + f\n\
         ++ echo fn\n\
         fn\n\
         ++ echo /dev/null\n\
         + :\n\
         + set +x\n"
    );
}

/// Round 2: the null device is opened once per entry (the setup
/// walk's probe); the routing walk of an output builtin reuses that
/// probe verdict instead of re-opening it, and the literal-target and
/// render fast paths must not change what the redirects do — output
/// discarded, status 0, a dup chained after the sink still reaching
/// it, and an unredirected command in between still printing.
#[test]
fn issue4325_null_device_sink_shapes_unchanged() {
    let dir = test_dir("null-sink");
    let (stdout, stderr, code) = run_script_file(
        &dir,
        "probe.sh",
        "for i in 1 2 3; do\n\
           echo x >/dev/null; echo y >/dev/null 2>&1; echo z 2>/dev/null >&2\n\
           : >/dev/null; printf q >>/dev/null; echo w 3>/dev/null >&3\n\
         done\n\
         echo loop=$?\n\
         f() { echo fn >/dev/null; echo kept; }; f >/dev/null; f\n\
         trap 'echo \"cmd=$BASH_COMMAND\"' DEBUG; echo t 2>/dev/null >/dev/null; trap - DEBUG\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        "loop=0\nkept\ncmd=echo t 2> /dev/null > /dev/null\ncmd=trap - DEBUG\n"
    );
    assert_eq!(stderr, "");
}

#[cfg(feature = "alloc-counter")]
mod alloc_counter_enabled {
    use std::process::Command;

    fn alloc_count_for(script: &str) -> u64 {
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .env("RUBASH_ALLOC_STATS", "1")
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert!(output.status.success(), "rubash failed: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        stderr
            .split_whitespace()
            .find_map(|token| token.strip_prefix("alloc_count="))
            .and_then(|count| count.parse().ok())
            .unwrap_or_else(|| panic!("no alloc_count in stats output: {stderr}"))
    }

    /// The allocation premium of a `>/dev/null` redirect over the same
    /// command without it. Round 1 left ~166 allocations per redirected
    /// command (the duplicated walks' key formatting, candidate sets,
    /// the procsub clone, the `{var}` probe walk); round 2 removes those
    /// shapes, so a premium beyond 100 per command means one came back.
    #[test]
    fn issue4325_devnull_redirect_allocation_premium() {
        let plain = alloc_count_for("for ((i=0;i<2000;i++)); do :; done");
        let redirected = alloc_count_for("for ((i=0;i<2000;i++)); do : >/dev/null; done");
        let premium = redirected.saturating_sub(plain) / 2000;
        assert!(
            premium <= 100,
            "`: >/dev/null` costs {premium} allocations per command over `:` \
             (plain={plain} redirected={redirected})"
        );
    }
}

/// A ReadWrite (`<>`) entry is never verdict-recorded: its probe
/// carries the parked-handle bookkeeping the bind relies on (the
/// probe records the position in the mirror walk's
/// opened_positions, rubash#3828). Round 1 of this fix recorded it
/// anyway, and `umask 777; : <>f` then failed EACCES — the mirror
/// walk skipped the probe, no handle was parked, and the bind's
/// fresh pair-open met the mode-000 file the first open created.
/// The create must succeed, land mode 0, and stay silent.
#[test]
fn issue4325_readwrite_create_under_umask_777() {
    use std::os::unix::fs::PermissionsExt;
    let dir = test_dir("readwrite-umask777");
    let (stdout, stderr, code) =
        run_script_file(&dir, "probe.sh", "umask 777\n: <> rw.txt; echo rc=$?\n");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\n");
    assert_eq!(stderr, "");
    let mode = std::fs::metadata(dir.join("rw.txt"))
        .expect("rw.txt created")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0);
}
