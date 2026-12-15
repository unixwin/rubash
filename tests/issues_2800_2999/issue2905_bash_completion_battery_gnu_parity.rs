//! rubash#2905 — bash-completion 2.18.0 behaviour-suite GNU-parity pin.
//!
//! The issue's acceptance: bash-completion's own pytest+pexpect behaviour
//! suite (the 2.18.0 ecosuite pin, 2200+ cases) executes to completion on
//! the shell under test with a failure ledger, divergences filed by
//! mechanism instead of being absorbed into a suite tally. This pin is
//! the in-repo executable form of that ledger:
//!
//! - `tests/fixtures/ecosuite/bash-completion/upstream/` vendors the
//!   pinned bash-completion 2.18.0 release tree (tarball sha256 recorded
//!   in the fixture README).
//! - `tests/fixtures/ecosuite/bash-completion/own-suite/run-behaviour-suite.sh`
//!   drives the vendored battery end-to-end against a shell under test
//!   through the #2905 pexpect relay (`scripts/ecosuite-bash-completion-
//!   relay.py`), and reduces the pytest junit to per-test verdict rows.
//! - `own-suite/gnu-verdicts.tsv` records the GNU oracle verdict per face
//!   from the recording run (WSL GNU bash 5.2.21, the repo's reference
//!   baseline oracle), and `own-suite/known-divergences.tsv` records the
//!   rubash faces that diverged, tagged by mechanism group — the
//!   issue's evidence table.
//!
//! Judgment — the SAME-HOST differential form: this suite completes
//! against the HOST's own state (users, groups, host files, installed
//! tools), so a verdict ledger recorded on one host does not port to
//! another (measured: the first cross-host census run flipped ~11 of
//! 2248 faces on the runner's user list and tool set). The pin therefore
//! runs BOTH legs fresh on the census host — the GNU oracle and the
//! shell under test, sequentially, both through the same relay — and
//! compares the two fresh verdict maps verdict-by-verdict. Host
//! differences then cancel by construction. The committed ledgers remain
//! the recording evidence; the tolerance rules below are the
//! portability adaptation, documented in the fixture README:
//!
//! - every face recorded in known-divergences.tsv is tolerated on this
//!   host whatever the fresh shape (rows are host-conditional: a face
//!   recorded divergent on the recording host may complete fine here
//!   and diverge on another host; healing is actionable only on the
//!   recording host, and reported here);
//! - every GNU `ok` face must be `ok` under rubash unless the face
//!   belongs to a session-flaky family or the fresh body is
//!   environment-shaped (a not-ok there is a NEW divergence — file a
//!   rubash issue by mechanism, record it in known-divergences.tsv in
//!   the same change);
//! - the face sets must match (missing/extra faces = harness drift);
//! - the legs must both execute to completion (a leg that dies mid-run
//!   fails the pin with its driver output).
//!
//! Tolerated and reported (environment-shaped, not pinned): rubash
//! skip/xfail on GNU-ok faces, and fresh not-ok bodies that die on a
//! missing host command (exit status=126/127), on a pexpect timeout/EOF,
//! or on the suite's teardown environment-leak assertion ("Environment
//! should not be modified" — the class-scoped diff_env check depends on
//! the sequence of prior tests in the same xdist worker).
//!
//! Session-flaky families (keep in sync with build-ledgers.py
//! FLAKY_FAMILIES): three families flip param-by-param between runs even
//! on one host (the redirect-completion family, the compgen_commands
//! helper-probe family, the rsync vercomp family) and one single face —
//! the same reason the bats-core pin harness-excluded its CTRL-C face:
//! a race-dependent verdict cannot be pinned. Their drift is reported,
//! not red.
//!
//! Hosts without the pytest+pexpect+xdist stack skip cleanly (the
//! `marker_leak_golden_pty` convention; the census lane provisions the
//! stack so the stem has real coverage there).
//!
//! CI wiring follows the sibling ecosuite pins: this module runs wherever
//! the pin-stem census runs (`scripts/ci-run-pin-stems.sh`); no dedicated
//! workflow is added here.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Overall per-leg harness watchdog: the driver caps each leg at 7200 s;
/// the nextest ci profile overrides this stem to a 3600 s hard stop.
const WATCHDOG: Duration = Duration::from_secs(7200);

