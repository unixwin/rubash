# C95 · Namerefs and array subscripts (B11–B16)

Branch `codex/c95-b54-nameref-subscript` starts from `origin/main`
`305f14c0d43e6380fdd6825da6b3515f0367f0a2`. I ran the six probes first
on a clean `cargo build --locked --bin rubash` at that commit. All six
differed from the supplied GNU Bash 5.4-devel results.

## GNU source and scope

The vendored tree is Bash 5.3.20 at `9c465866`. The T73 column at
`fbf370326d` defines the six exceptions. These source locations identify
the 5.3 owners, with the corresponding devel revisions from the ledger.

| Item | Vendored GNU owner | Devel revision |
| --- | --- | --- |
| B11 | `builtins/declare.def:222 declare_invalid_opts`, called at line 409 after the listing paths | `a451bfc3` |
| B12 | `builtins/declare.def:261 declare_internal` (1027–1039), `variables.c:2905 make_variable_value` and `variables.c:3320 bind_variable_value` (3353) | `3160c0b8`, `6a48b39b` |
| B13 | `builtins/declare.def:261 declare_internal` (639–642), `variables.c:2865 make_local_assoc_variable` | `403b32fa`, `c299f535` |
| B14 | `builtins/declare.def:261 declare_internal` (645–667), `variables.c:2579 make_local_variable` (2604–2630, 2691–2735) | `c299f535` |
| B15 | `expr.c:1319 readtok` (1350–1369), `expr.c:1150 expr_streval` (1183, 1227) | `19133527` |
| B16 | `arrayfunc.c:1483 array_value_internal` (1576–1586, INDEX_ERROR at 1463) | `19133527` |

## Probe protocol

Each script ran in its own process with `"$SH" --noprofile --norc -c "$script" p`,
empty stdin, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC`, `TERM=dumb` and
a fresh directory as both working directory and `HOME`. Each triple is
`[stdout, stderr, exit]` with the two byte streams encoded separately as JSON
strings. No trimming or newline conversion was applied.

### Rubash on main

```text
B11 ["", "", 0]
B12 ["", "", 0]
B13 ["declare -A a\n", "", 0]
B14 ["declare -x x=\"y\"\n", "", 0]
B15 ["0\n", "p: line 1: a[]: bad array subscript\np: line 1: a[]: bad array subscript\n", 0]
B16 ["\n", "p: line 1: a: bad array subscript\n", 0]
```

### GNU Bash 5.3.20 cross-check

This Linux environment has no WSL installation. I built the vendored GNU
tree out of source and ran both the command form and LF-terminated script
files named `p`. Both runs reproduced the ledger’s 5.3 column.

```text
B11 ["", "", 0]
B12 ["", "", 1]
B13 ["declare -An a\n", "", 0]
B14 ["", "p: line 1: local: x: not found\n", 1]
B15 ["0\n", "p: line 1: a[]: bad array subscript\np: line 1: a[]: bad array subscript\n", 0]
B16 ["\n", "p: line 1: a: bad array subscript\n", 0]
```

## Existing tests

The Rust selection on main produced 3,118 passes, 49 failures and 6
ignored tests. Both dedicated array targets also ran unfiltered, with
9 passes and no failures.
