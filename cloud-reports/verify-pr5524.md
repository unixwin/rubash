# Independent verification of rubash PR #5524

**FAIL.** The PR removes the duplicate filename in all 12 compound append probes A01–A12, including the five examples in its new test. It also introduces duplicate target names in four previously correct `exec` diagnostics. For example, `exec 3>>/dev/tcp/127.0.0.1/0` now prints the full path twice on the second line. Both builds exit 1. The new duplication is reproducible even without a connection attempt using `exec {fd}>>/dev/udp/127.0.0.1/notaport`.

**Recommendation.** Keep the compound binder changes. In `set_fd_output_file`, propagate `self.open_net_redirect(&target)?` directly and add exact stderr assertions for S04 and C03 below. The helper already formats the error.

## Scope and builds

I ran `git fetch origin pull/5524/head`, read the [PR description](https://github.com/unixwin/rubash/pull/5524) and the full four-file diff, and checked the source and tests in separate clean detached worktrees. The fetched head's only parent was the fetched tip of `origin/main`. I built main first and captured its probe results before checking out and building the head. Both builds used separate fresh Cargo target directories.

| Build | Git revision | SHA-256 of the probed executable |
| --- | --- | --- |
| Main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` | `081ff20595ee023f5aed0b32bb5e89eba7ba3e119eedad34e9625b4cb77b30ce` |
| PR | `8a47eabf34a1e24b24fd16f16f1990a44829b36d` | `17c418f7be26621979f1168689d7ac9e76a81b9d50d4c663a6c570b8f6d65918` |

Linux x86_64, rustc and Cargo 1.101.0, Python 3.12.14, strace 6.13. Rubash reported `build: 305f14c0d (debug)` and `build: 8a47eabf3 (debug)`. This is a behavior change. I tested the isolated PR with its changed tests and focused probes. I did not run the combined branch suite, Windows or performance benchmarks.

**Supplemental comparison — UNCALIBRATED GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu).** Every reference to the vendored build below means this local Linux build from `third_party/bash` at `9c465866b7d849378369ef700cbe2965aa9691e3`. I did not compare against the system Bash. The repository's WSL baseline was unavailable. The duplicated paths are also directly observable between the two Rubash builds.

## Touched tests

Counts are **passed / failed**. Each row is a separate run. The module row is a subset of the full target. No tests were marked ignored.

| Test file and run | Main | PR head |
| --- | ---: | ---: |
| `tests/compat_redir.rs` as checked out, first Cargo run | 51 / 1 | 53 / 0 |
| `tests/compat_redir.rs` as checked out, full Cargo rerun | 52 / 0 | 53 / 0 |
| PR's exact `tests/compat_redir.rs` against each binary | 52 / 1 | 53 / 0 |
| PR's `tests/compat_redir/redir_append_error.rs` alone | 0 / 1 | 1 / 0 |

The new module is absent on main. I compiled the PR's unchanged `tests/compat_redir.rs` twice with `rustc --test`, setting `CARGO_BIN_EXE_rubash` to a preserved copy of each probed executable. This ran the same test source on both without altering either checkout. I ran the full target and then filtered to `redir_append_error::`. The new module contains one test looping over five scripts. It stopped at the first assertion on main, where `{ :; } >>dir` produced `"sh: line 1: dir: dir: Is a directory\n"` instead of `"sh: line 1: dir: Is a directory\n"`. It passed all five on head. The separate native Cargo module run on head also passed 1/1. A01–A05 also ran each script independently.

The first native main run failed only `redir_fast_lanes::procsub_child_wait::wait_n_without_operands_returns_producers_as_they_finish`. Its stdout was `"4\n127\n127\n"` against expected `"4\n3\n127\n"`, with empty stderr. That test passed all three isolated Cargo reruns on each revision and both full reruns. This intermittent result on main does not determine the verdict.

## Why the network cases matter

GNU `redir.c:790 do_redirection_internal` passes the expanded name and returns the open error at lines 949–959. `do_redirections` calls `redirection_error` at line 260. That function uses the supplied name at lines 180–181 and prints it once with `strerror(error)` at line 223. For network redirects, `lib/sh/netopen.c:205 _netopen6` can first issue a separate service or connect diagnostic at lines 224 and 249. The second line should name the full target once.

- **Filesystem.** On main, `src/executor/trap_exec/mod.rs:948,982` already calls `path_error` for failed filesystem opens. The compound binder wrapped that error again at `src/executor/command_input_scope/compound_output.rs:319,376,555`. The PR drops those wrappers and retains the one around the raw `FileFd::open_write` on the alias path at head lines 453–454.
- **Network.** `src/executor/shell_options/input_open/mod.rs:449–455` already wraps `open_net_redirect_raw` with `path_error`. The new call at head `src/executor/trap_exec/mod.rs:852–854` wraps the formatted error again. `crates/posix-errors/src/lib.rs:68` prepends the target each time. The compound path loses one wrapper and gains another. The fixed and dynamic `exec` callers at head lines 7364 and 10824–10829 can now receive a second prefix where main had one.

## Probe results

[probes.py](verify-pr5524/probes.py) writes each listed script plus one LF to `probe.sh` in a fresh directory. Each run starts with empty directories `dir` and `two words` and a regular file `seed` containing `"prefix\n"`. The shell receives the filename directly, empty stdin, `LC_ALL=C`, `PATH=/usr/bin:/bin` and the temporary directory as `HOME`. The per-script timeout is 10 seconds.

Output and file contents are JSON strings with one code point per byte. `""` is zero bytes and `\n` encodes one LF. Script columns show shell source. All 32 cases ran twice on each executable, including the vendored build. The repeated captures were byte-identical for each executable. Across the two Rubash revisions, only stderr changed. Exit status, stdout and regular-file contents were identical on every case.

| Compared with the vendored build | Count | Probe IDs |
| --- | ---: | --- |
| Corrected on head | 12 | A01–A12 |
| Newly different on head | 4 | S04, C03–C05 |
| Matched on both | 10 | N01–N07, S03, S05, S06 |
| Already different and unchanged | 6 | N08, N09, S01, S02, C01, C02 |

### Network redirects

For every row, all three builds had exit status 1, stdout `""` and no file changes. The codes identify complete stderr byte strings below. The digit counts occurrences of the full target. The S cases use an unknown service. The C cases use loopback TCP port zero to reach a refused connection after lookup. S04 reproduces the new duplication without a connection attempt.

| ID | Script | Main stderr | PR stderr | Vendored stderr |
| --- | --- | --- | --- | --- |
| S01 | `{ :; } >>/dev/tcp/127.0.0.1/notaport` | T2 | T2 | T1 |
| S02 | `{ :; } &>>/dev/udp/127.0.0.1/notaport` | U2 | U2 | U1 |
| S03 | `exec 3>>/dev/tcp/127.0.0.1/notaport` | T1 | T1 | T1 |
| S04 | `exec {fd}>>/dev/udp/127.0.0.1/notaport` | U1 | U2 | U1 |
| S05 | `exec 3<>/dev/tcp/127.0.0.1/notaport` | T1 | T1 | T1 |
| S06 | `: >>/dev/tcp/127.0.0.1/notaport` | T1 | T1 | T1 |
| C01 | `{ :; } >>/dev/tcp/127.0.0.1/0` | R2 | R2 | R1 |
| C02 | `{ :; } >&/dev/tcp/127.0.0.1/0` | R2 | R2 | R1 |
| C03 | `exec 3>>/dev/tcp/127.0.0.1/0` | R1 | R2 | R1 |
| C04 | `exec 3>/dev/tcp/127.0.0.1/0` | R1 | R2 | R1 |
| C05 | `exec {fd}>>/dev/tcp/127.0.0.1/0` | R1 | R2 | R1 |

```text
R1  "probe.sh: connect: Connection refused\nprobe.sh: line 1: /dev/tcp/127.0.0.1/0: Connection refused\n"
R2  "probe.sh: connect: Connection refused\nprobe.sh: line 1: /dev/tcp/127.0.0.1/0: /dev/tcp/127.0.0.1/0: Connection refused\n"
T1  "probe.sh: line 1: notaport: Servname not supported for ai_socktype\nprobe.sh: line 1: /dev/tcp/127.0.0.1/notaport: Invalid argument\n"
T2  "probe.sh: line 1: notaport: Servname not supported for ai_socktype\nprobe.sh: line 1: /dev/tcp/127.0.0.1/notaport: /dev/tcp/127.0.0.1/notaport: Invalid argument\n"
U1  "probe.sh: line 1: notaport: Servname not supported for ai_socktype\nprobe.sh: line 1: /dev/udp/127.0.0.1/notaport: Invalid argument\n"
U2  "probe.sh: line 1: notaport: Servname not supported for ai_socktype\nprobe.sh: line 1: /dev/udp/127.0.0.1/notaport: /dev/udp/127.0.0.1/notaport: Invalid argument\n"
```

### Failed compound appends to filesystem targets

Exit and stdout apply to both revisions. No files changed. The vendored build matched the PR on every row. A09 left `ran` absent. A12's handler observed status 1 and returned 0.

| ID | Script | Exit | Stdout | Main stderr | PR stderr |
| --- | --- | ---: | --- | --- | --- |
| A01 | `{ :; } >>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A02 | `for i in 1; do :; done >>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A03 | `if :; then :; fi >>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A04 | `{ :; } &>>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A05 | `f() { :; }; f >>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A06 | `while false; do :; done >>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A07 | `case x in x) echo ran ;; esac 7>>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A08 | `p='two words'; { echo ran; } >>"$p"` | 1 | `""` | `"probe.sh: line 1: two words: two words: Is a directory\n"` | `"probe.sh: line 1: two words: Is a directory\n"` |
| A09 | `{ : >ran; } >>missing/log` | 1 | `""` | `"probe.sh: line 1: missing/log: missing/log: No such file or directory\n"` | `"probe.sh: line 1: missing/log: No such file or directory\n"` |
| A10 | `{ :; } &>>seed/log` | 1 | `""` | `"probe.sh: line 1: seed/log: seed/log: Not a directory\n"` | `"probe.sh: line 1: seed/log: Not a directory\n"` |
| A11 | `{ echo ran; } 2>>dir` | 1 | `""` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |
| A12 | `{ echo ran; } >>dir \|\| printf 'caught=%s\n' "$?"` | 0 | `"caught=1\n"` | `"probe.sh: line 1: dir: dir: Is a directory\n"` | `"probe.sh: line 1: dir: Is a directory\n"` |

