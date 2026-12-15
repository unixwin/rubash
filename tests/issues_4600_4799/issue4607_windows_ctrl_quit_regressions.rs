//! rubash#4607 — [interactive][signals] Console `Ctrl-\` (`SIGQUIT`)
//! foreground delivery surface: `script_driver::inject_console_ctrl_quit` +
//! Windows foreground quit arms (companion to niubash#1215 DT3, mirroring
//! rubash#3467's `inject_console_ctrl_z`).

use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn issue4607_idle_prompt_drops_console_ctrl_quit() {
    let _guard = serial();
    assert!(
        !rubash::script_driver::inject_console_ctrl_quit(),
        "with no foreground wait active, Ctrl-\\ must be dropped (interactive SIG_IGN)"
    );
}

#[cfg(windows)]
mod windows_faces {
    use super::*;
    use rubash::api::{Flow, RunOptions, Session};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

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
            std::env::temp_dir().join(format!("rubash-issue4607-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create issue4607 scratch dir");
        dir
    }

    fn shell_path(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    struct Step {
        script: String,
        inject_marker: Option<PathBuf>,
    }

    struct StepOutcome {
        status: i32,
        flow: Flow,
        accepted: Option<bool>,
    }

    fn run_steps(dir: &Path, steps: Vec<Step>) -> Vec<StepOutcome> {
        let bin_dir = dir.join("bin");
        std::fs::create_dir_all(&bin_dir).expect("create fake bin dir");
        std::fs::write(bin_dir.join("sleep.exe"), b"").expect("plant sleep.exe");
        let inherited_path = std::env::var("PATH").unwrap_or_default();
        let path_env = format!("{};{}", bin_dir.display(), inherited_path);

        let mut scripts: Vec<String> = steps.iter().map(|s| s.script.clone()).collect();
        scripts.push("kill -9 $(jobs -p) 2>/dev/null; :".to_string());
        let injections: Vec<(usize, PathBuf)> = steps
            .into_iter()
            .enumerate()
            .filter_map(|(idx, s)| s.inject_marker.map(|m| (idx, m)))
            .collect();

        let current = Arc::new(AtomicUsize::new(usize::MAX));
        let runner_current = Arc::clone(&current);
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
                let outcome = session
                    .run(script, &options)
                    .expect("every step returns an outcome");
                outcomes.push(StepOutcome {
                    status: outcome.status,
                    flow: outcome.flow,
                    accepted: None,
                });
            }
            runner_current.store(usize::MAX, Ordering::SeqCst);
            outcomes.pop();
            outcomes
        });

        let mut answers: Vec<(usize, bool)> = Vec::new();
        for (index, marker) in injections {
            let begun = Instant::now();
            while !marker.exists() {
                assert!(
                    begun.elapsed() < Duration::from_secs(30) && !runner.is_finished(),
                    "step {index} never reached its wait (marker {})",
                    marker.display()
                );
                std::thread::sleep(Duration::from_millis(25));
            }
            std::thread::sleep(Duration::from_millis(800));
            assert_eq!(
                current.load(Ordering::SeqCst),
                index,
                "step {index} ended before Ctrl-\\ injection"
            );
            answers.push((index, rubash::script_driver::inject_console_ctrl_quit()));
        }

        let mut outcomes = runner.join().expect("runner thread panicked");
        for (index, accepted) in answers {
            outcomes[index].accepted = Some(accepted);
        }
        outcomes
    }

    #[test]
    fn issue4607_windows_virtual_sleep_ctrl_quit_kills_job_with_131_and_quit_notice() {
        let _guard = serial();
        let dir = scratch("vsleep");
        let marker = dir.join("ready");
        let err_file = dir.join("err.txt");
        let alive_file = dir.join("alive.txt");
        let outcomes = run_steps(
            &dir,
            vec![
                Step {
                    script: format!(
                        "exec 2>{}\n: > {}\nsleep 30",
                        shell_path(&err_file),
                        shell_path(&marker),
                    ),
                    inject_marker: Some(marker),
                },
                Step {
                    script: format!("echo ALIVE > {}", shell_path(&alive_file)),
                    inject_marker: None,
                },
            ],
        );
        assert_eq!(outcomes[0].accepted, Some(true));
        assert_eq!(outcomes[0].status, 131);
        assert_eq!(outcomes[0].flow, Flow::Completed);
        assert!(
            read(&err_file).contains("Quit"),
            "expected Quit notice on stderr, got: {:?}",
            read(&err_file)
        );
        assert_eq!(outcomes[1].status, 0);
        assert_eq!(read(&alive_file).trim(), "ALIVE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue4607_windows_quit_trap_not_fired_on_fg_ctrl_quit() {
        let _guard = serial();
        let dir = scratch("trap-action");
        let marker = dir.join("ready");
        let err_file = dir.join("err.txt");
        let trap_file = dir.join("trap.txt");
        let outcomes = run_steps(
            &dir,
            vec![Step {
                script: format!(
                    "exec 2>{}\ntrap 'echo FIRED > {}' QUIT\n: > {}\nsleep 30",
                    shell_path(&err_file),
                    shell_path(&trap_file),
                    shell_path(&marker),
                ),
                inject_marker: Some(marker),
            }],
        );
        assert_eq!(outcomes[0].accepted, Some(true));
        assert_eq!(outcomes[0].status, 131);
        assert_eq!(outcomes[0].flow, Flow::Completed);
        assert!(
            read(&err_file).contains("Quit"),
            "expected Quit notice on stderr, got: {:?}",
            read(&err_file)
        );
        assert!(
            !trap_file.exists(),
            "shell QUIT trap must not fire on foreground job SIGQUIT death"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue4607_windows_trap_ignore_suppresses_and_trap_reset_restores_ctrl_quit() {
        let _guard = serial();
        let dir = scratch("trap-ign-reset");
        let marker1 = dir.join("ready1");
        let marker2 = dir.join("ready2");
        let err_file = dir.join("err.txt");
        let outcomes = run_steps(
            &dir,
            vec![
                Step {
                    script: format!(
                        "exec 2>{}\ntrap '' QUIT\n: > {}\nsleep 2",
                        shell_path(&err_file),
                        shell_path(&marker1),
                    ),
                    inject_marker: Some(marker1),
                },
                Step {
                    script: format!("trap - QUIT\n: > {}\nsleep 30", shell_path(&marker2),),
                    inject_marker: Some(marker2),
                },
            ],
        );
        assert_eq!(
            outcomes[0].accepted,
            Some(false),
            "trap '' QUIT must suppress foreground Ctrl-\\"
        );
        assert_eq!(outcomes[0].status, 0);
        assert_eq!(
            outcomes[1].accepted,
            Some(true),
            "trap - QUIT must restore foreground Ctrl-\\"
        );
        assert_eq!(outcomes[1].status, 131);
        assert!(
            read(&err_file).contains("Quit"),
            "expected Quit notice after trap - QUIT, got: {:?}",
            read(&err_file)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue4607_windows_external_child_ctrl_quit_kills_with_131_and_quit_notice() {
        let _guard = serial();
        let dir = scratch("ext");
        let marker = dir.join("ready");
        let err_file = dir.join("err.txt");
        let exe = shell_path(&rubash_exe());
        let outcomes = run_steps(
            &dir,
            vec![Step {
                script: format!(
                    "exec 2>{}\n: > {}\n\"{}\" -c 'sleep 30'",
                    shell_path(&err_file),
                    shell_path(&marker),
                    exe,
                ),
                inject_marker: Some(marker),
            }],
        );
        assert_eq!(outcomes[0].accepted, Some(true));
        assert_eq!(outcomes[0].status, 131);
        assert_eq!(outcomes[0].flow, Flow::Completed);
        assert!(
            read(&err_file).contains("Quit"),
            "expected Quit notice on stderr, got: {:?}",
            read(&err_file)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
