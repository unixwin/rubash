use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, path::Path};

use regex::Regex;

#[path = "cli_tests/bashdb_compat.rs"]
mod bashdb_compat;
#[path = "cli_tests/compat_issue198_194_compound_param_elements.rs"]
mod compat_issue198_194_compound_param_elements;
#[path = "cli_tests/compat_issue78_multiline_arrays.rs"]
mod compat_issue78_multiline_arrays;
#[path = "cli_tests/compat_issue_regressions.rs"]
mod compat_issue_regressions;
#[path = "cli_tests/declare_output.rs"]
mod declare_output;
#[path = "cli_tests/dev_fd_operands.rs"]
mod dev_fd_operands;
#[path = "cli_tests/examples.rs"]
mod examples;
#[path = "cli_tests/fd_redirects.rs"]
mod fd_redirects;
#[path = "cli_tests/process_substitution.rs"]
mod process_substitution;
#[path = "cli_tests/scripts.rs"]
mod scripts;

fn shell_test_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Spawn the engine under test with the host Winuxsh/niubash install-root
/// variables stripped. A developer session often exports WINUXSH_ROOT /
/// __RUBASH_SHELL_ROOT pointing at the installed product; inheriting it
/// makes resolution tests exercise the installed tree instead of this
/// checkout. Each spawn must strip them (repo convention: per-Command
/// `env_remove`), so route every spawn through this helper.
fn rubash_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .env_remove("WINUXSH_ROOT")
        .env_remove("__RUBASH_SHELL_ROOT");
    command
}

/// rubash#2714 (decision D1): the diagnostic prolog follows
/// argv[0], so a `-c` run spawned through rubash_command()
/// reports under the harness's own exe path. This suite's
/// expectations were measured against GNU invoked as `bash`;
/// this helper normalizes the invocation-name token (the
/// harness's own exe path, in each spelling the engine can
/// produce: verbatim, slash-flipped, POSIX-drive) to `bash` in
/// captured output — the same normalization the GNU suites
/// apply to the baseline's path. Apply it only where the
/// expectation carries the prolog name; output that pins
/// $0-as-invoked-path (e.g. scripts.rs stdin tests) must NOT
/// pass through here.
fn cli_normalized_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let exe = env!("CARGO_BIN_EXE_rubash");
    let slashed = exe.replace('\\', "/");
    let mut normalized = text.replace(exe, "bash").replace(&slashed, "bash");
    if let Some(drive) = slashed.chars().next().filter(|c| c.is_ascii_alphabetic()) {
        if slashed.as_bytes().get(1) == Some(&b':') {
            let posix = format!("/{}/{}", drive.to_ascii_lowercase(), &slashed[3..]);
            normalized = normalized.replace(&posix, "bash");
        }
    }
    normalized
}

fn assert_stderr_matches(stderr: &str, pattern: &str) {
    let regex = Regex::new(pattern).expect("valid regex");
    assert!(
        regex.is_match(stderr),
        "stderr {stderr:?} did not match {pattern:?}"
    );
}

#[test]
fn c_command_reads_named_coproc_stdout_through_array_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg("coproc MY { printf 'coproc-ok\\n'; }; read -r out <&\"${MY[0]}\"; echo \"$out\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "coproc-ok\n");
}

#[test]
fn c_command_reads_coproc_raw_bytes_without_utf8_loss() {
    let output = rubash_command()
        .arg("-c")
        .arg("coproc C { printf '\\377\n'; }; read -r value <&${C[0]}; printf '%s' \"$value\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(output.stdout, [0xff]);
    assert_eq!(output.stderr, b"");
}

#[test]
fn scalar_command_substitution_assignment_preserves_c0_and_raw_bytes() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"x=$(printf '\377'); y=$(printf '\035'); printf '%s%s' "$x" "$y""#)
        .output()
        .expect("run scalar assignment raw-byte probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, [0xff, 0x1d]);
    assert_eq!(output.stderr, b"");
}

#[test]
fn backtick_assignment_preserves_c0_bytes() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"value=`printf '\035'`; printf '%s' "$value""#)
        .output()
        .expect("run backtick assignment raw-byte probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, [0x1d]);
    assert_eq!(output.stderr, b"");
}

#[test]
fn scalar_assignment_preserves_bytes_across_local_subshell_and_export() {
    // rubash#3951: `env` is no longer a builtin, so in a pipeline the
    // name resolves to the external program, whose output re-encodes
    // the raw byte (0xff came back as 0xc3 0xbf) — the old
    // `env | grep '^x='` channel can no longer witness the export.
    // The in-process simple-command face still prints the composed
    // environment with raw bytes intact, so observe through it:
    // redirect its print to a file and filter with builtins
    // (read/case/printf carry raw bytes through the marker layer).
    // The byte assertion below is unchanged.
    let dump = std::env::temp_dir().join(format!(
        "rubash-cli-scalar-export-{}.txt",
        std::process::id()
    ));
    let dump = shell_test_path(&dump);
    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            r#"x=$(printf '\377'); y=$(printf '\035'); foo() {{ local x=$(printf '\377'); printf '%s' "$x"; }}; foo; (x=$(printf '\377'); printf '%s' "$x"); x=$(printf '\377'); export x; env > {dump}; while IFS= read -r l; do case $l in x=*) printf '%s\n' "$l";; esac; done < {dump}"#
        ))
        .output()
        .expect("run scalar assignment scope probe");
    let _ = fs::remove_file(&dump);

    assert!(output.status.success());
    assert_eq!(output.stdout, [0xff, 0xff, b'x', b'=', 0xff, b'\n']);
    assert_eq!(output.stderr, b"");
}

#[test]
fn c_command_keeps_unread_coproc_records_for_later_reads() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { printf 'one\\ntwo\\n'; }; \
             read -r first <&${C[0]}; read -r second <&${C[0]}; \
             printf '%s:%s\\n' \"$first\" \"$second\"",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "one:two\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_keeps_named_coproc_output_fds_distinct() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc FIRST { printf 'first\\n'; }; coproc SECOND { printf 'second\\n'; }; \
             read -r first <&\"${FIRST[0]}\"; read -r second <&\"${SECOND[0]}\"; \
             printf '%s:%s\\n' \"$first\" \"$second\"",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "first:second\n");
}

