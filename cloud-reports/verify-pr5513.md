# Independent verification of rubash PR #5513

**FAIL — an `ERR` trap can silently lose a write to `BASH_TRAPSIG[1]`.** The PR fixes the reported scalar cases and passes all three new tests. [Probe 24](verify-pr5513/24-sibling.sh) shows a regression that the tests miss. Current main, the PR parent and the vendored GNU Bash 5.3.20 build all read the existing second element and keep the handler's update. The PR head reports the element missing and discards the update. In this probe all four builds exit with status 0 and empty stderr.

| Result across the same 25 scripts | Main | PR parent | PR head |
| --- | ---: | ---: | ---: |
| Exact GNU matches | 7 | 7 | 19 |
| Mismatches | 18 | 18 | 6 |

Compared with main, the head fixed 13 mismatches and introduced 1. Six scripts matched on both revisions and five differed from GNU on both. These counts cover this focused set of scripts only.

## Why the regression matters

```sh
BASH_TRAPSIG=(saved sibling)
trap 'printf "second=%s\n" "${BASH_TRAPSIG[1]-missing}"; BASH_TRAPSIG[1]=updated' ERR
false
printf 'after=%s,%s\n' "${BASH_TRAPSIG[0]}" "${BASH_TRAPSIG[1]}"
```

I repeated this script in 10 additional rounds, running main, head, parent and GNU in that order each time. All 10 head runs printed `second=missing` and then `after=saved,sibling`. All 10 runs on each other build printed `second=sibling` and then `after=saved,updated`.