### Neighboring filesystem cases

Both revisions produced the following exact results. In particular, noclobber still protects `seed` from truncation, successful appends preserve the prefix, and the shell restores stderr after combined append.

| ID | Script | Exit | Stdout | Stderr | New or changed file contents |
| --- | --- | ---: | --- | --- | --- |
| N01 | `echo ran >>dir` | 1 | `""` | `"probe.sh: line 1: dir: Is a directory\n"` | None |
| N02 | `{ echo ran; } >dir` | 1 | `""` | `"probe.sh: line 1: dir: Is a directory\n"` | None |
| N03 | `{ echo ran; } >&dir` | 1 | `""` | `"probe.sh: line 1: dir: Is a directory\n"` | None |
| N04 | `set -C; { echo ran; } >seed` | 1 | `""` | `"probe.sh: line 1: seed: cannot overwrite existing file\n"` | None |
| N05 | `set -C; { echo added; } >>seed; echo outside` | 0 | `"outside\n"` | `""` | `seed` = `"prefix\nadded\n"` |
| N06 | `{ echo out; echo err >&2; } &>>seed; echo restored >&2` | 0 | `""` | `"restored\n"` | `seed` = `"prefix\nout\nerr\n"` |
| N07 | `exec 6>>seed; { echo via-alias; } >>/dev/fd/6` | 0 | `""` | `""` | `seed` = `"prefix\nvia-alias\n"` |
| N08 | `exec 6<dir; { echo ran; } >>/dev/fd/6` | 1 | `""` | `"probe.sh: line 1: echo: write error: Bad file descriptor\n"` | None |
| N09 | `p='one two'; { echo ran; } >>$p` | 0 | `""` | `""` | `one two` = `"ran\n"` |

