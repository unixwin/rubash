# PR #5514 verification — extdebug DEBUG traps returning 2

**FAIL.** The [PR](https://github.com/unixwin/rubash/pull/5514) fixes the reported function return. It also introduces a regression when a top-level `source` finishes. A DEBUG trap returning 2 during the sourced file’s RETURN hook truncates the hook and can leave the file’s positional arguments in the caller. The caller still sees `source` succeed.

Across 29 scripts, the head corrected all 18 baseline mismatches with the vendored GNU build, preserved 9 matches and broke 2 previously matching cases. The GNU match count rose from **11/29 on main and the PR parent to 27/29 on the head**. The two new mismatches reproduce the same defect. Losing the caller’s arguments is the reason for the FAIL verdict.

## Regression and controls

[Probe 27](verify-pr5514/27-source-args.sh) starts with `$1=outer` and sources [arm.inc](verify-pr5514/arm.inc) with `inner`. The file’s only command arms a one-shot DEBUG trap. At the first command of the RETURN hook, DEBUG prints `hit`, disarms itself and yields status 2. GNU and both baseline builds skip `echo skip`, execute `marker=kept` and restore `outer`. The PR leaves `marker=unset` and `$1=inner`. [Probe 25](verify-pr5514/25-source-return-hook.sh) isolates the missing second hook command without passing arguments.

Each result below is **stdout bytes, stderr bytes, process exit status**, in that order. Python bytes literals preserve every byte. `b''` is empty and `\n` is a single LF. For example, `after 2` includes the function status printed by the caller via `$?`. The final integer outside the quotes is the process status. Columns combine runs only when all three fields agree.

| Script | Main and PR parent | PR head | GNU |
|---|---|---|---|
| [25-source-return-hook.sh](verify-pr5514/25-source-return-hook.sh) | `b'hit\nkept\nsource=0\n' b'' 0` | `b'hit\nsource=0\n' b'' 0` | `b'hit\nkept\nsource=0\n' b'' 0` |
| [27-source-args.sh](verify-pr5514/27-source-args.sh) | `b'hit\nsource=0 marker=kept arg=outer\n' b'' 0` | `b'hit\nsource=0 marker=unset arg=inner\n' b'' 0` | `b'hit\nsource=0 marker=kept arg=outer\n' b'' 0` |

- [28](verify-pr5514/28-source-args-one.sh) changes only the DEBUG status in 27 from 2 to 1. All builds run the rest of the hook and restore the argument.
- [29](verify-pr5514/29-source-body-args.sh) fires status 2 inside the file body. The head returns 2 from `source` and restores the caller’s argument, matching GNU.
- [26](verify-pr5514/26-function-return-hook.sh) fires during a function’s RETURN hook. GNU and the head both report `f=2` and print the same hook output. A live function return point matters here.

### Why the source hook differs

In the vendored tree, `trap.c:1263 run_debug_trap` requires `debugging_mode && trap_exit_value == 2 && return_catch_flag` at lines 1307–1314. Otherwise `execute_cmd.c:4506–4511` skips a simple command on a nonzero DEBUG status under `extdebug`. For a function, `execute_cmd.c:5369–5404 execute_function` still has a return point while the RETURN hook runs. For a source file, `builtins/evalfile.c:215–220,237,292–305 evalfile_internal` saves, installs and restores the return point **before** `source_file` calls `run_return_trap` at lines 393–395. A top-level caller has no enclosing return point left.

The [new condition](https://github.com/unixwin/rubash/blob/835aa12035f67b3d13acb702a80ccfae44bf7b59/src/executor/trap_exec/mod.rs#L1598-L1615) uses `function_depth > 0 || source_nest_depth > 0`. In [execute_source_with_args](https://github.com/unixwin/rubash/blob/835aa12035f67b3d13acb702a80ccfae44bf7b59/src/builtins/source/execution/with_args.rs#L165-L197), source depth stays positive until **after** the RETURN hook. The new `ExecuteError::Return(2)` escapes via `return_trap_result?` at line 176, before positional parameters are restored at lines 179–192. This explains both observed differences. A fix should track whether a return point is still active and preserve argument restoration on this path.

## Cases the PR fixes

[01](verify-pr5514/01-reproducer.sh) is the PR description’s one-line script. Main skips `echo stop`, then runs `echo 2` and reports success. The head and GNU return from `f` immediately with 2. In [05](verify-pr5514/05-last-call.sh), `f` is the last command, so the shell itself exits 2 and stderr ends at the final `e` of `before`.

| Script | Main and PR parent | PR head and GNU |
|---|---|---|
| [01-reproducer.sh](verify-pr5514/01-reproducer.sh) | `b'1\n2\nafter 0\n' b'' 0` | `b'1\nafter 2\n' b'' 0` |
| [02-for.sh](verify-pr5514/02-for.sh) | `b'h1\nh2\nno\nh=0\n' b'' 0` | `b'h1\nh=2\n' b'' 0` |
| [03-if.sh](verify-pr5514/03-if.sh) | `b'no\nno2\ng=0\n' b'' 0` | `b'g=2\n' b'' 0` |
| [04-nested.sh](verify-pr5514/04-nested.sh) | `b'outer\ninner\ninner-tail\ninner=0\nouter=7\n' b'' 0` | `b'outer\ninner\ninner=2\nouter=7\n' b'' 0` |
| [05-last-call.sh](verify-pr5514/05-last-call.sh) | `b'' b'beforetail\n' 0` | `b'' b'before' 2` |
| [06-or-list.sh](verify-pr5514/06-or-list.sh) | `b'tail\nsuccess\n' b'' 0` | `b'recovered=2\n' b'' 0` |
| [07-source.sh](verify-pr5514/07-source.sh) | `b'entered\nfile-tail\nsource=0\ncaller\n' b'' 0` | `b'entered\nsource=2\ncaller\n' b'' 0` |
| [08-dot-in-function.sh](verify-pr5514/08-dot-in-function.sh) | `b'entered\nfile-tail\ndot=0\nf=6\n' b'' 0` | `b'entered\ndot=2\nf=6\n' b'' 0` |
| [09-handler.sh](verify-pr5514/09-handler.sh) | `b'hit\nf=0 v=tail\n' b'' 0` | `b'hit\nf=2 v=initial\n' b'' 0` |
| [10-eval.sh](verify-pr5514/10-eval.sh) | `b'prefix\neval-tail\nfunction-tail\nf=0\n' b'' 0` | `b'prefix\nf=2\n' b'' 0` |
| [11-entry.sh](verify-pr5514/11-entry.sh) | `b'f=2\n' b'' 0` | `b'returned\nf=2\n' b'' 0` |
| [12-pipeline.sh](verify-pr5514/12-pipeline.sh) | `b'right\ntail\nf=0\n' b'' 0` | `b'f=2\n' b'' 0` |
| [13-subshell.sh](verify-pr5514/13-subshell.sh) | `b'before\nsub-tail\nsub=0\nparent\nf=0\n' b'' 0` | `b'before\nsub=2\nparent\nf=0\n' b'' 0` |
| [14-substitution.sh](verify-pr5514/14-substitution.sh) | `b'sub=0 <before\nsub-tail>\nf=0\n' b'' 0` | `b'sub=2 <before>\nf=0\n' b'' 0` |
| [22-source-substitution.sh](verify-pr5514/22-source-substitution.sh) | `b'sub=0 <before\nsub-tail>\nsource=0\n' b'' 0` | `b'sub=2 <before>\nsource=0\n' b'' 0` |
| [24-nested-substitution.sh](verify-pr5514/24-nested-substitution.sh) | `b'sub=0 <before\nsub-tail>\nsource=0\nf=0\n' b'' 0` | `b'sub=2 <before>\nsource=0\nf=0\n' b'' 0` |
| [26-function-return-hook.sh](verify-pr5514/26-function-return-hook.sh) | `b'hit\nkept\nf=0\n' b'' 0` | `b'hit\nskip\nkept\nf=2\n' b'' 0` |
| [29-source-body-args.sh](verify-pr5514/29-source-body-args.sh) | `b'entered\nfile-tail\nsource=0 arg=outer\n' b'' 0` | `b'entered\nsource=2 arg=outer\n' b'' 0` |

The nested cases distinguish which execution context returns. In 04 the outer function still returns 7. In 08 the dotted [file](verify-pr5514/source.inc) returns 2 and its caller continues to return 6. In 13 and 14 only the subshell or substitution stops. Probes 22 and 24 source the very same script run directly in 23, with and without an enclosing function.

## Cases that stay correct

The PR’s top-level check is 15. The additional controls cover status 1 and 3 vetoes (16–17), `set -T` without `extdebug` (18), a successful DEBUG trap (19), status 2 from the command itself (20), an explicit `return 8` in the trap (21), top-level command substitution (23), and a source hook with status 1 (28). In 18 and 19, the `hit` marker on stderr confirms the trap actually ran.

| Script | Main and PR parent | PR head and GNU |
|---|---|---|
| [15-top.sh](verify-pr5514/15-top.sh) | `b'top=0\n' b'' 0` | `b'top=0\n' b'' 0` |
| [16-status-one.sh](verify-pr5514/16-status-one.sh) | `b'before\nafter=0\nf=0\n' b'' 0` | `b'before\nafter=0\nf=0\n' b'' 0` |
| [17-status-three.sh](verify-pr5514/17-status-three.sh) | `b'after=0\nf=9\n' b'' 0` | `b'after=0\nf=9\n' b'' 0` |
| [18-functrace.sh](verify-pr5514/18-functrace.sh) | `b'stop\ntail\nf=0\n' b'hit\n' 0` | `b'stop\ntail\nf=0\n' b'hit\n' 0` |
| [19-status-zero.sh](verify-pr5514/19-status-zero.sh) | `b'stop\ntail\nf=0\n' b'hit\n' 0` | `b'stop\ntail\nf=0\n' b'hit\n' 0` |
| [20-command-status.sh](verify-pr5514/20-command-status.sh) | `b'command=2\ntail\nf=0\n' b'' 0` | `b'command=2\ntail\nf=0\n' b'' 0` |
| [21-explicit-return.sh](verify-pr5514/21-explicit-return.sh) | `b'f=8\n' b'' 0` | `b'f=8\n' b'' 0` |
| [23-top-substitution.sh](verify-pr5514/23-top-substitution.sh) | `b'sub=0 <before\nsub-tail>\n' b'' 0` | `b'sub=0 <before\nsub-tail>\n' b'' 0` |
| [28-source-args-one.sh](verify-pr5514/28-source-args-one.sh) | `b'hit\nsource=0 marker=kept arg=outer\n' b'' 0` | `b'hit\nsource=0 marker=kept arg=outer\n' b'' 0` |

## Rust tests

The only touched test file is [tests/fuzzfix3_trap_debug_return2.rs](https://github.com/unixwin/rubash/blob/835aa12035f67b3d13acb702a80ccfae44bf7b59/tests/fuzzfix3_trap_debug_return2.rs). It was absent on both baselines. After the clean builds I placed just this file from the PR in those detached worktrees. All three copies had Git blob `50900053773762fff65cb92c6ad5479f0bc18056`. No executor changes were applied to either baseline.

Counts are **passed / failed**. The first row covers the entire new integration test file. The other rows are filtered modules from existing targets.

| Test file or module | Main | PR parent | PR head |
|---|---:|---:|---:|
| `fuzzfix3_trap_debug_return2.rs` | 1 / 1 | 1 / 1 | 2 / 0 |
| `issue521_extdebug_debug_skip_regressions` | 10 / 0 | 10 / 0 | 10 / 0 |
| `issue1162_1164_1165_1166_trap_return_regressions` | 4 / 0 | 4 / 0 | 4 / 0 |

On main and the parent, `status_two_at_top_level_only_skips_the_command` passed. `status_two_returns_from_the_function` stopped at its first stdout assertion, with `"1\n2\nafter 0\n"` versus `"1\nafter 2\n"`. Standalone probes 02 and 03 exercise the loop and conditional that the failed assertion prevented the test from reaching. The head passed both tests, including all three function assertions. Cargo exited 101 for the baseline runs of this file and 0 for the head. The Rust helper checks stdout only. It does not exercise a source RETURN hook.

## Revisions and method

I read the PR description and the full two-file diff before testing. The fetched PR head has one commit over its actual parent. Although the description names `8af347f3f`, the fetched parent and merge base are both `ae6bab4bb`. Main has 39 commits absent from the PR head. Running the parent separately isolates the patch. Its results were identical to current main on all 29 scripts.

| Build | Git revision | Probe binary SHA-256 |
|---|---|---|
| Current `origin/main` | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | `0d72fdf0e67a555afb84ad90a1345df061b1e11d4bb87ab0f94f38260f76ed47` |
| PR parent | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | `7868564fae1d3ec2154894a6f50901df7c3e6d5405272d2a65c6237e459d6c26` |
| PR head | `835aa12035f67b3d13acb702a80ccfae44bf7b59` | `a986e4b859ba94d96bd21def534d369fbb0ccf51739b0a6adff5145083b95de4` |
| Vendored GNU | `9c465866b7d849378369ef700cbe2965aa9691e3` | `9cf79f42f1ccbf6d61653a1d978ba2b9ff8ef0cbf55ea249ecbf40fc044b6a39` |

I used separate detached worktrees and fresh debug builds on Linux x86-64 with rustc and Cargo 1.101.0. I verified each rubash build stamp. The reference was **GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)**, built here from `third_party/bash` with `DEBUGGER` enabled. This native build is **UNCALIBRATED** against the project’s WSL installation, which was unavailable. No system Bash was used for comparison.

[run.py](verify-pr5514/run.py) passes a script file to each new process from the probe directory with stdin from `/dev/null`, only `LC_ALL=C` and `PATH=/usr/bin:/bin` in the environment, and a 10-second timeout. It captures stdout and stderr separately without decoding or stripping. For each script and binary, ten repeated runs matched the initial byte streams and exit status. A preliminary version of 11 timed out on GNU. The reported version clears DEBUG on the first hit and completed on every build.

### Reproduction

From a checkout containing this report and the pinned Bash submodule, use fresh worktree and build directories. The test file is copied only where missing.

```sh
set -eu
export LC_ALL=C
unset BASH_ENV WINUXSH_ROOT
git fetch origin pull/5514/head
head=835aa12035f67b3d13acb702a80ccfae44bf7b59
test "$(git rev-parse FETCH_HEAD)" = "$head"
git fetch origin main
main=305f14c0d43e6380fdd6825da6b3515f0367f0a2
git diff "$main...$head"
root=$(git rev-parse --show-toplevel)
tmp=$(mktemp -d)
runner="$root/cloud-reports/verify-pr5514/run.py"
t=fuzzfix3_trap_debug_return2
for rev in "$main" "$head^" "$head"; do
    wt="$tmp/$(git rev-parse --short "$rev")"
    git worktree add --detach "$wt" "$rev"
    (
        cd "$wt"
        cargo build --locked --bin rubash
        target/debug/rubash --version
        python3 "$runner" --repeat 10 target/debug/rubash > "$wt.tsv"
        if ! test -f "tests/$t.rs"; then
            git show "$head:tests/$t.rs" > "tests/$t.rs"
        fi
        test "$(git hash-object "tests/$t.rs")" = "$(git rev-parse "$head:tests/$t.rs")"
        rc=0
        timeout 360 cargo test --locked --test "$t" || rc=$?
        echo "PR test exit $rc"
        timeout 360 cargo test --locked --test issues_0001_0399 issue521_extdebug_debug_skip_regressions::
        timeout 360 cargo test --locked --test issues_1000_1299 issue1162_1164_1165_1166_trap_return_regressions::
    )
done

mkdir "$tmp/gnu"
(
    cd "$tmp/gnu"
    "$root/third_party/bash/configure" --without-bash-malloc --disable-nls
    make -j3 bash
    ./bash --version
    python3 "$runner" --repeat 10 ./bash > "$tmp/gnu.tsv"
)
echo "Tab-separated captures are in $tmp"
```

This was a focused behavior check. I did not rerun the PR description’s combined-branch corpus, the full workspace suite or Windows tests.
