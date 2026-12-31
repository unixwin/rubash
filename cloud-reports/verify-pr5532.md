# PR #5532 verification · Unterminated `${` in heredoc bodies

**PARTIAL.** The head fixes all 12 core probes, including the reported script. On the original [P01 script](verify-pr5532/P01-reproducer.sh), `cat` fails with status 1 and a whole-body `bad substitution` diagnostic. Main returned 2 and reported unexpected EOF. The trailing `echo` makes both scripts exit 0. [P02](verify-pr5532/P02-last-command.sh) ends at the failing command and confirms that the process exit changes from 2 to 1.

Four additional scripts get the right status on the head but the wrong stderr. In particular, a nested subscript with a default operator and a length expression select opposite diagnostic forms from GNU. All seven neighboring controls are unchanged and correct. The separate compound-command issue documented in the PR persists on both revisions.

| Independent scripts | Exact GNU matches on main | Exact GNU matches on head |
| --- | ---: | ---: |
| P01–P12 · unterminated names and operators | 0/12 | 12/12 |
| E01–E05 · diagnostic boundaries and `set -e` | 0/5 | 1/5 |
| N01–N07 · neighboring controls | 7/7 | 7/7 |
| X01 · documented compound-command exclusion | 0/1 | 0/1 |
| **Total** | **7/25** | **20/25** |

An exact match requires identical stdout, stderr and exit status. The head corrected 13 mismatches and introduced none in this set. The remaining mismatches already differed from GNU on main. The verdict rests on the additional diagnostic failures, independently of X01.

## Rust tests

| Cargo target | Main passed / failed | Head passed / failed | Cargo exit (main / head) |
| --- | ---: | ---: | ---: |
| `--test heredoc_unterminated_brace` | 1 / 19 | 20 / 0 | 101 / 0 |
| `--lib -- heredoc substitution parameter` | 178 / 0 | 178 / 0 | 0 / 0 |

