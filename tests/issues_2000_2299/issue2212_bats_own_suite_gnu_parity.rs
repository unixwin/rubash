//! rubash#2212 — bats-core own-suite GNU-parity pin.
//!
//! The eco bats triage (issue #2212, bats-core pinned at 52439ebf) found
//! the whole-file abort family — the `bats-gather-tests` exit-trap trace
//! ENOENT and `bats_run_setup_file` failing inside `source` — plus named
//! failing tests across seven of the upstream suite's own files
//! (file_setup_teardown, suite_setup_teardown, tagging, timeout, load,
//! warnings, junit-formatter) and two named bats.bats faces. Those faces
//! are pinned here as a GNU-parity ledger:
//!
//! - `tests/fixtures/ecosuite/bats-core/upstream/` vendors the pinned
//!   bats-core (release tarball of 52439ebfac39987dd43e26502aa4aa19f2753d4,
//!   sha256 recorded in the fixture README).
//! - `tests/fixtures/ecosuite/bats-core/own-suite/run-own-suite.sh` runs
//!   the scoped faces per file (TAP formatter, env -i, per-run watchdog),
//!   executing bats AS the shell under test through a PATH `bash` shim.
//! - `gnu-verdicts.tsv` pins the GNU oracle verdict per face (recorded
//!   with WSL GNU bash 5.2.21, the repo's reference baseline oracle,
//!   under the same driver).
//! - `known-divergences.tsv` records the faces where rubash diverges from
//!   the GNU ledger, each with its tracking issue and the recorded rubash
//!   verdict + failbody. A row must stay byte-exact AND stay divergent;
//!   when the tracked fix lands, delete the row in the same change.
//!
//! Judgment (mvdan-sh #2906 convention): every face not listed in
//! `known-divergences.tsv` must reproduce the GNU ledger exactly
//! (verdict + normalized failure body); every listed face must
//! reproduce its recorded divergent shape and stay different from GNU.
//! A new divergence, or a healed-but-still-listed divergence, turns the
//! cell red.
//!
//! CI wiring follows the sibling ecosuite pins: this module runs wherever
//! the full integration-test set runs (the #3430 pin-stem census covers
//! new stems by default); no dedicated workflow is added here.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Overall harness watchdog: the driver caps every bats invocation at
/// 240 s; this backstop bounds the whole run (9 scoped runs).
const WATCHDOG: Duration = Duration::from_secs(1800);

fn own_suite_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ecosuite/bats-core/own-suite")
}

fn upstream_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ecosuite/bats-core/upstream")
}

/// One ledger row: verdict (`ok` / `not-ok` / `timeout`) and the
/// normalized, escaped failure body (`-` for ok faces).
#[derive(Debug, Clone, PartialEq)]
struct Row {
    verdict: String,
    failbody: String,
}

type Ledger = BTreeMap<(String, String), Row>;

fn read_rows(path: &Path) -> Ledger {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut map = Ledger::new();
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
            Row {
                verdict: f[2].to_string(),
                failbody: f[3].to_string(),
            },
        );
    }
    map
}

/// known-divergences.tsv rows carry the tracking issue in column 3.
fn read_divergences(path: &Path) -> BTreeMap<(String, String), (String, Row)> {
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
            (
                f[2].to_string(),
                Row {
                    verdict: f[3].to_string(),
                    failbody: f[4].to_string(),
                },
            ),
        );
    }
    map
}

