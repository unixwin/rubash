# PR #5531 verification — `$"..."` in heredoc delimiters

**PASS** for the tested C-locale behavior. The PR head terminated `<<$"E"` at `E`, preserved the literal body and executed the following command. It fixed all 12 targeted cases and two additional cases. The other six neighboring cases stayed byte-identical. All 20 head results matched the locally built GNU Bash `5.3.20(1)-release (x86_64-pc-linux-gnu)` (UNCALIBRATED) in stdout, stderr and exit status.

| Probe set | Main matches | PR head matches | New mismatches |
| --- | ---: | ---: | ---: |
| Targeted | 0/12 | 12/12 | 0 |
| Neighboring | 6/8 | 8/8 | 0 |
| Total | 6/20 | 20/20 | 0 |

## Rust test results

`tests/heredoc_locale_delimiter.rs` is the only test file in the PR diff. It is absent on main. After running the main probes, I copied just that file from the fetched head with `git show`. Both copies hashed to Git blob `acd507b9828e65192e265b2903a88233b84471c1`. Main's tracked files stayed unchanged.

| Target | Main passed | Main failed | Head passed | Head failed | Cargo exit, main → head |
| --- | ---: | ---: | ---: | ---: | ---: |
| `heredoc_locale_delimiter` (entire PR file) | 2 | 7 | 9 | 0 | 101 → 0 |
| `compat_builtins` (existing tests filtered by `heredoc`) | 17 | 0 | 17 | 0 | 0 → 0 |

On main, only `h1_ansi` and `h1_pid_dq` passed. These seven tests failed on main and passed on head — `h1_comsub`, `h1_declare_f`, `h1_dq_dollar`, `h1_dq_dollar_mid`, `h1_dq_dollar_tabs`, `h1_pid_sq` and `h1_two`. Neither target ignored any tests. The extra filter selected the same 17 test names and excluded 342 on each revision.

As a separate check on the expected outputs, I compiled the unchanged PR test file with `rustc --test`, pointing `CARGO_BIN_EXE_rubash` at the pinned GNU build. All 9 passed. That run is separate from the Rubash counts above.

## Byte-exact evidence

