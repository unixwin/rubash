# C92 · Expansion core

Base `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The shipping version remains 5.3.20.

All nine probes match GNU Bash 5.4-devel byte for byte on `codex/c92-b54-expansion-core`. Six required changes. B02, B03 and B07 matched before any edits and received no implementation changes. No items were blocked.

The completed Bash comparison had the same 227 differing lines in the same 14 suites on both builds. The Rust comparison found no branch-only failures after repeating two intermittent process-substitution tests on both builds.

## Acceptance results

I ran all nine scripts first on the unmodified main build, then repeated them on the branch. Each ran as a fresh process with `--noprofile --norc -c "$script" p`, empty stdin, an isolated working directory as `HOME` and only `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and `TERM=dumb` alongside it. Each array records stdout, stderr and exit status in order. I compared both streams separately without trimming.

```text
Probe  Verdict          Build   [stdout,stderr,exit]
F04    implemented      main    ["","p: line 1: shopt: kvpair_split: invalid shell option name\n",1]
                        branch  ["","",0]
B01    implemented      main    ["k v=\nk v=\n","",0]
                        branch  ["k=v\nk v=\n","",0]
B02    already-aligned  main    ["v\n","",0]
                        branch  ["v\n","",0]
B03    already-aligned  main    ["","p: line 1: \"\": bad array subscript\n",0]
                        branch  ["","p: line 1: \"\": bad array subscript\n",0]
B04    implemented      main    ["a:b|aa:bb|AA:BB\n","",0]
                        branch  ["a b|aa bb|AA BB\n","",0]
B05    implemented      main    ["<b><><c><b><><c>","",0]
                        branch  ["<b><c><b><c>","",0]
B06    implemented      main    ["<a><><b><a><><b>","",0]
                        branch  ["<a><b><a><b>","",0]
B07    already-aligned  main    ["<a><b>","",0]
                        branch  ["<a><b>","",0]
B08    implemented      main    ["B\nB\n","",0]
                        branch  ["Ay\nB\n","",0]
```

## Scope

- **F04 and B01** (`8a6554c91`). Named `shopt` operations use the option bitmap, with `kvpair_split` enabled initially. Unqualified option listings and `BASHOPTS` retain their 5.3.20 contents. For a single bare word, `append_assoc_value` uses field boundaries from expansion before pairing. Turning the switch off restores the unsplit key. Separately supplied operands and explicit subscripts keep their existing handling.
- **B04 through B06** (`af09aa425`). Scalar assignments of derived positional `@` values join with spaces for pattern removal, quoted slices and value transforms. This leaves `*`, attribute output and array-element assignments alone. The shared unquoted list splitter ends a group at a trailing nonblank first IFS character between data fields. Empty and delimiter-only elements and leading delimiters retain the junction rules tested by issue 1714.
- **B08** (`85db7d847`). For double-quoted default words, the decoder preserves the end of an unbraced parameter name at an inner quote using the existing lexer marker. An explicit compatibility level through 53 selects early stripping. Alternate and assignment operators and here-documents retain their prior handling. The global compatibility default is unchanged.

A control with `IFS=:` and `BASH_COMPAT=5.3` takes a different expansion path on both Rubash builds and still prints `Ay` for the B08 expression. GNU devel prints `B` in that combination. I left that unlisted combination at main's behavior.

## Source review

The vendored GNU Bash 5.3.20 tree is `9c465866`. Line numbers for devel refer to `fbf370326d`.

