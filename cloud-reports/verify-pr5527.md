# Independent verification of rubash #5527

**PASS** for the tested behavior. All eight failing examples on main now exit 1 and identify the descriptor variable. Three unset operands now produce an ambiguity diagnostic. Two unquoted multi-field operands previously succeeded and created a literal file named `p q`. Both now fail before opening a file. Three noclobber refusals now name the variable and preserve the existing contents.

All four neighboring cases matched main byte for byte across both streams, status and files. A quoted space-containing path still works, a missing input still names the path, numeric descriptor noclobber still names the path, and explicit override still replaces the contents.

## Integration tests

| Code | compat_redir test set | Passed | Failed | Ignored |
|---|---|---:|---:|---:|
| main | Native | 52 | 0 | 0 |
| main | PR files | 49 | 2 | 0 |
| PR | Native PR files | 51 | 0 | 0 |

For the matched run on main I temporarily restored only `tests/compat_redir.rs` and `tests/compat_redir/redir_varassign_name.rs` from the pull ref. The former registers the modules. The latter contributed both failures on main, `ambiguous_word_names_the_variable` and `noclobber_refusal_names_the_variable`. Both passed on the PR (0/2 to 2/2). The other 49 passed on both. Main’s native registry also includes three `redir_exec_parked_fd` tests absent from the PR registry. I restored the native files and repeated the main probes with identical results. No production edits were made.

## Scope and reproduction

I read [PR #5527](https://github.com/unixwin/rubash/pull/5527) and its full diff, then compared fetched main `305f14c0d43e6380fdd6825da6b3515f0367f0a2` with the standalone pull ref `2395685dd42f33ae1d64a462175e6a7b8eacfbfe`. Their merge base is `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`. The comparison includes branch divergence. I did not merge the branches or reproduce the description’s combined batch.

The expected behavior follows vendored `third_party/bash/redir.c`. In `redirection_expand` (line 298), zero or multiple words yield NULL. In `redirection_error` (line 141), negative redirect errors use the descriptor variable name. Ordinary filesystem errors still identify the path. I used no system Bash oracle.

Save [probes.py](verify-pr5527/probes.py) outside the checkout before switching revisions. At each revision, run from the repository root

```sh
cargo build --bin rubash
python3 /tmp/probes5527.py
cargo test --test compat_redir
```

The runner invokes the debug binary with `-c SCRIPT sh` in a fresh empty directory per case, with only `LC_ALL=C` and `PATH=/usr/bin:/bin`. The last command determines the process exit code. Python byte literals preserve all bytes, including trailing newlines. `b''` means no bytes and `{}` means no files remained.

## Targeted failures

### output

```sh
: {v}>$u
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: : No such file or directory\n'` | `{}` |
| PR | 1 | `b''` | `b'sh: line 1: v: ambiguous redirect\n'` | `{}` |

### append

```sh
exec {log}>>$u
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: : No such file or directory\n'` | `{}` |
| PR | 1 | `b''` | `b'sh: line 1: log: ambiguous redirect\n'` | `{}` |

### input

```sh
{ :; } {src}<$u
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: : No such file or directory\n'` | `{}` |
| PR | 1 | `b''` | `b'sh: line 1: src: ambiguous redirect\n'` | `{}` |

### readwrite

```sh
sp='p q'; echo {rw}<>$sp
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 0 | `b'\n'` | `b''` | `{'p q': b''}` |
| PR | 1 | `b''` | `b'sh: line 1: rw: ambiguous redirect\n'` | `{}` |

### force

```sh
sp='p q'; : {dest}>|$sp
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 0 | `b''` | `b''` | `{'p q': b''}` |
| PR | 1 | `b''` | `b'sh: line 1: dest: ambiguous redirect\n'` | `{}` |

### protect

```sh
set -C; echo keep >a; : {out}>a
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |
| PR | 1 | `b''` | `b'sh: line 1: out: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |

### persistent

```sh
set -C; echo keep >a; exec {fd}>a
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |
| PR | 1 | `b''` | `b'sh: line 1: fd: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |

### group

```sh
set -C; echo keep >a; { :; } {x}>a
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |
| PR | 1 | `b''` | `b'sh: line 1: x: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |

## Neighboring cases

### quoted

```sh
sp='p q'; exec {w}>"$sp"; echo ok >&$w; exec {w}>&-; cat "$sp"
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 0 | `b'ok\n'` | `b''` | `{'p q': b'ok\n'}` |
| PR | 0 | `b'ok\n'` | `b''` | `{'p q': b'ok\n'}` |

### missing

```sh
: {rd}<absent
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: absent: No such file or directory\n'` | `{}` |
| PR | 1 | `b''` | `b'sh: line 1: absent: No such file or directory\n'` | `{}` |

### numeric

```sh
set -C; echo keep >a; : 7>a
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 1 | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |
| PR | 1 | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `{'a': b'keep\n'}` |

### override

```sh
set -C; echo keep >a; exec {z}>|a; echo new >&$z; cat a
```

| Revision | Exit | stdout | stderr | Files |
|---|---:|---|---|---|
| main | 0 | `b'new\n'` | `b''` | `{'a': b'new\n'}` |
| PR | 0 | `b'new\n'` | `b''` | `{'a': b'new\n'}` |
