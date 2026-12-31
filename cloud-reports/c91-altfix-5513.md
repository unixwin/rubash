# BASH_TRAPSIG lifetime in rubash

[PR #5513](https://github.com/unixwin/rubash/pull/5513) describes the bug directly. Its description, discussion and commit do not identify a separate issue. I fetched `pull/5513/head`, reviewed the full diff from its merge base `ae6bab4bb`, and started `codex/c91-altfix-5513` at the fetched `origin/main`, `305f14c0d`. The PR head is `4ad154225`.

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

GNU Bash 5.3.20(1)-release, built here from the vendored source, printed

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

Both exited 0 with empty stderr. Main retained the write but printed `in=seed/kept rc=0`.
