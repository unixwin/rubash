# C102 · Bash 5.4-devel diagnostics and quoting

**B42–B47 implemented. B48 already aligned and untouched.** All seven results match GNU Bash devel byte for byte in both invocation modes. The existing failure sets stayed the same.

I ran T73 first on an unmodified build of `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The branch `codex/c102-b54-wave2-diag-quoting` contains the loop changes in `2749cc39d` and `86f482fb3`, diagnostic and hash changes in `7e5c714cb`, and reusable output changes in `a5dba1070` and `eac5a07da`.

## Probe results

Each probe ran in a fresh process with `--noprofile --norc -c "$script" p`, empty stdin, isolated HOME and working directory, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC`, and `TERM=dumb`. The triples below are JSON `[stdout,stderr,exit]`. B42–B47 on main also match the GNU 5.3.20 capture. I repeated the comparisons with the scripts saved as files, including the resulting script paths in diagnostics.

**Escaping in the brief.** I used the actual GNU captures to resolve an extra layer of backslashes in the pasted Markdown. For B44–B47, a newline inside ANSI-C quotes prints as bytes `5c 6e` (literal backslash and letter n), encoded as `\\n` in JSON. For B48, one backslash per bracket reproduces both ledger captures. GNU 5.3.20 emits `"\u0001x\u0002 :\n"` and devel emits `"x :\n"`. With two literal backslashes per bracket both GNU builds emit `"\\[x\\] :\n"`.

### B42 · Implemented

In `src/executor/pwd_loop_builtins.rs`, `execute_loop_control` includes `select` in the out-of-loop `break` message. The existing `continue` diagnostic, POSIX suppression and success status are unchanged.

