//! rubash#3467 — [windows] Foreground Ctrl+Z needs an engine stop
//! surface: `inject_console_ctrl_z` + Windows Stopped arms (companion
//! to niubash#877).
//!
//! GNU contract (bash 5.3 jobs.c). A console ^Z is the terminal's
//! SIGTSTP, and it is addressed to the terminal's foreground process
//! group — the foreground JOB, which make_child gave its own group and
//! the terminal (jobs.c:2390 setpgid, jobs.c:2400 give_terminal_to; fg
//! does the same, jobs.c:3917-3918) — never to an interactive shell,
//! which ignores SIGTSTP for itself (jobs.c:4949-4957
//! initialize_job_signals). The shell sees the stop only through
//! waitchld's WUNTRACED report (jobs.c:4077, `job_control &&
//! subshell_environment == 0`): the job goes JSTOPPED (jobs.c:4336-4343),
//! the wait ends at 128 + the stop signal (jobs.c:3220-3221), the
//! `[N]+  Stopped` notice prints with a leading newline
//! (jobs.c:4690-4691), and the list continues — verified against bash
//! 5.2 in a pty while the first fix was written: `sleep 5; echo
//! CONTINUED` + ^Z prints the notice and still runs CONTINUED. So:
//!
//! * a foreground external child, the emulated `sleep`, and `fg`'s
//!   wait stop their job; `fg` resumes it, and a second ^Z under `fg`
//!   stops it again;
//! * with no foreground job (builtins running, the `wait` builtin,
//!   the monitor option off) the ^Z is dropped — never a 148 discard
//!   of the running list;
//! * a TSTP trap the shell set is never consulted for the console ^Z;
//! * a SIGTSTP addressed to the SHELL (`kill -TSTP $$`; here the
//!   Tier-A `Session::inject_signal(20)`) is the shell's own signal:
//!   ignored when untrapped (the interactive SIG_IGN), its trap run
//!   when trapped — and it never stops the foreground job.
//!
//! History: the first engine half (#3746) queued the ^Z into the
//! shell's own signal mailbox, where every drain judged it against
//! the shell's trap table: a ^Z during builtins or `wait` discarded
//! the line at 148, a ^Z under `fg` left the job running at 148, a ^Z
//! during a pipeline killed every member, and a TSTP trap kept the job
//! from stopping. The engine now routes the face through the console
//! stop channel (`signals::console_stop`) that only a stoppable
//! foreground wait consumes.
//!
//! Stopped carrier for the emulated sleep: the in-process emulation
//! has no pid, so the stop materializes one — this binary is spawned
//! as a real sleeper child (`rubash -c "sleep <remaining>"`), suspended
//! at once, and parked as the stopped job; fg/bg/wait/kill then work
//! through the ordinary real-child machinery.
//!
//! Driven like the #698 pin: the console face is process-global, so
//! every test serializes on one mutex; each scenario runs its session
//! steps on a runner thread, and the main thread injects once a step
//! has written its marker file and had time to block in its wait. On
//! Windows `sleep` takes the in-process fast path only when it
//! resolves in PATH, so the scenarios plant a zero-byte `sleep.exe` on
//! the session PATH (never executed: the fast path answers
//! in-process). Every scenario ends by force-killing any job left in
//! the table, so a failing run cannot strand a suspended process.
//!
//! The unix section pins the surrounding invariants: the console face
//! is a no-op there (the kernel stops the job's process group itself),
//! and a self-queued TSTP leaves a real-child sleep undisturbed.

use std::sync::Mutex;
use std::time::{Duration, Instant};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Ceiling for one scenario to settle after its last injection.
const SETTLE_LIMIT: Duration = Duration::from_secs(35);

#[cfg(windows)]
mod windows_faces {
    use super::*;
    use rubash::api::{Flow, RunOptions, Session};
    use std::path::{Path, PathBuf};

