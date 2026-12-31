# C96 · Bash 5.4-devel Group E

The base is `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`.
The target for the nine probes is the supplied T73 ledger at `fbf370326d`.
GNU Bash 5.3.20 remains the reference outside this group.

## Acceptance probes

Each result is JSON `[stdout, stderr, exit]`. Each process ran
`rubash --noprofile --norc -c "$script" p` with empty stdin, a fresh working
directory as HOME and only PATH=/usr/bin:/bin, LC_ALL=C, TZ=UTC and TERM=dumb
besides HOME. The harness read the scripts directly from the task and
compared both streams separately without trimming or normalization.

| Item | Verdict | Unmodified main | Branch |
| --- | --- | --- | --- |
| B25 | pending | `["","p: line 1: unset: unbound variable\n",127]` | Pending |
| B26 | already-aligned | `["","",42]` | Pending |
| B27 | already-aligned | `["fallback\n","p: line 1: /not-there: No such file or directory\n",0]` | Pending |
| B17 | already-aligned | `["~:\n/T:\n","",0]` | Pending |
| B18 | already-aligned | `["","",0]` | Pending |
| B19 | pending | `["./bin/sh is ./bin/sh\n./bin/sh\n","",1]` | Pending |
| B22 | pending | `["1\n","p: line 1: read: 0: read error: Is a directory\n",1]` | Pending |
| B23 | pending | `["","p: line 1: cd: missing: No such file or directory\n",1]` | Pending |
| B24 | pending | `["","",2]` | Pending |

## Source and scope

The GNU locations below refer to the vendored 5.3.20 tree at `9c465866`.
They identify the behavior being changed. The devel deltas come from T73.

| Item | GNU owner and delta | Rubash scope |
| --- | --- | --- |
| B25 | `subst.c:10464 param_expand` (11023–39), `shell.c:1457 run_one_command` (1471–72), `19133527` | Preserve the failure status of nounset in simple-command parameter expansion. |
| B26, B27 | `e9053f2a`, `7cfdb340` | Pipeline errexit and ignored exec failure already match. No change. |
| B17, B18 | `044c1acc`, `e7c3acf1`, `a43e08df` | POSIX tilde expansion and asynchronous stdin already match. No change. |
| B19 | `builtins/command.def:68 command_builtin` (83–86, 111–21), `builtins/type.def:211 describe_command` (330–45), `76037847` | Display relative slash hits absolutely for `command -V` and POSIX `command -v`. Diagnose misses in those modes. |
| B22 | `builtins/read.def:226 read_builtin` (907–15, 949), `81d85842` | Distinguish a directory read failure from EOF. |
| B23 | `builtins/cd.def:262 cd_builtin` (275–312, 425–31), `2fd02c83` | Retain `-e` for failed moves in physical mode. |
| B24 | `builtins/bashgetopt.c:51 internal_getopt` (84), `builtins/common.h:29 CHECK_HELPOPT` and `:38 CASE_HELPOPT`, `builtins/cd.def:262 cd_builtin` (301), `fbd078be` | Separate recognized help from invalid usage. |

### Independent 5.3.20 check

WSL was unavailable on this Linux host. An out-of-tree build of the vendored
GNU Bash 5.3.20(1)-release reproduced all nine supplied 5.3 triples with
`-c`. As a separate check, executing the same text from LF script files
named `p` gave the following results. B25 illustrates why file execution
cannot substitute for the acceptance invocation.

| Item | GNU Bash 5.3.20, file mode |
| --- | --- |
| B25 | `["","p: line 1: unset: unbound variable\n",1]` |
| B26 | `["","",1]` |
| B27 | `["","p: line 1: /not-there: No such file or directory\n",127]` |
| B17 | `["/T:\n/T:\n","",0]` |
| B18 | `["X\n","",0]` |
| B19 | `["./bin/sh is ./bin/sh\n./bin/sh\n","",1]` |
| B22 | `["1\n","p: line 1: read: 0: read error: Is a directory\n",1]` |
| B23 | `["","p: line 1: cd: missing: No such file or directory\n",1]` |
| B24 | `["","",2]` |
