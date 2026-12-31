# BASH_TRAPSIG lifetime in rubash

**The fix preserves an ERR handler's write to `BASH_TRAPSIG[1]` while restoring the caller's value at index zero.** It matched GNU Bash on every original probe and all eight focused write probes. No probe that matched GNU Bash on main became a mismatch.

[PR #5513](https://github.com/unixwin/rubash/pull/5513) describes the issue directly. Its description, discussion and commit do not identify a separate issue. The issues found by searching for `BASH_TRAPSIG`, [#227](https://github.com/unixwin/rubash/issues/227) and [#1649](https://github.com/unixwin/rubash/issues/1649), concern a suite hang and `BASH_MONOSECONDS` respectively.

I ran `git fetch origin main` and `git fetch origin pull/5513/head`, then reviewed the full diff from the PR's merge base `ae6bab4bb` to head `4ad154225`. I created `codex/c91-altfix-5513` from the fetched main `305f14c0d`. The implementation is `0eb0a08e2` and the expanded tests are `2927dd484`.

## What failed on main

On main, the pseudo-traps and the child-reaping path never set `BASH_TRAPSIG`. The signal and broken-pipe paths forced export and wrote only the environment mirror. An earlier assignment could shadow the number, and `declare -p` could leave a typed value behind.

These are the observed stdout lines from the PR description's cases. All runs had empty stderr. The script ending with `false` exited 1 on every shell. The others exited 0.

| Script | Main | GNU Bash, PR head and fix |
|---|---|---|
| `trap 'echo $BASH_TRAPSIG' EXIT` | blank | `0` |
| `trap 'echo $BASH_TRAPSIG' DEBUG; :` | blank | `65` |
| `trap 'echo $BASH_TRAPSIG' ERR; false` | blank | `66` |
| `set -T; trap 'echo $BASH_TRAPSIG' RETURN; f(){ :; }; f` | blank | `67` |
| `trap 'declare -p BASH_TRAPSIG' USR1; kill -USR1 $$; echo ${BASH_TRAPSIG-unset}` | `declare -x BASH_TRAPSIG="10"`<br>`10` | `declare -- BASH_TRAPSIG="10"`<br>`unset` |
| `BASH_TRAPSIG=zz; trap 'echo $BASH_TRAPSIG' USR1; kill -USR1 $$; echo $BASH_TRAPSIG` | `zz`<br>`zz` | `10`<br>`zz` |

The PR test file also exercises ERR inside USR1. Main printed `U=10`, `R=10`, `U2=10`. GNU Bash, the PR and the fix printed `U=10`, `R=66`, `U2=10`.

## Why element one disappeared

GNU Bash in `third_party/bash` at `9c465866b` uses the same sequence in `trap.c:328 run_pending_traps`, `trap.c:1027 run_exit_trap` and `trap.c:1109 _run_trap_internal`. The pseudo-signal numbers come from `trap.h:40–42`.

- `trap.c:297 save_bash_trapsig` saves a string. For an array, `variables.c:2475 get_variable_value` reads only index zero or key "0".
- `trap.c:307 set_bash_trapsig` binds the decimal signal number through `variables.c:3443 bind_var_to_int` and `variables.c:3386 bind_int_variable`. A fresh binding normally has no export attribute.
- `trap.c:313 restore_bash_trapsig` reassigns that string to the current variable. In `variables.c:3054 bind_variable_internal`, lines 3188–3203, scalar assignment to an array replaces only element zero. If there was no string, `variables.c:3819 unbind_variable_noref` removes the binding. An empty string counts as a saved value.

The PR restores a snapshot of the entire variable. That discards a successful write to any other element. This script exposes the loss even when the variable starts as a scalar.

```bash
BASH_TRAPSIG=seed
trap 'BASH_TRAPSIG[1]=kept; echo "in=$BASH_TRAPSIG/${BASH_TRAPSIG[1]} rc=$?"' ERR
false
echo "out=$BASH_TRAPSIG/${BASH_TRAPSIG[1]-lost}"
declare -p BASH_TRAPSIG
```

The vendored GNU Bash 5.3.20(1)-release and the fix printed

```text
in=66/kept rc=0
out=seed/kept
declare -a BASH_TRAPSIG=([0]="seed" [1]="kept")
```

The PR head printed

```text
in=66/kept rc=0
out=seed/lost
declare -a BASH_TRAPSIG=([0]="seed")
```

All four shells exited 0 with empty stderr. Main retained the write but printed `in=seed/kept rc=0`.

## Implementation

In [`src/executor/trap_exec/mod.rs`](../src/executor/trap_exec/mod.rs), `Executor::execute_trap_action` calls `shell_variable_value` before the handler and uses `apply_shell_assignment` for both binds. Normal assignment updates the typed value and its mirror together, respects existing attributes and keeps other elements visible. Cleanup runs even when the action returns a control-flow error. It removes the name and its marks if the original scalar was absent. Each bind preserves the command status because an array bind can change `exit_code`.

EXIT, DEBUG, ERR, RETURN, pending signals, reaped children and broken pipes all use this path. The platform signal table supplies the offset for the pseudo-signals. No runner forces export.

## Verification on Linux x86-64

I built **GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu)** from the checkout's pinned `third_party/bash` at `9c465866b7d8` in a separate build directory with `configure --disable-nls` and `make -j3`. This Linux environment has no WSL. The system `/usr/bin/bash` is **GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**. I used the vendored build for every semantic comparison. Windows, WSL and the full compatibility suite were outside these runs.

