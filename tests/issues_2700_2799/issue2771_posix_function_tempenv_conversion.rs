//! rubash#2771 — POSIX-mode in-function kept-tempenv conversion is
//! unwired (split from rubash#2720). The shadowing predicate
//! correctly makes a kept temporary-environment binding win over
//! the dynamic provider in POSIX mode too, but the follow-on
//! CONVERSION GNU performs for a kept tempenv binding inside a
//! function under POSIX mode is not wired — the value lands as a
//! plain static cell instead of becoming the real dynamic bind.
//!
//! GNU ground (bash 5.3.20 oracle, script-file probes): in POSIX
//! mode, a tempenv assignment preceding a special builtin persists
//! after the builtin (POSIX 2.9.1) — inside a function too — and
//! the persistence merge rebinds through the underlying variable
//! (variables.c merge_temporary_env -> bind_variable), so for a
//! hook-carrying dynamic name the assignment hook runs on the kept
//! value: `SECONDS=100 :` leaves $SECONDS ticking from 100 (the
//! offset hook), `RANDOM=7 :` leaves the generator seeded (reads
//! draw, they do not read back "7"). The converted bind lands on
//! the global dynamic cell: it is still in force after the
//! function returns. In rubash the POSIX in-function merge arm in
//! src/executor/command_dispatch.rs never calls the converter
//! (Executor::convert_kept_tempenv_dynamic_binds) that the other
//! keep arms call — and the fail-first run for this pin measured
//! the top-level `:` keep unconverted as well (100 -> 100), so the
//! observable surface is the special-builtin keep generally, with
//! the in-function arm its code-located core. Expectations are
//! the literal oracle outputs.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RUBASH: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue2771-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_script(dir: &Path, script: &str) -> (String, String) {
    fs::write(dir.join("probe.sh"), script).expect("write probe script");
    let output = Command::new(RUBASH)
        .current_dir(dir)
        .arg("probe.sh")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn parse_tick_pair(tag: &str, line: &str, prefix: &str) -> (i64, i64) {
    let body = line
        .strip_prefix(prefix)
        .unwrap_or_else(|| panic!("{tag}: expected prefix {prefix:?} in {line:?}"));
    let (before, after) = body
        .split_once(" -> ")
        .unwrap_or_else(|| panic!("{tag}: expected ' -> ' in {line:?}"));
    (
        before
            .parse::<i64>()
            .unwrap_or_else(|e| panic!("{tag}: bad before {before:?}: {e}")),
        after
            .parse::<i64>()
            .unwrap_or_else(|e| panic!("{tag}: bad after {after:?}: {e}")),
    )
}

/// The defect in one chain: the kept SECONDS bind inside the
/// function reads back as the assigned base, a nested call sees the
/// same live value, and one second later it has TICKED — the
/// offset hook ran on the kept value. An unconverted plain cell
/// would read 100 at every step.
#[test]
fn issue2771_posix_in_function_seconds_converts_and_ticks() {
    let dir = scratch("seconds-chain");
    let (stdout, stderr) = run_script(
        &dir,
        "set -o posix\ng() { echo \"in-g: $SECONDS\"; }\nf() { SECONDS=100 :; echo \"in-f: $SECONDS\"; g; sleep 1; echo \"in-f2: $SECONDS\"; }\nf\n",
    );
    assert_eq!(stderr, "", "seconds-chain: stderr");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "seconds-chain: stdout {stdout:?}");
    let in_f: i64 = lines[0]
        .strip_prefix("in-f: ")
        .expect("in-f line")
        .parse()
        .expect("in-f int");
    let in_g: i64 = lines[1]
        .strip_prefix("in-g: ")
        .expect("in-g line")
        .parse()
        .expect("in-g int");
    let in_f2: i64 = lines[2]
        .strip_prefix("in-f2: ")
        .expect("in-f2 line")
        .parse()
        .expect("in-f2 int");
    assert!(
        (100..=101).contains(&in_f),
        "seconds-chain: in-f expected 100..=101, got {in_f} ({stdout:?})"
    );
    assert!(
        (in_f..=in_f + 1).contains(&in_g),
        "seconds-chain: in-g expected {in_f}..={}, got {in_g} ({stdout:?})",
        in_f + 1
    );
    assert!(
        in_f2 > in_f && in_f2 <= in_f + 3,
        "seconds-chain: SECONDS must tick after sleep 1 ({in_f} -> {in_f2}, stdout: {stdout:?})"
    );
}

