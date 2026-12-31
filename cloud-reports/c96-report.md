# C96 · Bash 5.4-devel Group E

**All nine probes** match the supplied 5.4-devel stdout, stderr and exit
status byte for byte. Four already matched on main. Five required changes.
The two Rust failure sets are identical, with 31 failures each.

The base is `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`.
The target for the nine probes is the supplied T73 ledger at `fbf370326d`.
The branch is `codex/c96-b54-exit-posix`. The final acceptance build used
`ce9b6220c`. Commit `0ebc569fb` recorded
main's results before implementation. GNU Bash 5.3.20 remains the
reference outside this group.

## Acceptance probes

Each result is JSON `[stdout, stderr, exit]`. Each process ran
`rubash --noprofile --norc -c "$script" p` with empty stdin, a fresh working
directory as HOME and only PATH=/usr/bin:/bin, LC_ALL=C, TZ=UTC and TERM=dumb
besides HOME. The harness read the scripts directly from the task and
compared both streams separately without trimming or normalization.

| Item | Verdict | Unmodified main | Branch |
| --- | --- | --- | --- |
| B25 | implemented | `["","p: line 1: unset: unbound variable\n",127]` | `["","p: line 1: unset: unbound variable\n",1]` |
| B26 | already-aligned | `["","",42]` | `["","",42]` |
| B27 | already-aligned | `["fallback\n","p: line 1: /not-there: No such file or directory\n",0]` | `["fallback\n","p: line 1: /not-there: No such file or directory\n",0]` |
| B17 | already-aligned | `["~:\n/T:\n","",0]` | `["~:\n/T:\n","",0]` |
| B18 | already-aligned | `["","",0]` | `["","",0]` |
| B19 | implemented | `["./bin/sh is ./bin/sh\n./bin/sh\n","",1]` | `["./bin/sh is /bin/sh\n/bin/sh\n","p: line 1: command: missing: not found\n",1]` |
| B22 | implemented | `["1\n","p: line 1: read: 0: read error: Is a directory\n",1]` | `["1\n","p: line 1: read: 0: read error: Is a directory\n",2]` |
| B23 | implemented | `["","p: line 1: cd: missing: No such file or directory\n",1]` | `["","p: line 1: cd: missing: No such file or directory\n",2]` |
| B24 | implemented | `["","",2]` | `["","",0]` |

## Source and scope

The GNU locations below refer to the vendored 5.3.20 tree at `9c465866`.
They identify the behavior being changed. The devel deltas come from T73.

| Item | GNU owner and delta | Rubash scope |
| --- | --- | --- |
| B25 | `subst.c:10464 param_expand` (11023–39), `shell.c:1457 run_one_command` (1471–72), `19133527` | Keep status 1 for a fatal direct `$name` read in a simple command word under `-c`. |
| B26, B27 | `e9053f2a`, `7cfdb340` | Pipeline errexit and ignored exec failure already match. No change. |
| B17, B18 | `044c1acc`, `e7c3acf1`, `a43e08df` | POSIX tilde expansion and asynchronous stdin already match. No change. |
| B19 | `builtins/command.def:68 command_builtin` (83–86, 111–21), `builtins/type.def:211 describe_command` (330–45), `lib/sh/makepath.c:66 sh_makepath`, `76037847` | Display relative slash hits absolutely for `command -V` and POSIX `command -v`. Diagnose misses in those modes. |
| B22 | `builtins/read.def:226 read_builtin` (907–15, 949), `81d85842` | Distinguish a directory read failure from EOF. |
| B23 | `builtins/cd.def:262 cd_builtin` (275–312, 425–31), `2fd02c83` | Retain `-e` for failed moves in physical mode. |
| B24 | `builtins/bashgetopt.c:51 internal_getopt` (84), `builtins/common.h:29 CHECK_HELPOPT` and `:38 CASE_HELPOPT`, `builtins/cd.def:262 cd_builtin` (301), `fbd078be` | Return 0 for recognized `cd --help` in shared dispatch, including through `builtin` and `command`. Invalid options still produce usage errors. |

