# Verification of [rubash PR #5588](https://github.com/unixwin/rubash/pull/5588)

**PARTIAL.** The PR fixes the name omissions reported in [#5584](https://github.com/unixwin/rubash/issues/5584). One of its four new tests still fails. That test requires `PIPESTATUS` before any command has completed, while both the head and the pinned GNU build leave that field empty. A separate argument-splitting problem remains when quoted `@` is embedded in a command word.

| Check | Main | PR head |
| --- | ---: | ---: |
| Names from `echo ${!BASH*}` | 12 | 16 |
| Exact matches against the pinned GNU build, including stderr and exit | 9/33 | 31/33 |
| Full target with the PR tests, passed / failed | 629 / 34 | 631 / 32 |
| New regression module, passed / failed | 1 / 3 | 3 / 1 |

The added names were `BASHPID`, `BASH_COMMAND`, `BASH_MONOSECONDS` and `BASH_SUBSHELL`. No names disappeared. On the head, the `BASH` list was sorted and duplicate-free. Standalone quoted `*` yielded one argument and quoted `@` yielded the same names as separate arguments. All seven neighboring controls had byte-identical results on both revisions. The head resolved 22 of the 24 discrepancies on main. No matching probe became a mismatch.

## Why the new test fails

The assertion at `tests/compat_expand/prefix_dynamic_names_regressions.rs:92` checks the first `printf` in a fresh `-c` process. In [24](verify-pr5588/24-first-command.sh) the PR and GNU both end the line with `GROUPS|\n`. The test expects `GROUPS|PIPESTATUS\n`. In [25](verify-pr5588/25-after-noop.sh) a preceding `:` makes exactly that expected line appear on both. Each pair gave the same bytes and status from a script file and via `-c`. A real pipeline in [10](verify-pr5588/10-pipeline.sh) also exposes the name and preserves the statuses `1 0`.

GNU `execute_cmd.c:4468 execute_simple_command` expands words at line 4617 and calls `set_pipestatus_from_exit` after the builtin at line 4904. In `variables.c:6413` that function calls `set_pipestatus_array`, which creates a missing array at lines 6299–6301. Rubash initializes the unimported shape to `Absent` in `src/executor/init/mod.rs:1298–1310`. The PR's helper accepts `LiveArray` and `Scalar` at `src/executor/expand_braced_special.rs:39–47`.

**Suggested test correction.** Start the positive test with `:` or a pipeline and add a separate assertion for the empty first-command field. Control the inherited environment so an imported scalar cannot satisfy the test accidentally. The PR's subsequent `HIST@` assertion is unreachable when line 92 fails. Running that command separately in [26](verify-pr5588/26-hist-at.sh) produced `HISTCMD` on the head and only an LF on main.

## Remaining argument-boundary difference

With `IFS=:`, [22](verify-pr5588/22-glued-argv.sh) passes `pre"${!EPOCH@}"post` to `printf`. The head finds both names but passes one colon-joined argument. GNU passes two arguments. Ordinary names in [n7](verify-pr5588/n7-glued-ordinary.sh) show that same joining behavior on **both** Rubash revisions. This points to an existing field-boundary problem. The compound array in [06](verify-pr5588/06-glued.sh) keeps the two elements on the head. The whole-word check at `src/executor/command_prepare/mod.rs:4157–4172` and the scalar join at `src/executor/expand_braced_special.rs:348–349` are places to inspect for the embedded command-word case.

## Touched tests

`tests/compat_expand.rs` is the integration target. The new `tests/compat_expand/prefix_dynamic_names_regressions.rs` is a module inside it. Main does not have that file. For the matched comparison I restored just those two test paths from the PR in the detached main worktree, checked that `git diff <PR> -- tests` was empty and that no product files changed, then restored the original files. The test-only overlay did not change the results of any of the 658 original cases outside the timing-sensitive test.

### Pass and fail counts

Each pair is **passed / failed**. The matched totals use the multi-session reruns performed one at a time. The unmodified main row uses its completed multi-session run under load. A dash means that combination was not repeated.

| Run | Other tests | Multi-session under load | Multi-session rerun | Total counted | Cases |
| --- | ---: | ---: | ---: | ---: | ---: |
| Main, original tests | 627 / 31 | 0 / 1 | — | 627 / 32 | 659 |
| Main, PR tests | 628 / 34 | 0 / 1 | 1 / 0 | **629 / 34** | 663 |
| PR head, same tests | 630 / 32 | 1 / 0 | 1 / 0 | **631 / 32** | 663 |

The matched runs cover the same 663 unique tests. Across the 659 existing names, 628 passed and 31 failed on **both** builds. There were no new failures among existing tests. No cases were ignored. I compared names and used the outer libtest summary because one test invokes a nested runner.

### New module

The dedicated filter returned 1 / 3 on main with the PR tests and 3 / 1 on the head. Both commands exited 101. These cases are already in the matched totals.

| New test | Main with PR tests | PR head |
| --- | --- | --- |
| `bash_prefix_includes_bashpid_and_bash_monoseconds_in_order` | Failed | Passed |
| `compound_and_glued_prefix_forms_include_dynamic_names` | Failed | Passed |
| `other_dynamic_variable_prefixes_are_listed` | Failed | Failed |
| `unset_removes_dynamic_names_and_reassign_restores_without_dups` | Passed | Passed |

The standalone filter and the broader run agreed on every new test. Only the first two outcomes changed between the matched runs. The 31 shared failures below were also present in the unmodified main tests. Their modules cover arithmetic (11), arrays (8) and bracket/shift behavior (12).

<details>
<summary>Shared failure names</summary>

```text
oils_spec_arith_regressions::arith_double_subscript
oils_spec_arith_regressions::arith_dynamic_parsing
oils_spec_arith_regressions::arith_invalid_const_B_fresh
oils_spec_arith_regressions::arith_invalid_lvalue_array
oils_spec_arith_regressions::arith_invalid_lvalue_paren
oils_spec_arith_regressions::arith_invalid_lvalue_twice
oils_spec_arith_regressions::arith_no_float
oils_spec_arith_regressions::arith_nounset
oils_spec_arith_regressions::arith_quoted_const
oils_spec_arith_regressions::arith_str_elem_space
oils_spec_arith_regressions::arith_undef_elem_nounset
oils_spec_array_regressions::array_assign_in_cmd_position
oils_spec_array_regressions::array_len_index_transform
oils_spec_array_regressions::array_multi_subscript
oils_spec_array_regressions::array_neg_index_assign_err
oils_spec_array_regressions::array_negative_index
oils_spec_array_regressions::array_negative_sparse
oils_spec_array_regressions::array_set_elem_to_array
oils_spec_array_regressions::array_unset_neg_oob
oils_spec_bracket_shift_regressions::shift_invalid_arg
oils_spec_bracket_shift_regressions::test_a_eq_noninteger
oils_spec_bracket_shift_regressions::test_bracket_syntax_errors
oils_spec_bracket_shift_regressions::test_dash_ef
oils_spec_bracket_shift_regressions::test_extra_args
oils_spec_bracket_shift_regressions::test_looks_like_octal
oils_spec_bracket_shift_regressions::test_lparen_foo_runtime_error
oils_spec_bracket_shift_regressions::test_negative_octal_etc
oils_spec_bracket_shift_regressions::test_no_octal_in_bracket
oils_spec_bracket_shift_regressions::test_no_recursive_arith
oils_spec_bracket_shift_regressions::test_t_invalid
oils_spec_bracket_shift_regressions::test_unquoted_empty_var
```

</details>

On the PR head, `cargo fmt --check` and `RUSTFLAGS="-D warnings" cargo check --locked --offline --lib --bins` both exited 0. Cargo still issued manifest warnings about redundant `homepage` and `repository` values.

### Timing-sensitive test

The initial unpartitioned `cargo test` runs on main and the head hit a 480-second limit during `multi_session_isolation::multi_session_isolation_matrix`. That bound included compilation. The completed runs used `--skip` for this one test and `--exact` to run it on its own with a 2700-second bound. Each invocation used one libtest thread. The test itself runs concurrent shell sessions and checks a speed threshold.

The first separate runs overlapped on this host. Both main runs failed only the throughput threshold in that test, while the PR passed. All three compared 540 file instances with zero mismatches. I repeated the test on main with the PR tests and then on the head, one invocation at a time, to remove competing test jobs. Both reruns passed with zero mismatches and zero deviations. I draw no performance conclusion from them.

## Revisions and method

I ran `git fetch origin pull/5588/head`, checked the GitHub description and full diff, and verified the fetched commit against the PR metadata. The current `origin/main` tip was also the PR's parent and merge base.

| Build | Commit |
| --- | --- |
| Main | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| PR head | `bf205bbb0c723d1a9577b6410d67585c367e3b22` |
| Pinned `third_party/bash` | `9c465866b7d849378369ef700cbe2965aa9691e3` |

I used clean, detached Git worktrees with separate Cargo target directories on Linux x86-64. Both Rubash builds used `cargo build --locked --offline --bin rubash`, debug profile, rustc `1.101.0 (4fe83d837 2026-12-22)` and Cargo `1.101.0 (6b5fa4792 2026-12-16)`. I verified the build stamps before taking the script results. The report branch starts at the main commit above.

**GNU reference · UNCALIBRATED** — GNU Bash `5.3.20(1)-release (x86_64-pc-linux-gnu)` built out of tree from the pinned submodule. This Linux run is independent of the project's WSL baseline. The PTY tests use system `/usr/bin/bash` as a job-control parent (GNU Bash `5.2.37(1)-release (x86_64-pc-linux-gnu)`, UNCALIBRATED). No system Bash output was used to judge the probes.

The change affects observable name expansion. I tested behavior and regressions. Timing benchmarks and pure-move checks do not apply.

### What changed

On main, the prefix lists come from `env_vars` keys. Several special variables have values supplied at read time and no ordinary key. The PR introduces `src/executor/expand_braced_special.rs:11 variable_names_matching_prefix`, which adds unmarked dynamic names and a visible scalar or live-array `PIPESTATUS` to matching shell identifiers, sorts and deduplicates. The seven callers are in `arrays/executor.rs` (two), `assignment_expansion/compound/{mod,element_fields}.rs`, `command_prepare/mod.rs`, `expand_braced_special.rs` and `expand_word/mod.rs` under `src/executor/`.

In the pinned GNU source, `subst.c:9777 parameter_brace_expand` obtains the list at line 9988 and uses separate `*` and `@` handling. `variables.c:4423 all_variables_matching_prefix` filters `all_visible_variables` by prefix. `vlist_add` at 4157 drops duplicates and `vapply` at 4269 calls `sort_variables` at 4250, whose comparator uses `strcmp`. See also `variables.c:1844 initialize_dynamic_variables` and `variables.c:6291 set_pipestatus_array`. This is a source review of the callers, without per-line runtime coverage instrumentation.

## Per-probe evidence

[run.py](verify-pr5588/run.py) passes each linked LF script to a fresh executable with an empty working directory, stdin from `/dev/null`, a 10-second timeout and only `PATH=/usr/bin:/bin`, `LC_ALL=C.UTF-8` and `HOME=/`. Probe n5 also inherits `ZENV-bad=x`, `ZENV.good=y` and `ZENV_ok=z`. Probe n6 adds `SECONDS=17`, `GROUPS=23` and `PIPESTATUS=41`. Probes 24 and 25 also run with `-c` and require equal output streams and exit status between invocation modes.

The records use Python bytes literals. `b''` is zero bytes and `\n` is one LF. Status 1 and the diagnostic in 17 come from the probe's explicit assertion. Each GNU result equals the head record unless a separate GNU line shows otherwise. The reference is the locally compiled `5.3.20(1)-release (x86_64-pc-linux-gnu)`, **UNCALIBRATED**.

### Reported BASH prefix and direct reads

**[01](verify-pr5588/01-issue.sh) · Issue #5584, unquoted `echo ${!BASH*}`**

```text
main  exit=0  stderr=b''  stdout=b'BASH BASHOPTS BASH_ALIASES BASH_ARGC BASH_ARGV BASH_ARGV0 BASH_CMDS BASH_LINENO BASH_LOADABLES_PATH BASH_SOURCE BASH_VERSINFO BASH_VERSION\n'
head  exit=0  stderr=b''  stdout=b'BASH BASHOPTS BASHPID BASH_ALIASES BASH_ARGC BASH_ARGV BASH_ARGV0 BASH_CMDS BASH_COMMAND BASH_LINENO BASH_LOADABLES_PATH BASH_MONOSECONDS BASH_SOURCE BASH_SUBSHELL BASH_VERSINFO BASH_VERSION\n'
```

**[02](verify-pr5588/02-quoted-at.sh) · Quoted `"${!BASH@}"`, one argument per line**

```text
main  exit=0  stderr=b''  stdout=b'<BASH>\n<BASHOPTS>\n<BASH_ALIASES>\n<BASH_ARGC>\n<BASH_ARGV>\n<BASH_ARGV0>\n<BASH_CMDS>\n<BASH_LINENO>\n<BASH_LOADABLES_PATH>\n<BASH_SOURCE>\n<BASH_VERSINFO>\n<BASH_VERSION>\n'
head  exit=0  stderr=b''  stdout=b'<BASH>\n<BASHOPTS>\n<BASHPID>\n<BASH_ALIASES>\n<BASH_ARGC>\n<BASH_ARGV>\n<BASH_ARGV0>\n<BASH_CMDS>\n<BASH_COMMAND>\n<BASH_LINENO>\n<BASH_LOADABLES_PATH>\n<BASH_MONOSECONDS>\n<BASH_SOURCE>\n<BASH_SUBSHELL>\n<BASH_VERSINFO>\n<BASH_VERSION>\n'
```

**[19](verify-pr5588/19-quoted-star.sh) · Quoted `"${!BASH*}"`, one delimited argument**

```text
main  exit=0  stderr=b''  stdout=b'<BASH BASHOPTS BASH_ALIASES BASH_ARGC BASH_ARGV BASH_ARGV0 BASH_CMDS BASH_LINENO BASH_LOADABLES_PATH BASH_SOURCE BASH_VERSINFO BASH_VERSION>\n'
head  exit=0  stderr=b''  stdout=b'<BASH BASHOPTS BASHPID BASH_ALIASES BASH_ARGC BASH_ARGV BASH_ARGV0 BASH_CMDS BASH_COMMAND BASH_LINENO BASH_LOADABLES_PATH BASH_MONOSECONDS BASH_SOURCE BASH_SUBSHELL BASH_VERSINFO BASH_VERSION>\n'
```

**[04](verify-pr5588/04-scalar.sh) · Two narrow prefixes in a scalar assignment**

```text
main  exit=0  stderr=b''  stdout=b'()-()\n'
head  exit=0  stderr=b''  stdout=b'(BASHPID)-(BASH_MONOSECONDS)\n'
```

**[17](verify-pr5588/17-readable.sh) · Direct reads followed by an explicit prefix assertion**

```text
main  exit=1  stderr=b'missing from prefix lists\n'  stdout=b'both readable\n'
head  exit=0  stderr=b''  stdout=b'both readable\n'
```

### Joining, splitting and array elements

**[03](verify-pr5588/03-star-ifs.sh) · Quoted `*` with `IFS=:` and names on both sides of the dynamic pair**

```text
main  exit=0  stderr=b''  stdout=b'[EPOCHA:EPOCHZ]\n'
head  exit=0  stderr=b''  stdout=b'[EPOCHA:EPOCHREALTIME:EPOCHSECONDS:EPOCHZ]\n'
```

**[05](verify-pr5588/05-compound.sh) · Quoted `@` inside an array with sentinel elements**

```text
main  exit=0  stderr=b''  stdout=b'2\n<start>\n<end>\n'
head  exit=0  stderr=b''  stdout=b'4\n<start>\n<EPOCHREALTIME>\n<EPOCHSECONDS>\n<end>\n'
```

**[06](verify-pr5588/06-glued.sh) · Quoted `@` glued to both ends of an array word**

```text
main  exit=0  stderr=b''  stdout=b'1\n<prepost>\n'
head  exit=0  stderr=b''  stdout=b'2\n<preEPOCHREALTIME>\n<EPOCHSECONDSpost>\n'
```

**[07](verify-pr5588/07-array-star.sh) · Quoted `*` in an array with `IFS=,`**

```text
main  exit=0  stderr=b''  stdout=b'1\n<>\n'
head  exit=0  stderr=b''  stdout=b'1\n<EPOCHREALTIME,EPOCHSECONDS>\n'
```

**[08](verify-pr5588/08-unquoted-at.sh) · Unquoted `@` with an ordinary `RANDOM_Z` sibling and `SRANDOM`**

```text
main  exit=0  stderr=b''  stdout=b'1\n<RANDOM_Z>\n'
head  exit=0  stderr=b''  stdout=b'3\n<RANDOM>\n<RANDOM_Z>\n<SRANDOM>\n'
```

**[13](verify-pr5588/13-empty-ifs.sh) · Empty `IFS` with both quoted forms**

```text
main  exit=0  stderr=b''  stdout=b'star=[]\nat=[]\n'
head  exit=0  stderr=b''  stdout=b'star=[EPOCHREALTIMEEPOCHSECONDS]\nat=[EPOCHREALTIME]\nat=[EPOCHSECONDS]\n'
```

**[22](verify-pr5588/22-glued-argv.sh) · Quoted `@` glued to a command argument with `IFS=:`**

```text
main  exit=0  stderr=b''  stdout=b'<prepost>\n'
head  exit=0  stderr=b''  stdout=b'<preEPOCHREALTIME:EPOCHSECONDSpost>\n'
GNU   exit=0  stderr=b''  stdout=b'<preEPOCHREALTIME>\n<EPOCHSECONDSpost>\n'
```

### Dynamic names, scope and lifetime

**[09](verify-pr5588/09-scalars.sh) · `SECONDS`, `LINENO`, `HISTCMD` and `GROUPS`**

```text
main  exit=0  stderr=b''  stdout=b'///\n'
head  exit=0  stderr=b''  stdout=b'SECONDS/LINENO/HISTCMD/GROUPS\n'
```

**[10](verify-pr5588/10-pipeline.sh) · Live `PIPESTATUS` alongside the actual pipeline statuses**

```text
main  exit=0  stderr=b''  stdout=b' [1 0]\n'
head  exit=0  stderr=b''  stdout=b'PIPESTATUS [1 0]\n'
```

**[11](verify-pr5588/11-unset.sh) · Unset one `EPOCH` name and rebind it**

```text
main  exit=0  stderr=b''  stdout=b'before=[]\nunset=[]\nbound=[EPOCHREALTIME]\n'
head  exit=0  stderr=b''  stdout=b'before=[EPOCHREALTIME EPOCHSECONDS]\nunset=[EPOCHSECONDS]\nbound=[EPOCHREALTIME EPOCHSECONDS]\n'
```

**[12](verify-pr5588/12-materialized.sh) · Seed, unset and reassign `SECONDS` and `RANDOM`**

```text
main  exit=0  stderr=b''  stdout=b'set=[][]\nunset=[][]\nplain=[SECONDS][RANDOM]\n'
head  exit=0  stderr=b''  stdout=b'set=[SECONDS][RANDOM]\nunset=[][]\nplain=[SECONDS][RANDOM]\n'
```

**[14](verify-pr5588/14-local.sh) · Local `RANDOM` before and after assignment, then the outer name**

```text
main  exit=0  stderr=b''  stdout=b'local=[]\nassigned=[RANDOM]\nouter=[]\n'
head  exit=0  stderr=b''  stdout=b'local=[RANDOM]\nassigned=[RANDOM]\nouter=[RANDOM]\n'
```

**[15](verify-pr5588/15-subprocess.sh) · Subshell-only `unset BASHPID`**

```text
main  exit=0  stderr=b''  stdout=b'sub=[]\nouter=[]\n'
head  exit=0  stderr=b''  stdout=b'sub=[]\nouter=[BASHPID]\n'
```

**[16](verify-pr5588/16-pipe-lifetime.sh) · `PIPESTATUS` at startup, after one command and after `unset`**

```text
main  exit=0  stderr=b''  stdout=b'first=[]\nnext=[]\nagain=[]\n'
head  exit=0  stderr=b''  stdout=b'first=[]\nnext=[PIPESTATUS]\nagain=[PIPESTATUS]\n'
```

**[18](verify-pr5588/18-pipe-scalar.sh) · Scalar `PIPESTATUS=41` on the first command**

```text
main  exit=0  stderr=b''  stdout=b'scalar=[PIPESTATUS] value=41\n'
head  exit=0  stderr=b''  stdout=b'scalar=[PIPESTATUS] value=41\n'
```

**[20](verify-pr5588/20-unset-all.sh) · Unset all dynamic names added by the loop**

```text
main  exit=0  stderr=b''  stdout=b'bash=[][][][]\nrest=[][][][][][][]\n'
head  exit=0  stderr=b''  stdout=b'bash=[][][][]\nrest=[][][][][][][]\n'
```

**[21](verify-pr5588/21-random-state.sh) · Seeded `RANDOM` sequence before and after listing**

```text
main  exit=0  stderr=b''  stdout=b'same draw []\n'
head  exit=0  stderr=b''  stdout=b'same draw [RANDOM]\n'
```

**[23](verify-pr5588/23-declare.sh) · Declaration without a value, then an empty assignment**

```text
main  exit=0  stderr=b''  stdout=b'declared=[]\nempty=[EPOCHSECONDS]\n'
head  exit=0  stderr=b''  stdout=b'declared=[]\nempty=[EPOCHSECONDS]\n'
```

**[24](verify-pr5588/24-first-command.sh) · First command from the PR test at line 89**

```text
main  exit=0  stderr=b''  stdout=b'||||||\n'
head  exit=0  stderr=b''  stdout=b'EPOCHREALTIME EPOCHSECONDS|RANDOM|SRANDOM|SECONDS|LINENO|GROUPS|\n'
GNU   exit=0  stderr=b''  stdout=b'EPOCHREALTIME EPOCHSECONDS|RANDOM|SRANDOM|SECONDS|LINENO|GROUPS|\n'
```

**[25](verify-pr5588/25-after-noop.sh) · The same command after running the no-op `:`**

```text
main  exit=0  stderr=b''  stdout=b'||||||\n'
head  exit=0  stderr=b''  stdout=b'EPOCHREALTIME EPOCHSECONDS|RANDOM|SRANDOM|SECONDS|LINENO|GROUPS|PIPESTATUS\n'
GNU   exit=0  stderr=b''  stdout=b'EPOCHREALTIME EPOCHSECONDS|RANDOM|SRANDOM|SECONDS|LINENO|GROUPS|PIPESTATUS\n'
```

**[26](verify-pr5588/26-hist-at.sh) · The later `HIST@` check from the failing test, run independently**

```text
main  exit=0  stderr=b''  stdout=b'\n'
head  exit=0  stderr=b''  stdout=b'HISTCMD\n'
```

### Neighboring cases

**[n1](verify-pr5588/n1-ordinary.sh) · Ordinary names, byte order and case sensitivity**

```text
main  exit=0  stderr=b''  stdout=b'star=[ZV_1 ZV_A ZV_a]\nat=[ZV_1]\nat=[ZV_A]\nat=[ZV_a]\n'
head  exit=0  stderr=b''  stdout=b'star=[ZV_1 ZV_A ZV_a]\nat=[ZV_1]\nat=[ZV_A]\nat=[ZV_a]\n'
```

**[n2](verify-pr5588/n2-no-match.sh) · No matches under `set -u`, argument counts for `@` and `*`**

```text
main  exit=0  stderr=b''  stdout=b'at=0\nstar=1 []\n'
head  exit=0  stderr=b''  stdout=b'at=0\nstar=1 []\n'
```

**[n3](verify-pr5588/n3-keys.sh) · Sparse array indices instead of names**

```text
main  exit=0  stderr=b''  stdout=b'keys=[2:9]\nkey=[2]\nkey=[9]\n'
head  exit=0  stderr=b''  stdout=b'keys=[2:9]\nkey=[2]\nkey=[9]\n'
```

**[n4](verify-pr5588/n4-indirect.sh) · Scalar indirection to a value containing a space**

```text
main  exit=0  stderr=b''  stdout=b'[kept space]\n'
head  exit=0  stderr=b''  stdout=b'[kept space]\n'
```

**[n5](verify-pr5588/n5-invalid-env.sh) · Invalid inherited names beside a valid name**

```text
main  exit=0  stderr=b''  stdout=b'<ZENV_ok>\n'
head  exit=0  stderr=b''  stdout=b'<ZENV_ok>\n'
```

**[n6](verify-pr5588/n6-import.sh) · Imported `SECONDS`, `GROUPS` and scalar `PIPESTATUS`**

```text
main  exit=0  stderr=b''  stdout=b'names=[SECONDS][GROUPS][PIPESTATUS]\n'
head  exit=0  stderr=b''  stdout=b'names=[SECONDS][GROUPS][PIPESTATUS]\n'
```

**[n7](verify-pr5588/n7-glued-ordinary.sh) · Ordinary-name control for the glued argument in 22**

```text
main  exit=0  stderr=b''  stdout=b'<preTESTPRE_REALTIME:TESTPRE_SECONDSpost>\n'
head  exit=0  stderr=b''  stdout=b'<preTESTPRE_REALTIME:TESTPRE_SECONDSpost>\n'
GNU   exit=0  stderr=b''  stdout=b'<preTESTPRE_REALTIME>\n<TESTPRE_SECONDSpost>\n'
```

## Reproduction

Use a shell with exit-on-error disabled because the diffs and failing tests return nonzero. Start in this report checkout with the pinned submodule populated and Cargo dependencies cached. Use empty paths for the two worktrees. Keep the PR test overlay confined to the disposable main worktree.

```sh
repo=$PWD
runner="$repo/cloud-reports/verify-pr5588/run.py"
work=$(mktemp -d)
base=305f14c0d43e6380fdd6825da6b3515f0367f0a2
pr=bf205bbb0c723d1a9577b6410d67585c367e3b22
git fetch origin pull/5588/head
git worktree add --detach "$work/main" "$base"
git worktree add --detach "$work/head" "$pr"
export LC_ALL=C.UTF-8
unset BASH_ENV WINUXSH_ROOT

for rev in main head
do
    (
        cd "$work/$rev" || exit 1
        timeout 480 cargo build --locked --offline --bin rubash &&
        target/debug/rubash --version &&
        python3 "$runner" target/debug/rubash > "$work/$rev.tsv"
    ) || exit 1
done

mkdir "$work/gnu"
(
    cd "$work/gnu" &&
    "$repo/third_party/bash/configure" --without-bash-malloc --disable-nls &&
    make -j3 &&
    ./bash --version &&
    python3 "$runner" ./bash > "$work/gnu.tsv"
)
diff -u "$work/main.tsv" "$work/head.tsv"
diff -u "$work/gnu.tsv" "$work/head.tsv"
```

In the same shell, run the two disjoint groups of tests and the separate regression filter. The source trees stay at the pinned revisions.

```sh
matrix=multi_session_isolation::multi_session_isolation_matrix
run_expand() {
    timeout 480 cargo test --locked --offline --test compat_expand -- --test-threads=1 --skip "$matrix"
    timeout 2700 cargo test --locked --offline --test compat_expand -- --test-threads=1 --exact "$matrix"
}
run_new() {
    timeout 480 cargo test --locked --offline --test compat_expand -- --test-threads=1 prefix_dynamic_names_regressions
}
(
    cd "$work/main" || exit 1
    run_expand
    set -- tests/compat_expand.rs tests/compat_expand/prefix_dynamic_names_regressions.rs
    git restore --source="$pr" --staged --worktree -- "$@" || exit 1
    git diff --exit-code "$pr" -- tests
    git diff HEAD --stat
    run_new
    run_expand
    git restore --source=HEAD --staged --worktree -- "$@"
)
(
    cd "$work/head" || exit 1
    run_new
    run_expand
    timeout 180 cargo fmt --check
    CARGO_TARGET_DIR="$PWD/target-check" RUSTFLAGS="-D warnings" \
        timeout 480 cargo check --locked --offline --lib --bins
)
```