    /// The real rubash binary beside the test binary (same derivation
    /// the engine's own respawn chain uses): the test binary lives in
    /// `<profile>/deps/`, the engine binary in `<profile>/`.
    fn rubash_exe() -> PathBuf {
        let current = std::env::current_exe().expect("test executable");
        let deps = current.parent().expect("deps dir");
        let profile = deps.parent().expect("profile dir");
        let candidate = profile.join("rubash.exe");
        if candidate.is_file() {
            return candidate;
        }
        PathBuf::from(env!("CARGO_BIN_EXE_rubash"))
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rubash-issue3467-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create issue3467 scratch dir");
        dir
    }

    /// Forward-slash spelling for paths spliced into scripts.
    fn shell_path(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    /// What the main thread delivers once a step is blocked.
    #[derive(Clone, Copy)]
    enum Inject {
        /// The host's ^Z keypress: the console face under test.
        ConsoleCtrlZ,
        /// A SIGTSTP addressed to the shell itself — the Tier-A
        /// `inject_signal` queue, the `kill -TSTP $$` shape.
        ShellTstp,
    }

    struct Step {
        script: String,
        /// `(marker, what)`: the step writes `marker` right before its
        /// blocking command; the main thread waits for it, lets the
        /// step settle into its wait, then injects `what`.
        inject: Option<(PathBuf, Inject)>,
    }

    impl Step {
        fn plain(script: impl Into<String>) -> Step {
            Step {
                script: script.into(),
                inject: None,
            }
        }

        fn injected(script: impl Into<String>, marker: &Path, what: Inject) -> Step {
            Step {
                script: script.into(),
                inject: Some((marker.to_path_buf(), what)),
            }
        }
    }

    #[derive(Debug)]
    struct StepOutcome {
        status: i32,
        flow: Flow,
        elapsed: Duration,
        /// What the console face answered at this step's injection, when
        /// the step injected a `ConsoleCtrlZ` (niubash#1139's handshake
        /// answer). `None` for plain steps and `ShellTstp` injections.
        accepted: Option<bool>,
    }

    /// A scenario's scratch layout: `notice` receives the session's
    /// stderr (the stop notice is a shell diagnostic on the shell's
    /// own fd 2, GNU-style, so the first step rebinds it with `exec
    /// 2>`), `bin` holds the dummy `sleep.exe`.
    struct Scenario {
        dir: PathBuf,
        path_env: String,
    }

    impl Scenario {
        fn new(tag: &str) -> Scenario {
            let dir = scratch(tag);
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).expect("create bin dir");
            // A zero-byte sleep.exe makes `sleep` resolvable in PATH,
            // which is what arms the in-process fast path
            // (`emulated_external_stands_down`).
            std::fs::write(bin.join("sleep.exe"), b"").expect("write dummy sleep.exe");
            let path_env = format!("{};C:\\windows\\system32;C:\\windows", bin.display());
            Scenario { dir, path_env }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.dir.join(name)
        }

        /// The first step's prologue: the monitor option (the channel
        /// gate, and fg's own gate, fg_bg.def:66) and the notice file.
        fn prologue(&self, monitor: bool) -> String {
            format!(
                "set {}m; exec 2> \"{}\"; ",
                if monitor { "-" } else { "+" },
                shell_path(&self.file("notice.txt"))
            )
        }

        fn notice(&self) -> String {
            read(&self.file("notice.txt"))
        }

        /// Run `steps` in order on one interactive session (the first
        /// step as an interactive run, like the host's first line),
        /// injecting where a step asks, then a cleanup step that
        /// force-kills whatever job is left.
        fn run(&self, steps: Vec<Step>) -> Vec<StepOutcome> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            use std::sync::Arc;
            let mut scripts: Vec<String> = steps.iter().map(|step| step.script.clone()).collect();
            scripts.push("kill -9 $(jobs -p) 2>/dev/null; :".to_string());
            let injections: Vec<(usize, PathBuf, Inject)> = steps
                .into_iter()
                .enumerate()
                .filter_map(|(index, step)| step.inject.map(|(marker, what)| (index, marker, what)))
                .collect();
            // The index of the step the runner is executing, so every
            // injection can prove its step is still blocked when it
            // lands — a step that ended early would make the scenario
            // vacuous instead of failing it.
            let current = Arc::new(AtomicUsize::new(usize::MAX));
            let runner_current = Arc::clone(&current);
            let path_env = self.path_env.clone();
            let runner = std::thread::spawn(move || {
                let mut session = Session::builder()
                    .env("__RUBASH_INTERACTIVE", "1")
                    .env("PATH", &path_env)
                    .build()
                    .expect("interactive session builds");
                let mut outcomes = Vec::new();
                for (index, script) in scripts.iter().enumerate() {
                    runner_current.store(index, Ordering::SeqCst);
                    let mut options = RunOptions::default();
                    options.interactive = index == 0;
                    let t0 = Instant::now();
                    let outcome = session
                        .run(script, &options)
                        .expect("every step is an outcome, not an error");
                    outcomes.push(StepOutcome {
                        status: outcome.status,
                        flow: outcome.flow,
                        elapsed: t0.elapsed(),
                        accepted: None,
                    });
                }
                runner_current.store(usize::MAX, Ordering::SeqCst);
                outcomes.pop();
                outcomes
            });
            let mut answers: Vec<(usize, bool)> = Vec::new();
            for (index, marker, what) in injections {
                let begun = Instant::now();
                while !marker.exists() {
                    assert!(
                        begun.elapsed() < Duration::from_secs(30) && !runner.is_finished(),
                        "step {index} never reached its wait (marker {})",
                        marker.display()
                    );
                    std::thread::sleep(Duration::from_millis(25));
                }
                // Settle before injecting: the delivery must land while
                // the wait is established — a ^Z before the wait opens
                // its window is dropped, exactly like one typed at the
                // prompt. 1500ms gives a loaded box room to spawn the
                // child and enter its wait.
                std::thread::sleep(Duration::from_millis(1500));
                assert_eq!(
                    current.load(Ordering::SeqCst),
                    index,
                    "step {index} ended before the injection: the scenario never blocked"
                );
                match what {
                    Inject::ConsoleCtrlZ => {
                        // niubash#1139: the host consumes the key record on
                        // this answer, so the pin asserts it too — a stop
                        // scenario must report "a wait took it".
                        answers.push((index, rubash::script_driver::inject_console_ctrl_z()));
                    }
                    Inject::ShellTstp => {
                        let mut peer = Session::builder().build().expect("peer session builds");
                        peer.inject_signal(20);
                    }
                }
            }
            let deadline = Instant::now() + SETTLE_LIMIT;
            while !runner.is_finished() {
                assert!(Instant::now() < deadline, "the scenario never settled");
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut outcomes = runner.join().expect("runner thread");
            for (index, answer) in answers {
                outcomes[index].accepted = Some(answer);
            }
            outcomes
        }
    }