### Scope checks

I interpreted rule (e) as limiting B24 to `cd`, the builtin exercised
by the probe. Other builtins retain their original help statuses.
B25 preserves the old
mapping for braced, arithmetic, positional and assignment errors.
Array assignments use their parsed word positions to keep subscript
errors on that path (`arrayfunc.c:382 assign_array_element_internal`).
B22 preserves EOF and bad-descriptor statuses and variable binding
behavior. B23 only applies when the final option mode is physical.

Sixteen additional scripts compared main and branch. They exercised these
boundaries, including disabled `-e` in logical mode, a closed read descriptor,
`cd -- --help`, merged output and substitution capture. Only the targeted
status, path and diagnostic differences appeared.

B19 uses the same display and miss rules in command substitutions as in
direct calls. GNU `subst.c:7143 command_substitute` executes the body
through the normal command parser. The existing fast path still declines
pipes and redirects. A separate 48-case file-mode check combined three
lookup modes with assignment and argument use, literal, variable, nested
substitution and arithmetic operands, and names with and without spaces.
Main matched the native 5.3.20 build in all 48. The branch matched all
48 after applying the B19 absolute display change to the 32 verbose or
POSIX hits. The 16 ordinary `command -v` hits were unchanged.

### Independent 5.3.20 check

WSL was unavailable on this Linux host. An out-of-tree build of the vendored
GNU Bash 5.3.20(1)-release reproduced all nine supplied 5.3 triples with
`-c`. As a separate check, executing the same text from LF script files
named `p` gave the following results. B25 illustrates why file execution
cannot substitute for the acceptance invocation.

| Item | GNU Bash 5.3.20, file mode |
| --- | --- |
| B25 | `["","p: line 1: unset: unbound variable\n",1]` |
| B26 | `["","",1]` |
| B27 | `["","p: line 1: /not-there: No such file or directory\n",127]` |
| B17 | `["/T:\n/T:\n","",0]` |
| B18 | `["X\n","",0]` |
| B19 | `["./bin/sh is ./bin/sh\n./bin/sh\n","",1]` |
| B22 | `["1\n","p: line 1: read: 0: read error: Is a directory\n",1]` |
| B23 | `["","p: line 1: cd: missing: No such file or directory\n",1]` |
| B24 | `["","",2]` |

Rubash also ran both file-mode sets. The only difference from its respective
`-c` results was B25 on main, which already returned 1 in file mode.

## Rust regression comparison

The same selection ran on unmodified main and the branch. Cargo built
the library and the 14 integration targets below with
`CARGO_PROFILE_TEST_DEBUG=0 cargo test --locked -j3 --no-run`.
Each executable ran with `--test-threads=1`. The main filter run used
one target at a time on main and up to three at once on the branch.
`compat_builtins` ran in full. The other targets used these name filters
as a union.

```text
nounset unbound expansion_fatal fatal_expansion errexit execfail
command_v command_builtin command_dash type_ typecheck _type::
_cd cd_ chdir read_ _read ::read:: _read:: help posix tilde
async_stdin background_stdin builtin_opt
```

An additional 150 integration tests came from searching main's test
bodies for help options, unbound variables, directory read errors,
`command -V`, `command -v`, `cd -Pe` and nounset settings. Both runs used
the same extra names with `--exact`, excluding tests already selected.

