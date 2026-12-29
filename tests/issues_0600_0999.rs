mod common;

#[path = "issues_0600_0999/issue604_prompt_substitution_path_regressions.rs"]
mod issue604_prompt_substitution_path_regressions;
#[path = "issues_0600_0999/issue607_arith_for_loop_machinery_regressions.rs"]
mod issue607_arith_for_loop_machinery_regressions;
#[path = "issues_0600_0999/issue609_scalar_fast_rhs_regressions.rs"]
mod issue609_scalar_fast_rhs_regressions;
#[path = "issues_0600_0999/issue614_regressions.rs"]
mod issue614_regressions;
#[path = "issues_0600_0999/issue615_bashdb_fixture_gate.rs"]
mod issue615_bashdb_fixture_gate;
#[path = "issues_0600_0999/issue615_copy_contents.rs"]
mod issue615_copy_contents;
#[path = "issues_0600_0999/issue615_inherited_stdin.rs"]
mod issue615_inherited_stdin;
#[path = "issues_0600_0999/issue615_platform_conditional_residual.rs"]
mod issue615_platform_conditional_residual;
#[path = "issues_0600_0999/issue621_leading_split.rs"]
mod issue621_leading_split;
#[path = "issues_0600_0999/issue626_restricted_invocation.rs"]
mod issue626_restricted_invocation;
#[path = "issues_0600_0999/issue631_neg_subscript_regressions.rs"]
mod issue631_neg_subscript_regressions;
#[path = "issues_0600_0999/issue635_builtin_oob.rs"]
mod issue635_builtin_oob;
#[path = "issues_0600_0999/issue635_export_abort_regressions.rs"]
mod issue635_export_abort_regressions;
#[path = "issues_0600_0999/issue636_atstar_compound.rs"]
mod issue636_atstar_compound;
#[path = "issues_0600_0999/issue637_eval_discard.rs"]
mod issue637_eval_discard;
#[path = "issues_0600_0999/issue638_nounset_array_boundness.rs"]
mod issue638_nounset_array_boundness;
#[path = "issues_0600_0999/issue639_nounset_subscript.rs"]
mod issue639_nounset_subscript;
#[path = "issues_0600_0999/issue645_unset_function_regressions.rs"]
mod issue645_unset_function_regressions;
#[path = "issues_0600_0999/issue646_histtimeformat_provider_display_regressions.rs"]
mod issue646_histtimeformat_provider_display_regressions;
#[path = "issues_0600_0999/issue646_histtimeformat_provider_file_regressions.rs"]
mod issue646_histtimeformat_provider_file_regressions;
#[path = "issues_0600_0999/issue647_function_redirect_stdin_regressions.rs"]
mod issue647_function_redirect_stdin_regressions;
#[path = "issues_0600_0999/issue651_unset_flush.rs"]
mod issue651_unset_flush;
#[path = "issues_0600_0999/issue655_android_host_residual.rs"]
mod issue655_android_host_residual;
#[path = "issues_0600_0999/issue659_pwdp_temp_posix_regressions.rs"]
mod issue659_pwdp_temp_posix_regressions;
#[path = "issues_0600_0999/issue660_history_stop_record_regressions.rs"]
mod issue660_history_stop_record_regressions;
#[path = "issues_0600_0999/issue661_histfile_live_redirect_regressions.rs"]
mod issue661_histfile_live_redirect_regressions;
#[path = "issues_0600_0999/issue661_if_condition_shadow_regressions.rs"]
mod issue661_if_condition_shadow_regressions;
#[path = "issues_0600_0999/issue675_casearm_loopvar_regressions.rs"]
mod issue675_casearm_loopvar_regressions;
#[path = "issues_0600_0999/issue680_mapfile_encoded_split_regressions.rs"]
mod issue680_mapfile_encoded_split_regressions;
#[path = "issues_0600_0999/issue680_mapfile_quote_fastpath_regressions.rs"]
mod issue680_mapfile_quote_fastpath_regressions;
#[path = "issues_0600_0999/issue681_debug_trap_coexist.rs"]
mod issue681_debug_trap_coexist;
#[path = "issues_0600_0999/issue698_untrapped_sigint_midwait_discard.rs"]
mod issue698_untrapped_sigint_midwait_discard;
#[path = "issues_0600_0999/issue699_redirection_order.rs"]
mod issue699_redirection_order;
#[path = "issues_0600_0999/issue700_read_dev_stdin.rs"]
mod issue700_read_dev_stdin;
#[path = "issues_0600_0999/issue701_read_eof_no_delimiter.rs"]
mod issue701_read_eof_no_delimiter;
#[path = "issues_0600_0999/issue702_errexit_until_break_regressions.rs"]
mod issue702_errexit_until_break_regressions;
#[path = "issues_0600_0999/issue705_dashdash_separator.rs"]
mod issue705_dashdash_separator;
#[path = "issues_0600_0999/issue705_error_branding.rs"]
mod issue705_error_branding;
#[path = "issues_0600_0999/issue705_nounset_errexit_status.rs"]
mod issue705_nounset_errexit_status;
#[path = "issues_0600_0999/issue705_option_list.rs"]
mod issue705_option_list;
#[path = "issues_0600_0999/issue707_tr_carrier_classes.rs"]
mod issue707_tr_carrier_classes;
#[path = "issues_0600_0999/issue708_head_option_parsing.rs"]
mod issue708_head_option_parsing;
#[path = "issues_0600_0999/issue709_dirname_basename_edges.rs"]
mod issue709_dirname_basename_edges;
#[path = "issues_0600_0999/issue710_comsub_pipeline_reachability.rs"]
mod issue710_comsub_pipeline_reachability;
#[path = "issues_0600_0999/issue714_read_limit_transport_units.rs"]
mod issue714_read_limit_transport_units;
#[path = "issues_0600_0999/issue720_err_trap_nested_context_regressions.rs"]
mod issue720_err_trap_nested_context_regressions;
#[path = "issues_0600_0999/issue723_streaming_tail_multi_prefix.rs"]
mod issue723_streaming_tail_multi_prefix;
#[path = "issues_0600_0999/issue726_compound_exec_rebinding.rs"]
mod issue726_compound_exec_rebinding;
#[path = "issues_0600_0999/issue726_function_definition_redirects.rs"]
mod issue726_function_definition_redirects;
#[path = "issues_0600_0999/issue733_compound_quote_state_leak.rs"]
mod issue733_compound_quote_state_leak;
#[path = "issues_0600_0999/issue734_assoc_ansic_subscript_regressions.rs"]
mod issue734_assoc_ansic_subscript_regressions;
#[path = "issues_0600_0999/issue735_pua_marker_collision.rs"]
mod issue735_pua_marker_collision;
#[path = "issues_0600_0999/issue754_tilde_home_baseline_regressions.rs"]
mod issue754_tilde_home_baseline_regressions;
#[path = "issues_0600_0999/issue755_scalar_array_expansion.rs"]
mod issue755_scalar_array_expansion;
#[path = "issues_0600_0999/issue756_history_expansion_disabled_regressions.rs"]
mod issue756_history_expansion_disabled_regressions;
#[path = "issues_0600_0999/issue757_prompt_expansion_regressions.rs"]
mod issue757_prompt_expansion_regressions;
#[path = "issues_0600_0999/issue758_bad_substitution_status.rs"]
mod issue758_bad_substitution_status;
#[path = "issues_0600_0999/issue758_simlayer_completeness.rs"]
mod issue758_simlayer_completeness;
#[path = "issues_0600_0999/issue761_pipeline_unbounded_producer.rs"]
mod issue761_pipeline_unbounded_producer;
#[path = "issues_0600_0999/issue761_pipeline_unbounded_producer_regressions.rs"]
mod issue761_pipeline_unbounded_producer_regressions;
#[path = "issues_0600_0999/issue772_comsub_non_utf8_file_regressions.rs"]
mod issue772_comsub_non_utf8_file_regressions;
#[path = "issues_0600_0999/issue772_comsub_non_utf8_regressions.rs"]
mod issue772_comsub_non_utf8_regressions;
#[path = "issues_0600_0999/issue772_substring_raw_byte_regressions.rs"]
mod issue772_substring_raw_byte_regressions;
#[path = "issues_0600_0999/issue773_fd_table_capacity_regressions.rs"]
mod issue773_fd_table_capacity_regressions;
#[path = "issues_0600_0999/issue797_bash_preexec_debug_trap_regressions.rs"]
mod issue797_bash_preexec_debug_trap_regressions;
#[path = "issues_0600_0999/issue798_testenc_exit_in_source_regressions.rs"]
mod issue798_testenc_exit_in_source_regressions;
#[path = "issues_0600_0999/issue799_command_name_case_regressions.rs"]
mod issue799_command_name_case_regressions;
#[path = "issues_0600_0999/issue800_tput_inline_arm_regressions.rs"]
mod issue800_tput_inline_arm_regressions;
#[path = "issues_0600_0999/issue803_compopt_completion_state.rs"]
mod issue803_compopt_completion_state;
#[path = "issues_0600_0999/issue804_restricted_redirect_command_regressions.rs"]
mod issue804_restricted_redirect_command_regressions;
#[path = "issues_0600_0999/issue813_prompt_transform_status_regressions.rs"]
mod issue813_prompt_transform_status_regressions;
#[path = "issues_0600_0999/issue817_alias_read_generation_regressions.rs"]
mod issue817_alias_read_generation_regressions;
#[path = "issues_0600_0999/issue824_marker_decode_boundary_regressions.rs"]
mod issue824_marker_decode_boundary_regressions;
#[path = "issues_0600_0999/issue825_comsub_debug_functrace_regressions.rs"]
mod issue825_comsub_debug_functrace_regressions;
#[path = "issues_0600_0999/issue826_compound_redirect_diag_route_regressions.rs"]
mod issue826_compound_redirect_diag_route_regressions;
#[path = "issues_0600_0999/issue828_arith_let_assoc_ansic_subscript_regressions.rs"]
mod issue828_arith_let_assoc_ansic_subscript_regressions;
#[path = "issues_0600_0999/issue830_popd_default_chdir_regressions.rs"]
mod issue830_popd_default_chdir_regressions;
#[path = "issues_0600_0999/issue832_cmdsub_cwd_glob_regressions.rs"]
mod issue832_cmdsub_cwd_glob_regressions;
#[path = "issues_0600_0999/issue843_patsub_pua_escape_regressions.rs"]
mod issue843_patsub_pua_escape_regressions;
#[path = "issues_0600_0999/issue844_848_popd_pushd_readonly_range_regressions.rs"]
mod issue844_848_popd_pushd_readonly_range_regressions;
#[path = "issues_0600_0999/issue845_subshell_stray_close_regressions.rs"]
mod issue845_subshell_stray_close_regressions;
#[path = "issues_0600_0999/issue846_bang_redirect_regressions.rs"]
mod issue846_bang_redirect_regressions;
#[path = "issues_0600_0999/issue856_script_pua_literal_regressions.rs"]
mod issue856_script_pua_literal_regressions;
#[path = "issues_0600_0999/issue860_assoc_empty_key_regressions.rs"]
mod issue860_assoc_empty_key_regressions;
#[path = "issues_0600_0999/issue861_kvlist_selfread_regressions.rs"]
mod issue861_kvlist_selfread_regressions;
#[path = "issues_0600_0999/issue866_background_wrapper_nonce_handshake_regressions.rs"]
mod issue866_background_wrapper_nonce_handshake_regressions;
#[path = "issues_0600_0999/issue867_expected_parent_regressions.rs"]
mod issue867_expected_parent_regressions;
#[path = "issues_0600_0999/issue868_carrier_ifs_mark_regressions.rs"]
mod issue868_carrier_ifs_mark_regressions;
#[path = "issues_0600_0999/issue876_multibyte_quoted_ifs_mark_regressions.rs"]
mod issue876_multibyte_quoted_ifs_mark_regressions;
#[path = "issues_0600_0999/issue879_printf_longdouble_regressions.rs"]
mod issue879_printf_longdouble_regressions;
#[path = "issues_0600_0999/issue880_comsub_case_ifs_mark_regressions.rs"]
mod issue880_comsub_case_ifs_mark_regressions;
#[path = "issues_0600_0999/issue896_pushd_dashes_regressions.rs"]
mod issue896_pushd_dashes_regressions;
#[path = "issues_0600_0999/issue938_read_fd0_selfdup.rs"]
mod issue938_read_fd0_selfdup;
#[path = "issues_0600_0999/issue948_pua_carrier_passthrough_regressions.rs"]
mod issue948_pua_carrier_passthrough_regressions;
#[path = "issues_0600_0999/issue970_local_declared_unset_env_residue.rs"]
mod issue970_local_declared_unset_env_residue;
#[path = "issues_0600_0999/issue971_wait_coproc_unbind_env_regressions.rs"]
mod issue971_wait_coproc_unbind_env_regressions;
#[path = "issues_0600_0999/issue977_bind_x_interrupted.rs"]
mod issue977_bind_x_interrupted;
#[path = "issues_0600_0999/issue977_dolbrace_ifs_mark_regressions.rs"]
mod issue977_dolbrace_ifs_mark_regressions;