### Script comparisons

Each cell counts exact matches out of the scripts in that row. I compared stdout, stderr and exit status together, using the same LF-terminated file for all shells, `LC_ALL=C`, a clean environment, stdin from `/dev/null` and an eight-second timeout. The rows overlap in coverage and should not be summed.

| Probe group | Main | PR head | Fix | New mismatches vs main |
|---|---:|---:|---:|---:|
| PR description above | 0/6 | 6/6 | 6/6 | 0 |
| Individual scripts from the unchanged PR test | 0/7 | 7/7 | 7/7 | 0 |
| ERR writes to index or key 1 | 2/8 | 0/8 | 8/8 | 0 |
| Neighboring traps and variable attributes | 8/26 | 16/26 | 26/26 | 0 |
| Additional control flow, array and pipeline probes | 6/21 | 3/21 | 19/21 | 0 |
| Individual scripts from the expanded test | 2/13 | 7/13 | 13/13 | 0 |

The focused writes covered scalar promotion, an existing indexed array, an empty string, repeated append, a function local, nested USR1 and ERR, an associative array and failure status 42. For the existing array the handler saw `66 old spare` on GNU Bash and the fix. After the write these shells printed `declare -a BASH_TRAPSIG=([0]="base" [1]="new" [2]="spare")`. The PR showed only `66` on entry and restored `old`. On main, both the nested write and a neighboring USR1 array write tripped the debug consistency check in `tempenv_and_verify.rs`. Those runs count as mismatches.

The neighboring cases included signal numbers, CHLD, PIPE, unsetting, sparse arrays, namerefs, integer and readonly variables, export, `set -a`, `set -u`, suppressed ERR, early return, command substitutions, functions and pipeline stages.

I also ran vendored `trap2.sub`, `trap4.sub`, `trap6.sub`, `trap7.sub`, `trap8.sub` and `trap9.sub` as individual files with a 25-second timeout. Main and the fix each matched GNU Bash on **6/6**. The status for `trap2.sub` was 1 on all three binaries. The other scripts exited 0. These were focused checks, with `THIS_SH` set for GNU Bash and rubash using its own executable.

### Two pre-existing differences

- After `false | true` with `pipefail`, GNU Bash retained `PIPESTATUS=(1 0)` after ERR. Main, the PR and the fix returned `(0)`. The fix preserved the signal number, the write to index 1 and the failure status. The same `PIPESTATUS` difference occurred with an ERR handler that only printed the statuses and ran `:`.
- For a trapped failed `printf` into a closed pipe, GNU Bash printed both `printf: Broken pipe` and `printf: write error: Broken pipe`. Each rubash build printed only the latter. All reported signal 13, status 1 and an unset variable after the handler. The diagnostic difference remained when the trap just printed `caught`.

Both controls omitted `BASH_TRAPSIG` entirely. Neither difference was introduced by this change.

### Rust tests

Counts are **passed / failed**. [`tests/fuzzfix3_trap_bash_trapsig.rs`](../tests/fuzzfix3_trap_bash_trapsig.rs) was the only test file in #5513. It did not exist on main. I copied its original blob `568221752` into the detached main worktree and used that exact file on the PR head and at fix commit `0eb0a08e2` before adding tests. Each revision used its own Cargo target directory.