| Target | Main passed | Main failed | Branch passed | Branch failed | Ignored on each |
| --- | ---: | ---: | ---: | ---: | ---: |
| `audit_regressions` | 6 | 0 | 6 | 0 | 0 |
| `cli_tests` | 65 | 0 | 65 | 0 | 0 |
| `compat_builtins` | 359 | 0 | 360 | 0 | 0 |
| `compat_expand` | 65 | 2 | 65 | 2 | 0 |
| `compat_redir` | 16 | 0 | 16 | 0 | 0 |
| `executor_tests` | 305 | 9 | 305 | 9 | 7 |
| `issues_0001_0399` | 276 | 12 | 276 | 12 | 0 |
| `issues_1000_1299` | 269 | 6 | 269 | 6 | 0 |
| `issues_1500_1699` | 267 | 1 | 267 | 1 | 0 |
| `issues_2000_2299` | 401 | 0 | 401 | 0 | 0 |
| `issues_2700_2799` | 721 | 1 | 721 | 1 | 0 |
| `issues_3000_3199` | 555 | 0 | 555 | 0 | 0 |
| `issues_4200_4299` | 147 | 0 | 147 | 0 | 0 |
| `regression` | 46 | 0 | 46 | 0 | 0 |
| `rubash (lib)` | 201 | 0 | 202 | 0 | 0 |
| **Total** | **3,699** | **31** | **3,701** | **31** | **7** |

The branch retained all 3,737 test names selected on main. Two new
tests cover B19 path display, diagnostics and capture, and B23 option
ordering. Existing tests that specified the old exit codes now assert
the new values for the corresponding cases.

- B25 updates issue 705, issue 3496 and the plain-word row of
  `nounset-exit-matrix.gnu.out`. Issue 3496 still checks which variable
  fails first and still expects 127 for a read inside arithmetic.
  The first branch run caught its old status expectation. The totals
  include the full selected `issues_3000_3199` rerun after that update.
- B22 updates audit A2 and issues 1495, 1937 and 2101. Issue 1937 is
  Windows-only and could not run on this Linux host.
- B24 updates the `cd` cases in issues 2753 and 3339. The checks still
  require help text, empty stderr and correct redirection or capture.

### Failure sets before and after

There were **zero new failures** and **zero removed failures**. Each row
identifies one test by target and full test name. For example, the issue
705 diagnostic test expects the prefix `bash` and got the executable path
on both revisions. The acceptance harness passes `p` explicitly.

