mod common;

#[path = "issues_3000_3199/issue3000_case_pattern_reserved_words_regressions.rs"]
mod issue3000_case_pattern_reserved_words_regressions;
#[path = "issues_3000_3199/issue3003_heredoc_connector_group_regressions.rs"]
mod issue3003_heredoc_connector_group_regressions;
#[path = "issues_3000_3199/issue3004_git_complete_ctrl_byte_names.rs"]
mod issue3004_git_complete_ctrl_byte_names;
#[allow(non_snake_case)]
#[path = "issues_3000_3199/issue3008_printf_S_c_locale_regressions.rs"]
mod issue3008_printf_S_c_locale_regressions;
#[path = "issues_3000_3199/issue3009_printf_v_locale_warning.rs"]
mod issue3009_printf_v_locale_warning;
#[path = "issues_3000_3199/issue3016_e316_assignment_concat_regressions.rs"]
mod issue3016_e316_assignment_concat_regressions;
#[path = "issues_3000_3199/issue3017_set_listing_ansic_quote_regressions.rs"]
mod issue3017_set_listing_ansic_quote_regressions;
#[path = "issues_3000_3199/issue3019_bad_substitution_exit_status.rs"]
mod issue3019_bad_substitution_exit_status;
#[path = "issues_3000_3199/issue3020_hash_command_word.rs"]
mod issue3020_hash_command_word;
#[path = "issues_3000_3199/issue3021_null_command_forcefork_status.rs"]
mod issue3021_null_command_forcefork_status;
#[path = "issues_3000_3199/issue3022_pattern_subst_bracket_operator_regressions.rs"]
mod issue3022_pattern_subst_bracket_operator_regressions;
#[path = "issues_3000_3199/issue3023_locale_string_array_subscript_regressions.rs"]
mod issue3023_locale_string_array_subscript_regressions;
#[path = "issues_3000_3199/issue3024_unset_substring_arith_shortcircuit.rs"]
mod issue3024_unset_substring_arith_shortcircuit;
#[path = "issues_3000_3199/issue3025_conditional_and_error_rc.rs"]
mod issue3025_conditional_and_error_rc;
#[path = "issues_3000_3199/issue3026_typeset_listing_argv0_groups.rs"]
mod issue3026_typeset_listing_argv0_groups;
#[path = "issues_3000_3199/issue3027_in_word_assign_order_regressions.rs"]
mod issue3027_in_word_assign_order_regressions;
#[path = "issues_3000_3199/issue3028_continuation_error_line_regressions.rs"]
mod issue3028_continuation_error_line_regressions;
#[path = "issues_3000_3199/issue3029_non_ascii_name_octal_quoting.rs"]
mod issue3029_non_ascii_name_octal_quoting;
#[path = "issues_3000_3199/issue3030_command_name_bad_substitution.rs"]
mod issue3030_command_name_bad_substitution;
#[path = "issues_3000_3199/issue3031_syntax_token_naming.rs"]
mod issue3031_syntax_token_naming;
#[path = "issues_3000_3199/issue3032_coproc_name_expansion.rs"]
mod issue3032_coproc_name_expansion;
#[path = "issues_3000_3199/issue3034_assignment_paren_expansion_regressions.rs"]
mod issue3034_assignment_paren_expansion_regressions;
#[path = "issues_3000_3199/issue3035_sourced_function_error_file_regressions.rs"]
mod issue3035_sourced_function_error_file_regressions;
#[path = "issues_3000_3199/issue3045_case_for_assignment_word.rs"]
mod issue3045_case_for_assignment_word;
#[path = "issues_3000_3199/issue3046_exec_pipeline_chardev_stdin.rs"]
mod issue3046_exec_pipeline_chardev_stdin;
#[path = "issues_3000_3199/issue3048_diagnostic_prefix_residuals.rs"]
mod issue3048_diagnostic_prefix_residuals;
#[path = "issues_3000_3199/issue3049_bats71_ctrl_c_hang.rs"]
mod issue3049_bats71_ctrl_c_hang;
#[path = "issues_3000_3199/issue3050_extglob_quoted_literal_regressions.rs"]
mod issue3050_extglob_quoted_literal_regressions;
#[path = "issues_3000_3199/issue3051_pty_eof_deferral.rs"]
mod issue3051_pty_eof_deferral;
#[path = "issues_3000_3199/issue3053_time_procsub_first_element_stamp.rs"]
mod issue3053_time_procsub_first_element_stamp;
#[path = "issues_3000_3199/issue3054_respawn_first_word_end_line.rs"]
mod issue3054_respawn_first_word_end_line;
#[path = "issues_3000_3199/issue3058_assignment_comsub_carrier_leak.rs"]
mod issue3058_assignment_comsub_carrier_leak;
#[path = "issues_3000_3199/issue3059_arith_locale_warning.rs"]
mod issue3059_arith_locale_warning;
#[path = "issues_3000_3199/issue3060_for_loop_locale_warning.rs"]
mod issue3060_for_loop_locale_warning;
#[path = "issues_3000_3199/issue3061_printf_v_element_storage.rs"]
mod issue3061_printf_v_element_storage;
#[path = "issues_3000_3199/issue3063_question_substring.rs"]
mod issue3063_question_substring;
#[path = "issues_3000_3199/issue3065_locale_funnel_array_value.rs"]
mod issue3065_locale_funnel_array_value;
#[path = "issues_3000_3199/issue3066_declare_conversion_locale_funnel.rs"]
mod issue3066_declare_conversion_locale_funnel;
#[path = "issues_3000_3199/issue3071_tempenv_selfref_double_expand.rs"]
mod issue3071_tempenv_selfref_double_expand;
#[path = "issues_3000_3199/issue3076_e400_name_consumers.rs"]
mod issue3076_e400_name_consumers;
#[path = "issues_3000_3199/issue3078_arith_diag_warning_order.rs"]
mod issue3078_arith_diag_warning_order;
#[path = "issues_3000_3199/issue3083_snapshot_array_values.rs"]
mod issue3083_snapshot_array_values;
#[path = "issues_3000_3199/issue3084_case_word_dq_backslash.rs"]
mod issue3084_case_word_dq_backslash;
#[path = "issues_3000_3199/issue3085_dollar_single_quote_subscript_token.rs"]
mod issue3085_dollar_single_quote_subscript_token;
#[path = "issues_3000_3199/issue3086_dollar_locale_quote_walker.rs"]
mod issue3086_dollar_locale_quote_walker;
#[path = "issues_3000_3199/issue3088_alternate_backslash.rs"]
mod issue3088_alternate_backslash;
#[path = "issues_3000_3199/issue3089_redirect_target_quoted_space_join.rs"]
mod issue3089_redirect_target_quoted_space_join;
#[path = "issues_3000_3199/issue3089_redirect_target_quoted_space_suffix_regressions.rs"]
mod issue3089_redirect_target_quoted_space_suffix_regressions;
#[path = "issues_3000_3199/issue3090_relative_operand_session_cwd.rs"]
mod issue3090_relative_operand_session_cwd;
#[path = "issues_3000_3199/issue3091_pipeline_spawn_failure_status.rs"]
mod issue3091_pipeline_spawn_failure_status;
#[path = "issues_3000_3199/issue3092_ps0_ps1_nofork_substitution.rs"]
mod issue3092_ps0_ps1_nofork_substitution;
#[path = "issues_3000_3199/issue3093_debug_trap_history_order.rs"]
mod issue3093_debug_trap_history_order;
#[path = "issues_3000_3199/issue3094_procsub_dev_fd_builtins.rs"]
mod issue3094_procsub_dev_fd_builtins;
#[path = "issues_3000_3199/issue3097_locale_funnel_array_channels.rs"]
mod issue3097_locale_funnel_array_channels;
#[path = "issues_3000_3199/issue3100_conditional_quoted_extglob_regressions.rs"]
mod issue3100_conditional_quoted_extglob_regressions;
#[path = "issues_3000_3199/issue3102_array_mirror_raw_byte_pairs.rs"]
mod issue3102_array_mirror_raw_byte_pairs;
#[path = "issues_3000_3199/issue3103_command_word_split_carrier.rs"]
mod issue3103_command_word_split_carrier;
#[path = "issues_3000_3199/issue3104_e000_name_consumers.rs"]
mod issue3104_e000_name_consumers;
#[path = "issues_3000_3199/issue3105_argv_positional_encoding.rs"]
mod issue3105_argv_positional_encoding;
#[path = "issues_3000_3199/issue3106_chmod_dashdash.rs"]
mod issue3106_chmod_dashdash;
#[path = "issues_3000_3199/issue3107_bash_aliases_typed_cell.rs"]
mod issue3107_bash_aliases_typed_cell;
#[path = "issues_3000_3199/issue3108_snapshot_seed_exported.rs"]
mod issue3108_snapshot_seed_exported;
#[path = "issues_3000_3199/issue3116_alternate_source_dollar_escape.rs"]
mod issue3116_alternate_source_dollar_escape;
#[path = "issues_3000_3199/issue3117_alternate_dq_span_backslash.rs"]
mod issue3117_alternate_dq_span_backslash;
#[path = "issues_3000_3199/issue3125_interactive_source_bash_source.rs"]
mod issue3125_interactive_source_bash_source;
#[path = "issues_3000_3199/issue3147_describe_fresh_walk_spelling.rs"]
mod issue3147_describe_fresh_walk_spelling;
#[path = "issues_3000_3199/issue3147_fresh_walk_describe_spelling.rs"]
mod issue3147_fresh_walk_describe_spelling;
#[path = "issues_3000_3199/issue3148_exec_bad_interpreter.rs"]
mod issue3148_exec_bad_interpreter;
#[path = "issues_3000_3199/issue3148_exec_bad_interpreter_classification.rs"]
mod issue3148_exec_bad_interpreter_classification;
#[path = "issues_3000_3199/issue3149_junit_nested_tap13_leak.rs"]
mod issue3149_junit_nested_tap13_leak;
#[path = "issues_3000_3199/issue3182_diagnostic_faces.rs"]
mod issue3182_diagnostic_faces;
#[path = "issues_3000_3199/issue3183_diag_line_numbers.rs"]
mod issue3183_diag_line_numbers;
#[path = "issues_3000_3199/issue3183_redirect_and_eof_lines.rs"]
mod issue3183_redirect_and_eof_lines;
#[path = "issues_3000_3199/issue3184_compound_diagnostic_faces.rs"]
mod issue3184_compound_diagnostic_faces;
#[path = "issues_3000_3199/issue3184_if_arith_eof_attribution.rs"]
mod issue3184_if_arith_eof_attribution;
#[path = "issues_3000_3199/issue3185_help_listing_column_major.rs"]
mod issue3185_help_listing_column_major;
#[path = "issues_3000_3199/issue3186_readonly_export_invalid_ident_compound.rs"]
mod issue3186_readonly_export_invalid_ident_compound;
#[path = "issues_3000_3199/issue3189_extglob_quoted_bracket_literal.rs"]
mod issue3189_extglob_quoted_bracket_literal;
#[path = "issues_3000_3199/issue3191_read_ra_byte_domain.rs"]
mod issue3191_read_ra_byte_domain;
#[path = "issues_3000_3199/issue3192_array_junction_single_quote_suffix.rs"]
mod issue3192_array_junction_single_quote_suffix;
#[path = "issues_3000_3199/issue3194_bind_x_list_order.rs"]
mod issue3194_bind_x_list_order;
#[path = "issues_3000_3199/issue3195_heredoc_fd_limit.rs"]
mod issue3195_heredoc_fd_limit;
#[path = "issues_3000_3199/issue3196_pushd_cdpath_regressions.rs"]
mod issue3196_pushd_cdpath_regressions;
#[path = "issues_3000_3199/issue3197_pushd_double_slash_regressions.rs"]
mod issue3197_pushd_double_slash_regressions;
#[path = "issues_3000_3199/issue3198_deleted_cwd_spawn.rs"]
mod issue3198_deleted_cwd_spawn;
#[path = "issues_3000_3199/issue3199_arith_subscript_dollar_unbound.rs"]
mod issue3199_arith_subscript_dollar_unbound;

