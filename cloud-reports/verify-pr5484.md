# Independent verification of [rubash #5484](https://github.com/unixwin/rubash/pull/5484)

## Scope and method

I fetched `git fetch origin pull/5484/head`, read the PR description and reviewed the complete diff. The fetched head `b5606b0c8cbf4c0f5342e6170fb4b82fef5faef7` has one parent, the remote main I tested, `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The 31 changed files comprise the exclusions file, 24 test modules, five integration roots and a new helper. The other two restored modules have unchanged source. There is no production change, performance claim or code move to benchmark or audit for move purity.

I built both detached worktrees from scratch with `cargo build --locked`, using separate target directories and the same submodule revision. This host ran Debian 13.7 x86_64, rustc 1.101.0, Cargo 1.101.0, nextest 0.9.154, GNU coreutils 9.7 and util-linux script 2.41.5. I used `LC_ALL=C.UTF-8`, with `BASH_ENV`, `WINUXSH_ROOT` and `TMPDIR` unset except for the explicit temporary-directory controls. Any host-shell comparisons inside the integration suite are **UNCALIBRATED** against **GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu)**. The comparison here is between rubash revisions. The name `bash` supplied to the new helper is an argument to the rubash executable.

I derived the restored selectors by taking the difference of the active exclusion keys. Each direct nextest filter paired the exact binary ID with an anchored module prefix. Both worktrees used the CI profile with eight workers, no fail-fast, zero retries and the repository's time limits. I counted completed cases by binary and full test name. A filtered test contributes no pass or failure.

## Isolated failures

I replayed these eight tests one at a time with the built libtest executables and `--exact`. Every row failed on main (exit 101) and passed on the PR (exit 0). These replays are separate from the module totals. Byte escapes in the evidence show literal newlines or non-ASCII bytes.

| Test | Main observation | PR observation |
|---|---|---|
| #381 `newline_empty_case_then_stray_paren_errors` | Replacing the expected prefix in the absolute executable name left `…/target/debug/ruline 2` in both messages. | Both lines start with `line 2` after the existing fixture conversion. |
| #423 `interactive_cd_and_child_on_one_line_reports_new_dir` | Empty child stdout. The companion cross-line case logged `target/debug/bash: No such file or directory`. | The built rubash child reports a path ending in `sub2`. Both cwd tests pass. |
| #1496 `write_errors_name_the_command` | External stderr was `echo: write error: No space left on device\n`. The pin required `/bin/echo:`. | The test matches the external line to direct `/bin/echo` (exit 1) and checks the full builtin lines at 1 and 3. |
| #705 `issue705_exit_too_many_c_mode_stops_with_prolog` | Absolute binary path before `: line 1: exit: too many arguments\n`. | Exact `bash:` prefix and the same error text. |
| #2246 `if_redirect_failure_not_flipped` | Absolute path before `: line 1: /nonexistent_dir/f: No such file or directory\n`. | The original `bash:` diagnostic and failure status assertions pass. |
| #2750 `issue2750_glued_semicolon_follower` | All three error lines had the executable path before `: -c: line 1:`. | All three match the `bash: -c: line 1:` fixture. |
| #2662 `read_d_high_byte_delimiter_file_redirect_control` | With no parent `TMPDIR`, the shell returned 1 instead of 0. | The private file gives status 0 and `file=<a> rc=0\n`. |
| Oils `test_dash_ef` | Actual `same\nsame\ndifferent\ndifferent\n` disagreed with a fixture expecting only one `same`. | The Rust fixture creates a hard link. Both identity checks and both negative checks pass with empty stderr. |

### Harness controls

- **Invocation name.** I ran the #381 malformed case through each rubash executable with three choices of `argv[0]`. Every invocation exited 2 with empty stdout. Each stderr line used the supplied path, `bash` or `custom-name` respectively. This confirms the effect at process launch.
- **Pre-existing glob match.** I seeded `issue391-probe/a` under a temporary root containing spaces. Main's `no_match_bracket_pattern_stays_one_literal_element` produced `<a>\n` instead of `<[a b]*>\n` and left `e` and `probe.sh` beside `a`. The PR passed and left only `a` there.
- **Pre-existing delimiter file.** With a writable parent `TMPDIR`, #2662 passed on both. Main replaced the parent's `delim.bin` contents with `a\x80b\x80`. The PR preserved `sentinel` byte for byte.
- **Ctrl-C assertion sensitivity.** I compiled the assertion block from each #1639 module verbatim with synthetic transcripts ending in `NEXT_130`. Both blocks accepted a single input echo on both revisions. A doubled input echo alone panicked on main and passed on the PR. Adding a standalone `AFTER_READ` after both echoes or omitting the typed command entirely still caused a panic on both revisions. Main's live subshell and loop failures showed two copies of the typed line and `NEXT_130`. The synthetic check isolates the assertion from PTY timing.

## Restored modules

Each row is one module file, identified by its Rust stem. The two right columns give **passed / failed** in the direct run. The binary comes from the integration root, which can include source files from a different numbered directory. The new `tests/common/bash_command.rs` helper has no standalone tests. The five edited roots compile it on the PR.

| Integration binary | Module | Main | PR |
|---|---|---:|---:|
| `compat_expand` | `oils_spec_array_regressions` | 56 / 8 | 64 / 0 |
| `compat_expand` | `oils_spec_bracket_shift_regressions` | 31 / 12 | 43 / 0 |
| `issues_0001_0399` | `issue381_empty_case_stray_delimiter_regressions` | 4 / 3 | 7 / 0 |
| `issues_0001_0399` | `issue390_parse_error_wording_regressions` | 1 / 8 | 9 / 0 |
| `issues_0001_0399` | `issue391_compound_bracket_elements_regressions` | 1 / 4 | 5 / 0 |
| `issues_0001_0399` | `issue413_caseerr_batch2_regressions` | 2 / 4 | 6 / 0 |
| `issues_0001_0399` | `issue423_interactive_cd_child_cwd_regressions` | 0 / 2 | 2 / 0 |
| `issues_0001_0399` | `issue518_redirect_message_regressions` | 3 / 3 | 6 / 0 |
| `issues_1000_1299` | `issue1496_write_error_diag_regressions` | 0 / 1 | 1 / 0 |
| `issues_1000_1299` | `issue635_export_abort_regressions` | 7 / 6 | 13 / 0 |
| `issues_1000_1299` | `issue636_atstar_compound` | 3 / 6 | 9 / 0 |
| `issues_1000_1299` | `issue637_eval_discard` | 4 / 5 | 9 / 0 |
| `issues_1000_1299` | `issue705_error_branding` | 16 / 9 | 25 / 0 |
| `issues_1000_1299` | `issue705_nounset_errexit_status` | 3 / 1 | 4 / 0 |
| `issues_1000_1299` | `issue826_compound_redirect_diag_route_regressions` | 3 / 9 | 12 / 0 |
| `issues_1000_1299` | `issue860_assoc_empty_key_regressions` | 6 / 11 | 17 / 0 |
| `issues_1500_1699` | `issue1639_1640_interactive_sigint_regressions` | 6 / 1 | 7 / 0 |
| `issues_1500_1699` | `issue1639_read_loop_eval_discard_regressions` | 2 / 1 | 3 / 0 |
| `issues_1500_1699` | `issue1825_wait_sigint_discard_regressions` | 2 / 0 | 2 / 0 |
| `issues_2000_2299` | `issue2246_compound_redirect_entry_binding_regressions` | 28 / 2 | 30 / 0 |
| `issues_2700_2799` | `issue2624_kill_jobspec_group_delivery_regressions` | 4 / 0 | 4 / 0 |
| `issues_2700_2799` | `issue2662_read_high_byte_delimiter` | 11 / 1 | 12 / 0 |
| `issues_2700_2799` | `issue2739_continuation_error_attribution_regressions` | 3 / 1 | 4 / 0 |
| `issues_2700_2799` | `issue2741_2742_if_loop_head_attribution_regressions` | 2 / 7 | 9 / 0 |
| `issues_2700_2799` | `issue2747_function_body_attribution_regressions` | 1 / 7 | 8 / 0 |
| `issues_2700_2799` | `issue2750_conditional_followon_attribution_regressions` | 1 / 19 | 20 / 0 |
| **Total** |  | 200 / 131 | 331 / 0 |

## Neighbors outside the PR

These unchanged modules cover a case command piped to another stage, end-of-options handling including a missing script, function input redirection after a directory change, and arithmetic `for` header errors. The counts are passed / failed.

| Integration binary | Module | Main | PR |
|---|---|---:|---:|
| `issues_0001_0399` | `issue385_case_pipeline_stage_regressions` | 7 / 0 | 7 / 0 |
| `issues_1000_1299` | `issue705_dashdash_separator` | 5 / 0 | 5 / 0 |
| `issues_2000_2299` | `issue2240_function_input_redirect_cwd_regressions` | 14 / 0 | 14 / 0 |
| `issues_2700_2799` | `issue2749_arith_for_attribution_regressions` | 13 / 0 | 13 / 0 |
| **Total** |  | 39 / 0 | 39 / 0 |
