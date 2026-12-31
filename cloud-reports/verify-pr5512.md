# PR #5512 verification · Subshell trap listings

**PARTIAL.** The patch fixes the reported stale EXIT listing and 12 other mismatches. All three new Rust tests pass on the PR head. Seven neighboring behaviors matched before and after. I found no new divergence in these probes.

Two probes still expose the same bug for **empty, untraced DEBUG, ERR and RETURN actions**. Rubash lists them after the first change in a subshell. GNU clears them. Both failures also occur on main.

| Script results against the vendored GNU build | Main | PR parent | PR head |
| --- | ---: | ---: | ---: |
| Exact matches on stdout, stderr and status | 7 | 7 | 20 |
| Mismatches, all confined to stdout | 15 | 15 | 2 |

## What I compared

I read the [PR description](https://github.com/unixwin/rubash/pull/5512) and all four files in the diff before testing. The fetched PR has one commit. Its actual parent differs from the older base named in the description. I used the fetched commits below and ran the parent as an extra control.

| Revision | Git commit |
| --- | --- |
| Current `origin/main` | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| `pull/5512/head` | `115daafa24d6212dbe879b88de0f3cd9771ccd81` |

Main has 39 commits beyond the merge base. The parent and main have identical `src/builtins/trap/` trees and produced byte-identical results on all 22 scripts. I built each revision from its own detached worktree with a fresh Cargo target directory on Debian 13 x86-64, using rustc 1.101.0 and Cargo 1.101.0. I checked the commit stamp on each debug binary before probing.

**GNU reference throughout — UNCALIBRATED GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu).** I built the pinned `third_party/bash` source at `9c465866b7d849378369ef700cbe2965aa9691e3` locally on Linux. WSL was unavailable. I made no comparisons with the system shell. This is a focused behavior check. It does not cover Windows, the full suite or the PR description’s combined run with other patches.

## Where the fix stops

The distinction is visible in [E02](verify-pr5512/E02-errtrace.sh).

```sh
trap '' ERR
(trap -p ERR; trap - INT; echo after; trap -p ERR)
set -E
(trap - INT; echo traced; trap -p ERR)
```

With tracing off, both shells show `trap -- '' ERR` on entry. After `trap - INT`, only rubash prints the ERR entry again. With `set -E` the entry should survive, and it does in both shells.

