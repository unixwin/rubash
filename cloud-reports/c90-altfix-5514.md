# Alternative fix for rubash #5514

**The branch matched GNU Bash on all 61 focused scripts.** It corrected 28 differences from main and introduced none in this set. The original PR fixed the function probes but lost the caller's positional arguments during top-level source completion.

## Revisions and comparison method

- Branch `codex/c90-altfix-5514` starts at fetched `origin/main` `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The runtime fix is `c09c02474`. The expanded tests are in `c57eb32f5`.
- I ran `git fetch origin pull/5514/head` and built `835aa12035f67b3d13acb702a80ccfae44bf7b59` in a detached worktree. I read [#5514](https://github.com/unixwin/rubash/pull/5514), its discussion, commit and full diff from merge base `ae6bab4bb`. The PR describes the issue directly. I found no separately linked issue. I also checked [#521](https://github.com/unixwin/rubash/issues/521) on command skipping and [#1162](https://github.com/unixwin/rubash/issues/1162) on explicit returns in DEBUG traps.
- The reference was **GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu)** built here from `third_party/bash` at `9c465866b7d849378369ef700cbe2965aa9691e3` with `configure --without-bash-malloc --disable-nls` and `make -j3 bash`. This was a native Linux run. The repository's WSL environment was unavailable.
- I built the three Rubash revisions in separate target directories with Cargo, `--locked` and `CARGO_PROFILE_DEV_DEBUG=0`. Each probe ran from a script file under `LC_ALL=C` with an 8-second timeout. A match requires identical stdout, stderr and process status. Every driver exited 0 and had empty stderr. The drivers print the function or builtin status immediately, so a wrong status still fails the comparison.
- Separate system-shell cross-check, **GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED** (`/bin/bash`). It agreed with the locally built reference on 61/61 scripts. The tables use the locally built reference.

## Script results

| Matching scripts | Main | PR head | Alternative |
| --- | ---: | ---: | ---: |
| PR description and test probes | 1/5 | 5/5 | 5/5 |
| Top-level source and dot completion | 12/12 | 0/12 | 12/12 |
| Neighboring source and dot behavior | 20/44 | 42/44 | 44/44 |
| **Total** | **33/61** | **47/61** | **61/61** |

The first row counts the PR description and the test file's similar function probe separately. The loop and conditional ran independently because the Rust test stops at its first failed assertion. The completion cases cover EOF, inherited arguments, explicit `return 7`, a failing last command, an empty file and a DEBUG trap armed by the file's last command. Each ran under both `source` and `.`. Neighboring cases include argument replacement, `shift`, repeated and nested calls, disabled tracing, statuses 1 and 3, and returns from active bodies.

### Original failure on main

```bash
shopt -s extdebug; f(){ echo 1; echo stop; echo 2; }; trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG; f; echo after $?
```

| Probe | Main stdout, escaped | GNU Bash 5.3.20, PR head and alternative stdout, escaped |
| --- | --- | --- |
| Description and function test | `1\n2\nafter 0\n` | `1\nafter 2\n` |
| Loop | `h1\nh2\nno\nh=0\n` | `h1\nh=2\n` |
| Conditional | `no\nno2\ng=0\n` | `g=2\n` |
| Top-level skip | `top=0\n` | `top=0\n` |

### Regression on the PR head

Put `echo "in $# $1"` in a file named `inner` and run this driver alongside it.

```bash
set -- 'outer a' '' end
shopt -s extdebug
trap 'case $armed in yes) armed=no; (exit 2);; esac' DEBUG
trap 'armed=yes; echo skipped; echo kept' RETURN
source ./inner temp
printf 'after %s %s <%s> <%s> <%s>\n' "$?" "$#" "$1" "$2" "$3"
```

The PR head stopped the RETURN action early and left the temporary argument installed.

```text
in 1 temp
after 0 1 <temp> <> <>
```

GNU Bash 5.3.20, main and the alternative all printed the remaining command and the complete caller argument list, including the empty second argument.

```text
in 1 temp
kept
after 0 3 <outer a> <> <end>
```

Adding `return 7` at the end of `inner` gave `after 7 3 <outer a> <> <end>` on the alternative and the reference. The PR head still gave `after 0 1 <temp> <> <>`. With no temporary arguments the PR still lost `kept`, even though the caller's arguments survived.

## Why the fix works

GNU `trap.c:1263 run_debug_trap` checks for a live return target at line 1310. Main treated all nonzero DEBUG statuses under `extdebug` as a command skip. The PR added a forced return for status 2 but used the source builtin's nesting depth. That counter stays elevated while the file's RETURN trap runs. A spurious return there bypassed argument restoration in `execute_source_with_args`.

The alternative records the function depth at entry to the innermost sourced body and restores the previous value immediately after evaluating it. This matches `builtins/evalfile.c:77 evalfile_internal` and `:383 source_file`, which remove the file's return target before firing RETURN at line 395. A DEBUG status of 2 now follows the existing return path in a live function or file. At top level it skips only the pending command.

When an inner RETURN action returns to an enclosing file, the file cleans up the inner argument list before its own RETURN trap. A function fires its trap first. The probes observed `ret 1 middle` for the enclosing file and `ret 1 temp` for the function. The ordering follows `builtins/evalstring.c:212 parse_and_execute_cleanup`, `builtins/source.def:102 uw_maybe_pop_dollar_vars` and `execute_cmd.c:5181 execute_function` (lines 5369–5379). The existing top-level `set --` exception remains in effect.

## Test results

Each entry below gives **passed / failed**. The PR added one test file, `tests/fuzzfix3_trap_debug_return2.rs`. I copied it unchanged into the detached main worktree and ran it against main's runtime. The first branch commit contains the identical file. I then ran the expanded file against all three runtimes.

| Test target | Main | PR head | Alternative |
| --- | ---: | ---: | ---: |
| Original PR file | 1 / 1 | 2 / 0 | 2 / 0 |
| Expanded file | 2 / 4 | 4 / 2 | 6 / 0 |
| Selected `cli_tests` | 4 / 0 | — | 4 / 0 |
| Selected `issues_0001_0399` | 24 / 0 | — | 24 / 0 |
| Selected `issues_1000_1299` | 4 / 0 | — | 4 / 0 |

The two expanded tests that failed on the PR head cover top-level completion and an inner file returning to an enclosing file. I also compiled the expanded test harness with `CARGO_BIN_EXE_rubash` pointing to the locally built GNU Bash 5.3.20. All 6 tests passed against that reference. Dashes indicate targets I did not run on the PR head.

```sh
export CARGO_PROFILE_DEV_DEBUG=0
cargo test --locked --test fuzzfix3_trap_debug_return2
cargo test --locked --no-fail-fast --test issues_0001_0399 --test issues_1000_1299 \
  --test cli_tests -- issue521_extdebug issue524_trap_exit issue1162_1164 issue203_204 \
  'scripts::source' 'scripts::command_dot'
