//! rubash#2811 — the fault-injection DIFFERENTIAL bench: the in-repo
//! corpus `tests/fixtures/fault-injection/cases/` run through an
//! in-process `Session` under the injected fault, compared against the
//! pinned GNU Bash 5.3.x oracle ledger (`gnu-ledger.tsv`) produced by
//! `scripts/faultinj-gnu-ledger.sh` under the REAL fault.
//!
//! One case = one shell body + the fault it runs under:
//!
//! | arm   | rubash side (this test)                | GNU side (the ledger)                         |
//! |-------|----------------------------------------|-----------------------------------------------|
//! | real  | the real fault, no injection           | the same real fault                           |
//! | spawn | `spawn:PROG=ERRNO` fails PROG's spawns | PROG is a loader-less ELF / a 0644 file / `ulimit -u 1` |
//! | fd    | `fd=N` clamps the RLIMIT_NOFILE view   | `ulimit -n N`                                 |
//! | eintr | EINTR storms on read/wait boundaries   | the fault-free run (zread/wait_for retry)     |
//! | write | `write@N=ERRNO` fails the Nth write    | `sink.txt -> /dev/full`, or a reaped `>(:)`   |
//!
//! Both sides run the byte-identical source `<prelude>; { <body>\n} >
//! out.txt 2> err.txt` with `$0 = fault-harness`, so diagnostics, line
//! numbers and the wrapper's undo-save fds (10, 11) line up; the bench
//! compares exit status, stdout and stderr byte for byte.
//!
//! Verdicts:
//! - a case with no `known-divergences.tsv` row for this platform must
//!   match the GNU row exactly;
//! - a case WITH a row must reproduce the pinned divergent outcome
//!   exactly — once the tracked divergence is fixed the cell turns red
//!   and the row must go, in the same change;
//! - every injected case is rerun under the same plan and must produce
//!   the same outcome and fault trace (the determinism record; EINTR
//!   wait counts are wall-clock paced and excluded);
//! - every injected run must show its fault actually reached the engine
//!   (a hook gap would otherwise pass as "no divergence");
//! - the eintr arm also runs the fault-free control, which must match
//!   the same GNU row.
//!
//! On a mismatch the panic message carries a ready-to-paste
//! `known-divergences.tsv` row. Regenerate the GNU side with
//! `MSYS_NO_PATHCONV=1 wsl bash /mnt/d/<checkout>/scripts/faultinj-gnu-ledger.sh`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rubash::api::{RunOptions, Session};
use rubash::fault_injection::{FaultArm, FaultPlan, FaultScope, FaultTrace};

const ARGV0: &str = "fault-harness";
const ARMS: [&str; 5] = ["real", "spawn", "fd", "eintr", "write"];
const NEEDS: [&str; 7] = [
    "ok",
    "noloader",
    "noexec",
    "ro.txt",
    "input.txt",
    "dir",
    "sink",
];

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fault-injection")
}

#[derive(Debug, Clone)]
struct Case {
    id: String,
    arm: String,
    plan: Option<String>,
    seeds: Option<String>,
    needs: Vec<String>,
    rubash_prelude: Option<String>,
    body: String,
}

impl Case {
    /// The exact source both oracles run (see the module docs).
    fn source(&self) -> String {
        let prelude = self
            .rubash_prelude
            .as_deref()
            .map(|prelude| format!("{prelude}; "))
            .unwrap_or_default();
        format!("{prelude}{{ {}\n}} > out.txt 2> err.txt", self.body)
    }