    fn assert_stopped(step: &StepOutcome, what: &str) {
        assert_eq!(step.status, 148, "{what}: the wait's verdict is 128+20");
        assert_eq!(step.flow, Flow::Completed, "{what}: a stop is not an exit");
        assert_eq!(
            step.accepted,
            Some(true),
            "{what}: a stoppable wait was open, so the host consumes the key record"
        );
    }

    /// The #877 acceptance shape: foreground emulated `sleep` + ^Z
    /// stops the job (148, notice, `jobs` lists it) and `fg` resumes
    /// it to natural completion.
    #[test]
    fn virtual_sleep_ctrl_z_stops_job_and_fg_resumes_it() {
        let _guard = serial();
        let scenario = Scenario::new("virt");
        let started = scenario.file("started.txt");
        let jobs = scenario.file("jobs.txt");
        let jobs_after = scenario.file("jobs-after.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}: > \"{}\"; sleep 6",
                    scenario.prologue(true),
                    shell_path(&started)
                ),
                &started,
                Inject::ConsoleCtrlZ,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
            Step::plain("fg"),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs_after))),
            Step::plain("echo alive"),
        ]);
        assert_stopped(&steps[0], "sleep 6 + ^Z");
        assert!(
            steps[0].elapsed < Duration::from_secs(5),
            "sleep ran to completion instead of stopping: {:?}",
            steps[0].elapsed
        );
        let notice = scenario.notice();
        assert!(
            notice.contains("Stopped") && notice.contains("sleep 6"),
            "the stop notice must print: {notice:?}"
        );
        let listed = read(&jobs);
        assert!(
            listed.contains("Stopped") && listed.contains("sleep 6"),
            "jobs must list the stopped sleep: {listed:?}"
        );
        assert_eq!(steps[2].status, 0, "fg resumes the sleeper to completion");
        assert!(
            !read(&jobs_after).contains("[1]"),
            "the resumed job leaves the table: {:?}",
            read(&jobs_after)
        );
        assert_eq!(steps[4].status, 0, "the session survives the ^Z");
    }

    /// The real-child arm: the outer shell's foreground child is a
    /// nested rubash; ^Z suspends it (not kills it), `jobs` lists it,
    /// and `fg` resumes it to completion.
    #[test]
    fn real_child_ctrl_z_stops_job_and_fg_resumes_it() {
        let _guard = serial();
        let scenario = Scenario::new("real");
        let started = scenario.file("started.txt");
        let jobs = scenario.file("jobs.txt");
        let jobs_after = scenario.file("jobs-after.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}: > \"{}\"; \"{}\" -c \"sleep 6\"",
                    scenario.prologue(true),
                    shell_path(&started),
                    rubash_exe().display()
                ),
                &started,
                Inject::ConsoleCtrlZ,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
            Step::plain("fg"),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs_after))),
        ]);
        assert_stopped(&steps[0], "real child + ^Z");
        assert!(
            steps[0].elapsed < Duration::from_secs(5),
            "the child ran to completion instead of stopping: {:?}",
            steps[0].elapsed
        );
        let notice = scenario.notice();
        assert!(
            notice.contains("Stopped") && notice.contains("sleep 6"),
            "the stop notice must print: {notice:?}"
        );
        assert!(
            read(&jobs).contains("Stopped"),
            "jobs must list the stopped child: {:?}",
            read(&jobs)
        );
        assert_eq!(steps[2].status, 0, "fg resumes the child to completion");
        assert!(
            !read(&jobs_after).contains("[1]"),
            "the resumed job leaves the table: {:?}",
            read(&jobs_after)
        );
    }

    /// fg's wait is the foreground job's wait (jobs.c:3917-3918, then
    /// jobs.c:3938 wait_for): a second ^Z while fg waits stops the job
    /// again — fg ends at 148 with the stop notice, `jobs` lists the
    /// job Stopped, and a second `fg` finishes it. Before the re-stop
    /// arm the job kept running while fg returned 148.
    #[test]
    fn ctrl_z_restops_the_job_under_fg() {
        let _guard = serial();
        let scenario = Scenario::new("restop");
        let started = scenario.file("started.txt");
        let resumed = scenario.file("resumed.txt");
        let jobs = scenario.file("jobs.txt");
        let jobs_after = scenario.file("jobs-after.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}: > \"{}\"; sleep 6",
                    scenario.prologue(true),
                    shell_path(&started)
                ),
                &started,
                Inject::ConsoleCtrlZ,
            ),
            Step::injected(
                format!(": > \"{}\"; fg", shell_path(&resumed)),
                &resumed,
                Inject::ConsoleCtrlZ,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
            Step::plain("fg"),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs_after))),
        ]);
        assert_stopped(&steps[0], "sleep 6 + ^Z");
        assert_stopped(&steps[1], "fg + ^Z");
        assert!(
            steps[1].elapsed < Duration::from_secs(4),
            "fg waited out the job instead of re-stopping it: {:?}",
            steps[1].elapsed
        );
        let notice = scenario.notice();
        assert!(
            notice.matches("Stopped").count() >= 2,
            "both stops must print the notice: {notice:?}"
        );
        let listed = read(&jobs);
        assert!(
            listed.contains("Stopped") && listed.contains("sleep 6"),
            "jobs must list the re-stopped job: {listed:?}"
        );
        assert_eq!(steps[3].status, 0, "the second fg finishes the job");
        assert!(
            !read(&jobs_after).contains("[1]"),
            "the finished job leaves the table: {:?}",
            read(&jobs_after)
        );
    }

    /// The console ^Z is not addressed to the shell, so a TSTP trap is
    /// never consulted: the job stops and the trap does not run (GNU:
    /// the terminal's SIGTSTP reaches only the foreground job's
    /// process group, jobs.c:2390/2400).
    #[test]
    fn console_ctrl_z_is_not_judged_by_a_shell_tstp_trap() {
        let _guard = serial();
        let scenario = Scenario::new("trap-console");
        let started = scenario.file("started.txt");
        let fired = scenario.file("fired.txt");
        let jobs = scenario.file("jobs.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}trap 'echo FIRED > \"{}\"' TSTP; : > \"{}\"; sleep 6",
                    scenario.prologue(true),
                    shell_path(&fired),
                    shell_path(&started)
                ),
                &started,
                Inject::ConsoleCtrlZ,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
            Step::plain("fg"),
        ]);
        assert_stopped(&steps[0], "trapped TSTP + console ^Z");
        assert!(
            read(&jobs).contains("Stopped"),
            "the job must stop despite the trap: {:?}",
            read(&jobs)
        );
        assert_eq!(steps[2].status, 0, "fg resumes the job to completion");
        assert!(
            !fired.exists(),
            "the shell's TSTP trap ran for a ^Z addressed to the job"
        );
    }

    /// A SIGTSTP addressed to the shell is the shell's own signal:
    /// with a trap set, the action runs at the boundary after the
    /// foreground command completes (trap.c deferral), and the job is
    /// never stopped by it.
    #[test]
    fn shell_addressed_tstp_runs_its_trap_and_never_stops_the_job() {
        let _guard = serial();
        let scenario = Scenario::new("trap-shell");
        let started = scenario.file("started.txt");
        let fired = scenario.file("fired.txt");
        let jobs = scenario.file("jobs.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}trap 'echo FIRED > \"{}\"' TSTP; : > \"{}\"; sleep 3",
                    scenario.prologue(true),
                    shell_path(&fired),
                    shell_path(&started)
                ),
                &started,
                Inject::ShellTstp,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
        ]);
        assert_eq!(steps[0].status, 0, "a shell-addressed TSTP stopped the job");
        assert!(
            steps[0].elapsed >= Duration::from_secs(2),
            "the sleep ended early: {:?}",
            steps[0].elapsed
        );
        assert!(
            !read(&jobs).contains("Stopped"),
            "no job may stop: {:?}",
            read(&jobs)
        );
        assert!(
            read(&fired).contains("FIRED"),
            "the TSTP trap action never ran"
        );
    }

    /// An untrapped SIGTSTP addressed to an interactive shell is
    /// ignored (jobs.c:4949-4957 SIG_IGN): the foreground sleep runs
    /// to completion and the rest of the line still runs — no 148
    /// discard, no stop.
    #[test]
    fn untrapped_shell_addressed_tstp_is_ignored_by_an_interactive_shell() {
        let _guard = serial();
        let scenario = Scenario::new("shell-tstp");
        let started = scenario.file("started.txt");
        let after = scenario.file("after.txt");
        let jobs = scenario.file("jobs.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}: > \"{}\"; sleep 3; echo \"after=$?\" > \"{}\"",
                    scenario.prologue(true),
                    shell_path(&started),
                    shell_path(&after)
                ),
                &started,
                Inject::ShellTstp,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
        ]);
        assert_eq!(steps[0].status, 0);
        assert_eq!(read(&after).trim(), "after=0", "the list was discarded");
        assert!(
            steps[0].elapsed >= Duration::from_secs(2),
            "the sleep ended early: {:?}",
            steps[0].elapsed
        );
        assert!(
            !read(&jobs).contains("Stopped"),
            "no job may stop: {:?}",
            read(&jobs)
        );
        assert!(!scenario.notice().contains("Stopped"));
    }

    /// With no foreground job the shell itself owns the terminal and
    /// ignores the ^Z: a builtin loop runs to its end and the rest of
    /// the line still runs (formerly a 148 discard at the next command
    /// boundary), and the dropped request never stops a later
    /// foreground command.
    #[test]
    fn ctrl_z_with_no_foreground_job_is_dropped() {
        let _guard = serial();
        let scenario = Scenario::new("builtins");
        let started = scenario.file("started.txt");
        let after = scenario.file("after.txt");
        let later = scenario.file("later.txt");
        let jobs = scenario.file("jobs.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}: > \"{}\"; end=$((SECONDS+3)); while [ \"$SECONDS\" -lt \"$end\" ]; do :; done; echo \"after=$?\" > \"{}\"",
                    scenario.prologue(true),
                    shell_path(&started),
                    shell_path(&after)
                ),
                &started,
                Inject::ConsoleCtrlZ,
            ),
            Step::plain(format!("sleep 1; echo \"later=$?\" > \"{}\"", shell_path(&later))),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
        ]);
        assert_eq!(steps[0].status, 0);
        assert_eq!(
            steps[0].accepted,
            Some(false),
            "the shell held the terminal, so the host must keep the key record"
        );
        assert_eq!(
            read(&after).trim(),
            "after=0",
            "the builtin loop was discarded"
        );
        assert_eq!(steps[1].status, 0);
        assert_eq!(read(&later).trim(), "later=0");
        assert!(
            steps[1].elapsed >= Duration::from_millis(800),
            "a stale ^Z stopped the next command: {:?}",
            steps[1].elapsed
        );
        assert!(
            !read(&jobs).contains("Stopped"),
            "no job may stop: {:?}",
            read(&jobs)
        );
    }

    /// The `wait` builtin's job is in the background; the ^Z goes to
    /// the shell, which ignores it, so the wait goes on and reports
    /// the job's own status (formerly a 148 discard). The background
    /// job is a nested rubash: a bare `sleep 3 &` would take the
    /// direct background spawn of the planted zero-byte `sleep.exe`.
    #[test]
    fn ctrl_z_during_the_wait_builtin_is_dropped() {
        let _guard = serial();
        let scenario = Scenario::new("wait");
        let started = scenario.file("started.txt");
        let waited = scenario.file("waited.txt");
        let steps = scenario.run(vec![Step::injected(
            format!(
                "{}\"{}\" -c \"sleep 3\" & : > \"{}\"; wait $!; echo \"w=$?\" > \"{}\"",
                scenario.prologue(true),
                rubash_exe().display(),
                shell_path(&started),
                shell_path(&waited)
            ),
            &started,
            Inject::ConsoleCtrlZ,
        )]);
        assert_eq!(steps[0].status, 0);
        assert_eq!(
            steps[0].accepted,
            Some(false),
            "the wait builtin holds no stop window, so the host keeps the record"
        );
        assert_eq!(read(&waited).trim(), "w=0", "the wait was interrupted");
        assert!(
            steps[0].elapsed >= Duration::from_secs(2),
            "wait returned before the job finished: {:?}",
            steps[0].elapsed
        );
    }

    /// Without the monitor option GNU's waitpid has no WUNTRACED
    /// (jobs.c:4077) and fg refuses the job (fg_bg.def:66); the engine
    /// drops the ^Z instead of stranding a suspended child.
    #[test]
    fn ctrl_z_without_monitor_is_dropped() {
        let _guard = serial();
        let scenario = Scenario::new("nomonitor");
        let started = scenario.file("started.txt");
        let after = scenario.file("after.txt");
        let jobs = scenario.file("jobs.txt");
        let steps = scenario.run(vec![
            Step::injected(
                format!(
                    "{}: > \"{}\"; sleep 3; echo \"after=$?\" > \"{}\"",
                    scenario.prologue(false),
                    shell_path(&started),
                    shell_path(&after)
                ),
                &started,
                Inject::ConsoleCtrlZ,
            ),
            Step::plain(format!("jobs > \"{}\"", shell_path(&jobs))),
        ]);
        assert_eq!(steps[0].status, 0);
        assert_eq!(
            steps[0].accepted,
            Some(false),
            "without the monitor option no stop window opens"
        );
        assert_eq!(read(&after).trim(), "after=0");
        assert!(
            steps[0].elapsed >= Duration::from_secs(2),
            "the sleep ended early: {:?}",
            steps[0].elapsed
        );
        assert!(
            !read(&jobs).contains("Stopped"),
            "no job may stop: {:?}",
            read(&jobs)
        );
        assert!(!scenario.notice().contains("Stopped"));
    }

    /// The Windows pipeline waits hold no stop window yet (owed: GNU
    /// stops the whole pipeline job). Until that arm lands, the floor
    /// this pins is that a ^Z never kills a foreground pipeline —
    /// formerly every member was tree-killed at 148 and the output
    /// lost. A pipeline stop arm will rewrite this pin to the stop.
    #[test]
    fn ctrl_z_never_kills_a_foreground_pipeline() {
        let _guard = serial();
        let scenario = Scenario::new("pipeline");
        let started = scenario.file("started.txt");
        let out = scenario.file("out.txt");
        let exe = rubash_exe().display().to_string();
        let steps = scenario.run(vec![Step::injected(
            format!(
                "{}: > \"{}\"; \"{exe}\" -c 'sleep 3; echo tail' | \"{exe}\" -c 'read -r l; echo \"got-$l\"' > \"{}\"",
                scenario.prologue(true),
                shell_path(&started),
                shell_path(&out)
            ),
            &started,
            Inject::ConsoleCtrlZ,
        )]);
        assert_eq!(steps[0].status, 0, "the ^Z ended the pipeline");
        assert_eq!(
            steps[0].accepted,
            Some(false),
            "the pipeline waits arm no window yet, so the record stays queued"
        );
        assert_eq!(
            read(&out).trim(),
            "got-tail",
            "the pipeline's output was lost"
        );
        assert!(
            steps[0].elapsed >= Duration::from_secs(2),
            "the pipeline ended early: {:?}",
            steps[0].elapsed
        );
    }
}