#[test]
fn c_command_exposes_distinct_virtual_fds_for_named_coproc() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { sleep 1; }; printf '%s %s\\n' \"${C[0]}\" \"${C[1]}\"; \
             wait \"$C_PID\"",
        )
        .output()
        .expect("run coproc virtual fd probe");

    assert!(output.status.success());
    let values = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(|value| value.parse::<u32>().expect("coproc fd is numeric"))
        .collect::<Vec<_>>();
    assert_eq!(values.len(), 2);
    assert_ne!(values[0], values[1]);
    assert!(values.iter().all(|value| *value < 1024));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_reuses_closed_dynamic_fds_and_resolves_nameref_targets() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "exec {first}<&0; exec {second}>&1; printf 'first:%s %s\\n' \"$first\" \"$second\"; \
             exec {first}<&-; exec {second}>&-; \
             declare -n input_fd=input; declare -n output_fd=output; \
             exec {input_fd}<&0; exec {output_fd}>&1; \
             printf 'second:%s %s %s %s\\n' \"$input\" \"$output\" \"$input_fd\" \"$output_fd\"",
        )
        .output()
        .expect("run dynamic fd reuse and nameref probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "first:10 11\nsecond:10 11 10 11\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_dynamic_varredir_covers_read_write_dup_and_auto_close() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            ": {fd}<>/dev/null; printf 'rw=%s fd=%s\\n' \"$?\" \"$fd\"; \
             : {dup}>&1; printf 'dup=%s fd=%s\\n' \"$?\" \"$dup\"; \
             shopt -s varredir_close; : {auto}>&1; \
             printf 'auto=%s fd=%s\\n' \"$?\" \"$auto\"; \
             printf 'after-auto=%s\\n' \"$?\"",
        )
        .output()
        .expect("run dynamic varredir probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "rw=0 fd=10\ndup=0 fd=11\nauto=0 fd=12\nafter-auto=0\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_rejects_unbalanced_arithmetic_command_as_parse_error() {
    // GNU bash 5.3.0 (WSL probe, 2026-10-02): `bash -c '((X=([))]'' re-parses
    // the (( span as a nested subshell when the next char after `))' is not
    // `)' (parse.y:4938-4948), leaving `name=(' open at clean EOF — it
    // reports "unexpected EOF while looking for matching `)'" at the
    // compound's line with rc 1 (parse.y:7140-7174), not the rc 2 syntax
    // error this test used to pin. 815802eb aligned rubash byte-for-byte;
    // probe pair: target/issue-suites/results/wt42-verify/arith-*.
    let output = rubash_command()
        .arg("-c")
        .arg("((X=([))]")
        .output()
        .expect("run malformed arithmetic command");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unexpected EOF while looking for matching `)'"),
        "stderr: {stderr}"
    );
}

#[test]
fn c_command_err_trap_preserves_failed_bash_command() {
    let output = rubash_command()
        .arg("-c")
        .arg("trap 'echo err:$BASH_COMMAND' ERR; false; echo after")
        .output()
        .expect("run ERR trap command probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "err:false\nafter\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_failed_dynamic_varredir_continues_and_does_not_set_variable() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "unset fd; : {fd}<>target/rubash-varredir-missing-parent/file; \
             open_status=$?; printf 'open=%s fd=%s\\n' \"$open_status\" \"${fd-unset}\"; \
             printf 'continued\\n'",
        )
        .output()
        .expect("run failed dynamic varredir probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "open=1 fd=unset\ncontinued\n"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn c_command_closes_read_write_dynamic_fd_before_reusing_slot_after_failure() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            ": {fd}<>/dev/null; exec {fd}>&-; \
             : {fd}<>target/rubash-varredir-missing-parent/file; \
             failed=$?; : {next}>&1; \
             printf 'failed=%s fd=%s next=%s\\n' \"$failed\" \"$fd\" \"$next\"",
        )
        .output()
        .expect("run dynamic read-write fd close/reuse probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "failed=1 fd=10 next=10\n"
    );
}

#[test]
fn c_command_writes_to_named_coproc_stdin_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc WORKER { read -r value; printf 'got:%s\\n' \"$value\"; }; \
             printf 'hello\\n' >&\"${WORKER[1]}\"; \
             read -r result <&\"${WORKER[0]}\"; echo \"$result\"",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "got:hello\n");
}

#[test]
fn c_command_closing_named_coproc_stdin_fd_produces_eof() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { while read -r value; do printf 'got:%s\\n' \"$value\"; done; }; \
             printf 'hello\\n' >&\"${C[1]}\"; read -r value <&\"${C[0]}\"; \
             exec {C[1]}>&-; wait \"$C_PID\"; printf 'read:%s\\n' \"$value\"",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash coproc close probe");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if child
            .try_wait()
            .expect("poll rubash coproc close probe")
            .is_some()
        {
            let output = child
                .wait_with_output()
                .expect("collect rubash coproc close probe");
            assert!(
                output.status.success(),
                "stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout), "read:got:hello\n");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let _ = child.kill();
    let output = child.wait_with_output().expect("collect timed out probe");
    panic!(
        "rubash coproc stdin close did not produce EOF within 5 seconds; stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn typed_cell_stays_consistent_across_builtin_writes() {
    // Typed-cell reads must agree with the mirror after every kind of
    // write: plain/compound/append element writes, declare/typeset/local,
    // export/readonly, unset (whole + element), read, mapfile, coproc,
    // tempassign, arithmetic, printf -v. Expected outputs verified
    // against GNU bash 5.3.
    let cases = [
        // plain executor writes (hot loop shape)
        ("a=(1 2 3); echo \"${a[1]}:${#a[@]}\"", "2:3\n"),
        (
            "a=(); a[5]=x; a[2]=y; echo \"${a[5]}:${a[2]}:${#a[@]}\"",
            "x:y:2\n",
        ),
        // declare / typeset / local forms
        ("declare -a d=(p q); echo \"${d[1]}:${#d[@]}\"", "q:2\n"),
        ("declare -a e; e[0]=z; echo \"${e[0]}:${#e[@]}\"", "z:1\n"),
        (
            "f() { local g=(m n); echo \"${g[0]}:${#g[@]}\"; }; f",
            "m:2\n",
        ),
        // export / readonly / unset
        ("export h=(u v); echo \"${h[1]}\"", "v\n"),
        ("declare -r k=(w); echo \"${k[0]}\"", "w\n"),
        (
            "u=(1 2 3); unset 'u[1]'; echo \"${u[0]}:${u[2]}:${#u[@]}\"",
            "1:3:2\n",
        ),
        ("v=(1 2); unset v; echo \"${v[0]-gone}\"", "gone\n"),
        // compound append
        ("w=(a); w+=(b c); echo \"${w[2]}:${#w[@]}\"", "c:3\n"),
        // arithmetic element write
        (
            "declare -ai n; n[0]=4; (( n[0] += 2 )); echo \"${n[0]}\"",
            "6\n",
        ),
        // tempassign does not leak into the cell
        ("t=orig; T=$t command true; echo \"$t\"", "orig\n"),
        // interleaved: establish cell via executor write, then builtin
        // write, then read — catches stale typed cells.
        (
            "a=(1 2 3); x=${a[0]}; declare -a a=(9 8); echo \"${a[0]}:${a[1]}\"",
            "9:8\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; export a=(7 8); echo \"${a[0]}:${#a[@]}\"",
            "7:2\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; readonly r=(q); echo \"${r[0]}:${a[0]}\"",
            "q:1\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; unset 'a[1]'; echo \"${a[0]}:${a[2]-gone}:${#a[@]}\"",
            "1:3:2\n",
        ),
        (
            "a=(1 2); x=${a[0]}; read -a a <<< \"m n\"; echo \"${a[0]}:${a[1]}\"",
            "m:n\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; printf -v \"a[1]\" \"%s\" \"ZZ\"; echo \"${a[0]}:${a[1]}\"",
            "1:ZZ\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; a+=(4 5); echo \"${a[3]}:${#a[@]}\"",
            "4:5\n",
        ),
    ];
    for (script, expected) in cases {
        let output = rubash_command()
            .arg("-c")
            .arg(script)
            .output()
            .expect("run typed-cell probe");
        assert!(
            output.status.success(),
            "failed: {script:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            *expected,
            "wrong output for {script:?}"
        );
    }
}

#[test]
fn typed_cell_interleaved_matrix() {
    // Interleaved typed-cell matrix: establish the cell with an executor
    // write + a read (`x=${a[0]}`), then overwrite through each builtin
    // write path, then read back. Catches stale typed cells.
    // Expected outputs verified against GNU bash 5.3.
    // R8 uses `<<<` (no pipelines: a pipe would run mapfile/read in a
    // subshell). R9 coproc is covered separately (fd numbers vary).
    let cases = [
        // R1: plain executor writes interleaved with reads
        (
            "a=(1 2 3); x=${a[0]}; a[1]=X; echo \"${a[0]}:${a[1]}:${a[2]}:${#a[@]}\"",
            "1:X:3:3\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; a+=(4 5); echo \"${a[3]}:${a[4]}:${#a[@]}\"",
            "4:5:5\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; a=(9 8 7); echo \"${a[0]}:${a[1]}:${a[2]}:${#a[@]}\"",
            "9:8:7:3\n",
        ),
        (
            "a=(); a[5]=x; x=${a[5]}; a[2]=y; echo \"${a[5]}:${a[2]}:${#a[@]}\"",
            "x:y:2\n",
        ),
        // R2: declare -a compound re-establish
        (
            "a=(1 2 3); x=${a[0]}; declare -a a=(9 8); echo \"${a[0]}:${a[1]}:${#a[@]}\"",
            "9:8:2\n",
        ),
        // R3: local / typeset shadowing must not corrupt the outer cell
        (
            "a=(1 2 3); x=${a[0]}; f() { local a=(9 8); echo \"${a[0]}:${a[1]}\"; }; f; echo \"${a[0]}:${#a[@]}\"",
            "9:8\n1:3\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; f() { typeset -a a=(7 6 5); echo \"${a[0]}:${#a[@]}\"; }; f; echo \"${a[0]}\"",
            "7:3\n1\n",
        ),
        (
            "f() { local g=(m n); y=${g[0]}; g[1]=Z; echo \"${g[0]}:${g[1]}:${#g[@]}\"; }; f",
            "m:Z:2\n",
        ),
        // R4a: integer array overall (R4b illegal subscript is separate)
        (
            "declare -ai n=(1 2 3); x=${n[0]}; n[1]=10; (( n[0] += 5 )); echo \"${n[0]}:${n[1]}:${n[2]}\"",
            "6:10:3\n",
        ),
        // R5: subshell wrapper isolates the inner write
        (
            "a=(1 2 3); x=${a[0]}; ( a=(9 8); echo \"${a[0]}:${a[1]}:${#a[@]}\" ); echo \"${a[0]}:${#a[@]}\"",
            "9:8:2\n1:3\n",
        ),
        (
            "a=(1 2); x=${a[0]}; ( read -a a <<< \"m n\"; echo \"${a[0]}:${a[1]}\" ); echo \"${a[0]}:${#a[@]}\"",
            "m:n\n1:2\n",
        ),
        // R6: export forms
        (
            "a=(1 2 3); x=${a[0]}; export a=(7 8); echo \"${a[0]}:${#a[@]}\"",
            "7:2\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; export -a a; a[0]=Z; echo \"${a[0]}:${a[1]}\"",
            "Z:2\n",
        ),
        (
            "export h=(u v); y=${h[0]}; h[0]=U; echo \"${h[0]}:${h[1]}\"",
            "U:v\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; declare -x a=(5 6 7); echo \"${a[0]}:${#a[@]}\"",
            "5:3\n",
        ),
        // R7: readonly cells stay readable after establishment
        (
            "declare -r k=(w v); x=${k[0]}; echo \"${k[0]}:${k[1]}:${#k[@]}\"",
            "w:v:2\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; readonly r=(q w); echo \"${r[0]}:${r[1]}:${a[0]}\"",
            "q:w:1\n",
        ),
        (
            "declare -r k=(w); x=${k[0]}; k2=${k[0]}; echo \"${k[0]}:$k2\"",
            "w:w\n",
        ),
        // R8: read builtin via herestring (no pipes)
        (
            "a=(1 2); x=${a[0]}; read -a a <<< \"m n\"; echo \"${a[0]}:${a[1]}:${#a[@]}\"",
            "m:n:2\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; IFS=\":\" read -a a <<< \"p:q:r\"; echo \"${a[0]}:${a[1]}:${a[2]}\"",
            "p:q:r\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; read -r 'a[0]' <<< \"hello\"; echo \"${a[0]}:${a[1]}\"",
            "hello:2\n",
        ),
        (
            "a=(1 2); x=${a[0]}; read -a a <<< \"\"; echo \"${#a[@]}:${a[0]-empty}\"",
            "0:empty\n",
        ),
        // R10: mapfile via herestring / command substitution
        (
            "a=(1 2); x=${a[0]}; mapfile -t a <<< \"$(printf 'm\\nn')\"; echo \"${a[0]}:${a[1]}:${#a[@]}\"",
            "m:n:2\n",
        ),
        (
            "a=(9 9 9); x=${a[0]}; mapfile -t -n 1 a <<< \"$(printf 'm\\nn')\"; echo \"${a[0]}:${#a[@]}\"",
            "m:1\n",
        ),
        // R11: unset element / whole / re-establish
        (
            "a=(1 2 3); x=${a[0]}; unset 'a[1]'; echo \"${a[0]}:${a[2]-gone}:${#a[@]}\"",
            "1:3:2\n",
        ),
        (
            "a=(1 2); x=${a[0]}; unset a; echo \"${a[0]-gone}:${#a[@]}\"",
            "gone:0\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; unset 'a[0]'; a[0]=Z; echo \"${a[0]}:${a[1]}:${#a[@]}\"",
            "Z:2:3\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; unset a; a=(7 8); echo \"${a[0]}:${a[1]}:${#a[@]}\"",
            "7:8:2\n",
        ),
        // R12: arithmetic element writes
        (
            "declare -ai n; n[0]=4; y=${n[0]}; (( n[0] += 2 )); echo \"${n[0]}\"",
            "6\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; (( a[1] += 10 )); echo \"${a[0]}:${a[1]}\"",
            "1:12\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; i=2; (( a[i] *= 4 )); echo \"${a[2]}\"",
            "12\n",
        ),
        // R13: printf -v element writes
        (
            "a=(1 2 3); x=${a[0]}; printf -v \"a[1]\" \"%s\" \"ZZ\"; echo \"${a[0]}:${a[1]}:${a[2]}\"",
            "1:ZZ:3\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; printf -v 'a[0]' \"%d\" 42; echo \"${a[0]}\"",
            "42\n",
        ),
        (
            "a=(1 2); x=${a[0]}; printf -v a \"%s\" \"whole\"; echo \"$a:${a[0]}\"",
            "whole:whole\n",
        ),
        (
            "a=(1 2 3); x=${a[0]}; printf -v \"a[2]\" \"%s-%s\" foo bar; echo \"${a[2]}\"",
            "foo-bar\n",
        ),
        (
            "a=(x); y=${a[0]}; printf -v \"a[5]\" \"%s\" \"far\"; echo \"${a[0]}:${a[5]}:${#a[@]}\"",
            "x:far:2\n",
        ),
        // R14: tempassign must not leak into the cell
        (
            "a=(1 2 3); x=${a[0]}; a=tmp command true; echo \"${a[0]}:${#a[@]}\"",
            "1:3\n",
        ),
    ];
    for (script, expected) in cases {
        let output = rubash_command()
            .arg("-c")
            .arg(script)
            .output()
            .expect("run typed-cell matrix probe");
        assert!(
            output.status.success(),
            "failed: {script:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            *expected,
            "wrong output for {script:?}"
        );
    }
}

#[test]
fn typed_cell_interleaved_matrix_illegal_and_coproc() {
    // R4b: illegal subscript diagnostics (regex avoids the shell-name prefix).
    let output = rubash_command()
        .arg("-c")
        .arg("declare -ai n=(1 2); x=${n[0]}; n[]=X")
        .output()
        .expect("run typed-cell illegal-subscript probe");
    assert!(!output.status.success());
    assert_stderr_matches(
        &String::from_utf8_lossy(&output.stderr),
        r"bad array subscript",
    );

    // R9a: coproc after an established cell; fd numbers vary so match
    // them with a regex instead of asserting specific digits.
    let output = rubash_command()
        .arg("-c")
        .arg("a=(1 2 3); x=${a[0]}; coproc C { printf 'coproc-ok\\n'; }; read -r out <&\"${C[0]}\"; echo \"$out\"; wait \"$C_PID\"")
        .output()
        .expect("run typed-cell coproc probe");
    assert!(
        output.status.success(),
        "coproc probe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "coproc-ok\n");
    let output = rubash_command()
        .arg("-c")
        .arg("a=(1 2 3); x=${a[0]}; coproc C { sleep 1; }; printf '%s %s\\n' \"${C[0]}\" \"${C[1]}\"; wait \"$C_PID\"")
        .output()
        .expect("run typed-cell coproc fd probe");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let fd = Regex::new(r"^\d+ \d+\n$").expect("valid regex");
    assert!(
        fd.is_match(&stdout),
        "coproc fds should be two integers, got {stdout:?}"
    );
}

#[test]
fn c_command_retires_finished_coproc_endpoints_before_later_redirects() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { :; }; sleep 1; \
             printf 'c0=<%s> pid=<%s>\\n' \"${C[0]-unset}\" \"${C_PID-unset}\"; \
             exec 4<&${C[0]}-; read value <&4; \
             printf 'status=%s value=<%s>\\n' \"$?\" \"$value\"",
        )
        .output()
        .expect("run finished coproc endpoint probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "c0=<unset> pid=<unset>\nstatus=1 value=<>\n"
    );
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: 4: Bad file descriptor\n"
    );
}

#[test]
fn unset_scalar_base_index_zero_is_unset_for_operators() {
    // An unset variable has no element 0: `-`/`=`/`+` must see an unset
    // parameter (like any other missing element), while a set-but-empty
    // scalar keeps its empty element 0. A dynamic scalar (RANDOM) reads
    // live through element 0. Probed against GNU bash 5.3.
    let output = rubash_command()
        .arg("-c")
        .arg(
            "unset Z; printf 'minus0=[%s] minus5=[%s] plus=[%s] colonminus=[%s] plain=[%s]\\n' \
             \"${Z[0]-d}\" \"${Z[5]-d}\" \"${Z[0]+a}\" \"${Z[0]:-d}\" \"${Z[0]}\"; \
             Z=''; printf 'empty-minus=[%s] empty-plus=[%s] empty-colonminus=[%s]\\n' \
             \"${Z[0]-d}\" \"${Z[0]+a}\" \"${Z[0]:-d}\"; \
             unset Q; : \"${Q[0]=dd}\"; printf 'assigned=[%s:%s]\\n' \"$Q\" \"${Q[0]}\"; \
             printf 'random=[%s]\\n' \"${RANDOM[0]-d}\"",
        )
        .output()
        .expect("run unset scalar index-zero probe");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    assert_eq!(
        lines.next().unwrap_or_default(),
        "minus0=[d] minus5=[d] plus=[] colonminus=[d] plain=[]"
    );
    assert_eq!(
        lines.next().unwrap_or_default(),
        "empty-minus=[] empty-plus=[a] empty-colonminus=[d]"
    );
    assert_eq!(lines.next().unwrap_or_default(), "assigned=[dd:dd]");
    let random = lines.next().unwrap_or_default();
    let value = random
        .strip_prefix("random=[")
        .and_then(|s| s.strip_suffix(']'));
    assert!(
        value.is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())),
        "RANDOM[0] must read the live dynamic value, got {random:?}"
    );
}

#[test]
fn c_command_materializes_persistent_stderr_to_stdout_for_external_children() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "exec 2>&1; /usr/bin/cat /definitely-missing-rubash-fd2-path; \
             printf 'status=%s\\n' \"$?\"",
        )
        .output()
        .expect("run persistent fd2 external child probe");

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("/definitely-missing-rubash-fd2-path"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("status=1"));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_pipeline_stages_inherit_persistent_stderr_to_stdout() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "exec 2>&1; cat /definitely-missing-rubash-pipeline-fd2-path | cat; \
             printf 'status=%s\\n' \"$?\"",
        )
        .output()
        .expect("run persistent fd2 pipeline probe");

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout)
        .contains("/definitely-missing-rubash-pipeline-fd2-path"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("status=0"));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_coproc_child_inherits_persistent_stderr_to_stdout() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "exec 2>&1; coproc xcase -n -u; wait \"$COPROC_PID\"; \
             printf 'done=%s\\n' \"$?\"",
        )
        .output()
        .expect("run persistent fd2 coproc child probe");

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("xcase: command not found"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("done=127"));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_echo_reports_persistent_closed_stdout() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { :; }; sleep 1; exec 2>&1; exec >&${C[1]}-; \
             echo ${C[@]}",
        )
        .output()
        .expect("run persistent closed stdout probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        cli_normalized_text(&output.stdout),
        "bash: line 1: echo: write error: Bad file descriptor\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_external_cat_receives_coproc_data_before_writer_close() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { cat; }; printf 'hello\\n' >&\"${C[1]}\"; \
             read -r value <&\"${C[0]}\"; exec {C[1]}>&-; \
             wait \"$C_PID\"; printf 'read:%s\\n' \"$value\"",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn external coproc cat probe");

    if !wait_for_child_exit(&mut child, Duration::from_secs(5)) {
        let output = child
            .wait_with_output()
            .expect("collect timed-out external coproc cat probe");
        panic!(
            "external coproc cat did not finish; stdout={:?} stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = child
        .wait_with_output()
        .expect("collect external coproc cat probe");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "read:hello\n");
}

#[test]
fn c_command_external_cat_dash_receives_coproc_data_before_writer_close() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { cat -; }; printf 'hello\\n' >&\"${C[1]}\"; \
             read -r value <&\"${C[0]}\"; exec {C[1]}>&-; \
             wait \"$C_PID\"; printf 'read:%s\\n' \"$value\"",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn external cat dash coproc probe");

    if !wait_for_child_exit(&mut child, Duration::from_secs(5)) {
        let output = child
            .wait_with_output()
            .expect("collect timed-out external cat dash coproc probe");
        panic!(
            "external cat dash coproc did not finish; stdout={:?} stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = child
        .wait_with_output()
        .expect("collect external cat dash coproc probe");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "read:hello\n");
}

#[test]
fn c_command_starts_cat_dash_coproc_after_waiting_for_previous_coproc() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "coproc FIRST { echo a b c; sleep 2; }; read line <&${FIRST[0]}; \
             wait $FIRST_PID; coproc REFLECT { cat -; }; \
             echo flop >&${REFLECT[1]}; read line <&${REFLECT[0]}; \
             { sleep 1; kill $REFLECT_PID; } & wait $REFLECT_PID >/dev/null 2>&1; \
             printf '%s\\n' \"$line\"",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sequential coproc probe");

    if !wait_for_child_exit(&mut child, Duration::from_secs(8)) {
        let output = child
            .wait_with_output()
            .expect("collect timed-out sequential coproc probe");
        panic!(
            "sequential coproc probe did not finish; stdout={:?} stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = child
        .wait_with_output()
        .expect("collect sequential coproc probe");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "flop\n");
}

#[test]
fn c_command_moves_coproc_reader_to_numbered_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { printf 'moved\\n'; }; exec 4<&\"${C[0]}\"-; \
             read -r value <&4; printf 'read:%s\\n' \"$value\"",
        )
        .output()
        .expect("run coproc reader move probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "read:moved\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_moves_coproc_writer_to_numbered_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { read -r value; printf 'got:%s\\n' \"$value\"; }; \
             exec 4>&\"${C[1]}\"-; printf 'payload\\n' >&4; exec 4>&-; \
             read -r value <&\"${C[0]}\"; printf '%s\\n' \"$value\"",
        )
        .output()
        .expect("run coproc writer move probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "got:payload\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_external_reads_named_coproc_stdout_through_array_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc PRODUCER { printf 'external-read\\n'; }; \
             cat <&\"${PRODUCER[0]}\"",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "external-read\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_external_writes_named_coproc_stdin_through_array_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "coproc CONSUMER { read -r value; printf 'external-write:%s\\n' \"$value\"; }; \
             printf 'payload\\n' >&\"${CONSUMER[1]}\"; \
             read -r result <&\"${CONSUMER[0]}\"; printf '%s\\n' \"$result\"",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "external-write:payload\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_closing_coproc_stdin_fd_unblocks_reader() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { cat; }; fd=${C[1]}; printf 'hi\\n' >&$fd; \
             eval \"exec ${fd}>&-\"; read -r x <&${C[0]}; \
             printf 'x=%s status=%s\\n' \"$x\" \"$?\"",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");

    assert!(wait_for_child_exit(&mut child, Duration::from_secs(3)));
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "x=hi status=0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_duplicates_coproc_stdin_fd_for_writes() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "coproc C { cat; }; exec 7>&${C[1]}; printf 'hi\\n' >&7; \
             eval \"exec ${C[1]}>&-\"; exec 7>&-; read -r x <&${C[0]}; \
             printf 'x=%s status=%s\\n' \"$x\" \"$?\"",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");

    assert!(wait_for_child_exit(&mut child, Duration::from_secs(3)));
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "x=hi status=0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn shopt_print_pipeline_is_captured_before_external_stage() {
    let output = rubash_command()
        .arg("-c")
        .arg("shopt -p -o | head -n 3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 3);
}

#[test]
fn option_and_stack_builtin_pipelines_are_captured() {
    let output = rubash_command()
        .arg("-c")
        .arg("umask -S | head -n 1; kill -l | head -n 1; dirs -p | head -n 1")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 3);
}

#[test]
fn times_limits_and_enable_pipeline_output_is_captured() {
    let output = rubash_command()
        .arg("-c")
        .arg("times | head -n 1; ulimit -a | head -n 1; enable -a | head -n 1")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 3);
}

#[test]
fn declare_pipeline_output_is_captured() {
    let output = rubash_command()
        .arg("-c")
        .arg("declare -p | head -n 1")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 1);
}

#[test]
fn prefix_assignments_reach_env_builtin_pipeline() {
    let output = rubash_command()
        .arg("-c")
        .arg("x=1 y=2 env | grep '^x='; x=1 y=2 env | grep '^y='")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("x=1"));
    assert!(stdout.contains("y=2"));
}

#[test]
fn pipeline_pipefail_triggers_errexit_on_failure() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -e -o pipefail; false | true; echo after")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn nonfinal_brace_pipeline_stage_keeps_errexit_inside_group() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -e; { false; echo group; } | cat; echo end")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "end\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn nonfinal_function_pipeline_stage_keeps_errexit_inside_body() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -e; f() { false; echo function; }; f | cat; echo end")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "end\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn final_brace_pipeline_stage_triggers_errexit() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -e; true | { false; echo group; }; echo end")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn pipeline_statuses_match_bash_for_pipefail() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -o pipefail; false | true; printf 'rc=%s ps=%s len=%s\\n' \"$?\" \"${PIPESTATUS[*]}\" \"${#PIPESTATUS[@]}\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "rc=1 ps=1 0 len=2\n"
    );
}

#[test]
fn stderr_pipeline_preserves_output_and_statuses() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf 'pipe-stderr\\n' |& cat; printf 'ps=%s len=%s\\n' \"${PIPESTATUS[*]}\" \"${#PIPESTATUS[@]}\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "pipe-stderr\nps=0 0 len=2\n"
    );
}

#[test]
fn heredoc_removes_unquoted_backslash_newline_like_bash() {
    let output = rubash_command()
        .arg("-c")
        .arg("cat <<EOF\none\\\ntwo\nEOF")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "onetwo\n");
}

#[test]
fn unquoted_at_preserves_empty_positional_fields() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=,:; set -- a \"\" b; printf '<%s>\\n' $@")
        .output()
        .expect("run empty positional field probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a>\n<>\n<b>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn unquoted_at_preserves_ifs_boundary_fields() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=,:; set -- :a: \"\" b; printf '<%s>\\n' $@")
        .output()
        .expect("run positional IFS boundary probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<>\n<a>\n<>\n<>\n<b>\n",
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn parameter_replacement_matches_escaped_slash_pattern() {
    let output = rubash_command()
        .arg("-c")
        .arg("x=a/b/c; printf '<%s>\\n' \"${x//\\//-}\"")
        .output()
        .expect("run escaped slash replacement probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a-b-c>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn large_heredoc_preserves_all_lines() {
    let body = "payload\n".repeat(20_000);
    let script = format!("mapfile -t lines <<'EOF'\n{body}EOF\nprintf '%s\n' \"${{#lines[@]}}\"");
    let script_path = "target/rubash-large-heredoc-script.sh";
    fs::write(script_path, script).expect("write large heredoc probe");
    let output = rubash_command()
        .arg(script_path)
        .output()
        .expect("run large heredoc probe");
    let _ = fs::remove_file(script_path);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "20000\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn large_pipeline_heredoc_does_not_block_before_downstream_spawn() {
    let body = "pipeline-payload\n".repeat(100_000);
    let script = format!("cat <<EOF | wc -l\n{body}EOF\n");
    let mut child = rubash_command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run large heredoc pipeline probe");
    child
        .stdin
        .as_mut()
        .expect("rubash stdin")
        .write_all(script.as_bytes())
        .expect("write large heredoc pipeline");
    drop(child.stdin.take());
    let output = child
        .wait_with_output()
        .expect("wait for large heredoc pipeline");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "100000");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn quoted_heredoc_preserves_backslash_newline() {
    let output = rubash_command()
        .arg("-c")
        .arg("cat <<'EOF'\none\\\ntwo\nEOF")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "one\\\ntwo\n");
}

#[cfg(windows)]
#[test]
fn quoted_environment_paths_keep_native_windows_form() {
    let expected = std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA is set");
    let output = rubash_command()
        .arg("-c")
        .arg("printf '%s\\n' \"${LOCALAPPDATA}\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{expected}\n")
    );
}

#[test]
fn nested_parameter_expansion_can_supply_pattern_removal() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "v=a\n echo \"hash=${v#?}\"\n echo \"pct=${v%\"${v#?}\"}\"\n \
             v=ab\n echo \"hash2=${v#?}\"\n echo \"pct2=${v%\"${v#?}\"}\"",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "hash=\npct=a\nhash2=b\npct2=a\n"
    );
}

#[test]
fn arithmetic_errors_in_assignment_abort_the_script() {
    for (prefix, assignment) in [
        ("", "x=$((1.5))"),
        ("", "x=$(( '1' ))"),
        ("set -u;", "x=$((missing))"),
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(format!("{prefix}{assignment}; echo should-not-run"))
            .output()
            .expect("run rubash");

        let expected_status = if prefix == "set -u;" { 127 } else { 1 };
        assert_eq!(
            output.status.code(),
            Some(expected_status),
            "assignment: {prefix}{assignment}"
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
    }
}

#[test]
fn quoted_ps0_assignment_preserves_prompt_arithmetic_literal() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            r#"starship_preexec_ps0() { echo 123; }
PS0='${STARSHIP_START_TIME:$((STARSHIP_START_TIME="$(starship_preexec_ps0)",STARSHIP_PREEXEC_READY=0,0)):0}'"${PS0-}"
printf '<%s>\n' "$PS0""#,
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<${STARSHIP_START_TIME:$((STARSHIP_START_TIME=\"$(starship_preexec_ps0)\",STARSHIP_PREEXEC_READY=0,0)):0}>\n"
    );
}

#[test]
fn command_substitution_preserves_quoted_array_arguments() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"args=(a b c); out=$(printf '<%s>' "${args[@]}"); echo "$out""#)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a><b><c>\n");
}

#[cfg(windows)]
#[test]
fn env_assignment_runs_command_in_materialized_environment() {
    let output = rubash_command()
        .arg("-c")
        .arg("env FOO=bar cmd.exe /c set FOO")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "FOO=bar\r\n");
}

#[cfg(windows)]
#[test]
fn env_short_option_cluster_runs_command() {
    let output = rubash_command()
        .arg("-c")
        .arg("env -vuFOO FOO=bar cmd.exe /c set FOO")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "FOO=bar\r\n");
}

#[test]
fn env_null_prints_materialized_environment_without_newlines() {
    let output = rubash_command()
        .arg("-c")
        .arg("env -i0 A=1 B=two")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"A=1\0B=two\0");
}

#[cfg(windows)]
#[test]
fn env_command_supplies_windows_profile_vars_from_home() {
    let output = rubash_command()
        .env_remove("USERPROFILE")
        .env_remove("HOMEDRIVE")
        .env_remove("HOMEPATH")
        .env_remove("APPDATA")
        .env_remove("LOCALAPPDATA")
        .env("HOME", "C:/rubash-home-test")
        .arg("-c")
        .arg("env cmd.exe /c set USERPROFILE")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "USERPROFILE=C:\\rubash-home-test\r\n"
    );
}

#[test]
fn env_file_assignments_are_printed_when_no_command_is_given() {
    let env_file = std::env::temp_dir().join(format!("rubash-env-file-{}.env", std::process::id()));
    fs::write(&env_file, "A=1\n# ignored\nB=two\n").expect("write env file");
    let script = format!("env -f {}", shell_test_path(&env_file));

    let output = rubash_command()
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("A=1\n"), "{stdout}");
    assert!(stdout.contains("B=two\n"), "{stdout}");
    let _ = fs::remove_file(env_file);
}

// GNU Bash 5.2.37 (2026-08-24): $((1/0)) as a command word ends the
// noninteractive run with status 1 before any later command.
#[test]
fn arithmetic_word_division_error_exits_noninteractive_shell() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo $((1/0)); echo after")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("division by 0"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn arithmetic_commands_reject_single_quoted_operands() {
    let output = rubash_command()
        .arg("-c")
        .arg("(( '1' )); echo after")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "after\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("operand expected"));
}

#[test]
fn escaped_quote_array_subscript_is_a_syntax_error() {
    let output = rubash_command()
        .arg("-c")
        .arg("a[\\\" \\\"]=15; echo after")
        .output()
        .expect("run escaped array-subscript probe");

    // GNU: `" ": arithmetic syntax error: operand expected` is a runtime
    // subscript evaluation error, exit 1 (probe 2026-09-27).
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("operand expected"));
}

#[test]
fn function_call_stack_reports_multiline_source_and_line() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "t2() { printf '%s|%s|%s\\n' \"${FUNCNAME[*]}\" \"${BASH_SOURCE[*]}\" \"${BASH_LINENO[*]}\"; }\nt2\n",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    // GNU shell.c:1647 pushes the "main" bottom frame only in
    // shell_execscript (script FILE); `bash -c` has real function frames
    // only: FUNCNAME=(t2), BASH_SOURCE=(bash), BASH_LINENO=(2).
    assert_eq!(cli_normalized_text(&output.stdout), "t2|bash|2\n");
}

#[test]
fn function_call_stack_omits_internal_main_frame() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "outer(){ inner; }; inner(){ printf '%s|%s|%s\\n' \"${FUNCNAME[*]}\" \"${BASH_SOURCE[*]}\" \"${BASH_LINENO[*]}\"; }; outer",
        )
        .output()
        .expect("run nested function stack probe");

    assert!(output.status.success());
    assert_eq!(
        cli_normalized_text(&output.stdout),
        "inner outer|bash bash|1 1\n"
    );
}

#[test]
fn function_call_stack_includes_main_for_script_files() {
    let script_path = Path::new("target/rubash-funcname-main-script.sh");
    fs::write(
        script_path,
        "show() { printf '%s\\n' \"${FUNCNAME[*]}\"; }; show\n",
    )
    .expect("write function stack script");
    let output = rubash_command()
        .arg(script_path)
        .output()
        .expect("run function stack script");
    let _ = fs::remove_file(script_path);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "show main\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn umask_symbolic_mode_prints_after_setting_mode() {
    let output = rubash_command()
        .arg("-c")
        .arg("umask -S 0002")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "u=rwx,g=rwx,o=rx\n"
    );
}

#[test]
fn malformed_pipeline_and_if_are_syntax_errors() {
    for command in [
        "echo hi |",
        "echo hi &&",
        "echo hi & && echo x",
        "if then; fi; echo after",
        "<<EOF; then <W",
        "while; do :; done",
        "for (( i=0; i<1; i++ ); do :; done",
        "case x in x) ;;",
        "case x in ) echo x;; esac",
        "case x in |) echo x;; esac",
        "( echo hi",
        "{ echo hi;",
        "echo @(",
        "echo !(",
        "echo +(",
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {command}"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains("syntax error"));
    }
}

#[test]
fn brace_groups_require_a_command_terminator_before_close() {
    for command in ["{ : }", "{ }"] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(2), "command: {command}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("syntax error"));
    }

    let valid = rubash_command()
        .arg("-c")
        .arg("{ :; }")
        .output()
        .expect("run rubash");
    assert!(valid.status.success());
}

#[test]
fn brace_groups_allow_completed_compound_commands_before_close() {
    let output = rubash_command()
        .arg("-c")
        .arg("(exit 2); { { true; } }; echo Zero:$?; (exit 2); {(true)}; echo Zero:$?; (exit 2); { true | { true; } }; echo Zero:$?; (exit 2); { while false; do :; done }; echo Zero:$?; (exit 2); { case a in b) ;; esac }; echo Zero:$?")
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "stdout={:?} stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Zero:0\nZero:0\nZero:0\nZero:0\nZero:0\n"
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn malformed_case_reserved_word_boundaries_are_syntax_errors() {
    for command in [
        "case x in esac) echo done; esac",
        "case in do do) echo in; esac",
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(2), "command: {command}");
        assert!(output.stdout.is_empty(), "command: {command}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("syntax error"));
    }
}

#[test]
fn sequential_compact_case_subshells_preserve_closing_esac() {
    let output = rubash_command()
        .arg("-c")
        .arg("(case m in (m) echo first;; esac)\n(case m in (m) echo second;; esac)\ncase w in `echo case-stderr >&2`) echo skip;; `echo`w) echo redirected;; esac")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "first\nsecond\nredirected\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "case-stderr\n");
}

#[test]
fn loop_numbered_heredoc_expands_variables_in_its_receiver_context() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "value=expanded; while IFS= read -r line <&3; do printf '%s\\n' \"$line\"; done 3<<EOF\n$value\nEOF",
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "expanded\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn pipeline_missing_external_command_reports_command_not_found() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf 'input\\n' | rubash_missing_pipeline_command")
        .output()
        .expect("run rubash");

    assert!(!output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("rubash_missing_pipeline_command: command not found"));
}

#[test]
fn unterminated_complete_command_strings_are_syntax_errors() {
    for command in [
        "echo $(echo hi",
        "echo \"hi",
        "echo `echo hi",
        "echo $((1+2)",
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(2), "command: {command}");
        assert!(output.stdout.is_empty(), "command: {command}");
        // GNU parse_matched_pair reports the EOF diagnostic for an
        // unterminated `$("`/`"`/`` ` ``/`$((` construct, e.g.
        // "unexpected EOF while looking for matching `)'".
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("unexpected EOF while looking for matching"),
            "command: {command} stderr: {stderr}"
        );
    }
}