- F04 and B01. The 5.3 owners are `builtins/shopt.def:444 find_shopt`, `:461 toggle_shopts`, `arrayfunc.c:557 expand_compound_array_assignment`, `:630 assign_assoc_from_kvlist` and `:700 assign_compound_array_list`. Devel `2f7eb80c` registers the switch at `builtins/shopt.def:240`, sets the default at `config-top.h:234`, and selects the split list before pairing at `arrayfunc.c:651 assign_assoc_from_kvlist`.
- B04. In 5.3, see `subst.c:3030 string_list_pos_params`, `:5804 parameter_brace_remove_pattern`, `:8923 parameter_brace_transform` and `:9050 parameter_brace_substring`. Devel `4e705ed5` and `8085ee13` propagate assignment context. At `subst.c:3231 string_list_pos_params` the assignment branch for `@` takes precedence over quoting.
- B05 and B06. See 5.3 `subst.c:2957 string_list_dollar_at`, `:12377 word_split` and `:12397 word_list_split`. Devel `2d4ba0c6` uses `subst.c:3131 string_list_dollar_atstar` for unquoted lists under a nonblank separator, including `arrayfunc.c:1522 array_value_internal`.
- B08. The 5.3 path is `subst.c:7966 parameter_brace_expand_rhs` to `:852 string_extract_double_quoted` with `SX_STRIPDQ`, plus `variables.c:6460 sv_shcompat`. Devel `edeabcfb` selects `SX_SKIPDQ` above level 53 at `subst.c:8299 parameter_brace_expand_rhs`. The quotes survive `:859 string_extract_double_quoted` until `:11626 expand_word_internal` expands the RHS.

## Oracle checks

WSL was unavailable in this Linux workspace. I built GNU Bash 5.3.20 from the vendored sources and 5.4.0(1)-devel from `fbf370326daee095c7564cd4dca5150e0fb4b08c` in separate build directories. Both reproduced all nine tuples in their respective T73 columns with the command above. The 5.3.20 tuples equal main except for B02, B03 and B07.

I also passed the probes as script files. Here are the raw GNU 5.3.20 results in that mode. Rubash file-mode output agreed with its respective command-mode results except that diagnostics used the script path in place of `p`.

```text
F04 ["","/workspace/rubash/target/issue-suites/results/c92/F04.sh: line 1: shopt: kvpair_split: invalid shell option name\n",1]
B01 ["k v=\nk v=\n","",0]
B02 ["\n","",0]
B03 ["","/workspace/rubash/target/issue-suites/results/c92/B03.sh: line 1: \"$k\": bad array subscript\n",0]
B04 ["a:b|aa:bb|AA:BB\n","",0]
B05 ["<b><><c><b><><c>","",0]
B06 ["<a><><b><a><><b>","",0]
B07 ["<a,b>","",0]
B08 ["B\nB\n","",0]
```

## GNU Bash 5.3.20 regression suites

I ran `scripts/true-baseline.sh` on the two saved debug builds, first with 19 affected suites and also with the full 83-suite list. Each run passed the helper parity gate (26 cases). Temporary Linux copies of the harness used the native Bash build, local paths and an isolated output directory. I compiled the Unix branch of the temporary `zecho.rs` helper with its byte buffer declared mutable. No tracked harness or fixture changed.

**Retries.** The 40-second limit expired in `ifs-posix` (status 124, missing the one-line summary) on both branch passes. I reran this suite sequentially on both builds with a 150-second limit. Both returned 0, with empty stderr and identical stdout to GNU, `# tests 6856 passed 6856 failed 0`. Counts below use this completed run.

The full branch run also timed out in `read` (124, 42 differing lines). In `nameref`, GNU alone omitted `declare -r RO_PID` at `nameref11.sub:52` (a coprocess). Both Rubash builds printed the line, as did GNU in both affected-suite runs. This added one raw difference to `nameref` with no change in Rubash output. With the same 150-second limit, both builds completed `read` and `nameref` with 2 and 0 differences respectively. The first full ledgers totaled 227 lines on main and 269 on the branch, including these timeouts and the GNU variation.

**Affected failure sets.** Main and branch both differed from 5.3.20 in `more-exp` (12 lines), `new-exp` (8) and `posixexp` (3). All 19 Rubash outputs, stderr streams and exit codes agreed between builds on completed runs. The 16 suites with zero stdout differences were `array`, `assoc`, `exp`, `ifs`, `ifs-posix`, `nameref`, `nquote`, `nquote1`, `nquote2`, `nquote3`, `nquote4`, `nquote5`, `posixexp2`, `quotearray`, `rhs-exp`, `shopt`.

