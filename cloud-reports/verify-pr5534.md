# Independent verification of unixwin/rubash #5534

**Verdict — PARTIAL.** The extraction preserves the moved code and all observed `cat` behavior. The PR's claim of zero visibility changes fails one compile probe. Code in `crate::executor` can call `external_file_builtins::cat_v_filter` on main. Neither path to the helper compiles there on the PR. No existing caller outside the moved code uses it.

| Check | Finding |
| --- | --- |
| Structure | `mod.rs` shrank from 1,955 to 1,645 lines. The new `cat_options.rs` has 314 lines. |
| Move purity | All 312 moved lines accounted for, with no multiset differences. Four new lines connect the modules. |
| Runtime | All 14 scripts, including five neighboring cases, matched on stdout, stderr and exit status. |
| Rust tests | All 1,995 shared cases had identical outcomes. The sole failure on each side passed with `TMPDIR=/tmp`. Main's two additional tests passed. |
| Visibility | Four re-exported names still compile. The helper's old and nested paths both fail from `crate::executor` on the PR. |

## What changed

I read the [PR description](https://github.com/unixwin/rubash/pull/5534) and the full three-dot diff before testing. I ran `git fetch origin main` and `git fetch origin pull/5534/head`, verified the head against GitHub and used separate detached worktrees with fresh build directories.

| Revision | Commit |
| --- | --- |
| Current main at fetch | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR head | `1ee5d6dbef3b1db3b3e4aba49b5b7a04da9c467f` |
| Merge base | `a68a953fb5ebf7d93c12cbc628efd60384a49de2` |

`git rev-list --left-right --count` gave 49 commits unique to main and 1 unique to the PR. The entire `src/executor/external_file_builtins/` tree at main and the merge base has the same Git ID, `5755b47ec024f6f209deb4eb0face1ca997fde9f`. The PR itself changes only the two files below. Comparing the branch tips directly across the repository would also count unrelated main changes.

### Layout probes

On main, the `cat` implementation sits between `local_utc_offset_seconds` and the `impl Executor` that handles `chmod`. On the PR those neighbors are adjacent. Line numbers below are inclusive, measured from the Git blobs by [layout.py](verify-pr5534/layout.py). Item counts start at the declaration and end at the closing brace or `];`. The separate block comparison includes leading docs and attributes.

| Probe | Main | PR head | Lines before → after |
| --- | --- | --- | ---: |
| Parent | `mod.rs` | `mod.rs` | 1,955 → 1,645 |
| Child | absent | `cat_options.rs` | 0 → 314 |
| `cat_v_filter` | `mod.rs:1399–1432` | `cat_options.rs:7–40` | 34 → 34 |
| `CatOptions` | `mod.rs:1451–1464` | `cat_options.rs:59–72` | 14 → 14 |
| `impl CatOptions` | `mod.rs:1466–1487` | `cat_options.rs:74–95` | 22 → 22 |
| `CatNumbering` | `mod.rs:1489–1492` | `cat_options.rs:97–100` | 4 → 4 |
| `CAT_LONG_OPTIONS` | `mod.rs:1498–1508` | `cat_options.rs:106–116` | 11 → 11 |
| `CatParsed` | `mod.rs:1510–1521` | `cat_options.rs:118–129` | 12 → 12 |
| `parse_cat_argv` | `mod.rs:1542–1635` | `cat_options.rs:150–243` | 94 → 94 |
| `cat_format` | `mod.rs:1641–1695` | `cat_options.rs:249–303` | 55 → 55 |
| `cat_v_content` | `mod.rs:1700–1706` | `cat_options.rs:308–314` | 7 → 7 |

### Move purity

- `git diff --numstat` showed +2/−312 in the parent and +314/−0 in the child. After removing the two parent additions and accounting for the extracted block, the retained parent is byte-identical.
- **Exact multiset match.** I compared `mod.rs:1396–1707` on main with `cat_options.rs:3–314` on the PR. Both have 312 lines, 251 distinct values and 10 blank lines. The two directional differences are both empty. The counter preserves indentation, comments, line endings and multiplicities.
- **Order check.** One separator blank moved from the end to the front. Main lines 1396–1706 and head lines 4–314 match byte for byte, including documentation. Each block is 311 lines and 12,469 bytes with SHA-256 `445e232e94419f05592655e23987bc4b9ee764be3335f83043902002fd08c2dd`.
- **Whole-file check.** The combined files lose zero lines and gain exactly the four lines below. The `#[cfg` count stays 21 → 21. The `pub(in crate::executor)` count goes from 11 to 12 due to the re-export.

```rust
mod cat_options;
pub(in crate::executor) use cat_options::{cat_format, parse_cat_argv, CatOptions, CatParsed};
use crate::parser::CommandNode;
use std::io::Write;
```

## Internal visibility

The PR preserves the spelling of `pub(in crate::executor) fn cat_v_filter` and narrows its **effective reachability**. A path from `crate::executor` must also cross the private `mod cat_options;` at [the PR's mod.rs line 4](https://github.com/unixwin/rubash/blob/1ee5d6dbef3b1db3b3e4aba49b5b7a04da9c467f/src/executor/external_file_builtins/mod.rs#L4). The re-export at line 11 omits `cat_v_filter`.

[visibility.py](verify-pr5534/visibility.py) ran `cargo check --locked --lib` on an isolated copy of each revision with a caller appended to `src/executor/mod.rs`. The first check used only the four names the PR re-exports. The next check added a typed function pointer to the old path and, when the child existed, another to the nested path.

| From `crate::executor` | Main | PR head |
| --- | --- | --- |
| Use `cat_format`, `parse_cat_argv`, `CatOptions`, `CatParsed` together | compiled, exit 0 | compiled, exit 0 |
| `external_file_builtins::cat_v_filter` | compiled, exit 0 | E0425, name absent |
| `external_file_builtins::cat_options::cat_v_filter` | child absent | E0603, private module |

The PR's second probe exited 101. Its diagnostics came from the two added references in the temporary copy.

```text
src/executor/mod.rs:2949:57: error[E0425]: cannot find value `cat_v_filter` in module `external_file_builtins`: not found in `external_file_builtins`
src/executor/mod.rs:2950:57: error[E0603]: module `cat_options` is private: private module
```

`git grep` found only the definition and the call inside `cat_v_content` on either revision. Both moved together. The old function was already restricted to the executor, so this is an internal source-compatibility difference with no identified public API impact. The PR's narrower check for visibility **widenings** is consistent with this result. The broader claim of zero visibility changes is false. To keep this split as written, the description should acknowledge that the unused executor-level path disappears.

## Runtime probes

[probes.py](verify-pr5534/probes.py) writes each LF-terminated script to a fresh directory and launches the built Rubash directly, with `LC_ALL=C`, a temporary `HOME` and `PATH=/usr/bin:/bin`. Each row has a 10-second process limit. Each direct result was checked against a separate `strace -f` run that followed `execve` and `execveat`. Every trace showed a single executable launch, Rubash itself. No probe launched the host `cat`.

The fixtures below are byte literals. All scripts get empty stdin except N5. N3 supplies a here-document within the script. N1–N5 test neighboring behavior beyond the PR description.

```text
a          b'X\n\n'
b          b'\nY\tZ\ntail'
raw        b'\x00\x1f\t\x7f\x80\x89\x8a\xff\r\nQ'
-n         b'dash\n'
>          b'gt\n'
*.txt      b'star\n'
other.txt  b'not literal\n'
```

| ID | Script | Observation on both revisions | Exit main → head |
| --- | --- | --- | ---: |
| P1 | `cat -nbE b` | Skips numbering the initial blank, marks terminated lines | 0 → 0 |
| P2 | `cat -bnE b` | Reversing the cluster keeps nonblank numbering | 0 → 0 |
| P3 | `cat a -ns b` | Late options apply across the operand boundary, with one surviving blank | 0 → 0 |
| P4 | `cat --number --show-t b` | Exact option plus unique prefix, tab displayed as `^I` | 0 → 0 |
| P5 | `cat -A raw` | Control, DEL, high-bit and CR bytes rendered, final `Q` unterminated | 0 → 0 |
| P6 | `cat a --show-` | Ambiguous prefix lists alternatives in order before any file output | 1 → 1 |
| P7 | `cat a -uZ` | Invalid clustered flag after an operand produces a diagnostic only | 1 → 1 |
| P8 | `cat -TE -- -n b` | `-n` becomes a filename after the terminator | 0 → 0 |
| P9 | `printf 'x\n\n\ny\t' \| cat -nsA` | Inline pipe squeezes, numbers and renders the unterminated tail | 0 → 0 |
| N1 | `cat -u raw` | Identity path preserves NUL and high bytes | 0 → 0 |
| N2 | `cat -E '>' '*.txt'` | Literal redirect and glob names, no unwanted `other.txt` output | 0 → 0 |
| N3 | `cat -n a - b <<'END'` followed by lines `mid` and `END` | Here-document at the dash position, one numbering sequence | 0 → 0 |
| N4 | `cat -E missing a` | Reports a missing file and still formats the next file | 1 → 1 |
| N5 | `cat -nE - -` with stdin `b'x\ny'` | Second dash sees EOF, no repeated data | 0 → 0 |

### Exact bytes

`cmp` found no difference between the two logs. Each row gives the measured values for **both** main and head in the order `ID stdout stderr exit`. Python byte literals preserve padding, control bytes, empty streams and missing final newlines.

```text
P1 b'$\n     1\tY\tZ$\n     2\ttail' b'' 0
P2 b'$\n     1\tY\tZ$\n     2\ttail' b'' 0
P3 b'     1\tX\n     2\t\n     3\tY\tZ\n     4\ttail' b'' 0
P4 b'     1\t\n     2\tY^IZ\n     3\ttail' b'' 0
P5 b'^@^_^I^?M-^@M-\tM-\nM-^?^M$\nQ' b'' 0
P6 b'' b"cat: option '--show-' is ambiguous; possibilities: '--show-nonprinting' '--show-ends' '--show-tabs' '--show-all'\nTry 'cat --help' for more information.\n" 1
P7 b'' b"cat: invalid option -- 'Z'\nTry 'cat --help' for more information.\n" 1
P8 b'dash$\n$\nY^IZ$\ntail' b'' 0
P9 b'     1\tx$\n     2\t$\n     3\ty^I' b'' 0
N1 b'\x00\x1f\t\x7f\x80\x89\x8a\xff\r\nQ' b'' 0
N2 b'gt$\nstar$\n' b'' 0
N3 b'     1\tX\n     2\t\n     3\tmid\n     4\t\n     5\tY\tZ\n     6\ttail' b'' 0
N4 b'X$\n$\n' b'cat: missing: No such file or directory\n' 1
N5 b'     1\tx$\n     2\ty' b'' 0
```

## Build and test scope

I ran on Linux x86_64 with `rustc 1.101.0 (4fe83d837 2026-12-22)`, `cargo 1.101.0 (6b5fa4792 2026-12-16)`, `rustfmt 1.12.0-stable`, Python 3.12.14 and strace 6.13. I used the default features, unoptimized profiles, debug symbols off and incremental compilation off. The comparison is Rubash against Rubash. System Bash is **UNCALIBRATED**, `GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)`. I used no system Bash output as the reference. The PR makes a structural claim, so I did no performance benchmarking.

| Check | Main | PR head |
| --- | --- | --- |
| `cargo build --locked --bin rubash` | exit 0, `build: 305f14c0d (debug)` | exit 0, `build: 1ee5d6dbe (debug)` |
| `RUSTFLAGS="-D warnings" cargo check --locked --lib --bins` | exit 0 | exit 0 |
| `rustfmt --edition 2021 --check` | exit 0, parent | exit 0, parent and child |
| `cargo test --locked --no-run --lib --tests` | exit 0 | exit 0 |

Rust's warning gate passed. Cargo itself warned about `package.homepage` duplicating `package.repository` in the root and `crates/build-info` manifests on both commits. This toolchain therefore does emit two pre-existing manifest warnings.

**The PR changes no tests.** The merge-base diff contains no test files or inline `#[test]` declarations. That leaves 0 passed / 0 failed in PR-touched test files on each side.

For a meaningful comparison, [tests.py](verify-pr5534/tests.py) enumerated the compiled Rubash test binaries on both commits and ran all library and binary unit tests. It selected integration tests with `cat` as a separate token in their qualified name, plus the issue 2066 and 3792 modules and the issue 1184 word-decoding case. The extra cases exercise host dispatch, a write-only descriptor and `cat -A` inside command substitution. Tests ran serially within each binary with a 420-second timeout per binary. The comparison covers these tests on Linux and excludes unrelated integration cases, other workspace packages and other platforms.

### Results by target

P / F / I means passed / failed / ignored. Counts come from each binary's final summary, cross-checked against test names. Nested child summaries and reruns do not increase the counts.

| Rust test target | Main P / F / I | PR head P / F / I |
| --- | ---: | ---: |
| Binary, all | 2 / 0 / 0 | 2 / 0 / 0 |
| Library, all | 1,715 / 0 / 4 | 1,713 / 0 / 4 |
| `cli_tests` | 5 / 0 / 0 | 5 / 0 / 0 |
| `compat_builtins` | 5 / 0 / 0 | 5 / 0 / 0 |
| `executor_tests` | 5 / 1 / 0 | 5 / 1 / 0 |
| `issues_0001_0399` | 55 / 0 / 0 | 55 / 0 / 0 |
| `issues_1000_1299` | 9 / 0 / 0 | 9 / 0 / 0 |
| `issues_1500_1699` | 17 / 0 / 0 | 17 / 0 / 0 |
| `issues_2000_2299` | 37 / 0 / 0 | 37 / 0 / 0 |
| `issues_2700_2799` | 30 / 0 / 0 | 30 / 0 / 0 |
| `issues_3000_3199` | 81 / 0 / 0 | 81 / 0 / 0 |
| `issues_4200_4299` | 25 / 0 / 0 | 25 / 0 / 0 |
| `regression` | 6 / 0 / 0 | 6 / 0 / 0 |
| **Integration subtotal** | 275 / 1 / 0 | 275 / 1 / 0 |
| **Total** | 1,992 / 1 / 4 | 1,990 / 1 / 4 |

### Comparing test names

I compared the sorted, fully qualified test names and outcomes. The failure sets were identical, with one name in each. No shared case changed status.

The inventory contained 29 Rust test binaries on main and 28 on the head. Commit `8027f1158` on main added two unit tests under `executor::dev_fd_operands::tests` after the branches diverged. Both `spool_handle_to_temp_copies_finite_feed` and `spool_handle_to_temp_overflow_fails_loudly` passed. The head had no unique selected cases.

The shared failure is `test-executor_tests::command_chaining::part_047::test_cat_reads_shell_style_file_path`. The unmodified [test at line 255](../tests/executor_command_chaining/part_047.rs#L255) builds `${TMPDIR}/rubash-cat-shell-path-$$`. With `TMPDIR` unset, it tried to write `/rubash-cat-shell-path-13284` on main and `/rubash-cat-shell-path-16814` on the head. Both reported `Read-only file system`, then `No such file or directory`. Both assertions at line 266 got `""` instead of `"shell-path\n"`.

**Controlled rerun.** I set `TMPDIR=/tmp` and reran that exact test in each compiled test binary. Main and head each reported 1 passed, 0 failed and 0 ignored. The totals above retain the original failure. The injected visibility caller is separate from these repository tests.

### Full cat regression modules

These files are a subset of the integration counts above. All 107 tests across these 14 modules passed on both revisions. I checked that the files have identical bytes. Each row includes every test in that module available to the Linux build.

| Complete matching modules under `tests/` | Main P / F / I | PR head P / F / I |
| --- | ---: | ---: |
| `compat_redir_pipeline/cat_redirect_stream_regressions.rs` | 2 / 0 / 0 | 2 / 0 / 0 |
| `issues_0001_0399/issue165_cat_pipe_reader_options.rs` | 12 / 0 / 0 | 12 / 0 / 0 |
| `issues_0400_0599/issue415_external_cat_option_regressions.rs` | 15 / 0 / 0 | 15 / 0 / 0 |
| `issues_0400_0599/issue511_cat_quoted_operand_regressions.rs` | 9 / 0 / 0 | 9 / 0 / 0 |
| `issues_1300_1499/issue1371_cat_merged_stderr_regressions.rs` | 1 / 0 / 0 | 1 / 0 / 0 |
| `issues_1700_1999/issue1949_cat_substitution_error_regressions.rs` | 4 / 0 / 0 | 4 / 0 / 0 |
| `issues_2000_2299/issue2027_cat_diagnostic_operand_quoted_regressions.rs` | 5 / 0 / 0 | 5 / 0 / 0 |
| `issues_2800_2999/issue2836_emulated_cat_job_control_regressions.rs` | 3 / 0 / 0 | 3 / 0 / 0 |
| `issues_3200_3399/issue3372_cat_output_node_spelling.rs` | 2 / 0 / 0 | 2 / 0 / 0 |
| `issues_3900_4199/issue3964_cat_dev_stdin_operand_contexts_regressions.rs` | 13 / 0 / 0 | 13 / 0 / 0 |
| `issues_3900_4199/issue4175_exec_persisted_stdout_cat.rs` | 11 / 0 / 0 | 11 / 0 / 0 |
| `issues_3900_4199/issue4180_cat_own_redirect_target.rs` | 10 / 0 / 0 | 10 / 0 / 0 |
| `issues_4200_4299/issue4301_emulated_cat_compound_redirect.rs` | 4 / 0 / 0 | 4 / 0 / 0 |
| `issues_4600_4799/issue4640_cat_heredoc_operands_regressions.rs` | 16 / 0 / 0 | 16 / 0 / 0 |
| **Subset total** | 107 / 0 / 0 | 107 / 0 / 0 |

## Reproduce

Use a clean Rubash checkout with the report branch checked out and the two commits available. The shell commands below use fresh detached worktrees. They leave outputs under each worktree’s `target/issue-suites/results/verify-pr5534/`. The script for the internal caller uses temporary source copies from `git archive` and never edits the test worktrees’ tracked files.

```sh
set -eu
unset BASH_ENV WINUXSH_ROOT TMPDIR
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
tools="$PWD/cloud-reports/verify-pr5534"
main=305f14c0d43e6380fdd6825da6b3515f0367f0a2
head=1ee5d6dbef3b1db3b3e4aba49b5b7a04da9c467f
work=$(mktemp -d)
out=target/issue-suites/results/verify-pr5534
git fetch origin main
git fetch origin pull/5534/head
git diff "$main...$head"
git worktree add --detach "$work/main" "$main"
git worktree add --detach "$work/head" "$head"
python3 "$tools/layout.py" "$main" "$head"
for side in main head
do
  (
    cd "$work/$side"
    mkdir -p "$out"
    git rev-parse HEAD
    timeout 600 cargo build --locked --bin rubash
    target/debug/rubash --version
    d=src/executor/external_file_builtins
    set -- "$d/mod.rs"
    if test -f "$d/cat_options.rs"; then set -- "$@" "$d/cat_options.rs"; fi
    rustfmt --edition 2021 --check "$@"
    CARGO_TARGET_DIR="$PWD/target/strict" RUSTFLAGS="-D warnings" \
      timeout 600 cargo check --locked --lib --bins
    python3 "$tools/probes.py" target/debug/rubash > "$out/probes.log"
    timeout 600 cargo test --locked --no-run --lib --tests --message-format=json \
      > "$out/tests.jsonl"
    if test "$side" = main; then
      python3 "$tools/tests.py"
    else
      python3 "$tools/tests.py" "$work/main/$out/results.tsv"
    fi
    exe=$(python3 -c 'import json,sys
print(next(r["executable"] for r in map(json.loads,open(sys.argv[1]))
           if r.get("executable") and r["target"]["name"]=="executor_tests"))' "$out/tests.jsonl")
    TMPDIR=/tmp timeout 30 "$exe" --test-threads=1 --exact \
      command_chaining::part_047::test_cat_reads_shell_style_file_path
  )
done
cmp "$work/main/$out/probes.log" "$work/head/$out/probes.log"
(cd "$work/main" && python3 "$tools/visibility.py")
(cd "$work/head" && python3 "$tools/visibility.py")
```

The final command intentionally reproduces the internal visibility error on the PR and exits 101. All ordinary build checks use unchanged sources.
