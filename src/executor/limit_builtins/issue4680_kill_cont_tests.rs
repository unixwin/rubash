use super::*;

fn spawn_idle_child() -> std::process::Child {
    #[cfg(windows)]
    {
        std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn ping")
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("sleep")
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn sleep")
    }
}

#[test]
fn issue4680_kill_cont_jobspec_without_killpg_flips_stopped_job_to_running_immediately() {
    let mut exec = Executor::new();
    exec.shell_state
        .env_vars
        .insert("__RUBASH_SETOPT_monitor".to_string(), "1".to_string());

    // Spawn a real live child so kill_single_operand delivers SIGCONT to a valid PID.
    let mut child = spawn_idle_child();
    let pid = child.id();

    // Simulate the non-Unix (Windows) job-control entry shape: job_control=true,
    // no POSIX pgrp (pgrp=0), so execution bypasses the Unix killpg arm and must
    // flow through the member walk with group_jobspec=true.
    let job_id = exec.shell_state.job_table.register_process_with_stages(
        pid,
        "sleep 30".to_string(),
        true,
        0,
        vec!["sleep 30".to_string()],
    );
    exec.shell_state.job_table.set_job_control(pid, true);
    exec.shell_state
        .job_table
        .mark_stopped(pid, Some(crate::signals::SIGTSTP_NUMBER));
    assert!(exec.shell_state.job_table.job_recorded_stopped(pid));

    let cmd = CommandNode {
        words: vec![
            "kill".to_string(),
            "-s".to_string(),
            "CONT".to_string(),
            format!("%{job_id}"),
        ],
        ..CommandNode::default()
    };
    let status = exec
        .execute_tracked_background_kill(&cmd)
        .expect("kill -s CONT %job succeeds");

    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(status, Some(0));
    assert!(
        !exec.shell_state.job_table.job_recorded_stopped(pid),
        "kill -s CONT %job on a job-control stopped job must flip state to Running immediately"
    );
    let job = exec
        .shell_state
        .job_table
        .jobs
        .get(&job_id)
        .expect("job still tracked");
    assert_eq!(job.state, crate::jobs::ProcessState::Running);
}

#[test]
fn issue4680_kill_cont_by_bare_pid_keeps_deferred_running_semantics() {
    let mut exec = Executor::new();
    exec.shell_state
        .env_vars
        .insert("__RUBASH_SETOPT_monitor".to_string(), "1".to_string());

    let mut child = spawn_idle_child();
    let pid = child.id();

    exec.shell_state.job_table.register_process_with_stages(
        pid,
        "sleep 30".to_string(),
        true,
        0,
        vec!["sleep 30".to_string()],
    );
    exec.shell_state.job_table.set_job_control(pid, true);
    exec.shell_state
        .job_table
        .mark_stopped(pid, Some(crate::signals::SIGTSTP_NUMBER));

    let cmd = CommandNode {
        words: vec![
            "kill".to_string(),
            "-s".to_string(),
            "CONT".to_string(),
            pid.to_string(),
        ],
        ..CommandNode::default()
    };
    let status = exec
        .execute_tracked_background_kill(&cmd)
        .expect("kill -s CONT pid succeeds");

    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(status, Some(0));
    assert!(
        exec.shell_state.job_table.job_recorded_stopped(pid),
        "bare PID kill -s CONT must keep deferred Running semantics (rubash#4097)"
    );
}
