# rubash #5525 verification

**PASS** for the tested Linux behavior. All eight fresh-target cases (1–8) failed on main after creating files. All eight exited successfully on the PR with empty stderr and one open per target. In case 1 main's second exclusive open returned EEXIST. Case 17 isolates the mechanism without noclobber. Two successful opens became one despite identical output and status.

- Case 8 also stopped creating the unintended file `a` alongside the literal `&a`. Case 15 proves the arithmetic assignment now executes even though the final echo masks the original failure status.
- The stacked append fix removed the repeated directory name in case 9. Case 10 retained the single diagnostic.
- Neighbor checks 12–14 and 16 preserved stdout, stderr, exit status and files. Forced clobber truncated the file, append retained the bytes and false arithmetic status, division by zero went to the file with stderr restored afterward, and two explicit redirects to the same file still triggered noclobber. Case 11 also preserved preexisting data.

## Touched tests

Counts are passed / failed. The target includes both modules, so rows overlap.

| Path | Native main | Main with PR tests | PR head |
|---|---|---|---|
| `tests/compat_redir.rs` | 52 / 0 | 53 / 2 | 55 / 0 |
| `tests/compat_redir/redir_append_error.rs` | absent | 0 / 1 | 1 / 0 |
| `tests/compat_redir/redir_arith_noclobber.rs` | absent | 1 / 1 | 2 / 0 |

Only `compound_append_to_a_directory_names_it_once` and `noclobber_accepts_the_file_the_command_creates` failed on main with the added tests. The existing-file test passed on both. Verification covers this target and the probes below.

## Reproduction

I read the [PR description](https://github.com/unixwin/rubash/pull/5525) and the full three-dot diff after fetching `origin pull/5525/head` and `origin main`. The fetched main tip and merge base were both `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. I tested the detached head `f19196b5e3d2868cb7f9bad7ff655def841e2a04`, including the stacked append-error change. This is a behavior fix. I compared the two rubash builds directly.

On each checkout I used `CARGO_PROFILE_DEV_DEBUG=0`, ran `cargo build --bin rubash`, and ran [probes.py](verify-pr5525/probes.py) with Python 3 from the repository root (keep a copy outside the checkout when switching). I ran `timeout 180 cargo test --test compat_redir -- --test-threads=1`. For the second main test run I temporarily restored only the three test paths below from the PR, then restored main's tests before switching revisions.

The tables pair by ID. Each script ran as `rubash -c SCRIPT sh` in a fresh directory containing an empty subdirectory named `dir`. Python byte literals preserve every byte, including trailing newlines. Files lists all regular files after the untraced run. I cleared those files and repeated each case with `strace -f`, asserting identical stdout, stderr and exit status. Opens lists matching open/openat/openat2 calls in order, including setup commands. A plus indicates success and an exclamation mark indicates failure.

## Main

| ID | Script | stdout | stderr | Exit | Files | Opens |
|---|---|---|---|---|---|---|
| `1` | `set -C; ((1)) >a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a!` |
| `2` | `set -C; ((1)) 2>a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a!` |
| `3` | `set -C; ((1)) 3>a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a!` |
| `4` | `set -C; ((1)) &>a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a+ a!` |
| `5` | `set -C; ((1)) >&a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\nsh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a! a!` |
| `6` | `set -C; ((1)) 7>a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a!` |
| `7` | `set -C; ((1)) >a 2>b` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b'', 'b': b''}` | `a+ b+ a!` |
| `8` | `set -C; ((1)) >'&a'` | `b''` | `b'sh: line 1: &a: cannot overwrite existing file\nsh: line 1: &a: cannot overwrite existing file\n'` | `1` | `{'&a': b'', 'a': b''}` | `&a+ a+ &a! &a!` |
| `9` | `{ :; } >>dir` | `b''` | `b'sh: line 1: dir: dir: Is a directory\n'` | `1` | `{}` | `dir!` |
| `10` | `((1)) >>dir` | `b''` | `b'sh: line 1: dir: Is a directory\n'` | `1` | `{}` | `dir!` |
| `11` | `echo keep >a; set -C; ((1)) >a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b'keep\n'}` | `a+ a!` |
| `12` | `echo keep >a; set -C; ((1)) >\|a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+ a+ a+` |
| `13` | `echo keep >a; set -C; ((0)) >>a` | `b''` | `b''` | `1` | `{'a': b'keep\n'}` | `a+ a+ a+` |
| `14` | `((1/0)) 2>a; echo restored >&2` | `b''` | `b'restored\n'` | `0` | `{'a': b'sh: line 1: ((: 1/0: division by 0 (error token is "0")\n'}` | `a+ a+` |
| `15` | `set -C; ((x=4)) >a 2>&1; echo $x` | `b'\n'` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `0` | `{'a': b''}` | `a+ a+ a!` |
| `16` | `set -C; ((1)) >a >a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a!` |
| `17` | `((1)) >a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+ a+` |

## PR head

| ID | Script | stdout | stderr | Exit | Files | Opens |
|---|---|---|---|---|---|---|
| `1` | `set -C; ((1)) >a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
| `2` | `set -C; ((1)) 2>a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
| `3` | `set -C; ((1)) 3>a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
| `4` | `set -C; ((1)) &>a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
| `5` | `set -C; ((1)) >&a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
| `6` | `set -C; ((1)) 7>a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
| `7` | `set -C; ((1)) >a 2>b` | `b''` | `b''` | `0` | `{'a': b'', 'b': b''}` | `a+ b+` |
| `8` | `set -C; ((1)) >'&a'` | `b''` | `b''` | `0` | `{'&a': b''}` | `&a+` |
| `9` | `{ :; } >>dir` | `b''` | `b'sh: line 1: dir: Is a directory\n'` | `1` | `{}` | `dir!` |
| `10` | `((1)) >>dir` | `b''` | `b'sh: line 1: dir: Is a directory\n'` | `1` | `{}` | `dir!` |
| `11` | `echo keep >a; set -C; ((1)) >a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b'keep\n'}` | `a+ a!` |
| `12` | `echo keep >a; set -C; ((1)) >\|a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+ a+` |
| `13` | `echo keep >a; set -C; ((0)) >>a` | `b''` | `b''` | `1` | `{'a': b'keep\n'}` | `a+ a+` |
| `14` | `((1/0)) 2>a; echo restored >&2` | `b''` | `b'restored\n'` | `0` | `{'a': b'sh: line 1: ((: 1/0: division by 0 (error token is "0")\n'}` | `a+` |
| `15` | `set -C; ((x=4)) >a 2>&1; echo $x` | `b'4\n'` | `b''` | `0` | `{'a': b''}` | `a+` |
| `16` | `set -C; ((1)) >a >a` | `b''` | `b'sh: line 1: a: cannot overwrite existing file\n'` | `1` | `{'a': b''}` | `a+ a!` |
| `17` | `((1)) >a` | `b''` | `b''` | `0` | `{'a': b''}` | `a+` |