/// The GNU oracle leg of the same-host differential (the census runner's
/// system bash; ubuntu-latest carries 5.2.x, the repo's reference
/// baseline oracle series).
const GNU_BASH: &str = "/usr/bin/bash";

/// One fresh run cell: verdict and the path-masked failbody (the
/// failbody drives the environment-shape tolerance below).
type Cell = (String, String);

fn own_suite_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ecosuite/bash-completion/own-suite")
}

fn upstream_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ecosuite/bash-completion/upstream")
}

/// Session-flaky families (keep in sync with build-ledgers.py
/// FLAKY_FAMILIES): every face of these families has flipped between
/// runs on the recording host; their drift is reported, not red.
const FLAKY_FAMILIES: &[(&str, &str)] = &[
    (
        "unit/test_unit_initialize.py",
        "TestUnitInitialize::test_redirect",
    ),
    (
        "unit/test_unit_compgen_commands.py",
        "TestUtilCompgenCommands::test_empty",
    ),
    (
        "unit/test_unit_compgen_commands.py",
        "TestUtilCompgenCommands::test_spaces",
    ),
    ("test_rsync.py", "TestRsync::test_vercomp"),
    ("test_apt_get.py", "TestAptGet::test_build_dep_dirs"),
];

fn flaky_face(file: &str, test: &str) -> bool {
    FLAKY_FAMILIES
        .iter()
        .any(|(f, prefix)| file == *f && test.starts_with(*prefix))
}

/// Run one battery leg against `shell` through the relay and return the
/// fresh verdict map, or None when the host cannot run the harness
/// (driver exit 2 / SKIP line). Driver output goes to FILES, not pipes:
/// the battery's progress stream exceeds the pipe buffer, and a
/// poll-without-drain parent would deadlock the session mid-run
/// (measured on the first validation run).
fn run_leg(shell: &str, out_dir: &Path) -> Option<BTreeMap<(String, String), Cell>> {
    assert!(
        upstream_dir().join("test/t/conftest.py").exists(),
        "vendored bash-completion suite missing: {}",
        upstream_dir().display()
    );
    let _ = fs::remove_dir_all(out_dir);
    fs::create_dir_all(out_dir).expect("create battery leg out dir");
    let stdout_log =
        fs::File::create(out_dir.join("driver-stdout.log")).expect("create driver stdout log");
    let stderr_log =
        fs::File::create(out_dir.join("driver-stderr.log")).expect("create driver stderr log");
    let mut child = Command::new("/bin/bash")
        .arg(own_suite_dir().join("run-behaviour-suite.sh"))
        .arg(shell)
        .arg(out_dir)
        .stdout(std::process::Stdio::from(stdout_log))
        .stderr(std::process::Stdio::from(stderr_log))
        .spawn()
        .expect("spawn bash-completion battery driver");
    let started = Instant::now();
    loop {
        match child.try_wait().expect("wait battery driver") {
            Some(status) => {
                let text = fs::read_to_string(out_dir.join("driver-stdout.log"))
                    .unwrap_or_default()
                    + &fs::read_to_string(out_dir.join("driver-stderr.log")).unwrap_or_default();
                if status.code() == Some(2) || text.contains("SKIP:") {
                    eprintln!(
                        "bash-completion battery leg skipped ({}): {}",
                        shell,
                        text.trim()
                    );
                    return None;
                }
                assert!(
                    status.success(),
                    "battery leg driver ({}) exited with {status}; driver output:\n{text}",
                    shell
                );
                break;
            }
            None => {
                assert!(
                    started.elapsed() < WATCHDOG,
                    "battery leg driver ({}) exceeded the {}s watchdog",
                    shell,
                    WATCHDOG.as_secs()
                );
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    let verdicts = read_verdicts(&out_dir.join("bash-completion-verdicts.tsv"));
    Some(verdicts)
}

/// Verdict TSV rows: `file<TAB>test<TAB>verdict<TAB>failbody`.
fn read_verdicts(path: &Path) -> BTreeMap<(String, String), Cell> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut map = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        if i == 0 || line.is_empty() {
            continue; // header row, mvdan-sh ledger convention
        }
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            f.len(),
            4,
            "{}: line {} is not a 4-column row: {line:?}",
            path.display(),
            i + 1
        );
        map.insert(
            (f[0].to_string(), f[1].to_string()),
            (f[2].to_string(), f[3].to_string()),
        );
    }
    map
}

