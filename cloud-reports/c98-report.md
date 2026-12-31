# C98 · Bash 5.4-devel history, help and fc

The clean base was `unixwin/rubash` main at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The target is the supplied T73 ledger for `fbf370326d`. Outside Group G, the target remains Bash 5.3.20.

## Probe method

I built Rubash with `cargo build --locked --offline --bin rubash`. For each case I ran a fresh `"$SH" --noprofile --norc -c "$script" p` with empty stdin, a new working directory as HOME and only `PATH=/usr/bin:/bin LC_ALL=C TZ=UTC TERM=dumb` alongside HOME. I compared stdout and stderr separately as bytes and checked the exit status. The triples below are JSON arrays of stdout, stderr and status.

On this native Linux worker I built the vendored GNU Bash 5.3.20 (`9c465866`) out of tree. Its 11 results matched the supplied 5.3 column. I also ran LF script files named `p` on that build and on unmodified Rubash. For both binaries those triples were identical to their respective `-c` runs.

## Unmodified main

Only B53 already matched devel. The existing full-file read consumed the process substitution through EOF. B58 retained the entire file on assignment. The other nine results matched 5.3.20.

```text
F05 ["", "p: line 1: history: -H: invalid option\nhistory: usage: history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]\n", 2]
F06 ["", "p: line 1: history: 2-1: numeric argument required\n", 2]
F07 ["    1  echo x\n    2  :\n", "p: line 1: fc: -D: invalid option\nfc: usage: fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]\n", 0]
F08 ["", "p: line 1: help: -L: invalid option\nhelp: usage: help [-dms] [pattern ...]\n", 1]
B41 ["Shell commands matching keywords `ZZ*, :'\n\n:: :\n", "", 0]
B53 ["    1  item\n", "", 0]
B54 ["", "", 1]
B55 ["", "", 0]
B56 ["", "", 0]
B57 ["x\n", "", 0]
B58 ["#1\na\n#2\nb\n", "", 0]
```

## Branch results

All 11 cases on `codex/c98-b54-history-help-fc` matched all three fields of the supplied 5.4-devel column. The tested code commit was `581bf0572`. A separate build of the development mirror at `f7043f64` also reproduced the 11 reference triples. The exact `fbf370326d` revision was absent from the mirror checkout.

| Case | Verdict | What the probe verified |
| --- | --- | --- |
| F05 | implemented | `history -H` prints file entries without numbers. |
| F06 | implemented | `history 2-1` includes both entries in descending order with their original numbers. |
| F07 | implemented | `fc -D -e : 1` echoes the command to stderr and leaves one replayed copy. |
| F08 | implemented | `help -L` puts the echo synopsis on its own line. |
| B41 | implemented | A failed glob gets its own heading and diagnostic. The matching colon topic makes the command succeed. |
| B53 | already-aligned | `history -r <(echo item)` already reads through EOF. No reader changes. |
| B54 | implemented | The explicit missing read and directory write report their own errors. The final status is 1. |
| B55 | implemented | An explicit read adds imported entries to the pending count. |
| B56 | implemented | An explicit append leaves the same entries available for another append. |
| B57 | implemented | A successful implicit write clears the pending count. |
| B58 | implemented | Assigning `HISTFILESIZE=1` retains the preceding timestamp in the supplied file. |

```text
F05 ["hi\n", "", 0]
F06 ["    2  b\n    1  a\n", "", 0]
F07 ["x\n    1  echo x\n", "echo x\n", 0]
F08 [" echo [-neE] [arg ...]\n", "", 0]
B41 ["Shell commands matching pattern 'ZZ*':\n:: :\n", "p: line 1: help: no help topics match 'ZZ*'.\n", 0]
B53 ["    1  item\n", "", 0]
B54 ["", "p: line 1: history: missing: read error: No such file or directory\np: line 1: history: .: write error: Is a directory\n", 1]
B55 ["one\n", "", 0]
B56 ["x\n", "", 0]
B57 ["", "", 0]
B58 ["#2\nb\n", "", 0]
```

### Scope

The changes target Rubash's own session history. The host provider and automatic startup and exit routines are unchanged. The help change applies to multi-topic searches containing globs. A single glob keeps its 5.3 heading. File error changes cover explicit noninteractive `-r` with a missing input and `-w` with a directory. The new scalar assignment hook only acts on a positive limit, an unarmed history comment character and a regular file starting with `#` and a digit. It retains one extra physical line. A plain file keeps main's behavior.

## Regression checks