| Cargo test target | Main | PR head | Fix |
|---|---:|---:|---:|
| `fuzzfix3_trap_bash_trapsig` as submitted | 0 / 3 | 3 / 0 | 3 / 0 |
| Same file with the added tests | 2 / 7 | 3 / 6 | 9 / 0 |
| `cli_tests trap` | 11 / 0 | — | 11 / 0 |
| `executor_tests trap` | 26 / 0 | — | 26 / 0 |

I ran the expanded file unchanged on each implementation. In the detached PR worktree it had the target name `c91_expanded_trapsig` to keep the original file intact. The dash means I skipped that target on the PR. Cargo ran the integration tests using `-c` as written. The file comparisons above also ran every embedded script separately, so one failed assertion could not hide later probes.

```sh
export CARGO_PROFILE_DEV_DEBUG=0 LC_ALL=C
unset BASH_ENV BASH_TRAPSIG WINUXSH_ROOT
cargo test --locked --offline --test fuzzfix3_trap_bash_trapsig
cargo test --locked --offline --test cli_tests trap
cargo test --locked --offline --test executor_tests trap
```

`python3 scripts/check-rustfmt.py` and `git diff --check` passed. `sh scripts/validate-semantic-map.sh` exited 1 on both main and the fix with byte-identical output, including stale paths such as `src/executor/trap_exec.rs`. The new entry points to `src/executor/trap_exec/mod.rs`.

<details>
<summary>Replay the script comparisons, including both pipeline controls</summary>

Save this block as `replay.py` and run `python3 replay.py GNU MAIN PR FIX` from the rubash checkout with the four executable paths in that order. It reads the two test files from this branch's history. The controls are separate from the table.

