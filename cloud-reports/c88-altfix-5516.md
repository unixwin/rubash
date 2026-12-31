# Subshell EXIT traps on signal death

**Result** — On `codex/c88-altfix-5516` at code commit `6a7ce628397d85d7665118133899990961368c1c`, the PR's original cases and the cleanup checks match GNU Bash. Across 544 scripts run on all builds, the branch corrected 213 differences from main, introduced zero and retained two. The PR's test file went from 1 pass and 2 failures on main to 3 passes and 0 failures.

## Baseline

[PR #5516](https://github.com/unixwin/rubash/pull/5516) describes the missing EXIT action in its body. It links no separate bug. [Issue #1461](https://github.com/unixwin/rubash/issues/1461), cited in the changed code, explains why a signal to a simulated subshell's `$BASHPID` must spare the parent.

I fetched main `305f14c0d43e6380fdd6825da6b3515f0367f0a2` and PR head `b56396b36d3658929a59e93efafa879d97b9b93d`. I reviewed the diff from their merge base `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`. The branch starts at main.

All shell comparisons use **GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu)** built locally from the pinned `third_party/bash` submodule `9c465866b7d849378369ef700cbe2965aa9691e3` with `configure --without-bash-malloc --disable-nls` and `make bash`. This is native Linux. I did not use the system shell as an oracle.

## Source and reproduction

GNU `trap.c:838 set_signal` arms `sig.c:231 initialize_terminating_signals` for an EXIT trap. The table at `sig.c:127 terminating_signals` disables PROF at lines 198–202 and omits STKFLT. A default-fatal signal may therefore kill the subshell without reaching `sig.c:590 termsig_handler`. That handler clears the return context, calls `trap.c:1027 run_exit_trap` and then `sig.c:650 kill_shell`. The trap sees the completed kill's status from `builtins/kill.def:85 kill_builtin`. Its return value cannot replace the signal. Clearing the return context matters for the diagnostic in `builtins/return.def:57 return_builtin`.

With `(trap 'echo X' EXIT; kill -TERM $BASHPID); echo $?`, GNU stdout was

```text
X
143
```

Main printed only `143`. Both wrote the following to stderr.

```text
Terminated                 ( trap 'echo X' EXIT; kill -TERM $BASHPID )
```

I also ran the bare subshell as the last command in the file. For TERM, HUP, INT and USR1, the script exited with 143, 129, 130 and 138 respectively on all builds. Main printed nothing. GNU, the PR and this branch printed `X`. With the following variant, GNU and this branch printed `X 0` then `rc=143`. Main printed only `rc=143`. No build reached `echo no`.

```bash
(trap 'echo X $?' EXIT; false; kill -TERM $BASHPID; echo no); echo rc=$?
```

## Confirming the regression

I started each script in a separate directory with no marker file. I ran this script again with `-STKFLT`, numeric `-27` and `-16`, and the neighboring signals below.

```bash
(trap 'echo cleanup $?; echo ran > marker; exit 3' EXIT; false; kill -PROF $BASHPID; echo no); echo rc=$?
```

| Signal | GNU stdout | Main stdout | PR stdout | Branch stdout |
|---|---|---|---|---|
| PROF / 27 | `rc=155\n` | `rc=155\n` | `cleanup 0\nrc=155\n` | `rc=155\n` |
| STKFLT / 16 | `rc=144\n` | `rc=144\n` | `cleanup 0\nrc=144\n` | `rc=144\n` |

**Only the PR created `marker` in these four cases.** It contained `ran\n` each time. The final parent echo succeeded on all builds. The notices on stderr included `Profiling timer expired` and `Stack fault`. The PR therefore executed a real side effect even though its final statuses looked correct.

GNU and this branch also agreed on the controls. VTALRM (154), XCPU (152), XFSZ (153), SYS (159), ALRM (142), USR2 (140), PIPE (141) and TERM (143) printed `cleanup 0` and wrote `ran\n` before the parent printed the indicated status. KILL (137) and QUIT (131) left the marker absent and printed only the status.

## How the alternative works

The PR changed the subshell boundary and added one test file. It excluded KILL and QUIT, then relied on a broad `exit_reroutes` predicate that admitted PROF and STKFLT. Main had skipped every signal death at that boundary.

* `src/signals/dispositions` now models the positive GNU handler table separately from signals with a fatal default. Simulated `$BASHPID` delivery, real kernel dispositions and signals routed to `$$` use that distinction. This lets default-fatal signals terminate without running EXIT. Explicit traps and ignores still take precedence.
* `src/executor/compound_exec/subshell` takes the death record for the current layer before entering the existing redirected EXIT path. A nested subshell cannot consume the outer record. A successful self-kill supplies status 0 to the action. The parent observes the signal even when the action calls `exit`, uses `return` or fails during expansion. GNU `trap.c:1059 run_exit_trap` contains the failure, and `sig.c:555 termsig_sighandler` handles a second fatal delivery. Ordinary `exit 143` still allows the action to change the status.
* Trap state records the original disposition saved at initialization. GNU `trap.c:926 set_original_signal`, `trap.c:938 restore_default_signal` and `trap.c:992 ignore_signal` explain why a TERM trap set before EXIT and then cleared can restore the default, while the reverse order restores the terminating handler. `builtins/trap.def:159 trap_builtin` also initializes on display and lines 235–260 handle INT and QUIT specially. The saved state follows shell snapshots and resets live handlers on subshell entry, following `execute_cmd.c:1664 execute_in_subshell` and `sig.c:345 reset_terminating_signals`.

