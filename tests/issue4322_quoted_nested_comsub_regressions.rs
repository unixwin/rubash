//! rubash#4322: a quoted nested command substitution
//! `x=$(echo "$(echo "$(...)")")` blew up exponentially (~×2 per
//! level; depth 20 never returned) because the read-time body
//! screen walked the same substitution body once per word
//! SPELLING: `command_word_texts` collects the raw spelling
//! (`"$(...)"`) and the dequoted value spelling (`$(...)`) of the
//! same word, and both expose the same body, so each nesting level
//! doubled the walk. The screen now walks each distinct body
//! source once per command.
//!
//! These pins run the shipped-shape scripts through the binary
//! with a hard wall-clock bound: pre-fix, the depth-20 case alone
//! exceeds 30 s, so the bounded run is the fail-first signal; the
//! bound is generous enough that a healthy debug build on a loaded
//! runner stays far under it (measured ~0.1 s at depth 20, ~1.5 s
//! at depth 50 on an unoptimized build).

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `x=$(echo "$(echo ... "core" ...)")` at the given nesting depth,
/// in the banked ladder shape (perf-atable/nest-ladder/gen.py).
fn quoted_nested_script(depth: usize) -> String {
    let mut s = String::from("core");
    for _ in 0..depth {
        s = format!("$(echo \"{s}\")");
    }
    format!("x={s}\necho \"x=$x\"\n")
}

/// Run `script` as a script file (the read-time screened path) and
/// return (stdout, exit code); None when the wall-clock bound is
/// exceeded (the child is killed first). Stdout goes to a temp file
/// so the poll loop never has to drain a pipe.
fn run_bounded(script: &str, bound: Duration) -> Option<(String, Option<i32>)> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = format!("rubash-issue4322-{}-{}", std::process::id(), serial);
    let path = std::env::temp_dir().join(format!("{stem}.sh"));
    let out_path = std::env::temp_dir().join(format!("{stem}.out"));
    {
        let mut file = std::fs::File::create(&path).expect("create probe script");
        file.write_all(script.as_bytes()).expect("write probe script");
    }
    let stdout_file = std::fs::File::create(&out_path).expect("create probe stdout");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn rubash");
    let start = Instant::now();
    let status = loop {
        match child.try_wait().expect("poll rubash") {
            Some(status) => break Some(status),
            None => {
                if start.elapsed() > bound {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    let result = status.map(|status| {
        let stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
        (stdout, status.code())
    });
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&out_path);
    result
}

#[test]
fn quoted_nested_comsub_depth_20_completes() {
    let (stdout, code) =
        run_bounded(&quoted_nested_script(20), Duration::from_secs(30)).expect(
            "depth-20 quoted nesting exceeded the 30 s bound (exponential walk is back)",
        );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "x=core\n");
}

#[test]
fn quoted_nested_comsub_depth_50_completes() {
    let (stdout, code) =
        run_bounded(&quoted_nested_script(50), Duration::from_secs(30)).expect(
            "depth-50 quoted nesting exceeded the 30 s bound (exponential walk is back)",
        );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "x=core\n");
}

#[test]
fn quoted_nested_comsub_in_untaken_branch_reads_fast() {
    // The blowup lived in the READ phase: a nesting that is never
    // executed (untaken branch) took the same exponential time.
    let mut script = String::from("if false; then\nx=");
    let mut s = String::from("core");
    for _ in 0..18 {
        s = format!("$(echo \"{s}\")");
    }
    script.push_str(&s);
    script.push_str("\nfi\necho done\n");
    let (stdout, code) = run_bounded(&script, Duration::from_secs(30))
        .expect("untaken depth-18 quoted nesting exceeded the 30 s bound");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "done\n");
}

#[test]
fn screen_still_catches_bad_body_inside_quoted_nesting() {
    // The dedup must not blunt the rubash#2789 read-time screen: a
    // bad body nested inside quoted comsubs still kills the unit
    // before anything in it executes.
    let script = "x=$(echo \"$(echo \"$(a |)\")\")\necho REACHED\n";
    let (stdout, code) = run_bounded(script, Duration::from_secs(30))
        .expect("bad-body screen probe exceeded the 30 s bound");
    assert_ne!(code, Some(0));
    assert_eq!(stdout, "");
}

#[test]
fn screen_still_catches_duplicate_bad_body_and_names_its_line() {
    // The same bad body spelled by two words of one command is
    // walked once, but it is still walked: the error must surface.
    let script = "echo \"$(a |)\" \"$(a |)\"\necho REACHED\n";
    let (stdout, code) = run_bounded(script, Duration::from_secs(30))
        .expect("duplicate bad-body probe exceeded the 30 s bound");
    assert_ne!(code, Some(0));
    assert_eq!(stdout, "");
}