- In the vendored GNU source, `execute_cmd.c:1670–1671` (`execute_in_subshell`) and `subst.c:7266–7273` (`command_substitute`) reset handlers and set `SUBSHELL_RESETTRAP`. The child can still inspect the strings. In `builtins/trap.def:144–218`, `trap_builtin` returns early for inspection and usage errors, then frees those strings once before decoding signal operands. This explains why an invalid signal in F07 consumes the inherited listing while the conflicting options in N02 leave it intact.
- GNU `trap.h:40–43` places EXIT at index 0 and DEBUG, ERR and RETURN at or above `NSIG`. In `trap.c:1433–1474`, `reset_or_restore_signal_handlers` disarms the latter three according to tracing flags. At `trap.c:1366–1384`, `free_trap_strings` preserves ignored entries below `NSIG`. For the higher slots, it tests whether the trap is still armed. An empty action alone does not preserve a disarmed hook.
- On the PR head, [the two calls in the trap builtin](https://github.com/unixwin/rubash/blob/115daafa24d6212dbe879b88de0f3cd9771ccd81/src/builtins/trap/mod.rs#L205-L224) are correctly placed for these cases. The new [`free_reset_trap_strings`](https://github.com/unixwin/rubash/blob/115daafa24d6212dbe879b88de0f3cd9771ccd81/src/builtins/trap/state/reset_and_restore.rs#L157-L222) deletes only entries in the reset set. For these subshells, `reset_for_subshell_inner` skips empty actions at lines 175–179 and 191–194, so the new helper never sees the disarmed hooks in E01 and E02.

I would add E01 and E02 as regressions and distinguish disarmed tracing hooks from ignored signals when recording the reset set. E03 and N05 guard the cases where the action must survive.

## Rust tests

The PR adds one test file, [`tests/fuzzfix3_trap_subshell_free.rs`](https://github.com/unixwin/rubash/blob/115daafa24d6212dbe879b88de0f3cd9771ccd81/tests/fuzzfix3_trap_subshell_free.rs). It was absent on main and the parent. After the clean builds I copied only that file into each temporary baseline worktree with `git show`. All three copies had Git blob ID `d7bae08bef2550198b5522f7661f17cb08880817`. No implementation changes crossed worktrees.

| Test file or module | Main passed / failed | Parent passed / failed | Head passed / failed |
| --- | ---: | ---: | ---: |
| `tests/fuzzfix3_trap_subshell_free.rs` | 0 / 3 | 0 / 3 | 3 / 0 |
| `issue70_subshell_trap_regressions` | 7 / 0 | Not run | 7 / 0 |
| `issue520_err_trap_display_inheritance_regressions` | 5 / 0 | Not run | 5 / 0 |

Cargo ran the new file unfiltered and ignored no tests. It exited 101 on main and the parent, and 0 on the head. Independently compiling the same test file with `rustc --edition 2021 --test` and setting `CARGO_BIN_EXE_rubash` to each probe binary gave the same counts. The two additional modules were run as separate filters of `--test issues_0001_0399` on main and head.

All three baseline failures had extra trap listings.

| Rust test | Extra stdout on the baselines |
| --- | --- |
| `first_change_in_a_subshell_drops_inherited_traps` | `"trap -- 'echo P' EXIT\ntrap -- 'echo P' SIGUSR1\n"` |
| `inherited_err_and_return_traps_are_kept` | `"trap -- 'e' ERR\n"` with errtrace off |
| `invalid_signal_still_frees_but_usage_error_does_not` | `"trap -- 'echo P' EXIT\n"` after BOGUS |

The new tests assert stdout only. Despite its name, `inherited_err_and_return_traps_are_kept` checks ERR only. The separate scripts below also test RETURN, DEBUG, stderr and process status.

## Byte-exact probes

[The runner](verify-pr5512/run.py) passed each linked file by basename to a fresh shell in the probe directory. It read stdin from `/dev/null`, enforced a 10-second timeout, and set only `LC_ALL=C` and `PATH=/usr/bin:/bin` in the environment. I ran all 22 scripts three times per build. Each build gave byte-identical results across repeats.

Streams are JSON strings with one Latin-1 code point per byte. `""` means zero bytes and `\n` means one LF byte, including at the end. **The stderr and exit columns apply to every build in each row.** The PR parent always matched main. The GNU stdout was identical to the head except in E01 and E02, where both outputs are shown.

### First changes

The PR’s example is F01.

```sh
trap 'echo P' EXIT
trap '' USR2
(trap 'x' TERM; trap -p)
```

All 12 cases reproduced stale listings on main. The head matched GNU in every case. In F01 the parent still printed `P` once. In F09 the nested child forgot the middle trap, and a later change in the middle shell kept its own first trap.

| Probe | Main stdout | Head stdout | stderr | Exit |
| --- | --- | --- | --- | --- |
| [F01](verify-pr5512/F01-set.sh) Set TERM alongside an ignored USR2 and inherited EXIT | `"trap -- 'echo P' EXIT\ntrap -- '' SIGUSR2\ntrap -- 'x' SIGTERM\nP\n"` | `"trap -- '' SIGUSR2\ntrap -- 'x' SIGTERM\nP\n"` | `""` | 0 |
| [F02](verify-pr5512/F02-explicit.sh) Reset an unset INT with `trap - INT` | `"trap -- 'echo P' EXIT\ntrap -- 'echo P' SIGUSR1\nafter\nP\n"` | `"after\nP\n"` | `""` | 0 |
| [F03](verify-pr5512/F03-name.sh) Reset TERM by name, then list in the parent | `"trap -- 'old' SIGHUP\nparent\ntrap -- 'old' SIGHUP\ntrap -- 'old' SIGTERM\n"` | `"parent\ntrap -- 'old' SIGHUP\ntrap -- 'old' SIGTERM\n"` | `""` | 0 |
| [F04](verify-pr5512/F04-number.sh) Reset INT by number with `trap 2` | `"trap -- 'old' SIGTERM\n"` | `""` | `""` | 0 |
| [F05](verify-pr5512/F05-ignore.sh) Ignore USR1 while HUP is already ignored | `"trap -- '' SIGHUP\ntrap -- '' SIGUSR1\ntrap -- 'old' SIGTERM\n"` | `"trap -- '' SIGHUP\ntrap -- '' SIGUSR1\n"` | `""` | 0 |
| [F06](verify-pr5512/F06-substitution.sh) Set INT inside a command substitution | `"<trap -- 'echo P' EXIT\ntrap -- 'new' SIGINT>\ntrap -- 'echo P' EXIT\nP\n"` | `"<trap -- 'new' SIGINT>\ntrap -- 'echo P' EXIT\nP\n"` | `""` | 0 |
| [F07](verify-pr5512/F07-invalid.sh) Attempt to set BOGUS, then return the saved status | `"trap -- 'old' SIGTERM\n"` | `""` | `"F07-invalid.sh: line 3: trap: BOGUS: invalid signal specification\n"` | 1 |
| [F08](verify-pr5512/F08-untraced.sh) Change USR2 with tracing off | `"trap -- 'new' SIGUSR2\ntrap -- ':' DEBUG\ntrap -- ':' ERR\ntrap -- ':' RETURN\n"` | `"trap -- 'new' SIGUSR2\n"` | `""` | 0 |
| [F09](verify-pr5512/F09-depth.sh) Add traps across two nested children and list each scope | `"trap -- 'outer' SIGHUP\ntrap -- 'middle' SIGINT\ntrap -- 'inner' SIGTERM\ntrap -- 'outer' SIGHUP\ntrap -- 'middle' SIGINT\ntrap -- 'second' SIGUSR1\ntrap -- 'outer' SIGHUP\n"` | `"trap -- 'inner' SIGTERM\ntrap -- 'middle' SIGINT\ntrap -- 'second' SIGUSR1\ntrap -- 'outer' SIGHUP\n"` | `""` | 0 |
| [F10](verify-pr5512/F10-action.sh) Read actions with `-P` before and after `trap -- '-local' INT` | `"old\nold\n-local\n"` | `"old\n-local\n"` | `""` | 0 |
| [F11](verify-pr5512/F11-mixed.sh) Set two valid signals around an invalid operand | `"trap -- 'old' SIGHUP\ntrap -- 'local' SIGUSR1\ntrap -- 'local' SIGTERM\n"` | `"trap -- 'local' SIGUSR1\ntrap -- 'local' SIGTERM\n"` | `"F11-mixed.sh: line 3: trap: BOGUS: invalid signal specification\n"` | 1 |
| [F12](verify-pr5512/F12-pipe.sh) Set TERM in the final pipeline group and recheck the parent | `"trap -- 'old' SIGUSR1\ntrap -- 'data' SIGTERM\ntrap -- 'old' SIGUSR1\n"` | `"trap -- 'data' SIGTERM\ntrap -- 'old' SIGUSR1\n"` | `""` | 0 |

### Neighboring behaviors

All seven matched across main, parent, head and GNU. N03 checks both trap execution order and exit status. N05 checks the actual ERR and RETURN callbacks in addition to the listing. N06 verifies that changing a child does not disable signal delivery to its parent.

| Probe | Main and head stdout | stderr | Exit |
| --- | --- | --- | --- |
| [N01](verify-pr5512/N01-inspect.sh) Read with `-P`, `-l`, bare `trap` and `-p` | `"old\ntrap -- 'old' SIGTERM\ntrap -- 'old' SIGTERM\n"` | `""` | 0 |
| [N02](verify-pr5512/N02-usage.sh) Reject conflicting print flags and list again | `"trap -- 'old' SIGTERM\n"` | `"N02-usage.sh: line 3: trap: cannot specify both -p and -P\n"` | 2 |
| [N03](verify-pr5512/N03-exit.sh) Replace EXIT, add INT and exit the child with 7 | `"child\nparent\n"` | `""` | 7 |
| [N04](verify-pr5512/N04-braces.sh) Add TERM in a brace group in the current shell | `"trap -- 'first' SIGHUP\ntrap -- 'second' SIGTERM\n"` | `""` | 0 |
| [N05](verify-pr5512/N05-traced.sh) Use `set -ET`, trigger ERR and return from a function | `"trap -- 'new' SIGTERM\ntrap -- ':' DEBUG\ntrap -- 'echo error' ERR\ntrap -- 'echo returned' RETURN\nerror\nreturned\n"` | `""` | 0 |
| [N06](verify-pr5512/N06-siblings.sh) Reset in one sibling, read in another and signal the parent | `"trap -- 'echo parent-signal' SIGUSR1\nparent-signal\ndone\n"` | `""` | 0 |
| [N07](verify-pr5512/N07-repeat.sh) Replace HUP twice and reset a second local trap | `"trap -- 'three' SIGHUP\ntrap -- 'two' SIGTERM\ntrap -- 'three' SIGHUP\n"` | `""` | 0 |

### Empty actions

E01 and E02 are the two remaining mismatches. E03 is a positive control for empty EXIT. The head keeps it while correctly forgetting the unrelated HUP action.

| Probe | Main stdout | Head stdout | GNU stdout | stderr | Exit |
| --- | --- | --- | --- | --- | --- |
| [E01](verify-pr5512/E01-empty.sh) Ignore HUP, DEBUG, ERR and RETURN, then set TERM | `"trap -- '' SIGHUP\ntrap -- 'new' SIGTERM\ntrap -- '' DEBUG\ntrap -- '' ERR\ntrap -- '' RETURN\n"` | `"trap -- '' SIGHUP\ntrap -- 'new' SIGTERM\ntrap -- '' DEBUG\ntrap -- '' ERR\ntrap -- '' RETURN\n"` | `"trap -- '' SIGHUP\ntrap -- 'new' SIGTERM\n"` | `""` | 0 |
| [E02](verify-pr5512/E02-errtrace.sh) Reset INT with an empty ERR action, first without and then with `-E` | `"trap -- '' ERR\nafter\ntrap -- '' ERR\ntraced\ntrap -- '' ERR\n"` | `"trap -- '' ERR\nafter\ntrap -- '' ERR\ntraced\ntrap -- '' ERR\n"` | `"trap -- '' ERR\nafter\ntraced\ntrap -- '' ERR\n"` | `""` | 0 |
| [E03](verify-pr5512/E03-zero.sh) Reset INT with an empty EXIT and a caught HUP | `"trap -- '' EXIT\ntrap -- 'old' SIGHUP\n"` | `"trap -- '' EXIT\n"` | `"trap -- '' EXIT\n"` | `""` | 0 |

## Reproduction

From a checkout containing this report and the initialized GNU submodule, run the following with Cargo, Python 3, GCC and Make available. Use the recorded commits for a repeat of these results. The main and parent runs intentionally continue past the failing test target. Each `*.json` contains one record per script. I used `--offline` with Cargo’s populated cache. Omit that flag if dependencies still need to be fetched.

```sh
git fetch origin main
git fetch origin pull/5512/head
git diff origin/main...FETCH_HEAD
probes="$PWD/cloud-reports/verify-pr5512"
work=$(mktemp -d)
test_name=fuzzfix3_trap_subshell_free
head_sha=115daafa24d6212dbe879b88de0f3cd9771ccd81

capture_probes() {
    for pass in 1 2 3; do
        python3 "$probes/run.py" "$1" > "$work/$2.$pass.json" || return 1
        if [ "$pass" != 1 ]; then
            cmp "$work/$2.1.json" "$work/$2.$pass.json" || return 1
        fi
    done
}

for rev in main parent head; do
    case "$rev" in
        main) sha=305f14c0d43e6380fdd6825da6b3515f0367f0a2 ;;
        parent) sha=ae6bab4bb7b390ee767cba1c9457f844d78c3b97 ;;
        head) sha=$head_sha ;;
    esac
    git worktree add --detach "$work/$rev" "$sha" || exit 1
    (
        set -e
        cd "$work/$rev" || exit 1
        export CARGO_TARGET_DIR="$work/build-$rev" LC_ALL=C
        cargo build --offline --locked --bin rubash || exit 1
        bin="$CARGO_TARGET_DIR/debug/rubash"
        "$bin" --version
        capture_probes "$bin" "$rev" || exit 1
        if [ "$rev" != head ]; then
            git show "$head_sha:tests/$test_name.rs" > "tests/$test_name.rs"
        fi
        git hash-object "tests/$test_name.rs"
        timeout 360 cargo test --offline --locked --test "$test_name" || echo "test exit $?"
        if [ "$rev" != parent ]; then
            for filter in issue70_subshell_trap_regressions:: issue520_err_trap_display_inheritance_regressions::; do
                timeout 360 cargo test --offline --locked --test issues_0001_0399 "$filter"
            done
        fi
    ) || exit 1
done

mkdir "$work/gnu"
git -C third_party/bash archive 9c465866b7d849378369ef700cbe2965aa9691e3 | tar -x -C "$work/gnu"
(cd "$work/gnu" && ./configure --without-bash-malloc && make -j3 bash) || exit 1
"$work/gnu/bash" --version
capture_probes "$work/gnu/bash" gnu || exit 1
cmp "$work/main.1.json" "$work/parent.1.json"
diff -u "$work/main.1.json" "$work/head.1.json"
diff -u "$work/gnu.1.json" "$work/head.1.json"
```
