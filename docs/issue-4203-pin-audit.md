# Pin census audit for #4203

The 104 entries at `b84ed480d` map to 50 explicit exclusions at
`23578509e`. Match each original stem to the top-level target or its
`#[path]` module, then check both the whole-target and module filters in
`scripts/ci-pin-exclusions.txt`. Module names match the original stem
except for `parser_tests::coproc_tests`. Its two failures still count
against the excluded parent. Counting deleted lines alone misses this.

- **Expired (54 original stems)** includes 53 already selected by the census
  and #391 re-enabled here. Selection does not imply a passing run.
- **Keep (50 original stems)** maps to 49 explicit exclusions after this
  change because the parser entry covers two original stems. Three run
  elsewhere. Of the other 46 entries, 38 reproduced failures, one exceeded
  90 seconds and seven passed locally but have runner or timing evidence
  in the exclusion file. For example, the emulated cat #2836 group passed
  once and failed two of three on a repeat.

After the snapshot, #5366 moved the six excluded modules from
`issues_2500_2699` into `issues_2700_2799` on `a6f68c1c7`. The filter
count and the #391 target are unchanged. Use the latter target when
repeating those six rows there.

## Evidence and reproduction

Linux x86-64, Rust 1.99.1, default features, locked dependencies. Run
`cargo test --locked --test TARGET -- STEM:: --test-threads=1` for a module
or omit the filter for a whole target. The table records one observed
run per entry, preferring a reproduced failure. Counts exclude ignored
tests. Different groups may run concurrently. The three dedicated lanes
were verified in ci.yml by inspection. These measurements do not replace
the Ubuntu census or establish branch protection settings.

The five #391 tests passed serially but shared both `probe.sh` and the glob
fixture `e`. For example, the bare bracket test read the spaced elements
test's output. Run the following from the repository root on each revision
with the corresponding issues_0001_0399 libtest binary in `bin` after
`cargo test --locked --test issues_0001_0399 --no-run`. Before isolation
38 of 50 invocations failed. After isolation all 50 passed. No assertions
or platform conditions changed.

```bash
for round in {1..10}; do
  "$bin" issue391_ --list | sed -n 's/: test$//p' |
    xargs -n1 -P5 "$bin" --exact
done
```

The PR workflow already checks formatting, MSRV 1.91 and Clippy. This
change runs the format wrapper's discovery, batching and failure tests
in the same job. The pin census and CLI jobs remain separate.

## Original stems in file order

