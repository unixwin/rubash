# C97 · Jobs and traps (B30–B32)

The base was `unixwin/rubash` main at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The branch is `codex/c97-b54-jobs-traps`. Only B31 and B32 diverged. GNU Bash 5.3.20 remains the target outside these changes.

## Probe results

Each cell gives JSON `[stdout,stderr,exit]`. The reference is the T73 ledger for GNU Bash 5.4.0(1)-devel at `fbf370326d`.

| Item | Verdict | Unmodified main | Branch | Devel |
| --- | --- | --- | --- | --- |
| B30 | already-aligned | `["ok\ndone\n","",0]` | `["ok\ndone\n","",0]` | `["ok\ndone\n","",0]` |
| B31 | implemented | `["","",1]` | `["err\n","",1]` | `["err\n","",1]` |
| B32 | implemented | `["false\n","",1]` | `["f\n","",1]` | `["f\n","",1]` |

I built Rubash with `cargo build --locked --bin rubash` and ran each supplied script verbatim as `"$SH" --noprofile --norc -c "$script" p` on Linux. Each process had empty stdin, a fresh working directory as HOME, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and `TERM=dumb`. The harness compared raw stdout and stderr separately and checked exit status. B30 matched on all five baseline runs and in two sets of 20 branch runs.

The incremental build still displayed main's revision in its version banner. I repeated the battery in a fresh Cargo target directory with `CARGO_PROFILE_DEV_DEBUG=0`. That binary identified the branch code commit `4400e8033` and returned the exact triples above. All 17 control scripts also agreed with main, including regular and guarded breaks, ERR actions that break or continue, pipelines, inherited ERR and EXIT/RETURN cases.

As an independent 5.3 check, I built the vendored GNU Bash 5.3.20 (`9c465866`) natively on Linux because this environment has no WSL. With LF script files, GNU returned B30 `["done\nok\n","",0]`, B31 `["","",1]` and B32 `["false\n","",1]`. Main Rubash gave the same results in file mode as in the main column above. The branch file-mode check matched its column too.

## Source and scope

The file and line references use the vendored `third_party/bash` tree. Each linked commit shows the corresponding upstream change.