At [`execute_trap_action` lines 1087–1106](https://github.com/unixwin/rubash/blob/4ad1542255db03524512dee1cd9739d91569829e/src/executor/trap_exec/mod.rs#L1087-L1106), the patch saves the entire typed variable, removes it, installs the signal number as a string, then removes the handler's variable and restores the old copy. That explains both the missing element and the lost write.

In the pinned GNU source, `trap.c:297–321` saves a string, calls `bind_var_to_int` and restores the old value. The relevant callers are `run_pending_traps` (line 328), `run_exit_trap` (1027) and `_run_trap_internal` (1109). `variables.c:3386–3448` routes an existing indexed array through `bind_array_variable(lhs, 0, rhs, 0)`. Restoration through `bind_variable_internal` also updates element zero for an indexed array (`variables.c:3188–3204`). The other elements survive. A regression test should check both the read and the write to index 1.

## What worked and what still differs

- **Trap numbers and scope.** Head gives EXIT, DEBUG, ERR and RETURN their GNU values (01–04). USR1 temporarily hides a scalar, `declare -p` no longer leaks a value, and USR2 stays out of an ordinary external child's environment (05–07). A nested ERR sees 66 and hands control back to USR1 with 10 (08). CHLD sees 17 (10). Local and integer variables, repeated handler writes and `set -u` also match (15, 18, 22, 25).
- **Unchanged behavior.** Command substitutions and the pipeline still see the number (09). Five neighboring cases also remain byte-identical to GNU and main. These cover ignoring a signal (12), conditional ERR suppression (13), disabling EXIT and calling an untraced function (14), returning early from a handler (16) and an explicitly exported prior value (17).
- **Broken pipe (11).** The handler now declares an unexported 13. Both rubash revisions omit GNU's first `printf: Broken pipe` diagnostic. The failed writer still returns 1.
- **Indexed array (19).** Head avoids the debug assertion seen on main and the parent. It exposes `12` at index zero but hides `other` at index one until the action finishes.
- **Readonly, automatic export and name references (20, 21, 23).** Main preserves the readonly value during ERR. Head exposes 66. Both miss GNU's two readonly diagnostics. With `set -a`, head restores the unset state and the child sees 12, yet `declare -p` shows `--` where GNU shows `-x`. With a name reference, GNU sets both the reference's value and its target to 66 during ERR. Head shows an empty value and leaves the target untouched.

## Test file added by the PR

The only touched test file was [`tests/fuzzfix3_trap_bash_trapsig.rs`](https://github.com/unixwin/rubash/blob/4ad1542255db03524512dee1cd9739d91569829e/tests/fuzzfix3_trap_bash_trapsig.rs). Main and the parent lacked this target. I used the exact PR file (Git blob `56822175241dc1aef211c32d52aa0429e9b97ed4`) with each build. The tests compare stdout only and can stop at the first failed assertion within a test. The independent scripts record both streams and shell exit status.

| Test | Main | PR parent | PR head |
| --- | --- | --- | --- |
| `exit_debug_err_and_return_traps_see_their_number` | Fail | Fail | Pass |
| `nested_trap_restores_the_outer_number` | Fail | Fail | Pass |
| `the_previous_value_is_restored_after_the_action` | Fail | Fail | Pass |
| **Passed / failed / ignored** | **0 / 3 / 0** | **0 / 3 / 0** | **3 / 0 / 0** |

I ran `cargo test --locked --test fuzzfix3_trap_bash_trapsig` on all three revisions, copying only the new test file into the two worktrees where it was missing. Cargo returned 101 on main and the parent, and 0 on head. The first failed stdout assertions on both baselines were `"E=\n"`, `"U=10\nR=10\nU2=10\n"` and `"declare -x BASH_TRAPSIG=\"10\"\n10\n"`, in table order.

As a cross-check I compiled the same file with `rustc --test --edition=2021`, setting `CARGO_BIN_EXE_rubash` to each original probe binary and running the test executable with `--test-threads=1`. The results agreed test for test. The counts above are per run.

Cargo's test profile rebuilt each shell. I checked each revision stamp and reran all 25 scripts on those binaries. The only differences from the original captures were the thread IDs in probe 19 on main (`17241`) and the parent (`17942`).

## Byte-exact probe results

Every triple is JSON in the order `[stdout, stderr, exit status]`. The [runner](verify-pr5513/run.py) maps each byte to the corresponding Latin-1 code point. An empty string means zero bytes and `\n` is a single LF. No whitespace or diagnostics were stripped. The last column compares all three fields to the vendored GNU Bash build. Links open the scripts.

### Trap numbers, visibility and restoration

| Probe | Current main | PR head | Matches GNU |
| --- | --- | --- | --- |
| [01 EXIT and substitution](verify-pr5513/01-exit.sh) | `["exit=<> sub=<> status=0\n", "", 23]` | `["exit=<0> sub=<0> status=0\n", "", 23]` | Head |
| [02 DEBUG twice](verify-pr5513/02-debug.sh) | `["debug=<>\ndebug=<>\nafter=unset\n", "", 0]` | `["debug=<65>\ndebug=<65>\nafter=unset\n", "", 0]` | Head |
| [03 ERR to stderr](verify-pr5513/03-err.sh) | `["after=unset status=1\n", "err=<> status=1\n", 0]` | `["after=unset status=1\n", "err=<66> status=1\n", 0]` | Head |
| [04 RETURN with status 7](verify-pr5513/04-return.sh) | `["return=<>\nafter=unset status=7\n", "", 0]` | `["return=<67>\nafter=unset status=7\n", "", 0]` | Head |
| [05 USR1 declaration](verify-pr5513/05-declare.sh) | `["declare -x BASH_TRAPSIG=\"10\"\nafter=10\n", "", 0]` | `["declare -- BASH_TRAPSIG=\"10\"\nafter=unset\n", "", 0]` | Head |
| [06 USR1 over scalar](verify-pr5513/06-shadow.sh) | `["inside=zz\nafter=zz\n", "", 0]` | `["inside=10\nafter=zz\n", "", 0]` | Head |
| [07 USR2 child environment](verify-pr5513/07-child-env.sh) | `["inside=12\n12\nafter=unset\n", "", 0]` | `["inside=12\nprivate\nafter=unset\n", "", 0]` | Head |
| [08 ERR inside USR1](verify-pr5513/08-nested.sh) | `["outer=10\nerr=10\nresumed=10\nafter=unset\n", "", 0]` | `["outer=10\nerr=66\nresumed=10\nafter=unset\n", "", 0]` | Head |
| [09 Substitutions and pipeline](verify-pr5513/09-subprocesses.sh) | `["name=USR1 fn=10\nfn=10\nafter=unset\n", "", 0]` | `["name=USR1 fn=10\nfn=10\nafter=unset\n", "", 0]` | Both |
| [10 CHLD on external exit](verify-pr5513/10-chld.sh) | `["child=<>\nafter=unset\n", "", 0]` | `["child=<17>\nafter=unset\n", "", 0]` | Head |

### Neighboring cases and variable attributes

| Probe | Current main | PR head | Matches GNU |
| --- | --- | --- | --- |
| [12 Replaced by ignore](verify-pr5513/12-ignore.sh) | `["ignored=0 value=keep\n", "", 0]` | `["ignored=0 value=keep\n", "", 0]` | Both |
| [13 Suppressed ERR](verify-pr5513/13-conditional.sh) | `["recovered\npipeline=1 0 value=keep\n", "", 0]` | `["recovered\npipeline=1 0 value=keep\n", "", 0]` | Both |
| [14 Disarmed EXIT and untraced function](verify-pr5513/14-disarm.sh) | `["after=unset\n", "", 19]` | `["after=unset\n", "", 19]` | Both |
| [15 Local over global](verify-pr5513/15-local.sh) | `["signal=local\nfunction=local\nouter=global\n", "", 0]` | `["signal=12\nfunction=local\nouter=global\n", "", 0]` | Head |
| [16 Return from signal action](verify-pr5513/16-unwind.sh) | `["signal=10\nreturned=42 value=unset\n", "", 0]` | `["signal=10\nreturned=42 value=unset\n", "", 0]` | Both |
| [17 Already exported](verify-pr5513/17-exported.sh) | `["declare -x BASH_TRAPSIG=\"10\"\n10\ndeclare -x BASH_TRAPSIG=\"old\"\nold\n", "", 0]` | `["declare -x BASH_TRAPSIG=\"10\"\n10\ndeclare -x BASH_TRAPSIG=\"old\"\nold\n", "", 0]` | Both |
| [18 Integer declaration](verify-pr5513/18-integer.sh) | `["declare -i BASH_TRAPSIG=\"42\"\ndeclare -i BASH_TRAPSIG=\"42\"\n", "", 0]` | `["declare -i BASH_TRAPSIG=\"66\"\ndeclare -i BASH_TRAPSIG=\"42\"\n", "", 0]` | Head |
| [20 Readonly scalar](verify-pr5513/20-readonly.sh) | `["inside=fixed\nafter=fixed\n", "", 0]` | `["inside=66\nafter=fixed\n", "", 0]` | Neither |
| [21 Automatic export](verify-pr5513/21-allexport.sh) | `["declare -x BASH_TRAPSIG=\"12\"\n12\nafter=12\n", "", 0]` | `["declare -- BASH_TRAPSIG=\"12\"\n12\nafter=unset\n", "", 0]` | Neither |
| [22 Write in repeated signals](verify-pr5513/22-handler-write.sh) | `["entry=12\nwrite=changed\nentry=changed\nwrite=changed\nafter=changed\n", "", 0]` | `["entry=12\nwrite=changed\nentry=12\nwrite=changed\nafter=unset\n", "", 0]` | Head |
| [23 Name reference](verify-pr5513/23-nameref.sh) | `["inside=before target=before\nafter=before target=before\n", "", 0]` | `["inside= target=before\nafter=before target=before\n", "", 0]` | Neither |
| [24 Second array element in ERR](verify-pr5513/24-sibling.sh) | `["second=sibling\nafter=saved,updated\n", "", 0]` | `["second=missing\nafter=saved,sibling\n", "", 0]` | Main |
| [25 ERR with nounset](verify-pr5513/25-nounset.sh) | `["", "25-nounset.sh: line 3: BASH_TRAPSIG: unbound variable\n", 1]` | `["err=66\nafter=unset\n", "", 0]` | Head |

### Longer diagnostics and remaining GNU results

[11 PIPE on failed write](verify-pr5513/11-pipe.sh)

```text
main    ["writer=1 after=unset\n", "11-pipe.sh: line 3: printf: write error: Broken pipe\ndeclare -x BASH_TRAPSIG=\"13\"\n", 0]
parent  ["writer=1 after=unset\n", "11-pipe.sh: line 3: printf: write error: Broken pipe\ndeclare -x BASH_TRAPSIG=\"13\"\n", 0]
head    ["writer=1 after=unset\n", "11-pipe.sh: line 3: printf: write error: Broken pipe\ndeclare -- BASH_TRAPSIG=\"13\"\n", 0]
GNU     ["writer=1 after=unset\n", "11-pipe.sh: line 3: printf: Broken pipe\n11-pipe.sh: line 3: printf: write error: Broken pipe\ndeclare -- BASH_TRAPSIG=\"13\"\n", 0]
```

[19 Indexed array in USR2](verify-pr5513/19-array.sh)

```text
main    ["inside=saved,other\n", "\nthread 'rubash-main' (13513) panicked at src/executor/variable_state/tempenv_and_verify.rs:639:17:\ntyped indexed cell `BASH_TRAPSIG` disagrees with its mirror: cell={0: \"saved\", 1: \"other\"} mirror_parse={0: \"12\"} mirror=\"12\"\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n", 1]
parent  ["inside=saved,other\n", "\nthread 'rubash-main' (14848) panicked at src/executor/variable_state/tempenv_and_verify.rs:639:17:\ntyped indexed cell `BASH_TRAPSIG` disagrees with its mirror: cell={0: \"saved\", 1: \"other\"} mirror_parse={0: \"12\"} mirror=\"12\"\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n", 1]
head    ["inside=12,\nafter=saved,other\n", "", 0]
GNU     ["inside=12,other\nafter=saved,other\n", "", 0]
```

For the other rows marked **Neither**, GNU returned the following triples.

```text
20 ["inside=fixed\nafter=fixed\n", "20-readonly.sh: line 3: BASH_TRAPSIG: readonly variable\n20-readonly.sh: line 3: BASH_TRAPSIG: readonly variable\n", 0]
21 ["declare -x BASH_TRAPSIG=\"12\"\n12\nafter=unset\n", "", 0]
23 ["inside=66 target=66\nafter=before target=before\n", "", 0]
```

I ran the complete set three times on each original build. I used round one for the table and checked the other two against it. All triples were identical across rounds except the thread ID in the debug panic in probe 19. The IDs in order were `13513`, `13572`, `13644` on main and `14848`, `14943`, `15016` on the PR parent. The parent produced exactly the same results as main except for those IDs. The panic is a debug-build observation.

In probe 01 the displayed `status=0` follows the successful command substitution. The script itself exits with 23. In probe 11 the producer writes into a pipeline whose consumer reads nothing. The script reports the producer's status separately from its own.

## Reproduce the comparison

I ran `git fetch origin pull/5513/head`, refreshed `origin/main`, read [the PR](https://github.com/unixwin/rubash/pull/5513) and inspected the complete three-dot diff before probing. The patch changes `src/executor/trap_exec/mod.rs` and adds `tests/fuzzfix3_trap_bash_trapsig.rs`. The PR changes behavior, so the checks focus on execution and variable scope.

| Revision | Commit |
| --- | --- |
| Current `origin/main` | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR head | `4ad1542255db03524512dee1cd9739d91569829e` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| Vendored GNU Bash | `9c465866b7d849378369ef700cbe2965aa9691e3` |

`git rev-list --left-right --count origin/main...4ad154225` returned `39 1`. The extra parent run separates the PR's one commit from changes unique to current main. I used detached worktrees and separate build directories. No merge was performed.

The host was Linux 6.18.64 x86_64 with rustc 1.101.0, Cargo 1.101.0 and Python 3.12.14. I built GNU Bash **5.3.20(1)-release (x86_64-pc-linux-gnu)** directly from the pinned submodule on this host. This is a native Linux reference, independent of the system shell. WSL and Windows were outside this run.

From the report branch, with the pinned objects and submodule available, the following commands reproduce one round in fresh worktrees. The runner passes each script to the shell by filename, sets only `LC_ALL=C` and `PATH=/usr/bin:/bin`, supplies empty stdin and gives each file ten seconds.

```sh
set -eu
unset BASH_ENV BASH_TRAPSIG WINUXSH_ROOT
root=$(git rev-parse --show-toplevel)
runner="$root/cloud-reports/verify-pr5513/run.py"
work=$(mktemp -d)
pr=4ad1542255db03524512dee1cd9739d91569829e
testfile=tests/fuzzfix3_trap_bash_trapsig.rs
mkdir "$work/gnu"
(
    cd "$work/gnu"
    "$root/third_party/bash/configure" --without-bash-malloc --disable-nls
    make -j3 bash
    ./bash --version
    python3 "$runner" ./bash > "$work/gnu.json"
)
for pair in main:305f14c0d parent:ae6bab4bb head:"$pr"; do
    name=${pair%:*}
    git worktree add --detach "$work/$name" "${pair#*:}"
    (
        cd "$work/$name"
        cargo build --locked --bin rubash
        target/debug/rubash --version
        python3 "$runner" target/debug/rubash > "$work/$name.json"
        if [ "$name" != head ]; then
            test ! -e "$testfile"
            git show "$pr:$testfile" > "$testfile"
        fi
        test "$(git hash-object "$testfile")" = "$(git rev-parse "$pr:$testfile")"
        rc=0
        timeout 600 cargo test --locked --test fuzzfix3_trap_bash_trapsig || rc=$?
        printf '%s cargo status %s\n' "$name" "$rc"
    )
done
printf 'Results and worktrees in %s\n' "$work"
```