#[test]
fn newline_for_header_inside_case_is_accepted() {
    // GNU 5.3 accepts `for x\nin x` newline headers inside a case clause
    // (the loop runs) — the input is not a syntax error.
    let output = rubash_command()
        .arg("-c")
        .arg("case x in x)\nfor x\nin x\ndo echo bad; done\nesac")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "bad\n");
}

#[test]
fn malformed_parameter_expansion_in_arithmetic_for_is_a_syntax_error() {
    // GNU bash 5.3.0 accepts `${ case x in x) esac; }` in an arithmetic-for
    // header (it expands to empty and the loop body runs).  The previous
    // assertion of exit 2 / syntax error was incorrect; see issue #83.
    let output = rubash_command()
        .arg("-c")
        .arg("for (( ${ case x in x) esac; };; )); do break; done; echo after")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "after\n");
}

#[test]
fn stdin_script_stops_after_arithmetic_for_syntax_error_without_errexit() {
    // GNU bash 5.3.0 accepts this construct; the loop runs and the script
    // continues.  See issue #83.
    let mut child = rubash_command()
        .arg("-s")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all(b"for (( ${ case x in x) esac; };; )); do break; done\necho after\n")
        .expect("write script");
    let output = child.wait_with_output().expect("wait for rubash");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "after\n");
}

