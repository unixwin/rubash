# Independent verification of rubash PR #5516

**FAIL.** The PR restores the missing EXIT action for TERM, HUP, INT and USR1, and all three new Rust tests pass on the head. It also introduces two reproducible regressions. **SIGPROF and SIGSTKFLT now run cleanup code that should never execute.** The parent still receives the expected status in both cases, so a status check alone misses the change.

I tested current main, the fetched PR head and its direct parent on Linux. Main was 39 commits ahead of the PR parent. Main and that parent agreed on all 21 probes after masking only the PID field in signal notices. Both regressions therefore reproduce across the PR's single commit. The comparison build was **GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**, compiled here from the repository's pinned source.

## Findings

### Two new EXIT actions

| Probe | Main, PR parent and vendored GNU stdout | PR head stdout | Outer status on all runs |
| --- | --- | --- | ---: |
| [n06 · SIGPROF](verify-pr5516/n06-prof.sh) | `"parent=155\n"` | `"prof=0\nparent=155\n"` | 0 |
| [n07 · SIGSTKFLT](verify-pr5516/n07-stkflt.sh) | `"parent=144\n"` | `"stkflt=0\nparent=144\n"` | 0 |

In both scripts the only command that can emit the extra line is the EXIT action. The line after `kill` remains unreachable. The PR preserves signal death but adds an observable side effect before it.

