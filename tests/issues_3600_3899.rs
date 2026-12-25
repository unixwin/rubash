mod common;

#[path = "issues_3600_3899/issue3605_alias_expansion_lines.rs"]
mod issue3605_alias_expansion_lines;
#[path = "issues_3600_3899/issue3605_alternate_fragment_separators.rs"]
mod issue3605_alternate_fragment_separators;
#[path = "issues_3600_3899/issue3605_alternate_procsub_materialization.rs"]
mod issue3605_alternate_procsub_materialization;
#[path = "issues_3600_3899/issue3605_assign_rhs_quoted_null.rs"]
mod issue3605_assign_rhs_quoted_null;
#[path = "issues_3600_3899/issue3605_child_latch_leak.rs"]
mod issue3605_child_latch_leak;
#[path = "issues_3600_3899/issue3605_compound_eof_last_line.rs"]
mod issue3605_compound_eof_last_line;
#[path = "issues_3600_3899/issue3605_comsub_word_eof_line.rs"]
mod issue3605_comsub_word_eof_line;
#[path = "issues_3600_3899/issue3605_dollar_at_star_ifs_separators.rs"]
mod issue3605_dollar_at_star_ifs_separators;
#[path = "issues_3600_3899/issue3605_enoexec_binary_gate.rs"]
mod issue3605_enoexec_binary_gate;
#[path = "issues_3600_3899/issue3605_eof_exit_status_word_pairs.rs"]
mod issue3605_eof_exit_status_word_pairs;
#[path = "issues_3600_3899/issue3605_errexit_suppression_transport.rs"]
mod issue3605_errexit_suppression_transport;
#[path = "issues_3600_3899/issue3605_eval_eof_close_char_line.rs"]
mod issue3605_eval_eof_close_char_line;
#[path = "issues_3600_3899/issue3605_globignore_strmatch_multibyte.rs"]
mod issue3605_globignore_strmatch_multibyte;
#[path = "issues_3600_3899/issue3605_globignore_strmatch_regressions.rs"]
mod issue3605_globignore_strmatch_regressions;
#[path = "issues_3600_3899/issue3605_grouped_def_end_line.rs"]
mod issue3605_grouped_def_end_line;
#[path = "issues_3600_3899/issue3605_grouped_trailing_continuation.rs"]
mod issue3605_grouped_trailing_continuation;
#[path = "issues_3600_3899/issue3605_heredoc_end_line_rebase.rs"]
mod issue3605_heredoc_end_line_rebase;
#[path = "issues_3600_3899/issue3605_indirect_special_source.rs"]
mod issue3605_indirect_special_source;
#[path = "issues_3600_3899/issue3605_nested_case_comsub_spans.rs"]
mod issue3605_nested_case_comsub_spans;
#[path = "issues_3600_3899/issue3605_operator_value_ctlnul.rs"]
mod issue3605_operator_value_ctlnul;
#[path = "issues_3600_3899/issue3605_pipeline_async_stdin.rs"]
mod issue3605_pipeline_async_stdin;
#[path = "issues_3600_3899/issue3605_quoted_null_anchor.rs"]
mod issue3605_quoted_null_anchor;
#[path = "issues_3600_3899/issue3605_star7_splitspace_ifs_regressions.rs"]
mod issue3605_star7_splitspace_ifs_regressions;
#[path = "issues_3600_3899/issue3605_subscript_innermost_verdict.rs"]
mod issue3605_subscript_innermost_verdict;
#[path = "issues_3600_3899/issue3605_this_sh_child_exit_trap.rs"]
mod issue3605_this_sh_child_exit_trap;
#[path = "issues_3600_3899/issue3605_ulimit_infinity_rows.rs"]
mod issue3605_ulimit_infinity_rows;
#[path = "issues_3600_3899/issue3605_ulimit_region_virtualization.rs"]
mod issue3605_ulimit_region_virtualization;
#[path = "issues_3600_3899/issue3605_unquoted_inner_quoted_null.rs"]
mod issue3605_unquoted_inner_quoted_null;
#[path = "issues_3600_3899/issue3609_local_readonly_shadow.rs"]
mod issue3609_local_readonly_shadow;
#[path = "issues_3600_3899/issue3613_compound_declare_triple_expand.rs"]
mod issue3613_compound_declare_triple_expand;
#[path = "issues_3600_3899/issue3619_ansic_surviving_locale_decode.rs"]
mod issue3619_ansic_surviving_locale_decode;
#[path = "issues_3600_3899/issue3625_truncated_macho.rs"]
mod issue3625_truncated_macho;
#[path = "issues_3600_3899/issue3628_case_in_comsub_token.rs"]
mod issue3628_case_in_comsub_token;
#[path = "issues_3600_3899/issue3633_coproc_eof_regressions.rs"]
mod issue3633_coproc_eof_regressions;
#[path = "issues_3600_3899/issue3635_cp_create_kind_diagnostics.rs"]
mod issue3635_cp_create_kind_diagnostics;
#[path = "issues_3600_3899/issue3637_async_death_notice_regressions.rs"]
mod issue3637_async_death_notice_regressions;
#[path = "issues_3600_3899/issue3637_kill_cont_stopped_job.rs"]
mod issue3637_kill_cont_stopped_job;
#[path = "issues_3600_3899/issue3638_wait_stale_current_job.rs"]
mod issue3638_wait_stale_current_job;
#[path = "issues_3600_3899/issue3639_brace_fold_after_bang_regressions.rs"]
mod issue3639_brace_fold_after_bang_regressions;
#[path = "issues_3600_3899/issue3640_startup_cwd_fd3.rs"]
mod issue3640_startup_cwd_fd3;
#[path = "issues_3600_3899/issue3641_trap_unclosed_quotes.rs"]
mod issue3641_trap_unclosed_quotes;
#[path = "issues_3600_3899/issue3645_fc_s_empty_pattern_regressions.rs"]
mod issue3645_fc_s_empty_pattern_regressions;
#[path = "issues_3600_3899/issue3647_bang_after_pipe_source_echo_regressions.rs"]
mod issue3647_bang_after_pipe_source_echo_regressions;
#[path = "issues_3600_3899/issue3648_bang_brace_regressions.rs"]
mod issue3648_bang_brace_regressions;
#[path = "issues_3600_3899/issue3649_substring_offset_writes.rs"]
mod issue3649_substring_offset_writes;
#[path = "issues_3600_3899/issue3650_read_bracket_control_bytes.rs"]
mod issue3650_read_bracket_control_bytes;
#[path = "issues_3600_3899/issue3655_heredoc_vs_file_redirect.rs"]
mod issue3655_heredoc_vs_file_redirect;
#[path = "issues_3600_3899/issue3659_mapfile_read_attr_conversion.rs"]
mod issue3659_mapfile_read_attr_conversion;
#[path = "issues_3600_3899/issue3660_mapfile_callback_stdin.rs"]
mod issue3660_mapfile_callback_stdin;
#[path = "issues_3600_3899/issue3661_posixly_correct_runtime_hook_regressions.rs"]
mod issue3661_posixly_correct_runtime_hook_regressions;
#[path = "issues_3600_3899/issue3662_bg_job_in_comsub_serializer_regressions.rs"]
mod issue3662_bg_job_in_comsub_serializer_regressions;
#[path = "issues_3600_3899/issue3663_unquoted_assignment_backslash.rs"]
mod issue3663_unquoted_assignment_backslash;
#[path = "issues_3600_3899/issue3664_backquote_dquote_eval_reparse.rs"]
mod issue3664_backquote_dquote_eval_reparse;
#[path = "issues_3600_3899/issue3706_group_redirect_fd_restore.rs"]
mod issue3706_group_redirect_fd_restore;
#[path = "issues_3600_3899/issue3725_loop_heredoc_fd_restore.rs"]
mod issue3725_loop_heredoc_fd_restore;
#[path = "issues_3600_3899/issue3726_net_bind_fd_restore.rs"]
mod issue3726_net_bind_fd_restore;
#[path = "issues_3600_3899/issue3727_function_call_stdin_fd_restore.rs"]
mod issue3727_function_call_stdin_fd_restore;
#[path = "issues_3600_3899/issue3728_read_tcp_fd_restore.rs"]
mod issue3728_read_tcp_fd_restore;
#[path = "issues_3600_3899/issue3729_stdio_marker_fd_restore.rs"]
mod issue3729_stdio_marker_fd_restore;
#[path = "issues_3600_3899/issue3730_cond_stdio_fd_restore.rs"]
mod issue3730_cond_stdio_fd_restore;
#[path = "issues_3600_3899/issue3731_procsub_body_fd0_restore.rs"]
mod issue3731_procsub_body_fd0_restore;
#[path = "issues_3600_3899/issue3732_procsub_spawn_plan_fd_restore.rs"]
mod issue3732_procsub_spawn_plan_fd_restore;
#[path = "issues_3600_3899/issue3733_redirect_mid_list_undo.rs"]
mod issue3733_redirect_mid_list_undo;
#[path = "issues_3600_3899/issue3756_comsub_parse_error_discard.rs"]
mod issue3756_comsub_parse_error_discard;
#[path = "issues_3600_3899/issue3770_read_writeonly_fd0.rs"]
mod issue3770_read_writeonly_fd0;
#[path = "issues_3600_3899/issue3782_declare_i_plus_eq_wrap_regressions.rs"]
mod issue3782_declare_i_plus_eq_wrap_regressions;
#[path = "issues_3600_3899/issue3783_test_v_positional_regressions.rs"]
mod issue3783_test_v_positional_regressions;
#[path = "issues_3600_3899/issue3784_indirect_expansion_zero.rs"]
mod issue3784_indirect_expansion_zero;
#[path = "issues_3600_3899/issue3785_read_n_bytes_redirect_pipeline.rs"]
mod issue3785_read_n_bytes_redirect_pipeline;
#[path = "issues_3600_3899/issue3786_printf_half_rounding.rs"]
mod issue3786_printf_half_rounding;
#[path = "issues_3600_3899/issue3787_echo_e_nonscalar_escapes.rs"]
mod issue3787_echo_e_nonscalar_escapes;
#[path = "issues_3600_3899/issue3788_cd_no_search_permission_regressions.rs"]
mod issue3788_cd_no_search_permission_regressions;
#[path = "issues_3600_3899/issue3790_declare_lu_simple_mapping.rs"]
mod issue3790_declare_lu_simple_mapping;
#[path = "issues_3600_3899/issue3791_regex_bracket_nonascii_clocale_regressions.rs"]
mod issue3791_regex_bracket_nonascii_clocale_regressions;
#[path = "issues_3600_3899/issue3792_dup_write_only_fd.rs"]
mod issue3792_dup_write_only_fd;
#[path = "issues_3600_3899/issue3802_delivered_signal_guard.rs"]
mod issue3802_delivered_signal_guard;
#[path = "issues_3600_3899/issue3802_jobs_table_killed_wording.rs"]
mod issue3802_jobs_table_killed_wording;
#[path = "issues_3600_3899/issue3803_windows_wait_death_notice_regressions.rs"]
mod issue3803_windows_wait_death_notice_regressions;
#[path = "issues_3600_3899/issue3806_procsub_input_rebind_body.rs"]
mod issue3806_procsub_input_rebind_body;
#[path = "issues_3600_3899/issue3808_procsub_group_body.rs"]
mod issue3808_procsub_group_body;
#[path = "issues_3600_3899/issue3813_alias_comsub_comment_quote_regressions.rs"]
mod issue3813_alias_comsub_comment_quote_regressions;
#[path = "issues_3600_3899/issue3814_subshell_close_fd_isolation.rs"]
mod issue3814_subshell_close_fd_isolation;
#[path = "issues_3600_3899/issue3815_nested_group_null_device_fd.rs"]
mod issue3815_nested_group_null_device_fd;
#[path = "issues_3600_3899/issue3816_literal_control_bytes.rs"]
mod issue3816_literal_control_bytes;
#[path = "issues_3600_3899/issue3818_input_redirect_fd_exhaustion.rs"]
mod issue3818_input_redirect_fd_exhaustion;
#[path = "issues_3600_3899/issue3819_pipe_fd_exhaustion.rs"]
mod issue3819_pipe_fd_exhaustion;
#[path = "issues_3600_3899/issue3820_getopts_colon_optarg.rs"]
mod issue3820_getopts_colon_optarg;
#[path = "issues_3600_3899/issue3823_funsub_lexer_residual.rs"]
mod issue3823_funsub_lexer_residual;
#[path = "issues_3600_3899/issue3824_hash_empty_p_path.rs"]
mod issue3824_hash_empty_p_path;
#[path = "issues_3600_3899/issue3825_hash_type_nonexec_path.rs"]
mod issue3825_hash_type_nonexec_path;
#[path = "issues_3600_3899/issue3826_path_tilde_expansion.rs"]
mod issue3826_path_tilde_expansion;
#[path = "issues_3600_3899/issue3827_exec_failure_diagnostic_relative_path.rs"]
mod issue3827_exec_failure_diagnostic_relative_path;
#[path = "issues_3600_3899/issue3828_umask_redirect_permission.rs"]
mod issue3828_umask_redirect_permission;
#[path = "issues_3600_3899/issue3833_bang_reserved_words.rs"]
mod issue3833_bang_reserved_words;
#[path = "issues_3600_3899/issue3834_nested_case_comsub_body.rs"]
mod issue3834_nested_case_comsub_body;
#[path = "issues_3600_3899/issue3838_comsub_alias_newlines.rs"]
mod issue3838_comsub_alias_newlines;
#[path = "issues_3600_3899/issue3852_redirect_failure_exit_status.rs"]
mod issue3852_redirect_failure_exit_status;
#[path = "issues_3600_3899/issue3859_comsub_ansic_escape.rs"]
mod issue3859_comsub_ansic_escape;
#[path = "issues_3600_3899/issue3864_parameter_errors_regression.rs"]
mod issue3864_parameter_errors_regression;
#[path = "issues_3600_3899/issue3875_probe_bind_residuals.rs"]
mod issue3875_probe_bind_residuals;
#[path = "issues_3600_3899/issue3892_exec_varassign_no_undo.rs"]
mod issue3892_exec_varassign_no_undo;
#[path = "issues_3600_3899/issue3893_exec_var_heredoc_fd_allocation.rs"]
mod issue3893_exec_var_heredoc_fd_allocation;
#[path = "issues_3600_3899/issue3894_varassign_heredoc_no_fd0.rs"]
mod issue3894_varassign_heredoc_no_fd0;