**Full failure sets.** Both builds had differences in the same 14 of 83 suites. The ledger counts added and removed stdout lines against GNU. Exit codes agreed with GNU across the completed suites. The harness classified the eight `arith-for` lines as environment-related by its filename heuristic. The filesystem cause is unconfirmed. I also compared the two Rubash builds directly. The only other output variations in the original 83-suite runs were the staging paths and process group IDs.

| Suite | Main | Branch |
| --- | ---: | ---: |
| `arith-for` | 8 | 8 |
| `builtins` | 108 | 108 |
| `glob` | 20 | 20 |
| `intl` | 4 | 4 |
| `invocation` | 22 | 22 |
| `more-exp` | 12 | 12 |
| `new-exp` | 8 | 8 |
| `posixexp` | 3 | 3 |
| `posixpipe` | 2 | 2 |
| `read` | 2 | 2 |
| `tilde` | 6 | 6 |
| `trap` | 7 | 7 |
| `type` | 9 | 9 |
| `varenv` | 16 | 16 |
| **Total** | **227** | **227** |

## Rust regression tests

I used Rust 1.101.0, `cargo build --locked --bin rubash` and bounded `cargo test --locked` runs with `--test-threads=1` and debug information disabled on both revisions. All four new tests in `tests/compat_expand/c92_expansion_core.rs` passed. The repository rustfmt gate passed for 39 targets.

The table gives the initial Cargo results. The branch `compat_expand` run reached its 540-second bound during the isolation matrix. I ran that test separately and repeated the rest of `compat_expand` with the same one-test exclusion on both revisions. The table counts each test once. Counts are **passed / failed / ignored**. The four new cases appear only on the branch. The failure-name comparison below includes the repeat runs.

| Target | Main | Branch |
| --- | ---: | ---: |
| `audit_regressions` (filtered) | 11 / 0 / 0 | 11 / 0 / 0 |
| `cli_tests` (filtered) | 40 / 0 / 1 | 40 / 0 / 1 |
| `compat_builtins` | 359 / 0 / 0 | 359 / 0 / 0 |
| `compat_expand` | 627 / 32 / 0 | 632 / 31 / 0 |
| `executor_tests` | 1506 / 55 / 36 | 1504 / 57 / 36 |
| `gnu_deferred_arrays` | 5 / 0 / 0 | 5 / 0 / 0 |
| `gnu_subscript_order` | 4 / 0 / 0 | 4 / 0 / 0 |
| `heredoc_positional_at` | 21 / 0 / 0 | 21 / 0 / 0 |
| `issues_1000_1299` (filtered) | 150 / 17 / 0 | 150 / 17 / 0 |
| `issues_1500_1699` (filtered) | 61 / 0 / 0 | 61 / 0 / 0 |
| `issues_3000_3199` (filtered) | 117 / 0 / 0 | 117 / 0 / 0 |
| `lexer_tests` | 90 / 0 / 0 | 90 / 0 / 0 |
| `--lib` | 1715 / 0 / 4 | 1715 / 0 / 4 |
| `parser_tests` | 313 / 3 / 0 | 313 / 3 / 0 |
| `plain_quoted_concat` | 3 / 0 / 0 | 3 / 0 / 0 |

The filtered targets used these test-name substrings. The remaining Cargo targets ran in full.

| Target | Filters |
| --- | --- |
| `audit_regressions` | `audit_b1_ audit_b4_` |
| `cli_tests` | `assoc shopt ifs_ positional_ quoted_default` |
| `issues_1000_1299` | `issue636 issue861 assoc shopt ifs_ quoted_default` |
| `issues_1500_1699` | `issue1714 issue1715 issue1993 assoc shopt ifs_ quoted_default` |
| `issues_3000_3199` | `issue3500 issue3102 assoc shopt ifs_ quoted_default` |

As separate controls, I compiled the unchanged issue 432 and 3517 modules with `rustc --test` against each saved executable. All 13 quoted compound default tests and all five shell-option import/export tests passed on both builds. Three import/export cases also appear in the filtered Cargo run.

