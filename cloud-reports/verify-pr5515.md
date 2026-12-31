# PR #5515 verification — trap output for arithmetic and conditional commands

**Verdict — FAIL**

The PR passes all four new tests and fixes all nine primary probes. It also introduces a regression that changes a script’s exit status. A DEBUG trap can no longer distinguish an arithmetic command containing two spaces from one containing no text. I would require the printer to preserve those spaces before accepting the change.

```bash
trap 'if [ "$BASH_COMMAND" = "((  ))" ]; then exit 42; fi' DEBUG
((  ))
```

[Probe 21](verify-pr5515/21-match.sh) exits **42** on main, the PR parent and the GNU reference. It exits **1** on the PR head. Both streams are empty in every run. [Probe 15](verify-pr5515/15-blanks.sh) shows why. The trap receives `(())` on the head, losing the two ASCII spaces between the delimiters. [Probe 16](verify-pr5515/16-empty.sh) shows the benefit for the genuinely empty expression.

**Reference for every GNU comparison** — I built GNU Bash **5.3.20(1)-release (x86_64-pc-linux-gnu)** from the repository’s pinned source on Linux. This build is **UNCALIBRATED** against the project’s WSL setup. I made no comparison to the installed system shell.

| Outcome across 21 file probes | Count | Probe IDs |
| --- | ---: | --- |
| Mismatch on main, exact match on head | 11 | 01–09, 16, 17 |
| Exact match on both | 5 | 10–14 |
| Exact match on main, mismatch on head | 2 | 15, 21 (one underlying regression) |
| Mismatch on both | 3 | 18–20 |

Exact matches rose from **7/21 to 16/21**. Each comparison includes stdout, stderr and exit status. Each build reproduced its own records on a second run. Main and head also repeated their results after Cargo built the test targets. The PR parent matched main on every probe, isolating the observed changes to the single PR commit.

## What changed

- **Standalone arithmetic.** At the head, `src/executor/command_text/render/compounds.rs:135–142` selects the raw expression only when `!raw.trim().is_empty()`. Whitespace alone falls through to a trimmed string. GNU’s `parse.y:4963 parse_arith_cmd` copies the interior bytes, `execute_cmd.c:3893 execute_arith_command` prints before expansion and `print_cmd.c:871 print_arith_command` supplies only the delimiters. The fix should retain the raw bytes whenever available and test both empty and whitespace-only input.
- **Arithmetic loops.** The new DEBUG events cover omitted init, test and step, including the step after `continue` in 06. The wrappers and trailing spaces in 17 match GNU. In 18, the head still prints the literal variable references. GNU’s `make_cmd.c:240 make_arith_for_command` supplies `1` for missing fields and `execute_cmd.c:3163 eval_arith_for_expr` expands each field before printing it. The head passes the parsed fields to `src/executor/compound_exec/control_flow/arith_loop.rs:850 arith_for_command_text` before evaluation.
- **Conditional terms.** Bare, negated, grouped and quoted terms gain the expected `-n`. In 19, the single word `==` still prints without it. GNU’s `parse.y:5080 cond_term` uses the next token to recognize a bare word at lines 5176–5184, then `print_cmd.c:881 print_cond_node` prints the unary operator. The PR’s `src/parser/ast_print_redirects.rs:6 with_implicit_cond_n` relies on `src/parser/ast_print_helpers.rs:250 classify_cond_token`, which classifies `==` as binary regardless of position.
- **Known exclusion.** In 20 both rubash builds print DEBUG lines containing the redirections. GNU redirects the trap output to `/dev/null`. I excluded this documented limitation from the verdict.

## Rust tests

The only test file in the diff is new. I copied `tests/fuzzfix3_trap_bash_command_text.rs` from the fetched commit into the detached main worktree **after** running the clean main probes. Both files had Git blob `d854f905d089be64b05e67f8863f3e5241fd03f7` and matched under `cmp`. No product code changed.

I compiled the test file with `rustc --test` against each exact probe binary via `CARGO_BIN_EXE_rubash`. The direct test harness and both runs of `cargo test --test fuzzfix3_trap_bash_command_text` agreed on each result. They exited 101 on main and 0 on the head. The four tests assert stdout from `-c` invocations. The file probes independently check stderr and process status as well.

| Test in `tests/fuzzfix3_trap_bash_command_text.rs` | Main | PR head |
| --- | --- | --- |
| `arithmetic_commands_keep_their_spacing` | Failed | Passed |
| `arithmetic_for_expressions_are_wrapped` | Failed | Passed |
| `empty_arithmetic_for_expressions_fire_as_one` | Failed | Passed |
| `a_bare_conditional_term_prints_with_n` | Failed | Passed |
| **Total** | **0 passed, 4 failed** | **4 passed, 0 failed** |

