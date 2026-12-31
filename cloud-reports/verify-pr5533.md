# Independent verification of rubash [#5533](https://github.com/unixwin/rubash/pull/5533)

**FAIL — the shell can exit without handling a pending child notification.** The PR fixes all 14 targeted probes and preserves five neighboring controls. It also introduces a reproducible exit-status regression in [X05](verify-pr5533/X05-count-at-exit.sh). Main, the PR parent and the local GNU reference print `count=2` and exit 0. The PR head prints `count=1` and exits 1. The reference is **UNCALIBRATED GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu)**, built from the repository's pinned source.

The first `CHLD` handler runs a second child. The shell then raises `USR1` and checks the count without starting a third child. Only the final handler count affects the output and exit status.

```bash
n=0
trap 'n=$((n+1)); if (( n == 1 )); then /bin/true; fi' CHLD
trap ':' USR1
/bin/true
kill -USR1 $$
echo count=$n
test "$n" -eq 2
```

[X02](verify-pr5533/X02-child-then-signal.sh) shows why the final count changes. Main processes the second child too early, inside the first batch. The GNU reference defers it until the signal scan triggered by `USR1`. The PR head defers the second handler invocation until another child exits, which never happens in this script. That difference affects the result even if a caller ignores handler order entirely.

| Comparison with the local reference | Main | PR head |
| --- | ---: | ---: |
| Targeted behaviors P01–P14 | 0/14 | 14/14 |
| Neighboring controls N01–N05 | 5/5 | 5/5 |
| Additional interactions X01–X05 | 1/5 | 0/5 |
| **All scripts matching on both streams and status** | **6/24** | **19/24** |

## What was compared

