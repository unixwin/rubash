# C97 · Jobs and traps (B30–B32)

The base was `unixwin/rubash` main at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The branch is `codex/c97-b54-jobs-traps`. Only B31 and B32 diverged. GNU Bash 5.3.20 remains the target outside these changes.

## Probe results

Each cell gives JSON `[stdout,stderr,exit]`. The reference is the T73 ledger for GNU Bash 5.4.0(1)-devel at `fbf370326d`.

| Item | Verdict | Unmodified main | Branch | Devel |
| --- | --- | --- | --- | --- |
| B30 | already-aligned | `["ok\ndone\n","",0]` | pending | `["ok\ndone\n","",0]` |
| B31 | pending | `["","",1]` | pending | `["err\n","",1]` |
| B32 | pending | `["false\n","",1]` | pending | `["f\n","",1]` |

I built Rubash with `cargo build --locked --bin rubash` and ran each supplied script verbatim as `"$SH" --noprofile --norc -c "$script" p` on Linux. Each process had empty stdin, a fresh working directory as HOME, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and `TERM=dumb`. The harness compared raw stdout and stderr separately and checked exit status. B30 matched on all five main runs.

As an independent 5.3 check, I built the vendored GNU Bash 5.3.20 (`9c465866`) natively on Linux because this environment has no WSL. With LF script files, GNU returned B30 `["done\nok\n","",0]`, B31 `["","",1]` and B32 `["false\n","",1]`. Main Rubash gave the same results in file mode as in the main column above.

## Source and scope

GNU source locations below refer to `third_party/bash` at the vendored revision.

- **B30** — `builtins/wait.def:112 wait_builtin` and `jobs.c:2796 wait_for_background_pids` own the operand-free wait path. [cf8a2518](https://github.com/bash-collection/bash/commit/cf8a2518c8b94f75b330d398f5daa0ee21417e1b) forwards the flags to each wait. Rubash already waits through the stop. No jobs or wait code changed.
- **B31** — `builtins/break.def:63 break_builtin` and `:108 continue_builtin` set a pending break on a nonpositive count and return failure. `execute_cmd.c:624 execute_command_internal` checks for pending loop control at entry and runs ERR on eligible simple-command failures. [5e427bb1](https://github.com/bash-collection/bash/commit/5e427bb15d701245350c890be4dae6b339a2cea0) suspends loop control during the action in `trap.c:1109 _run_trap_internal`, reached via `trap.c:1321 run_error_trap`.
- **B32** — `execute_cmd.c:4468 execute_simple_command` records the command read by `variables.c:1558 get_bash_command`. [cf8a2518](https://github.com/bash-collection/bash/commit/cf8a2518c8b94f75b330d398f5daa0ee21417e1b) saves the caller's command in the function frame in `execute_cmd.c:5181 execute_function`.
