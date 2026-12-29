use super::*;

#[test]
fn pipeline_pgrp_is_recorded_for_jobs_x_substitution() {
    // GNU jobs.c:649 `newjob->pgrp = pipeline_pgrp`: `jobs -x` substitutes
    // the recorded pgrp (builtins/jobs.def execute_list_with_replacements),
    // not the job pid (rubash#1096).
    let mut table = JobTable::default();
    let job = table.register_pipeline(vec![10, 11], "producer | consumer", true, 99);
    assert_eq!(table.jobs[&job].pgrp, 99);
    let solo = table.register_process(42, "sleep", true, 42);
    assert_eq!(table.jobs[&solo].pgrp, 42);
}

#[test]
fn completion_can_be_waited_explicitly_after_reaping() {
    let mut table = JobTable::default();
    table.register_process(42, "sleep", true, 42);
    table.reap_finished([(42, 7)]);
    assert_eq!(table.wait_pid(42), Some(7));
}

#[test]
fn jobspecs_resolve_in_job_order() {
    let mut table = JobTable::default();
    let first = table.register_process(1, "one", true, 1);
    let second = table.register_process(2, "two", true, 2);
    assert_eq!(table.resolve_jobspec("%+"), JobspecMatch::Job(second));
    assert_eq!(table.resolve_jobspec("%-"), JobspecMatch::Job(first));
    assert_eq!(table.resolve_jobspec("%1"), JobspecMatch::Job(first));
}

#[test]
fn name_jobspecs_count_matches_like_get_job_by_name() {
    // GNU builtins/common.c:632-684: two jobs matching `%?pat` or
    // `%pat` is DUP_JOB, reported as `{name}: ambiguous job spec`;
    // a single match resolves newest-first (rubash#1302).
    let mut table = JobTable::default();
    table.register_process(1, "sleep 50", true, 1);
    let second = table.register_process(2, "sleep 51", true, 2);
    assert_eq!(table.resolve_jobspec("%?sleep"), JobspecMatch::Ambiguous);
    assert_eq!(table.resolve_jobspec("%sleep"), JobspecMatch::Ambiguous);
    // strcasestr — the `%?` form folds case.
    assert_eq!(table.resolve_jobspec("%?SLEEP"), JobspecMatch::Ambiguous);
    assert_eq!(table.resolve_jobspec("%?51"), JobspecMatch::Job(second));
    assert_eq!(table.resolve_jobspec("%?zzz"), JobspecMatch::NoMatch);
}

#[test]
fn name_jobspec_match_beyond_first_stage_is_self_ambiguous() {
    // common.c:656-679: the matched `p` is not advanced before `job`
    // is checked, so a match on any stage other than j->pipe makes
    // the job ambiguous with itself (`sleep 50 | sleep 51` + `%?51`),
    // while a first-stage match counts once (`%?sleep` resolves).
    let mut table = JobTable::default();
    let job = table.register_process_with_stages(
        1,
        "sleep 50 | sleep 51",
        true,
        1,
        vec!["sleep 50".to_string(), "sleep 51".to_string()],
    );
    assert_eq!(table.resolve_jobspec("%?sleep"), JobspecMatch::Job(job));
    assert_eq!(table.resolve_jobspec("%?51"), JobspecMatch::Ambiguous);
    assert_eq!(table.resolve_jobspec("%sleep"), JobspecMatch::Job(job));
}

#[test]
fn pipeline_state_waits_for_all_processes_and_uses_last_status() {
    let mut table = JobTable::default();
    let job = table.register_pipeline(vec![10, 11], "producer | consumer", true, 10);
    assert_eq!(table.jobs[&job].state, ProcessState::Running);
    table.mark_completed(10, 3);
    assert_eq!(table.jobs[&job].state, ProcessState::Running);
    table.mark_completed(11, 7);
    assert_eq!(table.jobs[&job].state, ProcessState::Completed);
    assert_eq!(table.jobs[&job].exit_status, Some(7));
}

#[test]
fn stopped_and_continued_processes_update_job_state() {
    let mut table = JobTable::default();
    let job = table.register_process(20, "sleep", true, 20);
    table.mark_stopped(20, Some(19));
    assert_eq!(table.jobs[&job].state, ProcessState::Stopped);
    assert_eq!(table.jobs[&job].stop_signal, Some(19));
    table.mark_running(20);
    assert_eq!(table.jobs[&job].state, ProcessState::Running);
    assert_eq!(table.jobs[&job].stop_signal, None);
}

#[test]
fn removing_a_job_clears_pid_and_current_previous_indexes() {
    let mut table = JobTable::default();
    let first = table.register_process(30, "first", true, 30);
    table.register_process(31, "second", true, 31);
    assert!(table.remove_job_by_pid(31));
    assert!(!table.pid_to_job.contains_key(&31));
    assert_eq!(table.resolve_jobspec("%+"), JobspecMatch::Job(first));
    assert_eq!(table.resolve_jobspec("%1"), JobspecMatch::Job(first));
    assert!(table.remove_job(first));
    assert!(table.jobs.is_empty());
}

#[test]
fn drained_current_marker_jobspecs_report_no_match() {
    // rubash#3638: common.c:727 returns js.j_current VERBATIM for
    // `%%`/`%+`/`%` — there is no newest-job fallback — and the
    // caller-side INVALID_JOB (jobs.h:115) rejects NO_JOB. After
    // reset_current clears both markers (every remaining entry is
    // dead) the spec resolves to nothing even while a
    // dead-but-notified entry still occupies the table, so `wait
    // %%` after the table drains reports "no such job".
    let mut table = JobTable::default();
    table.register_process(1, "one", true, 1);
    table.register_process(2, "two", true, 2);
    table.mark_completed(1, 0);
    table.mark_job_waited_by_pid(1);
    table.mark_completed(2, 0);
    // The `wait %2` cleanup pass: job1 (the previous marker)
    // leaves and reset_current finds no stopped/running candidate,
    // clearing current and previous while job2's corpse remains.
    table.cleanup_dead_jobs();
    assert_eq!(table.current_job(), None);
    assert_eq!(table.previous_job(), None);
    assert!(table.jobs.contains_key(&2));
    table.mark_job_waited_by_pid(2);
    assert_eq!(table.resolve_jobspec("%%"), JobspecMatch::NoMatch);
    assert_eq!(table.resolve_jobspec("%+"), JobspecMatch::NoMatch);
    assert_eq!(table.resolve_jobspec("%"), JobspecMatch::NoMatch);
    assert_eq!(table.resolve_jobspec("%-"), JobspecMatch::NoMatch);
    // The corpse still answers its numeric spec: GNU keeps the
    // slot until the next cleanup_dead_jobs (jobs.c:1303).
    assert_eq!(table.resolve_jobspec("%2"), JobspecMatch::Job(2));
}

#[test]
fn wait_minus_removes_job_but_retains_explicit_pid_status() {
    let mut table = JobTable::default();
    let job = table.register_process(40, "false", true, 40);
    table.mark_completed(40, 1);
    assert!(table.remove_job_by_pid_preserve_status(40));
    assert!(!table.jobs.contains_key(&job));
    assert_eq!(table.completed_statuses.get(&40), Some(&1));
    assert_eq!(table.pid_to_job.get(&40), None);
    assert_eq!(table.wait_pid(40), Some(1));
}
