# Independent verification of [rubash #5484](https://github.com/unixwin/rubash/pull/5484) · [#4203](https://github.com/unixwin/rubash/issues/4203)

**PASS for the pin-census restoration on this Linux host.** The PR restores exactly 331 runnable tests across 26 modules without dropping any selected test or admitting any retained exclusion. On main the direct run had **200 passes and 131 failures**. On the PR **all 331 passed** both directly and in the full integration targets. All 39 neighboring tests passed on both revisions. The four PTY modules passed all 80 stress executions on the PR.

The combined run of the six full targets failed on both revisions. The PR's 50 failures and one timeout are all outside the restored set. This verdict covers the change to census membership and the fixtures. The GitHub Actions runner and other platforms remain unverified.

## What CI selects

Both `bash scripts/test-pin-exclusions.sh` and `bash scripts/ci-run-pin-stems.sh --validate` exited 0 on both revisions. I also ran `bash scripts/ci-run-pin-stems.sh --list --locked --message-format json` on each. I compared the set of matching, non-ignored tests by binary ID and full name. A second listing after the test runs gave identical membership on each revision.

| Measured property | Main | PR |
|---|---:|---:|
| Integration targets listed | 22 | 22 |
| Excluded whole targets | 4 | 4 |
| Excluded modules | 46 | 20 |
| Runnable tests in the census | 13,977 | 14,308 |
| Restored names selected | 0 of 331 | 331 of 331 |
| Tests selected through a retained exclusion | 0 | 0 |
| Neighbor tests selected | 39 | 39 |

The difference in the two sets exactly equals the runnable names independently enumerated in the 26 modules. The six binaries contained the same 9,965 runnable names before and after. The main problem was missing coverage even for tests already passing when explicitly run. I enumerated the whole census and executed the six affected targets.

## Scope and method