I also ran three existing modules through the `issues_2700_2799` integration target. The same tests passed in both runs on each revision. Counts below are per run. Cargo exited 0 for each filtered invocation.

| Additional module | Main passed / failed | PR head passed / failed |
| --- | ---: | ---: |
| `issue2546_debug_overreport` | 12 / 0 | 12 / 0 |
| `issue2749_arith_for_attribution_regressions` | 13 / 0 | 13 / 0 |
| `issue2969_debug_trap_break_continue_regressions` | 23 / 0 | 23 / 0 |
| **Total** | **48 / 0** | **48 / 0** |

These are focused tests. I did not run the full workspace suite or the multi-branch corpus from the PR description.

## Revisions and method

I read the [PR description](https://github.com/unixwin/rubash/pull/5515) and the complete five-file diff from `git diff origin/main...FETCH_HEAD` after fetching `main` and `pull/5515/head`. This is a behavior change. The measurements cover the fetched head by itself, without integrating any other branch.

| Checkout | Commit |
| --- | --- |
| Current `origin/main` | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR head | `eff0ed0d8d6cc4ae75d6e919e2ec091c24ed8d81` |
| PR parent and merge base | `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` |
| `third_party/bash` on both revisions | `9c465866b7d849378369ef700cbe2965aa9691e3` |

Main has 39 commits beyond the merge base. The PR has one. I built each Rust revision in its own clean detached worktree with a separate target directory, checked the build stamp and ran the same script files. This environment runs Debian 13 on x86-64 with rustc 1.101.0 and Cargo 1.101.0. The [runner](verify-pr5515/run.py) passes each file to the shell as its only argument. It uses a five-second timeout, stdin from `/dev/null`, the probe directory as the working directory and only `LC_ALL=C` and `PATH=/usr/bin:/bin` in the environment. It captures both pipes as bytes.

## Byte-exact evidence

Each filename refers to a [standalone script](verify-pr5515/). The tables use Python byte literals. `b''` is empty, `\n` is one LF and literal spaces are significant. `rc` is the process exit status. A shared row such as `head=GNU` records identical values for both builds. Every `main` row also records the identical parent result.

### 01–09 · Primary probes

These cover tight and uneven spacing, a failing arithmetic command reported by ERR on stderr, loop iterations and missing loop fields, an empty variable, grouped logic and quoted operands.

```text
  Build          rc  stderr             stdout
01-compact.sh
  main            0  b''                b'<(( 1+1 ))>\n'
  head=GNU        0  b''                b'<((1+1))>\n'

02-spacing.sh
  main            0  b''                b'<(( $n  +  1 ))>\n'
  head=GNU        0  b''                b'<((   $n  +  1 ))>\n'

03-err-zero.sh
  main            1  b'ERR <(( 0 ))>\n'  b''
  head=GNU        1  b'ERR <((0))>\n'   b''

04-loop.sh
  main            0  b''                b'<i = 0>\n<i<2>\n<echo "$i">\n0\n<i++>\n<i<2>\n<echo "$i">\n1\n<i++>\n<i<2>\n'
  head=GNU        0  b''                b'<((i = 0))>\n<((i<2))>\n<echo "$i">\n0\n<((i++))>\n<((i<2))>\n<echo "$i">\n1\n<((i++))>\n<((i<2))>\n'

05-omitted.sh
  main            0  b''                b'<break>\n'
  head=GNU        0  b''                b'<((1))>\n<((1))>\n<break>\n'

06-continue.sh
  main            0  b''                b'<i<1>\n<i=1>\n<continue>\n<i<1>\n'
  head=GNU        0  b''                b'<((1))>\n<((i<1))>\n<i=1>\n<continue>\n<((1))>\n<((i<1))>\n'

07-bare.sh
  main            1  b''                b'<[[ $x ]]>\n'
  head=GNU        1  b''                b'<[[ -n $x ]]>\n'

08-group.sh
  main            0  b''                b'<[[ ( $x && ! y ) || z ]]>\n'
  head=GNU        0  b''                b'<[[ ( -n $x && ! -n y ) || -n z ]]>\n'

09-quoted.sh
  main            0  b''                b'<[[ "&&" && "two words" ]]>\n'
  head=GNU        0  b''                b'<[[ -n "&&" && -n "two words" ]]>\n'
```

### 10–14 · Neighboring behavior

All five remained byte-identical. These exercise explicit unary, glob and regex operators together, a list-style loop, arithmetic expansion inside a simple command, an untraced loop’s result and function printing through `declare -f`.

```text
  Build          rc  stderr             stdout
10-explicit.sh
  main=head=GNU   0  b''                b'<[[ -n $x && $x == a* && $x =~ ^ab ]]>\n'

11-list.sh
  main=head=GNU   0  b''                b'<for x in a b>\n<echo "$x">\na\n<for x in a b>\n<echo "$x">\nb\n'

12-expansion.sh
  main=head=GNU   0  b''                b'<echo "$((n+2))">\n5\n'

13-no-trap.sh
  main=head=GNU   0  b''                b'3\n'

14-function.sh
  main=head=GNU   0  b''                b'check () \n{ \n    [[ -n $1 && -z $2 ]]\n}\n'
```

### 15–21 · Boundary cases and the exit-status regression

```text
  Build          rc  stderr             stdout
15-blanks.sh
  main=GNU        1  b''                b'<((  ))>\n'
  head            1  b''                b'<(())>\n'

16-empty.sh
  main            1  b''                b'<((  ))>\n'
  head=GNU        1  b''                b'<(())>\n'

17-header-spaces.sh
  main            0  b''                b'<i=0 >\n<i<1 >\n<:>\n<i++ >\n<i<1 >\n'
  head=GNU        0  b''                b'<((i=0 ))>\n<((i<1 ))>\n<:>\n<((i++ ))>\n<((i<1 ))>\n'

18-header-vars.sh
  main            0  b''                b'<i=$start>\n<i<$stop>\n<:>\n<i+=$step>\n<i<$stop>\n'
  head            0  b''                b'<((i=$start))>\n<((i<$stop))>\n<:>\n<((i+=$step))>\n<((i<$stop))>\n'
  GNU             0  b''                b'<((i=0))>\n<((i<1))>\n<:>\n<((i+=1))>\n<((i<1))>\n'

19-operator.sh
  main=head       0  b''                b'<[[ == ]]>\n'
  GNU             0  b''                b'<[[ -n == ]]>\n'

20-redir.sh
  main            0  b''                b'<(( 2 )) > /dev/null>\n<[[ ok ]] > /dev/null>\n'
  head            0  b''                b'<((2)) > /dev/null>\n<[[ -n ok ]] > /dev/null>\n'
  GNU             0  b''                b''

21-match.sh
  main=GNU       42  b''                b''
  head            1  b''                b''
```

## Reproduction

Run in the reporting checkout with the pinned commits, Bash submodule and locked Cargo dependencies cached locally. The commands reproduce one pass in new scratch directories. Run without `set -e` so the expected differences and main test failures leave the remaining checks running.

```sh
scratch=$(mktemp -d "$PWD/../verify-5515.XXXXXX")
main=305f14c0d43e6380fdd6825da6b3515f0367f0a2
head=eff0ed0d8d6cc4ae75d6e919e2ec091c24ed8d81
gnu=9c465866b7d849378369ef700cbe2965aa9691e3
testfile=tests/fuzzfix3_trap_bash_command_text.rs
unset BASH_ENV WINUXSH_ROOT
export LC_ALL=C

mkdir "$scratch/gnu"
git -C third_party/bash archive "$gnu" | tar -xf - -C "$scratch/gnu"
(cd "$scratch/gnu" && ./configure --without-bash-malloc --disable-nls && make -j3 bash)
python3 cloud-reports/verify-pr5515/run.py "$scratch/gnu/bash" > "$scratch/gnu.tsv"

for tag in main parent head; do
    case $tag in
        main) rev=$main ;;
        parent) rev=$head^ ;;
        head) rev=$head ;;
    esac
    dir=$scratch/$tag
    git worktree add --detach "$dir" "$rev" || exit 1
    (cd "$dir" && cargo build --locked --offline --bin rubash) || exit 1
    "$dir/target/debug/rubash" --version
    python3 cloud-reports/verify-pr5515/run.py "$dir/target/debug/rubash" > "$dir.tsv" || exit 1
done
cmp "$scratch/main.tsv" "$scratch/parent.tsv"
diff -u "$scratch/main.tsv" "$scratch/head.tsv"
diff -u "$scratch/gnu.tsv" "$scratch/head.tsv"
git show "$head:$testfile" > "$scratch/main/$testfile"
cmp "$scratch/main/$testfile" "$scratch/head/$testfile"

for tag in main head; do
    (
        cd "$scratch/$tag" || exit 1
        CARGO_BIN_EXE_rubash="$PWD/target/debug/rubash" rustc --edition=2021 --test "$testfile" -o "$scratch/$tag-direct"
        timeout 30 "$scratch/$tag-direct" --test-threads=1
        timeout 480 cargo test --offline --locked --test fuzzfix3_trap_bash_command_text
        timeout 360 cargo test --offline --locked --test issues_2700_2799 -- \
            issue2969_debug_trap_break_continue_regressions:: \
            issue2546_debug_overreport:: issue2749_arith_for_attribution_regressions::
    )
done
```