/// Run the own-suite driver against the shell under test (the rubash
/// binary being tested) and return the fresh ledger.
fn run_own_suite() -> Ledger {
    assert!(
        upstream_dir().join("bin/bats").exists(),
        "vendored bats-core missing: {}",
        upstream_dir().display()
    );
    let out_path = std::env::temp_dir().join(format!(
        "rubash-issue2212-bats-own-suite-{}.tsv",
        std::process::id()
    ));
    let _ = fs::remove_file(&out_path);
    let mut child = Command::new("/bin/bash")
        .arg(own_suite_dir().join("run-own-suite.sh"))
        .arg(env!("CARGO_BIN_EXE_rubash"))
        .arg(&out_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn own-suite driver");
    let started = Instant::now();
    loop {
        match child.try_wait().expect("wait own-suite driver") {
            Some(status) => {
                assert!(
                    status.success(),
                    "own-suite driver exited with {status}; the driver writes per-face rows to {}",
                    out_path.display()
                );
                break;
            }
            None => {
                assert!(
                    started.elapsed() < WATCHDOG,
                    "own-suite driver exceeded the {}s watchdog",
                    WATCHDOG.as_secs()
                );
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    read_rows(&out_path)
}

#[test]
fn issue2212_bats_own_suite_gnu_parity() {
    let gnu = read_rows(&own_suite_dir().join("gnu-verdicts.tsv"));
    let divergences = read_divergences(&own_suite_dir().join("known-divergences.tsv"));
    let rubash = run_own_suite();

    assert!(
        !gnu.is_empty(),
        "gnu-verdicts.tsv is empty; the oracle ledger is the pin's baseline"
    );

    let mut healed = Vec::new();
    let mut still_divergent = Vec::new();
    let mut new_divergences = Vec::new();
    let mut missing = Vec::new();
    let mut extra = Vec::new();

    for (key, row) in &rubash {
        if !gnu.contains_key(key) {
            extra.push((key.clone(), row.clone()));
        }
    }
    for (key, gnu_row) in &gnu {
        let Some(rub_row) = rubash.get(key) else {
            missing.push(key.clone());
            continue;
        };
        match divergences.get(key) {
            Some((issue, kd_row)) => {
                if rub_row == gnu_row {
                    healed.push((key.clone(), issue.clone()));
                } else if rub_row == kd_row {
                    still_divergent.push(key.clone());
                } else {
                    new_divergences.push((
                        key.clone(),
                        issue.clone(),
                        format!("recorded {kd_row:?}; got {rub_row:?}"),
                    ));
                }
            }
            None => {
                if rub_row != gnu_row {
                    new_divergences.push((
                        key.clone(),
                        "(untracked)".to_string(),
                        format!("gnu {gnu_row:?}; rubash {rub_row:?}"),
                    ));
                }
            }
        }
    }
    for key in divergences.keys() {
        assert!(
            gnu.contains_key(key),
            "known-divergences.tsv lists {key:?} but the GNU ledger has no such face"
        );
    }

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
            "NEW DIVERGENCES (file a rubash issue, add a known-divergences.tsv row in the same change)",
            new_divergences
                .iter()
                .map(|(k, i, d)| format!("  {} :: {} :: {}\n     {}", k.0, k.1, i, d))
                .collect(),
        ),
        report(
            "HEALED (rubash now matches GNU; delete the known-divergences.tsv row)",
            healed
                .iter()
                .map(|(k, i)| format!("  {} :: {} :: {}", k.0, k.1, i))
                .collect(),
        ),
        report(
            "SHAPE CHANGED (still divergent, no longer byte-exact: re-record the row)",
            new_divergences
                .iter()
                .filter(|(_, i, _)| i != "(untracked)")
                .map(|(k, _issue, d)| format!("  {} :: {} :: {}", k.0, k.1, d))
                .collect(),
        ),
        report(
            "MISSING FACES (rubash run produced no verdict)",
            missing.iter().map(|k| format!("  {} :: {}", k.0, k.1)).collect(),
        ),
        report(
            "EXTRA FACES (rubash run produced faces the GNU ledger does not know)",
            extra
                .iter()
                .map(|(k, r)| format!("  {} :: {} :: {:?}", k.0, k.1, r))
                .collect(),
        ),
    );
    // The still-divergent set is the deliverable, not a failure: report it
    // only when something else is wrong.
    assert!(
        new_divergences.is_empty()
            && healed.is_empty()
            && missing.is_empty()
            && extra.is_empty(),
        "bats-core own-suite GNU-parity pin failed ({} GNU faces, {} known divergences, {} still divergent):{}",
        gnu.len(),
        divergences.len(),
        still_divergent.len(),
        details
    );
}