| Target | Test | Main | Branch |
| --- | --- | --- | --- |
| `compat_expand` | `oils_spec_arith_regressions::arith_nounset` | failed | failed |
| `compat_expand` | `oils_spec_arith_regressions::arith_undef_elem_nounset` | failed | failed |
| `executor_tests` | `command_chaining::part_019::test_export_assignment_rejects_readonly_variable` | failed | failed |
| `executor_tests` | `command_chaining::part_025::test_popd_n_removes_next_directory_without_cd` | failed | failed |
| `executor_tests` | `command_chaining::part_043::test_path_tool_option_calls_fall_back_to_external_commands` | failed | failed |
| `executor_tests` | `command_chaining::part_044::test_type_a_reports_builtin_and_path_matches` | failed | failed |
| `executor_tests` | `command_chaining::part_044::test_type_ap_reports_only_path_matches` | failed | failed |
| `executor_tests` | `command_chaining::part_045::test_type_long_all_option_reports_all_matches` | failed | failed |
| `executor_tests` | `command_chaining::part_047::test_cat_reads_shell_style_file_path` | failed | failed |
| `executor_tests` | `command_chaining::part_048::test_read_invalid_array_name_falls_back_to_scalar_names` | failed | failed |
| `executor_tests` | `command_chaining::part_048::test_read_invalid_options_fail_with_status_two` | failed | failed |
| `issues_0001_0399` | `issue297_300_interactive_init_regressions::exit_echo_suppressed_in_rcfile_but_not_reader_phase` | failed | failed |
| `issues_0001_0399` | `issue297_300_interactive_init_regressions::interactive_reader_echoes_expanded_default_prompt_at_eof` | failed | failed |
| `issues_0001_0399` | `issue297_300_interactive_init_regressions::interactive_reader_echoes_expanded_ps1_with_esc_carriers_decoded` | failed | failed |
| `issues_0001_0399` | `issue297_300_interactive_init_regressions::rcfile_exit_beats_dash_s_stdin_reader` | failed | failed |
| `issues_0001_0399` | `issue297_300_interactive_init_regressions::rcfile_exit_terminates_before_stdin_reader` | failed | failed |
| `issues_0001_0399` | `issue353_ansi_u_readtime_locale_regressions::brace_group_keeps_list_start_locale` | failed | failed |
| `issues_0001_0399` | `issue353_ansi_u_readtime_locale_regressions::function_defined_before_export_keeps_startup_decode` | failed | failed |
| `issues_0001_0399` | `issue353_ansi_u_readtime_locale_regressions::no_locale_vars_decode_utf8` | failed | failed |
| `issues_0001_0399` | `issue353_ansi_u_readtime_locale_regressions::same_line_export_does_not_apply` | failed | failed |
| `issues_0001_0399` | `issue390_parse_error_wording_regressions::reserved_word_error_stops_the_reader` | failed | failed |
| `issues_0001_0399` | `issue423_interactive_cd_child_cwd_regressions::interactive_cd_and_child_on_one_line_reports_new_dir` | failed | failed |
| `issues_0001_0399` | `issue423_interactive_cd_child_cwd_regressions::interactive_cd_persists_into_later_external_children` | failed | failed |
| `issues_1000_1299` | `issue705_error_branding::issue705_cd_too_many_arguments_exits_2` | failed | failed |
| `issues_1000_1299` | `issue705_nounset_errexit_status::nounset_diagnostic_is_gnu_bash_prefixed` | failed | failed |
| `issues_1000_1299` | `issue723_streaming_tail_multi_prefix::finite_prefix_while_read_tail_terminates` | failed | failed |
| `issues_1000_1299` | `issue826_compound_redirect_diag_route_regressions::errexit_acts_on_wrapper_failure` | failed | failed |
| `issues_1000_1299` | `issue860_assoc_empty_key_regressions::arith_empty_span_read_bare_name_once` | failed | failed |
| `issues_1000_1299` | `issue860_assoc_empty_key_regressions::arith_empty_token_read_twice_law` | failed | failed |
| `issues_1500_1699` | `issue1639_read_loop_eval_discard_regressions::issue1639_read_ctrl_c_discards_rest_of_line` | failed | failed |
| `issues_2700_2799` | `issue2662_read_high_byte_delimiter::read_d_high_byte_delimiter_file_redirect_control` | failed | failed |

## Supplemental GNU suite comparison

The eight suites ran on both revisions with a scratch copy of
`scripts/true-baseline.sh` pointed at the checkout and the native
5.3.20 build. The Linux runs used the native Rubash executable, the
helper directory plus `/usr/bin:/bin`, and the host `/bin/sh`.
The non-Windows Rust `zecho` helper needed a mutable byte buffer to
compile. That edit was confined to the scratch copy. All 26 helper
parity checks succeeded on each run. This is a native Linux comparison.
The Windows and WSL configuration remains unverified.

The ledger counts stdout diff lines against GNU 5.3.20. The sets
with nonzero counts on main and the branch were both `builtins`,
`type`, `read`, `posixexp` and `posixpipe`. The captured stdout, stderr
and exit files for each shell were identical across revisions.

| GNU suite | Main diff lines | Branch diff lines | GNU exit | Main exit | Branch exit |
| --- | ---: | ---: | ---: | ---: | ---: |
| `builtins` | 108 | 108 | 0 | 0 | 0 |
| `type` | 9 | 9 | 0 | 0 | 0 |
| `read` | 2 | 2 | 0 | 0 | 0 |
| `errors` | 0 | 0 | 0 | 0 | 0 |
| `set-e` | 0 | 0 | 0 | 0 | 0 |
| `posix2` | 0 | 0 | 0 | 0 | 0 |
| `posixexp` | 3 | 3 | 2 | 2 | 2 |
| `posixpipe` | 2 | 2 | 0 | 0 | 0 |

The workspace format check (`python3 scripts/check-rustfmt.py`) and
`git diff --check` both succeeded.
