# Alternative fix for rubash PR #5524

**The fix meets the requested checks.** All 12 compound append cases and all four reported `exec` regressions match the reference. Across 132 scripts the branch corrected 28 differences from main and introduced none. The remaining 15 mismatches were identical to main.

**Reference for every shell comparison — UNCALIBRATED GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu).** I built it locally from `third_party/bash` at `9c465866b7d849378369ef700cbe2965aa9691e3`. WSL was unavailable. The system Bash was never used as a reference. These are focused Linux results, with no Windows or full-suite claim.

## Revisions and scope

| Build | Commit |
| --- | --- |
| Fetched `origin/main` and branch point | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| `git fetch origin pull/5524/head` | `8a47eabf34a1e24b24fd16f16f1990a44829b36d` |
| `codex/c87-altfix-5524` implementation and tests | `8031dd82a30e20d3a0d5a899b1277117d8928c9c` |

I read the [PR description](https://github.com/unixwin/rubash/pull/5524), commit and full four-file diff. The PR describes the failed compound append directly and links no separate closing issue. [#5456](https://github.com/unixwin/rubash/pull/5456) moved the binder. Related issues [#826](https://github.com/unixwin/rubash/issues/826) and [#1237](https://github.com/unixwin/rubash/issues/1237) cover diagnostic routing and network errors. Both the PR head and the fix are direct children of the main commit above. I built the PR in its own detached worktree.

## Reproduction and cause

With an existing directory `dir`, each of the following scripts exited 1 with empty stdout and no file changes.

```sh
{ :; } >>dir
for i in 1; do :; done >>dir
if :; then :; fi >>dir
{ :; } &>>dir
f() { :; }; f >>dir
```

Main printed `probe.sh: line 1: dir: dir: Is a directory` each time. The reference, PR and fix each printed `probe.sh: line 1: dir: Is a directory` followed by one LF.

I reran the [independent verification probes](https://github.com/unixwin/rubash/blob/8eb81567a9d53e53a4761c3f84c78f533b30fd49/cloud-reports/verify-pr5524/probes.py) on all builds. The following counts refer to the **full path** in stderr. Each command exited 1 with empty stdout and no file changes on all four builds.

| ID | Script | Main | PR | Fix | GNU |
| --- | --- | ---: | ---: | ---: | ---: |
| S04 | `exec {fd}>>/dev/udp/127.0.0.1/notaport` | 1 | 2 | 1 | 1 |
| C03 | `exec 3>>/dev/tcp/127.0.0.1/0` | 1 | 2 | 1 | 1 |
| C04 | `exec 3>/dev/tcp/127.0.0.1/0` | 1 | 2 | 1 | 1 |
| C05 | `exec {fd}>>/dev/tcp/127.0.0.1/0` | 1 | 2 | 1 | 1 |

The PR produced these two stderr lines for S04.

```text
probe.sh: line 1: notaport: Servname not supported for ai_socktype
probe.sh: line 1: /dev/udp/127.0.0.1/notaport: /dev/udp/127.0.0.1/notaport: Invalid argument
```

The PR produced the following stderr for each of C03–C05.

```text
probe.sh: connect: Connection refused
probe.sh: line 1: /dev/tcp/127.0.0.1/0: /dev/tcp/127.0.0.1/0: Connection refused
```

Main, the reference and the fix all preserved the first line and named the path once on the second line. S04 fails at service lookup. The TCP cases reach a refused connection on loopback port zero.

GNU `redir.c:790 do_redirection_internal` saves the expanded name and returns the open error at lines 949–959. `redir.c:237 do_redirections` calls `redir.c:135 redirection_error` at line 260. Lines 180–181 and 223 print that name once with the reason. The separate first line comes from `lib/sh/netopen.c:205 _netopen6` at line 224 or 249.

In rubash, `set_fd_output_file` names filesystem errors itself. Its network branch calls `open_net_redirect`, which already wraps `open_net_redirect_raw` with `path_error` in `src/executor/shell_options/input_open/mod.rs:449–455`. The PR added another wrapper to that shared branch. This duplicated paths for `exec` and left compound network errors doubled.

The fix removes the three redundant wrappers in `open_compound_output_redirects_in` in `src/executor/command_input_scope/compound_output.rs`. It propagates errors from the output setters directly for `>&word`, combined and numbered redirects. The raw `FileFd::open_write` on the descriptor alias path still needs its wrapper. The shared setter, network helper and `exec` callers are unchanged.

## Script comparisons

Each cell counts exact matches out of scripts run. I compared status, stdout, stderr and file changes byte for byte. Two runs per executable gave identical results. Each script counts once.

| Cases | Main | PR | Fix |
| --- | ---: | ---: | ---: |
| PR examples A01–A05 | 0/5 | 5/5 | 5/5 |
| Other compound appends A06–A12 | 0/7 | 7/7 | 7/7 |
| Reported `exec` regressions S04, C03–C05 | 4/4 | 0/4 | 4/4 |
| Compound network errors S01, S02, C01, C02 | 0/4 | 0/4 | 4/4 |
| Neighbors N01–N09, S03, S05, S06 | 10/12 | 10/12 | 10/12 |
| Additional `exec` cases X01–X79 | 66/79 | 60/79 | 66/79 |
| Additional error paths and controls X80–X94 | 3/15 | 11/15 | 15/15 |
| Upstream Bash and BusyBox scripts | 6/6 | 6/6 | 6/6 |
| **Total** | **89/132** | **99/132** | **117/132** |

The branch changed only diagnostic text relative to main. In 26 cases the corrected text went to stderr. In X81 and X82 it went to the file selected by the earlier `2>err`, and `restored` reached stderr afterwards. No exit status or stdout changed. All 79 additional `exec` results stayed byte-identical to main. Six of these also caught the PR's duplicate path (X15, X31, X35, X41, X58 and X64).

The 15 differences still present on the branch are unchanged from main.

- N08 reports a write error for a directory reached through `/dev/fd/6`. N09 creates a file for an unquoted multiword target that GNU rejects as ambiguous.
- X45–X47 and X50–X52 treat dynamic `exec {fd}<>` and `exec {fd}<` network targets as missing files.
- X65–X70 repeat diagnostics for `exec >&word`. X74 names `seed` where GNU names `fd` on a dynamic noclobber refusal.

## Rust tests

Counts are **passed / failed**. Each row is a separate run. Module rows are subsets of the corresponding full test files. No tests were marked ignored.

| Source and run | Main | PR head | Fix |
| --- | ---: | ---: | ---: |
| Native `cargo test --locked --test compat_redir` | 52 / 0 | — | 56 / 0 |
| PR's unchanged `tests/compat_redir.rs` | 52 / 1 | 53 / 0 | 53 / 0 |
| PR's unchanged `tests/compat_redir/redir_append_error.rs` alone | 0 / 1 | 1 / 0 | 1 / 0 |
| Branch's `tests/compat_redir.rs` | 52 / 4 | 54 / 2 | 56 / 0 |
| Branch's `tests/compat_redir/redir_append_error.rs` alone | 0 / 4 | 2 / 2 | 4 / 0 |
| `issue2359_dev_paths_regressions.rs` | 16 / 0 | — | 16 / 0 |
| Selected tests in `issue1025_1026_1068_1103_1359_redirect_fd_regressions.rs` | 8 / 0 | — | 8 / 0 |

The PR adds a module absent on main. I compiled the same test sources against each saved binary with `rustc --test` to make that comparison possible. The PR module loops over five scripts in one test. It stops on main at `{ :; } >>dir` with `sh: line 1: dir: dir: Is a directory`. A01–A05 ran each script independently.

The branch module checks exact stderr, exit 1 and empty stdout. Its two network tests fail on the PR at S04 and C03. I also ran all 14 of the branch's `-c` commands separately with `sh` as the command name. All 14 matched the reference on the fix. These checks are separate from the 132 script files.

I ran the neighboring Rust files with the same binary selection and one test thread. The second file used filters `issue_1025_`, `issue_1026_`, `issue_1068_`, `issue_1359_` and `issue_1895_`. The workspace format check `python3 scripts/check-rustfmt.py` passed.

## Reproduction

I used rustc and Cargo 1.101.0, Python 3.12.14 and strace 6.13 on Linux x86_64. I built each revision with `cargo build --locked --bin rubash`, kept separate copies of the binaries and checked their `--version` build stamps. I compiled Bash out of tree with `third_party/bash/configure --without-bash-malloc --disable-nls` and `make -j3 bash`.

Each case used a fresh directory with empty directories `dir` and `two words`, a regular file `seed` containing `prefix\n`, empty stdin, `PATH=/usr/bin:/bin`, `LC_ALL=C` and the scratch directory as `HOME`. Each shell received the same LF-terminated `probe.sh` by filename with a 10-second timeout.

For the following commands, set `D` to a fresh output directory with executable copies named `main`, `pr`, `final` and `gnu/bash`. Set `PR` to the detached PR worktree.

```sh
git fetch origin codex/c17-verify-pr5524
git show 8eb81567a9d53e53a4761c3f84c78f533b30fd49:cloud-reports/verify-pr5524/probes.py >"$D/probes.py"
for side in gnu/bash main pr final; do
    python3 "$D/probes.py" "$D/$side" >"$D/$side.jsonl"
done
for side in main pr final; do
    CARGO_BIN_EXE_rubash="$D/$side" rustc --edition=2021 --test \
        "$PR/tests/compat_redir.rs" -o "$D/replay-$side"
    timeout 150 "$D/replay-$side" --test-threads=1 redir_append_error::
    timeout 150 "$D/replay-$side" --test-threads=1
done
```

Both main replays return 101. To replay the alternative tests, use the branch checkout in place of `$PR`. The native Cargo runs had a 480-second limit on main and a 600-second limit on the branch.

<details>
<summary>Additional probe inputs</summary>

I used the same runner and fixtures for the additional cases. To recreate them, save the following next to `probes.py` and pass the executable path as its argument.

```python
import probes

fs = ["dir", "missing/log", "seed/log"]
net = ["/dev/udp/127.0.0.1/notaport", "/dev/tcp/127.0.0.1/notaport", "/dev/tcp/127.0.0.1/0"]


def cases():
    for fd in ["3", "{fd}"]:
        for op in [">", ">>", ">|", "<>", "<"]:
            for t in fs + net:
                if op == "<" and t == "dir":
                    continue
                yield f"exec {fd}{op}{t}"
    for op in ["&>", "&>>", ">&"]:
        for t in fs + net:
            yield f"exec {op}{t}"
    yield from [
        "exec 9>&-; exec 3>&9",
        "exec 9<&-; exec {fd}<&9",
        "set -C; exec 6>seed",
        "set -C; exec {fd}>seed",
        "exec 6>>seed; echo x >&6; exec 6>&-; echo restored",
        "exec {fd}>>seed; echo y >&$fd; exec {fd}>&-; echo restored",
        "exec 3>>dir || echo caught=$?",
        "exec 3>missing/log || echo caught=$?",
        "exec 6<>seed; set -C; { echo skipped; } >/dev/fd/6",
        "{ echo skipped; } >>dir 3>late",
        "{ echo skipped; } 2>err >>dir; echo restored >&2",
        "{ echo skipped; } 2>err >>missing/log; echo restored >&2",
        "{ echo skipped; } >>'a: b/c'",
        "{ echo skipped; } &>>missing/log",
        "{ echo skipped; } 11>>seed/log",
        "f() { echo skipped; }; f >>missing/log",
        "{ echo skipped; } >>/dev/null/foo",
        "{ echo skipped; } >/dev/tcp/127.0.0.1/0",
        "{ echo skipped; } &>/dev/tcp/127.0.0.1/0",
        "{ echo skipped; } 4>>/dev/tcp/127.0.0.1/0",
        "{ :; } 1>&/dev/tcp/127.0.0.1/0",
        "echo ok >>seed; echo outside",
        "set -C; { echo new; } >|seed",
        "{ echo out; echo err >&2; } >&seed; echo restored >&2",
    ]


all_scripts = list(dict.fromkeys(s for s in cases() if s not in probes.CASES.values()))
probes.CASES = {f"X{i:02}": s for i, s in enumerate(all_scripts, 1)}
probes.main()
```

The upstream scripts were Bash `tests/redir4.sub` with `redir4.in1` on stdin and BusyBox `ash-redir/{redir_exec1,redir_to_bad_fd,redir_to_bad_fd3,redir_multi,redir_space}.tests`. Each ran in its own temporary directory by basename with LF line endings, the same environment as the probes plus `TMPDIR=.`, and a 10-second limit. I compared the shells' actual results including any remaining files.

</details>
