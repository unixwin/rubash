# Process identity projections (rubash#1582)

Status: **ruled**. The owner ruling of 2026-10-31 picked option A below:
keep the pid+depth `$BASHPID` projection for in-process subshell levels,
and write the projection rules down. This document is that written rule,
which the ruling names as the condition for closing rubash#1582. The
shape table and the option analysis come from the investigation report
on the issue (2026-10-29); both columns were re-measured on 2026-12-03
(see [Measurement](#measurement)).

## The GNU contract

GNU bash forks a real process for every subshell level, so its identity
variables are plain process facts:

| Name | GNU source (bash 5.3, vendored tree) | Value |
|---|---|---|
| `$$` | `variables.c:546` `dollar_dollar_pid = getpid ()` in `initialize_shell_variables` | the shell's pid, set once at startup; every forked subshell inherits it |
| `$PPID` | `variables.c:606` calls `set_ppid` (`variables.c:970`) once, from `initialize_shell_variables` | the shell's parent pid at startup; subshells inherit it and never refresh it |
| `$BASHPID` | `variables.c:1511` `get_bashpid` returns `getpid ()` (registered at `variables.c:1864`) | the pid of the process expanding it, so it is distinct at every level |

The consequence is that at **every** level, a child spawned from that
level sees a `$PPID` equal to that level's `$BASHPID`.

## Rubash's realization

Rubash runs `( … )` subshells, `$( … )` captures, pipeline stages and
function bodies in-process; that no-fork execution is an architectural
premise. Only these shapes are realized as real processes:

- `&` jobs, through the async wrapper respawn;
- coproc bodies;
- process-substitution producers and consumers;
- external commands.

| Name | Rubash rule | Real or projected |
|---|---|---|
| `$$` | The session's shell pid. Every respawn site stamps it into the child as `__RUBASH_SHELL_PID`: `&` in `compound_exec/background.rs`, coproc in `compound_exec/coproc.rs`, the output procsub consumer in `external_setup.rs` `spawn_output_process_substitution_child`, and the input procsub producer in `trap_exec.rs`. | Real: GNU-identical at every level. |
| `$PPID` | `support_names::ppid_value`: `getppid` (NtQueryInformationProcess on Windows) at startup, then frozen. In-process levels share it. | Real: GNU-identical at in-process levels (pinned by `issue1582_ppid_is_frozen_in_subshell`). |
| `$BASHPID` | `Executor::bashpid_value` (`dynamic_arrays.rs`) = real pid + (`subshell_depth` − `bashpid_origin_depth`). The origin is the level this process's own spawn realized: 0 for an ordinary shell, and seeded through `__RUBASH_BG_BASHPID_BASE` at the same four respawn sites (rubash#1095, plus #2243 for the coproc and input-producer seeds). | Real at the top level and at every spawn-realized level. **Projected** at in-process levels. |
| `kill $BASHPID` at an in-process level | Intercepted (rubash#1461, `limit_builtins.rs`): the layer dies by the signal with status 128+N, and the host process lives on. | Consistent with the projection (pinned by `issue1582_kill_own_bashpid_stays_scoped_to_the_subshell`). |

## The projection and its trade-off

An in-process level has no process of its own. Its `$BASHPID` can
therefore satisfy at most two of these three properties:

1. it equals the real `$PPID` of the children it spawns (GNU's
   consequence above);
2. it is distinct at every nesting level (a `tmp=/tmp/x.$BASHPID` scratch
   name never collides with its parent's or its child's);
3. `kill $BASHPID` acts on that level only.

The options were:

- **Option A (ruled).** Use the realized ancestor's pid plus the depth
  offset. This keeps 2 and 3 and gives up 1.
- **Option B.** Set `$BASHPID` to the realized ancestor's pid. This gains
  1 but loses 2: every nested level reads the same value, so sibling and
  parent scratch names collide. Keeping 3 would then need a kill
  interception that also swallows a legitimate `kill <host pid>` from
  inside the subshell, which in GNU kills the parent. Rejected: the cost
  is out of proportion.
- **Option C.** Fork a real process per level. This contradicts the
  architectural premise and was ruled out.

## Observable consequences

At every in-process level, a spawned child's `$PPID` names the host
process, while the level's `$BASHPID` reads host pid + offset.

| Shape | GNU 5.3.20 | Rubash |
|---|---|---|
| Top level | `$BASHPID` = child's `$PPID` | same, the real pid |
| `( … )` at depth 1 | same | `$BASHPID` = host+1, child's `$PPID` = host (**diverges**) |
| `( ( … ) )` at depth 2 | same | host+2 vs host (**diverges**, and the gap grows with depth) |
| `{ …; } \| cat` pipeline stage, `$( … )` | same | host+1 vs host (**diverges**, same root) |
| `( … ) &` | same | same: a spawn-realized level, real pid |
| Coproc body, procsub producer/consumer | same | same: spawn-realized, origin seeded (#2243) |
| `$PPID` inside `( … )` | frozen at the startup value | frozen (**same**) |
| `( kill -TERM $BASHPID )` | that level dies, status 143 | that level dies, status 143 (**same**) |
| Sequential sibling `( … ); ( … )` | distinct real pids | both read host+1 |

The last row is a projection artifact. Two siblings' lifetimes never
overlap, so the reuse has the same nature as a real pid being reused.

## Rules for code and tests

1. A new spawn site that realizes a fork-shaped child must stamp both
   `__RUBASH_SHELL_PID` and the `$BASHPID` origin base
   (`__RUBASH_BG_BASHPID_BASE`, together with the subshell depth). If it
   stamps only the depth, the child's `$BASHPID` reads its real pid + 1,
   which is the bug class #2243 fixed for the coproc and input-producer
   sites.
2. Engine code that needs a real process id for an OS operation (signal
   delivery, waits, process-tree walks) must use the real pid
   (`std::process::id()` or the child handle), never the projected
   `$BASHPID`.
3. A test may assert `$BASHPID == child $PPID` only at a spawn-realized
   level (top level, `&`, coproc, process substitution). At an
   in-process level the divergence is the ruled behavior, not a bug.
4. The standing pins live in `tests/regression.rs` `mod issue_1582`:
   - async subshell;
   - frozen `$PPID`;
   - kill scoping;
   - coproc, input-producer and output-consumer origin seeds.

## Measurement

The probe below was run as a script file on 2026-12-03:

- GNU: WSL `/usr/local/bin/bash` 5.3.20.
- Rubash: the Windows debug build of the tree that adds this document,
  with WinuxCmd on PATH for the probe's helper commands.

In both shells the child is `"$BASH" -c 'echo "$PPID"'`, which writes to
a file, because a `$( )` capture would add its own fork between the
level under test and the child.

```bash
d=${TMPDIR:-/tmp}/p1582.$$; mkdir -p "$d"
probe() { "$BASH" -c 'echo "$PPID"' > "$d/$1"; echo "$BASHPID" > "$d/$1.bp"; }
same() { read -r x < "$d/$1"; read -r y < "$d/$1.bp"; [ "$x" = "$y" ] && echo y || echo n; }
probe top;            echo "top: $(same top)"
( probe flat1 );      echo "flat1: $(same flat1)"
( ( probe flat2 ) );  echo "flat2: $(same flat2)"
( probe async ) & wait $!; echo "async: $(same async)"
{ probe pipe; } | cat; echo "pipe_stage: $(same pipe)"
```

Results:

- GNU 5.3.20 prints `y` for all five shapes.
- Rubash prints `y` for `top` and `async`, and `n` for `flat1`, `flat2`
  and `pipe_stage`, as the table above states.
- The same run's extra rows match the table too. GNU keeps `$PPID`
  frozen in `( … )`, gives sequential siblings distinct `$BASHPID`s, and
  ends `( kill -TERM $BASHPID; … )` at 143. Rubash keeps `$PPID` frozen,
  gives both siblings the same value, and also ends at 143.

The issue's 2026-10-29 Linux measurement, against self-compiled GNU
5.3.20 and a rubash debug build, shows the same rubash column.