Each script ID links to the input file. The tables give stdout and process exit status. The [stderr list](#stderr) gives every nonempty stderr stream. All strings use JSON escapes, so `\n` is one LF byte, `\\` is one backslash, `\u0020` is one space and `""` is empty. No output was trimmed or normalized. I decoded the tables and checked the values against fresh runs of all four binaries.

- **P01** reproduced the report. Main included the intended terminator and the command `echo done` in the body. Head printed the literal `$HOME` and ran the command. Both exited 0.
- **P04** shows why the exit status matters. Main consumed `exit 23` along with the rest of the script. Head ran it. The PR also resolved the parse errors in **P05** and **P12**.
- **P10** caught the opposite failure. Main stopped early at `$:`, silently dropping a line. Head kept that line until the actual `:` delimiter. Neither emitted a warning.
- **N01–N05 and N08** stayed byte-identical. **N06** now consumes the first `$$` as a pair and uses `$$E` for the terminator. **N07** deliberately omits the closing line. Head still warns but names `END` instead of `$END`.

### Targeted probes

| Script | Form | Main stdout | Exit | Head stdout | Exit |
| --- | --- | --- | ---: | --- | ---: |
| [P01](verify-pr5531/P01-basic.sh) | Basic `$"E"` | `"$HOME\nE\necho done\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [P02](verify-pr5531/P02-infix.sh) | Infix `$"a b"` | `"$(echo no) $((2+3))\nprea bpost\necho after\n"` | 0 | `"$(echo no) $((2+3))\nafter\n"` | 0 |
| [P03](verify-pr5531/P03-tabs.sh) | `<<-` and tabs | `"\u0020\u0020$HOME\nSTOP\necho next\n"` | 0 | `"\u0020\u0020$HOME\nnext\n"` | 0 |
| [P04](verify-pr5531/P04-read.sh) | `read -r`, then `exit 23` | `""` | 0 | `"<$HOME\\z>\n"` | 23 |
| [P05](verify-pr5531/P05-substitution.sh) | Inside `$(…)` | `""` | 2 | `"[$HOME]\n"` | 0 |
| [P06](verify-pr5531/P06-queue.sh) | Two queued documents | `"$((3+4))\nA\n$((3+4))\nB\necho next\n"` | 0 | `"$((3+4))\n7\nnext\n"` | 0 |
| [P07](verify-pr5531/P07-pair-single.sh) | `$$'Z'` | `"$HOME\n$$Z\necho done\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [P08](verify-pr5531/P08-empty.sh) | Empty `$""` | `"$HOME\n\necho next\n"` | 0 | `"$HOME\nnext\n"` | 0 |
| [P09](verify-pr5531/P09-escaped.sh) | Escaped `"` and `$` | `"$HOME\nq\"$X\necho done\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [P10](verify-pr5531/P10-early.sh) | `$:` before the real `:` | `"before\nafter\n"` | 0 | `"before\n$:\nafter\n"` | 0 |
| [P11](verify-pr5531/P11-adjacent.sh) | `$"one"$"two"` | `"$HOME\nonetwo\necho next\n"` | 0 | `"$HOME\nnext\n"` | 0 |
| [P12](verify-pr5531/P12-function.sh) | Function body | `""` | 2 | `"$1\nafter\n"` | 0 |

### Neighboring cases

| Script | Form | Main stdout | Exit | Head stdout | Exit |
| --- | --- | --- | ---: | --- | ---: |
| [N01](verify-pr5531/N01-protected-dollar.sh) | Escaped dollar `\$"E"` | `"$HOME\ndone\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [N02](verify-pr5531/N02-single-quoted.sh) | Single-quoted `'$"E"'` | `"$HOME\ndone\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [N03](verify-pr5531/N03-unquoted.sh) | Unquoted `$E` with `E` set | `"/home/x 5\ndone\n"` | 0 | `"/home/x 5\ndone\n"` | 0 |
| [N04](verify-pr5531/N04-odd-ansi.sh) | `$$$'\x45'` | `"$HOME\ndone\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [N05](verify-pr5531/N05-even-double.sh) | `$$$$"E"` | `"$HOME\ndone\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [N06](verify-pr5531/N06-odd-double.sh) | `$$$"E"` | `"$HOME\n$$E\necho done\n"` | 0 | `"$HOME\ndone\n"` | 0 |
| [N07](verify-pr5531/N07-missing.sh) | Missing terminator | `"$HOME\n"` | 0 | `"$HOME\n"` | 0 |
| [N08](verify-pr5531/N08-backslash.sh) | Backslash-quoted space | `"$HOME\ndone\n"` | 0 | `"$HOME\ndone\n"` | 0 |

### Stderr

Every stream omitted here is exactly `""`. Each line gives the script, revision and complete JSON string.

```text
P01 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$E')\n"
P02 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `pre$a bpost')\n"
P03 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$STOP')\n"
P04 main "case.sh: line 5: warning: here-document at line 1 delimited by end-of-file (wanted `$END')\n"
P05 main "case.sh: line 5: warning: here-document at line 1 delimited by end-of-file (wanted `$END')\ncase.sh: line 6: unexpected EOF while looking for matching `)'\n"
P06 main "case.sh: line 6: warning: here-document at line 1 delimited by end-of-file (wanted `$A')\ncase.sh: line 6: warning: here-document at line 1 delimited by end-of-file (wanted `B')\n"
P07 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$Z')\n"
P08 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$')\n"
P09 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$q\"$X')\n"
P11 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$one$two')\n"
P12 main "case.sh: line 7: warning: here-document at line 2 delimited by end-of-file (wanted `F')\ncase.sh: line 8: syntax error: unexpected end of file from `{' command on line 1\n"
N06 main "case.sh: line 4: warning: here-document at line 1 delimited by end-of-file (wanted `$$$E')\n"
N07 main "case.sh: line 2: warning: here-document at line 1 delimited by end-of-file (wanted `$END')\n"
N07 head "case.sh: line 2: warning: here-document at line 1 delimited by end-of-file (wanted `END')\n"
```

## Revisions and method

I ran `git fetch origin pull/5531/head`, checked the head SHA against GitHub and reviewed the [description](https://github.com/unixwin/rubash/pull/5531) and [full diff](https://github.com/unixwin/rubash/pull/5531/files) before testing. The two changed files are [the delimiter scanner](https://github.com/unixwin/rubash/blob/912b3754ac1696d87dcfb5a1419734f384b29a34/src/lexer/heredoc_scan/dequote.rs#L138-L148) and [the new test](https://github.com/unixwin/rubash/blob/912b3754ac1696d87dcfb5a1419734f384b29a34/tests/heredoc_locale_delimiter.rs). This is a behavior change.

| Role | Commit |
| --- | --- |
| Current `origin/main` at fetch | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR head | `912b3754ac1696d87dcfb5a1419734f384b29a34` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |

I built each revision in a separate detached worktree on Linux x86-64 with Rust and Cargo 1.101.0. Each build succeeded and its `--version` stamp matched the checkout. Main had 39 commits outside the PR branch. To isolate the one PR commit, I also ran all 20 scripts on its parent. The parent and main produced byte-identical results on every probe.

**GNU comparison (UNCALIBRATED)** — GNU Bash `5.3.20(1)-release (x86_64-pc-linux-gnu)`, built locally from the pinned `third_party/bash` commit `9c465866b7d849378369ef700cbe2965aa9691e3`. This is a native Linux build. WSL was unavailable. I used no system Bash for comparison. The verdict covers the C locale and these focused runs. I did not test translated message catalogs, Windows, the full suite or the PR description's multi-branch results.

### Why the delimiter changes

In the vendored GNU source, `parse.y:5305 read_token_word()` processes `$"..."` at lines 5546–5612. It calls `locale_expand()`, puts quotes back and marks the word quoted. Lines 5616–5625 consume `$$` as a pair. In `make_cmd.c:512 make_here_document()`, lines 533–542 remove quoting and lines 587–603 check for the exact terminator. In `redir.c:348 heredoc_expand()`, lines 361–367 preserve a quoted body. The PR's `dequote_heredoc_delimiter()` copies a pair of dollars intact and skips a single dollar before a double quote, leaving the existing double-quote logic to read the rest.

### Reproduce

Run from the verification branch with the listed Git objects available. Keep going after the expected Cargo exit 101 on main. The final `diff` shows the changed cases and exits 1. The [runner](verify-pr5531/run.py) copies each script byte for byte to `case.sh` in its own temporary directory. It supplies only `LC_ALL=C`, `HOME=/home/x` and `PATH=/usr/bin:/bin`, uses stdin from `/dev/null`, captures the streams separately and enforces a five-second timeout per script.

```sh
git fetch origin pull/5531/head
export PATH="$HOME/.cargo/bin:$PATH"
d=$(mktemp -d)
runner="$PWD/cloud-reports/verify-pr5531/run.py"
head_sha=912b3754ac1696d87dcfb5a1419734f384b29a34
git worktree add --detach "$d/main" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
git worktree add --detach "$d/head" "$head_sha"
git worktree add --detach "$d/parent" "$head_sha^"
export LC_ALL=C
unset BASH_ENV WINUXSH_ROOT
for rev in main head parent; do
    (cd "$d/$rev" && timeout 600 cargo build --locked --bin rubash) || exit 1
    "$d/$rev/target/debug/rubash" --version
    python3 "$runner" "$d/$rev/target/debug/rubash" > "$d/$rev.jsonl" || exit 1
done
git show "$head_sha:tests/heredoc_locale_delimiter.rs" > "$d/main/tests/heredoc_locale_delimiter.rs"
for rev in main head; do
    (cd "$d/$rev" && timeout 420 cargo test --locked --test heredoc_locale_delimiter -- --test-threads=1)
    (cd "$d/$rev" && timeout 420 cargo test --locked --test compat_builtins -- heredoc --test-threads=1)
done

# Use the initialized Bash submodule to build the same GNU comparison.
mkdir "$d/gnu"
git -C third_party/bash archive 9c465866b7d849378369ef700cbe2965aa9691e3 | tar -xf - -C "$d/gnu"
(cd "$d/gnu" && ./configure --without-bash-malloc && make -j2 bash) || exit 1
"$d/gnu/bash" --version
python3 "$runner" "$d/gnu/bash" > "$d/gnu.jsonl"
CARGO_BIN_EXE_rubash="$d/gnu/bash" rustc --edition=2021 --test "$d/head/tests/heredoc_locale_delimiter.rs" -o "$d/gnu-expectations"
timeout 60 "$d/gnu-expectations" --test-threads=1
diff -u "$d/main.jsonl" "$d/parent.jsonl"
diff -u "$d/gnu.jsonl" "$d/head.jsonl"
diff -u "$d/main.jsonl" "$d/head.jsonl"
```