    /// The labelled plans this case runs under.
    fn plans(&self) -> Vec<(String, Option<FaultPlan>)> {
        if self.arm == "real" {
            return vec![("real".to_string(), None)];
        }
        let mut plans = Vec::new();
        if self.arm == "eintr" {
            plans.push(("control".to_string(), None));
        }
        if let Some(spec) = &self.plan {
            let plan = FaultPlan::parse_spec(spec)
                .unwrap_or_else(|err| panic!("{}: plan `{spec}`: {err}", self.id));
            plans.push((spec.clone(), Some(plan)));
        }
        if let Some(seeds) = &self.seeds {
            let mut words = seeds.split_whitespace();
            let arm = match words.next() {
                Some("spawn") => FaultArm::SpawnFailure,
                Some("fd") => FaultArm::FdWatermark,
                Some("eintr") => FaultArm::EintrStorm,
                Some("write") => FaultArm::WriteFailure,
                other => panic!("{}: seeds need an arm name first, got {other:?}", self.id),
            };
            for word in words {
                let seed = u64::from_str_radix(word.trim_start_matches("0x"), 16)
                    .unwrap_or_else(|_| panic!("{}: bad seed `{word}`", self.id));
                plans.push((format!("seed {word}"), Some(FaultPlan::seeded(seed, arm))));
            }
        }
        plans
    }
}

fn parse_case(path: &Path) -> Case {
    let id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("case file name")
        .to_string();
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut header: BTreeMap<String, String> = BTreeMap::new();
    let mut body_lines = Vec::new();
    let mut in_header = true;
    for line in text.split('\n') {
        if in_header && line.starts_with('#') {
            let entry = line[1..].strip_prefix(' ').unwrap_or(&line[1..]);
            if let Some((key, value)) = entry.split_once(": ") {
                assert!(
                    header.insert(key.to_string(), value.to_string()).is_none(),
                    "{id}: header key `{key}` repeats"
                );
            }
            continue;
        }
        in_header = false;
        body_lines.push(line);
    }
    // The generator's `$(awk ...)` drops every trailing newline.
    let body = body_lines.join("\n").trim_end_matches('\n').to_string();
    Case {
        id,
        arm: header.get("arm").cloned().unwrap_or_default(),
        plan: header.get("plan").cloned(),
        seeds: header.get("seeds").cloned(),
        needs: header
            .get("needs")
            .map(|needs| needs.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
        rubash_prelude: header.get("rubash-prelude").cloned(),
        body,
    }
}

fn load_cases() -> Vec<Case> {
    let mut paths: Vec<PathBuf> = fs::read_dir(corpus_dir().join("cases"))
        .expect("read corpus cases")
        .map(|entry| entry.expect("case entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sh"))
        .collect();
    paths.sort();
    paths.iter().map(|path| parse_case(path)).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Observed {
    status: i32,
    stdout: String,
    stderr: String,
}

impl Observed {
    fn row_fields(&self) -> String {
        format!(
            "{}\t{}\t{}",
            self.status,
            escape(&self.stdout),
            escape(&self.stderr)
        )
    }
}

#[derive(Debug, Clone)]
struct KnownDivergence {
    platforms: String,
    tracking: String,
    observed: Observed,
}

impl KnownDivergence {
    fn applies_here(&self) -> bool {
        self.platforms == "*"
            || self
                .platforms
                .split(',')
                .any(|platform| platform.trim() == std::env::consts::OS)
    }
}

fn unescape(field: &str) -> String {
    let mut out = String::new();
    let mut chars = field.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte = u8::from_str_radix(&hex, 16)
                    .unwrap_or_else(|_| panic!("bad \\x escape in ledger field {field:?}"));
                out.push(char::from(byte));
            }
            other => panic!("bad escape \\{other:?} in ledger field {field:?}"),
        }
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            ch if ch.is_ascii_control() => {
                out.push_str(&format!("\\x{:02x}", u32::from(ch)));
            }
            ch => out.push(ch),
        }
    }
    out
}

/// Data rows of a TSV ledger: `#` comments and the column header skipped,
/// a CRLF checkout tolerated.
fn ledger_rows(name: &str) -> Vec<Vec<String>> {
    let path = corpus_dir().join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    text.lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("id\t"))
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect()
}

fn field(row: &[String], index: usize) -> &str {
    row.get(index).map(String::as_str).unwrap_or("")
}