/// The converted bind is the global dynamic cell, not a frame
/// cell: after the function returns, the top level still reads the
/// converted clock (100 at bind time, ticked after a further second).
#[test]
fn issue2771_posix_in_function_conversion_reaches_global_cell() {
    let dir = scratch("seconds-global");
    let (stdout, stderr) = run_script(
        &dir,
        "set -o posix\nf() { SECONDS=100 :; }\nf\nsleep 1\necho \"top-after: $SECONDS\"\n",
    );
    assert_eq!(stderr, "", "seconds-global: stderr");
    let value: i64 = stdout
        .trim()
        .strip_prefix("top-after: ")
        .unwrap_or_else(|| panic!("seconds-global: unexpected stdout {stdout:?}"))
        .parse()
        .expect("top-after int");
    assert!(
        (101..=103).contains(&value),
        "seconds-global: SECONDS must tick past 100 after sleep 1, got {value} ({stdout:?})"
    );
}

/// RANDOM: after the kept bind converts, reads DRAW from the seed
/// — two consecutive reads differ and neither is the raw assigned
/// value. (The numeric sequence is the shell's own PRNG and is not
/// compared against GNU's; the converted-vs-plain distinction is
/// the property under test. An unconverted cell reads "7,7".)
#[test]
fn issue2771_posix_in_function_random_converts_to_draws() {
    let dir = scratch("random-draws");
    let (out, stderr) = run_script(
        &dir,
        "set -o posix\nf() { RANDOM=7 :; echo \"draws: $RANDOM,$RANDOM\"; }\nf\n",
    );
    assert_eq!(stderr, "", "stderr");
    let draws: Vec<&str> = out
        .trim()
        .strip_prefix("draws: ")
        .expect("draws line")
        .split(',')
        .collect();
    assert_eq!(draws.len(), 2, "two draws: {out}");
    assert_ne!(
        draws[0], "7",
        "first read must draw, not read the plain cell: {out}"
    );
    assert_ne!(
        draws[1], "7",
        "second read must draw, not read the plain cell: {out}"
    );
    assert_ne!(
        draws[0], draws[1],
        "consecutive reads of a seeded generator must differ: {out}"
    );
}

/// The same kept conversion at TOP level in POSIX mode. This cell
/// was designed as a control (the top-level arm does call the
/// converter), but the fail-first run measured it RED on the base:
/// the value is kept yet never converted (`top: 100 -> 100`). It
/// is retained as a GNU-parity cell and as scope evidence — the
/// fix must establish whether the top-level special-builtin keep
/// shares the in-function arm's missing call or is a sibling gap
/// in the keep routing.
#[test]
fn issue2771_posix_top_level_kept_seconds_ticks() {
    let dir = scratch("top-level-control");
    let (stdout, stderr) = run_script(
        &dir,
        "set -o posix\nSECONDS=100 :\ns=$SECONDS; sleep 1; echo \"top: $s -> $SECONDS\"\n",
    );
    assert_eq!(stderr, "", "top-level-control: stderr");
    let (before, after) = parse_tick_pair("top-level-control", stdout.trim(), "top: ");
    assert!(
        (100..=101).contains(&before),
        "top-level-control: expected initial 100..=101, got {before} ({stdout:?})"
    );
    assert!(
        after > before && after <= before + 3,
        "top-level-control: SECONDS must tick after sleep 1 ({before} -> {after}, stdout: {stdout:?})"
    );
}

/// Control: in DEFAULT mode nothing is kept, in a function or
/// anywhere else — the tempenv window closes with the builtin and
/// $SECONDS is the shell's own clock (0 at start, ticked after the
/// sleep). The fix must not let the conversion leak into the
/// default-mode path.
#[test]
fn issue2771_default_mode_keeps_nothing() {
    let dir = scratch("default-control");
    let (stdout, stderr) = run_script(
        &dir,
        "f() { SECONDS=100 :; s=$SECONDS; sleep 1; echo \"in-f: $s -> $SECONDS\"; }\nf\n",
    );
    assert_eq!(stderr, "", "default-control: stderr");
    let (before, after) = parse_tick_pair("default-control", stdout.trim(), "in-f: ");
    assert!(
        (0..=2).contains(&before),
        "default-control: expected shell clock near 0, got {before} ({stdout:?})"
    );
    assert!(
        after > before && after <= before + 3,
        "default-control: SECONDS must tick after sleep 1 ({before} -> {after}, stdout: {stdout:?})"
    );
}