The only touched test file, [`tests/heredoc_unterminated_brace.rs`](https://github.com/unixwin/rubash/blob/a991d5dacdda881c7babaa5277ab283651682d2a/tests/heredoc_unterminated_brace.rs), is new. I copied just that file from the PR into the detached main test worktree after the clean build and first probes. Both copies had Git blob ID `6dbd69e7c5f3f81ad11a1a685d926b59c47b0fdf`. No product code was copied.

Only `h11_escaped` passed on main. All 19 failing cases passed on head, and `h11_escaped` stayed green. Neither integration run ignored or filtered out any cases. On each revision I repeated all 25 probes after Cargo built the integration target. Both repeats exactly matched their respective initial captures.

The additional library filter selected the same 178 test names on both Linux builds, with 0 ignored and 1,541 filtered out on each. Counts here come from the local runs. The source includes a Windows-only test matching `parameter` in `src/executor/path_tests/devices_and_tree.rs:3–5`.

The runner also replayed the test file's literal scripts and assertions independently. The expected stdout, stderr and status matched GNU for all 20 cases. The standalone replay matched 1/20 on main and 20/20 on the PR head. These are the same 20 cases as the integration target and are separate from the 25 probes above.

## Revisions and method

I read the [PR description](https://github.com/unixwin/rubash/pull/5532) and the complete `git diff origin/main...FETCH_HEAD` after fetching the pull ref. The diff changes `src/executor/parameter_errors/mod.rs` and adds `tests/heredoc_unterminated_brace.rs`. I tested the PR head directly, with no merge.

| Build | Commit |
| --- | --- |
| Current `origin/main` at fetch | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR #5532 head | `a991d5dacdda881c7babaa5277ab283651682d2a` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| Vendored GNU Bash | `9c465866b7d849378369ef700cbe2965aa9691e3` |

Main had 39 commits beyond the merge base. I built that parent as an extra control. Its 25 output triples were byte-identical to main's. Each rubash build used a separate detached worktree and target directory on Linux x86_64 with rustc 1.101.0 and Cargo 1.101.0. I checked the debug build stamps before probing.

The GNU comparison used **GNU bash 5.3.20(1)-release (x86_64-pc-linux-gnu)**, built here from the submodule revision pinned by both trees. No system Bash comparison was used. This is a focused native Linux verification. I did not run WSL, Windows, the full suite or the PR description's combined-branch experiment.

[The runner](verify-pr5532/probe.py) copies each [probe script](verify-pr5532/) byte for byte to `s.sh` in a fresh directory and passes that filename to the executable. It uses a 10-second timeout, stdin from `/dev/null` and only `LC_ALL=C`, `PATH=/usr/bin:/bin` and `HOME=/home/x` in the child environment. It captures stdout and stderr separately as bytes. The process exit status is distinct from the failed command's `$?` printed by a later `echo`.

## Why the diagnostics differ

GNU expands unquoted bodies with `Q_HERE_DOCUMENT` in `redir.c:348–374 heredoc_expand`. For ordinary parameters, `subst.c:9777 parameter_brace_expand` can report the entire body followed by `bad substitution` (10276–10288). Once it starts extracting an operator word (10145–10154), a missing brace produces the `no closing` form (`extract_dollar_brace_string`, 1825–1842 and 1998–2004, or `extract_heredoc_dolbrace_string`, 1791–1798).

On the [PR head](https://github.com/unixwin/rubash/blob/a991d5dacdda881c7babaa5277ab283651682d2a/src/executor/parameter_errors/mod.rs#L52-L78), `unterminated_brace_in_heredoc` receives a status-2 diagnostic from the word scanner (call site at lines 1352–1354). It strips a leading special character, scans the name, skips to the first `]` for a subscript and checks for an operator. The probes expose four limits of this approach.

| Probe | Observed difference and source evidence |
| --- | --- |
| [E01](verify-pr5532/E01-length.sh) | For `${#name:-fallback`, the head treats `:-` as an operator and prints `no closing`. GNU scans a length expression to `}` and reports the whole body as a bad substitution (`subst.c:9797–9800, 9931–9942`). |
| [E02](verify-pr5532/E02-nested-index.sh) | In `${items[idx[0]]:-missing`, the head stops at the inner `]` and misses `:-`. GNU's `string_extract` skips the complete subscript (`subst.c:811–819`), then encounters the operator and prints `no closing`. |
| [E03](verify-pr5532/E03-indirect.sh) | With `ref` unset, the head reports a missing brace after `${!ref:-fallback`. GNU diagnoses `ref: invalid indirect expansion` before extracting the operator word (`subst.c:10060–10067`, `parameter_brace_expand_indir` at 7883–7917). |
| [E05](verify-pr5532/E05-bare.sh) | A newline immediately after `${` starts a command substitution in this GNU version (`parser.h:83–85 FUNSUB_CHAR`, `subst.c:10775–10800 param_expand`). The head emits a parameter error on line 1. GNU reports command-substitution EOF on line 3. |

E01 and E02 exercise the PR's diagnostic choice directly. E03 and E05 involve an earlier error or a different expansion type. Add regression coverage for those distinctions, especially the complete nested subscript, before treating the two diagnostic forms as fully verified.

## Byte-exact transcripts

Each heading inside a block is the script filename without `.sh`. Each row is **(stdout bytes, stderr bytes, process exit status)** in Python literal syntax. `b''` is empty, `\n` represents one LF and `\\` represents one backslash. No whitespace or diagnostics were stripped. The GNU row is shown only where it differs from head. All omitted GNU rows are exactly equal to head.

### Core cases

P01–P05 check unterminated names, diagnostic context, two backslashes before the dollar sign and a failed `read` that preserves the previous value. P06–P12 check suffix removal, default assignment, alternate text with nesting, substring selection, case conversion, an error word and an array subscript. P07 leaves the assignment target unset. P09, like P02, exposes the failed command's status directly.

```text
P01-reproducer
  main  (b'rc=2\n', b"s.sh: line 1: ${x\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b's.sh: line 1: ${x\n: bad substitution\n', 0)

P02-last-command
  main  (b'', b"s.sh: line 1: ${long_name9\n}: unexpected EOF while looking for matching `}'\n", 2)
  head  (b'', b's.sh: line 1: ${long_name9\n: bad substitution\n', 1)

P03-multiline
  main  (b'rc=2\n', b"s.sh: line 2: ${broken right\nfooter\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b's.sh: line 2: header ${v}\nleft ${broken right\nfooter\n: bad substitution\n', 0)

P04-backslashes
  main  (b'rc=2\n', b"s.sh: line 1: ${v\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b's.sh: line 1: \\\\${v\n: bad substitution\n', 0)

P05-read
  main  (b'rc=2 value=kept\n', b"s.sh: line 2: ${entry\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1 value=kept\n', b's.sh: line 2: ${entry\n: bad substitution\n', 0)

P06-suffix
  main  (b'rc=2\n', b"s.sh: line 2: ${file%%.*\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 2: bad substitution: no closing `}' in stem=${file%%.*\n\n", 0)

P07-assign
  main  (b'rc=2 value=unset\n', b"s.sh: line 1: ${unset_var:=fallback\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1 value=unset\n', b"s.sh: line 1: bad substitution: no closing `}' in ${unset_var:=fallback\n\n", 0)

P08-alternate
  main  (b'rc=2\n', b"s.sh: line 2: ${x:+${x}\nsuffix\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 2: bad substitution: no closing `}' in prefix\n${x:+${x}\nsuffix\n\n", 0)

P09-substring
  main  (b'', b"s.sh: line 2: ${word:1:2\n}: unexpected EOF while looking for matching `}'\n", 2)
  head  (b'', b"s.sh: line 2: bad substitution: no closing `}' in ${word:1:2\n\n", 1)

P10-uppercase
  main  (b'rc=2\n', b"s.sh: line 2: ${name^^\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 2: bad substitution: no closing `}' in ${name^^\n\n", 0)

P11-error-word
  main  (b'rc=2\n', b"s.sh: line 1: ${missing:?custom message\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 1: bad substitution: no closing `}' in ${missing:?custom message\n\n", 0)

P12-array
  main  (b'rc=2\n', b"s.sh: line 2: ${items[1]:-fallback\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 2: bad substitution: no closing `}' in ${items[1]:-fallback\n\n", 0)
```

### Additional diagnostic and control-flow cases

E04 shows that `set -e` stops the script before `echo after` on both builds. The head also gets the final status and diagnostic right. E01, E02, E03 and E05 show the four stderr differences discussed above.

```text
E01-length
  main  (b'rc=2\n', b"s.sh: line 2: ${#name:-fallback\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 2: bad substitution: no closing `}' in ${#name:-fallback\n\n", 0)
  GNU   (b'rc=1\n', b's.sh: line 2: ${#name:-fallback\n: bad substitution\n', 0)

E02-nested-index
  main  (b'rc=2\n', b"s.sh: line 3: ${items[idx[0]]:-missing\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b's.sh: line 3: ${items[idx[0]]:-missing\n: bad substitution\n', 0)
  GNU   (b'rc=1\n', b"s.sh: line 3: bad substitution: no closing `}' in ${items[idx[0]]:-missing\n\n", 0)

E03-indirect
  main  (b'rc=2\n', b"s.sh: line 2: ${!ref:-fallback\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b"s.sh: line 2: bad substitution: no closing `}' in ${!ref:-fallback\n\n", 0)
  GNU   (b'rc=1\n', b's.sh: line 2: ref: invalid indirect expansion\n', 0)

E04-errexit
  main  (b'', b"s.sh: line 2: ${x\n}: unexpected EOF while looking for matching `}'\n", 2)
  head  (b'', b's.sh: line 2: ${x\n: bad substitution\n', 1)

E05-bare
  main  (b'rc=2\n', b"s.sh: line 1: ${\n}: unexpected EOF while looking for matching `}'\n", 0)
  head  (b'rc=1\n', b's.sh: line 1: ${\n: bad substitution\n', 0)
  GNU   (b'rc=1\n', b"s.sh: command substitution: line 3: unexpected EOF while looking for matching `}'\n", 0)
```

### Neighboring controls

N01 preserves a quoted delimiter's literal body. N02 expands balanced nested braces. N03 skips the failing redirection after `false &&`. N04 retains the status-2 parse error in a command word. N05 checks two input redirections. N06 keeps the existing `set -u` error for a closed expansion. N07 checks command and arithmetic substitution together.

```text
N01-quoted-delimiter
  main  (b'before ${name:-word\nrc=0\n', b'', 0)
  head  (b'before ${name:-word\nrc=0\n', b'', 0)

N02-balanced
  main  (b'ABC\nrc=0\n', b'', 0)
  head  (b'ABC\nrc=0\n', b'', 0)

N03-skipped
  main  (b'rc=1\n', b'', 0)
  head  (b'rc=1\n', b'', 0)

N04-command-word
  main  (b'', b"s.sh: line 1: unexpected EOF while looking for matching `}'\n", 2)
  head  (b'', b"s.sh: line 1: unexpected EOF while looking for matching `}'\n", 2)

N05-two-docs
  main  (b'last=5\nrc=0\n', b'', 0)
  head  (b'last=5\nrc=0\n', b'', 0)

N06-nounset
  main  (b'rc=1\n', b's.sh: line 2: missing: unbound variable\n', 0)
  head  (b'rc=1\n', b's.sh: line 2: missing: unbound variable\n', 0)

N07-substitutions
  main  (b'abc 42\nrc=0\n', b'', 0)
  head  (b'abc 42\nrc=0\n', b'', 0)
```

### Compound command excluded by the PR

In [X01](verify-pr5532/X01-compound.sh), both rubash revisions skip `echo rc=$?` after `{ cat; }`, then print `after`. They cite line 2, where the command starts. GNU cites line 4 and executes both following commands.

```text
X01-compound
  main  (b'before\nafter\n', b's.sh: line 2: ${x\n: bad substitution\n', 0)
  head  (b'before\nafter\n', b's.sh: line 2: ${x\n: bad substitution\n', 0)
  GNU   (b'before\nrc=1\nafter\n', b's.sh: line 4: ${x\n: bad substitution\n', 0)
```

## How to reproduce

Run from the root of the verification branch. These commands use fresh worktrees and separate Cargo targets. They assume the Rust dependencies are cached and the pinned `third_party/bash` submodule is initialized. The first integration run on main is expected to return a nonzero Cargo exit code.

```sh
set -eu
export PATH="$HOME/.cargo/bin:$PATH"
runner="$PWD/cloud-reports/verify-pr5532/probe.py"
work=$(mktemp -d)
git fetch origin pull/5532/head
head=a991d5dacdda881c7babaa5277ab283651682d2a
main=305f14c0d43e6380fdd6825da6b3515f0367f0a2
base=$(git merge-base "$main" "$head")
git worktree add --detach "$work/main" "$main"
git worktree add --detach "$work/head" "$head"
git worktree add --detach "$work/base" "$base"
testfile=tests/heredoc_unterminated_brace.rs
for rev in main head base; do
  (
    cd "$work/$rev"
    timeout 600 cargo build --locked --offline --bin rubash
    target/debug/rubash --version
    python3 "$runner" target/debug/rubash > "$work/$rev.tsv"
    if [ "$rev" = base ]; then exit 0; fi
    if [ "$rev" = main ]; then
      test ! -e "$testfile"
      git show "$head:$testfile" > "$testfile"
    fi
    test "$(git hash-object "$testfile")" = "$(git rev-parse "$head:$testfile")"
    status=0
    timeout 600 cargo test --locked --offline --test heredoc_unterminated_brace || status=$?
    echo "$rev integration exit $status"
    python3 "$runner" target/debug/rubash > "$work/$rev-after.tsv"
    cmp "$work/$rev.tsv" "$work/$rev-after.tsv"
    CARGO_PROFILE_TEST_DEBUG=0 timeout 720 cargo test --locked --offline \
      --target-dir target/lib-check --lib -- heredoc substitution parameter
  )
done
cmp "$work/main.tsv" "$work/base.tsv"

mkdir "$work/gnu"
git -C third_party/bash archive 9c465866b7d849378369ef700cbe2965aa9691e3 |
  tar -x -C "$work/gnu"
(cd "$work/gnu" && ./configure --without-bash-malloc --disable-nls && make -j3 bash)
"$work/gnu/bash" --version
python3 "$runner" "$work/gnu/bash" --fixtures "$work/head/$testfile"
python3 "$runner" "$work/gnu/bash" > "$work/gnu.tsv"
diff -u "$work/gnu.tsv" "$work/head.tsv"
```

The final `diff` displays the remaining differences. The runner accepts any of the built executables with `--fixtures` to replay the Rust test inputs and print the raw triples for each test.