I ran the same bounded checks on the clean base and the implementation. No existing failure set grew.

| Check | Main | Branch |
| --- | --- | --- |
| Existing Rust tests | 485 passed, failures ∅ | 485 passed, failures ∅ |
| New CLI tests in `tests/compat_builtins/history_help_fc.rs` | Absent | 8 passed, failures ∅ |
| Live GNU 5.3.20 comparison, stdout differences | `builtins` 108 | `builtins` 108 |
| Live GNU 5.3.20 comparison, stderr differences | `history` 28, `histexp` 4 | `history` 28, `histexp` 4 |
| Live comparison, nonzero statuses or timeouts | ∅ | ∅ |
| `run-83.sh check` differences, unified diff line counts | `history` 77, `builtins` 191 | `history` 77, `builtins` 191 |

The live comparison ran `history`, `histexp` and `builtins`. Both shells returned 0 in each suite. Rubash stdout was byte-identical across revisions. Rubash stderr differed only in terminal process group numbers. The existing live differences include the two-column help listing, the executable name in non-TTY diagnostics and GNU broken-pipe messages in `histexp5.sub`. The checked-in reference comparison passed `histexp` on both revisions. Its other two diffs include platform-specific fixtures. No expected files were edited.

- The Rust command used a 360-second bound on `cargo test --locked --offline -j 3 --no-fail-fast --lib`, with `--test` for `compat_builtins`, `audit_regressions`, `cli_tests`, `executor_tests`, `interactive`, `regression` and every top-level `issues_*.rs` target. Test filters were `history histfile histtime histcontrol histchars histsize help fc_ _fc ::fc`.
- The Linux runs used temporary copies of `scripts/true-baseline.sh` (40 seconds per suite) and `tests/gnu-compat/run-83.sh check` (45 seconds per suite) with native binary and helper paths, an isolated TMPDIR and no Windows shell root. The Linux build of the `zecho` helper needed a mutable local buffer in a temporary copy. All 26 helper comparisons passed on each run. These harness changes stayed under `target/issue-suites/results/c98/`.
- I repeated all 11 branch probes as script files. The results were identical to the command-string runs. I also compared 22 neighboring cases against the saved main binary, covering ordinary help, history counts and deletions, file operations, plain files and fc without `-D`. All 22 triples were unchanged.
- `python3 scripts/check-rustfmt.py` checked 39 targets. `git diff --check` found no whitespace errors.

## Behavioral references

The first references below are relative to `third_party/bash/` at `9c465866`. Development line numbers refer to the [public mirror at f7043f64](https://github.com/bash-collection/bash/tree/f7043f647e84a9642ff03d001062f47e53f631bb) containing the cited changes. The ledger supplies the acceptance bytes.

| Items | GNU 5.3.20 owner | Development behavior and Rust owner |
| --- | --- | --- |
| F05, F06 | `builtins/history.def:370 display_history`, `lib/readline/histfile.c:727 history_write_slow` | `a43e08df`, `builtins/history.def:421 parse_range`, `:461 display_history`. The session listing resolves both offsets and selects numbered or file output. |
| F07 | `builtins/fc.def:192 fc_builtin`, `bashhist.c:361 bash_delete_histent`, `:375 bash_delete_history_range` | `722a8554`, `builtins/fc.def:196 fc_builtin` (536–542). The fc parser carries the deletion request to the executor for use after a successful edit and before replay. |
| F08, B41 | `builtins/help.def:92 help_builtin`, `:510 show_builtin_command_help` | `1c20880e`, `bcac47f0`, `4e705ed5`, `builtins/help.def:96 help_builtin`, `:419 disprow`, `:581 show_builtin_command_help`. Help renders a single column on request and tracks matches separately for each pattern. |
| B53 | `lib/readline/histfile.c:267 read_history_range` | `c1d9c088`. No change to the stream reader. |
| B54–B57 | `builtins/history.def:114 history_builtin`, `bashhist.c:450 maybe_append_history` | `8ea1a222`, `81ddb647`, `f26caaa1`, `builtins/history.def:132 history_builtin`, `:366 history_error`, `bashhist.c:450 maybe_append_history`. Session file operations distinguish an operand from implicit HISTFILE. |
| B58 | `subst.c:3524 do_assignment_internal` (3628), `variables.c:6066 sv_histsize`, `lib/readline/histfile.c:540 history_truncate_file` | `81ddb647`, `lib/readline/histfile.c:612 history_truncate_file` (698–715). A HISTFILESIZE bind can keep an extra physical line for an apparent timestamp. |
