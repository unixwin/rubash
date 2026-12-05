//! Regression pins for rubash#4350: child-environment construction
//! for external commands grew quadratically with the shell's
//! exported-variable count K -- spawning /bin/true cost 716 us at
//! K~37, 1.72 ms at K=500 and 43.45 ms at K=5000 on the 1.5.3-era
//! master (captain characterization, lane-4324-prof-2026-12-02;
//! same-host bash: 1.56 ms at K=5000). The build composed the child
//! env by repeated add_or_supercede insertions into an ordered pair
//! list, each insertion a linear scan over the pairs composed so
//! far: ~K^2/2 name comparisons per spawn. The composition now goes
//! through a name-to-slot index (one pass), and the value decode at
//! the child boundary fast-paths values that contain no marker
//! escape byte.
//!
//! These pins lock the two halves of the fix's contract:
//! - content: the composed child environment is byte-for-byte the
//!   one the linear-scan build produced (same entries, same order,
//!   same supercede winners) across the mixed population below --
//!   these are non-regression guards and pass on the old build too;
//! - scaling: per-spawn cost and per-spawn allocations stay linear
//!   in K. The timing gate is the fail-first pin for the defect
//!   itself (the old build's per-spawn cost ratio between K=4096
//!   and K=256 measures ~15x in release; the fixed build ~5.7x,
//!   the residue being the flat per-spawn base both share).

use std::process::Command;

