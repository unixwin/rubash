#[path = "common/bash_command.rs"]
mod bash_command;
mod common;

#[path = "issues_1000_1299/issue1011_embedded_at_slice_regressions.rs"]
mod issue1011_embedded_at_slice_regressions;
#[path = "issues_1000_1299/issue1012_exec_exit_trap_regressions.rs"]
mod issue1012_exec_exit_trap_regressions;
#[path = "issues_1000_1299/issue1013_eval_empty_string_regressions.rs"]
mod issue1013_eval_empty_string_regressions;
#[path = "issues_1000_1299/issue1014_umask_inherit_regressions.rs"]
mod issue1014_umask_inherit_regressions;
#[path = "issues_1000_1299/issue1016_1072_1073_1254_1255_history_interactive_regressions.rs"]
mod issue1016_1072_1073_1254_1255_history_interactive_regressions;
#[path = "issues_1000_1299/issue1016_interactive_pty_regressions.rs"]
mod issue1016_interactive_pty_regressions;
#[path = "issues_1000_1299/issue1018_1019_select_reply_menu_regressions.rs"]
mod issue1018_1019_select_reply_menu_regressions;
#[path = "issues_1000_1299/issue1020_set_redirect_regressions.rs"]
mod issue1020_set_redirect_regressions;
#[path = "issues_1000_1299/issue1021_exec_procsub_regressions.rs"]
mod issue1021_exec_procsub_regressions;
#[path = "issues_1000_1299/issue1023_coproc_unbind.rs"]
mod issue1023_coproc_unbind;
#[path = "issues_1000_1299/issue1025_1026_1068_1103_1359_redirect_fd_regressions.rs"]
mod issue1025_1026_1068_1103_1359_redirect_fd_regressions;
#[path = "issues_1000_1299/issue1029_1067_1241_1253_glob_expand_quote_regressions.rs"]
mod issue1029_1067_1241_1253_glob_expand_quote_regressions;
#[path = "issues_1000_1299/issue1030_ostype_machtype_identity.rs"]
mod issue1030_ostype_machtype_identity;
#[path = "issues_1000_1299/issue1034_sleep_trap_deferral_regressions.rs"]
mod issue1034_sleep_trap_deferral_regressions;
#[path = "issues_1000_1299/issue1035_1036_signal_table_regressions.rs"]
mod issue1035_1036_signal_table_regressions;
#[path = "issues_1000_1299/issue1037_shebangless_exec_regressions.rs"]
mod issue1037_shebangless_exec_regressions;
#[path = "issues_1000_1299/issue1038_gnu_errfmt_prefix.rs"]
mod issue1038_gnu_errfmt_prefix;
#[path = "issues_1000_1299/issue1039_1055_1056_1228_1260_1277_1306_startup_options_regressions.rs"]
mod issue1039_1055_1056_1228_1260_1277_1306_startup_options_regressions;
#[path = "issues_1000_1299/issue1040_ps4_xtrace_regressions.rs"]
mod issue1040_ps4_xtrace_regressions;
#[path = "issues_1000_1299/issue1041_compgen_missing_function_redirect.rs"]
mod issue1041_compgen_missing_function_redirect;
#[path = "issues_1000_1299/issue1043_1054_signal_posix_regressions.rs"]
mod issue1043_1054_signal_posix_regressions;
#[path = "issues_1000_1299/issue1044_service_completion.rs"]
mod issue1044_service_completion;
#[path = "issues_1000_1299/issue1046_groups_variable_regressions.rs"]
mod issue1046_groups_variable_regressions;
#[path = "issues_1000_1299/issue1047_command_p_path_regressions.rs"]
mod issue1047_command_p_path_regressions;
#[path = "issues_1000_1299/issue1048_1256_job_notice_regressions.rs"]
mod issue1048_1256_job_notice_regressions;
#[path = "issues_1000_1299/issue1059_bash_rematch_unmatched_regressions.rs"]
mod issue1059_bash_rematch_unmatched_regressions;
#[path = "issues_1000_1299/issue1060_pua_literal.rs"]
mod issue1060_pua_literal;
#[path = "issues_1000_1299/issue1061_1242_arith_cond_regressions.rs"]
mod issue1061_1242_arith_cond_regressions;
#[path = "issues_1000_1299/issue1064_1066_1085_1310_parse_diag_regressions.rs"]
mod issue1064_1066_1085_1310_parse_diag_regressions;
#[path = "issues_1000_1299/issue1071_histcmd_regressions.rs"]
mod issue1071_histcmd_regressions;
#[path = "issues_1000_1299/issue1074_bg_subshell_depth.rs"]
mod issue1074_bg_subshell_depth;
#[path = "issues_1000_1299/issue1075_opterr_ps4_defaults_regressions.rs"]
mod issue1075_opterr_ps4_defaults_regressions;
#[path = "issues_1000_1299/issue1076_startup_variables_regressions.rs"]
mod issue1076_startup_variables_regressions;
#[path = "issues_1000_1299/issue1080_command_not_found_handle_regressions.rs"]
mod issue1080_command_not_found_handle_regressions;
#[path = "issues_1000_1299/issue1081_type_keyword_regressions.rs"]
mod issue1081_type_keyword_regressions;
#[path = "issues_1000_1299/issue1082_random_seed_regressions.rs"]
mod issue1082_random_seed_regressions;
#[path = "issues_1000_1299/issue1083_seconds_export_regressions.rs"]
mod issue1083_seconds_export_regressions;
#[path = "issues_1000_1299/issue1086_comp_wordbreaks_regressions.rs"]
mod issue1086_comp_wordbreaks_regressions;
#[path = "issues_1000_1299/issue1087_compgen_quote_regressions.rs"]
mod issue1087_compgen_quote_regressions;
#[path = "issues_1000_1299/issue1088_compgen_function_words_regressions.rs"]
mod issue1088_compgen_function_words_regressions;
#[path = "issues_1000_1299/issue1089_compgen_order_regressions.rs"]
mod issue1089_compgen_order_regressions;
#[path = "issues_1000_1299/issue1089_compgen_regressions.rs"]
mod issue1089_compgen_regressions;
#[path = "issues_1000_1299/issue1090_completion_display_regressions.rs"]
mod issue1090_completion_display_regressions;
#[path = "issues_1000_1299/issue1091_1092_1093_pattern_trio_regressions.rs"]
mod issue1091_1092_1093_pattern_trio_regressions;
#[path = "issues_1000_1299/issue1099_prompt_escape_edges.rs"]
mod issue1099_prompt_escape_edges;
#[path = "issues_1000_1299/issue1100_printf_option_parsing.rs"]
mod issue1100_printf_option_parsing;
#[path = "issues_1000_1299/issue1101_invalid_octal_value_regressions.rs"]
mod issue1101_invalid_octal_value_regressions;
#[path = "issues_1000_1299/issue1102_exec_stdin_regressions.rs"]
mod issue1102_exec_stdin_regressions;
#[path = "issues_1000_1299/issue1104_1105_1106_trap_trio_regressions.rs"]
mod issue1104_1105_1106_trap_trio_regressions;
#[path = "issues_1000_1299/issue1107_1108_compat_plumbing_regressions.rs"]
mod issue1107_1108_compat_plumbing_regressions;
#[path = "issues_1000_1299/issue1109_compat_quoting_regressions.rs"]
mod issue1109_compat_quoting_regressions;
#[path = "issues_1000_1299/issue1112_empty_array_q_regressions.rs"]
mod issue1112_empty_array_q_regressions;
#[path = "issues_1000_1299/issue1113_chained_compound_assign_regressions.rs"]
mod issue1113_chained_compound_assign_regressions;
#[path = "issues_1000_1299/issue1114_eval_extglob_gate_regressions.rs"]
mod issue1114_eval_extglob_gate_regressions;
#[path = "issues_1000_1299/issue1115_random_subshell_reseed_regressions.rs"]
mod issue1115_random_subshell_reseed_regressions;
#[path = "issues_1000_1299/issue1116_printf_time_errors_regressions.rs"]
mod issue1116_printf_time_errors_regressions;
#[path = "issues_1000_1299/issue1118_wait_empty_arg_regressions.rs"]
mod issue1118_wait_empty_arg_regressions;
#[path = "issues_1000_1299/issue1119_1264_perf_scale_regressions.rs"]
mod issue1119_1264_perf_scale_regressions;
#[path = "issues_1000_1299/issue1124_trap_entry_ignore_regressions.rs"]
mod issue1124_trap_entry_ignore_regressions;
#[path = "issues_1000_1299/issue1126_unset_path_fastpath_regressions.rs"]
mod issue1126_unset_path_fastpath_regressions;
#[path = "issues_1000_1299/issue1127_arith_diag_redirect_regressions.rs"]
mod issue1127_arith_diag_redirect_regressions;
#[path = "issues_1000_1299/issue1128_time_group_redirect_regressions.rs"]
mod issue1128_time_group_redirect_regressions;
#[path = "issues_1000_1299/issue1129_default_path_regressions.rs"]
mod issue1129_default_path_regressions;
#[path = "issues_1000_1299/issue1130_nounset_positions_regressions.rs"]
mod issue1130_nounset_positions_regressions;
#[path = "issues_1000_1299/issue1132_exec_dash_a_regressions.rs"]
mod issue1132_exec_dash_a_regressions;
#[path = "issues_1000_1299/issue1134_printf_diag_order_regressions.rs"]
mod issue1134_printf_diag_order_regressions;
#[path = "issues_1000_1299/issue1136_arith_array_at_regressions.rs"]
mod issue1136_arith_array_at_regressions;
#[path = "issues_1000_1299/issue1138_dash_c_parse_ahead_regressions.rs"]
mod issue1138_dash_c_parse_ahead_regressions;
#[path = "issues_1000_1299/issue1141_tmout_compound_redirect_regressions.rs"]
mod issue1141_tmout_compound_redirect_regressions;
#[path = "issues_1000_1299/issue1146_bash_env_dir_regressions.rs"]
mod issue1146_bash_env_dir_regressions;
#[path = "issues_1000_1299/issue1147_indirect_default_regressions.rs"]
mod issue1147_indirect_default_regressions;
#[path = "issues_1000_1299/issue1147_proc_fd_operand_regressions.rs"]
mod issue1147_proc_fd_operand_regressions;
#[path = "issues_1000_1299/issue1149_1150_setu_arith_regressions.rs"]
mod issue1149_1150_setu_arith_regressions;
#[path = "issues_1000_1299/issue1151_heredoc_delimiter_warning_regressions.rs"]
mod issue1151_heredoc_delimiter_warning_regressions;
#[path = "issues_1000_1299/issue1152_case_quoted_subject_array_regressions.rs"]
mod issue1152_case_quoted_subject_array_regressions;
#[path = "issues_1000_1299/issue1153_coproc_name_regressions.rs"]
mod issue1153_coproc_name_regressions;
#[path = "issues_1000_1299/issue1153_crlf_sourced_continuation_regressions.rs"]
mod issue1153_crlf_sourced_continuation_regressions;
#[path = "issues_1000_1299/issue1154_function_keyword_regressions.rs"]
mod issue1154_function_keyword_regressions;
#[path = "issues_1000_1299/issue1156_wait_p_regressions.rs"]
mod issue1156_wait_p_regressions;
#[path = "issues_1000_1299/issue1157_declare_pf_regressions.rs"]
mod issue1157_declare_pf_regressions;
#[path = "issues_1000_1299/issue1158_bashrc_compat.rs"]
mod issue1158_bashrc_compat;
#[path = "issues_1000_1299/issue1162_1164_1165_1166_trap_return_regressions.rs"]
mod issue1162_1164_1165_1166_trap_return_regressions;
#[path = "issues_1000_1299/issue1167_random_compat_seed_regressions.rs"]
mod issue1167_random_compat_seed_regressions;
#[path = "issues_1000_1299/issue1168_1169_setu_default_word_regressions.rs"]
mod issue1168_1169_setu_default_word_regressions;
#[path = "issues_1000_1299/issue1171_err_trap_comsubst_regressions.rs"]
mod issue1171_err_trap_comsubst_regressions;
#[path = "issues_1000_1299/issue1172_command_p_regressions.rs"]
mod issue1172_command_p_regressions;
#[path = "issues_1000_1299/issue1174_colon_question_array_regressions.rs"]
mod issue1174_colon_question_array_regressions;
#[path = "issues_1000_1299/issue1175_exec_image_regressions.rs"]
mod issue1175_exec_image_regressions;
#[path = "issues_1000_1299/issue1177_setu_regex_rhs_regressions.rs"]
mod issue1177_setu_regex_rhs_regressions;
#[path = "issues_1000_1299/issue1184_f4_procsub_diag_line_regressions.rs"]
mod issue1184_f4_procsub_diag_line_regressions;
#[path = "issues_1000_1299/issue1184_f5_heredoc_eof_warning_regressions.rs"]
mod issue1184_f5_heredoc_eof_warning_regressions;
#[path = "issues_1000_1299/issue1184_f6_backquote_eof_regressions.rs"]
mod issue1184_f6_backquote_eof_regressions;
#[path = "issues_1000_1299/issue1184_f6_backquote_tail_regressions.rs"]
mod issue1184_f6_backquote_tail_regressions;
#[path = "issues_1000_1299/issue1203_select_columns.rs"]
mod issue1203_select_columns;
#[path = "issues_1000_1299/issue1204_select_stdin_redirect.rs"]
mod issue1204_select_stdin_redirect;
#[path = "issues_1000_1299/issue1205_read_backslash_eof.rs"]
mod issue1205_read_backslash_eof;
#[path = "issues_1000_1299/issue1206_read_timeout_pipe.rs"]
mod issue1206_read_timeout_pipe;
#[path = "issues_1000_1299/issue1207_mapfile_u0.rs"]
mod issue1207_mapfile_u0;
#[path = "issues_1000_1299/issue1208_herestring_fd_markers.rs"]
mod issue1208_herestring_fd_markers;
#[path = "issues_1000_1299/issue1209_read_n_timed.rs"]
mod issue1209_read_n_timed;
#[path = "issues_1000_1299/issue1217_lastpipe_eof_regressions.rs"]
mod issue1217_lastpipe_eof_regressions;
#[path = "issues_1000_1299/issue1219_procsub_write_exit.rs"]
mod issue1219_procsub_write_exit;
#[path = "issues_1000_1299/issue1220_procsub_write_async.rs"]
mod issue1220_procsub_write_async;
#[path = "issues_1000_1299/issue1221_procsub_write_once.rs"]
mod issue1221_procsub_write_once;
#[path = "issues_1000_1299/issue1223_procsub_brace_body.rs"]
mod issue1223_procsub_brace_body;
#[path = "issues_1000_1299/issue1226_tempenv_expansion_discard.rs"]
mod issue1226_tempenv_expansion_discard;
#[path = "issues_1000_1299/issue1228_argv0_regressions.rs"]
mod issue1228_argv0_regressions;
#[path = "issues_1000_1299/issue1233_tilde_user_regressions.rs"]
mod issue1233_tilde_user_regressions;
#[path = "issues_1000_1299/issue1252_interactive_defaults_regressions.rs"]
mod issue1252_interactive_defaults_regressions;
#[path = "issues_1000_1299/issue1255_1299_1300_1301_read_input_regressions.rs"]
mod issue1255_1299_1300_1301_read_input_regressions;
#[path = "issues_1000_1299/issue1265_compgen_c_path_scan_regressions.rs"]
mod issue1265_compgen_c_path_scan_regressions;
#[path = "issues_1000_1299/issue1274_exec_env_regressions.rs"]
mod issue1274_exec_env_regressions;
#[path = "issues_1000_1299/issue1275_function_reexport_regressions.rs"]
mod issue1275_function_reexport_regressions;
#[path = "issues_1000_1299/issue1276_env_import_diagnostics_regressions.rs"]
mod issue1276_env_import_diagnostics_regressions;
#[path = "issues_1000_1299/issue1278_time_errexit_regressions.rs"]
mod issue1278_time_errexit_regressions;
#[path = "issues_1000_1299/issue1280_comsub_nul_warning_regressions.rs"]
mod issue1280_comsub_nul_warning_regressions;
#[path = "issues_1000_1299/issue1281_extglob_param_regressions.rs"]
mod issue1281_extglob_param_regressions;
#[path = "issues_1000_1299/issue1284_printf_time_specs_regressions.rs"]
mod issue1284_printf_time_specs_regressions;
#[path = "issues_1000_1299/issue1285_printf_hex_float_baseline.rs"]
mod issue1285_printf_hex_float_baseline;
#[path = "issues_1000_1299/issue1286_printf_overflow_regressions.rs"]
mod issue1286_printf_overflow_regressions;
#[path = "issues_1000_1299/issue1287_ansic_length_regressions.rs"]
mod issue1287_ansic_length_regressions;
#[path = "issues_1000_1299/issue1288_history_recreate_regressions.rs"]
mod issue1288_history_recreate_regressions;
#[path = "issues_1000_1299/issue1289_history_error_diag_regressions.rs"]
mod issue1289_history_error_diag_regressions;
#[path = "issues_1000_1299/issue1290_cond_regex_eof_diag_regressions.rs"]
mod issue1290_cond_regex_eof_diag_regressions;
#[path = "issues_1000_1299/issue1296_read_u_redirect_regressions.rs"]
mod issue1296_read_u_redirect_regressions;
#[path = "issues_1000_1299/issue1297_mapfile_assoc_regressions.rs"]
mod issue1297_mapfile_assoc_regressions;
#[path = "issues_1000_1299/issue1298_read_assoc_status_regressions.rs"]
mod issue1298_read_assoc_status_regressions;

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