#[test]
fn invalid_for_and_select_names_fail_at_execution_like_bash() {
    for command in [
        "for invalid-name in a b; do echo bad; done",
        "for 1 in a b; do echo bad; done",
        "select invalid-name in a b; do echo bad; done",
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(1), "command: {command}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("not a valid identifier"));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("bad"));
    }
}

#[test]
fn invalid_for_name_is_fatal_in_posix_mode() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -o posix; for invalid-name in a b; do echo bad; done; echo after")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a valid identifier"));
}

#[test]
fn malformed_conditional_operator_is_a_syntax_error() {
    for command in ["[[ -n & ]]", "[[ 4 & ]]", "[[ -n < ]]"] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(2), "command: {command}");
    }
}

#[test]
fn unterminated_conditional_is_a_syntax_error() {
    for command in ["[[ -n foo", "[[ ( -t X ) ]", "[[ -n foo ]"] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(2), "command: {command}");
    }
}

#[test]
fn conditional_numeric_compares_expand_subscripted_parameter_references() {
    // GNU test.c:357 arithcomp sees operands after cond word expansion, so
    // `${a[0]}` must arrive as its resolved value. The operand scanner that
    // cooks `name[sub]` subscripts (conditional.rs expand_cond_arith_operand)
    // once treated the `[` inside `${a[0]}`/`${h[k]}` as an operand-level
    // subscript, leaking the `}` into evalexp (`a[30]}: arithmetic syntax
    // error` — the regression starship init hit on
    // `"${BASH_VERSINFO[0]}" -gt 4 || ( ... )`).
    let script = "a=(7 9 2)\n\
                  declare -A h=([k]=9)\n\
                  i=1\n\
                  [[ \"${a[0]}\" -gt 4 ]] && echo q-gt:T || echo q-gt:F\n\
                  [[ ${a[0]} -gt 4 ]] && echo uq-gt:T || echo uq-gt:F\n\
                  [[ \"${a[1]}\" -le 4 ]] && echo q1-le:T || echo q1-le:F\n\
                  [[ \"${a[i]}\" -ge 4 ]] && echo ai-ge:T || echo ai-ge:F\n\
                  [[ \"${h[k]}\" -gt 4 ]] && echo h-gt:T || echo h-gt:F\n\
                  [[ \"${a[0]}\" -gt 4 || ( \"${a[0]}\" -eq 4 && \"${a[1]}\" -ge 4 ) ]] \\\n\
                      && echo group:T || echo group:F\n";
    let output = rubash_command()
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "q-gt:T\nuq-gt:T\nq1-le:F\nai-ge:T\nh-gt:T\ngroup:T\n",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "",
        "no arithmetic diagnostics expected"
    );
}

#[test]
fn unterminated_command_substitution_is_a_syntax_error() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo $(printf foo")
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn command_substitution_still_executes_when_closed() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo \"$(printf '%s' ok)\"")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n");
}

#[test]
fn malformed_compound_inside_command_substitution_is_a_syntax_error() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo $( if x; then echo foo )")
        .output()
        .expect("run rubash");
    // rubash#2787 (decision D3): a read-time comsub body failure in
    // a `-c` string exits 127 (GNU shell.c:1471 run_one_command
    // FORCE_EOF remap; verified vs GNU 5.3.20 for this exact
    // shape) — the pre-decision expectation here was 2.
    assert_eq!(output.status.code(), Some(127));
}

#[test]
fn arithmetic_for_errors_preserve_failure_status() {
    for (command, expected_stdout) in [
        (
            "for (( 7=1; i<4; i++ )); do echo body; done; echo status:$?",
            "status:1\n",
        ),
        (
            "for (( i=1; 7++; i++ )); do echo body; done; echo status:$?",
            "status:1\n",
        ),
        (
            "for (( i=1; i<4; 7++ )); do echo body; done; echo status:$?",
            "body\nstatus:1\n",
        ),
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert!(
            output.status.success(),
            "script should reach status echo: {command}"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            expected_stdout,
            "command: {command}"
        );
        assert!(
            !output.stderr.is_empty(),
            "missing arithmetic diagnostic: {command}"
        );
    }
}

#[test]
fn arithmetic_builtin_errors_report_their_owner() {
    for (command, marker) in [
        ("let", "let: expression expected"),
        (
            "let '4 +'",
            "let: 4 +: arithmetic syntax error: operand expected",
        ),
        (
            "let '7=4'",
            "let: 7=4: attempted assignment to non-variable",
        ),
        ("[[ 1/0 -eq 1 ]]", "[[: 1/0: division by 0"),
    ] {
        let output = rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(1), "command: {command}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(marker),
            "command: {command}, stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn arithmetic_expansion_preserves_non_lvalue_increment_operand() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo $((--7)); echo $((++ 7)); (( -- ))")
        .output()
        .expect("run rubash");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n7\n");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("((: -- : arithmetic syntax error: operand expected (error token is \"- \")"));
}

#[test]
fn empty_arithmetic_contexts_match_bash_zero_semantics() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo A:$(( )); echo B:$(( \"\" )); (( )); echo command:$?; [[ 0 -eq \"\" ]]; echo cond:$?")
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "A:0\nB:0\ncommand:1\ncond:0\n"
    );
}

#[test]
fn arithmetic_array_subscript_quote_removal_targets_index_zero() {
    let output = rubash_command()
        .arg("-c")
        .arg("declare -a a; a[0]=0; (( a[\" \"]=11 )); declare -p a")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a a=([0]=\"11\")\n"
    );
}

#[test]
fn array_assignment_quoted_empty_arithmetic_subscripts_use_index_zero() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"declare -a a; a[" " ]=10; a[""]=23; declare -p a"#)
        .output()
        .expect("run quoted empty array subscript probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a a=([0]=\"23\")\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn declare_quoted_array_element_assignment_targets_index_zero() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"declare -a a; declare 'a[" "]=14'; declare -p a"#)
        .output()
        .expect("run declare quoted array subscript probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a a=([0]=\"14\")\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn declare_print_unmarked_indexed_array_is_reparseable() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"typeset array=("a b" c); out=$(typeset -p array); eval "$out"; typeset -p array; printf '<%s><%s>\n' "${array[0]}" "${array[1]}""#)
        .output()
        .expect("run unmarked indexed array serialization probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a array=([0]=\"a b\" [1]=\"c\")\n<a b><c>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn malformed_parameter_expansions_return_status_two() {
    for script in ["echo ${x", "echo ${x/foo", "echo ${x:?"] {
        let output = rubash_command()
            .arg("-c")
            .arg(script)
            .output()
            .expect("run malformed parameter expansion");

        assert_eq!(output.status.code(), Some(2), "script: {script}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected EOF"));
    }
}

#[test]
fn array_subscript_diagnostics_match_bash_for_assignment_and_expansion() {
    // GNU 5.3.0 (WSL /usr/local/bin/bash, script-file probe 2026-09-27)
    // reports `name[sub]: bad array subscript` for standalone bad-subscript
    // assignments — the LHS name and subscript only, never `=value`
    // (error.c:438-443 err_badarraysub, reached from arrayfunc.c
    // array_variable_name via assign_array_element after the word was
    // split at the first `=`), and bare `name: bad array subscript` for a
    // bad subscript at expansion time. Formerly this test pointed at an
    // uncommitted probe under target/ and expected `b[]=bcde: ...` wording
    // that GNU does not print for any invocation form (assignment,
    // declare, let, and compound-assignment forms all probed).
    let output = rubash_command()
        .arg("-c")
        .arg(concat!(
            "b=(this is a test)\n",
            "echo \"b=<${b[*]}> b0=<${b[0]}>\"\n",
            "b[]=bcde\n",
            "b[*]=aaa\n",
            "c[-2]=4\n",
            "echo \"cneg=<${c[-4]}>\"\n",
        ))
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "b=<this is a test> b0=<this>\ncneg=<>\n"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("b[]: bad array subscript"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("b[*]: bad array subscript"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("c[-2]: bad array subscript"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("c: bad array subscript"),
        "stderr: {stderr}"
    );
}

#[test]
fn readonly_array_element_argument_matches_bash_identifier_diagnostic() {
    let output = rubash_command()
        .arg("-c")
        .arg("unset a; a=(zero one); readonly a[1]")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("readonly: `a[1]': not a valid identifier"),
        "stderr: {stderr}"
    );
}

#[test]
fn declare_assigns_an_element_of_an_existing_associative_array() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "declare -A map=([one]=first); declare map[two]=second; printf '%s:%s\n' \"${map[one]}\" \"${map[two]}\"",
        )
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "first:second\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn readonly_arithmetic_case_pattern_aborts_without_mutating() {
    let output = rubash_command()
        .arg("-c")
        .arg("readonly xx=1; case 1 in $((xx++))) echo unexpected ;; *) : ;; esac; echo $xx.$?")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("xx: readonly variable"));
}

#[test]
fn compound_inside_command_substitution_still_executes_when_closed() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo $( if true; then echo foo; fi )")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "foo\n");
}

#[test]
fn invalid_case_terminator_inside_command_substitution_is_a_syntax_error() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo $(case x in x) ;; x) done ;; esac)")
        .output()
        .expect("run rubash");
    // rubash#2787 (decision D3): as in
    // malformed_compound_inside_command_substitution — the `-c`
    // comsub read-time failure exits 127 under GNU 5.3.20 for
    // this exact shape; the pre-decision expectation was 2.
    assert_eq!(output.status.code(), Some(127));
}

#[test]
fn escaped_ifs_space_in_parameter_assignment_stays_one_field() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"unset a; printf '%s\n' ${a:=a\ b}; printf '<%s>\n' "$a""#)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "a\nb\n<a b>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn subshell_trap_listing_keeps_parent_table_entries() {
    // rubash#546 cell 1: a dev-shell parent can carry the cross-process
    // inherited-ignore marker (__RUBASH_TRAP_ORIG_IGN); GNU lists an
    // inherited ignore, so strip it to pin the fresh-shell contract the
    // ticket adjudicates.
    let output = rubash_command()
        .env_remove("__RUBASH_TRAP_ORIG_IGN")
        .env_remove("__RUBASH_TRAP_SIGRTMIN")
        .arg("-c")
        .arg("trap 'echo bad' TERM; trap '' HUP; (trap)")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    // rubash#546 cell 1: the shell's own SIGRTMIN ignore is not a trap and
    // never reaches the listing (fresh GNU `trap` is empty); only the
    // parent entries the subshell inherits appear.
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "trap -- '' SIGHUP\ntrap -- 'echo bad' SIGTERM\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn help_and_trap_pipeline_output_is_captured() {
    let output = rubash_command()
        .arg("-c")
        .arg("help | head -n 1; trap -l | head -n 1")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 2);
}

#[test]
#[cfg(windows)]
fn external_pipeline_does_not_buffer_an_unbounded_producer() {
    let output = rubash_command()
        .arg("-c")
        .arg("yes pipeline | head -n 3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "pipeline\npipeline\npipeline\n"
    );
}

#[test]
#[cfg(windows)]
fn external_pipeline_waits_for_all_members_of_a_multi_stage_pipeline() {
    let output = rubash_command()
        .arg("-c")
        .arg("yes pipeline | head -n 3 | wc -l")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "3\n");
}

#[test]
#[cfg(windows)]
fn external_pipeline_writes_large_output_redirect_without_blocking() {
    let output_path = std::env::temp_dir().join("rubash-large-pipeline-output.txt");
    let _ = fs::remove_file(&output_path);
    let command = format!(
        "yes '123456789 123456789 123456789 123456789' | head -3000 >> '{}'",
        shell_test_path(&output_path)
    );
    let output = rubash_command()
        .arg("-c")
        .arg(command)
        .output()
        .expect("run rubash");

    let contents = fs::read(&output_path).expect("read pipeline output");
    let _ = fs::remove_file(&output_path);
    assert!(output.status.success());
    assert_eq!(contents.len(), 120_000);
}

#[test]
#[cfg(windows)]
fn windows_userprofile_supplies_home_when_home_is_absent() {
    let output = rubash_command()
        .env_remove("HOME")
        .env("USERPROFILE", r"C:\rubash-home-test")
        .arg("-c")
        .arg("printf '%s\\n' \"$HOME\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    // The synthesized HOME goes through the same Windows import
    // normalization as an inherited HOME (src/executor/init.rs
    // `initialize_fresh_shell_env_vars`, commit 1716f955): backslashes are
    // escape syntax once $HOME lands in pattern/glob position (exp.tests
    // `${x#$HOME}` corrupted to a never-matching prefix), and MSYS2's own
    // USERPROFILE-derived HOME is likewise presented in POSIX form, never
    // the verbatim `C:\...` drive spelling. Expect the POSIX form (niubash#1363).
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "/c/rubash-home-test\n"
    );
}

#[test]
#[cfg(windows)]
fn windows_home_posix_form_when_seeded_from_userprofile() {
    // niubash#1363: the USERPROFILE-seeded HOME must carry the POSIX
    // display form $PWD is born with, not the drive spelling.
    let output = rubash_command()
        .env_remove("HOME")
        .env("USERPROFILE", r"C:\rubash-home-test")
        .arg("-c")
        .arg("printf '%s\n' \"$HOME\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "/c/rubash-home-test\n"
    );
}

#[test]
#[cfg(windows)]
fn windows_home_posix_form_when_inherited_in_drive_spelling() {
    // niubash#1363: an inherited native-spelling HOME is converted the
    // same way (the MSYS runtime converts an inherited `C:\...` HOME
    // to `/c/...` as well; Git Bash probe, both birth cases).
    let output = rubash_command()
        .env("HOME", r"C:\rubash-home-test")
        .arg("-c")
        .arg("printf '%s\n' \"$HOME\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "/c/rubash-home-test\n"
    );
}

