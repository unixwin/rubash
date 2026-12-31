# C94 · Current-shell substitution and option state

The baseline is unmodified `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The only 5.4 targets here are the supplied T73 observations at `fbf370326d`. GNU Bash 5.3.20 remains the reference elsewhere.

All three probes match the supplied 5.4-devel results byte for byte on `codex/c94-b54-curshell-subst`. Rubash commits `d6dc3f936` and `3fb162a02` implement F01 and B49. B51 already matched on main. The matched regression runs added no failing test names.

## Probe results

I ran the printed script strings literally. B49 and B51 start the substitution with a space. B51 appears as a single semicolon-separated line in the supplied block. Each row used a fresh `rubash --noprofile --norc -c "$script" p` with empty stdin and a new working directory as `HOME`. The other environment entries were `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC`, and `TERM=dumb`. Each JSON triple records stdout, stderr, and exit status. The comparison used the original bytes of the two streams separately.

```sh
printf '<%s>' "${; x=1; echo X; }" "$x"
PS4='${ set +x; }'; set -x; :; echo done
set -v; : "${ :; }"; [[ $SHELLOPTS == *verbose* ]]
```

| Probe | Verdict | Unmodified main | Branch | 5.4-devel target |
| --- | --- | --- | --- | --- |
| F01 | implemented | `["","p: line 1: ${; x=1; echo X; }: bad substitution\n",1]` | `["<X\n><1>","",0]` | `["<X\n><1>","",0]` |
| B49 | implemented | `["done\n",":\necho done\n",0]` | `["done\n",":\n",0]` | `["done\n",":\n",0]` |
| B51 | already-aligned | `["","",0]` | `["","",0]` | `["","",0]` |

I also checked the variations mentioned in the task note. With the semicolon opener, B49 and B51 both give the target triples on the branch. Splitting the printed B51 script into three lines causes `set -v` to echo the last two lines to stderr on both revisions. Both exit 0. The table uses the one-line script as printed.

## Source and scope

For the 5.3 reference I built the pinned `third_party/bash` at `9c465866` on Linux. WSL was unavailable. Separate script-file runs named `p` under GNU Bash 5.3.20 reproduced the main triples above for F01 and B49 and `["","",1]` for B51. Rubash's script-file runs matched its `-c` results. The 5.4 expectations come from the supplied ledger.

- **F01** (`8ea1a222`). In 5.3, `parser.h:85 FUNSUB_CHAR`, `parse.y:5305 read_token_word` and `parse.y:4451 parse_comsub` classify the opener. `subst.c:10464 param_expand` dispatches to `subst.c:6925 function_substitute`, which captures stdout or reads local `REPLY`. `subst.c:6682 read_comsub` strips trailing newlines at line 6775. Rubash now classifies the opener in `lexer::classification`. Both expansion paths use `command_substitution::funsub_capture` and skip trimming only for `${;`. The mutable path still executes the body in the current shell.
- **B49** (`19133527`). `print_cmd.c:445 indirection_level_string` temporarily disables tracing around `parse.y:6265 decode_prompt_string` and re-enables it if previously set. The 5.4 result requires the explicit change through `flags.c:226 change_flag` to outlive that suppression. Rubash’s read-only PS4 expansion runs the body in a clone. `Executor::function_substitute` now carries the xtrace option between current-shell bodies. `Executor::xtrace_prefix` applies the final setting through the normal option setter after rendering. Ordinary `$(...)` changes stay local and the in-progress trace still prints.
- **B51** (`2d4ba0c6`) was already aligned. Rubash retained `verbose` in `SHELLOPTS`. No B51 code changed.

## Regression checks

The Rust failure sets are identical in the matched runs. There were 37 consistent failures and one variable timing failure. The four new `compat_expand::current_shell_substitution` tests passed. They check the F01 and B49 examples, trailing newlines alongside the older forms, and the isolation of `$(set +x)` in PS4. An additional 32 script-file controls for substitution and prompt behavior matched main byte for byte.

| Rust target or group | Main passed / failed / ignored | Branch passed / failed / ignored |
| --- | --- | --- |
| Library filters | 282 / 0 / 0 | 282 / 0 / 0 |
| lexer_tests | 90 / 0 / 0 | 90 / 0 / 0 |
| parser_tests | 313 / 3 / 0 | 313 / 3 / 0 |
| compat_expand | 627 / 32 / 0 | 631 / 32 / 0 |
| executor_tests | 86 / 2 / 2 | 86 / 2 / 2 |
| cli_tests | 53 / 0 / 0 | 53 / 0 / 0 |
| compat_builtins | 29 / 0 / 0 | 29 / 0 / 0 |
| regression | 22 / 0 / 0 | 22 / 0 / 0 |
| Redirection xtrace checks | 2 / 0 / 0 | 2 / 0 / 0 |
| Seven `issues_*` targets | 1177 / 1 / 0 | 1177 / 1 / 0 |
| **Total** | 2681 / 38 / 2 | 2685 / 38 / 2 |

I ran the Cargo targets on Linux with `cargo test --locked` and time limits. The lexer, parser and expansion integration targets ran in full. The combined expansion run on main reached its 180-second bound during `multi_session_isolation::multi_session_isolation_matrix`. Both totals use separate runs for that test (900-second bound with the matching Rubash binary) and for the rest of the target.

### Isolation timing

The first completed run of `multi_session_isolation::multi_session_isolation_matrix` on main passed, which gives 2,682 passed, 37 failed and 2 ignored across the selected tests when using that result. Two branch runs that overlapped other work failed timing assertions. I then ran the saved branch and unmodified main binaries separately, with all other builds and suites finished. Both failed only the two-session throughput check in this test. Those two standalone runs count toward the totals above. Across all completed attempts, the set of test names that failed at least once is also identical on main and the branch.

The test requires concurrent time to be at most 85% of serial time for both session counts. All four runs below matched 540 of 540 file comparisons and all throughput outputs. The tests and thresholds were unchanged.

| Run | Two sessions, concurrent / serial | Four sessions, concurrent / serial | Result |
| --- | --- | --- | --- |
| Branch during compilation | 7.421 s / 7.525 s (98.6%) | 22.209 s / 15.103 s (147.1%) | Failed |
| Branch with other suites running at startup | 8.358 s / 9.531 s (87.7%) | 10.999 s / 20.946 s (52.5%) | Failed |
| Branch alone | 10.198 s / 8.537 s (119.5%) | 8.408 s / 19.114 s (44.0%) | Failed |
| Main alone | 10.135 s / 11.277 s (89.9%) | 8.316 s / 22.174 s (37.5%) | Failed |

### Test selection

The filtered runs used Rust test-name substrings, combined as alternatives.

- Library filters included `lexer:: parser:: expand:: command_subst command_subs comsub cmdsub curshell funsub current_shell current_env brace_subst xtrace ps4 prompt PS4 verbose shellopts set_shopt`.
- For `executor_tests`, `cli_tests`, `compat_builtins` and every top-level `tests/issues_*.rs` target I used `command_sub command_subst comsub cmdsub curshell funsub nofork current_shell current_env brace_subst brace_command xtrace ps4 PS4 prompt verbose shellopts set_shopt`.
- I compiled the unchanged `tests/compat_redir/redir_fast_lanes.rs` with `rustc --test --edition 2021`, pointing `CARGO_BIN_EXE_rubash` at each saved binary, and ran its two `xtrace` tests.
- For `regression` I used `funsub valsub nofork xtrace ps4 comsub command_subst cmdsub verbose shellopts prompt`.

### Rust failure sets on main and the branch

These 38 tests failed on both revisions, including the timing-sensitive isolation test above. The branch added no failing test names.

```text
compat_expand::multi_session_isolation::multi_session_isolation_matrix
compat_expand::oils_spec_arith_regressions::arith_double_subscript
compat_expand::oils_spec_arith_regressions::arith_dynamic_parsing
compat_expand::oils_spec_arith_regressions::arith_invalid_const_B_fresh
compat_expand::oils_spec_arith_regressions::arith_invalid_lvalue_array
compat_expand::oils_spec_arith_regressions::arith_invalid_lvalue_paren
compat_expand::oils_spec_arith_regressions::arith_invalid_lvalue_twice
compat_expand::oils_spec_arith_regressions::arith_no_float
compat_expand::oils_spec_arith_regressions::arith_nounset
compat_expand::oils_spec_arith_regressions::arith_quoted_const
compat_expand::oils_spec_arith_regressions::arith_str_elem_space
compat_expand::oils_spec_arith_regressions::arith_undef_elem_nounset
compat_expand::oils_spec_array_regressions::array_assign_in_cmd_position
compat_expand::oils_spec_array_regressions::array_len_index_transform
compat_expand::oils_spec_array_regressions::array_multi_subscript
compat_expand::oils_spec_array_regressions::array_neg_index_assign_err
compat_expand::oils_spec_array_regressions::array_negative_index
compat_expand::oils_spec_array_regressions::array_negative_sparse
compat_expand::oils_spec_array_regressions::array_set_elem_to_array
compat_expand::oils_spec_array_regressions::array_unset_neg_oob
compat_expand::oils_spec_bracket_shift_regressions::shift_invalid_arg
compat_expand::oils_spec_bracket_shift_regressions::test_a_eq_noninteger
compat_expand::oils_spec_bracket_shift_regressions::test_bracket_syntax_errors
compat_expand::oils_spec_bracket_shift_regressions::test_dash_ef
compat_expand::oils_spec_bracket_shift_regressions::test_extra_args
compat_expand::oils_spec_bracket_shift_regressions::test_looks_like_octal
compat_expand::oils_spec_bracket_shift_regressions::test_lparen_foo_runtime_error
compat_expand::oils_spec_bracket_shift_regressions::test_negative_octal_etc
compat_expand::oils_spec_bracket_shift_regressions::test_no_octal_in_bracket
compat_expand::oils_spec_bracket_shift_regressions::test_no_recursive_arith
compat_expand::oils_spec_bracket_shift_regressions::test_t_invalid
compat_expand::oils_spec_bracket_shift_regressions::test_unquoted_empty_var
executor_tests::command_chaining::part_066::test_parameter_prompt_transform_expands_terminal_basename_escape
executor_tests::command_chaining::part_066::test_parameter_prompt_transform_expands_version_escapes
issues_0001_0399::issue297_300_interactive_init_regressions::interactive_reader_echoes_expanded_default_prompt_at_eof
parser_tests::coproc_tests::test_coproc_time_word_before_function_parens_is_simple_word
parser_tests::coproc_tests::test_named_coproc_parses_function_body
parser_tests::function_tests::test_function_body_can_be_time_command
```

### GNU test results

| Comparison | Failure or difference set on main | Failure or difference set on branch |
| --- | --- | --- |
| Seven `run-*` scripts against shipped expectations | `run-comsub-posix` (exit 1) | `run-comsub-posix` (exit 1) |
| Five `.tests` scripts against GNU 5.3.20, stdout and exit status | Empty | Empty |
| Same five scripts, stderr differences from GNU | `comsub`, `comsub2`, `comsub-posix` | `comsub`, `comsub2`, `comsub-posix` |

- I ran `scripts/run-bash-upstream-tests.sh` with `run-comsub run-comsub2 run-comsub-eof run-comsub-posix run-set-x run-dbg-support run-dbg-support2`. An initial main run lacked `recho` and also failed `run-comsub` and `run-comsub2`. For the comparison above, both runs had GNU `recho` and `zecho` on `PATH`. The remaining failure concerns syntax diagnostics for `case` in `$()`. Its captured diff is byte-identical on both revisions.
- I ran `scripts/true-baseline.sh` on `comsub comsub2 comsub-eof comsub-posix set-x` with a 40-second limit per shell and suite. All five Rubash stdout, stderr and exit triples were identical between revisions. Both shells exited 0 in each suite. GNU wrote an extra broken-pipe diagnostic in `comsub` and `comsub2`. The `comsub-posix` stderr difference concerns the same syntax diagnostics.
- This Linux environment used a copy of the baseline script under `target/` pointing to the checkout, the vendored GNU build and a local copy of the test helpers. The Unix arm of `zecho.rs` required `let mut bytes` to compile. Only the temporary copy changed. The helper check succeeded in all 26 cases on both runs.

The workspace formatting check (`python3 scripts/check-rustfmt.py`) passed for all 39 targets. The separate `scripts/validate-semantic-map.sh` check exited 1 on both revisions with identical output (16 reports of missing paths).