| Original stem | Target at audit | Decision | Evidence |
| --- | --- | --- | --- |
| `issue2769_death_notice_line_stamp_regressions` | `issues_2700_2799` | Expired | Already in census |
| `issue2777_stopped_job_state_regressions` | `issues_2700_2799` | Keep | 2/9 failed |
| `issue1025_1026_1068_1103_1359_redirect_fd_regressions` | `issues_1000_1299` | Keep | 2/16 failed |
| `issue1038_gnu_errfmt_prefix` | `issues_1000_1299` | Expired | Already in census |
| `issue1046_groups_variable_regressions` | `issues_1000_1299` | Expired | Already in census |
| `issue1100_printf_option_parsing` | `issues_1000_1299` | Expired | Already in census |
| `issue1175_exec_image_regressions` | `issues_1000_1299` | Keep | 2 passed locally, runner PID mismatch |
| `issue1252_interactive_defaults_regressions` | `issues_1000_1299` | Expired | Already in census |
| `issue1369_command_builtin_time_regressions` | `issues_1000_1299` | Expired | Already in census |
| `issue1496_write_error_diag_regressions` | `issues_1000_1299` | Keep | 1/1 failed |
| `issue1520_parsetime_posix_time_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue1596_external_stderr_no_shell_envelope` | `issues_1500_1699` | Expired | Already in census |
| `issue1606_ansic_unicode_above_max_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue160_unclosed_quote_command_string` | `issues_0001_0399` | Expired | Already in census |
| `issue1636_sim_layer_decline_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue1639_1640_interactive_sigint_regressions` | `issues_1500_1699` | Keep | 3/7 failed |
| `issue1639_read_loop_eval_discard_regressions` | `issues_1500_1699` | Keep | 3 passed locally, documented PTY/signal race |
| `issue1692_setlocale_warning` | `issues_1500_1699` | Expired | Already in census |
| `issue1768_diagnostic_prefix_matrix_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue1806_prefix_env_composition_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue1825_wait_sigint_discard_regressions` | `issues_1500_1699` | Keep | 2 passed locally, documented PTY/signal race |
| `issue1832_exec_replace_tail_shlvl_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue1842_comsub_herestring_carrier_regressions` | `issues_1500_1699` | Expired | Already in census |
| `issue1846_sim_diagnostics_channel_regressions` | `issues_1500_1699` | Keep | 14 passed locally, runner coreutils wording |
| `issue1941_1948_sim_layer_option_regressions` | `issues_1500_1699` | Keep | 1/19 failed |
| `issue1990_1991_signal_job_regressions` | `issues_1500_1699` | Keep | 2/6 failed |
| `issue2042_proc_write_einval_regressions` | `issues_2000_2299` | Expired | Already in census |
| `issue2136_respawn_provenance` | `issues_2000_2299` | Keep | 10 passed locally, runner PID mismatch |
| `issue2246_compound_redirect_entry_binding_regressions` | `issues_2000_2299` | Keep | 2/30 failed |
| `issue2259_interactive_marker_leak_regressions` | `issues_2000_2299` | Expired | Already in census |
| `issue2272_fdvar_spawn_delivery_regressions` | `issues_2000_2299` | Expired | Already in census |
| `issue2281_pending_close_positions` | `issues_2000_2299` | Expired | Already in census |
| `issue2282_applier_own_slots` | `issues_2000_2299` | Expired | Already in census |
| `issue2316_spelling_gate_position_regressions` | `issues_2000_2299` | Expired | Already in census |
| `issue2322_close_position_regressions` | `issues_2000_2299` | Expired | Already in census |
| `issue2368_foreign_spawn_post_wait_trunc_regressions` | `issues_2000_2299` | Expired | Already in census |
| `issue2398_jobstop_regressions` | `issues_2000_2299` | Keep | 1/2 failed |
| `issue2550_devfull_ambient` | `issues_2500_2699` | Expired | Already in census |
| `issue2578_comp_wordbreaks_regressions` | `issues_2500_2699` | Expired | Already in census |
| `issue2599_procsub_producer_varfd_regressions` | `issues_2500_2699` | Expired | Already in census |
| `issue2622_fg_bg_group_sigcont_regressions` | `issues_2500_2699` | Keep | 2 passed locally, documented PTY/signal race |
| `issue2624_kill_jobspec_group_delivery_regressions` | `issues_2500_2699` | Keep | 4 passed locally, documented PTY/signal race |
| `issue2662_read_high_byte_delimiter` | `issues_2500_2699` | Keep | 1/12 failed |
| `issue2697_subshell_member_death_notice_regressions` | `issues_2500_2699` | Expired | Already in census |
| `issue2739_continuation_error_attribution_regressions` | `issues_2700_2799` | Keep | 1/4 failed |
| `issue2741_2742_if_loop_head_attribution_regressions` | `issues_2700_2799` | Keep | 7/9 failed |
| `issue2747_function_body_attribution_regressions` | `issues_2700_2799` | Keep | 7/8 failed |
| `issue2750_conditional_followon_attribution_regressions` | `issues_2700_2799` | Keep | 19/20 failed |
| `issue2754_eof_line_attribution_regressions` | `issues_2700_2799` | Expired | Already in census |
| `issue2803_exec_dup_redirects` | `issues_2500_2699` | Expired | Already in census |
| `issue2836_emulated_cat_job_control_regressions` | `issues_2500_2699` | Keep | 2/3 failed |
| `issue2836_pipeline_subshell_job_control_regressions` | `issues_2500_2699` | Keep | 1/7 failed |
| `issue2838_loop_stop_break_regressions` | `issues_2500_2699` | Expired | Already in census |
| `issue2851_subshell_loop_stop_regressions` | `issues_2500_2699` | Expired | Already in census |
| `issue2886_disown_stopped_current_regressions` | `issues_2500_2699` | Expired | Already in census |
| `issue2906_mvdan_sh_execution_differential` | `issues_2500_2699` | Keep | 8/10 failed |
| `issue297_300_interactive_init_regressions` | `issues_0001_0399` | Keep | 7/10 failed |
| `issue3009_printf_v_locale_warning` | `issues_3000_3199` | Expired | Already in census |
| `issue3046_exec_pipeline_chardev_stdin` | `issues_3000_3199` | Expired | Already in census |
| `issue3059_arith_locale_warning` | `issues_3000_3199` | Expired | Already in census |
| `issue3060_for_loop_locale_warning` | `issues_3000_3199` | Expired | Already in census |
| `issue3209_function_body_first_redirect_stamp` | `issues_2700_2799` | Expired | Already in census |
| `issue327_empty_brace_body_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue3284_engine_wait_termsig_regressions` | `issues_2700_2799` | Expired | Already in census |
| `issue3311_exec_child_fd_delivery` | `issues_2700_2799` | Keep | 4/10 failed |
| `issue332_extglob_gate_paren_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue353_ansi_u_readtime_locale_regressions` | `issues_0001_0399` | Keep | 4/10 failed |
| `issue358_set_bundled_flags_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue360_parser_overlax_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue377_unquoted_at_list_fanout_glob_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue381_empty_case_stray_delimiter_regressions` | `issues_0001_0399` | Keep | 3/7 failed |
| `issue390_parse_error_wording_regressions` | `issues_0001_0399` | Keep | 8/9 failed |
| `issue391_compound_bracket_elements_regressions` | `issues_0001_0399` | Expired | Isolated fixture in this PR (see above) |
| `issue413_caseerr_batch2_regressions` | `issues_0001_0399` | Keep | 4/6 failed |
| `issue423_interactive_cd_child_cwd_regressions` | `issues_0001_0399` | Keep | 2/2 failed |
| `issue431_prompt_marker_render_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue518_redirect_message_regressions` | `issues_0001_0399` | Keep | 3/6 failed |
| `issue590_dollar0_invocation_face_regressions` | `issues_0001_0399` | Expired | Already in census |
| `issue635_export_abort_regressions` | `issues_1000_1299` | Keep | 6/13 failed |
| `issue636_atstar_compound` | `issues_1000_1299` | Keep | 6/9 failed |
| `issue637_eval_discard` | `issues_1000_1299` | Keep | 5/9 failed |
| `issue639_nounset_subscript` | `issues_1000_1299` | Expired | Already in census |
| `issue705_error_branding` | `issues_1000_1299` | Keep | 9/25 failed |
| `issue705_nounset_errexit_status` | `issues_1000_1299` | Keep | 1/4 failed |
| `issue723_streaming_tail_multi_prefix` | `issues_1000_1299` | Keep | 1/5 failed |
| `issue773_fd_table_capacity_regressions` | `issues_1000_1299` | Expired | Already in census |
| `issue804_restricted_redirect_command_regressions` | `issues_1000_1299` | Keep | 2/13 failed |
| `issue826_compound_redirect_diag_route_regressions` | `issues_1000_1299` | Keep | 9/12 failed |
| `issue856_script_pua_literal_regressions` | `issues_1000_1299` | Expired | Already in census |
| `issue860_assoc_empty_key_regressions` | `issues_1000_1299` | Keep | 11/17 failed |
| `cli_tests` | `cli_tests` | Keep | Dedicated Linux cli-tests job |
| `regression` | `regression` | Keep | Dedicated Windows regression job |
| `marker_leak_golden` | `compat_expand` | Keep | Named rust job filter |
| `multi_session_isolation` | `compat_expand` | Keep | Exceeded 90 s in this run |
| `executor_tests` | `executor_tests` | Keep | 70/1561 failed (36 ignored) |
| `deep_audit_b6_diagnostics` | `compat_expand` | Expired | Already in census |
| `oils_spec_arith_regressions` | `compat_expand` | Keep | 11/68 failed |
| `oils_spec_array_regressions` | `compat_expand` | Keep | 8/64 failed |
| `oils_spec_assoc_append_regressions` | `compat_expand` | Expired | Already in census |
| `oils_spec_bracket_shift_regressions` | `compat_expand` | Keep | 12/43 failed |
| `parser_tests` | `parser_tests` | Keep | 3/316 failed |
| `parser_coproc_tests` | `parser_tests` | Keep | Two failing cases under the excluded parser_tests target |
| `perf_assoc_element_miss_regressions` | `compat_expand` | Expired | Already in census |
| `profiler_regressions` | `compat_expand` | Expired | Already in census |