fn observed_from(row: &[String], first: usize, ledger: &str) -> Observed {
    Observed {
        status: field(row, first)
            .parse()
            .unwrap_or_else(|_| panic!("{ledger}: bad status in row {row:?}")),
        stdout: unescape(field(row, first + 1)),
        stderr: unescape(field(row, first + 2)),
    }
}

fn gnu_ledger() -> BTreeMap<String, Observed> {
    ledger_rows("gnu-ledger.tsv")
        .into_iter()
        .map(|row| {
            let observed = observed_from(&row, 1, "gnu-ledger.tsv");
            (row[0].clone(), observed)
        })
        .collect()
}

fn known_divergences() -> BTreeMap<String, KnownDivergence> {
    ledger_rows("known-divergences.tsv")
        .into_iter()
        .map(|row| {
            let known = KnownDivergence {
                platforms: field(&row, 1).to_string(),
                tracking: field(&row, 2).to_string(),
                observed: observed_from(&row, 3, "known-divergences.tsv"),
            };
            (row[0].clone(), known)
        })
        .collect()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir(id: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rubash-2811-{id}-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

// Clearing the read-only bit only to delete the scratch file.
#[allow(clippy::permissions_set_readonly_false)]
fn remove_scratch(dir: &Path) {
    let ro = dir.join("ro.txt");
    if let Ok(meta) = fs::metadata(&ro) {
        let mut perms = meta.permissions();
        perms.set_readonly(false);
        let _ = fs::set_permissions(&ro, perms);
    }
    let _ = fs::remove_dir_all(dir);
}

/// A silent program that exits 0 whatever its arguments: the rubash
/// side's stand-in for `ok`, and for `noloader` / `noexec`, whose spawns
/// the plan fails before the image ever runs.
#[cfg(windows)]
fn true_program() -> (PathBuf, &'static str) {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    // `./ok /d /c exit 0`: cmd.exe runs `exit 0` without its AutoRun hook.
    (root.join("System32").join("cmd.exe"), ".exe")
}

#[cfg(not(windows))]
fn true_program() -> (PathBuf, &'static str) {
    let program = ["/bin/true", "/usr/bin/true"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .expect("a true(1) binary");
    (program, "")
}

/// Provision one `needs:` fixture on the rubash side. `Err` = this host
/// cannot realize the fault (e.g. a privileged user writes through a
/// read-only file), and the case is skipped rather than misjudged.
fn provision(dir: &Path, need: &str) -> Result<(), String> {
    match need {
        "ok" | "noloader" | "noexec" => {
            let (program, suffix) = true_program();
            let dest = dir.join(format!("{need}{suffix}"));
            fs::copy(&program, &dest)
                .map(|_| ())
                .map_err(|e| format!("copy {} -> {}: {e}", program.display(), dest.display()))
        }
        "ro.txt" => {
            let path = dir.join("ro.txt");
            fs::write(&path, "readonly\n").expect("write ro.txt");
            let mut perms = fs::metadata(&path).expect("stat ro.txt").permissions();
            perms.set_readonly(true);
            fs::set_permissions(&path, perms).expect("make ro.txt read-only");
            if fs::OpenOptions::new().write(true).open(&path).is_ok() {
                return Err("ro.txt stays writable on this host (privileged user?)".to_string());
            }
            Ok(())
        }
        "input.txt" => {
            fs::write(dir.join("input.txt"), "alpha\nbeta\ngamma\n").expect("write input.txt");
            Ok(())
        }
        "dir" => {
            fs::create_dir(dir.join("d")).expect("create d");
            Ok(())
        }
        // The fault is injected; the redirect creates a plain file.
        "sink" => Ok(()),
        other => panic!("unknown need `{other}`"),
    }
}

struct Run {
    observed: Observed,
    trace: Option<FaultTrace>,
}

fn run_case(case: &Case, plan: Option<&FaultPlan>) -> Result<Run, String> {
    let dir = scratch_dir(&case.id);
    for need in &case.needs {
        if let Err(reason) = provision(&dir, need) {
            remove_scratch(&dir);
            return Err(reason);
        }
    }
    let mut session = Session::builder()
        .working_directory(dir.clone())
        .argv0(ARGV0)
        .build()
        .expect("session builds");
    let (outcome, trace) = {
        let scope = plan.cloned().map(FaultScope::install);
        let outcome = session
            .run(&case.source(), &RunOptions::default())
            .unwrap_or_else(|err| panic!("{}: run failed: {err:?}", case.id));
        let trace = scope.as_ref().map(FaultScope::trace);
        (outcome, trace)
    };
    // With the fault lifted the session must still be usable.
    let post = session
        .run("printf '%s' healthy > post.txt", &RunOptions::default())
        .unwrap_or_else(|err| panic!("{}: post-run check failed: {err:?}", case.id));
    let read = |name: &str| {
        String::from_utf8_lossy(&fs::read(dir.join(name)).unwrap_or_default()).into_owned()
    };
    let healthy = post.status == 0 && read("post.txt") == "healthy";
    let observed = Observed {
        status: outcome.status,
        stdout: read("out.txt"),
        stderr: read("err.txt"),
    };
    remove_scratch(&dir);
    assert!(
        healthy,
        "{}: session unusable after the faulted run",
        case.id
    );
    Ok(Run { observed, trace })
}

/// The trace minus the wall-clock-paced EINTR wait injections (the wait
/// loops poll, so their boundary count follows the child's run time).
fn deterministic_trace(trace: &FaultTrace) -> FaultTrace {
    let mut trace = trace.clone();
    trace.eintr_wait_injections = 0;
    trace
        .events
        .retain(|event| !event.starts_with("eintr:wait#"));
    trace
}

/// Whether the plan's fault reached the engine at all.
fn fault_fired(plan: &FaultPlan, trace: &FaultTrace) -> bool {
    let mut fired = true;
    if plan.spawn_fail_on.is_some() || plan.spawn_fail_program.is_some() {
        fired &= trace.spawn_faults > 0;
    }
    if plan.fd_watermark.is_some() {
        fired &= trace.fd_limit_clamps > 0;
    }
    if plan.eintr_burst_per_op > 0 && plan.eintr_max_total > 0 {
        fired &= trace.eintr_read_injections + trace.eintr_wait_injections > 0;
    }
    if plan.write_fail_on.is_some() {
        fired &= trace.write_faults > 0;
    }
    fired
}

fn describe(observed: &Observed) -> String {
    format!(
        "status {}\n      stdout {:?}\n      stderr {:?}",
        observed.status, observed.stdout, observed.stderr
    )
}

fn check_arm(arm: &str) {
    let gnu = gnu_ledger();
    let known = known_divergences();
    let mut failures: Vec<String> = Vec::new();
    let mut runs = 0usize;
    let mut skipped: Vec<String> = Vec::new();
    for case in load_cases().into_iter().filter(|case| case.arm == arm) {
        let expected = gnu
            .get(&case.id)
            .unwrap_or_else(|| panic!("{}: no gnu-ledger.tsv row", case.id));
        let tracked = known.get(&case.id).filter(|row| row.applies_here());
        for (label, plan) in case.plans() {
            let first = match run_case(&case, plan.as_ref()) {
                Ok(run) => run,
                Err(reason) => {
                    skipped.push(format!("{} [{label}]: {reason}", case.id));
                    continue;
                }
            };
            runs += 1;
            if let Some(plan) = &plan {
                let trace = first.trace.as_ref().expect("faulted run has a trace");
                if !fault_fired(plan, trace) {
                    failures.push(format!(
                        "{} [{label}]: the injected fault never reached the engine (hook gap)\n      trace {trace:?}",
                        case.id
                    ));
                }
                let second = run_case(&case, Some(plan))
                    .unwrap_or_else(|reason| panic!("{}: rerun not realizable: {reason}", case.id));
                let first_view = (
                    &first.observed,
                    first.trace.as_ref().map(deterministic_trace),
                );
                let second_view = (
                    &second.observed,
                    second.trace.as_ref().map(deterministic_trace),
                );
                if first_view != second_view {
                    failures.push(format!(
                        "{} [{label}]: same plan, different outcome\n    first:  {first_view:?}\n    second: {second_view:?}",
                        case.id
                    ));
                }
            }
            let observed = &first.observed;
            match tracked {
                Some(row) if observed == expected => failures.push(format!(
                    "{} [{label}]: tracked divergence ({}) now matches GNU: drop its known-divergences.tsv row",
                    case.id, row.tracking
                )),
                Some(row) if *observed != row.observed => failures.push(format!(
                    "{} [{label}]: tracked divergence ({}) drifted\n    pinned: {}\n    now:    {}\n    row: {}\t{}\t{}\t{}",
                    case.id,
                    row.tracking,
                    describe(&row.observed),
                    describe(observed),
                    case.id,
                    row.platforms,
                    row.tracking,
                    observed.row_fields()
                )),
                Some(_) => {}
                None if observed != expected => failures.push(format!(
                    "{} [{label}]: diverges from GNU\n    gnu:    {}\n    rubash: {}\n    row: {}\t{}\tTRACKING\t{}",
                    case.id,
                    describe(expected),
                    describe(observed),
                    case.id,
                    std::env::consts::OS,
                    observed.row_fields()
                )),
                None => {}
            }
        }
    }
    for note in &skipped {
        eprintln!("rubash#2811 fault bench: skipped {note}");
    }
    assert!(runs > 0, "arm `{arm}` ran no case");
    assert!(
        failures.is_empty(),
        "fault arm `{arm}`: {} finding(s) over {runs} run(s)\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn corpus_is_well_formed_and_fully_ledgered() {
    let cases = load_cases();
    assert!(!cases.is_empty(), "empty fault corpus");
    let gnu = gnu_ledger();
    let known = known_divergences();
    for case in &cases {
        assert!(
            ARMS.contains(&case.arm.as_str()),
            "{}: unknown arm `{}`",
            case.id,
            case.arm
        );
        assert!(
            case.id.starts_with(&format!("{}-", case.arm)),
            "{}: case ids are prefixed with their arm",
            case.id
        );
        assert!(!case.body.is_empty(), "{}: empty body", case.id);
        for need in &case.needs {
            assert!(
                NEEDS.contains(&need.as_str()),
                "{}: unknown need `{need}`",
                case.id
            );
        }
        let injected = case.plan.is_some() || case.seeds.is_some();
        assert_eq!(
            injected,
            case.arm != "real",
            "{}: the real arm injects nothing; every other arm injects",
            case.id
        );
        // Parses every plan and seed list.
        let _ = case.plans();
        assert!(
            gnu.contains_key(&case.id),
            "{}: no gnu-ledger.tsv row",
            case.id
        );
    }
    for id in gnu.keys().chain(known.keys()) {
        assert!(
            cases.iter().any(|case| &case.id == id),
            "ledger row `{id}` names no corpus case"
        );
    }
    for arm in ARMS {
        assert!(
            cases.iter().any(|case| case.arm == arm),
            "arm `{arm}` has no case"
        );
    }
}

#[test]
fn ledger_escapes_round_trip() {
    for text in ["", "plain", "a\\b\n\tc\r", "\u{1}\u{7f}x", "line 1: x\n"] {
        assert_eq!(unescape(&escape(text)), text);
    }
}

#[test]
fn real_arm_matches_gnu_oracle() {
    check_arm("real");
}

#[test]
fn spawn_arm_matches_gnu_oracle() {
    check_arm("spawn");
}

#[test]
fn fd_watermark_arm_matches_gnu_oracle() {
    check_arm("fd");
}

#[test]
fn eintr_arm_matches_gnu_oracle() {
    check_arm("eintr");
}

#[test]
fn write_arm_matches_gnu_oracle() {
    check_arm("write");
}