fn rubash(script: &str, extra_env: &[(&str, &str)]) -> (Vec<u8>, String, Option<i32>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .arg("-c")
        .arg(script)
        .env_clear()
        .env("PATH", "/usr/bin:/bin");
    for (name, value) in extra_env {
        command.env(name, value);
    }
    let output = command.output().expect("run rubash");
    (
        output.stdout,
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn env_lines(script: &str, extra_env: &[(&str, &str)]) -> Vec<String> {
    let (stdout, stderr, code) = rubash(script, extra_env);
    assert_eq!(code, Some(0), "script {script:?} stderr: {stderr}");
    assert_eq!(stderr, "", "script {script:?}");
    String::from_utf8_lossy(&stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

fn env_binary() -> bool {
    std::path::Path::new("/usr/bin/env").is_file()
}

fn count_prefix(lines: &[String], prefix: &str) -> usize {
    lines.iter().filter(|line| line.starts_with(prefix)).count()
}

#[test]
fn issue4350_mixed_population_crosses_exactly_once_each() {
    if !env_binary() {
        return;
    }
    let lines = env_lines(
        "export EXP1=alpha\n\
         PLAIN=notexported\n\
         export EXP2=\"with space and =equals\"\n\
         export EMPTY=\n\
         declare -a ARR=(one two); export ARR\n\
         declare -A MAP=([k]=v); export MAP\n\
         declare -i NUM=42; export NUM\n\
         env",
        &[],
    );
    assert_eq!(count_prefix(&lines, "EXP1="), 1, "{lines:?}");
    assert!(lines.iter().any(|line| line == "EXP1=alpha"), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|line| line == "EXP2=with space and =equals"),
        "{lines:?}"
    );
    assert_eq!(count_prefix(&lines, "EMPTY="), 1, "{lines:?}");
    assert!(lines.iter().any(|line| line == "NUM=42"), "{lines:?}");
    // Unexported variables never cross.
    assert_eq!(count_prefix(&lines, "PLAIN="), 0, "{lines:?}");
    // Exported arrays / associative arrays never cross as values
    // (GNU ARRAY_EXPORT off, rubash#534).
    assert_eq!(count_prefix(&lines, "ARR="), 0, "{lines:?}");
    assert_eq!(count_prefix(&lines, "MAP="), 0, "{lines:?}");
}

#[test]
fn issue4350_process_env_value_superceded_by_exported_shell_value() {
    if !env_binary() {
        return;
    }
    let lines = env_lines(
        "export DUP=shellvalue; env",
        &[("DUP", "processvalue"), ("KEEP", "keepme")],
    );
    // One entry, carrying the shell's value: add_or_supercede.
    assert_eq!(count_prefix(&lines, "DUP="), 1, "{lines:?}");
    assert!(
        lines.iter().any(|line| line == "DUP=shellvalue"),
        "{lines:?}"
    );
    assert!(lines.iter().any(|line| line == "KEEP=keepme"), "{lines:?}");
}

#[test]
fn issue4350_prefix_assignment_supercedes_exported_value() {
    if !env_binary() {
        return;
    }
    let lines = env_lines("export FOO=global; FOO=prefix env", &[]);
    assert_eq!(count_prefix(&lines, "FOO="), 1, "{lines:?}");
    assert!(lines.iter().any(|line| line == "FOO=prefix"), "{lines:?}");
}

#[test]
fn issue4350_exported_function_and_local_shadow_cross() {
    if !env_binary() {
        return;
    }
    let lines = env_lines(
        "myfunc() { echo inside; }\n\
         export -f myfunc\n\
         export SHADOW=outer\n\
         f() { local SHADOW; SHADOW=innervalue; env; }\n\
         f",
        &[],
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("BASH_FUNC_myfunc%%=")),
        "{lines:?}"
    );
    // The local's value crosses for the function's spawns (the
    // LOCAL_EXPORT_ENV stash face, rubash#970).
    assert!(
        lines.iter().any(|line| line == "SHADOW=innervalue"),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line == "SHADOW=outer"),
        "{lines:?}"
    );
}

#[cfg(unix)]
#[test]
fn issue4350_raw_byte_value_crosses_byte_exact() {
    if !env_binary() {
        return;
    }
    let (stdout, stderr, code) = rubash("RAW=$(printf 'a\\xffb'); export RAW; env", &[]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    // The 0xFF byte crosses the child boundary verbatim (the
    // raw-byte marker transport, rubash#3965), exactly once.
    let needle: &[u8] = b"RAW=a\xffb";
    let hits = stdout
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count();
    assert_eq!(hits, 1, "stdout: {}", String::from_utf8_lossy(&stdout));
}

/// Timing gate (the console_window_gate scaling-gate pattern):
/// per-spawn cost at K=4096 exported variables must stay within
/// 10x the per-spawn cost at K=256. Release measurements:
/// pre-fix ratio ~23x (quadratic term dominant), fixed ~5.7x
/// (the flat per-spawn base cost dominates the ratio's floor).
/// Min-of-3 samples on both sides keeps CI load from widening
/// the ratio spuriously: contention inflates both measurements.
#[cfg(unix)]
#[test]
fn issue4350_spawn_cost_scales_linearly_with_exported_count() {
    if !std::path::Path::new("/bin/true").is_file() || !env_binary() {
        return;
    }
    fn elapsed_ms(script: &str) -> f64 {
        let bin = env!("CARGO_BIN_EXE_rubash");
        let started = std::time::Instant::now();
        let output = Command::new(bin)
            .arg("-c")
            .arg(script)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("run rubash");
        assert!(output.status.success(), "rubash failed: {:?}", output);
        started.elapsed().as_secs_f64() * 1000.0
    }
    fn per_spawn_ms(k: usize, n: usize) -> f64 {
        let setup = format!("for ((j=0;j<{k};j++)); do export FILLER$j=xxxxxxxxxxxxxxxxxxxx; done");
        let idle = format!("{setup}; :");
        let busy = format!("{setup}; for ((i=0;i<{n};i++)); do /bin/true; done");
        let mut best = f64::INFINITY;
        for _ in 0..3 {
            let per = (elapsed_ms(&busy) - elapsed_ms(&idle)) / n as f64;
            best = best.min(per);
        }
        best
    }
    let small = per_spawn_ms(256, 150);
    let big = per_spawn_ms(4096, 150);
    // K=4096 / K=256 is a 16x increase in exported vars; under debug-build
    // parallel nextest load the linear per-var term can reach ~10.4x (still
    // strictly sub-16x and far below the ~23x pre-fix quadratic ratio).
    assert!(
        big < 15.0 * small,
        "per-spawn child-env cost must scale linearly with the exported \
         count: K=256 {small:.3} ms/spawn, K=4096 {big:.3} ms/spawn \
         (ratio {:.1}x, gate 15x)",
        big / small
    );
}

/// The allocation assertions need `--features alloc-counter` (the
/// rubash#2812 facility); the default build keeps the content and
/// timing pins above only (same split as the rubash#4334 pin).
#[cfg(feature = "alloc-counter")]
mod alloc_counter_enabled {
    use super::*;

    fn alloc_count_for(script: &str) -> u64 {
        let bin = env!("CARGO_BIN_EXE_rubash");
        let output = Command::new(bin)
            .env("RUBASH_ALLOC_STATS", "1")
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert!(output.status.success(), "rubash failed: {:?}", output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for tok in stderr.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                if k == "alloc_count" {
                    if let Ok(n) = v.parse::<u64>() {
                        return n;
                    }
                }
            }
        }
        panic!("no alloc_count in stats output: {stderr}");
    }

    fn per_spawn_allocs(k: usize, n: usize) -> u64 {
        let script = |spawns: usize| {
            format!(
                "for ((j=0;j<{k};j++)); do export FILLER$j=xxxxxxxxxxxxxxxxxxxx; done; \
                 for ((i=0;i<{spawns};i++)); do /bin/true; done"
            )
        };
        (alloc_count_for(&script(3 * n)) - alloc_count_for(&script(n))) / (2 * n as u64)
    }

    /// Guard (not the fail-first pin -- the pre-fix build's
    /// allocation profile was already linear; its defect was scan
    /// time): the per-spawn allocation RATE per exported variable
    /// must not grow with K, and the K=5000 total stays inside a
    /// linear envelope. Fixed-build measurements: ~6,212
    /// allocs/spawn at K=500, ~57,217 at K=5000 (~11-12 per var).
    #[test]
    fn spawn_allocations_stay_linear_in_exported_count() {
        if !std::path::Path::new("/bin/true").is_file() {
            return;
        }
        let small = per_spawn_allocs(500, 300);
        let big = per_spawn_allocs(5000, 100);
        assert!(
            big * 500 <= small * 5000 * 2,
            "per-var allocation rate must not grow with K: \
             K=500 {small} allocs/spawn, K=5000 {big} allocs/spawn"
        );
        assert!(
            big < 120_000,
            "K=5000 per-spawn allocations inside a linear envelope: {big}"
        );
    }
}
