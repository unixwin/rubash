//! rubash#4274: parallel in-process `${PS@P}` probe tests aborted
//! with `fatal runtime error: IO Safety violation: owned file
//! descriptor already closed` (rc 134).
//!
//! Root cause: `fd::move_to_high_fd`'s probe-then-dup2 scan is not
//! atomic. Every mover scans down from the same ceiling, so two
//! threads relocating a descriptor at the same time probe the same
//! first free slot; the second dup2 atomically closes the first
//! mover's descriptor at that slot and replaces it, leaving two
//! owners for one fd number. The first Drop closes the other's
//! descriptor, the second Drop's close hits EBADF, and std's IO
//! Safety check aborts the whole process.
//!
//! The mover that fires in the original failure is the cwd anchor:
//! an execute whose output redirects to a file validates the target
//! through the anchor (`probe_output_redirect_file` ->
//! `output_fifo_validation_via_anchor`), which lazily installs the
//! Executor's anchor via `move_file_to_high_fd` -- one move per
//! redirected execute. The parameter_transform prompt tests run
//! three such executes per test on near-identical code paths, so
//! two tests the harness starts together land their moves in the
//! same microsecond window again and again (the minimal pair died
//! in 14 of 20 runs pre-fix, 0 of 20 post-fix).
//!
//! This pin concentrates that shape: barrier-synchronized threads
//! looping the prompt-test body (a main redirected execute plus two
//! prompt-identity probes, each a fresh Executor redirecting to a
//! real file in a per-thread scratch dir). The green criterion is
//! survival: pre-fix the binary aborts, post-fix the
//! scan+dup2+close is serialized by a process-level lock in
//! `move_to_high_fd` and every round completes. The race lives in
//! the Unix fd layer (the anchor holds no directory handle off
//! Unix), hence the cfg gate.

#![cfg(unix)]

use rubash::executor::Executor;
use rubash::lexer::tokenize;
use rubash::parser::parse;
use std::fs;
use std::sync::{Arc, Barrier};

fn run_script(input: &str) {
    let tokens = tokenize(input);
    let ast = parse(&tokens);
    let mut executor = Executor::new();
    let result = executor.execute_ast(&ast);
    assert!(result.is_ok());
}

/// One round of the prompt-test body: three redirected executes,
/// each on a fresh Executor, each installing that Executor's cwd
/// anchor through `move_file_to_high_fd`.
fn prompt_test_round(dir: &str) {
    let output_path = format!("{dir}/output.txt");
    let input = format!(
        "USER=alice; HOSTNAME=box.example; HOME=/home/alice; \
         PS='\\\\u'; printf '<%s>\\n' \"${{PS@P}}\" > {output_path}"
    );
    run_script(&input);
    for ps in ["\\\\u", "\\\\$"] {
        let probe_path = format!("{dir}/identity-probe.txt");
        let input = format!("PS='{ps}'; printf '%s' \"${{PS@P}}\" > {probe_path}");
        run_script(&input);
        let _ = fs::remove_file(&probe_path);
    }
}

#[test]
fn issue4274_concurrent_anchor_moves_do_not_abort() {
    const THREADS: usize = 4;
    const ROUNDS: usize = 40;
    let base = format!("target/rubash-issue4274-{}", std::process::id());
    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let barrier = Arc::clone(&barrier);
            let dir = format!("{base}-{t}");
            std::thread::spawn(move || {
                fs::create_dir_all(&dir).unwrap();
                for _ in 0..ROUNDS {
                    barrier.wait();
                    prompt_test_round(&dir);
                }
                let _ = fs::remove_dir_all(&dir);
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}