N01–N07 matched the vendored build. Two differences predate this PR. In N08 the vendored build exited 1 with stdout `""` and stderr `"probe.sh: line 1: /dev/fd/6: Is a directory\n"`. In N09 it exited 1 with stdout `""` and stderr `"probe.sh: line 1: $p: ambiguous redirect\n"`. Neither vendored run changed files.

## Reproduction

The following commands start in the report checkout with the Rust toolchain on `PATH`, dependencies cached and the pinned Bash submodule available. Use fresh worktree and output paths. The two failing test replays against main return 101. Run the commands for each revision even if a test fails.

```sh
git fetch origin pull/5524/head
git fetch origin main
base=305f14c0d43e6380fdd6825da6b3515f0367f0a2
pr=8a47eabf34a1e24b24fd16f16f1990a44829b36d
root=$PWD
mkdir -p "$root/target/issue-suites/results"
out=$(mktemp -d "$root/target/issue-suites/results/pr5524.XXXXXX")
probe=$root/cloud-reports/verify-pr5524/probes.py
unset BASH_ENV WINUXSH_ROOT
export LC_ALL=C

for side in main head; do
    rev=$base
    if test "$side" = head; then rev=$pr; fi
    git worktree add --detach "$out/tree-$side" "$rev" || exit 1
    (
        cd "$out/tree-$side" || exit 1
        export CARGO_TARGET_DIR="$out/$side"
        timeout 600 cargo build --locked --offline --bin rubash || exit 1
        mkdir -p "$out/$side/probed"
        cp "$CARGO_TARGET_DIR/debug/rubash" "$out/$side/probed/rubash"
        "$out/$side/probed/rubash" --version
        python3 "$probe" "$out/$side/probed/rubash" > "$out/$side.jsonl"
        python3 "$probe" "$out/$side/probed/rubash" > "$out/$side-repeat.jsonl"
        cmp "$out/$side.jsonl" "$out/$side-repeat.jsonl"
        timeout 300 cargo test --locked --offline --test compat_redir
        if test "$side" = head; then
            timeout 300 cargo test --locked --offline --test compat_redir redir_append_error::
        fi
        name=redir_fast_lanes::procsub_child_wait::wait_n_without_operands_returns_producers_as_they_finish
        for i in 1 2 3; do
            timeout 300 cargo test --locked --offline --test compat_redir "$name" -- --exact
        done
        timeout 300 cargo test --locked --offline --test compat_redir
    )
done
diff -u "$out/main.jsonl" "$out/head.jsonl"

# Use the unchanged PR test sources against each clean build.
(
    cd "$out/tree-head" || exit 1
    for side in main head; do
        export CARGO_BIN_EXE_rubash="$out/$side/probed/rubash"
        rustc --edition=2021 --test tests/compat_redir.rs -o "$out/$side/replay" || exit 1
        timeout 120 "$out/$side/replay" --test-threads=1
        timeout 120 "$out/$side/replay" --test-threads=1 redir_append_error::
    done
)

# Supplemental vendored build.
mkdir "$out/gnu"
git -C third_party/bash archive 9c465866b7d849378369ef700cbe2965aa9691e3 |
    tar -x -C "$out/gnu"
(
    cd "$out/gnu" || exit 1
    timeout 240 ./configure --without-bash-malloc --disable-nls --disable-readline &&
        timeout 300 make -j3 bash && ./bash --version
) || exit 1
python3 "$probe" "$out/gnu/bash" > "$out/gnu.jsonl"
python3 "$probe" "$out/gnu/bash" > "$out/gnu-repeat.jsonl"
cmp "$out/gnu.jsonl" "$out/gnu-repeat.jsonl"
```