```text
break
main    ["","p: line 1: break: only meaningful in a `for', `while', or `until' loop\n",0]
branch  ["","p: line 1: break: only meaningful in a `for', `while', `until', or `select' loop\n",0]
```

### B43 · Implemented

In `src/executor/select_exec.rs`, `read_select_physical_line` and `read_select_line` distinguish EOF from a complete record and other read failures. At EOF, `execute_select_loop` writes the final newline to the same stderr stream as the menu. This includes an unterminated last record. REPLY, status, closed-fd and timeout behavior are preserved.

```text
select x in a; do :; done </dev/null
main    ["\n","1) a\n#? ",1]
branch  ["","1) a\n#? \n",1]
```

### B44 · Implemented

`src/builtins/quoting.rs::quote_multiline` delegates to the existing byte-aware `ansic_quote` for multiline strings. `src/executor/type_builtin_exec.rs::execute_type_with_io` uses it for lookup misses. In `src/executor/redirection/mod.rs`, `redirect_path_error` escapes the displayed operand while file operations and error classification still use the original name. `failing_open_redirect_index_with_prefix` recognizes the rendered spelling for diagnostic routing.

The following callers under `src/executor/` share that formatter.

| Files | Functions |
| --- | --- |
| `redirection/validate.rs`, `redirection/output_open/target.rs` | `reject_invalid_redirects`, `open_command_output_target` |
| `builtin_redirects/mod.rs`, `trap_exec/mod.rs` | `redirect_setup_open_error`, `set_fd_output_file` |
| `command_input_scope/{compound_output,heredoc,mod}.rs` | `open_compound_output_redirects_in`, `compound_stdin_open_failure`, `open_compound_numbered_input_redirects_in` |
| `shell_options/capture_io/redirect_probes.rs` | `output_fifo_validation_via_anchor`, `probe_output_redirect_file`, `probe_output_redirect_append_file` |
| `shell_options/{input_open,output_io}/mod.rs` | `open_input_redirect_impl`, `create_redirect_output_for`, `create_redirect_output_prepared_open_for` |

```text
type $'a\nb'; : < $'a\nb'
main    ["","p: line 1: type: a\nb: not found\np: line 1: a\nb: No such file or directory\n",1]
branch  ["","p: line 1: type: $'a\\nb': not found\np: line 1: $'a\\nb': No such file or directory\n",1]
```

### B45 · Implemented

`src/builtins/hash/mod.rs::execute_with_io_and_functions` applies `ansic_shouldquote` and `ansic_quote` to nonprinting `hash -t` targets at display time. The stored target and ordinary table listing stay unchanged.

```text
hash -p $'a\nb' z; hash -t z
main    ["a\nb\n","",0]
branch  ["$'a\\nb'\n","",0]
```

### B46 · Implemented

`src/builtins/alias.rs::print_alias`, `src/executor/type_describe.rs::write_reusable_alias` and `src/builtins/trap/mod.rs::{print_traps,shell_quote}` use the multiline helper for `alias`, `command -v` and `trap -p`. Both `describe_name_with_io` and `type_describe_all.rs::describe_name_all_with_io` use the alias writer. Single-line quoting, bare `trap` and `trap -P` keep their prior behavior.

```text
shopt -s expand_aliases; alias a=$'x\ny'; alias a; command -v a
trap $'x\ny' USR1; trap -p USR1
main    ["alias a='x\ny'\nalias a='x\ny'\ntrap -- 'x\ny' SIGUSR1\n","",0]
branch  ["alias a=$'x\\ny'\nalias a=$'x\\ny'\ntrap -- $'x\\ny' SIGUSR1\n","",0]
```

### B47 · Implemented

In `src/builtins/complete/options_parse/print_spec.rs`, `print_arg` and `print_compspec_line` escape multiline arguments and command names. Printed specs use `--` before option-like command operands. In `src/builtins/complete/registry.rs`, `Compspec::from_parsed` records whether the spec came from a special option. Thus `-D`, `-E` and `-I` retain their option syntax while literal commands of the same names print with `--`. I tested both forms individually, including a full listing. Registry key collisions between the two forms remain as on main.

```text
complete -W $'a\nb' -- -x; complete -p -- -x
main    ["complete -W 'a\nb' -x\n","",0]
branch  ["complete -W $'a\\nb' -- -x\n","",0]
```

### B48 · Already aligned

Main already omits Readline marker bytes from PS4. No changes to prompt code or tests.

```text
set -o emacs; PS4='\[x\] '; set -x; :
main    ["","x :\n",0]
branch  ["","x :\n",0]
```

## GNU sources

The source locations below refer to the vendored GNU Bash 5.3.20 at `9c465866`. I also checked the corresponding development changes in [bash-collection/bash at f7043f64](https://github.com/bash-collection/bash/tree/f7043f647e84a9642ff03d001062f47e53f631bb).

| Item | GNU contract on 5.3.20 | Development change |
| --- | --- | --- |
| B42 | `builtins/break.def:141 check_loop_level` | `8085ee13` adds select to the loop list |
| B43 | `execute_cmd.c:3426 select_query` (line 3468) | `c299f535` sends the trailing newline to the menu stream |
| B44 | `builtins/type.def:109 type_builtin`, `redir.c:135 redirection_error`, `general.c:1040 printable_filename` | `76037847` renders names for diagnostics |
| B45 | `builtins/hash.def:273 list_hashed_filename_targets` | `76037847` renders lookup targets |
| B46 | `builtins/alias.def:225 print_alias`, `builtins/type.def:211 describe_command`, `builtins/trap.def:287 showtrap` | `1cbe8c04` quotes nonprinting values |
| B47 | `builtins/complete.def:537 print_arg`, `builtins/complete.def:551 print_cmd_name` | `1cbe8c04` quotes arguments and guards option-like names |
| B48 | `parse.y:6265 decode_prompt_string` (line 6617) | `1e9f5e10` omits Readline markers in PS4 |

GNU `lib/sh/strtrans.c:341 ansic_shouldquote` and `lib/sh/strtrans.c:230 ansic_quote` define the character test and ANSI-C escapes.

For B47, GNU `builtins/complete.def:387 complete_builtin` (lines 417–424 and 480–485) distinguishes special specifications from literal operands before `print_cmd_name` formats them.

<details>
<summary>GNU script-file captures</summary>

GNU Bash 5.3.20

```text
B42 ["","/workspace/rubash/target/issue-suites/results/c102/B42.sh: line 1: break: only meaningful in a `for', `while', or `until' loop\n",0]
B43 ["\n","1) a\n#? ",1]
B44 ["","/workspace/rubash/target/issue-suites/results/c102/B44.sh: line 1: type: a\nb: not found\n/workspace/rubash/target/issue-suites/results/c102/B44.sh: line 1: a\nb: No such file or directory\n",1]
B45 ["a\nb\n","",0]
B46 ["alias a='x\ny'\nalias a='x\ny'\ntrap -- 'x\ny' SIGUSR1\n","",0]
B47 ["complete -W 'a\nb' -x\n","",0]
B48 ["","\u0001x\u0002 :\n",0]
```

GNU Bash 5.4-devel

```text
B42 ["","/workspace/rubash/target/issue-suites/results/c102/B42.sh: line 1: break: only meaningful in a `for', `while', `until', or `select' loop\n",0]
B43 ["","1) a\n#? \n",1]
B44 ["","/workspace/rubash/target/issue-suites/results/c102/B44.sh: line 1: type: $'a\\nb': not found\n/workspace/rubash/target/issue-suites/results/c102/B44.sh: line 1: $'a\\nb': No such file or directory\n",1]
B45 ["$'a\\nb'\n","",0]
B46 ["alias a=$'x\\ny'\nalias a=$'x\\ny'\ntrap -- $'x\\ny' SIGUSR1\n","",0]
B47 ["complete -W $'a\\nb' -- -x\n","",0]
B48 ["","x :\n",0]
```

</details>

## Existing tests

I ran the same 13 Rust targets on main and the branch with `cargo test --locked` and `CARGO_PROFILE_TEST_DEBUG=0`. The full `compat_builtins` and `compat_redir` targets ran without filters. For `--lib` and the other `--test` targets the test-name filters after `--` were `break continue select alias type_ command_v hash trap complete completion compspec redir ps4`.

| Target | Main pass | Main fail | Branch pass | Branch fail | Ignored on each |
| --- | ---: | ---: | ---: | ---: | ---: |
| `lib` | 238 | 0 | 238 | 0 | 0 |
| `compat_builtins` | 359 | 0 | 365 | 0 | 0 |
| `compat_redir` | 52 | 0 | 52 | 0 | 0 |
| `executor_tests` | 317 | 12 | 317 | 12 | 6 |
| `cli_tests` | 77 | 0 | 77 | 0 | 1 |
| `regression` | 39 | 1 | 39 | 1 | 0 |
| `issues_0001_0399` | 283 | 3 | 283 | 3 | 0 |
| `issues_1000_1299` | 292 | 14 | 292 | 14 | 0 |
| `issues_1500_1699` | 302 | 1 | 302 | 1 | 0 |
| `issues_2000_2299` | 384 | 2 | 384 | 2 | 0 |
| `issues_2700_2799` | 678 | 4 | 678 | 4 | 0 |
| `issues_3000_3199` | 623 | 0 | 623 | 0 | 0 |
| `issues_4200_4299` | 184 | 0 | 184 | 0 | 0 |
| **Total** | **3,828** | **37** | **3,834** | **37** | **7** |

Six new byte-level cases in `tests/compat_builtins/devel_diagnostics_quoting.rs` passed. Seven existing tests pinned the replaced output. I updated their expectations for `break` (command chaining part 050, issues 395 and 1390), EOF (two issue 1018/1019 tests and issue 2520), and alias display (issue 2653). Issue 395 is Windows-only. I ran its function-context script directly on Linux against main, the branch and both GNU versions. The message changed as intended, with the same stdout and exit code.

The first branch run found one additional failure in `issue2520_procsub_for_positional::procsub_select_no_in_reads_function_positionals`. It expected the parent to read the former stdout newline as a blank record. I kept the menu and exit assertions, required empty stdout and the trailing newline on stderr, then reran all 13 targets. The devel build also has an independent fd 9 problem with `exec 9< <(...)`, reproducible with a plain `printf` producer. I verified the B43 stream change with the same function in a direct process substitution and in a pipeline, keeping Rubash's existing descriptor behavior.

### Rust failures on both main and the branch

The two sorted sets of fully qualified failures are identical. No failures were added or removed. The first component names the Cargo test target.

```text
executor_tests::command_chaining::part_020::test_export_redirects_stderr
executor_tests::command_chaining::part_021::test_pwd_redirects_output
executor_tests::command_chaining::part_021::test_pwd_redirects_stderr
executor_tests::command_chaining::part_022::test_hash_p_without_name_prints_table
executor_tests::command_chaining::part_026::test_ulimit_redirects_output
executor_tests::command_chaining::part_028::test_set_redirects_output
executor_tests::command_chaining::part_044::test_type_a_reports_builtin_and_path_matches
executor_tests::command_chaining::part_044::test_type_ap_reports_only_path_matches
executor_tests::command_chaining::part_045::test_type_long_all_option_reports_all_matches
executor_tests::command_chaining::part_047::test_output_process_substitution_redirect_feeds_command_stdin
executor_tests::command_chaining::part_047::test_stderr_process_substitution_redirect_feeds_command_stdin
executor_tests::command_chaining::part_078::test_alias_introduced_then_starts_body
issues_0001_0399::issue518_redirect_message_regressions::dup_empty_quoted_word_reports_bad_fd_with_raw_word
issues_0001_0399::issue518_redirect_message_regressions::external_append_open_error_keeps_word
issues_0001_0399::issue518_redirect_message_regressions::foreground_append_open_error_keeps_word
issues_1000_1299::issue1025_1026_1068_1103_1359_redirect_fd_regressions::issue_1967_echo_output_redirect_opens_one_connection_and_delivers
issues_1000_1299::issue1025_1026_1068_1103_1359_redirect_fd_regressions::issue_1967_null_command_output_redirect_opens_exactly_one_connection
issues_1000_1299::issue705_error_branding::issue705_exit_numeric_c_continues_status2
issues_1000_1299::issue804_restricted_redirect_command_regressions::ambiguity_precedes_the_restricted_refusal_everywhere
issues_1000_1299::issue804_restricted_redirect_command_regressions::write_directions_are_refused_regardless_of_target
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::and_or_rhs_skipped_on_wrapper_failure
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::append_err_capture
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::body_does_not_run_on_wrapper_failure
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::err_trap_fires_once_for_wrapper_failure
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::errexit_acts_on_wrapper_failure
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::face1_err_capture_single_emission
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::face2_single_emission
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::face3_subshell_capture_no_console_leak
issues_1000_1299::issue826_compound_redirect_diag_route_regressions::nested_brace_capture
issues_1500_1699::issue1990_1991_signal_job_regressions::issue1991_trap_empty_term_shields_job_but_kill9_still_works
issues_2000_2299::issue2246_compound_redirect_entry_binding_regressions::if_create_order_and_diag_route_on_failure
issues_2000_2299::issue2246_compound_redirect_entry_binding_regressions::if_redirect_failure_not_flipped
issues_2700_2799::issue2662_read_high_byte_delimiter::read_d_high_byte_delimiter_file_redirect_control
issues_2700_2799::issue2747_function_body_attribution_regressions::issue2747_redirect_before_body
issues_2700_2799::issue2750_conditional_followon_attribution_regressions::issue2750_glued_rhs_word_completes_the_comparison
issues_2700_2799::issue2750_conditional_followon_attribution_regressions::issue2750_operator_fragment_redirect_err_follower
regression::golden_trap_signal_matrix
```

### GNU Bash 5.3.20 regression suites

Both runners used 35-second per-suite limits. No suites timed out. I left the GNU fixtures and expected files unchanged. The two rightmost columns count lines in each raw check-mode diff.

| Suite | Upstream main | Upstream branch | Check main | Check branch | Lines main | Lines branch |
| --- | --- | --- | --- | --- | ---: | ---: |
| `alias` | PASS | PASS | DIFF | DIFF | 76 | 76 |
| `arith-for` | FAIL | FAIL | DIFF | DIFF | 17 | 24 |
| `builtins` | FAIL | FAIL | DIFF | DIFF | 482 | 482 |
| `complete` | PASS | PASS | PASS | PASS | 0 | 0 |
| `errors` | FAIL | FAIL | DIFF | DIFF | 127 | 130 |
| `redir` | PASS | PASS | DIFF | DIFF | 221 | 221 |
| `trap` | PASS | PASS | DIFF | DIFF | 136 | 137 |
| `type` | FAIL | FAIL | DIFF | DIFF | 60 | 60 |

The failure set for `scripts/run-bash-upstream-tests.sh` on each revision was `run-arith-for`, `run-builtins`, `run-errors`, `run-type`. For `tests/gnu-compat/run-83.sh check`, both revisions differed on `alias`, `arith-for`, `builtins`, `errors`, `redir`, `trap`, `type`. The latter harness ran on Linux with a local `rubash.exe` symlink. Its baseline differences include missing `/dev/null` in the harness environment.

I compared the check-mode outputs line by line. B42 accounts for the new `break` wording in `arith-for` and `errors`. The other changes were a process ID in `builtins` and ordering of the same child notifications in `trap`. The initial branch check found a leftover `redir-test-2` from the main run because the fixture could not run `rm`. After setting that file aside I reran the eight checks. The table uses the clean rerun, whose `redir` output was byte-identical to main.

## Additional checks and limitations

- The Linux runner had no WSL installation. I built GNU Bash 5.3.20 from the vendored source and 5.4-devel from the revision above, including all five distinct GNU commits cited in T73. All seven requested comparisons completed.
- The workspace formatting gate (`python3 scripts/check-rustfmt.py`), changed-file rustfmt check and `git diff --check` passed.
- I replayed the printed alias, `command -v`, trap and completion definitions in fresh Rubash and GNU 5.3.20 and devel processes. Each shell printed the same definition it produced after direct setup.
- All 17 out-of-scope control scripts matched main, including `continue`, closed stdin, single-line quoting, plain trap output and special completion specs. Ten of eleven additional development comparisons matched. For `{ :; } 2>&1 > $'a\nb/missing'`, both Rubash versions send the error to stderr and both GNU versions use stdout. B44 updates the name's spelling only. This pre-existing compound-command routing discrepancy is outside the seven probes.