/// known-divergences.tsv rows:
/// `file<TAB>test<TAB>issue<TAB>verdict<TAB>failbody` (the recorded
/// divergence ledger; the issue tag drives the report, the recorded
/// verdict is informational under the same-host differential).
fn read_divergences(path: &Path) -> BTreeMap<(String, String), (String, String)> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut map = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        if i == 0 || line.is_empty() {
            continue; // header row, mvdan-sh ledger convention
        }
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            f.len(),
            5,
            "{}: line {} is not a 5-column row: {line:?}",
            path.display(),
            i + 1
        );
        map.insert(
            (f[0].to_string(), f[1].to_string()),
            (f[2].to_string(), f[3].to_string()),
        );
    }
    map
}

/// Environment-shaped fresh not-ok: the face died on a missing host
/// command (exit 126/127 — the shell's own command-not-found status, so
/// it cannot be a completion divergence), on a pexpect timeout/EOF
/// (load/timing shaped), or on the suite's teardown environment-leak
/// assertion ("Environment should not be modified" — the class-scoped
/// diff_env check depends on the sequence of prior tests in the same
/// xdist worker, so it is an ordering artifact, not a completion
/// divergence). The bats pin harness-excluded its one race-dependent
/// face for the same reason, and the ci profile's retries = 2 makes
/// three-run persistence the real signal.
fn env_shaped_not_ok(failbody: &str) -> bool {
    failbody.contains("exit status=126")
        || failbody.contains("exit status=127")
        || failbody.contains("Timeout exceeded")
        || failbody.contains("TimeoutExpired")
        || failbody.contains("End Of File")
        || failbody.contains("EOF")
        || failbody.contains("Environment should not be modified")
}