#[cfg(unix)]
mod unix_faces {
    use super::*;
    use rubash::api::{RunOptions, Session};

    /// The unix sleep is a real child since #3488: it still runs to
    /// natural completion with status 0.
    #[test]
    fn unix_sleep_still_completes() {
        let _guard = serial();
        let mut session = Session::builder().build().expect("session builds");
        let outcome = session
            .run("sleep 1; echo done", &RunOptions::default())
            .expect("run");
        assert_eq!(outcome.status, 0);
    }

    /// Run `script` (which writes `started` first) on an interactive
    /// session in a runner thread, call `inject` from the main thread
    /// once the run is inside its wait, and return the run's status,
    /// its elapsed time, and whether the session survived.
    fn run_with_injection(
        tag: &str,
        sleep_seconds: u64,
        inject: impl FnOnce() -> bool,
    ) -> (i32, Duration, i32) {
        let dir =
            std::env::temp_dir().join(format!("rubash-issue3467-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create unix scratch dir");
        let started = dir.join("started.txt");
        let started_text = started.display().to_string();
        let script = format!(": > \"{started_text}\"; sleep {sleep_seconds}");
        let runner = std::thread::spawn(move || {
            let mut session = Session::builder()
                .env("__RUBASH_INTERACTIVE", "1")
                .build()
                .expect("interactive session builds");
            let mut options = RunOptions::default();
            options.interactive = true;
            let t0 = Instant::now();
            let outcome = session.run(&script, &options).expect("run outcome");
            let elapsed = t0.elapsed();
            let after = session
                .run("echo alive", &RunOptions::default())
                .expect("session usable after");
            (outcome.status, elapsed, after.status)
        });
        let mut waited = Duration::ZERO;
        while !started.exists() {
            assert!(waited < Duration::from_secs(30), "run never started");
            std::thread::sleep(Duration::from_millis(25));
            waited += Duration::from_millis(25);
        }
        // Settle before injecting so the delivery arrives mid-wait,
        // while the real child is already spawned and the shell is
        // inside its wait — not before the sleep starts.
        std::thread::sleep(Duration::from_millis(1500));
        let _ = inject();
        let deadline = Instant::now() + SETTLE_LIMIT + Duration::from_secs(sleep_seconds);
        loop {
            if runner.is_finished() {
                break;
            }
            assert!(Instant::now() < deadline, "run never settled");
            std::thread::sleep(Duration::from_millis(50));
        }
        runner.join().expect("runner thread")
    }

    /// A self-queued TSTP on unix leaves a real-child sleep
    /// undisturbed: since #3488 the unix sleep is a real spawned
    /// child, and its wait is a blocking waitpid that never observes
    /// a mailbox TSTP (#3284) — only a real terminal ^Z delivered to
    /// the child's process group stops it, which is #2398's PTY
    /// territory. So the sleep runs to natural completion with
    /// status 0. (The Windows stop arms must not leak into this
    /// path.)
    #[test]
    fn unix_queued_tstp_leaves_real_child_sleep_undisturbed() {
        let _guard = serial();
        let (status, elapsed, alive) = run_with_injection("unix-queued", 30, || {
            let mut peer = Session::builder().build().expect("peer session builds");
            peer.inject_signal(20);
            false
        });
        assert_eq!(
            status, 0,
            "queued TSTP must not disturb a unix real-child sleep"
        );
        assert!(
            elapsed >= Duration::from_secs(29),
            "sleep ended early, as if the queued TSTP unwound it: {:?}",
            elapsed
        );
        assert_eq!(alive, 0, "session died on the queued TSTP");
    }

    /// The console face is a no-op on unix: the kernel delivers a real
    /// terminal ^Z to the foreground process group itself and waitpid
    /// reports the stop, so a host-side call must change nothing — and
    /// it answers false, because no engine-side window is ever open
    /// there for the host to consume its key record on.
    #[test]
    fn unix_console_ctrl_z_face_is_inert() {
        let _guard = serial();
        let mut answer = None;
        let (status, elapsed, alive) = run_with_injection("unix-console", 3, || {
            let accepted = rubash::script_driver::inject_console_ctrl_z();
            answer = Some(accepted);
            accepted
        });
        assert_eq!(
            answer,
            Some(false),
            "unix: the kernel owns the stop, so the face reports no acceptance"
        );
        assert_eq!(status, 0, "the console face disturbed a unix sleep");
        assert!(
            elapsed >= Duration::from_secs(2),
            "sleep ended early: {:?}",
            elapsed
        );
        assert_eq!(alive, 0);
    }
}