#[path = "issues_1300_1499/issue1302_ambiguous_jobspec_regressions.rs"]
mod issue1302_ambiguous_jobspec_regressions;
#[path = "issues_1300_1499/issue1303_wait_killed_notice_regressions.rs"]
mod issue1303_wait_killed_notice_regressions;
#[path = "issues_1300_1499/issue1304_disown_wait_regressions.rs"]
mod issue1304_disown_wait_regressions;
#[path = "issues_1300_1499/issue1307_1309_error_text_regressions.rs"]
mod issue1307_1309_error_text_regressions;
#[path = "issues_1300_1499/issue1311_printf_readonly_assoc_regressions.rs"]
mod issue1311_printf_readonly_assoc_regressions;
#[path = "issues_1300_1499/issue1312_noclobber_device_regressions.rs"]
mod issue1312_noclobber_device_regressions;
#[path = "issues_1300_1499/issue1313_fd_var_redirect_regressions.rs"]
mod issue1313_fd_var_redirect_regressions;
#[path = "issues_1300_1499/issue1314_dos_device_regressions.rs"]
mod issue1314_dos_device_regressions;
#[path = "issues_1300_1499/issue1317_readonly_diag_redirect_regressions.rs"]
mod issue1317_readonly_diag_redirect_regressions;
#[path = "issues_1300_1499/issue1318_readonly_assignment_discard.rs"]
mod issue1318_readonly_assignment_discard;
#[path = "issues_1300_1499/issue1319_bash_version_deliberate_compat.rs"]
mod issue1319_bash_version_deliberate_compat;
#[path = "issues_1300_1499/issue1321_1330_glob_and_startup.rs"]
mod issue1321_1330_glob_and_startup;
#[path = "issues_1300_1499/issue1328_read_post_escape_count.rs"]
mod issue1328_read_post_escape_count;
#[path = "issues_1300_1499/issue1331_1334_signal_and_startup.rs"]
mod issue1331_1334_signal_and_startup;
#[path = "issues_1300_1499/issue1336_procsub_stream_regressions.rs"]
mod issue1336_procsub_stream_regressions;
#[path = "issues_1300_1499/issue1345_until_status_regressions.rs"]
mod issue1345_until_status_regressions;
#[path = "issues_1300_1499/issue1353_cond_syntax_token_regressions.rs"]
mod issue1353_cond_syntax_token_regressions;
#[path = "issues_1300_1499/issue1357_option_terminator_regressions.rs"]
mod issue1357_option_terminator_regressions;
#[path = "issues_1300_1499/issue1358_until_pipeline_status_regressions.rs"]
mod issue1358_until_pipeline_status_regressions;
#[path = "issues_1300_1499/issue1360_hash_p_arity_regressions.rs"]
mod issue1360_hash_p_arity_regressions;
#[path = "issues_1300_1499/issue1361_hash_regressions.rs"]
mod issue1361_hash_regressions;
#[path = "issues_1300_1499/issue1362_hash_slash_names_regressions.rs"]
mod issue1362_hash_slash_names_regressions;
#[path = "issues_1300_1499/issue1363_pipestatus_family_regressions.rs"]
mod issue1363_pipestatus_family_regressions;
#[path = "issues_1300_1499/issue1364_pipestatus_first_touch_regressions.rs"]
mod issue1364_pipestatus_first_touch_regressions;
#[path = "issues_1300_1499/issue1365_readonly_bash_rematch.rs"]
mod issue1365_readonly_bash_rematch;
#[path = "issues_1300_1499/issue1366_declare_p_readonly.rs"]
mod issue1366_declare_p_readonly;
#[path = "issues_1300_1499/issue1368_hash_list_missing_regressions.rs"]
mod issue1368_hash_list_missing_regressions;
#[path = "issues_1300_1499/issue1369_command_builtin_time_regressions.rs"]
mod issue1369_command_builtin_time_regressions;
#[path = "issues_1300_1499/issue1370_command_coproc_regressions.rs"]
mod issue1370_command_coproc_regressions;
#[path = "issues_1300_1499/issue1371_cat_merged_stderr_regressions.rs"]
mod issue1371_cat_merged_stderr_regressions;
#[path = "issues_1300_1499/issue1372_chmod_mkdir_redirect_regressions.rs"]
mod issue1372_chmod_mkdir_redirect_regressions;
#[path = "issues_1300_1499/issue1373_devfd_reopen_regressions.rs"]
mod issue1373_devfd_reopen_regressions;
#[path = "issues_1300_1499/issue1382_hash_name_then_flag_regressions.rs"]
mod issue1382_hash_name_then_flag_regressions;
#[path = "issues_1300_1499/issue1390_break_continue_depth_regressions.rs"]
mod issue1390_break_continue_depth_regressions;
#[path = "issues_1300_1499/issue1391_stdin_redirect_order.rs"]
mod issue1391_stdin_redirect_order;
#[path = "issues_1300_1499/issue1392_multi_output_redirect.rs"]
mod issue1392_multi_output_redirect;
#[path = "issues_1300_1499/issue1393_case_array_pattern_regressions.rs"]
mod issue1393_case_array_pattern_regressions;
#[path = "issues_1300_1499/issue1395_export_type_filter.rs"]
mod issue1395_export_type_filter;
#[path = "issues_1300_1499/issue1396_dup_closed_stdout.rs"]
mod issue1396_dup_closed_stdout;
#[path = "issues_1300_1499/issue1399_kill_option_arg_regressions.rs"]
mod issue1399_kill_option_arg_regressions;
#[path = "issues_1300_1499/issue1401_case_indexed_element.rs"]
mod issue1401_case_indexed_element;
#[path = "issues_1300_1499/issue1403_exit_int_range.rs"]
mod issue1403_exit_int_range;
#[path = "issues_1300_1499/issue1404_test_rwx_regressions.rs"]
mod issue1404_test_rwx_regressions;
#[path = "issues_1300_1499/issue1405_break_in_err_trap.rs"]
mod issue1405_break_in_err_trap;
#[path = "issues_1300_1499/issue1406_break_in_return_trap.rs"]
mod issue1406_break_in_return_trap;
#[path = "issues_1300_1499/issue1407_read_dash_e.rs"]
mod issue1407_read_dash_e;
#[path = "issues_1300_1499/issue1408_bg_pid_operand_regressions.rs"]
mod issue1408_bg_pid_operand_regressions;
#[path = "issues_1300_1499/issue1409_fg_pid_operand_regressions.rs"]
mod issue1409_fg_pid_operand_regressions;
#[path = "issues_1300_1499/issue1412_builtin_exec_redir_regressions.rs"]
mod issue1412_builtin_exec_redir_regressions;
#[path = "issues_1300_1499/issue1413_exec_heredoc_stdin_regressions.rs"]
mod issue1413_exec_heredoc_stdin_regressions;
#[path = "issues_1300_1499/issue1415_double_slash_pwd_regressions.rs"]
mod issue1415_double_slash_pwd_regressions;
#[path = "issues_1300_1499/issue1416_escaped_tilde_regressions.rs"]
mod issue1416_escaped_tilde_regressions;
#[path = "issues_1300_1499/issue1417_tilde_after_param_regressions.rs"]
mod issue1417_tilde_after_param_regressions;
#[path = "issues_1300_1499/issue1418_printf_v_nul.rs"]
mod issue1418_printf_v_nul;
#[path = "issues_1300_1499/issue1419_read_nul.rs"]
mod issue1419_read_nul;
#[path = "issues_1300_1499/issue1420_mapfile_nul.rs"]
mod issue1420_mapfile_nul;
#[path = "issues_1300_1499/issue1454_pipeline_last_stdout_regressions.rs"]
mod issue1454_pipeline_last_stdout_regressions;
#[path = "issues_1300_1499/issue1455_quoted_comsub_default_regressions.rs"]
mod issue1455_quoted_comsub_default_regressions;
#[path = "issues_1300_1499/issue1456_array_op_adjacent_regressions.rs"]
mod issue1456_array_op_adjacent_regressions;
#[path = "issues_1300_1499/issue1457_read_readonly_array_regressions.rs"]
mod issue1457_read_readonly_array_regressions;
#[path = "issues_1300_1499/issue1458_declare_case_attrs_regressions.rs"]
mod issue1458_declare_case_attrs_regressions;
#[path = "issues_1300_1499/issue1459_nonexec_path_regressions.rs"]
mod issue1459_nonexec_path_regressions;
#[path = "issues_1300_1499/issue1460_procsub_output_fd_regressions.rs"]
mod issue1460_procsub_output_fd_regressions;
#[path = "issues_1300_1499/issue1461_bashpid_subshell_regressions.rs"]
mod issue1461_bashpid_subshell_regressions;
#[path = "issues_1300_1499/issue1462_pipeline_sed_classes_regressions.rs"]
mod issue1462_pipeline_sed_classes_regressions;
#[path = "issues_1300_1499/issue1463_assignment_tilde_quote_regressions.rs"]
mod issue1463_assignment_tilde_quote_regressions;
#[path = "issues_1300_1499/issue1464_nonascii_quoting_regressions.rs"]
mod issue1464_nonascii_quoting_regressions;
#[path = "issues_1300_1499/issue1465_ansic_unicode_signbit_regressions.rs"]
mod issue1465_ansic_unicode_signbit_regressions;
#[path = "issues_1300_1499/issue1466_globstar_partial_component_regressions.rs"]
mod issue1466_globstar_partial_component_regressions;
#[path = "issues_1300_1499/issue1467_test_procsub_path_regressions.rs"]
mod issue1467_test_procsub_path_regressions;
#[path = "issues_1300_1499/issue1468_arith_error_comsub_quote_regressions.rs"]
mod issue1468_arith_error_comsub_quote_regressions;
#[path = "issues_1300_1499/issue1469_failglob_diag_redirect_regressions.rs"]
mod issue1469_failglob_diag_redirect_regressions;
#[path = "issues_1300_1499/issue1470_read_option_arg_regressions.rs"]
mod issue1470_read_option_arg_regressions;
#[path = "issues_1300_1499/issue1471_local_global_regressions.rs"]
mod issue1471_local_global_regressions;
#[path = "issues_1300_1499/issue1472_umask_regressions.rs"]
mod issue1472_umask_regressions;
#[path = "issues_1300_1499/issue1473_debug_trap_functrace_regressions.rs"]
mod issue1473_debug_trap_functrace_regressions;
#[path = "issues_1300_1499/issue1474_suspend_timing_regressions.rs"]
mod issue1474_suspend_timing_regressions;
#[path = "issues_1300_1499/issue1475_self_sigsegv_regressions.rs"]
mod issue1475_self_sigsegv_regressions;
#[path = "issues_1300_1499/issue1476_lastpipe_monitor_regressions.rs"]
mod issue1476_lastpipe_monitor_regressions;
#[path = "issues_1300_1499/issue1477_read_closed_fd_regressions.rs"]
mod issue1477_read_closed_fd_regressions;
#[path = "issues_1300_1499/issue1478_chmod_plus_x_umask_regressions.rs"]
mod issue1478_chmod_plus_x_umask_regressions;
#[path = "issues_1300_1499/issue1479_bash_env_regressions.rs"]
mod issue1479_bash_env_regressions;
#[path = "issues_1300_1499/issue1480_option_terminator_regressions.rs"]
mod issue1480_option_terminator_regressions;
#[path = "issues_1300_1499/issue1481_fi_extra_parse_regressions.rs"]
mod issue1481_fi_extra_parse_regressions;
#[path = "issues_1300_1499/issue1482_backslash_cmdname_regressions.rs"]
mod issue1482_backslash_cmdname_regressions;
#[path = "issues_1300_1499/issue1483_bad_subst_diag_regressions.rs"]
mod issue1483_bad_subst_diag_regressions;
#[path = "issues_1300_1499/issue1484_prompt_s_escape_regressions.rs"]
mod issue1484_prompt_s_escape_regressions;
#[path = "issues_1300_1499/issue1485_unterminated_quote_eof_regressions.rs"]
mod issue1485_unterminated_quote_eof_regressions;
#[path = "issues_1300_1499/issue1486_umask_mask_regressions.rs"]
mod issue1486_umask_mask_regressions;
#[path = "issues_1300_1499/issue1487_shopt_o_list_regressions.rs"]
mod issue1487_shopt_o_list_regressions;
#[path = "issues_1300_1499/issue1488_echo_e_unicode_locale_regressions.rs"]
mod issue1488_echo_e_unicode_locale_regressions;
#[path = "issues_1300_1499/issue1489_hash_r_name_regressions.rs"]
mod issue1489_hash_r_name_regressions;
#[path = "issues_1300_1499/issue1490_printf_time_unterminated_regressions.rs"]
mod issue1490_printf_time_unterminated_regressions;
#[path = "issues_1300_1499/issue1491_regex_diag_regressions.rs"]
mod issue1491_regex_diag_regressions;
#[path = "issues_1300_1499/issue1492_declare_integer_attrs_regressions.rs"]
mod issue1492_declare_integer_attrs_regressions;
#[path = "issues_1300_1499/issue1493_subshell_signal_notice_regressions.rs"]
mod issue1493_subshell_signal_notice_regressions;
#[path = "issues_1300_1499/issue1494_jobs_refresh_regressions.rs"]
mod issue1494_jobs_refresh_regressions;
#[path = "issues_1300_1499/issue1495_read_directory_regressions.rs"]
mod issue1495_read_directory_regressions;
#[path = "issues_1300_1499/issue1496_write_error_diag_regressions.rs"]
mod issue1496_write_error_diag_regressions;
#[path = "issues_1300_1499/issue1497_shlvl_self_invocation_regressions.rs"]
mod issue1497_shlvl_self_invocation_regressions;