I ran `git fetch origin pull/5484/head`, read the PR description and reviewed the complete diff. The fetched head `b5606b0c8cbf4c0f5342e6170fb4b82fef5faef7` has one parent, the remote main I tested, `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The 31 changed files comprise the exclusions file, 24 test modules, five integration roots and a new helper. The other two restored modules have unchanged source. This is a test and CI change. The diff leaves production code, Cargo files, CI workflows and nextest configuration untouched. No performance or refactoring checks apply.

I built both detached worktrees from scratch with `cargo build --locked`, using separate target directories and the same submodule revision. This host ran Debian 13.7 x86_64, rustc 1.101.0, Cargo 1.101.0, nextest 0.9.154, GNU coreutils 9.7 and util-linux script 2.41.5. I used `LC_ALL=C.UTF-8`, with `BASH_ENV`, `WINUXSH_ROOT` and `TMPDIR` unset except for the explicit temporary-directory controls. Any host-shell comparisons inside the integration suite are **UNCALIBRATED** against **GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**. The comparison here is between rubash revisions. The new helper launches rubash with `argv[0]` set to `bash` on Unix.

I derived the restored selectors by taking the difference of the active exclusion keys. Each direct nextest filter paired the exact binary ID with an anchored module prefix. The focused, broad and stress runs used the CI profile with eight workers, no fail-fast, zero retries and the repository's time limits. I counted completed cases by binary and full test name. The focused invocation exited 100 on main and 0 on the PR. Both neighboring invocations exited 0. Nextest warned on both revisions about the same two unsupported `timeout` keys for long tests. The repository's `slow-timeout` settings remained in place.

## Isolated failures

I replayed these eight tests one at a time with the built libtest executables and `--exact`. Every row failed on main (exit 101) and passed on the PR (exit 0). These replays are separate from the module totals. Byte escapes in the evidence show literal newlines or non-ASCII bytes.

| Test | Main observation | PR observation |
|---|---|---|
| #381 `newline_empty_case_then_stray_paren_errors` | Replacing the expected prefix in the absolute executable name left `…/target/debug/ruline 2` in both messages. | Both lines start with `line 2` after the existing fixture conversion. |
| #423 `interactive_cd_and_child_on_one_line_reports_new_dir` | Empty child stdout. The companion cross-line case logged `target/debug/bash: No such file or directory`. | The built rubash child reports a path ending in `sub2`. Both cwd tests pass. |
| #1496 `write_errors_name_the_command` | External stderr was `echo: write error: No space left on device\n`. The pin required `/bin/echo:`. | The test matches the external line to direct `/bin/echo` (exit 1) and checks the full builtin lines at 1 and 3. |
| #705 `issue705_exit_too_many_c_mode_stops_with_prolog` | Absolute binary path before `: line 1: exit: too many arguments\n`. | Exact `bash:` prefix and the same error text. |
| #2246 `if_redirect_failure_not_flipped` | Absolute path before `: line 1: /nonexistent_dir/f: No such file or directory\n`. | The diagnostic starts with `bash:`, stdout is `rc=1\n` and the script exits 0. |
| #2750 `issue2750_glued_semicolon_follower` | All three error lines had the executable path before `: -c: line 1:`. | All three match the `bash: -c: line 1:` fixture. |
| #2662 `read_d_high_byte_delimiter_file_redirect_control` | With no parent `TMPDIR`, the shell returned 1 instead of 0. | The private file gives status 0 and `file=<a> rc=0\n`. |
| Oils `test_dash_ef` | Actual `same\nsame\ndifferent\ndifferent\n` disagreed with a fixture expecting only one `same`. | The Rust fixture creates a hard link. Both identity checks and both negative checks pass with empty stderr. |

### Harness controls

- **Invocation name.** I ran the #381 malformed case through each rubash executable with three choices of `argv[0]`. Every invocation exited 2 with empty stdout. Each stderr line used the supplied path, `bash` or `custom-name` respectively. This confirms the effect at process launch.
- **Pre-existing glob match.** I seeded `issue391-probe/a` under a temporary root containing spaces. Main's `no_match_bracket_pattern_stays_one_literal_element` produced `<a>\n` instead of `<[a b]*>\n` and left `e` and `probe.sh` beside `a`. The PR passed and left only `a` there.
- **Pre-existing delimiter file.** With a writable parent `TMPDIR`, #2662 passed on both. Main replaced the parent's `delim.bin` contents with `a\x80b\x80`. The PR preserved `sentinel` byte for byte.
- **Ctrl-C assertion sensitivity.** I compiled the assertion block from each #1639 module verbatim with synthetic transcripts ending in `NEXT_130`. Both blocks accepted a single input echo on both revisions. A doubled input echo alone panicked on main and passed on the PR. Adding a standalone `AFTER_READ` after both echoes or omitting the typed command entirely still caused a panic on both revisions. Main's live subshell and loop failures showed two copies of the typed line and `NEXT_130`. The synthetic check isolates the assertion from PTY timing.

## Restored modules

Each row is one module file, identified by its Rust stem. #1825 and #2624 were restored by removing only their filters. The two right columns give **passed / failed** in the direct run. The binary comes from the integration root, which can include source files from a different numbered directory. The new `tests/common/bash_command.rs` helper has no standalone tests. The five edited roots compile it on the PR.

| Integration binary | Module | Main | PR |
|---|---|---:|---:|
| `compat_expand` | `oils_spec_array_regressions` | 56 / 8 | 64 / 0 |
| `compat_expand` | `oils_spec_bracket_shift_regressions` | 31 / 12 | 43 / 0 |
| `issues_0001_0399` | `issue381_empty_case_stray_delimiter_regressions` | 4 / 3 | 7 / 0 |
| `issues_0001_0399` | `issue390_parse_error_wording_regressions` | 1 / 8 | 9 / 0 |
| `issues_0001_0399` | `issue391_compound_bracket_elements_regressions` | 1 / 4 | 5 / 0 |
| `issues_0001_0399` | `issue413_caseerr_batch2_regressions` | 2 / 4 | 6 / 0 |
| `issues_0001_0399` | `issue423_interactive_cd_child_cwd_regressions` | 0 / 2 | 2 / 0 |
| `issues_0001_0399` | `issue518_redirect_message_regressions` | 3 / 3 | 6 / 0 |
| `issues_1000_1299` | `issue1496_write_error_diag_regressions` | 0 / 1 | 1 / 0 |
| `issues_1000_1299` | `issue635_export_abort_regressions` | 7 / 6 | 13 / 0 |
| `issues_1000_1299` | `issue636_atstar_compound` | 3 / 6 | 9 / 0 |
| `issues_1000_1299` | `issue637_eval_discard` | 4 / 5 | 9 / 0 |
| `issues_1000_1299` | `issue705_error_branding` | 16 / 9 | 25 / 0 |
| `issues_1000_1299` | `issue705_nounset_errexit_status` | 3 / 1 | 4 / 0 |
| `issues_1000_1299` | `issue826_compound_redirect_diag_route_regressions` | 3 / 9 | 12 / 0 |
| `issues_1000_1299` | `issue860_assoc_empty_key_regressions` | 6 / 11 | 17 / 0 |
| `issues_1500_1699` | `issue1639_1640_interactive_sigint_regressions` | 6 / 1 | 7 / 0 |
| `issues_1500_1699` | `issue1639_read_loop_eval_discard_regressions` | 2 / 1 | 3 / 0 |
| `issues_1500_1699` | `issue1825_wait_sigint_discard_regressions` | 2 / 0 | 2 / 0 |
| `issues_2000_2299` | `issue2246_compound_redirect_entry_binding_regressions` | 28 / 2 | 30 / 0 |
| `issues_2700_2799` | `issue2624_kill_jobspec_group_delivery_regressions` | 4 / 0 | 4 / 0 |
| `issues_2700_2799` | `issue2662_read_high_byte_delimiter` | 11 / 1 | 12 / 0 |
| `issues_2700_2799` | `issue2739_continuation_error_attribution_regressions` | 3 / 1 | 4 / 0 |
| `issues_2700_2799` | `issue2741_2742_if_loop_head_attribution_regressions` | 2 / 7 | 9 / 0 |
| `issues_2700_2799` | `issue2747_function_body_attribution_regressions` | 1 / 7 | 8 / 0 |
| `issues_2700_2799` | `issue2750_conditional_followon_attribution_regressions` | 1 / 19 | 20 / 0 |
| **Total** |  | 200 / 131 | 331 / 0 |

## Neighbors outside the PR

These unchanged modules cover a case command piped to another stage, end-of-options handling including a missing script, function input redirection after a directory change, and arithmetic `for` header errors. The counts are passed / failed.

| Integration binary | Module | Main | PR |
|---|---|---:|---:|
| `issues_0001_0399` | `issue385_case_pipeline_stage_regressions` | 7 / 0 | 7 / 0 |
| `issues_1000_1299` | `issue705_dashdash_separator` | 5 / 0 | 5 / 0 |
| `issues_2000_2299` | `issue2240_function_input_redirect_cwd_regressions` | 14 / 0 | 14 / 0 |
| `issues_2700_2799` | `issue2749_arith_for_attribution_regressions` | 13 / 0 | 13 / 0 |
| **Total** |  | 39 / 0 | 39 / 0 |

## Complete integration targets

I also ran the six integration binaries without a name filter, including cases kept out of the census. The selected columns show how many cases from each target the census would run. Counts under **full** are **passed / failed / timed out**. Both invocations exited 100. Each ran 9,965 of 9,969 discovered tests. The same four ignored cases in `issues_1000_1299` were outside the restored modules.

| Target | Selected on main | Selected on PR | Full main | Full PR |
|---|---:|---:|---:|---:|
| `compat_expand` | 462 | 569 | 627 / 31 / 1 | 647 / 11 / 1 |
| `issues_0001_0399` | 1,335 | 1,370 | 1,355 / 35 / 0 | 1,378 / 12 / 0 |
| `issues_1000_1299` | 1,190 | 1,280 | 1,263 / 51 / 2 | 1,310 / 6 / 0 |
| `issues_1500_1699` | 1,425 | 1,437 | 1,468 / 7 / 1 | 1,473 / 3 / 0 |
| `issues_2000_2299` | 1,794 | 1,824 | 1,832 / 4 / 0 | 1,834 / 2 / 0 |
| `issues_2700_2799` | 3,190 | 3,247 | 3,234 / 54 / 0 | 3,272 / 16 / 0 |
| **Total** | **9,396** | **9,727** | **9,779 / 182 / 4** | **9,914 / 50 / 1** |

Within this run, the restored subset went from **201 passed / 130 failed** to **331 passed / 0 failed**. Main's focused run differed in #391 and the #1639 interactive SIGINT module. All 39 neighbors also passed in the full runs.

Of the PR's 50 failed tests, 46 remain excluded. The sole nextest timeout (`multi_session_isolation_matrix`) also remains excluded. The four remaining failures were already selected on main. The fractional read timeout (#280) and Bats ledger (#2212) failed on both revisions. The Bats driver recorded internal timeouts and missing verdicts, counted as one failed Rust test per run. The other two selected failures were #1494 and #3300, examined below. The CI profile already allows retries for #3300. I disabled retries throughout so the initial failures stay visible.

The totals follow nextest's reporting. The unrelated #2905 bash-completion test returned success through its own skip path. None of the Python interpreters probed by its driver could import pytest. No restored case was ignored. The PTY prerequisite `script --version` succeeded and the PTY cases ran. A final process check found no active test runners or rubash processes. PID 1 still owned defunct entries for exited rubash and script processes.

### PTY stress

I repeated the same 16 tests from both #1639 modules, #1825 and #2624 five times per build, with eight workers. Each entry shows passed / failed.

| Build | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Total |
|---|---:|---:|---:|---:|---:|---:|
| Main | 14 / 2 | 14 / 2 | 15 / 1 | 15 / 1 | 13 / 3 | 71 / 9 |
| PR | 16 / 0 | 16 / 0 | 16 / 0 | 16 / 0 | 16 / 0 | 80 / 0 |

All nine main failures came from #1639. Each failing transcript contained the typed command twice and `NEXT_130`. Removing both verbatim echoes left no forbidden marker. The unchanged #1825 and #2624 modules passed every round on both builds.

### Failures seen only on the PR in the full run

Outside the restored set, 45 failures and one timeout were common to both runs. Ten cases failed or timed out only on main. Five failed only on the PR. I replayed those five by exact test name with one worker, alternating revisions for three rounds. P means passed and F means failed. The first two columns of outcomes show a preliminary check while the full suites were still running. The final columns show a fresh check after both completed. The dash marks the case that had yet to run in the preliminary comparison. These observations do not replace the initial results.

| Case | Early main | Early PR | Final main | Final PR |
|---|---|---|---|---|
| #1967 echo to TCP redirect | F P P | F P F | F P F | F F F |
| #1967 null command to TCP redirect | P P F | P P F | F P P | P F F |
| #1494 jobs after stop, one line | P P P | P P P | P P P | P P P |
| #2398 foreground stop then background resume | F P P | F P F | F F F | F F F |
| #3300 orphaned coprocess reparenting | — | — | P P P | P P P |

The two TCP probes and #2398 remain excluded and reproduced failures on main. The two other failures did not recur in serial execution. None of these cases uses the changed helper or belongs to a modified module. The runs give no repeatable evidence of a new regression in those five cases. Timing and runner differences remain a risk.

## Reproduction

Run from the verification branch with Python 3, Rust, cargo-nextest 0.9.154, util-linux `script` and the locked dependencies available. The scripts pin the revisions used here. The example runs the two worktrees sequentially. In this run the builds, broad suites and compilation for the census lists partly overlapped on a four-CPU quota. Timing-dependent counts can vary.

```sh
set -eu
git fetch origin pull/5484/head
scripts="$PWD/cloud-reports/verify-pr5484"
scratch=$(mktemp -d)
git worktree add --detach "$scratch/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$scratch/head" b5606b0c8cbf4c0f5342e6170fb4b82fef5faef7
unset BASH_ENV WINUXSH_ROOT TMPDIR
export LC_ALL=C.UTF-8 PYTHONDONTWRITEBYTECODE=1
for tree in "$scratch/main" "$scratch/head"; do
    (
        cd "$tree"
        git submodule update --init
        bash "$scripts/run.sh"
        python3 "$scripts/controls.py" >target/issue-suites/results/5484/controls.log
    )
done
python3 "$scripts/compare.py" "$scratch/main" "$scratch/head" "$scratch/results.tsv"
python3 "$scripts/recheck.py" "$scratch/main" "$scratch/head" "$scratch/results.tsv"
```

[run.sh](verify-pr5484/run.sh) records nextest logs and exit codes beneath each worktree's `target/issue-suites/results/5484`. [controls.py](verify-pr5484/controls.py) records byte strings and statuses. [compare.py](verify-pr5484/compare.py) checks name sets and emits the [case results](verify-pr5484/results.tsv). The TSV includes every restored test, all four neighboring modules and every additional case that failed or timed out in either broad run. Census columns use 1 for selected and 0 for excluded. A dash means the direct filter did not request the case. [recheck.py](verify-pr5484/recheck.py) runs head-only failures serially on both revisions.