I read the [description](https://github.com/unixwin/rubash/pull/5533) and [complete five-file diff](https://github.com/unixwin/rubash/pull/5533/files) before testing. This is a behavior change. It modifies the executor's trap state, initialization, fork copy and dispatch, and adds one integration test file. I built the fetched revisions directly, with no merge or rebase.

| Build | Commit |
| --- | --- |
| Current `origin/main` at fetch | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| `git fetch origin pull/5533/head` | `00021ed83b2148da401c57aaf0886e9580ec09e2` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |

`git rev-list --count --left-right <main>...<head>` using those IDs gave 39 and 1. I built the parent separately to check attribution. Each build used a fresh target directory on x86_64 Linux with `cargo build --locked --offline --bin rubash` (debug, rustc 1.101.0). I checked the build stamps before running the scripts.

I built the pinned `third_party/bash` submodule at `9c465866b7d849378369ef700cbe2965aa9691e3` out of tree with `configure --without-bash-malloc --disable-nls` and `make -j3`. WSL was unavailable. No system Bash comparison or full compatibility suite is included.

## The only changed test file

[`tests/fuzzfix3_trap_nested_pending.rs`](https://github.com/unixwin/rubash/blob/00021ed83b2148da401c57aaf0886e9580ec09e2/tests/fuzzfix3_trap_nested_pending.rs) is new. I temporarily copied it to main after building the baseline, verified blob `2ab339712449dff0461e761aa36465de87b4b100` on both revisions, and removed the temporary copy after testing. I used Cargo to build the test executable and ran each discovered test separately with `--exact` and a five-second process-group timeout. This keeps the unbounded CHLD example from blocking the other tests. The file compares stdout from `rubash -c`. The independent script runs also check stderr and status.

**Main had 0 passes, 4 assertion failures and 1 timeout. The PR head had 5 passes, 0 failures and 0 timeouts.** A separate, unfiltered `cargo test --locked --offline --test fuzzfix3_trap_nested_pending -- --test-threads=1` on head also reported 5 passed and 0 failed.

| Test | Main | PR head | First discrepancy on main |
| --- | --- | --- | --- |
| `a_signal_delivered_twice_before_the_handler_runs_once` | Fail | Pass | Two `u` lines before `end` |
| `a_signal_raised_in_a_handler_runs_nested` | Fail | Pass | `a b d c` in place of `a c b d` |
| `children_reaped_inside_the_chld_trap_run_after_the_next_child` | Timeout | Pass | No completion within five seconds |
| `the_chld_trap_is_not_re_entered` | Fail | Pass | Five `chld` and `c2` pairs, no `end` |
| `the_chld_trap_runs_inside_other_signal_traps` | Fail | Pass | Missing `c` before `u` |

## Per-probe results

The [runner](verify-pr5533/run.py) passes each linked file to a new shell with only `LC_ALL=C` and `PATH=/usr/bin:/bin`, stdin from `/dev/null` and separate binary pipes. Each tuple is **(stdout bytes, stderr bytes, exit status)**. Python byte literals preserve trailing newlines (`\n`), empty streams (`b''`) and missing final newlines. Each script has a five-second limit.

I ran each script 25 times per build in batches of 5 and 20. All 25 runs on each build returned the same tuple for that script. No script timed out. The PR parent's tuples matched main on every row, so the main column reports both. The GNU reference shares a column with head only where their tuples were identical.

### Additional interactions

| Probe | Main | PR head | GNU reference |
| --- | --- | --- | --- |
| [X01-winch-other](verify-pr5533/X01-winch-other.sh) | `(b'begin\nend\ndone\ninner\n', b'', 0)` | `(b'begin\nend\ndone\ninner\n', b'', 0)` | `(b'begin\ninner\nend\ndone\n', b'', 0)` |
| [X02-child-then-signal](verify-pr5533/X02-child-then-signal.sh) | `(b'child=1\nchild=2\nbetween\nuser\ndone=2\n', b'', 0)` | `(b'child=1\nbetween\nuser\ndone=1\n', b'', 0)` | `(b'child=1\nbetween\nuser\nchild=2\ndone=2\n', b'', 0)` |
| [X03-already-pending](verify-pr5533/X03-already-pending.sh) | `(b'high\nbegin\nend\nhigh\ndone\n', b'', 0)` | `(b'begin\nhigh\nend\nhigh\ndone\n', b'', 0)` | `(b'begin\nhigh\nend\ndone\n', b'', 0)` |
| [X04-child-context](verify-pr5533/X04-child-context.sh) | `(b'before=10\nafter=10\ntop=unset\n', b'', 0)` | `(b'before=10\nchild=10\nafter=10\ntop=unset\n', b'', 0)` | `(b'before=10\nchild=17\nafter=10\ntop=unset\n', b'', 0)` |
| [X05-count-at-exit](verify-pr5533/X05-count-at-exit.sh) | `(b'count=2\n', b'', 0)` | `(b'count=1\n', b'', 1)` | `(b'count=2\n', b'', 0)` |

The four scripts X01–X04 already differ from the reference on main. Only X05 went from matching the reference to failing. X02 and X05 expose the same child-count problem with different observations.

- **X02 and X05 — what triggers the next batch.** GNU `jobs.c:4057 waitchld` queues reaps during a handler at lines 4235–4271. `trap.c:724 queue_sigchld_trap` increments the pending slot. `trap.c:328 run_pending_traps` leaves that slot alone during a CHLD action (401–435) and visits it on a later scan, including one triggered by USR1. The [head's child path](https://github.com/unixwin/rubash/blob/00021ed83b2148da401c57aaf0886e9580ec09e2/src/executor/trap_exec/mod.rs#L3622-L3647) saves the count but consumes it only on another reap. P05, P10 and P14 supply that reap. X02 and X05 do not.
- **X03 — a pending signal arrives again inside another handler.** A foreground subshell sends USR2 then USR1. The lower-numbered USR1 handler sends USR2 again. GNU tests live pending slots in number order (`trap.c:375–379,479`), so the nested scan clears USR2 once. The [head sorts and deduplicates a local queue](https://github.com/unixwin/rubash/blob/00021ed83b2148da401c57aaf0886e9580ec09e2/src/executor/trap_exec/mod.rs#L2297-L2303). Its outer copy still fires after the inner one. The extra `high` contradicts the general once-per-pending-signal claim.
- **X04 — CHLD sees the outer signal number.** Inside a USR1 trap, a reaped child now runs its handler, but `BASH_TRAPSIG` is still 10 instead of 17 on this platform. GNU sets it before dispatch (`trap.c:385`) and restores it at 538. The head binds it in the ordinary path (`trap_exec/mod.rs:2470–2473`), while the direct child path at 3622–3720 executes the action without that binding.
- **X01 — USR1 raised inside WINCH.** This is a different signal inside WINCH, distinct from the PR's stated self-WINCH limitation. GNU's early return requires a pending WINCH as well as a running WINCH handler (`trap.c:350–352`). The head returns whenever the handler is active (`trap_exec/mod.rs:2201`), leaving the old delay intact.

### Targeted behaviors

P01 through P05 follow the PR examples. P03 and P05 add explicit stops after four and five invocations respectively, so main yields finite byte captures. Status 91 or 92 means the script's stop fired. The unmodified Rust test separately checks the unguarded case. P01 ends immediately after the signal. Main omits `c` entirely here. With a trailing command in P12, main prints `c` after `d`.

| Probe | Main | PR head and GNU reference |
| --- | --- | --- |
| [P01-cross-signal](verify-pr5533/P01-cross-signal.sh) | `(b'a\nb\n', b'', 0)` | `(b'a\nc\nb\n', b'', 0)` |
| [P02-duplicate](verify-pr5533/P02-duplicate.sh) | `(b'u\nu\n', b'', 0)` | `(b'u\n', b'', 0)` |
| [P03-child-in-chld](verify-pr5533/P03-child-in-chld.sh) | `(b'chld\nc2\nchld\nc2\nchld\nc2\nchld\nc2\n', b'', 91)` | `(b'chld\nc2\nend\n', b'', 0)` |
| [P04-chld-in-usr1](verify-pr5533/P04-chld-in-usr1.sh) | `(b'u\n', b'', 0)` | `(b'c\nu\n', b'', 0)` |
| [P05-next-child](verify-pr5533/P05-next-child.sh) | `(b'chld\nafter\nchld\nafter\nchld\nafter\nchld\nafter\nchld\nafter\n', b'', 92)` | `(b'chld\nafter\none\nchld\nafter\nchld\nafter\ntwo\n', b'', 0)` |
| [P06-recursion](verify-pr5533/P06-recursion.sh) | `(b'in 1\nout 1\nend\nin 2\nout 2\n', b'', 0)` | `(b'in 1\nin 2\nin 3\nout 3\nout 3\nout 3\nend\n', b'', 0)` |
| [P07-context](verify-pr5533/P07-context.sh) | `(b'before=10\nafter=10\ntop=unset\ninner=12\n', b'', 0)` | `(b'before=10\ninner=12\nafter=10\ntop=unset\n', b'', 0)` |
| [P08-return](verify-pr5533/P08-return.sh) | `(b'outer\nouter-tail\nfunction-tail\ninner\nstatus=4\n', b'', 0)` | `(b'outer\ninner\nstatus=4\n', b'', 0)` |
| [P09-nested-burst](verify-pr5533/P09-nested-burst.sh) | `(b'<>', b'', 0)` | `(b'<U>', b'seen\n', 0)` |
| [P10-background](verify-pr5533/P10-background.sh) | `(b'first=2\nsecond=3\n', b'', 0)` | `(b'first=1\nsecond=3\n', b'', 0)` |
| [P11-signal-order](verify-pr5533/P11-signal-order.sh) | `(b'high\nlow\nhigh\ndone\n', b'', 0)` | `(b'low\nhigh\ndone\n', b'', 0)` |
| [P12-with-tail](verify-pr5533/P12-with-tail.sh) | `(b'a\nb\nd\nc\n', b'', 0)` | `(b'a\nc\nb\nd\n', b'', 0)` |
| [P13-usr1-in-chld](verify-pr5533/P13-usr1-in-chld.sh) | `(b'begin\nend\ninner\ndone\n', b'', 0)` | `(b'begin\ninner\nend\ndone\n', b'', 0)` |
| [P14-two-children](verify-pr5533/P14-two-children.sh) | `(b'first=3\nsecond=4\n', b'', 0)` | `(b'first=1\nsecond=4\n', b'', 0)` |

P06–P09 check recursive entry, restoration of the outer signal number, an inner `return` unwinding a function, and a triple delivery with output on both streams. P10 uses a background child and `wait`. P11 sends USR2, USR1, USR2 while the parent waits for a foreground subshell. P13 reverses the nesting in P04. P14 reaps two children inside the first handler, so the next outside reap should raise the total from one to four. GNU checks pending signals at command boundaries (`execute_cmd.c:643,1230`) and runs a fixed-size child batch (`jobs.c:4493 run_sigchld_trap`, lines 4526–4530).

### Neighboring controls

These cover separate deliveries across command boundaries, ignore and rearm, TERM exiting through an EXIT trap with nonzero status, replacement of a running trap, and independent parent and subshell dispositions using `BASHPID`. All five retained identical stdout, stderr and exit status.

| Probe | Main | PR head and GNU reference |
| --- | --- | --- |
| [N01-separated](verify-pr5533/N01-separated.sh) | `(b'hit=1\nhit=2\ntotal=2\n', b'', 0)` | `(b'hit=1\nhit=2\ntotal=2\n', b'', 0)` |
| [N02-ignore-rearm](verify-pr5533/N02-ignore-rearm.sh) | `(b'ignored\narmed\ndone\n', b'', 0)` | `(b'ignored\narmed\ndone\n', b'', 0)` |
| [N03-exit-status](verify-pr5533/N03-exit-status.sh) | `(b'', b'caught\nexit=37\n', 37)` | `(b'', b'caught\nexit=37\n', 37)` |
| [N04-replace](verify-pr5533/N04-replace.sh) | `(b'first\nreplacement\n', b'', 0)` | `(b'first\nreplacement\n', b'', 0)` |
| [N05-subshell](verify-pr5533/N05-subshell.sh) | `(b'child\nchild-end\nparent\n', b'', 0)` | `(b'child\nchild-end\nparent\n', b'', 0)` |

## Reproduction

Use the report checkout as the working directory. The following commands create separate worktrees for the recorded commits and use the report's scripts from the original checkout. They require a populated Cargo cache and the pinned Bash submodule. The runner returns a nonzero status for a failed or timed-out Rust test. The loop records that result and continues.

```bash
set -e
root=$PWD
runner="$root/cloud-reports/verify-pr5533/run.py"
out=$(mktemp -d)
pr=00021ed83b2148da401c57aaf0886e9580ec09e2
parent=ae6bab4bb7b390ee767cba1c9457f844d78c3b97
base=305f14c0d43e6380fdd6825da6b3515f0367f0a2
name=fuzzfix3_trap_nested_pending
git fetch origin pull/5533/head
for rev in "$base" "$pr" "$parent"
do
    src="$out/src-$rev"
    target="$out/target-$rev"
    git worktree add --detach "$src" "$rev"
    (
        cd "$src"
        export CARGO_TARGET_DIR="$target"
        cargo build --locked --offline --bin rubash
        "$target/debug/rubash" --version
        python3 "$runner" --repeat 25 "$target/debug/rubash"
        if [ "$rev" = "$parent" ]; then exit 0; fi
        if [ "$rev" = "$base" ]; then
            git show "$pr:tests/$name.rs" > "tests/$name.rs"
        fi
        test "$(git hash-object "tests/$name.rs")" = 2ab339712449dff0461e761aa36465de87b4b100
        cargo test --locked --offline --test "$name" --no-run \
            --message-format=json-render-diagnostics > "$target/build.jsonl"
        testbin=$(python3 -c '
import json, sys
print(next(x["executable"] for x in map(json.loads, sys.stdin)
           if x.get("target", {}).get("name") == sys.argv[1] and x.get("executable")))
' "$name" < "$target/build.jsonl")
        python3 "$runner" --tests "$testbin" || echo "Test runner exit $?"
        if [ "$rev" = "$base" ]; then mv "tests/$name.rs" "$out/main-test.rs"; fi
    )
    git worktree remove "$src"
done
mkdir "$out/gnu"
(
    cd "$out/gnu"
    "$root/third_party/bash/configure" --without-bash-malloc --disable-nls
    make -j3
    ./bash --version
    python3 "$runner" --repeat 25 ./bash
)
```