#[path = "issues_3900_4199/issue3904_compassign_subscript_closer.rs"]
mod issue3904_compassign_subscript_closer;
#[path = "issues_3900_4199/issue3904_compassign_token_error.rs"]
mod issue3904_compassign_token_error;
#[path = "issues_3900_4199/issue3905_comsub_compound_assignment_eof.rs"]
mod issue3905_comsub_compound_assignment_eof;
#[path = "issues_3900_4199/issue3906_funnel_var_heredoc_list_position.rs"]
mod issue3906_funnel_var_heredoc_list_position;
#[path = "issues_3900_4199/issue3909_startup_extdebug_bash_argc.rs"]
mod issue3909_startup_extdebug_bash_argc;
#[path = "issues_3900_4199/issue3921_zero_length_pua_boundary_regressions.rs"]
mod issue3921_zero_length_pua_boundary_regressions;
#[path = "issues_3900_4199/issue3932_nofork_spawn_shlvl_regressions.rs"]
mod issue3932_nofork_spawn_shlvl_regressions;
#[path = "issues_3900_4199/issue3936_while_until_body_latched_error.rs"]
mod issue3936_while_until_body_latched_error;
#[path = "issues_3900_4199/issue3938_exec_redirect_integrity.rs"]
mod issue3938_exec_redirect_integrity;
#[path = "issues_3900_4199/issue3939_dev_zero_rw_shared.rs"]
mod issue3939_dev_zero_rw_shared;
#[path = "issues_3900_4199/issue3942_printf_q_nonprintable_multibyte.rs"]
mod issue3942_printf_q_nonprintable_multibyte;
#[path = "issues_3900_4199/issue3943_read_d_raw_byte_overmatch.rs"]
mod issue3943_read_d_raw_byte_overmatch;
#[path = "issues_3900_4199/issue3944_read_d_word_first_byte.rs"]
mod issue3944_read_d_word_first_byte;
#[path = "issues_3900_4199/issue3945_read_t0_readiness.rs"]
mod issue3945_read_t0_readiness;
#[path = "issues_3900_4199/issue3946_ansic_quote_line_paragraph_separator.rs"]
mod issue3946_ansic_quote_line_paragraph_separator;
#[path = "issues_3900_4199/issue3947_ansic_unicode_extended_utf8.rs"]
mod issue3947_ansic_unicode_extended_utf8;
#[path = "issues_3900_4199/issue3948_coproc_eof_reap_regressions.rs"]
mod issue3948_coproc_eof_reap_regressions;
#[path = "issues_3900_4199/issue3949_coproc_trailing_ampersand_regressions.rs"]
mod issue3949_coproc_trailing_ampersand_regressions;
#[path = "issues_3900_4199/issue3950_compgen_unassigned_vars.rs"]
mod issue3950_compgen_unassigned_vars;
#[path = "issues_3900_4199/issue3951_env_not_a_builtin.rs"]
mod issue3951_env_not_a_builtin;
#[path = "issues_3900_4199/issue3962_heredoc_quoted_ltlt_regressions.rs"]
mod issue3962_heredoc_quoted_ltlt_regressions;
#[path = "issues_3900_4199/issue3964_cat_dev_stdin_operand_contexts_regressions.rs"]
mod issue3964_cat_dev_stdin_operand_contexts_regressions;
#[path = "issues_3900_4199/issue3964_comsub_quickread_dev_stdin_regressions.rs"]
mod issue3964_comsub_quickread_dev_stdin_regressions;
#[path = "issues_3900_4199/issue3965_spawn_env_raw_bytes.rs"]
mod issue3965_spawn_env_raw_bytes;
#[path = "issues_3900_4199/issue3967_herestring_brace_group_regressions.rs"]
mod issue3967_herestring_brace_group_regressions;
#[path = "issues_3900_4199/issue3969_brace_backquote_rescan_regressions.rs"]
mod issue3969_brace_backquote_rescan_regressions;
#[path = "issues_3900_4199/issue3970_declare_compound_brace.rs"]
mod issue3970_declare_compound_brace;
#[path = "issues_3900_4199/issue3972_empty_comsub_whitespace.rs"]
mod issue3972_empty_comsub_whitespace;
#[path = "issues_3900_4199/issue3972_funsub_blank_body_regressions.rs"]
mod issue3972_funsub_blank_body_regressions;
#[path = "issues_3900_4199/issue3980_procsub_ro_fd_write_diag.rs"]
mod issue3980_procsub_ro_fd_write_diag;
#[path = "issues_3900_4199/issue3985_dev_full_exec_binding_regressions.rs"]
mod issue3985_dev_full_exec_binding_regressions;
#[path = "issues_3900_4199/issue3991_undo_save_materialization_regressions.rs"]
mod issue3991_undo_save_materialization_regressions;
#[path = "issues_3900_4199/issue3994_null_command_procsub_redirect_regressions.rs"]
mod issue3994_null_command_procsub_redirect_regressions;
#[path = "issues_3900_4199/issue3995_grouped_dash_stdin_operand_regressions.rs"]
mod issue3995_grouped_dash_stdin_operand_regressions;
#[path = "issues_3900_4199/issue3997_full_device_ambient_delivery_regressions.rs"]
mod issue3997_full_device_ambient_delivery_regressions;
#[path = "issues_3900_4199/issue3999_read_undo_save_regressions.rs"]
mod issue3999_read_undo_save_regressions;
#[path = "issues_3900_4199/issue4000_dup_move_shared_filefd.rs"]
mod issue4000_dup_move_shared_filefd;
#[path = "issues_3900_4199/issue4001_redirect_word_param_errors.rs"]
mod issue4001_redirect_word_param_errors;
#[path = "issues_3900_4199/issue4003_dolbrace_quoted_ifs_redirect.rs"]
mod issue4003_dolbrace_quoted_ifs_redirect;
#[path = "issues_3900_4199/issue4004_dolbrace_quoted_operator_word.rs"]
mod issue4004_dolbrace_quoted_operator_word;
#[path = "issues_3900_4199/issue4007_case_procsub.rs"]
mod issue4007_case_procsub;
#[path = "issues_3900_4199/issue4008_coproc_redir_eof_regressions.rs"]
mod issue4008_coproc_redir_eof_regressions;
#[path = "issues_3900_4199/issue4017_funsub_compound_tail.rs"]
mod issue4017_funsub_compound_tail;
#[path = "issues_3900_4199/issue4024_exec_walk_save_stdio_graft.rs"]
mod issue4024_exec_walk_save_stdio_graft;
#[path = "issues_3900_4199/issue4024_exec_walk_save_stdio_source.rs"]
mod issue4024_exec_walk_save_stdio_source;
#[path = "issues_3900_4199/issue4027_move_close_saved_source_regressions.rs"]
mod issue4027_move_close_saved_source_regressions;
#[path = "issues_3900_4199/issue4028_move_fd10_bad_fd_diag.rs"]
mod issue4028_move_fd10_bad_fd_diag;
#[path = "issues_3900_4199/issue4029_bad_substitution_raw_word_regressions.rs"]
mod issue4029_bad_substitution_raw_word_regressions;
#[path = "issues_3900_4199/issue4031_funsub_case_placement.rs"]
mod issue4031_funsub_case_placement;
#[path = "issues_3900_4199/issue4035_extended_utf8_length.rs"]
mod issue4035_extended_utf8_length;
#[path = "issues_3900_4199/issue4036_xtrace_diag_interleave.rs"]
mod issue4036_xtrace_diag_interleave;
#[path = "issues_3900_4199/issue4043_exec_walk_emfile.rs"]
mod issue4043_exec_walk_emfile;
#[path = "issues_3900_4199/issue4044_nested_exec_stdio_close_isolation.rs"]
mod issue4044_nested_exec_stdio_close_isolation;
#[path = "issues_3900_4199/issue4045_async_respawn_fd_carrier_leak.rs"]
mod issue4045_async_respawn_fd_carrier_leak;
#[path = "issues_3900_4199/issue4047_async_redir_swallowed.rs"]
mod issue4047_async_redir_swallowed;
#[path = "issues_3900_4199/issue4059_printf_t2_seconds.rs"]
mod issue4059_printf_t2_seconds;
#[path = "issues_3900_4199/issue4060_imported_noassign.rs"]
mod issue4060_imported_noassign;
#[path = "issues_3900_4199/issue4062_imported_scalar_default.rs"]
mod issue4062_imported_scalar_default;
#[path = "issues_3900_4199/issue4068_bad_subst_comsub_order.rs"]
mod issue4068_bad_subst_comsub_order;
#[path = "issues_3900_4199/issue4080_unclosed_dolbrace_diag.rs"]
mod issue4080_unclosed_dolbrace_diag;
#[path = "issues_3900_4199/issue4089_cd_recreated_cwd_anchor.rs"]
mod issue4089_cd_recreated_cwd_anchor;
#[path = "issues_3900_4199/issue4098_array_elem_assign_redirect.rs"]
mod issue4098_array_elem_assign_redirect;
#[path = "issues_3900_4199/issue4099_redirect_word_spawn_walks.rs"]
mod issue4099_redirect_word_spawn_walks;
#[path = "issues_3900_4199/issue4102_severed_dynamic_array_faces.rs"]
mod issue4102_severed_dynamic_array_faces;
#[path = "issues_3900_4199/issue4103_procsub_mtime.rs"]
mod issue4103_procsub_mtime;
#[path = "issues_3900_4199/issue4114_subscript_arith_redir_order.rs"]
mod issue4114_subscript_arith_redir_order;
#[path = "issues_3900_4199/issue4120_entry_poisoned_cd_chdir_line.rs"]
mod issue4120_entry_poisoned_cd_chdir_line;
#[path = "issues_3900_4199/issue4125_rematch_carrier_bytes_regressions.rs"]
mod issue4125_rematch_carrier_bytes_regressions;
#[path = "issues_3900_4199/issue4126_quoted_pattern_chars.rs"]
mod issue4126_quoted_pattern_chars;
#[path = "issues_3900_4199/issue4127_procsub_coproc_env_case.rs"]
mod issue4127_procsub_coproc_env_case;
#[path = "issues_3900_4199/issue4128_comsub_quoted_heredoc_glue_regressions.rs"]
mod issue4128_comsub_quoted_heredoc_glue_regressions;
#[path = "issues_3900_4199/issue4129_procsub_ambient_fd_regressions.rs"]
mod issue4129_procsub_ambient_fd_regressions;
#[path = "issues_3900_4199/issue4130_arith_assignment_subst_regressions.rs"]
mod issue4130_arith_assignment_subst_regressions;
#[path = "issues_3900_4199/issue4131_builtin_redirect_handle_retire.rs"]
mod issue4131_builtin_redirect_handle_retire;
#[path = "issues_3900_4199/issue4132_sourced_backquote_ltlt_exit_regressions.rs"]
mod issue4132_sourced_backquote_ltlt_exit_regressions;
#[path = "issues_3900_4199/issue4133_regex_subject_raw_bytes.rs"]
mod issue4133_regex_subject_raw_bytes;
#[path = "issues_3900_4199/issue4135_input_procsub_ambient_fd_regressions.rs"]
mod issue4135_input_procsub_ambient_fd_regressions;
#[path = "issues_3900_4199/issue4138_noclobber_heredoc_regressions.rs"]
mod issue4138_noclobber_heredoc_regressions;
#[path = "issues_3900_4199/issue4140_heredoc_eof_warning_per_command_regressions.rs"]
mod issue4140_heredoc_eof_warning_per_command_regressions;
#[path = "issues_3900_4199/issue4141_quoted_comsub_piped_heredoc_delimiter_regressions.rs"]
mod issue4141_quoted_comsub_piped_heredoc_delimiter_regressions;
#[path = "issues_3900_4199/issue4149_console_line_discipline.rs"]
mod issue4149_console_line_discipline;
#[path = "issues_3900_4199/issue4150_mkdir_p_drive_prefix_regressions.rs"]
mod issue4150_mkdir_p_drive_prefix_regressions;
#[path = "issues_3900_4199/issue4151_dev_console_device_files.rs"]
mod issue4151_dev_console_device_files;
#[path = "issues_3900_4199/issue4158_eval_input_redirects.rs"]
mod issue4158_eval_input_redirects;
#[path = "issues_3900_4199/issue4159_redirect_discard_next_command.rs"]
mod issue4159_redirect_discard_next_command;
#[path = "issues_3900_4199/issue4161_this_command_name_lifecycle.rs"]
mod issue4161_this_command_name_lifecycle;
#[path = "issues_3900_4199/issue4166_heredoc_eof_warning_comsub_piped.rs"]
mod issue4166_heredoc_eof_warning_comsub_piped;
#[path = "issues_3900_4199/issue4169_two_heredoc_comsubs_one_unit_regressions.rs"]
mod issue4169_two_heredoc_comsubs_one_unit_regressions;
#[path = "issues_3900_4199/issue4170_coproc_declined_launch.rs"]
mod issue4170_coproc_declined_launch;
#[path = "issues_3900_4199/issue4172_drain_pipe_invariance.rs"]
mod issue4172_drain_pipe_invariance;
#[path = "issues_3900_4199/issue4175_exec_persisted_stdout_cat.rs"]
mod issue4175_exec_persisted_stdout_cat;
#[path = "issues_3900_4199/issue4180_cat_own_redirect_target.rs"]
mod issue4180_cat_own_redirect_target;
#[path = "issues_3900_4199/issue4181_coproc_subshell_sigpipe.rs"]
mod issue4181_coproc_subshell_sigpipe;
#[path = "issues_3900_4199/issue4184_comsub_completion_coproc_retire.rs"]
mod issue4184_comsub_completion_coproc_retire;
#[path = "issues_3900_4199/issue4185_async_subshell_coproc_closeall.rs"]
mod issue4185_async_subshell_coproc_closeall;
#[path = "issues_3900_4199/issue4188_colon_lookup_funnel_regressions.rs"]
mod issue4188_colon_lookup_funnel_regressions;
#[path = "issues_3900_4199/issue4189_procsub_redirect_first_regressions.rs"]
mod issue4189_procsub_redirect_first_regressions;
#[path = "issues_3900_4199/issue4190_comsub_warning_occurrence_identity_regressions.rs"]
mod issue4190_comsub_warning_occurrence_identity_regressions;
#[path = "issues_3900_4199/issue4193_herestring_comsub_heredoc_warning_regressions.rs"]
mod issue4193_herestring_comsub_heredoc_warning_regressions;
#[path = "issues_3900_4199/issue4195_brace_quote_state_regressions.rs"]
mod issue4195_brace_quote_state_regressions;