## Differential results

I used separate debug builds in the main, PR and branch worktrees. Each shell ran the same LF-terminated `case.sh` file with `LC_ALL=C`, `PATH=/usr/bin:/bin`, a fixed HOME, stdin from `/dev/null`, a new session, core dumps disabled and a five-second timeout. I compared stdout, stderr, process exit code or terminating signal, and the presence and contents of `marker` and `out`. Only the variable PID and its field padding in a `case.sh: line N:` death notice were normalized. Raw run data stayed under the ignored `target/issue-suites/results/c88/` directory.

Each build column counts **matches with the vendored GNU Bash**. A new difference means main matched GNU on the same script and the branch differed.

| Probe group | Scripts | Main | PR | Branch | New differences on branch |
|---|---:|---:|---:|---:|---:|
| Bare subshell as final command | 11 | 4 | 9 | 11 | 0 |
| Original pattern with parent status echo | 4 | 0 | 4 | 4 | 0 |
| Scripts from the PR test file | 8 | 2 | 7 | 8 | 0 |
| Cleanup marker and neighboring signals | 14 | 6 | 10 | 14 | 0 |
| Signal deaths, redirections, nesting, ordinary exits and control flow | 111 | 75 | 97 | 110 | 0 |
| Trap variants and kill spellings | 102 | 54 | 66 | 102 | 0 |
| Installation order, clearing, display and inheritance | 98 | 53 | 33 | 98 | 0 |
| Direct and ancestor delivery to `$$`, explicit traps and ignores | 112 | 99 | 99 | 111 | 0 |
| Direct delivery after trap resets and scope changes | 70 | 32 | 32 | 70 | 0 |
| EXIT actions including errors, functions and a second signal | 14 | 4 | 12 | 14 | 0 |
| **Total** | **544** | **329** | **369** | **542** | **0** |

Five additional simulated self-kill scripts ran only on GNU and the branch. The old simulated PID interception list omitted those signals, so I avoided possible kernel delivery to an unrelated PID on main and the PR. All five matched. TRAP ran EXIT and reported 133. IO (157), PWR (158), RTMIN (162) and RTMAX (192) skipped it.

The two remaining differences were identical on main, the PR and this branch.

1. For `! (trap 'echo X $?' EXIT; kill -TERM $BASHPID); echo rc=$?`, rubash omits the leading `! ` in the command printed in the termination notice. The action and status agree.
2. For `trap 'echo finished $?; echo ran > marker' EXIT; (kill -INT $$); echo continued`, GNU prints `continued` then `finished 0` and exits 0. Rubash prints `finished 0` and dies by INT. This targets the parent PID.

## Rust tests

The full PR diff against its merge base changed only `src/executor/compound_exec/subshell/mod.rs` and `tests/fuzzfix3_trap_subshell_signal_exit.rs`. I temporarily copied the latter unchanged into main and the branch, verified both copies against the PR blob `3f2d476b95b165173d89a5240d95cbca4c818769`, and removed the temporary copies after testing. The permanent branch tests live in `tests/compat_runtime_api/signal_trap_coverage_regressions.rs`.

| Test selection | Main passed / failed | PR passed / failed | Branch passed / failed |
|---|---:|---:|---:|
| `fuzzfix3_trap_subshell_signal_exit` | 1 / 2 | 3 / 0 | 3 / 0 |
| Neighboring integration tests | 63 / 0 | Unrun | 70 / 0 |
| Trap, signal and variable table unit tests | 70 / 0 | Unrun | 70 / 0 |

On main, `the_exit_trap_runs_before_a_signal_death` and `the_exit_trap_cannot_change_the_signal_status` failed. `signals_that_run_no_exit_trap` passed. The PR tests assert stdout only. The expanded comparison caught one further PR difference in `g() { (trap 'return 7' EXIT; kill -TERM $BASHPID); echo $?; }; g`. The PR omitted GNU's diagnostic that return requires a function or sourced script. This branch produced the diagnostic and reported 143.

To repeat the test file run on a fresh main or branch worktree with the PR commit available, materialize the test from that commit. On the PR worktree, use its existing file.

```sh
git show b56396b36d3658929a59e93efafa879d97b9b93d:tests/fuzzfix3_trap_subshell_signal_exit.rs > tests/fuzzfix3_trap_subshell_signal_exit.rs
cargo test --locked --test fuzzfix3_trap_subshell_signal_exit
```

I also ran these focused selections on main and the branch. The branch includes seven additional integration tests.

```sh
timeout 360 cargo test --locked --no-fail-fast \
  --test issues_1000_1299 --test issues_1500_1699 \
  --test issues_2000_2299 --test issues_4200_4299 --test compat_expand -- \
  issue1461_ issue1654_ issue2346_ issue2352_ issue2353_ issue4442_ issue5558_ \
  signal_trap_coverage_regressions
timeout 360 cargo test --locked --lib -- builtins::trap:: signals:: shell::var_table::
```

`git diff --check main` and rustfmt checks on the changed Rust files passed. Verification covers native Linux and the focused tests above. I did not run Windows, WSL or the full repository suite. Command substitution was outside the PR's scope.