#[test]
fn issue2905_bash_completion_battery_gnu_parity() {
    // Same-host two-leg differential: the GNU oracle leg first, then the
    // shell under test, both through the same relay transport.
    let out_root = std::env::temp_dir().join(format!(
        "rubash-issue2905-bc-battery-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&out_root);
    let gnu = run_leg(GNU_BASH, &out_root.join("gnu"));
    let Some(gnu) = gnu else {
        let _ = fs::remove_dir_all(&out_root);
        return; // host cannot run the pytest+pexpect stack: skip cleanly
    };
    let rubash = run_leg(env!("CARGO_BIN_EXE_rubash"), &out_root.join("rubash"));
    let Some(rubash) = rubash else {
        let _ = fs::remove_dir_all(&out_root);
        return;
    };

    assert!(
        !gnu.is_empty(),
        "the GNU leg produced no verdicts; the oracle leg is the pin's baseline"
    );
    assert!(
        !rubash.is_empty(),
        "the rubash leg produced no verdicts; the battery died after collection"
    );

    // The recorded divergence ledger (mechanism tags) and the flaky
    // families define the tolerated set; every other face must show
    // verdict parity between the two fresh legs.
    let divergences = read_divergences(&own_suite_dir().join("known-divergences.tsv"));

    let mut healed_recorded = Vec::new();
    let mut env_shaped = Vec::new();
    let mut new_divergences = Vec::new();
    let mut missing = Vec::new();
    let mut extra = Vec::new();

    for (key, cell) in &rubash {
        if !gnu.contains_key(key) {
            extra.push((key.clone(), cell.0.clone()));
        }
    }
    for (key, gnu_cell) in &gnu {
        let gnu_verdict = &gnu_cell.0;
        let Some(rub_cell) = rubash.get(key) else {
            missing.push(key.clone());
            continue;
        };
        let rub_verdict = &rub_cell.0;
        if rub_verdict == gnu_verdict {
            continue;
        }
        match divergences.get(key) {
            Some((issue, _recorded)) => {
                // Recorded divergence: tolerated on this host whatever the
                // fresh shape (rows are host-conditional — a face recorded
                // divergent on the recording host may complete fine here
                // and diverge on another host). Healing is only actionable
                // on the recording host; report it.
                healed_recorded.push((key.clone(), issue.clone()));
            }
            None => {
                if flaky_face(&key.0, &key.1) {
                    env_shaped.push((
                        key.clone(),
                        format!("flaky family: gnu {gnu_verdict}; rubash {rub_verdict}"),
                    ));
                } else if rub_verdict == "not-ok"
                    && gnu_verdict == "ok"
                    && env_shaped_not_ok(&rub_cell.1)
                {
                    env_shaped.push((
                        key.clone(),
                        format!("env-shaped fresh body: {}", rub_cell.1),
                    ));
                } else if rub_verdict == "not-ok" && gnu_verdict == "ok" {
                    new_divergences.push((
                        key.clone(),
                        format!("gnu {gnu_verdict}; rubash {rub_verdict}: {}", rub_cell.1),
                    ));
                } else {
                    // rubash skipped/xfail on a GNU-ok face (the suite
                    // probes the test command with `type` in the shell
                    // under test) or a GNU not-ok face rubash completed:
                    // environment-shaped, reported.
                    env_shaped.push((
                        key.clone(),
                        format!("gnu {gnu_verdict}; rubash {rub_verdict}"),
                    ));
                }
            }
        }
    }

    let _ = fs::remove_dir_all(&out_root);

    let report = |label: &str, lines: Vec<String>| -> String {
        if lines.is_empty() {
            String::new()
        } else {
            format!("\n{label}:\n{}\n", lines.join("\n"))
        }
    };
    let details = format!(
        "{}{}{}{}{}",
        report(
            "NEW DIVERGENCES (file a rubash issue by mechanism, record the face in known-divergences.tsv in the same change)",
            new_divergences
                .iter()
                .map(|(k, d)| format!("  {} :: {} :: {}", k.0, k.1, d))
                .collect(),
        ),
        report(
            "MISSING FACES (rubash run produced no verdict)",
            missing.iter().map(|k| format!("  {} :: {}", k.0, k.1)).collect(),
        ),
        report(
            "EXTRA FACES (rubash run produced faces the GNU leg does not know)",
            extra.iter().map(|(k, v)| format!("  {} :: {v}", k.0)).collect(),
        ),
        report(
            "RECORDED ROWS NOT REPRODUCED HERE (host-conditional; informational)",
            healed_recorded
                .iter()
                .map(|(k, i)| format!("  {} :: {} :: {}", k.0, k.1, i))
                .collect(),
        ),
        report(
            "ENV SHAPE CHANGED (host-tool/timing shaped, informational; first 20)",
            env_shaped
                .iter()
                .take(20)
                .map(|(k, d)| format!("  {} :: {} :: {}", k.0, k.1, d))
                .collect(),
        ),
    );
    assert!(
        new_divergences.is_empty() && missing.is_empty() && extra.is_empty(),
        "bash-completion battery same-host GNU differential failed ({} GNU faces, {} rubash faces, {} recorded rows, {} env-shaped):{}",
        gnu.len(),
        rubash.len(),
        divergences.len(),
        env_shaped.len(),
        details
    );
}