#[test]
#[cfg(windows)]
fn windows_home_and_pwd_share_one_form_at_home() {
    // niubash#1363: at the home directory $HOME and $PWD must be the
    // identical string, and `cd ~` from elsewhere must keep them in
    // the same form (starship's directory module folds $PWD against
    // the $HOME prefix; a form split silently disables the fold).
    let home = std::env::temp_dir().join(format!("rubash-home-form-{}", std::process::id()));
    fs::create_dir_all(&home).expect("create home dir");
    let native = home.to_string_lossy().replace('/', "\\");
    let output = rubash_command()
        .env_remove("HOME")
        .env("USERPROFILE", &native)
        .current_dir(std::env::temp_dir())
        .arg("-c")
        .arg("cd ~; printf '%s|%s\n' \"$HOME\" \"$PWD\"")
        .output()
        .expect("run rubash");
    let _ = fs::remove_dir_all(&home);

    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (home_var, pwd_var) = stdout
        .trim_end()
        .split_once('|')
        .expect("HOME|PWD output line");
    assert_eq!(home_var, pwd_var, "HOME and PWD must share one form");
    assert!(
        home_var.starts_with('/') && !home_var.contains(':'),
        "POSIX form expected, got {home_var}"
    );
}

fn posix_real_seconds(stderr: &str) -> f64 {
    let real = stderr
        .lines()
        .find_map(|line| line.strip_prefix("real "))
        .expect("real time line");
    real.parse::<f64>().expect("numeric real seconds")
}

#[test]
fn bash_execution_string_reflects_c_command() {
    let command = "printf '%s\\n' \"$BASH_EXECUTION_STRING\"";
    let output = rubash_command()
        .arg("-c")
        .arg(command)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{command}\n")
    );
}

#[test]
fn c_command_uses_command_name_and_positional_arguments() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf '%s:%s:%s\\n' \"$0\" \"$1\" \"$#\"")
        .arg("arg0")
        .arg("alpha")
        .arg("beta")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "arg0:alpha:2\n");
}

#[test]
fn external_pipeline_preserves_limited_head_output() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf 'pipeline\\npipeline\\npipeline\\nextra\\n' | head -n 3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "pipeline\npipeline\npipeline\n"
    );
}

#[test]
fn declare_escaped_quote_array_element_assignment_targets_index_zero() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"declare -a a; declare "a[\" \"]=14"; declare -p a"#)
        .output()
        .expect("run declare escaped array subscript probe");

    assert!(
        output.status.success(),
        "status={:?}, stdout={:?}, stderr={:?}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a a=([0]=\"14\")\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn embedded_arithmetic_escaped_quote_array_subscript_targets_index_zero() {
    let output = rubash_command()
        .arg("-c")
        .arg(r#"declare -a a; : $(( a[\" \"]=17 )); declare -p a"#)
        .output()
        .expect("run embedded arithmetic escaped array subscript probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a a=([0]=\"17\")\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn builtin_pipeline_head_accepts_separate_line_count_argument() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            "printf 'x\\ny\\n' | head -n 1; \
             set -o 2>&1 | head -n 2; \
             export PIPE_HEAD_TEST=value; export | head -n 2",
        )
        .output()
        .expect("run builtin head pipeline probe");

    assert!(output.status.success());
    let lines = String::from_utf8_lossy(&output.stdout);
    let lines = lines.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0], "x");
    assert!(lines[1].starts_with("allexport"));
    assert!(lines[2].starts_with("braceexpand"));
    assert!(lines.iter().any(|line| line.starts_with("declare -x ")));
}

#[cfg(target_os = "linux")]
#[test]
fn monitored_background_builtins_need_no_wrapper_descriptors() {
    // Leave enough room for the shell, but not the wrapper's high-fd
    // duplication. GNU make_child can still fork both jobs.
    let output = rubash_command()
        .arg("-c")
        .arg(
            r#"set -m
ulimit -n 10
: & p=$!
false & q=$!
[[ $p != "$q" && $p -gt 0 && $q -gt 0 ]] && echo distinct
wait "$q"; echo "false=$?"
wait "$p"; echo "colon=$?"
wait"#,
        )
        .output()
        .expect("run monitored background builtins");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"distinct\nfalse=1\ncolon=0\n");
    assert!(output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn fg_rejects_completed_background_job_without_consuming_it() {
    // Wait for the shell to reap the child before asking fg to claim it.
    let output = rubash_command()
        .arg("-c")
        .arg(
            r#"set -m
true & p=$!
for ((i=0; i<1000; i++)); do kill -0 "$p" 2>/dev/null || break; done
fg %1
echo "fg=$?"
jobs
wait "$p"
echo "wait=$?""#,
        )
        .output()
        .expect("foreground an already completed job");

    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"fg=1\n[1]+  Done                       true\nwait=0\n"
    );
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 4: fg: job has terminated\n"
    );
}

#[cfg(unix)]
#[test]
fn background_constant_builtins_keep_waitable_pids_and_function_overrides() {
    let output = rubash_command()
        .arg("-c")
        .arg(
            r#"true & a=$!
false & b=$!
: & c=$!
true & d=$!
for p in "$a" "$b" "$c" "$d"; do
    wait "$p"
    printf '%s ' "$?"
done
jobs
true() { return 23; }
true & wait "$!"
printf '%s\n' "$?"
"#,
        )
        .output()
        .expect("run background builtin probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"0 1 0 0 23\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn wait_without_operands_returns_success_after_failed_background_job() {
    let output = rubash_command()
        .arg("-c")
        .arg("false & wait; printf 'wait=%s\\n' \"$?\"")
        .output()
        .expect("run no-operand wait probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "wait=0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn select_menu_uses_bash_stderr_format() {
    let output = rubash_command()
        .arg("-c")
        .arg("select x; do printf '<%s>\\n' \"$x\"; break; done <<< 2")
        .arg("arg0")
        .arg("alpha")
        .arg("beta")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<beta>\n");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "1) alpha\n2) beta\n#? "
    );
}

#[test]
fn time_uses_timeformat_variable() {
    let output = rubash_command()
        .arg("-c")
        .arg("TIMEFORMAT='elapsed:%R cpu:%P percent:%%'; time true")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    // rubash#2192: the %P component must not be pinned to a literal
    // 0.00. GNU's %P is (self + children rusage) / real over the timed
    // window (execute_cmd.c print_time_info), and for a sub-millisecond
    // builtin the oracle itself prints unstable ratios (1.00, 2.00,
    // 87.00, 90.00, 91.00 across five runs of this very probe) — any
    // nonzero CPU in the window makes the ratio large. The pin's
    // load-bearing parts are the %R consumption and the %% literal;
    // %P is shape-checked only.
    assert_stderr_matches(
        &String::from_utf8_lossy(&output.stderr),
        r"^elapsed:\d+\.\d{3} cpu:\d+\.\d{2} percent:%\n$",
    );
}

#[test]
fn timeformat_backslash_is_a_literal_byte() {
    // rubash#1939: GNU print_formatted_time (execute_cmd.c:1346)
    // expands only `%` directives — a backslash in TIMEFORMAT is
    // copied verbatim, so 'A\nB' prints the four bytes A, \, n, B.
    let output = rubash_command()
        .arg("-c")
        .arg("TIMEFORMAT='A\\nB'; time true")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "A\\nB\n");
}

#[test]
fn time_default_format_starts_with_a_real_newline_and_tabs() {
    // rubash#1939: the default report is BASH_TIMEFORMAT
    // (execute_cmd.c:1245), whose value holds real newline/tab
    // characters: a leading blank line, then `real\t…m…s`.
    let output = rubash_command()
        .arg("-c")
        .arg("time true")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_stderr_matches(
        &String::from_utf8_lossy(&output.stderr),
        r"^\nreal\t\d+m\d+\.\d{3}s\nuser\t\d+m\d+\.\d{3}s\nsys\t\d+m\d+\.\d{3}s\n$",
    );
}

#[test]
fn time_p_ignores_timeformat_variable() {
    let output = rubash_command()
        .arg("-c")
        .arg("TIMEFORMAT='elapsed:%R'; time -p true")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_stderr_matches(
        &String::from_utf8_lossy(&output.stderr),
        r"^real \d+\.\d{2}\nuser 0\.00\nsys 0\.00\n$",
    );
}

#[test]
fn timeformat_supports_precision_and_long_modifiers() {
    let output = rubash_command()
        .arg("-c")
        .arg("TIMEFORMAT='r:%3R u:%2U s:%0S long:%2lR p:%P'; time true")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    // rubash#2192: precision (%3R/%2U/%0S) and the long modifier
    // (%2lR) all expand exactly as GNU's print_formatted_time
    // (execute_cmd.c:1346); only the trailing %P is shape-checked
    // instead of pinned to 0.00, for the reason recorded on
    // time_uses_timeformat_variable (the oracle's own %P for
    // `time true` ranges 1.00-91.00 across runs).
    assert_stderr_matches(
        &String::from_utf8_lossy(&output.stderr),
        r"^r:\d+\.\d{3} u:0\.00 s:0 long:\d+m\d+\.\d{2}s p:\d+\.\d{2}\n$",
    );
}

#[test]
fn time_reports_elapsed_wall_clock_for_slow_command() {
    let slow_command = if cfg!(windows) {
        "powershell.exe -NoProfile -Command Start-Sleep -Milliseconds 650"
    } else {
        "sh -c 'sleep 0.65'"
    };
    let output = rubash_command()
        .arg("-c")
        .arg(format!("time -p {slow_command}"))
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // rubash#2192: user/sys are the shell's measured rusage deltas
    // (GNU's SELF + CHILDREN model, execute_cmd.c print_time_info)
    // printed at two decimals — the sys figure for a spawn sits on
    // the 5ms rounding boundary and flips to 0.01 under CI load
    // (observed; 0.00 in repeated isolated runs of both rubash and
    // the GNU oracle). Shape-check them; the pin's subject is the
    // wall-clock `real` figure asserted below.
    assert_stderr_matches(
        &stderr,
        r"^real \d+\.\d{2}\nuser \d+\.\d{2}\nsys \d+\.\d{2}\n$",
    );
    assert!(
        posix_real_seconds(&stderr) >= 0.50,
        "expected non-zero wall time, got stderr {stderr:?}"
    );
}

#[test]
fn timeformat_reports_invalid_format_character() {
    let output = rubash_command()
        .arg("-c")
        .arg("TIMEFORMAT='bad:%Z'; time true; echo status:$?")
        .output()
        .expect("run rubash");

    // wt33 (#373): the GNU 5.3.0 form is `bash: line 1: TIMEFORMAT: ...`
    // (probe wt33-373/run/B02_timeformat_bad_char and the -c form, both
    // byte-identical to WSL GNU bash 5.3.0).
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:0\n");
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: TIMEFORMAT: `Z': invalid format character\n"
    );
}

#[test]
fn timeformat_rejects_precision_on_percent_cpu() {
    let output = rubash_command()
        .arg("-c")
        .arg("TIMEFORMAT='bad:%3P'; time true; echo status:$?")
        .output()
        .expect("run rubash");

    // wt33 (#373): GNU form (probe wt33-373/run/B03_timeformat_precision).
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:0\n");
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: TIMEFORMAT: `P': invalid format character\n"
    );
}

#[test]
fn c_command_redirects_stdout_to_stderr_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo -n '' 1>&2")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_redirects_stdout_with_default_fd_duplication() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo -n hi >&2")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "hi");
}