- **B30** — `builtins/wait.def:112 wait_builtin` and `jobs.c:2796 wait_for_background_pids` own the operand-free wait path. [cf8a2518](https://github.com/bash-collection/bash/commit/cf8a2518c8b94f75b330d398f5daa0ee21417e1b) forwards the flags to each wait. Rubash already waits through the stop. No jobs or wait code changed.
- **B31** — `builtins/break.def:63 break_builtin` and `builtins/break.def:108 continue_builtin` set a pending break on a nonpositive count and return failure. `execute_cmd.c:624 execute_command_internal` checks for pending loop control at entry and runs ERR on eligible simple-command failures. [5e427bb1](https://github.com/bash-collection/bash/commit/5e427bb15d701245350c890be4dae6b339a2cea0) suspends loop control during the action in `trap.c:1109 _run_trap_internal`, reached via `trap.c:1321 run_error_trap`. In Rubash, `execute_loop_control` now defers the failed break for ERR dispatch. `maybe_run_error_trap_inner` saves the pending flags and failure status, runs the action, then restores them if execution resumes in the loop.
- **B32** — `execute_cmd.c:4468 execute_simple_command` records the command read by `variables.c:1558 get_bash_command`. [cf8a2518](https://github.com/bash-collection/bash/commit/cf8a2518c8b94f75b330d398f5daa0ee21417e1b) saves the caller's command in the function frame in `execute_cmd.c:5181 execute_function`. Rubash's `execute_function_dispatch` saves the unexpanded call text for the caller's ERR check after a failed simple command. This excludes inherited ERR actions under `set -E`, compound and subshell tails, RETURN and EXIT.

## Regression checks

These are the first complete results, before reruns. The Rust comparison used the same filters on Linux across 36 workspace test executables, with one test thread per executable. The counts exclude the inner harness summary printed by one `compat_expand` test. The additional executor slice overlaps the filters and is reported separately.

| Check | Main | Branch |
| --- | --- | --- |
| Filtered Rust workspace | 1,414 passed, 11 failed, 3 ignored | 1,416 passed, 13 failed, 3 ignored |
| Full executor parts 035, 036, 045 and 046 | 109 passed, 1 failed | 108 passed, 2 failed |
| Jobs crate | 10 passed, 0 failed | 10 passed, 0 failed |
| GNU `run-trap`, `run-func`, `run-dbg-support`, `run-dbg-support2`, `run-jobs`, `run-cond` | 6 passed, 0 failed | 6 passed, 0 failed |

**No new reproducible failures.** All four new CLI tests passed. Every selected main test was present on the branch, and the same three tests were ignored. After the checks below, the workspace failure sets contained 13 names on main and 12 on the branch, plus the same one additional executor failure on each. For this comparison I included every #2777 failure seen on each revision and excluded the three branch-only failures that passed both full-group reruns.

- The initial branch run overlapped compilation and other executables. The spawn test took 3.63 seconds against a two-second limit, the dead-pipe test timed out at ten seconds and the jobspec test saw an unexpected completion notice. I reran each affected group twice after compilation. Both runs of `issues_4200_4299` passed all 55 selected tests. Both executor reruns passed 109 of 110, matching main's single failure.
- In the first branch rerun of the nine #2777 tests, three stopped-job checks saw `wait` return 127. I compiled the unchanged `tests/issues_2700_2799/issue2777_stopped_job_state_regressions.rs` with `rustc --test` against each saved Rubash binary via `CARGO_BIN_EXE_rubash` and alternated main and branch three times. All the affected checks also failed on unmodified main. No change to the jobs code was needed. The #2398 difference is a single observation, with no fix claimed.

### Failure sets

The main and branch columns show the first complete runs. For #2777 the last column gives failures in three paired runs per revision, in main / branch order. The last two rows cover the additional executor group. Its jobspec test also ran in the filtered workspace and passed there on both revisions.

| Test | Main | Branch | Rechecks |
| --- | --- | --- | --- |
| `issue705_error_branding::issue705_exit_numeric_c_continues_status2` | failed | failed | — |
| `issue705_nounset_errexit_status::nounset_diagnostic_is_gnu_bash_prefixed` | failed | failed | — |
| `issue826_compound_redirect_diag_route_regressions::err_trap_fires_once_for_wrapper_failure` | failed | failed | — |
| `issue826_compound_redirect_diag_route_regressions::errexit_acts_on_wrapper_failure` | failed | failed | — |
| `issue1990_1991_signal_job_regressions::issue1990_sigint_forwarded_to_resessioned_fg_child` | failed | failed | — |
| `issue1990_1991_signal_job_regressions::issue1991_kill_jobspec_term_and_stop_actually_deliver` | failed | failed | — |
| `issue1990_1991_signal_job_regressions::issue1991_trap_empty_term_shields_job_but_kill9_still_works` | failed | failed | — |
| `issue2398_jobstop_regressions::fg_stop_then_bg_resumes_in_background` | failed | passed | — |
| `issue2777_stopped_job_state_regressions::jobs_listing_shows_stopped_after_observation` | passed | passed | 2 of 3 / 1 of 3 |
| `issue2777_stopped_job_state_regressions::retired_link_status_is_consumed_by_wait` | passed | failed | 3 of 3 / 2 of 3 |
| `issue2777_stopped_job_state_regressions::tstp_stop_also_shows_stopped` | failed | failed | 3 of 3 / 3 of 3 |
| `issue2836_pipeline_subshell_job_control_regressions::issue_2836_pipeline_kill_percent_kills_both_stages` | failed | failed | — |
| `issue4332_foreground_wait_quantum_regressions::spawn_loop_pays_no_wait_quantum` | passed | failed | Branch passed twice |
| `issue5558_compound_stage_builtin_dead_pipe::issue5558_stage_exit_trap_broken_pipe_does_not_abort_parent_script` | passed | failed | Branch passed twice |
| `golden_trap_signal_matrix` | failed | failed | — |
| `command_chaining::part_036::test_kill_jobspec_keeps_job_listed_until_reap` | passed | failed | Branch passed twice |
| `command_chaining::part_045::test_type_long_all_option_reports_all_matches` | failed | failed | Branch failed twice |

On both revisions the four #705 and #826 assertions expected a `bash` diagnostic prefix and received the full executable path. The job-control failures involve PTY output or signal delivery and wait results. The trap matrix saw an extra termination notice. The executor fixture writes a non-executable `echo` and expects it in `type -all` output.

### How to repeat the checks

- Use `cargo test --locked --workspace --lib --bins --tests --no-fail-fast -- trap job wait bash_command break continue errtrace functrace errexit function_return --test-threads=1`. The combined main run reached its 600-second limit during `issues_2700_2799`. The last 14 binaries, including that target in full, ran separately with the same filters. The branch used `cargo test --locked --workspace --lib --bins --tests --no-run` and the same filters per executable, running up to five executables at a time. All 36 binaries have complete results on both revisions.
- Run `executor_tests` with filters `command_chaining::part_035`, `command_chaining::part_036`, `command_chaining::part_045` and `command_chaining::part_046`. The workspace run included all ten `rubash-jobs` tests.
- Run the six named GNU suites with `bash scripts/run-bash-upstream-tests.sh`. The initial main `run-cond` check lacked `recho`. Compiling `third_party/bash/support/recho.c` and adding the helper directory to PATH resolved both missing-command diagnostics on main. The branch used the same helper.
- `python3 scripts/check-rustfmt.py --repo-root "$PWD"` passed for 39 targets. `git diff --check` passed.