### Repeated tests and failure sets

The initial main run had 107 failing names. The first branch executor run added the following two names, both in `command_chaining::part_080`. Each test reads files produced by an asynchronous process substitution. On failure a file was missing or empty. I rebuilt the unchanged base from `git archive` and alternated 12 focused runs on each build.

| Test | Main failures / 12 | Branch failures / 12 |
| --- | ---: | ---: |
| `test_embedded_input_process_substitution_rewrites_external_argument` | 2 | 2 |
| `test_multiple_embedded_input_process_substitutions_rewrite_one_word` | 2 | 0 |

Both failed intermittently on main. Both passed on the full executor reruns. The branch rerun had exactly the original 55 main failures. A full run in the separate main checkout had those 55 plus `command_chaining::part_025::test_pushd_accepts_existing_relative_directory`. That test lowercases the expected mixed-case temporary path. It passed on both builds from the same lowercase workspace path. No test or expected result was changed to handle these differences.

The expansion comparison excluding the isolation matrix had the same 31 failing names on both revisions. The main matrix failed its G-01 throughput threshold with zero mismatches in 540 file comparisons. The branch matrix passed on its separate run, also with zero mismatches in 540 comparisons.

**Comparison by name.** Each row compares distinct failing test names. The second row uses the full executor results from the original workspace. The third also includes both sets of focused repeats. The scratch-path failure is recorded separately above.

| Comparison | Main | Branch | Branch only |
| --- | ---: | ---: | ---: |
| Initial results in the table | 107 | 108 | 2 |
| With the full branch executor rerun | 107 | 106 | 0 |
| Including intermittent failures from all comparable runs | 109 | 108 | 0 |

### Exact failing names

The 106 names below failed on both builds. All other targets in the table had empty failure sets. The following differences complete the two sets.

- **Main** also failed `compat_expand` → `multi_session_isolation::multi_session_isolation_matrix`. The two process-substitution tests above failed only on focused repeats of main.
- **Branch** also failed the two process-substitution tests on its first executor run. Its full rerun had exactly the shared names below.

#### `compat_expand` (31)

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

#### `executor_tests` (55)