#[test]
fn c_command_exec_numeric_fd_copies_default_stdout() {
    let output = rubash_command()
        .arg("-c")
        .arg("exec 3>&1; echo via-fd >&3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "via-fd\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_exec_numeric_fd_copies_default_stderr() {
    let output = rubash_command()
        .arg("-c")
        .arg("exec 3>&2; echo via-fd >&3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "via-fd\n");
}

#[test]
fn c_command_printf_uses_persistent_fd_copied_from_stdout() {
    let output = rubash_command()
        .arg("-c")
        .arg("exec 3>&1; printf '%s\\n' via-fd >&3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "via-fd\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_printf_uses_persistent_fd_copied_from_stderr() {
    let output = rubash_command()
        .arg("-c")
        .arg("exec 3>&2; printf '%s\\n' via-fd >&3")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "via-fd\n");
}

#[test]
fn c_command_echo_applies_output_redirects_left_to_right() {
    let literal_fd_path = Path::new("&3");
    let _ = fs::remove_file(literal_fd_path);

    let output = rubash_command()
        .arg("-c")
        .arg("echo hi 3>&1 1>/dev/null >&3; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hi\nstatus:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!literal_fd_path.exists());
}

#[test]
fn c_command_stderr_to_stdout_does_not_create_literal_ampersand_one() {
    let literal_fd_path = Path::new("&1");
    let _ = fs::remove_file(literal_fd_path);

    let output = rubash_command()
        .arg("-c")
        .arg("command-that-does-not-exist 2>&1 >/dev/null; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("command not found"), "{stdout}");
    assert!(stdout.contains("status:127"), "{stdout}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!literal_fd_path.exists());
}

#[test]
fn c_command_echo_reports_bad_fd_after_exec_close() {
    let literal_fd_path = Path::new("&3");
    let _ = fs::remove_file(literal_fd_path);

    let output = rubash_command()
        .arg("-c")
        .arg("exec 3>&1; echo hi >&3; exec 3>&-; echo fail >&3; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hi\nstatus:1\n");
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: 3: Bad file descriptor\n"
    );
    assert!(!literal_fd_path.exists());
}

#[test]
fn c_command_echo_reports_write_error_for_closed_stdout() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo fail >&-; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:1\n");
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: echo: write error: Bad file descriptor\n"
    );
}

#[test]
fn c_command_exec_numeric_fd_copies_default_stdin_for_read_u() {
    let mut child = rubash_command()
        .arg("-c")
        .arg("exec 3<&0; read -u 3 value; printf '<%s>:%s\\n' \"$value\" \"$?\"")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"from-stdin\n")
        .unwrap();
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<from-stdin>:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_exec_streams_child_stdout_before_child_exit() {
    use std::io::BufRead;

    let rubash = shell_test_path(Path::new(env!("CARGO_BIN_EXE_rubash")));
    let mut child = rubash_command()
        .arg("-c")
        .arg(format!(
            r#"exec {rubash} -c "printf 'exec-ready\n'; sleep 2""#
        ))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash exec streaming probe");

    let stdout = child.stdout.take().expect("capture rubash stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        let result = reader.read_line(&mut line).map(|_| line);
        let _ = tx.send(result);
    });

    let line = match rx.recv_timeout(Duration::from_secs(1)) {
        Ok(Ok(line)) => line,
        Ok(Err(error)) => panic!("failed to read exec child stdout: {error}"),
        Err(error) => {
            let _ = wait_for_child_exit(&mut child, Duration::from_secs(4));
            panic!("exec child stdout was buffered until exit: {error}");
        }
    };

    assert_eq!(line, "exec-ready\n");
    assert!(
        child
            .try_wait()
            .expect("poll rubash exec streaming probe")
            .is_none(),
        "exec child exited before the streaming assertion"
    );
    assert!(
        wait_for_child_exit(&mut child, Duration::from_secs(4)),
        "exec streaming probe did not exit"
    );
    let output = child
        .wait_with_output()
        .expect("collect rubash exec streaming probe");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_read_dev_null_reports_eof() {
    let output = rubash_command()
        .arg("-c")
        .arg("read value < /dev/null; printf '<%s>:%s\\n' \"$value\" \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<>:1\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_redirects_stdout_and_stderr_to_dev_null() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf out >/dev/null; command-that-does-not-exist 2>/dev/null; printf ok")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_external_command_reads_eof_from_null_device_alias() {
    let dir = std::env::temp_dir().join(format!("rubash-cli-null-alias-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let output = rubash_command()
        .current_dir(&dir)
        .arg("-c")
        .arg("cat < nUl; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    let _ = fs::remove_dir(&dir);
    assert!(output.status.success());
    if cfg!(windows) {
        assert_eq!(String::from_utf8_lossy(&output.stdout), "status:0\n");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    } else {
        assert_eq!(String::from_utf8_lossy(&output.stdout), "status:1\n");
        assert_stderr_matches(
            &String::from_utf8_lossy(&output.stderr),
            r"nUl: No such file or directory",
        );
    }
}

#[test]
fn c_command_appends_stdout_to_null_device_without_creating_path() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf first >> /dev/null; printf second >> /dev/null; printf ok")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_read_closed_stdin_reports_bad_fd() {
    let output = rubash_command()
        .arg("-c")
        .arg("read value <&-; printf '<%s>:%s\\n' \"$value\" \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<>:1\n");
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: read: 0: read error: Bad file descriptor\n"
    );
}

#[test]
fn c_command_read_closed_stdin_redirects_bad_fd_diagnostic() {
    let error_path = Path::new("target").join("rubash-cli-read-closed-stderr.txt");
    let _ = fs::remove_file(&error_path);
    let script_path = shell_test_path(&error_path);

    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            "read value <&- 2> {script_path}; printf '<%s>:%s\\n' \"$value\" \"$?\""
        ))
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<>:1\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        cli_normalized_text(&fs::read(&error_path).unwrap()).replace("\r\n", "\n"),
        "bash: line 1: read: 0: read error: Bad file descriptor\n"
    );
    let _ = fs::remove_file(error_path);
}

#[test]
fn c_command_read_uses_regular_stdin_redirect_file() {
    let input_path = Path::new("target").join("rubash-cli-read-redirect-input.txt");
    fs::write(&input_path, "from-file\n").unwrap();
    let script_path = shell_test_path(&input_path);

    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            "read value < {script_path}; printf '<%s>:%s\\n' \"$value\" \"$?\""
        ))
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<from-file>:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let _ = fs::remove_file(input_path);
}

#[test]
fn c_command_kill_zero_accepts_current_process() {
    let output = rubash_command()
        .arg("-c")
        .arg(format!("kill -0 {}", std::process::id()))
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_kill_zero_accepts_shell_pid() {
    let output = rubash_command()
        .arg("-c")
        .arg("kill -0 $$; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_kill_zero_accepts_current_process_group() {
    let output = rubash_command()
        .arg("-c")
        .arg("kill -0 0; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_background_subshell_preserves_shell_pid() {
    let output = rubash_command()
        .arg("-c")
        .arg("echo parent:$$:$BASHPID; (echo bg:$$:$BASHPID) & wait")
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let parent = lines.next().expect("parent line");
    let child = lines.next().expect("child line");
    let parent_fields = parent.split(':').collect::<Vec<_>>();
    let child_fields = child.split(':').collect::<Vec<_>>();
    assert_eq!(parent_fields[1], child_fields[1], "$$ should stay stable");
    assert_ne!(
        parent_fields[2], child_fields[2],
        "BASHPID should identify the background child"
    );
}

#[test]
fn c_command_background_kill_shell_pid_runs_term_trap() {
    let delay = if cfg!(windows) {
        "powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command Start-Sleep -Milliseconds 250; "
    } else {
        "sleep 0.25; "
    };
    let script = format!(
        "trap 'echo TERM; return' TERM; \
         f() {{ ({delay}kill $$) & until (exit 42); do (exit 42); done; }}; \
         f; printf 'status:%s\\n' \"$?\""
    );
    let output = rubash_command()
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "TERM\nstatus:42\n");
}

#[test]
fn c_command_kill_rejects_invalid_pid_operand() {
    let output = rubash_command()
        .arg("-c")
        .arg("kill abc")
        .output()
        .expect("run rubash");

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("kill: `abc': not a pid or valid job spec"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn c_command_kill_sigkill_terminates_windows_pid() {
    let mut child = spawn_long_child();
    let pid = child.id();

    let output = rubash_command()
        .arg("-c")
        .arg(format!("kill -9 {pid}"))
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        wait_for_child_exit(&mut child, Duration::from_secs(5)),
        "child process {pid} did not exit after kill -9"
    );
}

#[test]
fn c_command_kill_sigkill_terminates_rubash_child_pid() {
    let mut child = rubash_command()
        .arg("-c")
        .arg("while :; do :; done")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn long-running rubash child");
    let pid = child.id();

    let output = rubash_command()
        .arg("-c")
        .arg(format!("kill -9 {pid}"))
        .output()
        .expect("run rubash");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        wait_for_child_exit(&mut child, Duration::from_secs(5)),
        "rubash child process {pid} did not exit after kill -9"
    );
}

#[cfg(windows)]
fn spawn_long_child() -> Child {
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "Start-Sleep -Seconds 30",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn long-running child")
}

#[cfg(not(windows))]
fn spawn_long_child() -> Child {
    Command::new("sleep")
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn long-running child")
}

fn wait_for_child_exit(child: &mut Child, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if child.try_wait().expect("poll child").is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let _ = child.kill();
    let _ = child.wait();
    false
}

#[test]
fn while_read_redirect_wins_over_inherited_process_stdin() {
    let input_path = Path::new("target/rubash-while-read-open-parent-stdin.txt");
    fs::create_dir_all("target").unwrap();
    fs::write(input_path, "alpha\nbeta\n").unwrap();
    let shell_input_path = shell_test_path(input_path);
    let mut child = rubash_command()
        .arg("-c")
        .arg(format!(
            "while IFS= read -r file; do printf '<%s>\\n' \"$file\"; done < {shell_input_path}"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");
    let open_parent_stdin = child.stdin.take().unwrap();

    assert!(
        wait_for_child_exit(&mut child, Duration::from_secs(3)),
        "while/read consumed inherited process stdin instead of redirected file"
    );
    drop(open_parent_stdin);
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<alpha>\n<beta>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let _ = fs::remove_file(input_path);
}

#[test]
fn c_command_external_uses_persistent_fd_copied_from_stdin() {
    let rubash = shell_test_path(Path::new(env!("CARGO_BIN_EXE_rubash")));
    let mut child = rubash_command()
        .arg("-c")
        .arg(format!("exec 3<&0; {rubash} -c 'cat' <&3"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"external-stdin\n")
        .unwrap();
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "external-stdin\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

/// GNU redir.c redir_open: `{fd}</dev/stdin` opens the symlink
/// /proc/self/fd/0 — the LIVE stdin stream, not a fresh device. Windows
/// path translation maps /dev/stdin to the CONIN$ console device, whose
/// reads block forever; the fd-alias dup (niubash#118 family) must cover
/// the `{var}<` form too. bashdb's `_Dbg_do_source /dev/stdin` command-file
/// reader is the upstream consumer (its whole 48-test compat block used to
/// hang here).
#[test]
fn c_command_brace_fd_from_dev_stdin_reads_live_stdin() {
    let mut child = rubash_command()
        .arg("-c")
        .arg("exec {fd}</dev/stdin; read a <&$fd; read b <&$fd; printf '<%s><%s>\\n' \"$a\" \"$b\"")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"alpha\nbeta\n")
        .unwrap();
    // A regression re-opens CONIN$ and blocks on console input: bound the
    // wait so the failure is a fast assertion, not a suite hang.
    assert!(
        wait_for_child_exit(&mut child, Duration::from_secs(5)),
        "{{fd}}</dev/stdin blocked instead of reading piped stdin"
    );
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<alpha><beta>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

/// GNU subst.c:13084 expand_declaration_argument: a declaration-builtin
/// compound-assignment argument traces as its own assignment line
/// (elements single-quoted via expand_oneword, subst.c:12896) and the
/// command line carries only the bare NAME (subst.c:13053). The in-band
/// COMPOUND_ASSIGNMENT_MARKER must never reach xtrace output (it used to
/// panic the output sanitizer).
#[test]
fn xtrace_declaration_compound_assignment_matches_gnu_shape() {
    let output = rubash_command()
        .arg("-xc")
        .arg(concat!(
            "declare -A m=([q]=r)\n",
            "declare -a n=(1 2 'x y')\n",
            "declare -A s=([k]=v); declare -A s+=( [k2]=v2 )\n",
            "w=([b]=2) echo hi\n",
            "a=1 declare -A c=([j]=w)\n",
            "x=([z]=9)\n",
        ))
        .output()
        .expect("run rubash");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    for line in [
        "+ m=(['q']='r')",
        "+ declare -A m",
        "+ n=('1' '2' 'x y')",
        "+ declare -a n",
        "+ s+=(['k2']='v2')",
        "+ declare -A s",
        "+ w='([b]=2)'",
        "+ echo hi",
        "+ c=(['j']='w')",
        "+ a=1",
        "+ declare -A c",
        "+ x=([z]=9)",
    ] {
        assert!(
            stderr.contains(&format!("{line}\n")),
            "missing {line:?} in:\n{stderr}"
        );
    }
    assert!(
        !stderr.contains("__RUBASH_CA1__") && !stderr.contains('\u{E31A}'),
        "COMPOUND_ASSIGNMENT_MARKER leaked to xtrace: {stderr:?}"
    );
    assert!(
        !stderr.contains('\u{10}'),
        "CTLESC leaked to xtrace: {stderr:?}"
    );
}

#[test]
fn c_command_mapfile_uses_persistent_fd_copied_from_stdin() {
    let mut child = rubash_command()
        .arg("-c")
        .arg(
            "exec 3<&0; mapfile -u 3 -t arr; printf '%s:%s:%s\\n' \"${#arr[@]}\" \"${arr[0]}\" \"${arr[1]}\"",
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rubash");

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"alpha\nbeta\n")
        .unwrap();
    let output = child.wait_with_output().expect("wait rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2:alpha:beta\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_mapfile_reports_bad_fd_after_exec_close() {
    let output = rubash_command()
        .arg("-c")
        .arg("exec 3<&-; mapfile -u3 arr; printf 'status:%s len:%s\\n' \"$?\" \"${#arr[@]}\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:1 len:0\n");
    assert_eq!(
        cli_normalized_text(&output.stderr),
        "bash: line 1: mapfile: 3: invalid file descriptor: Bad file descriptor\n"
    );
}

#[test]
fn c_command_mapfile_u_accepts_expanded_persistent_fd() {
    let input_path = "target/rubash-cli-mapfile-fd-input.txt";
    let _ = fs::remove_file(input_path);
    fs::write(input_path, "alpha\nbeta\n").expect("write mapfile input");

    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            "exec 3<{input_path}; mapfile -u \"$((1+2))\" -t arr; \
             printf '%s:%s:%s:%s\\n' \"$?\" \"${{#arr[@]}}\" \"${{arr[0]}}\" \"${{arr[1]}}\""
        ))
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0:2:alpha:beta\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");

    let _ = fs::remove_file(input_path);
}

#[test]
fn script_file_uses_script_name_and_positional_arguments() {
    let script_path = Path::new("target").join("rubash-cli-script-args.sh");
    fs::create_dir_all("target").unwrap();
    fs::write(&script_path, "printf '%s:%s:%s\\n' \"$0\" \"$1\" \"$#\"\n").unwrap();
    let script = script_path.to_string_lossy().to_string();
    let output = rubash_command()
        .arg(&script)
        .arg("alpha")
        .arg("beta")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{script}:alpha:2\n")
    );
    let _ = fs::remove_file(script_path);
}

#[test]
fn script_file_crlf_control_flow_follows_platform_policy() {
    let script_path = Path::new("target").join("rubash-cli-crlf-control-flow.sh");
    fs::create_dir_all("target").unwrap();
    fs::write(
        &script_path,
        b"if true; then\r\n  export NIUBASH=1\r\n  printf 'crlf:%s\\n' \"$NIUBASH\"\r\nfi\r\n",
    )
    .unwrap();

    let output = rubash_command()
        .arg(&script_path)
        .output()
        .expect("run rubash");

    let _ = fs::remove_file(script_path);
    if cfg!(windows) {
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "crlf:1\n");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    } else {
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        assert_stderr_matches(
            &String::from_utf8_lossy(&output.stderr),
            r"syntax error: unexpected end of file from `if\x27",
        );
    }
}

#[test]
fn source_file_crlf_control_flow_follows_platform_policy() {
    let script_dir = Path::new("target").join("rubash-cli-crlf-source");
    let main_path = script_dir.join("main.sh");
    let lib_path = script_dir.join("lib.niu");
    fs::create_dir_all(&script_dir).unwrap();
    fs::write(
        &lib_path,
        b"if true; then\r\n  printf 'sourced-crlf\\n'\r\nfi\r\n",
    )
    .unwrap();
    fs::write(
        &main_path,
        format!(". {}\n", lib_path.to_string_lossy().replace('\\', "/")),
    )
    .unwrap();

    let output = rubash_command()
        .arg(main_path.to_string_lossy().replace('\\', "/"))
        .output()
        .expect("run rubash");

    let _ = fs::remove_file(&main_path);
    let _ = fs::remove_file(&lib_path);
    let _ = fs::remove_dir(&script_dir);
    if cfg!(windows) {
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "sourced-crlf\n");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    } else {
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        assert_stderr_matches(
            &String::from_utf8_lossy(&output.stderr),
            r"syntax error: unexpected end of file from `if\x27",
        );
    }
}

#[test]
fn script_file_accepts_shell_style_drive_path() {
    let script_path = Path::new("target").join("rubash-cli-shell-drive-path.sh");
    fs::create_dir_all("target").unwrap();
    fs::write(&script_path, "printf '%s\\n' \"$0\"\n").unwrap();
    let shell_path = shell_test_path(&std::env::current_dir().unwrap().join(&script_path));
    let output = rubash_command()
        .arg(&shell_path)
        .output()
        .expect("run rubash");

    // wt33 (#373): since the #224 $0/BASH_SOURCE path-domain work, $0 for
    // a Windows drive-path script argument is reported in the shell (/d/…)
    // domain, not the Windows (D:/…) domain of the argv spelling. GNU
    // prints $0 exactly as passed; rubash's argv spelling is a Windows
    // drive path, which its own $0 domain normalizes to /d/….
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    // Lowercase only the drive letter (same convention as bashdb_compat):
    // the rest of $0 preserves the checkout path's case verbatim. Off
    // Windows there is no drive letter; $0 is exactly the forward-slash
    // argv spelling (GNU prints $0 as passed).
    #[cfg(windows)]
    let expected = format!(
        "/{}/{}",
        shell_path[..1].to_ascii_lowercase(),
        &shell_path[3..]
    );
    #[cfg(not(windows))]
    let expected = shell_path.clone();
    assert_eq!(stdout, format!("{expected}\n"));
    let _ = fs::remove_file(script_path);
}

#[cfg(windows)]
#[test]
fn extensionless_shell_script_on_path_runs_without_external_sh() {
    let bin_dir = Path::new("target").join("rubash-cli-extensionless-bin");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script_path = bin_dir.join("tool");
    fs::write(
        &script_path,
        "#!/usr/bin/env sh\nprintf 'script:%s:%s:%s\\n' \"$0\" \"$1\" \"$#\"\n",
    )
    .unwrap();

    let output = rubash_command()
        .arg("-c")
        .arg("tool alpha beta")
        .env("PATH", bin_dir.to_string_lossy().to_string())
        .output()
        .expect("run rubash");

    let _ = fs::remove_dir_all(&bin_dir);
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // GNU findcmd.c joins a PATH-resolved word as `<path-entry>/<name>`
    // and execute_cmd.c:6252 passes that word as the script's $0; rubash
    // keeps the same join in forward-slash form (src/executor/path.rs
    // `script_zero_word`), so a Windows backslash PATH entry still yields
    // a slash-separated $0 — matching the WSL GNU baseline
    // `script:<entry>/tool:alpha:2`.
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("script:{}:alpha:2\n", shell_test_path(&script_path))
    );
}

#[test]
fn double_dash_allows_script_file_after_options() {
    let script_path = Path::new("target").join("rubash-cli-double-dash-script.sh");
    fs::create_dir_all("target").unwrap();
    fs::write(&script_path, "printf '%s:%s\\n' \"$0\" \"$1\"\n").unwrap();
    let script = script_path.to_string_lossy().to_string();
    let output = rubash_command()
        .arg("--")
        .arg(&script)
        .arg("alpha")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{script}:alpha\n")
    );
    let _ = fs::remove_file(script_path);
}

#[test]
fn posix_long_option_enables_posix_mode() {
    let output = rubash_command()
        .arg("--posix")
        .arg("-c")
        .arg("type break")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "break is a special shell builtin\n"
    );
}