#[path = "issues_3400_3599/issue3402_pipeline_stage_stderr_fd_table.rs"]
mod issue3402_pipeline_stage_stderr_fd_table;
#[path = "issues_3400_3599/issue3403_sequential_dup_snapshot.rs"]
mod issue3403_sequential_dup_snapshot;
#[path = "issues_3400_3599/issue3404_comsub_reprint_redirection.rs"]
mod issue3404_comsub_reprint_redirection;
#[path = "issues_3400_3599/issue3405_eof_error_selection.rs"]
mod issue3405_eof_error_selection;
#[path = "issues_3400_3599/issue3406_arith_fd0_redirect_line.rs"]
mod issue3406_arith_fd0_redirect_line;
#[path = "issues_3400_3599/issue3408_declare_p_merged_order_regressions.rs"]
mod issue3408_declare_p_merged_order_regressions;
#[path = "issues_3400_3599/issue3408_declare_p_merged_stream_order.rs"]
mod issue3408_declare_p_merged_stream_order;
#[path = "issues_3400_3599/issue3409_exit_trap_pipeline_element_regressions.rs"]
mod issue3409_exit_trap_pipeline_element_regressions;
#[path = "issues_3400_3599/issue3410_set_double_dash_scan.rs"]
mod issue3410_set_double_dash_scan;
#[path = "issues_3400_3599/issue3413_bash_argv0_empty_import.rs"]
mod issue3413_bash_argv0_empty_import;
#[path = "issues_3400_3599/issue3414_command_help_prologue_gate.rs"]
mod issue3414_command_help_prologue_gate;
#[path = "issues_3400_3599/issue3415_nonshell_shebang_direct_exec.rs"]
mod issue3415_nonshell_shebang_direct_exec;
#[path = "issues_3400_3599/issue3416_cp_stat_classification.rs"]
mod issue3416_cp_stat_classification;
#[path = "issues_3400_3599/issue3420_bg_spawn_deleted_cwd_anchor.rs"]
mod issue3420_bg_spawn_deleted_cwd_anchor;
#[path = "issues_3400_3599/issue3421_readonly_pwd_bind_family.rs"]
mod issue3421_readonly_pwd_bind_family;
#[path = "issues_3400_3599/issue3421_readonly_pwd_pushd_cd.rs"]
mod issue3421_readonly_pwd_pushd_cd;
#[path = "issues_3400_3599/issue3425_chmod_stat_classification.rs"]
mod issue3425_chmod_stat_classification;
#[path = "issues_3400_3599/issue3428_cond_continuation_redirect_line.rs"]
mod issue3428_cond_continuation_redirect_line;
#[path = "issues_3400_3599/issue3429_set_u_arith_redirect_nounset.rs"]
mod issue3429_set_u_arith_redirect_nounset;
#[path = "issues_3400_3599/issue3432_test_fd_identity.rs"]
mod issue3432_test_fd_identity;
#[path = "issues_3400_3599/issue3433_bad_substitution_pua_leak.rs"]
mod issue3433_bad_substitution_pua_leak;
#[path = "issues_3400_3599/issue3434_pipeline_builtin_diagnostic_order.rs"]
mod issue3434_pipeline_builtin_diagnostic_order;
#[path = "issues_3400_3599/issue3435_dollar_paren_backquote_quote.rs"]
mod issue3435_dollar_paren_backquote_quote;
#[path = "issues_3400_3599/issue3441_bad_subst_diag_word_regressions.rs"]
mod issue3441_bad_subst_diag_word_regressions;
#[path = "issues_3400_3599/issue3448_chmod_apply_dead_cwd.rs"]
mod issue3448_chmod_apply_dead_cwd;
#[path = "issues_3400_3599/issue3453_printf_pass_abort.rs"]
mod issue3453_printf_pass_abort;
#[path = "issues_3400_3599/issue3454_compound_redirect_nounset.rs"]
mod issue3454_compound_redirect_nounset;
#[path = "issues_3400_3599/issue3456_prefix_arith_pipeline.rs"]
mod issue3456_prefix_arith_pipeline;
#[path = "issues_3400_3599/issue3457_init_file_enoent_silent.rs"]
mod issue3457_init_file_enoent_silent;
#[path = "issues_3400_3599/issue3467_windows_ctrl_z_stop_regressions.rs"]
mod issue3467_windows_ctrl_z_stop_regressions;
#[path = "issues_3400_3599/issue3475_coproc_child_broken_pipe_regressions.rs"]
mod issue3475_coproc_child_broken_pipe_regressions;
#[path = "issues_3400_3599/issue3487_bare_declare_function_listing_regressions.rs"]
mod issue3487_bare_declare_function_listing_regressions;
#[path = "issues_3400_3599/issue3488_bats_timeout_real_sleep.rs"]
mod issue3488_bats_timeout_real_sleep;
#[path = "issues_3400_3599/issue3489_read_byte_domain_carriers.rs"]
mod issue3489_read_byte_domain_carriers;
#[path = "issues_3400_3599/issue3491_numbered_fd_output_procsub.rs"]
mod issue3491_numbered_fd_output_procsub;
#[path = "issues_3400_3599/issue3494_declare_empty_subscript_creates_array.rs"]
mod issue3494_declare_empty_subscript_creates_array;
#[path = "issues_3400_3599/issue3495_digit_compound_parse_error.rs"]
mod issue3495_digit_compound_parse_error;
#[path = "issues_3400_3599/issue3496_arith_nounset_read_points.rs"]
mod issue3496_arith_nounset_read_points;
#[path = "issues_3400_3599/issue3499_bad_substitution_pipeline_discard.rs"]
mod issue3499_bad_substitution_pipeline_discard;
#[path = "issues_3400_3599/issue3500_compound_elem_diag_word.rs"]
mod issue3500_compound_elem_diag_word;
#[path = "issues_3400_3599/issue3501_pattern_word_silent.rs"]
mod issue3501_pattern_word_silent;
#[path = "issues_3400_3599/issue3502_funsub_bad_substitution_scan.rs"]
mod issue3502_funsub_bad_substitution_scan;
#[path = "issues_3400_3599/issue3502_question_error_bad_substitution_word.rs"]
mod issue3502_question_error_bad_substitution_word;
#[path = "issues_3400_3599/issue3505_numbered_append_redirect_procsub.rs"]
mod issue3505_numbered_append_redirect_procsub;
#[path = "issues_3400_3599/issue3517_shellopts_import_export.rs"]
mod issue3517_shellopts_import_export;
#[path = "issues_3400_3599/issue3521_unset_nameref_assoc_quote_key_regressions.rs"]
mod issue3521_unset_nameref_assoc_quote_key_regressions;
#[path = "issues_3400_3599/issue3522_unset_indexed_backquote_subscript.rs"]
mod issue3522_unset_indexed_backquote_subscript;
#[path = "issues_3400_3599/issue3522_unset_indexed_backtick_key_regressions.rs"]
mod issue3522_unset_indexed_backtick_key_regressions;
#[path = "issues_3400_3599/issue3529_local_p_operand_order.rs"]
mod issue3529_local_p_operand_order;
#[path = "issues_3400_3599/issue3533_export_readonly_attr.rs"]
mod issue3533_export_readonly_attr;
#[path = "issues_3400_3599/issue3534_imported_bash_managed_vars.rs"]
mod issue3534_imported_bash_managed_vars;
#[path = "issues_3400_3599/issue3535_history_comment_char_sticky.rs"]
mod issue3535_history_comment_char_sticky;
#[path = "issues_3400_3599/issue3540_3541_nounset_comsub_subscript.rs"]
mod issue3540_3541_nounset_comsub_subscript;
#[path = "issues_3400_3599/issue3542_ps4_question_error.rs"]
mod issue3542_ps4_question_error;
#[path = "issues_3400_3599/issue3543_bad_substitution_comsub_canonical.rs"]
mod issue3543_bad_substitution_comsub_canonical;
#[path = "issues_3400_3599/issue3545_regex_operand_carrier_bytes.rs"]
mod issue3545_regex_operand_carrier_bytes;
#[path = "issues_3400_3599/issue3546_bracket_carrier_bytes_regressions.rs"]
mod issue3546_bracket_carrier_bytes_regressions;
#[path = "issues_3400_3599/issue3550_pipeline_spawn_failure.rs"]
mod issue3550_pipeline_spawn_failure;
#[path = "issues_3400_3599/issue3551_hash_chkdot.rs"]
mod issue3551_hash_chkdot;
#[path = "issues_3400_3599/issue3553_err_trap_lineno.rs"]
mod issue3553_err_trap_lineno;
#[path = "issues_3400_3599/issue3557_quoted_compound_marker_regressions.rs"]
mod issue3557_quoted_compound_marker_regressions;
#[path = "issues_3400_3599/issue3560_numbered_fd_close_delivery.rs"]
mod issue3560_numbered_fd_close_delivery;
#[path = "issues_3400_3599/issue3563_arith_nounset_residuals.rs"]
mod issue3563_arith_nounset_residuals;
#[path = "issues_3400_3599/issue3566_prefix_stdout_with_stderr.rs"]
mod issue3566_prefix_stdout_with_stderr;
#[path = "issues_3400_3599/issue3570_startup_pwd_backslash.rs"]
mod issue3570_startup_pwd_backslash;
#[path = "issues_3400_3599/issue3573_dynamic_name_severing.rs"]
mod issue3573_dynamic_name_severing;
#[path = "issues_3400_3599/issue3573_unset_dynamic_assoc.rs"]
mod issue3573_unset_dynamic_assoc;
#[path = "issues_3400_3599/issue3574_cd_deleted_cwd_chdir_diag.rs"]
mod issue3574_cd_deleted_cwd_chdir_diag;
#[path = "issues_3400_3599/issue3575_posix_pwd_same_file.rs"]
mod issue3575_posix_pwd_same_file;
#[path = "issues_3400_3599/issue3578_dual_heredoc_under_limit.rs"]
mod issue3578_dual_heredoc_under_limit;
#[path = "issues_3400_3599/issue3578_exec_multi_heredoc.rs"]
mod issue3578_exec_multi_heredoc;
#[path = "issues_3400_3599/issue3581_quoted_removal_gate_regressions.rs"]
mod issue3581_quoted_removal_gate_regressions;
#[path = "issues_3400_3599/issue3581_star_join_quoted_null.rs"]
mod issue3581_star_join_quoted_null;
#[path = "issues_3400_3599/issue3582_unset_indexed_tilde_token.rs"]
mod issue3582_unset_indexed_tilde_token;