```

I ran `dbg-support.tests` and `dbg-support2.tests` directly in `third_party/bash/tests` with `THIS_SH` set to each executable, `LC_ALL=C`, `__RUBASH_NO_UPSTREAM_SCRIPTS=1` and a 40-second timeout. For each file, main and the alternative matched the reference byte-for-byte on both streams and exited 0. These are focused checks. I did not run the full repository or WSL suites.

`python3 scripts/check-rustfmt.py` passed. `sh scripts/validate-semantic-map.sh` exited 1 on both main and the branch with the same 16 missing-path diagnostics, including the old `src/executor/trap_exec.rs` path. The new row references the current module. No new diagnostic appeared.

<details>
<summary>Replay all 61 scripts with Python 3</summary>

Save the block as `replay.py` and run `python3 replay.py /path/to/built/bash /path/to/main/rubash /path/to/pr/rubash /path/to/fix/rubash`. The first argument should be the Bash built from the pinned submodule.

```python
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

bash, main, pr, fix = [Path(arg).resolve() for arg in sys.argv[1:]]
totals = Counter()
matches = Counter()
new_differences = []

def probe(group, name, driver, inner="", mid=""):
    with tempfile.TemporaryDirectory() as tmp:
        for filename, text in (("driver", driver), ("inner", inner), ("mid", mid)):
            Path(tmp, filename).write_text(text.rstrip() + "\n")
        def run(exe):
            p = subprocess.run([exe, "driver"], cwd=tmp, capture_output=True, timeout=8,
                               env=dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=tmp))
            return p.returncode, p.stdout, p.stderr
        reference = run(bash)
        totals[group] += 1
        ok = {exe: run(exe) == reference for exe in (main, pr, fix)}
        for exe, same in ok.items():
            matches[group, exe] += same
        if ok[main] and not ok[fix]:
            new_differences.append((group, name))
        if not ok[fix]:
            print("Mismatch", group, name)