#[test]
fn cli_shell_option_name_applies_before_command_string() {
    let output = rubash_command()
        .arg("-o")
        .arg("errexit")
        .arg("-c")
        .arg("[[ -o errexit ]]; echo $?")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0\n");
}

#[test]
fn cli_plus_shell_option_name_disables_previous_option() {
    let output = rubash_command()
        .arg("-e")
        .arg("+o")
        .arg("errexit")
        .arg("-c")
        .arg("[[ -o errexit ]]; echo $?")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n");
}

#[test]
fn cli_o_posix_sets_posix_mode_and_shell_option() {
    let output = rubash_command()
        .arg("-o")
        .arg("posix")
        .arg("-c")
        .arg("type break; [[ -o posix ]]; echo option:$?")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "break is a special shell builtin\noption:0\n"
    );
}

#[test]
fn invalid_cli_shell_option_fails_before_command_string() {
    let output = rubash_command()
        .arg("-o")
        .arg("no_such_shell_option")
        .arg("-c")
        .arg("echo should-not-run")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid option name"));
}

#[test]
fn profile_startup_options_are_accepted_before_command_string() {
    let output = rubash_command()
        .arg("--noprofile")
        .arg("--norc")
        .arg("-c")
        .arg("printf '%s\\n' ok")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n");
}

#[test]
fn login_startup_options_are_accepted_before_command_string() {
    let long_output = rubash_command()
        .arg("--login")
        .arg("-c")
        .arg("printf '%s\\n' long")
        .output()
        .expect("run rubash");
    let short_output = rubash_command()
        .arg("-l")
        .arg("-c")
        .arg("printf '%s\\n' short")
        .output()
        .expect("run rubash");

    assert!(long_output.status.success());
    assert_eq!(String::from_utf8_lossy(&long_output.stdout), "long\n");
    assert!(short_output.status.success());
    assert_eq!(String::from_utf8_lossy(&short_output.stdout), "short\n");
}

#[test]
#[cfg(windows)]
fn login_flag_does_not_change_windows_startup_behavior() {
    // rubash#487: the profile/rc chain is a Unix requirement (linux + macOS
    // legs). On Windows
    // -l/--login is accepted but must stay behaviorally identical to a
    // plain invocation: a HOME containing .bash_profile/.bashrc must NOT
    // be sourced, with or without the flag.
    let home = std::env::temp_dir().join("rubash-487-nowinchain");
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join(".bash_profile"), "echo PROFILE-SOURCED\n").unwrap();
    fs::write(home.join(".bashrc"), "echo RC-SOURCED\n").unwrap();

    let run = |extra: &[&str]| {
        let mut cmd = rubash_command();
        cmd.env("HOME", &home);
        cmd.args(extra);
        cmd.arg("-c").arg("printf '%s\\n' body");
        cmd.output().expect("run rubash")
    };

    for extra in [&[][..], &["-l"][..], &["--login"][..], &["-l", "-i"][..]] {
        let output = run(extra);
        assert!(output.status.success(), "args {extra:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "body\n");
        assert!(
            String::from_utf8_lossy(&output.stderr).is_empty(),
            "args {extra:?}: no startup file noise expected"
        );
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn cli_shell_flags_apply_before_command_string() {
    let output = rubash_command()
        .arg("-u")
        .arg("-c")
        .arg("printf '%s\\n' \"$-\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .contains('u'));
}

#[test]
fn cli_noexec_flag_parses_without_executing_command_string() {
    let output_path = Path::new("target").join("rubash-cli-noexec-should-not-exist.txt");
    let _ = fs::remove_file(&output_path);
    let script = format!("printf should-not-run > {}", shell_test_path(&output_path));

    let output = rubash_command()
        .arg("-n")
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!output_path.exists());
}

#[test]
fn cli_noexec_flag_parses_script_file_without_executing() {
    let script_path = Path::new("target").join("rubash-cli-noexec-script.sh");
    let output_path = Path::new("target").join("rubash-cli-noexec-script-should-not-exist.txt");
    let _ = fs::remove_file(&output_path);
    fs::write(
        &script_path,
        format!(
            "printf should-not-run > {}\n",
            shell_test_path(&output_path)
        ),
    )
    .unwrap();

    let output = rubash_command()
        .arg("-n")
        .arg(&script_path)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!output_path.exists());
    let _ = fs::remove_file(script_path);
}

fn run_noexec_script(script_name: &str, body: &str) -> (String, String, i32) {
    let script_path = Path::new("target").join(script_name);
    fs::write(&script_path, body).unwrap();
    let output = rubash_command()
        .arg("-n")
        .arg(&script_path)
        .output()
        .expect("run rubash -n");
    let _ = fs::remove_file(&script_path);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

/// GNU shell.c `-n` (noexec) still runs the reader/parser fully and only
/// skips execution: malformed compound input must produce the same syntax
/// diagnostics and exit status as a normal parse (parse.y yyerror).
#[test]
fn cli_noexec_reports_unclosed_if_eof() {
    let (stdout, stderr, code) = run_noexec_script(
        "rubash-noexec-if.sh",
        "if x; then y
",
    );
    assert_eq!(stdout, "");
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(
        stderr.contains("syntax error: unexpected end of file from `if' command on line 1"),
        "stderr: {stderr}"
    );
}

#[test]
fn cli_noexec_reports_unclosed_compound_kinds() {
    for (body, name) in [
        (
            "while x; do y
",
            "while",
        ),
        (
            "until x; do y
",
            "until",
        ),
        (
            "for x in a; do y
",
            "for",
        ),
        (
            "select x in a; do y
",
            "select",
        ),
        (
            "case x in
",
            "case",
        ),
        (
            "(echo a
", "(",
        ),
        (
            "foo() {
", "{",
        ),
    ] {
        let (_stdout, stderr, code) = run_noexec_script("rubash-noexec-compound.sh", body);
        assert_eq!(code, 2, "{body:?} stderr: {stderr}");
        assert!(
            stderr.contains(&format!(
                "syntax error: unexpected end of file from `{name}' command on line 1"
            )),
            "{body:?} stderr: {stderr}"
        );
    }
}

#[test]
fn cli_noexec_reports_mismatched_closer_with_line_echo() {
    let (stdout, stderr, code) = run_noexec_script(
        "rubash-noexec-done.sh",
        "if x; then y; done
",
    );
    assert_eq!(stdout, "");
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(
        stderr.contains("syntax error near unexpected token `done'"),
        "stderr: {stderr}"
    );
    // GNU echoes the offending input line verbatim.
    assert!(stderr.contains("`if x; then y; done'"), "stderr: {stderr}");
}

#[test]
fn cli_noexec_reports_if_grammar_offender() {
    for (body, token) in [
        (
            "if then; fi
",
            "then",
        ),
        (
            "if x; fi
",
            "fi",
        ),
    ] {
        let (_stdout, stderr, code) = run_noexec_script("rubash-noexec-ifo.sh", body);
        assert_eq!(code, 2, "{body:?} stderr: {stderr}");
        assert!(
            stderr.contains(&format!("syntax error near unexpected token `{token}'")),
            "{body:?} stderr: {stderr}"
        );
    }
}

#[test]
fn cli_noexec_keeps_heredoc_eof_warning() {
    let (stdout, stderr, code) = run_noexec_script(
        "rubash-noexec-heredoc.sh",
        "cat <<EOF
hi
",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("warning: here-document at line 1 delimited by end-of-file (wanted `EOF')"),
        "stderr: {stderr}"
    );
}

#[test]
fn cli_noexec_reports_unclosed_parameter_expansion() {
    let (_stdout, stderr, code) = run_noexec_script(
        "rubash-noexec-brace.sh",
        "echo ${x
",
    );
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(
        stderr.contains("unexpected EOF while looking for matching `}'"),
        "stderr: {stderr}"
    );
}

#[test]
fn cli_noexec_reports_trailing_pipe_eof() {
    let (_stdout, stderr, code) = run_noexec_script(
        "rubash-noexec-pipe.sh",
        "echo a |
",
    );
    assert_eq!(code, 2, "stderr: {stderr}");
    assert!(
        stderr.contains("syntax error: unexpected end of file"),
        "stderr: {stderr}"
    );
}

#[test]
fn cli_noexec_command_string_reports_syntax_error() {
    let output = rubash_command()
        .args(["-n", "-c", "if x; then y"])
        .output()
        .expect("run rubash -n -c");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("syntax error: unexpected end of file from `if' command on line 1"),
        "stderr: {stderr}"
    );
}

/// `set -n` executes the commands already parsed before the option, then
/// still parses (and reports) the malformed tail (shell.c read_command).
#[test]
fn cli_set_n_mid_script_still_reports_syntax_errors() {
    let script_path = Path::new("target").join("rubash-setn-mid.sh");
    fs::write(
        &script_path,
        "echo one
set -n
if x; then y
",
    )
    .unwrap();
    let output = rubash_command()
        .arg(&script_path)
        .output()
        .expect("run rubash");
    let _ = fs::remove_file(&script_path);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "one
"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("syntax error: unexpected end of file from `if' command on line 3"),
        "stderr: {stderr}"
    );
}

/// The same diagnostics must appear under normal execution, not only `-n`.
#[test]
fn cli_exec_mode_reports_compound_eof_diagnostic() {
    let script_path = Path::new("target").join("rubash-exec-unclosed.sh");
    fs::write(
        &script_path,
        "while x; do y
",
    )
    .unwrap();
    let output = rubash_command()
        .arg(&script_path)
        .output()
        .expect("run rubash");
    let _ = fs::remove_file(&script_path);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("syntax error: unexpected end of file from `while' command on line 1"),
        "stderr: {stderr}"
    );
}

#[test]
fn uname_builtin_yields_to_shell_function_but_command_bypasses() {
    // rubash#154: in GNU bash uname/arch are external commands, so a shell
    // function named `uname` must win over the engine builtin; `command
    // uname` bypasses functions by definition and reaches the builtin.
    let baseline = rubash_command()
        .arg("-c")
        .arg("command uname -o")
        .output()
        .expect("run rubash uname baseline");
    assert!(baseline.status.success());
    assert!(!baseline.stdout.is_empty());
    assert!(baseline.stderr.is_empty());

    let output = rubash_command()
        .arg("-c")
        .arg("uname() { echo user-fn; }; uname; command uname -o")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout,
        format!("user-fn\n{}", String::from_utf8_lossy(&baseline.stdout))
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn command_string_sets_c_shell_flag() {
    let output = rubash_command()
        .arg("-c")
        .arg("printf '%s\\n' \"$-\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .contains('c'));
}

#[test]
fn c_command_accepts_login_option_after_c_before_command_string() {
    // Hermetic HOME (the login-file chain must not leak runner-image
    // startup noise into the empty-stderr pin): the ubuntu runner image's
    // ~/.bash_profile carries a literal `\.` line — GNU consumes the
    // escape and sources silently, while the owner-ruled rubash#2919
    // contract keeps a backslash before a path-segment byte literal, so
    // the profile line now reports `\.: command not found`. The purpose
    // here is option ORDER (-c then -l then the command string), which
    // the isolated HOME measures without depending on the image's
    // profile content.
    let home = std::env::temp_dir().join("rubash-cl-order-home");
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    let output = rubash_command()
        .env("HOME", &home)
        .arg("-c")
        .arg("-l")
        .arg("printf '%s\\n' hi")
        .output()
        .expect("run rubash");
    let _ = fs::remove_dir_all(&home);

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hi\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_substitution_captures_type_t_output_without_leak() {
    let output = rubash_command()
        .arg("-c")
        .arg("A=$(type -t cat); printf 'A=[%s]\\n' \"$A\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    // The introspection value follows the #2514 ruling: on Windows the
    // #2036 S2 disclosure holds (`cat` may resolve to the product's own
    // applet file, so `type -t cat` reports `emulation`); off Windows a
    // bridge-free resolution is a genuine PATH file and GNU parity
    // applies, so `type -t cat` reports `file`. (This pin's subject is
    // the capture mechanics; the value follows the platform contract.)
    let expected = if cfg!(windows) {
        "A=[emulation]\n"
    } else {
        "A=[file]\n"
    };
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn c_command_subshell_exit_trap_output_honors_redirect() {
    let output_path = Path::new("target").join("rubash-cli-subtrap-redirect.txt");
    let _ = fs::remove_file(&output_path);
    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            "( trap 'echo T' EXIT; echo body ) > {} 2>&1; cat {}",
            shell_test_path(&output_path),
            shell_test_path(&output_path)
        ))
        .output()
        .expect("run rubash");

    let _ = fs::remove_file(&output_path);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "body\nT\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn cli_plus_shell_flags_disable_previous_flags() {
    let output = rubash_command()
        .arg("-u")
        .arg("+u")
        .arg("-c")
        .arg("printf '%s\\n' \"$-\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .contains('u'));
}

#[test]
fn cli_shopt_options_apply_before_command_string() {
    let output = rubash_command()
        .arg("-O")
        .arg("nullglob")
        .arg("-c")
        .arg("shopt -q nullglob; echo $?")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "0\n");
}

#[test]
fn cli_plus_shopt_options_disable_previous_options() {
    let output = rubash_command()
        .arg("-O")
        .arg("nullglob")
        .arg("+O")
        .arg("nullglob")
        .arg("-c")
        .arg("shopt -q nullglob; echo $?")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n");
}

#[test]
fn invalid_cli_shopt_option_fails_before_command_string() {
    let output = rubash_command()
        .arg("-O")
        .arg("no_such_shopt")
        .arg("-c")
        .arg("echo should-not-run")
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("no_such_shopt: invalid shell option name"));
}

#[test]
fn c_command_set_o_invalid_name_returns_usage_status() {
    let output = rubash_command()
        .arg("-c")
        .arg("set -o no_such; printf 'status:%s\\n' \"$?\"")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:2\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid option name"));
}

#[test]
fn oversized_continue_targets_outermost_active_loop() {
    let output = rubash_command()
        .arg("-c")
        .arg("for v in a b c; do echo A:$v; continue 666; done; echo OK")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "A:a\nA:b\nA:c\nOK\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn subshell_break_does_not_escape_parent_loop() {
    let output = rubash_command()
        .arg("-c")
        .arg("for v in a b c; do echo A:$v; (echo B; break; echo C); echo D; done; echo status:$?")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "A:a\nB\nC\nD\nA:b\nB\nC\nD\nA:c\nB\nC\nD\nstatus:0\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr)
            .matches("break: only meaningful")
            .count(),
        3
    );
}

#[test]
fn command_substitution_break_uses_subshell_loop_context() {
    let output = rubash_command()
        .arg("-c")
        .arg("for v in a b; do out=$(echo B; break; echo C); printf '%s:%s\\n' \"$v\" \"$out\"; done")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    // GNU (subst.c command_substitute -> parse_and_execute in a fork that
    // inherits loop_level; builtins/break.def check_loop_level): `break`
    // inside the substitution is meaningful — it ends the substitution's
    // own list silently, so `echo C` never runs and no diagnostic prints
    // (rubash#1065; verified against GNU bash 5.3.20).
    assert_eq!(String::from_utf8_lossy(&output.stdout), "a:B\nb:B\n");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr)
            .matches("break: only meaningful")
            .count(),
        0
    );
}

// GNU subst.c string_list_pos_params over arrayfunc.c array_keys: the
// ${!arr[@]}/${!arr[*]} key list joins with IFS[0] when the word is an
// unquoted command word (the joined string then field-splits normally),
// takes the dollar_at space-join inside double quotes and on assignment
// RHS (PF_ASSIGNRHS), and `*` always uses the IFS[0] join.
#[test]
fn assoc_key_list_at_unquoted_joins_with_ifs_first_char_then_splits() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=:; declare -A A; A[c]=1; A[\"a b\"]=2; set -- ${!A[@]}; echo $#")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "2");
}