```text
command_chaining::part_009::test_funcname_assignment_does_not_change_stack
command_chaining::part_009::test_groups_assignment_does_not_override_dynamic_array
command_chaining::part_009::test_groups_at_expands_as_dynamic_array_words
command_chaining::part_009::test_groups_expands_as_dynamic_array
command_chaining::part_019::test_export_assignment_rejects_readonly_variable
command_chaining::part_020::test_export_redirects_stderr
command_chaining::part_021::test_export_appends_stderr
command_chaining::part_021::test_pwd_appends_output
command_chaining::part_021::test_pwd_appends_stderr
command_chaining::part_021::test_pwd_redirects_output
command_chaining::part_021::test_pwd_redirects_stderr
command_chaining::part_022::test_hash_p_without_name_prints_table
command_chaining::part_024::test_parameter_replacement_matches_literal_backslashes
command_chaining::part_025::test_dirstack_expands_as_dynamic_array
command_chaining::part_025::test_popd_double_dash_ignores_following_stack_index
command_chaining::part_025::test_popd_n_removes_next_directory_without_cd
command_chaining::part_025::test_pushd_n_accepts_double_dash_before_directory
command_chaining::part_026::test_ulimit_appends_output
command_chaining::part_026::test_ulimit_redirects_output
command_chaining::part_028::test_set_appends_output
command_chaining::part_028::test_set_redirects_output
command_chaining::part_042::test_compgen_command_action_uses_prefix_suffix_and_filter
command_chaining::part_042::test_compgen_command_flag_combines_shell_and_path_commands
command_chaining::part_042::test_compgen_file_flag_outputs_file_and_directory_matches
command_chaining::part_042::test_compgen_group_action_filters_group_variables
command_chaining::part_042::test_compgen_group_flag_uses_prefix_suffix_and_filter
command_chaining::part_042::test_compgen_hostname_action_filters_host_variables
command_chaining::part_042::test_compgen_hostname_action_uses_prefix_suffix_and_filter
command_chaining::part_042::test_compgen_service_action_filters_service_variables
command_chaining::part_042::test_compgen_service_flag_uses_prefix_suffix_and_filter
command_chaining::part_042::test_compgen_user_action_filters_user_variables
command_chaining::part_042::test_compgen_user_flag_uses_prefix_suffix_and_filter
command_chaining::part_043::test_path_tool_fast_paths_handle_simple_operands_without_external
command_chaining::part_043::test_path_tool_option_calls_fall_back_to_external_commands
command_chaining::part_044::test_type_a_reports_builtin_and_path_matches
command_chaining::part_044::test_type_ap_reports_only_path_matches
command_chaining::part_045::test_type_long_all_option_reports_all_matches
command_chaining::part_047::test_cat_reads_shell_style_file_path
command_chaining::part_047::test_output_process_substitution_redirect_feeds_command_stdin
command_chaining::part_047::test_stderr_process_substitution_redirect_feeds_command_stdin
command_chaining::part_048::test_read_invalid_array_name_falls_back_to_scalar_names
command_chaining::part_048::test_read_invalid_options_fail_with_status_two
command_chaining::part_053::test_export_f_marks_function_for_declare_export_listing
command_chaining::part_054::test_declare_plus_fx_clears_exported_function_attribute
command_chaining::part_058::test_shift_too_many_arguments_fails_without_changing_positional_params
command_chaining::part_061::test_default_ifs_is_set_for_parameter_plus_expansion
command_chaining::part_066::test_indirect_array_pattern_removes_prefixes_and_suffixes
command_chaining::part_066::test_indirect_groups_array_reference_expands_dynamic_values
command_chaining::part_066::test_parameter_prompt_transform_expands_terminal_basename_escape
command_chaining::part_066::test_parameter_prompt_transform_expands_version_escapes
command_chaining::part_072::test_extglob_syntax_requires_extglob_option_for_simple_commands
command_chaining::part_078::test_alias_introduced_then_starts_body
command_chaining::part_080::test_embedded_assignment_input_process_substitution_keeps_surrounding_text
command_chaining::part_080::test_function_body_can_be_time_command
command_chaining::part_080::test_read_u_reports_bad_fd_for_unopened_or_closed_fd
```

#### `issues_1000_1299` (17)

```text
issue636_atstar_compound::append_at_rejected
issue636_atstar_compound::append_star_pluseq_rejected
issue636_atstar_compound::declare_route_message_fixed_status_with_635
issue636_atstar_compound::quoted_and_indirect_spellings_rejected
issue636_atstar_compound::reset_form_rejected
issue636_atstar_compound::single_element_route_untouched
issue860_assoc_empty_key_regressions::arith_empty_span_read_bare_name_once
issue860_assoc_empty_key_regressions::arith_empty_span_write_rejected
issue860_assoc_empty_key_regressions::arith_empty_sq_write_rejected
issue860_assoc_empty_key_regressions::arith_empty_token_read_twice_law
issue860_assoc_empty_key_regressions::arith_empty_token_write_invalid_identifier
issue860_assoc_empty_key_regressions::arith_multi_span_token_text_preserved
issue860_assoc_empty_key_regressions::arith_plus_eq_empty_param_no_store
issue860_assoc_empty_key_regressions::arith_plus_eq_empty_span_two_diags_no_store
issue860_assoc_empty_key_regressions::let_empty_param_write_invalid_identifier
issue860_assoc_empty_key_regressions::let_empty_sq_write_rejected
issue860_assoc_empty_key_regressions::plain_empty_span_write_rejected
```

#### `parser_tests` (3)

```text
coproc_tests::test_coproc_time_word_before_function_parens_is_simple_word
coproc_tests::test_named_coproc_parses_function_body
function_tests::test_function_body_can_be_time_command
```