opt = "shopt -s extdebug\n"
debug = """trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG\n"""
once = """trap 'case $armed in yes) armed=no; (exit 2);; esac' DEBUG\n"""
ret = """trap 'echo "ret $# $*"' RETURN\n"""
start = "set -- 'outer a' '' end\n"
after = """printf 'after %s %s <%s> <%s> <%s>\\n' "$?" "$#" "$1" "$2" "$3"\n"""
inside = 'echo "in $# $1"\n'
body = inside + "echo stop\necho no\n"
fn = "f(){ echo 1; echo stop; echo 2; }; "
probe("PR", "description", "shopt -s extdebug; " + fn + debug.strip() + "; f; echo after $?")
for name, script in [
    ("function", "f() { echo 1; echo stop; echo 2; }; f; echo after $?"),
    ("loop", "h() { for i in 1 2; do echo h$i; echo stop; done; echo no; }; h; echo h=$?"),
    ("if", "g() { if echo stop; then echo no; fi; echo no2; }; g; echo g=$?"),
    ("top", "echo stop; echo top=$?"),
]:
    probe("PR", name, opt + debug + script)

for op in ("source", "."):
    call = op + " ./inner temp\n"
    bare = op + " ./inner\n"
    outer = op + " ./mid middle\n"
    complete = opt + once + "trap 'armed=yes; echo skipped; echo kept' RETURN\n"
    for name, cmd, content in [
        ("eof", call, inside), ("inherit", bare, inside), ("return", call, inside + "return 7"),
        ("false", call, "false"), ("blank", call, ""),
    ]:
        probe("completion", op + name, start + complete + cmd + after, content)
    probe("completion", op + "armed", start + opt + once + ret + call + after, "armed=yes")

    trap = opt + debug
    for name, pre, cmd, content in [
        ("plain", "", call, inside), ("inherit", "", bare, inside),
        ("return", "", call, inside + "return 9\necho no"),
        ("set", "", call, "set -- alpha beta"),
        ("shift", "", op + " ./inner temp arg\n", 'shift\necho "$@"'),
        ("skip1", trap.replace("exit 2", "exit 1"), call, body),
        ("skip3", trap.replace("exit 2", "exit 3"), call, body),
        ("off", "set -T\n" + debug, call, body),
        ("untraced", opt + "set +T\n" + debug, call, body),
        ("trap", trap + ret, call, inside), ("body", trap, call, body),
        ("bare", trap, bare, body), ("body-ret", trap + ret, call, body),
        ("body-set", trap, call, "set -- alpha beta\n" + body),
        ("if", trap, call, "if echo stop; then echo then; fi\necho no"),
        ("loop", trap, call, 'for x in a b; do echo "$x"; echo stop; done\necho no'),
        ("repeat", trap, call + 'echo "first $? $# $1"\n' + call, body),
        ("in-fn", trap, 'f(){ ' + call + 'echo "fn $? $# $*"; }; f arg other\n', body),
        ("fn-in-file", trap, call, 'f(){ echo stop; echo no; }; f arg\necho "inner $? $# $*"'),
        ("fn-ret", opt + once + ret, "f(){ " + call + "echo no; }; f arg other\n", "armed=yes"),
    ]:
        probe("neighbor", op + name, start + pre + cmd + after, content)
    probe("neighbor", op + "outer", start + trap + outer + after, body, call + 'echo "mid $? $# $*"')
    probe("neighbor", op + "outer-ret", start + opt + once + ret + outer + after, "armed=yes", call + "echo no")

for group, n in totals.items():
    print(group, n, "matches on main, PR and fix", *(matches[group, x] for x in (main, pr, fix)))
print("New differences", new_differences)
```

</details>