```python
import re
import subprocess as sp
import sys
import tempfile
from pathlib import Path

gnu, main, pr, fix = (Path(arg).resolve() for arg in sys.argv[1:])
groups = {}
groups["description"] = {
    "x-exit": r'''trap 'echo $BASH_TRAPSIG' EXIT''',
    "x-debug": r'''trap 'echo $BASH_TRAPSIG' DEBUG; :''',
    "x-err": r'''trap 'echo $BASH_TRAPSIG' ERR; false''',
    "x-return": r'''set -T; trap 'echo $BASH_TRAPSIG' RETURN; f(){ :; }; f''',
    "x-declare": r'''trap 'declare -p BASH_TRAPSIG' USR1; kill -USR1 $$; echo ${BASH_TRAPSIG-unset}''',
    "x-zz": r'''BASH_TRAPSIG=zz; trap 'echo $BASH_TRAPSIG' USR1; kill -USR1 $$; echo $BASH_TRAPSIG''',
}
groups["write"] = {
    "write-scalar": r'''BASH_TRAPSIG=seed; trap 'BASH_TRAPSIG[1]=kept; echo "in=$BASH_TRAPSIG/${BASH_TRAPSIG[1]} rc=$?"' ERR; false; echo "out=$BASH_TRAPSIG/${BASH_TRAPSIG[1]-lost}"; declare -p BASH_TRAPSIG''',
    "write-indexed": r'''BASH_TRAPSIG=(base old spare); trap 'echo "in=${BASH_TRAPSIG[*]}"; BASH_TRAPSIG[1]=new; echo "set=$?"' ERR; false; declare -p BASH_TRAPSIG''',
    "write-empty": r'''BASH_TRAPSIG=''; trap 'BASH_TRAPSIG[1]=saved' ERR; false; echo "[$BASH_TRAPSIG] ${BASH_TRAPSIG[1]-missing}"''',
    "write-twice": r'''BASH_TRAPSIG=before; trap 'BASH_TRAPSIG[1]+=$BASH_TRAPSIG' ERR; false; false; declare -p BASH_TRAPSIG''',
    "write-local": r'''set -E; BASH_TRAPSIG=global; trap 'BASH_TRAPSIG[1]=local-write' ERR; f(){ local BASH_TRAPSIG=inner; false; declare -p BASH_TRAPSIG; }; f; declare -p BASH_TRAPSIG''',
    "write-nested": r'''BASH_TRAPSIG=base; trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG' ERR; trap 'false; echo "outer=${BASH_TRAPSIG[*]}"' USR1; kill -USR1 $$; declare -p BASH_TRAPSIG''',
    "write-assoc": r'''declare -A BASH_TRAPSIG=([0]=base [1]=old [key]=spare); trap 'echo "in=$BASH_TRAPSIG/${BASH_TRAPSIG[1]}"; BASH_TRAPSIG[1]=new' ERR; false; echo "out=$BASH_TRAPSIG/${BASH_TRAPSIG[1]}/${BASH_TRAPSIG[key]}"''',
    "write-status": r'''BASH_TRAPSIG=(seed old); trap 'echo "$? $BASH_TRAPSIG"; BASH_TRAPSIG[1]=kept' ERR; (exit 42); echo "$? ${BASH_TRAPSIG[*]}"''',
}
groups["neighbor"] = {
    "neighbor-unset": r'''trap 'BASH_TRAPSIG[1]=gone; echo "${BASH_TRAPSIG[*]}"' ERR; false; echo "${BASH_TRAPSIG-unset}/${BASH_TRAPSIG[1]-unset}"; BASH_TRAPSIG=again; declare -p BASH_TRAPSIG''',
    "neighbor-sparse": r'''BASH_TRAPSIG[3]=v; trap 'echo "$BASH_TRAPSIG/${BASH_TRAPSIG[3]}"; BASH_TRAPSIG[1]=v' ERR; false; echo "${BASH_TRAPSIG-unset}/${BASH_TRAPSIG[1]-unset}/${BASH_TRAPSIG[3]-unset}"''',
    "neighbor-exported": r'''export BASH_TRAPSIG=initial; trap 'declare -p BASH_TRAPSIG; printenv BASH_TRAPSIG' USR1; kill -USR1 $$; declare -p BASH_TRAPSIG; printenv BASH_TRAPSIG''',
    "neighbor-unexported": r'''trap 'printenv BASH_TRAPSIG || echo private; echo $BASH_TRAPSIG' USR1; kill -USR1 $$; printenv BASH_TRAPSIG || echo gone''',
    "neighbor-attr": r'''BASH_TRAPSIG=before; trap 'export BASH_TRAPSIG=changed' ERR; false; declare -p BASH_TRAPSIG; printenv BASH_TRAPSIG''',
    "neighbor-usr2": r'''trap 'echo U=$BASH_TRAPSIG; echo $(kill -l $BASH_TRAPSIG)' USR2; kill -USR2 $$; echo ${BASH_TRAPSIG-unset}''',
    "neighbor-pipe": r'''trap 'echo P=$BASH_TRAPSIG' PIPE; kill -PIPE $$; echo ${BASH_TRAPSIG-unset}''',
    "neighbor-chld": r'''trap 'echo C=$BASH_TRAPSIG' CHLD; /bin/true; echo ${BASH_TRAPSIG-unset}''',
    "neighbor-err-unset": r'''BASH_TRAPSIG=(old spare); trap 'unset BASH_TRAPSIG' ERR; false; declare -p BASH_TRAPSIG''',
    "neighbor-debug": r'''BASH_TRAPSIG=(old spare); trap 'echo "${BASH_TRAPSIG[*]}"; BASH_TRAPSIG[1]=seen' DEBUG; :; trap - DEBUG; declare -p BASH_TRAPSIG''',
    "neighbor-return": r'''set -T; BASH_TRAPSIG=base; trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG' RETURN; f(){ :; }; f; declare -p BASH_TRAPSIG''',
    "neighbor-exit": r'''BASH_TRAPSIG=(before spare); trap 'echo "$? ${BASH_TRAPSIG[*]}"' EXIT; exit 7''',
    "neighbor-signal": r'''BASH_TRAPSIG=(initial old); trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG' USR1; kill -USR1 $$; declare -p BASH_TRAPSIG''',
    "neighbor-err-status": r'''trap 'echo "err=$? $BASH_TRAPSIG"; :' ERR; false; echo "after=$? ${BASH_TRAPSIG-unset}"''',
    "neighbor-nested-exit": r'''trap 'echo "err=$? $BASH_TRAPSIG"' ERR; trap 'echo "exit=$? $BASH_TRAPSIG"' EXIT; set -e; false''',
    "neighbor-subshell": r'''trap 'echo "$(kill -l $BASH_TRAPSIG)"; (echo $BASH_TRAPSIG); echo $BASH_TRAPSIG | cat' USR1; kill -USR1 $$; :''',
    "neighbor-func": r'''f(){ echo $BASH_TRAPSIG; }; trap 'echo "$(f)"; f | cat' USR1; kill -USR1 $$; :''',
    "neighbor-early": r'''BASH_TRAPSIG=base; trap 'echo $BASH_TRAPSIG; return 7' USR1; f(){ kill -USR1 $$; }; f; echo "$? $BASH_TRAPSIG"''',
    "neighbor-ignored": r'''BASH_TRAPSIG=base; trap '' USR1; kill -USR1 $$; echo $BASH_TRAPSIG''',
    "neighbor-err-suppressed": r'''BASH_TRAPSIG=base; trap 'echo BAD' ERR; false || echo ok; if false; then :; fi; echo $BASH_TRAPSIG''',
    "neighbor-nounset": r'''set -u; trap 'echo $BASH_TRAPSIG' ERR; false; echo ${BASH_TRAPSIG-unset}''',
    "neighbor-indirect": r'''target=before; declare -n BASH_TRAPSIG=target; trap 'echo "$BASH_TRAPSIG $target"; BASH_TRAPSIG[1]=written' ERR; false; declare -p BASH_TRAPSIG target''',
    "neighbor-integer": r'''declare -i BASH_TRAPSIG=19; trap 'declare -p BASH_TRAPSIG' ERR; false; declare -p BASH_TRAPSIG''',
    "neighbor-readonly": r'''readonly BASH_TRAPSIG=initial; trap 'echo "$? $BASH_TRAPSIG"' ERR; false; echo "$? $BASH_TRAPSIG"''',
    "neighbor-allexport": r'''set -a; trap 'declare -p BASH_TRAPSIG; printenv BASH_TRAPSIG' ERR; false; echo ${BASH_TRAPSIG-unset}; printenv BASH_TRAPSIG || echo gone''',
    "neighbor-nontrap": r'''trap 'echo "err $? $BASH_COMMAND"' ERR; trap 'echo exit=$?' EXIT; false; echo after=$?''',
}
groups["additional"] = {
    "just-write": r'''BASH_TRAPSIG=before; trap 'BASH_TRAPSIG[1]=x' ERR; false; echo "$BASH_TRAPSIG ${BASH_TRAPSIG[1]-missing}"''',
    "index-before": r'''BASH_TRAPSIG=(seed old spare); trap 'echo "$? ${BASH_TRAPSIG[*]}"; BASH_TRAPSIG[1]=kept' ERR; (exit 42); echo "$? ${BASH_TRAPSIG[*]}"''',
    "err-promotion": r'''BASH_TRAPSIG=seed; trap 'BASH_TRAPSIG[1]=kept; echo "$? $BASH_TRAPSIG ${BASH_TRAPSIG[1]}"' ERR; false; declare -p BASH_TRAPSIG''',
    "err-assoc": r'''declare -A BASH_TRAPSIG=([0]=base [1]=old [key]=spare); trap 'BASH_TRAPSIG[1]=new' ERR; false; echo "$BASH_TRAPSIG ${BASH_TRAPSIG[1]} ${BASH_TRAPSIG[key]}"''',
    "err-unset": r'''trap 'BASH_TRAPSIG[1]=gone' ERR; false; echo "${BASH_TRAPSIG-unset} ${BASH_TRAPSIG[1]-unset}"; BASH_TRAPSIG=again; declare -p BASH_TRAPSIG''',
    "err-sparse": r'''BASH_TRAPSIG[3]=spare; trap 'echo "$BASH_TRAPSIG ${BASH_TRAPSIG[3]}"; BASH_TRAPSIG[1]=gone' ERR; false; echo "${BASH_TRAPSIG-unset} ${BASH_TRAPSIG[1]-unset} ${BASH_TRAPSIG[3]-unset}"''',
    "err-empty": r'''BASH_TRAPSIG=''; trap 'BASH_TRAPSIG[1]=kept' ERR; false; echo "[$BASH_TRAPSIG] ${BASH_TRAPSIG[1]-missing}"''',
    "err-nested": r'''BASH_TRAPSIG=seed; trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG' ERR; trap 'false; echo "${BASH_TRAPSIG[*]}"' USR1; kill -USR1 $$; echo "${BASH_TRAPSIG[*]}"''',
    "err-scalar": r'''BASH_TRAPSIG=before; trap 'BASH_TRAPSIG=changed; echo "$BASH_TRAPSIG"' ERR; false; declare -p BASH_TRAPSIG''',
    "err-return": r'''set -E; BASH_TRAPSIG=before; trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG; return 0' ERR; f(){ false; echo no; }; f; echo "$? ${BASH_TRAPSIG[*]}"''',
    "err-local-unset": r'''set -E; BASH_TRAPSIG=outer; trap 'BASH_TRAPSIG[1]=inner; echo "${BASH_TRAPSIG[*]}"' ERR; f(){ local BASH_TRAPSIG; false; declare -p BASH_TRAPSIG; }; f; echo "$BASH_TRAPSIG"''',
    "err-unset-one": r'''BASH_TRAPSIG=(seed old spare); trap 'unset "BASH_TRAPSIG[1]"' ERR; false; declare -p BASH_TRAPSIG''',
    "err-dual": r'''BASH_TRAPSIG=(base old); trap 'BASH_TRAPSIG[0]=override; BASH_TRAPSIG[1]=kept' ERR; false; declare -p BASH_TRAPSIG''',
    "err-convert": r'''BASH_TRAPSIG=seed; trap 'BASH_TRAPSIG=(discard keep)' ERR; false; declare -p BASH_TRAPSIG''',
    "signal-write": r'''BASH_TRAPSIG=(seed old); trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG; return 7' USR1; f(){ kill -USR1 $$; }; f; echo "$? ${BASH_TRAPSIG[*]}"''',
    "err-pipeline": r'''set -o pipefail; BASH_TRAPSIG=(seed old); trap 'echo "$? ${PIPESTATUS[*]} $BASH_TRAPSIG"; BASH_TRAPSIG[1]=kept' ERR; false | true; echo "$? ${PIPESTATUS[*]} ${BASH_TRAPSIG[*]}"''',
    "err-set-e": r'''set -e; BASH_TRAPSIG=(seed old); trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG' ERR; trap 'echo "exit=$? ${BASH_TRAPSIG[*]}"' EXIT; false''',
    "err-func-change": r'''set -E; BASH_TRAPSIG=(outer old); trap 'BASH_TRAPSIG[1]=kept' ERR; f(){ false; :; }; f; declare -p BASH_TRAPSIG''',
    "pipe-broken": r'''( trap 'echo "caught=$BASH_TRAPSIG" >&2' PIPE; printf '%70000s' x; echo "pst=$? ${BASH_TRAPSIG-unset}" >&2 ) | true
echo "p=${PIPESTATUS[0]}"''',
    "debug-status": r'''shopt -s extdebug; BASH_TRAPSIG=(seed old); trap 'false' DEBUG; echo should-skip; trap - DEBUG''',
    "same-name-func": r'''BASH_TRAPSIG(){ echo hi; }; trap 'echo $BASH_TRAPSIG' ERR; false; BASH_TRAPSIG; echo ${BASH_TRAPSIG-unset}''',
}
groups["controls"] = {
    "pipe-status-only": r'''set -o pipefail; trap 'echo "in=$? ${PIPESTATUS[*]}"; : ' ERR; false | true; echo "out=$? ${PIPESTATUS[*]}"''',
    "pipe-diagnostic-only": r'''( trap 'echo caught >&2' PIPE; printf '%70000s' x; echo "pst=$?" >&2 ) | true
echo "p=${PIPESTATUS[0]}"''',
}

test = "tests/fuzzfix3_trap_bash_trapsig.rs"
for name, rev in [("original", "056c4251d"), ("expanded", "2927dd484")]:
    source = sp.check_output(["git", "show", f"{rev}:{test}"], text=True)
    scripts = re.findall('r#"(.*?)"#', source, re.S)
    groups[name] = {f"{name}-{i}": s for i, s in enumerate(scripts)}

with tempfile.TemporaryDirectory() as cwd:
    env = dict(LC_ALL="C", PATH="/usr/bin:/bin", HOME=cwd, __RUBASH_NO_UPSTREAM_SCRIPTS="1")
    for group, cases in groups.items():
        matches = [0, 0, 0]
        new = []
        for name, script in cases.items():
            path = Path(cwd) / (name + ".sh")
            path.write_text(script + "\n")
            results = []
            for shell in (gnu, main, pr, fix):
                run = sp.run([shell, path.name], cwd=cwd, env=env, stdin=sp.DEVNULL,
                             capture_output=True, timeout=8)
                results.append((run.returncode, run.stdout, run.stderr))
            for i, value in enumerate(results[1:]):
                matches[i] += value == results[0]
            if results[3] != results[0]:
                print(name, "GNU", results[0], "fix", results[3])
                if results[1] == results[0]:
                    new.append(name)
        print(group, len(cases), "matches (main, PR, fix)", matches, "new", new)
```

</details>
