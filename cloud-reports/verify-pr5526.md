# Verification of [rubash #5526](https://github.com/unixwin/rubash/pull/5526)

**PASS.** All seven reproductions on main match the corresponding conventional close on the PR head. Cases 1–4 now fail to write to stdout, cases 5–6 fail to read stdin, and case 7 suppresses the diagnostic while preserving the failing status. Both regression tests turned green.

Cases 8–15 were byte-identical across revisions. Beyond the three conventional controls, cases 11–15 cover redirecting closed stdout to stderr, restoring it from a saved descriptor, reopening stdin from /dev/null, closing a higher duplicate without affecting stdout, and restoring stdout for the next command after an implicit close.

## Tests

Ran `timeout 300 cargo test --test compat_redir` on both builds. Main lacks the new file, so I temporarily applied only the PR test diff with `git diff origin/main...d17b0156f -- tests | git apply` and reversed it before switching. The PR ran as checked out. Counts below are passes / failures. Neither run ignored tests.

| Scope | Main with test additions | PR head |
|---|---:|---:|
| tests/compat_redir.rs full target | 52 / 2 | 51 / 0 |
| Shared tests including additions | 49 / 2 | 51 / 0 |
| tests/compat_redir/redir_close_direction.rs subset | 0 / 2 | 2 / 0 |
| Main-only redir_exec_parked_fd | 3 / 0 | absent |

On main, `input_spelled_close_of_stdout_closes_it` received `"o\n0\n"` and `output_spelled_close_of_stdin_closes_it` received `"hi\n0\n"`. Both expected `"1\n"`. The three main-only tests account for the different totals. This verdict covers the behavior probes and touched target on Linux.

## Scope and method

Fetched origin/main at `305f14c0d43e6380fdd6825da6b3515f0367f0a2` and pull/5526/head at `d17b0156f1bdb72ffed264d9e9362357648d792d`. Read the description and full three-dot diff from merge base `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`. The parser change in `redirect_node_with_raw` selects the close kind by explicit descriptor for 0–2. The vendored grammar in `third_party/bash/parse.y` lines 760–764 and 778–782 sets the numbered destination and uses `r_close_this` for either spelling. Cases 8–10 provide same-binary controls. No system Bash comparison was used.

Ran `cargo build --bin rubash` on main and again after checking out the detached PR head. To reproduce from the repository root, keep a copy of [probes.py](verify-pr5526/probes.py) outside the checkout and run `python3 /tmp/probes5526.py target/debug/rubash` after each build. Each script runs via `-c` with argument zero `sh`, fresh temporary directory, C locale and stdin `b'payload\n'`. The main run used a copy of the built binary. The revisions have diverged, so this comparison measures their actual tips without isolating every intervening change.

## Byte evidence

Each cell gives stdout, stderr and process exit status in order. Python byte literals preserve newlines and empty streams.

| Case and script | Main | PR head |
|---|---|---|
| 1. `echo o 1<&-` | `b'o\n', b'', 0` | `b'', b'sh: line 1: echo: write error: Bad file descriptor\n', 1` |
| 2. `{ echo grouped; } 1<&-` | `b'grouped\n', b'', 0` | `b'', b'sh: line 1: echo: write error: Bad file descriptor\n', 1` |
| 3. `f() { echo function; } 1<&-; f` | `b'function\n', b'', 0` | `b'', b'sh: line 1: echo: write error: Bad file descriptor\n', 1` |
| 4. `( echo sub ) 1<&-` | `b'sub\n', b'', 0` | `b'', b'sh: line 1: echo: write error: Bad file descriptor\n', 1` |
| 5. `cat 0>&-` | `b'payload\n', b'', 0` | `b'', b'cat: -: Bad file descriptor\ncat: closing standard input: Bad file descriptor\n', 1` |
| 6. `{ cat; } 0>&-` | `b'payload\n', b'', 0` | `b'', b'cat: -: Bad file descriptor\ncat: closing standard input: Bad file descriptor\n', 1` |
| 7. `cd /missing-5526 2<&-` | `b'', b'sh: line 1: cd: /missing-5526: No such file or directory\n', 1` | `b'', b'', 1` |
| 8. `echo o 1>&-` | `b'', b'sh: line 1: echo: write error: Bad file descriptor\n', 1` | `b'', b'sh: line 1: echo: write error: Bad file descriptor\n', 1` |
| 9. `cat 0<&-` | `b'', b'cat: -: Bad file descriptor\ncat: closing standard input: Bad file descriptor\n', 1` | `b'', b'cat: -: Bad file descriptor\ncat: closing standard input: Bad file descriptor\n', 1` |
| 10. `cd /missing-5526 2>&-` | `b'', b'', 1` | `b'', b'', 1` |
| 11. `echo restored 1<&- 1>&2` | `b'', b'restored\n', 0` | `b'', b'restored\n', 0` |
| 12. `echo saved 3>&1 1<&- 1>&3` | `b'saved\n', b'', 0` | `b'saved\n', b'', 0` |
| 13. `cat 0>&- </dev/null` | `b'', b'', 0` | `b'', b'', 0` |
| 14. `echo visible 3>&1 3<&-` | `b'visible\n', b'', 0` | `b'visible\n', b'', 0` |
| 15. `echo later >&-; echo back` | `b'back\n', b'sh: line 1: echo: write error: Bad file descriptor\n', 0` | `b'back\n', b'sh: line 1: echo: write error: Bad file descriptor\n', 0` |
