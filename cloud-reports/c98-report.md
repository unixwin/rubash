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