#[test]
fn assoc_key_list_star_unquoted_joins_with_ifs_first_char_then_splits() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=:; declare -A A; A[c]=1; A[\"a b\"]=2; set -- ${!A[*]}; echo $#")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "2");
}

#[test]
fn assoc_key_list_at_double_quoted_stays_space_joined() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=:; declare -A A; A[c]=1; A[\"a b\"]=2; echo \"[${!A[@]}]\"")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[c a b]");
}

#[test]
fn assoc_key_list_star_double_quoted_joins_with_ifs_first_char() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=:; declare -A A; A[c]=1; A[\"a b\"]=2; echo \"[${!A[*]}]\"")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[c:a b]");
}

#[test]
fn assoc_key_list_at_assignment_rhs_stays_space_joined() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=:; declare -A A; A[c]=1; A[\"a b\"]=2; x=${!A[@]}; echo [$x]")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[c a b]");
}

#[test]
fn assoc_key_list_star_assignment_rhs_joins_with_ifs_first_char() {
    let output = rubash_command()
        .arg("-c")
        .arg("IFS=:; declare -A A; A[c]=1; A[\"a b\"]=2; x=${!A[*]}; echo \"[$x]\"")
        .output()
        .expect("run rubash");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[c:a b]");
}

#[cfg(windows)]
fn tilde_user_passwd_fixture_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rubash-cli-tilde-user-{tag}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(root.join("etc")).expect("create fixture etc");
    std::fs::write(
        root.join("etc").join("passwd"),
        "root:x:0:0:root:/root:/bin/bash\nniu:x:1000:1000::/c/Users/niu-home:/bin/rubash\n",
    )
    .expect("write fixture passwd");
    root
}

#[test]
#[cfg(windows)]
fn tilde_user_expands_passwd_home_via_rubash_root() {
    let root = tilde_user_passwd_fixture_root("word");
    let output = rubash_command()
        .env("RUBASH_ROOT", &root)
        .arg("-c")
        .arg("echo ~niu; echo ~niu/docs; echo ~missinguser; echo ~missinguser/x")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(root);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "/c/Users/niu-home\n/c/Users/niu-home/docs\n~missinguser\n~missinguser/x\n"
    );
}

#[test]
#[cfg(windows)]
fn tilde_user_assignment_value_expands_and_missing_stays_literal() {
    let root = tilde_user_passwd_fixture_root("assign");
    let output = rubash_command()
        .env("RUBASH_ROOT", &root)
        .arg("-c")
        .arg("A=~niu/bin; B=bin:~niu/tools; C=~missing/x; echo \"$A|$B|$C\"")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(root);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "/c/Users/niu-home/bin|bin:/c/Users/niu-home/tools|~missing/x\n"
    );
}

#[test]
#[cfg(windows)]
fn tilde_user_colon_terminated_word_glues_verbatim() {
    let root = tilde_user_passwd_fixture_root("colon");
    let output = rubash_command()
        .env("RUBASH_ROOT", &root)
        .arg("-c")
        .arg("echo ~niu:sub; echo ~niu:~niu2")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(root);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "/c/Users/niu-home:sub\n/c/Users/niu-home:~niu2\n"
    );
}

#[test]
#[cfg(unix)]
fn tilde_user_expands_system_passwd_home_on_unix() {
    let mut buffer = vec![0u8; 16384];
    let (username, home) = loop {
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result = std::ptr::null_mut();
        let status = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &mut entry,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            )
        };
        if status == libc::ERANGE {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        assert_eq!(status, 0, "system passwd lookup failed");
        assert!(!result.is_null(), "current uid has no passwd entry");
        break unsafe {
            (
                std::ffi::CStr::from_ptr(entry.pw_name)
                    .to_str()
                    .unwrap()
                    .to_owned(),
                std::ffi::CStr::from_ptr(entry.pw_dir)
                    .to_str()
                    .unwrap()
                    .to_owned(),
            )
        };
    };
    let missing = format!("rubash-no-user-{}", std::process::id());
    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            "printf '%s\\n' ~{username} ~{username}/docs ~{missing}; \
             assigned_home=~{username}/bin; colon_home=bin:~{username}/tools; missing_home=~{missing}/x; \
             printf '%s\\n' \"$assigned_home|$colon_home|$missing_home\"; printf '%s\\n' ~{username}:sub ~{username}:~{missing}"
        ))
        .output()
        .expect("run Unix passwd tilde probe");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{home}\n{home}/docs\n~{missing}\n{home}/bin|bin:{home}/tools|~{missing}/x\n{home}:sub\n{home}:~{missing}\n")
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn shopt_expand_once_names_share_one_flag() {
    let script = "shopt -s assoc_expand_once; \
shopt array_expand_once assoc_expand_once; \
shopt -u array_expand_once; \
shopt assoc_expand_once array_expand_once; \
echo \"[$BASHOPTS]\"";
    let output = rubash_command()
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "array_expand_once   	on");
    assert_eq!(lines[1], "assoc_expand_once   	on");
    assert_eq!(lines[2], "assoc_expand_once   	off");
    assert_eq!(lines[3], "array_expand_once   	off");
    // BASHOPTS carries neither expand_once name while the shared flag is
    // off (the remaining entries are the default-enabled options).
    assert!(!lines[4]
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(':')
        .any(|name| name == "assoc_expand_once" || name == "array_expand_once"));
}

#[test]
fn this_sh_child_script_runs_history_expansion() {
    // GNU bashhist.c pre_process_line: a fresh `bash script` child expands
    // history per input line before parsing, so an in-process ${THIS_SH}
    // child must take the same grouped reader path as the file-script
    // entry point. Verified against GNU bash 5.3.0 output.
    let dir = std::env::temp_dir().join(format!("rubash-thissh-hist-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    let child = dir.join("child.sub");
    std::fs::write(
        &child,
        "set -o history\nset -o histexpand\necho a\necho $(echo !!)\necho \"!!\" \"$(echo !!)\"\n",
    )
    .expect("write child script");
    let parent = dir.join("parent.sh");
    std::fs::write(
        &parent,
        format!("${{THIS_SH}} {}\n", shell_test_path(&child)),
    )
    .expect("write parent script");

    let output = rubash_command().arg(&parent).output().expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "a\necho a\necho echo a echo echo a\n"
    );
}

#[test]
fn kill_zero_reports_dead_background_child_after_kill() {
    // GNU kill -0 is a real liveness probe: after `kill -9 $pid` the probe
    // must fail with "No such process" (kill.def -> kill(2) ESRCH), even
    // though the Windows process object lingers until the shell reaps it.
    // Regression: the tracked-background-kill fast path answered kill -0
    // unconditionally with status 0 for any pid in the job table.
    let script = "sleep 30 & pid=$!\n\
                  kill -0 $pid; test $? -eq 0 || exit 10\n\
                  kill -9 $pid\n\
                  sleep 0.4\n\
                  if kill -0 $pid 2>/dev/null; then exit 20; fi\n\
                  kill -0 $pid 2>&1 | grep -q 'No such process' || exit 30\n\
                  wait $pid 2>/dev/null\n\
                  test $? -eq 137 || exit 40\n\
                  echo done\n";
    let output = rubash_command()
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "done\n",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn kill_zero_and_terminate_foreign_windows_process() {
    // kill must reach processes that are NOT rubash children (a GUI app such
    // as Task Manager): OpenProcess over the Win32 pid space, not the job
    // table. The foreign process is a hidden `cmd /C ping` spawned through
    // PowerShell Start-Process: no console window pops, it is detached from
    // this test (a sibling of rubash under test, not its child), and it
    // survives long enough for the probe. notepad is NOT usable here — it
    // exits instantly on machines where Notepad is a store-app alias.
    if cfg!(not(windows)) {
        return;
    }
    let pid_out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "$p = Start-Process 'C:\\Windows\\System32\\cmd.exe' \
             -ArgumentList '/C ping -n 30 127.0.0.1 >nul' \
             -WindowStyle Hidden -PassThru; \
             Start-Sleep -Milliseconds 1000; \
             if (Get-Process -Id $p.Id -ErrorAction SilentlyContinue) { [int]$p.Id } else { 'EXITED' }",
        ])
        .output()
        .expect("spawn foreign process via powershell");
    let stdout_raw = String::from_utf8_lossy(&pid_out.stdout).trim().to_string();
    if stdout_raw == "EXITED" || stdout_raw.is_empty() {
        // Locked-down CI host: nothing to assert.
        return;
    }
    let pid: u32 = stdout_raw.parse().expect("foreign pid");
    assert_ne!(pid, 0);

    let output = rubash_command()
        .arg("-c")
        .arg(format!(
            "kill -0 {pid} && kill {pid} && sleep 0.5 && if kill -0 {pid} 2>/dev/null; then echo STILL-ALIVE; else echo DEAD; fi"
        ))
        .output()
        .expect("run rubash");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout,
        "DEAD\n",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Idempotent cleanup in case the kill above failed the assert early.
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .output();
}

#[test]
fn kill_missing_pid_reports_no_such_process() {
    let output = rubash_command()
        .arg("-c")
        .arg("kill -0 2147483000 2>&1; printf 'status:%s\n' \"$?\"")
        .output()
        .expect("run rubash");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("No such process"), "stdout: {stdout}");
    assert!(stdout.contains("status:1"), "stdout: {stdout}");
}

#[test]
fn comsub_quoted_glob_star_stays_quoted_rubash_121() {
    // rubash#121: a fully-quoted word is correct standalone, but inside $()
    // the inner quoted '*' lost its pathname-expansion suppression and
    // expanded (a.py b.py). GNU parse.y xparse_dolparen: a '"' inside a
    // double-quoted $(...) body does NOT close the outer quote; the comsub
    // body is skipped wholesale by pathname_patterns_in_word (ffc5afe3).
    let script = "mkdir -p target/issue121d && cd target/issue121d && touch a.py b.py\n\
                  printf 'A:%s\n' \"$(printf '%s\n' \"*\")\"\n\
                  printf 'B:%s\n' \"$(printf '%s\n' '*')\"\n\
                  printf 'C:%s\n' \"$(printf '%s' '*')\"\n";
    let output = rubash_command()
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "A:*\nB:*\nC:*\n",
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success());
}

#[test]
fn version_appends_build_metadata_after_the_gnu_block_rubash_488() {
    // rubash#488: `--version` keeps the GNU block byte-identical (the
    // rubash#154 MSYS persona banner plus the rubash#240 license block are
    // ecosystem gates) and appends the build fingerprint — and on Windows
    // the persona note — strictly after it. --version has a single print
    // site, so a piped capture sees the same lines a terminal does.
    let output = rubash_command()
        .arg("--version")
        .output()
        .expect("run rubash --version");
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        lines[0].starts_with("GNU bash, version 5.3.20(1)-release ("),
        "GNU banner line 1 changed: {:?}",
        lines[0]
    );
    assert_eq!(
        lines[1],
        "Copyright (C) 2025 Free Software Foundation, Inc."
    );
    assert_eq!(
        lines[2],
        "License GPLv3+: GNU GPL version 3 or later <http://gnu.org/licenses/gpl.html>"
    );
    assert_eq!(lines[3], "");
    assert_eq!(
        lines[4],
        "This is free software; you are free to change and redistribute it."
    );
    assert_eq!(
        lines[5],
        "There is NO WARRANTY, to the extent permitted by law."
    );

    // `build: <git-hash> (<profile>)`: a short hex hash (or "unknown" when
    // the build ran without git) plus the cargo profile the binary carries.
    let build_line = lines
        .get(6)
        .unwrap_or_else(|| panic!("missing build line after the GNU block: {stdout:?}"));
    let rest = build_line
        .strip_prefix("build: ")
        .unwrap_or_else(|| panic!("not a `build:` line: {build_line:?}"));
    let (hash, profile) = rest
        .split_once(" (")
        .unwrap_or_else(|| panic!("missing (<profile>) suffix: {build_line:?}"));
    let profile = profile.strip_suffix(')').unwrap_or(profile);
    let hash_ok =
        hash == "unknown" || (hash.len() >= 7 && hash.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert!(hash_ok, "unexpected build hash {hash:?} in {build_line:?}");
    let expected_profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    assert_eq!(profile, expected_profile, "build line: {build_line:?}");

    // Windows binaries carry the persona note; non-Windows stay clean.
    if cfg!(windows) {
        assert_eq!(lines.len(), 8, "full --version output: {stdout:?}");
        let note = lines[7];
        assert!(note.starts_with("note: "), "note shape: {note:?}");
        assert!(note.contains("native Windows build"), "{note:?}");
        assert!(note.contains("without an MSYS runtime"), "{note:?}");
        assert!(note.contains("compatibility persona"), "{note:?}");
        assert!(note.contains("README.md, Identity and"), "{note:?}");
    } else {
        assert_eq!(lines.len(), 7, "full --version output: {stdout:?}");
    }
}

#[test]
fn trailing_shopt_in_flag_cluster_consumes_one_operand() {
    for (cluster, command) in [
        ("-euO", "shopt -q extglob && echo yes"),
        ("+xO", "shopt -q extglob || echo yes"),
    ] {
        let out = rubash_command()
            .args([cluster, "extglob", "-c", command])
            .output()
            .expect("run rubash");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"yes\n");
        assert!(out.stderr.is_empty());
    }
    let out = rubash_command()
        .args(["-xO", "-c", "echo no"])
        .output()
        .expect("run rubash");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(out
        .stderr
        .ends_with(b"line 0: -c: invalid shell option name\n"));
}