- [The new Unix branch](https://github.com/unixwin/rubash/blob/b56396b36d3658929a59e93efafa879d97b9b93d/src/executor/compound_exec/subshell/mod.rs#L451-L478) excludes KILL and QUIT, then calls `exit_reroutes`. [The builtin](https://github.com/unixwin/rubash/blob/b56396b36d3658929a59e93efafa879d97b9b93d/src/executor/limit_builtins/mod.rs#L88-L115) marks both 16 and 27 as fatal. [The predicate](https://github.com/unixwin/rubash/blob/b56396b36d3658929a59e93efafa879d97b9b93d/src/signals/dispositions/mod.rs#L559-L576) accepts both numbers here.
- In the pinned GNU source, `trap.c:838–846 set_signal` installs terminating handlers for a noninteractive EXIT trap. `sig.c:127–215 terminating_signals[]` omits STKFLT and compiles out PROF at lines 198–202. I checked the preprocessed table on this host as well. Neither signal enters `sig.c:590 termsig_handler`, which would otherwise call `run_exit_trap` before `kill_shell` at lines 643–646.

I would restrict this path to the signals GNU actually catches on the target platform and add both cases to the negative tests.

### What the PR fixes and what remains

All 12 `p` scripts lacked the dying subshell's EXIT output on main. All 12 produced an entry marker on the head. In every probe the outer process status stayed the same across main, parent, head and the comparison build. The table describes the behavior of the action separately from the shell's signal notices.

| Probe | Observed change from main to head |
| --- | --- |
| [p01 · PR example](verify-pr5516/p01-term.sh) | `X` appears before `143`. |
| [p02 · HUP after false](verify-pr5516/p02-hup.sh) | EXIT sees the successful kill's `0` despite the preceding `false`. Parent sees 129. |
| [p03 · INT](verify-pr5516/p03-int.sh) | The trap writes `int=0` to stderr with no newline. Parent sees 130. |
| [p04 · USR1 and exit 3](verify-pr5516/p04-usr1-exit.sh) | `usr1=0` appears. The action's `exit 3` leaves 138 intact. |
| [p05 · TERM and return 7](verify-pr5516/p05-term-return.sh) | `term=0` appears and the function sees 143. The GNU return diagnostic is missing. |
| [p06 · variable scope](verify-pr5516/p06-term-scope.sh) | The inner trap sees `inner`. The parent keeps `outer` and runs its own trap once. |
| [p07 · redirected USR2](verify-pr5516/p07-usr2-redirect.sh) | `cleanup=0` follows `body` on stderr before the notice. Parent sees 140. |
| [p08 · ALRM](verify-pr5516/p08-alrm.sh) | `alarm=0` appears. The parent explicitly exits with 142. |
| [p09 · PIPE](verify-pr5516/p09-pipe.sh) | `pipe=0` appears before `parent=141` with empty stderr. |
| [p10 · nested numeric TERM](verify-pr5516/p10-nested.sh) | The inner trap sees 0, the outer subshell sees 143, and the outer trap and parent see 8. |
| [p11 · command after return](verify-pr5516/p11-return-tail.sh) | `before=0` appears. The head still omits the diagnostic and `after=2` that GNU emits. |
| [p12 · nounset](verify-pr5516/p12-nounset.sh) | The trap starts, reports the unbound variable and stops. The parent still sees 143. |

**Return inside the trap remains incomplete.** In p11 the GNU stdout was `"before=0\nafter=2\nfunction=143\nparent=0\n"`. The head stops the action at `return 7`. GNU clears `return_catch_flag` before invoking the trap (`sig.c:636–644`), so `builtins/return.def:69–74 return_builtin` diagnoses the invalid return and the next command sees 2. This gap is distinct from the new signal regressions. Main skipped the whole action. In p02 and the other successful self-kills, `trap.c:1027–1036 run_exit_trap` explains why the trap sees the last command's status.

**Seven controls stayed stable.** [Explicit exit 143](verify-pr5516/n01-explicit-exit.sh), [ignored TERM](verify-pr5516/n02-ignore.sh), [handled TERM](verify-pr5516/n03-handle.sh) and [cleared EXIT](verify-pr5516/n04-clear.sh) were byte-identical across main and head. [A parent-only trap](verify-pr5516/n05-parent-only.sh) and the PR's [KILL](verify-pr5516/g01-kill.sh) and [QUIT](verify-pr5516/g02-quit.sh) guards differed only in the PID printed on stderr. KILL and QUIT ran no EXIT action and reported 137 and 131.

**Stream comparison.** After masking only the notice PID field, 4 of 21 main captures and 10 of 21 head captures matched the vendored GNU build on both streams and status. Nine head records (g01, g02, n05–n07, p02, p04, p07 and p08) retain a pre-existing notice line number one higher than GNU's. The two other stderr mismatches are p05 and p11. The head's only stdout mismatches are n06, n07 and p11. The raw records below include every PID and line number.

## Rust tests

The PR adds [tests/fuzzfix3_trap_subshell_signal_exit.rs](https://github.com/unixwin/rubash/blob/b56396b36d3658929a59e93efafa879d97b9b93d/tests/fuzzfix3_trap_subshell_signal_exit.rs). This is its only test file. I copied that blob unchanged into the detached main and parent worktrees, then ran it in place on the head. `git hash-object` returned `3f2d476b95b165173d89a5240d95cbca4c818769` in all three. The test helper asserts stdout only. Counts below are Rust test functions, including a single count for a loop over several signals.

| New test | Main | PR parent | PR head |
| --- | --- | --- | --- |
| `signals_that_run_no_exit_trap` | Pass | Pass | Pass |
| `the_exit_trap_cannot_change_the_signal_status` | Fail | Fail | Pass |
| `the_exit_trap_runs_before_a_signal_death` | Fail | Fail | Pass |
| **Passed / failed / ignored** | **1 / 2 / 0** | **1 / 2 / 0** | **3 / 0 / 0** |
| Cargo status | 101 | 101 | 0 |

A second run produced the same results. The failures on both baselines were `"143\n"` instead of `"X\n143\n"` and `"rc=129\n"` instead of `"X 0\nrc=129\n"`. The independent probes also cover signals after HUP where the first failing loop assertion stopped the test.

| Additional existing tests, filtered by module | Main passed / failed | Head passed / failed |
| --- | ---: | ---: |
| `issues_0001_0399` · issue70 | 7 / 0 | 7 / 0 |
| `issues_1000_1299` · issue1461 and issue1493 | 2 / 0 | 2 / 0 |
| `issues_1500_1699` · issue1654 | 7 / 0 | 7 / 0 |
| **Total additional tests** | **16 / 0** | **16 / 0** |

[Captured test output](verify-pr5516/tests.txt) includes the assertion failures, individual names and counts. I tested the Unix behavior change in parenthesized subshells. I did not run the full suite, Windows, or the separately disclosed signal case in command substitution. No performance or code-move claim was involved.

## Byte-exact main and head captures

Each labeled row contains `[stdout, stderr, outer process exit status]`. For example, `143` in p01 is the parent shell's printed `$?`. Its final `echo` succeeds, so the process exits 0. `""` is zero bytes and `\n` is LF. Each heading is the script basename in [the probe directory](verify-pr5516/).

The figures below are the first complete 21-script pass for each revision. I ran the complete set twice more on each of the three rubash builds and the GNU build. [compare.py](verify-pr5516/compare.py) found zero changes within any build after masking only the PID field and its padding in death notices. The stored JSON and the rows below have no masking.

### Signal and trap behavior

```text
p01-term.sh
main  ["143\n", "Terminated                 ( trap 'echo X' EXIT; kill -TERM $BASHPID )\n", 0]
head  ["X\n143\n", "Terminated                 ( trap 'echo X' EXIT; kill -TERM $BASHPID )\n", 0]

p02-hup.sh
main  ["parent=129\n", "p02-hup.sh: line 2: 10310 Hangup                     ( trap 'echo hup=$?' EXIT; false; kill -HUP \"$BASHPID\"; echo unreachable )\n", 0]
head  ["hup=0\nparent=129\n", "p02-hup.sh: line 2: 11151 Hangup                     ( trap 'echo hup=$?' EXIT; false; kill -HUP \"$BASHPID\"; echo unreachable )\n", 0]

p03-int.sh
main  ["parent=130\n", "", 0]
head  ["parent=130\n", "int=0", 0]

p04-usr1-exit.sh
main  ["parent=138\n", "p04-usr1-exit.sh: line 2: 10314 User defined signal 1      ( trap 'echo usr1=$?; exit 3' EXIT; kill -USR1 \"$BASHPID\" )\n", 0]
head  ["usr1=0\nparent=138\n", "p04-usr1-exit.sh: line 2: 11155 User defined signal 1      ( trap 'echo usr1=$?; exit 3' EXIT; kill -USR1 \"$BASHPID\" )\n", 0]

p05-term-return.sh
main  ["function=143\nparent=0\n", "Terminated                 ( trap 'echo term=$?; return 7' EXIT; kill -TERM \"$BASHPID\" )\n", 0]
head  ["term=0\nfunction=143\nparent=0\n", "Terminated                 ( trap 'echo term=$?; return 7' EXIT; kill -TERM \"$BASHPID\" )\n", 0]

p06-term-scope.sh
main  ["outer saw=143\nouter exit=0\n", "Terminated                 ( tag=inner; trap 'echo \"$tag exit=$?\"' EXIT; kill -TERM \"$BASHPID\"; echo unreachable )\n", 0]
head  ["inner exit=0\nouter saw=143\nouter exit=0\n", "Terminated                 ( tag=inner; trap 'echo \"$tag exit=$?\"' EXIT; kill -TERM \"$BASHPID\"; echo unreachable )\n", 0]

p07-usr2-redirect.sh
main  ["parent=140\n", "body\np07-usr2-redirect.sh: line 2: 10333 User defined signal 2      ( trap 'echo cleanup=$?' EXIT; echo body; kill -USR2 \"$BASHPID\" ) 1>&2\n", 0]
head  ["parent=140\n", "body\ncleanup=0\np07-usr2-redirect.sh: line 2: 11161 User defined signal 2      ( trap 'echo cleanup=$?' EXIT; echo body; kill -USR2 \"$BASHPID\" ) 1>&2\n", 0]

p08-alrm.sh
main  ["parent=142\n", "p08-alrm.sh: line 2: 10335 Alarm clock                ( trap 'echo alarm=$?' EXIT; kill -ALRM \"$BASHPID\"; echo unreachable )\n", 142]
head  ["alarm=0\nparent=142\n", "p08-alrm.sh: line 2: 11163 Alarm clock                ( trap 'echo alarm=$?' EXIT; kill -ALRM \"$BASHPID\"; echo unreachable )\n", 142]

p09-pipe.sh
main  ["parent=141\n", "", 0]
head  ["pipe=0\nparent=141\n", "", 0]

p10-nested.sh
main  ["observed=143\nouter=8\nparent=8\n", "Terminated                 ( trap 'echo inner=$?' EXIT; kill -15 \"$BASHPID\" )\n", 0]
head  ["inner=0\nobserved=143\nouter=8\nparent=8\n", "Terminated                 ( trap 'echo inner=$?' EXIT; kill -15 \"$BASHPID\" )\n", 0]

p11-return-tail.sh
main  ["function=143\nparent=0\n", "Terminated                 ( trap 'echo before=$?; return 7; echo after=$?' EXIT; kill -TERM \"$BASHPID\" )\n", 0]
head  ["before=0\nfunction=143\nparent=0\n", "Terminated                 ( trap 'echo before=$?; return 7; echo after=$?' EXIT; kill -TERM \"$BASHPID\" )\n", 0]

p12-nounset.sh
main  ["parent=143\n", "Terminated                 ( set -u; trap 'echo start=$?; echo \"$missing\"; echo unreachable' EXIT; kill -TERM \"$BASHPID\" )\n", 0]
head  ["start=0\nparent=143\n", "p12-nounset.sh: line 1: missing: unbound variable\nTerminated                 ( set -u; trap 'echo start=$?; echo \"$missing\"; echo unreachable' EXIT; kill -TERM \"$BASHPID\" )\n", 0]
```

### KILL and QUIT guards

```text
g01-kill.sh
main  ["parent=137\n", "g01-kill.sh: line 2: 10289 Killed                     ( trap 'echo unexpected' EXIT; kill -KILL \"$BASHPID\" )\n", 0]
head  ["parent=137\n", "g01-kill.sh: line 2: 11131 Killed                     ( trap 'echo unexpected' EXIT; kill -KILL \"$BASHPID\" )\n", 0]

g02-quit.sh
main  ["parent=131\n", "g02-quit.sh: line 2: 10291 Quit                       ( trap 'echo unexpected' EXIT; kill -QUIT \"$BASHPID\" )\n", 0]
head  ["parent=131\n", "g02-quit.sh: line 2: 11133 Quit                       ( trap 'echo unexpected' EXIT; kill -QUIT \"$BASHPID\" )\n", 0]
```

### Neighboring cases

```text
n01-explicit-exit.sh
main  ["regular=143\nparent=3\n", "", 0]
head  ["regular=143\nparent=3\n", "", 0]

n02-ignore.sh
main  ["alive=0\ncleanup=6\nparent=6\n", "", 0]
head  ["alive=0\ncleanup=6\nparent=6\n", "", 0]

n03-handle.sh
main  ["caught=0\nalive\ncleanup=4\nparent=4\n", "", 0]
head  ["caught=0\nalive\ncleanup=4\nparent=4\n", "", 0]

n04-clear.sh
main  ["parent=143\n", "Terminated                 ( trap 'echo stale' EXIT; trap - EXIT; kill -TERM \"$BASHPID\"; echo unreachable )\n", 0]
head  ["parent=143\n", "Terminated                 ( trap 'echo stale' EXIT; trap - EXIT; kill -TERM \"$BASHPID\"; echo unreachable )\n", 0]

n05-parent-only.sh
main  ["parent=129\nouter=0\n", "n05-parent-only.sh: line 3: 10302 Hangup                     ( kill -HUP \"$BASHPID\" )\n", 0]
head  ["parent=129\nouter=0\n", "n05-parent-only.sh: line 3: 11143 Hangup                     ( kill -HUP \"$BASHPID\" )\n", 0]

n06-prof.sh
main  ["parent=155\n", "n06-prof.sh: line 2: 10304 Profiling timer expired    ( trap 'echo prof=$?' EXIT; kill -PROF \"$BASHPID\"; echo unreachable )\n", 0]
head  ["prof=0\nparent=155\n", "n06-prof.sh: line 2: 11145 Profiling timer expired    ( trap 'echo prof=$?' EXIT; kill -PROF \"$BASHPID\"; echo unreachable )\n", 0]

n07-stkflt.sh
main  ["parent=144\n", "n07-stkflt.sh: line 2: 10306 Stack fault                ( trap 'echo stkflt=$?' EXIT; kill -STKFLT \"$BASHPID\"; echo unreachable )\n", 0]
head  ["stkflt=0\nparent=144\n", "n07-stkflt.sh: line 2: 11147 Stack fault                ( trap 'echo stkflt=$?' EXIT; kill -STKFLT \"$BASHPID\"; echo unreachable )\n", 0]
```

## How to reproduce

I read the [PR description](https://github.com/unixwin/rubash/pull/5516) and the full two-file diff before testing. I fetched `pull/5516/head` from `origin` and checked the GitHub head SHA against Git. Each revision had its own detached worktree and fresh Cargo target directory. I verified the build stamps with `target/debug/rubash --version`. No merge was performed.

| Snapshot | Commit | Probe captures |
| --- | --- | --- |
| Current `origin/main` | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | [main.json](verify-pr5516/main.json) |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | [parent.json](verify-pr5516/parent.json) |
| Fetched PR head | `b56396b36d3658929a59e93efafa879d97b9b93d` | [head.json](verify-pr5516/head.json) |
| Vendored `third_party/bash` | `9c465866b7d849378369ef700cbe2965aa9691e3` | [gnu.json](verify-pr5516/gnu.json) |

The host was Linux 6.18.64 x86_64 with rustc 1.101.0, Cargo 1.101.0 and Python 3.12.14. For the GNU comparisons I built the pinned source locally. **GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED** refers to this native Linux build throughout. WSL was unavailable. I did not use the system shell as a comparison target.

[run.py](verify-pr5516/run.py) copies each `.sh` into a fresh directory and passes its filename to the executable directly, with stdin from `/dev/null`, `LC_ALL=C`, `PATH=/usr/bin:/bin`, a fresh `HOME` and a 10-second timeout. It captures the streams separately as bytes. JSON strings map byte values one-to-one through Latin-1. The Rust tests use `-c` as written by the PR.

Run from the verification branch with the vendored submodule initialized and the locked dependencies cached. The test copy stays in the temporary worktree. Main and parent are expected to return Cargo status 101 on the new test target.

```sh
set -e
export PATH="$HOME/.cargo/bin:$PATH" CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 LC_ALL=C
unset BASH_ENV WINUXSH_ROOT
git fetch origin pull/5516/head
head=$(git rev-parse FETCH_HEAD)
test "$head" = b56396b36d3658929a59e93efafa879d97b9b93d
main=305f14c0d43e6380fdd6825da6b3515f0367f0a2
git diff "$main...$head"
scratch=$(mktemp -d)
probes="$PWD/cloud-reports/verify-pr5516"
suite=fuzzfix3_trap_subshell_signal_exit
for name in main parent head; do
    case "$name" in
        main) rev=$main ;;
        parent) rev=$head^ ;;
        head) rev=$head ;;
    esac
    git worktree add --detach "$scratch/$name" "$rev"
    (
        cd "$scratch/$name"
        cargo build --locked --offline --bin rubash
        target/debug/rubash --version
        python3 "$probes/run.py" target/debug/rubash > "$scratch/$name.json"
        if test "$name" != head; then
            git show "$head:tests/$suite.rs" > "tests/$suite.rs"
        fi
        test "$(git hash-object "tests/$suite.rs")" = "$(git rev-parse "$head:tests/$suite.rs")"
        timeout 480s cargo test --locked --offline --test "$suite" || echo "Cargo status $?"
        if test "$name" != parent; then
            timeout 360s cargo test --locked --offline --no-fail-fast \
                --test issues_0001_0399 --test issues_1000_1299 --test issues_1500_1699 -- \
                issue70_subshell_trap_regressions:: issue1461_bashpid_subshell_regressions:: \
                issue1493_subshell_signal_notice_regressions:: issue1654_subshell_trap_leak_regressions::
        fi
    )
done
mkdir "$scratch/gnu"
git -C third_party/bash archive 9c465866b7d849378369ef700cbe2965aa9691e3 | tar -xf - -C "$scratch/gnu"
(cd "$scratch/gnu" && ./configure --without-bash-malloc && make -j2 bash && ./bash --version)
python3 "$probes/run.py" "$scratch/gnu/bash" > "$scratch/gnu.json"
python3 "$probes/compare.py" "$scratch/main.json" "$scratch/parent.json"
python3 "$probes/compare.py" "$scratch/main.json" "$scratch/head.json"
python3 "$probes/compare.py" "$scratch/head.json" "$scratch/gnu.json"
for name in main parent head gnu; do
    binary="$scratch/$name/target/debug/rubash"
    if test "$name" = gnu; then binary="$scratch/gnu/bash"; fi
    for run in 2 3; do
        python3 "$probes/run.py" "$binary" > "$scratch/$name.$run.json"
        python3 "$probes/compare.py" "$scratch/$name.json" "$scratch/$name.$run.json"
    done
done
```
