# P05 · T93 restricted-state replication

**I did not find the original T93 report text in the repository. All 21
probes are a reconstruction of the restricted-state family.**

**13 of 21 matched GNU Bash 5.3.20 on current main.** Ten of those matches
previously diverged in older Rubash builds. Eight differences remain.
All eight affect stdout. Probe 17 also differs on stderr, and probe 09
also differs in exit status. Three independent runs produced identical
results for every probe. No shell code changed.

## Scope and provenance

I searched the fetched branch, tag and pull request history of `unixwin/rubash`
(1,220 heads, 17 tags, 2,978 pull heads and 93 merge refs, 13,247 reachable
commits). The search covered commit messages, filenames and text blobs
for T93 and variants, restricted state and 21-probe references. GitHub
issue and comment searches for T93 yielded no report either.

The IDs below are local to this reconstruction. **The exact T93 inputs,
order and original verdicts remain unverified.** Cases 01–04 use the
script bytes of [C39 at 34724c583](https://github.com/unixwin/rubash/tree/34724c5836e3649719c3f775bd450cc4e1e1e5d8/cloud-reports/c39-shopt-battery/probes)
in the order `default-restricted_shell`, `set-restricted_shell`,
`unset-restricted_shell`, `edge-restricted`. I checked each script against
its Git blob and reran it on the pinned GNU build. C39 used Bash 5.2.37.
Cases 05–21 extend the state checks in [issue 626](issue626-restricted-invocation.md),
[the #2576 tests](../tests/issues_2500_2699/issue2576_dead_shopt_regressions.rs)
and GNU's `tests/rsh.tests` to distinguish invocation, runtime restriction,
option queries, startup behavior and scope.

## Comparison

- Tested `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`.
  The freshly built native CLI reported `build: 305f14c0d (debug)`.
- Built `third_party/bash` at `9c465866b7d849378369ef700cbe2965aa9691e3`.
  Its banner was `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)`.
  Both binaries ran on x86-64 Linux in Codex Cloud. These results cover
  the individual script probes only. No Windows, WSL or upstream suite
  certification is implied.
- Each shell got a fresh directory and HOME, an existing `sky` directory,
  the same LF script bytes under `case.sh`, empty stdin, `LC_ALL=C`,
  `PATH=/usr/bin:/bin` and a five-second timeout. The [runner](../scripts/audit/p05-t93-replication.py)
  supplies a minimal environment and invokes `shell --noprofile --norc [flag] case.sh`
  using each absolute executable. Case 07 sets argv[0] to `rbash`.
  Case 17 adds `BASH_ENV=startup.sh`. Case 18 adds `BASHOPTS=nullglob`
  and `SHELLOPTS=noclobber`.
- Compared stdout bytes, stderr bytes and integer exit status separately
  with no normalization. I also verified the saved files with `cmp`.
  No probe timed out or exited by signal.

## Per-probe evidence

A state line prints `$-`, then `q`, the return status of
`shopt -q restricted_shell` (0 means on), `b`, membership of
`restricted_shell` in `BASHOPTS`, and `s`, membership of `restricted` in
`SHELLOPTS` (1 means present). In 18, the nullglob and noclobber numbers
are query statuses (0 means enabled). “Set” and “unset” for the shopt mean
`shopt -s restricted_shell` and `shopt -u restricted_shell`.

`\n` means one LF byte. “Same” repeats the GNU bytes. Stderr is shared
except in 17. “cd N” expands to `case.sh: line N: cd: restricted\n`.
E15, E16 and E21 appear below with a final LF on every line.
**Resolved** marks a byte and status match with a demonstrated earlier
difference. **Match** records equality without an established earlier failure.

| ID | Probe | GNU stdout | Rubash stdout | Stderr | Exit GNU / Rubash | Result |
|---|---|---|---|---|---|---|
| 01 | Default, print shopt | `shopt -u restricted_shell\n` | same | empty | 1 / 1 | Match |
| 02 | Set shopt, print it, cd | `shopt -u restricted_shell\n` | same | empty | 0 / 0 | Resolved |
| 03 | Unset shopt, print it, cd | `shopt -u restricted_shell\n` | same | empty | 0 / 0 | Match |
| 04 | `-r`, print before and after unset, cd | `shopt -s restricted_shell\nshopt -s restricted_shell\n` | same | cd 4 | 1 / 1 | Resolved |
| 05 | `-r` | `hrB q=0 b=0 s=0\n` | same | empty | 0 / 0 | Resolved |
| 06 | `--restricted` | `hrB q=0 b=0 s=0\n` | same | empty | 0 / 0 | Resolved |
| 07 | `rbash` as argv[0] | `hrB q=0 b=0 s=0\n` | same | empty | 0 / 0 | Resolved |
| 08 | `-r`, enable nullglob | `hrB q=0 b=1 s=0\n` | same | empty | 0 / 0 | Resolved |
| 09 | `set -r`, query and print shopt | `hrB q=1 b=0 s=0\nshopt -u restricted_shell\n` | `hrB q=0 b=0 s=0\nshopt -s restricted_shell\n` | empty | 1 / 0 | **DIFF** |
| 10 | `set -r`, enable nullglob | `hrB q=1 b=0 s=0\n` | `hrB q=0 b=1 s=0\n` | empty | 0 / 0 | **DIFF** |
| 11 | `set -r`, first write sets shopt | `write=0\nhrB q=0 b=1 s=0\n` | same | empty | 0 / 0 | Match |
| 12 | `set -r`, first write unsets shopt | `write=0\nhrB q=0 b=1 s=0\n` | same | empty | 0 / 0 | Resolved |
| 13 | Set shopt, `set -r`, unset shopt | `hrB q=1 b=0 s=0\n` | `hrB q=0 b=1 s=0\n` | empty | 0 / 0 | **DIFF** |
| 14 | Unset shopt, `set -r`, set shopt | `hrB q=1 b=0 s=0\n` | `hrB q=0 b=1 s=0\n` | empty | 0 / 0 | **DIFF** |
| 15 | `set +r` before and after `set -r`, cd | `initial=0\nclear=1 flags=hrB\n` | same | E15 | 1 / 1 | Resolved |
| 16 | `-r`, `set -o restricted`, `set +o restricted`, cd | `set=2\nclear=2 flags=hrB\n` | same | E16 | 1 / 1 | Resolved |
| 17 | `-r`, state and cd in BASH_ENV and body | `hB q=0 b=0 s=0\nstartup-cd=0\nhrB q=0 b=0 s=0\n` | `hrB q=0 b=0 s=0\nstartup-cd=1\nhrB q=0 b=0 s=0\n` | cd 6 / twice | 1 / 1 | **DIFF** |
| 18 | `-r`, inherit nullglob and noclobber | `nullglob=1\nnoclobber=1\nhrB q=0 b=0 s=0\n` | `nullglob=0\nnoclobber=0\nhrBC q=0 b=0 s=0\n` | empty | 0 / 0 | **DIFF** |
| 19 | `set -r` in subshell, then parent and cd | `hrB q=1 b=0 s=0\nhB q=1 b=0 s=0\n` | `hrB q=0 b=0 s=0\nhB q=1 b=0 s=0\n` | empty | 0 / 0 | **DIFF** |
| 20 | `local -`, `set -r` in function, then caller and cd | `hrB q=1 b=0 s=0\nhrB q=1 b=0 s=0\n` | `hrB q=0 b=0 s=0\nhrB q=0 b=0 s=0\n` | cd 16 | 1 / 1 | **DIFF** |
| 21 | `set -r`, assign six variables | `CDPATH=x\n` | same | E21 | 0 / 0 | Resolved |

E15

```text
case.sh: line 4: set: +r: invalid option
set: usage: set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]
case.sh: line 6: cd: restricted
```

E16

```text
case.sh: line 1: set: restricted: invalid option name
case.sh: line 3: set: restricted: invalid option name
case.sh: line 5: cd: restricted
```

E21

```text
case.sh: line 2: PATH: readonly variable
case.sh: line 3: SHELL: readonly variable
case.sh: line 4: ENV: readonly variable
case.sh: line 5: BASH_ENV: readonly variable
case.sh: line 6: HISTFILE: readonly variable
```

## What already changed on main

These are historical comparisons against the same GNU 5.3.20 bytes.
They establish when the reconstructed cases changed, independently of
any date or verdict in T93.

| Cases | Earlier Rubash result | Where the current match appeared |
|---|---|---|
| 02, 04 | 02 printed `-s` in an ordinary shell. 04 printed `-u` twice under `-r`. | #2576, `86e9e754e`, between tested revisions `44de23456` and `10b1562c1` |
| 05–07 | All three printed `hrB q=1 b=0 s=0`. | Same interval, query status changed to 0 |
| 08, 12 | Both printed `hrB q=1 b=0 s=0` after the write. | Same interval, query status changed to 0 and membership to 1 |
| 15 | `a65f0e338` printed `rubash: set: restricted: cannot unset: restricted shell` and omitted usage. | `1300aeca8` matched E15 |
| 16 | `a65f0e338` printed `set=0` and `clear=0 flags=hB`, let cd succeed and exited 0. `1300aeca8` fixed the clear operation only. | `f0cee1d1c` still printed `set=0`. Its child `47754dbdc` rejected both names with status 2 and matched E16 |
| 21 | `a65f0e338` allowed HISTFILE, rejected CDPATH and printed `CDPATH=`. | `1300aeca8` matched E21 and printed `CDPATH=x` |

I rebuilt the historical revisions with `CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked --bin rubash`.
The earliest builds use their pinned `b46081660` tree for compile-time
fixtures. GNU comparisons throughout use the separate patch-20 binary.
For #2576, its parent `4c5425519` and the fix itself both failed with
Rust E0061 in `src/builtins/complete.rs` (missing completion settings).
The nearest buildable commits bracket the change. The only shopt diff in
that interval is the #2576 change. Running all 21 cases at both endpoints
also showed five formerly matching cases diverging (09, 10, 13, 19, 20).
Cases 14, 17 and 18 differed at both endpoints. Cases 01, 03 and 11
matched at both endpoints and on main.

## Why equality fails

- **09, 10, 13, 14, 19, 20.** GNU stores `restricted` and `restricted_shell`
  separately (`flags.c:133–134`). Runtime `set -r` updates the live flag
  through `flags.c:226 change_flag` and `shell.c:1278 maybe_make_restricted`.
  On the first explicit write to the shopt, `builtins/shopt.def:750 set_restricted_shell`
  saves the result of `shell.c:1258 shell_is_restricted` and reuses it on
  later writes. Thus 11–12 first save the restricted value, while 13–14
  first save the unrestricted value. The BASHOPTS rebuild follows
  `builtins/shopt.def:461 toggle_shopts` and `builtins/shopt.def:822 set_bashopts`.
  Rubash reads the live flag in `src/builtins/shopt/mod.rs:94,577` and
  `src/builtins/shopt/state.rs:47–48`. In 19 both parents still allow cd.
  In 20 both callers still refuse it.
- **17.** GNU `shell.c:679–687,722,738–744 main` records the shopt state,
  clears the live restriction for startup, then activates it for the body.
  Rubash applies `-r` at `src/main_cli.rs:26,57` before
  `src/main_startup/mod.rs:346 run_script_file_with_init` runs the startup
  chain. The extra refusal is the startup `cd .`. Both reject the body’s
  `cd sky`.
- **18.** GNU `shell.c:1955–1982 shell_initialize` suppresses both option
  imports for restricted invocation. Rubash initializes the executor
  (`src/main.rs:349`) and imports both option lists
  (`src/executor/init/fresh_env.rs:486–513`) before CLI flag handling
  (`src/main.rs:1154`). The extra `C` in `hrBC` is noclobber.

## Replay

Use Linux with Python 3.11 or later. From the branch root, the shell
sources and lockfile are unchanged from the main commit above.

```sh
git submodule update --init -- third_party/bash
cargo build --locked --bin rubash
mkdir -p target/issue-suites/results/p05-build
(
  cd target/issue-suites/results/p05-build &&
  ../../../../third_party/bash/configure --without-bash-malloc &&
  make -j4 bash && ./bash --version
)
python3 scripts/audit/p05-t93-replication.py
```

The runner prints each byte tuple and keeps the scripts, streams, statuses
and binary identities under a fresh `target/issue-suites/results/p05-*`
directory. It returns 1 for differences and 0 for full equality. The
observed result was `13/21 byte and status matches` with runner status 1.

| Measured executable | SHA-256 |
|---|---|
| GNU Bash 5.3.20 | `4c25d64677b93ae58372eecfe5b4034841aa380e11e1b65bfa82bfb5eda6ac71` |
| Rubash main | `e229a806b6a06f7b855de38a33cd2a57e66d0117b1014636d719d953d16fb3d3` |
