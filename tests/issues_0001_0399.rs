#[path = "common/bash_command.rs"]
mod bash_command;

#[path = "issues_0001_0399/issue0015_0066_0236_0239_glob_expand_regressions.rs"]
mod issue0015_0066_0236_0239_glob_expand_regressions;
#[path = "issues_0001_0399/issue0067_0150_0208_0209_0212_expand_state_regressions.rs"]
mod issue0067_0150_0208_0209_0212_expand_state_regressions;
#[path = "issues_0001_0399/issue0069_0169_0192_0289_comsub_capture_regressions.rs"]
mod issue0069_0169_0192_0289_comsub_capture_regressions;
#[path = "issues_0001_0399/issue0074_1383_lastpipe_pipestatus_regressions.rs"]
mod issue0074_1383_lastpipe_pipestatus_regressions;
#[path = "issues_0001_0399/issue0077_0183_0189_0272_0409_0410_1009_declare_regressions.rs"]
mod issue0077_0183_0189_0272_0409_0410_1009_declare_regressions;
#[path = "issues_0001_0399/issue0085_0086_0088_0290_trap_diag_regressions.rs"]
mod issue0085_0086_0088_0290_trap_diag_regressions;
#[path = "issues_0001_0399/issue0113_0137_0216_0263_0264_0266_redir_fd_regressions.rs"]
mod issue0113_0137_0216_0263_0264_0266_redir_fd_regressions;
#[path = "issues_0001_0399/issue0126_0127_0128_0129_0142_0143_0244_0248_parse_regressions.rs"]
mod issue0126_0127_0128_0129_0142_0143_0244_0248_parse_regressions;
#[path = "issues_0001_0399/issue0133_0146_1375_1376_1378_1397_builtin_opts_regressions.rs"]
mod issue0133_0146_1375_1376_1378_1397_builtin_opts_regressions;
#[path = "issues_0001_0399/issue0134_0152_0167_0173_0271_0934_1144_diag_regressions.rs"]
mod issue0134_0152_0167_0173_0271_0934_1144_diag_regressions;
#[path = "issues_0001_0399/issue0151_0741_1098_shell_state_regressions.rs"]
mod issue0151_0741_1098_shell_state_regressions;
#[path = "issues_0001_0399/issue0171_0172_0253_0599_1084_invocation_regressions.rs"]
mod issue0171_0172_0253_0599_1084_invocation_regressions;
#[path = "issues_0001_0399/issue100_subshell_cwd_regressions.rs"]
mod issue100_subshell_cwd_regressions;
#[path = "issues_0001_0399/issue106_107_108_regressions.rs"]
mod issue106_107_108_regressions;
#[path = "issues_0001_0399/issue120_fndef_inline_comment.rs"]
mod issue120_fndef_inline_comment;
#[path = "issues_0001_0399/issue124_eval_quote_marker.rs"]
mod issue124_eval_quote_marker;
#[path = "issues_0001_0399/issue144_merged_stream_order.rs"]
mod issue144_merged_stream_order;
#[path = "issues_0001_0399/issue148_glob_in_compound_array_assignment.rs"]
mod issue148_glob_in_compound_array_assignment;
#[path = "issues_0001_0399/issue153_single_quote_contexts_regressions.rs"]
mod issue153_single_quote_contexts_regressions;
#[path = "issues_0001_0399/issue154_comsub_fatal_expansion_status.rs"]
mod issue154_comsub_fatal_expansion_status;
#[path = "issues_0001_0399/issue158_pipeline_drain_deadlock.rs"]
mod issue158_pipeline_drain_deadlock;
#[path = "issues_0001_0399/issue160_unclosed_quote_command_string.rs"]
mod issue160_unclosed_quote_command_string;
#[path = "issues_0001_0399/issue162_tmpdir_child_boundary.rs"]
mod issue162_tmpdir_child_boundary;
#[path = "issues_0001_0399/issue165_cat_pipe_reader_options.rs"]
mod issue165_cat_pipe_reader_options;
#[path = "issues_0001_0399/issue166_tr_pipeline_options.rs"]
mod issue166_tr_pipeline_options;
#[path = "issues_0001_0399/issue177_virtual_root_operand_exe_resolution.rs"]
mod issue177_virtual_root_operand_exe_resolution;
#[path = "issues_0001_0399/issue182_locale_resurrection_regressions.rs"]
mod issue182_locale_resurrection_regressions;
#[path = "issues_0001_0399/issue186_case_fallthrough_perf_regressions.rs"]
mod issue186_case_fallthrough_perf_regressions;
#[path = "issues_0001_0399/issue191_exec_shebang_comsub_regressions.rs"]
mod issue191_exec_shebang_comsub_regressions;
#[path = "issues_0001_0399/issue200_unbound_variable_name_regressions.rs"]
mod issue200_unbound_variable_name_regressions;
#[path = "issues_0001_0399/issue201_alias_parse_time_regressions.rs"]
mod issue201_alias_parse_time_regressions;
#[path = "issues_0001_0399/issue202_declare_f_redirect_regressions.rs"]
mod issue202_declare_f_redirect_regressions;
#[path = "issues_0001_0399/issue203_204_source_syntax_error_regressions.rs"]
mod issue203_204_source_syntax_error_regressions;
#[path = "issues_0001_0399/issue246_declare_i_array_regressions.rs"]
mod issue246_declare_i_array_regressions;
#[path = "issues_0001_0399/issue275_read_empty_line_regressions.rs"]
mod issue275_read_empty_line_regressions;
#[path = "issues_0001_0399/issue276_read_fd0_file_loop_regressions.rs"]
mod issue276_read_fd0_file_loop_regressions;
#[path = "issues_0001_0399/issue277_read_carrier_domain_regressions.rs"]
mod issue277_read_carrier_domain_regressions;
#[path = "issues_0001_0399/issue279_read_dup_stdin_regressions.rs"]
mod issue279_read_dup_stdin_regressions;
#[path = "issues_0001_0399/issue280_read_timeout_regressions.rs"]
mod issue280_read_timeout_regressions;
#[path = "issues_0001_0399/issue282_eval_probe_comment_regressions.rs"]
mod issue282_eval_probe_comment_regressions;
#[path = "issues_0001_0399/issue282_scanner_comment_regressions.rs"]
mod issue282_scanner_comment_regressions;
#[path = "issues_0001_0399/issue282_stty_console_regressions.rs"]
mod issue282_stty_console_regressions;
#[path = "issues_0001_0399/issue294_background_serialization_regressions.rs"]
mod issue294_background_serialization_regressions;
#[path = "issues_0001_0399/issue294_separator_family_regressions.rs"]
mod issue294_separator_family_regressions;
#[path = "issues_0001_0399/issue297_300_interactive_init_regressions.rs"]
mod issue297_300_interactive_init_regressions;
#[path = "issues_0001_0399/issue298_299_array_fieldsplit_regressions.rs"]
mod issue298_299_array_fieldsplit_regressions;
#[path = "issues_0001_0399/issue301_303_storage_literal_regressions.rs"]
mod issue301_303_storage_literal_regressions;
#[path = "issues_0001_0399/issue302_304_regressions.rs"]
mod issue302_304_regressions;
#[path = "issues_0001_0399/issue305_comsub_delimiter_regressions.rs"]
mod issue305_comsub_delimiter_regressions;
#[path = "issues_0001_0399/issue305_regressions.rs"]
mod issue305_regressions;
#[path = "issues_0001_0399/issue306_regressions.rs"]
mod issue306_regressions;
#[path = "issues_0001_0399/issue307_regressions.rs"]
mod issue307_regressions;
#[path = "issues_0001_0399/issue308_regressions.rs"]
mod issue308_regressions;
#[path = "issues_0001_0399/issue311_nounset_pattern_regressions.rs"]
mod issue311_nounset_pattern_regressions;
#[path = "issues_0001_0399/issue312_interactive_noedit_defaults_regressions.rs"]
mod issue312_interactive_noedit_defaults_regressions;
#[path = "issues_0001_0399/issue313_globignore_empty_regressions.rs"]
mod issue313_globignore_empty_regressions;
#[path = "issues_0001_0399/issue314_nested_funcdef_loop_regressions.rs"]
mod issue314_nested_funcdef_loop_regressions;
#[path = "issues_0001_0399/issue315_guard_alternate_regressions.rs"]
mod issue315_guard_alternate_regressions;
#[path = "issues_0001_0399/issue316_for_list_glob_regressions.rs"]
mod issue316_for_list_glob_regressions;
#[path = "issues_0001_0399/issue316_quoted_head_glob_residue.rs"]
mod issue316_quoted_head_glob_residue;
#[path = "issues_0001_0399/issue318_eval_eof_diagnostics.rs"]
mod issue318_eval_eof_diagnostics;
#[path = "issues_0001_0399/issue319_comsub_unbound_order.rs"]
mod issue319_comsub_unbound_order;
#[path = "issues_0001_0399/issue320_comsub_heredoc_redirect.rs"]
mod issue320_comsub_heredoc_redirect;
#[path = "issues_0001_0399/issue321_underscore_regressions.rs"]
mod issue321_underscore_regressions;
#[path = "issues_0001_0399/issue322_cond_regexp_hash_regressions.rs"]
mod issue322_cond_regexp_hash_regressions;
#[path = "issues_0001_0399/issue323_patsub_ansi_c_regressions.rs"]
mod issue323_patsub_ansi_c_regressions;
#[path = "issues_0001_0399/issue324_mapfile_redirect_regressions.rs"]
mod issue324_mapfile_redirect_regressions;
#[path = "issues_0001_0399/issue325_bare_readwrite_procsub_regressions.rs"]
mod issue325_bare_readwrite_procsub_regressions;
#[path = "issues_0001_0399/issue326_printf_time_strftime_regressions.rs"]
mod issue326_printf_time_strftime_regressions;
#[path = "issues_0001_0399/issue327_empty_brace_body_regressions.rs"]
mod issue327_empty_brace_body_regressions;
#[path = "issues_0001_0399/issue328_tmpdir_startup_pollution_regressions.rs"]
mod issue328_tmpdir_startup_pollution_regressions;
#[path = "issues_0001_0399/issue330_pipeline_function_dollar_at_regressions.rs"]
mod issue330_pipeline_function_dollar_at_regressions;
#[path = "issues_0001_0399/issue331_posix_path_forms.rs"]
mod issue331_posix_path_forms;
#[path = "issues_0001_0399/issue332_extglob_gate_paren_regressions.rs"]
mod issue332_extglob_gate_paren_regressions;
#[path = "issues_0001_0399/issue334_errors8_command_posix_abort_regressions.rs"]
mod issue334_errors8_command_posix_abort_regressions;
#[path = "issues_0001_0399/issue335_nested_comsub_capture_stack.rs"]
mod issue335_nested_comsub_capture_stack;
#[path = "issues_0001_0399/issue336_subshell_empty_case_regressions.rs"]
mod issue336_subshell_empty_case_regressions;
#[path = "issues_0001_0399/issue337_342_expansion_arith_regressions.rs"]
mod issue337_342_expansion_arith_regressions;
#[path = "issues_0001_0399/issue339_340_procsub_admission_regressions.rs"]
mod issue339_340_procsub_admission_regressions;
#[path = "issues_0001_0399/issue343_345_trap_regressions.rs"]
mod issue343_345_trap_regressions;
#[path = "issues_0001_0399/issue345_shell_writer_sigpipe.rs"]
mod issue345_shell_writer_sigpipe;
#[path = "issues_0001_0399/issue346_348_shopt_set_regressions.rs"]
mod issue346_348_shopt_set_regressions;
#[path = "issues_0001_0399/issue349_350_extglob_regressions.rs"]
mod issue349_350_extglob_regressions;
#[path = "issues_0001_0399/issue351_356_platform_singles_regressions.rs"]
mod issue351_356_platform_singles_regressions;
#[path = "issues_0001_0399/issue352_coproc_reap_regressions.rs"]
mod issue352_coproc_reap_regressions;
#[path = "issues_0001_0399/issue353_ansi_u_readtime_locale_regressions.rs"]
mod issue353_ansi_u_readtime_locale_regressions;
#[path = "issues_0001_0399/issue354_carrier_comsub_regressions.rs"]
mod issue354_carrier_comsub_regressions;
#[path = "issues_0001_0399/issue355_procsub_dev_fd_form_regressions.rs"]
mod issue355_procsub_dev_fd_form_regressions;
#[path = "issues_0001_0399/issue357_signal_mailbox_split.rs"]
mod issue357_signal_mailbox_split;
#[path = "issues_0001_0399/issue358_set_bundled_flags_regressions.rs"]
mod issue358_set_bundled_flags_regressions;
#[path = "issues_0001_0399/issue359_colon_redirect_regressions.rs"]
mod issue359_colon_redirect_regressions;
#[path = "issues_0001_0399/issue360_parser_overlax_regressions.rs"]
mod issue360_parser_overlax_regressions;
#[path = "issues_0001_0399/issue361_extglob_off_bang_paren_regressions.rs"]
mod issue361_extglob_off_bang_paren_regressions;
#[path = "issues_0001_0399/issue362_comsub_redirect_capture_regressions.rs"]
mod issue362_comsub_redirect_capture_regressions;
#[path = "issues_0001_0399/issue363_external_script_isolation_regressions.rs"]
mod issue363_external_script_isolation_regressions;
#[path = "issues_0001_0399/issue364_assignment_procsub_rescan_regressions.rs"]
mod issue364_assignment_procsub_rescan_regressions;
#[path = "issues_0001_0399/issue367_alias_line_hygiene_regressions.rs"]
mod issue367_alias_line_hygiene_regressions;
#[path = "issues_0001_0399/issue368_comsub_fd_visibility.rs"]
mod issue368_comsub_fd_visibility;
#[path = "issues_0001_0399/issue369_quoted_compound_element_glob_regressions.rs"]
mod issue369_quoted_compound_element_glob_regressions;
#[path = "issues_0001_0399/issue370_external_exec_fd_bindings.rs"]
mod issue370_external_exec_fd_bindings;
#[path = "issues_0001_0399/issue371_assoc_assignment_transform.rs"]
mod issue371_assoc_assignment_transform;
#[path = "issues_0001_0399/issue372_case_pattern_keyword_admission.rs"]
mod issue372_case_pattern_keyword_admission;
#[path = "issues_0001_0399/issue376_adjacent_arith_comsub_regressions.rs"]
mod issue376_adjacent_arith_comsub_regressions;
#[path = "issues_0001_0399/issue377_unquoted_at_list_fanout_glob_regressions.rs"]
mod issue377_unquoted_at_list_fanout_glob_regressions;
#[path = "issues_0001_0399/issue379_ansic_blank_between_comsubs_regressions.rs"]
mod issue379_ansic_blank_between_comsubs_regressions;
#[path = "issues_0001_0399/issue381_empty_case_stray_delimiter_regressions.rs"]
mod issue381_empty_case_stray_delimiter_regressions;
#[path = "issues_0001_0399/issue382_hardkilled_lingerer_sigpipe_status.rs"]
mod issue382_hardkilled_lingerer_sigpipe_status;
#[path = "issues_0001_0399/issue383_inline_wc_transport_bytes.rs"]
mod issue383_inline_wc_transport_bytes;
#[path = "issues_0001_0399/issue383_posix_roundtrip_stickiness.rs"]
mod issue383_posix_roundtrip_stickiness;
#[path = "issues_0001_0399/issue384_comsub_ansic_escaped_quote_regressions.rs"]
mod issue384_comsub_ansic_escaped_quote_regressions;
#[path = "issues_0001_0399/issue385_case_pipeline_stage_regressions.rs"]
mod issue385_case_pipeline_stage_regressions;
#[path = "issues_0001_0399/issue386_wordlist_extglob_gate_regressions.rs"]
mod issue386_wordlist_extglob_gate_regressions;
#[path = "issues_0001_0399/issue387_coproc_stdout_leak_regressions.rs"]
mod issue387_coproc_stdout_leak_regressions;
#[path = "issues_0001_0399/issue388_function_head_comment_regressions.rs"]
mod issue388_function_head_comment_regressions;
#[path = "issues_0001_0399/issue389_compound_extglob_on_regressions.rs"]
mod issue389_compound_extglob_on_regressions;
#[path = "issues_0001_0399/issue390_parse_error_wording_regressions.rs"]
mod issue390_parse_error_wording_regressions;
#[path = "issues_0001_0399/issue391_compound_bracket_elements_regressions.rs"]
mod issue391_compound_bracket_elements_regressions;
#[path = "issues_0001_0399/issue392_cd_redirect_pwd_vars_regressions.rs"]
mod issue392_cd_redirect_pwd_vars_regressions;
#[path = "issues_0001_0399/issue392_command_appears_after_miss.rs"]
mod issue392_command_appears_after_miss;
#[path = "issues_0001_0399/issue393_prompt_command_number_regressions.rs"]
mod issue393_prompt_command_number_regressions;
#[path = "issues_0001_0399/issue394_compound_combined_procsub_regressions.rs"]
mod issue394_compound_combined_procsub_regressions;
#[path = "issues_0001_0399/issue395_break_continue_zero_regressions.rs"]
mod issue395_break_continue_zero_regressions;
#[path = "issues_0001_0399/issue396_source_procsub_regressions.rs"]
mod issue396_source_procsub_regressions;
#[path = "issues_0001_0399/issue59_cli.rs"]
mod issue59_cli;
#[path = "issues_0001_0399/issue70_subshell_trap_regressions.rs"]
mod issue70_subshell_trap_regressions;
#[path = "issues_0001_0399/issue71_comsub_regressions.rs"]
mod issue71_comsub_regressions;
#[path = "issues_0001_0399/issue93_builtin_stage_external_leak.rs"]
mod issue93_builtin_stage_external_leak;

#[path = "issues_0400_0599/issue413_caseerr_batch2_regressions.rs"]
mod issue413_caseerr_batch2_regressions;
#[path = "issues_0400_0599/issue414_posix_reserved_word_alias_regressions.rs"]
mod issue414_posix_reserved_word_alias_regressions;
#[path = "issues_0400_0599/issue415_external_cat_option_regressions.rs"]
mod issue415_external_cat_option_regressions;
#[path = "issues_0400_0599/issue416_417_comsub_single_quote_regressions.rs"]
mod issue416_417_comsub_single_quote_regressions;
#[path = "issues_0400_0599/issue419_console_repl_channel_regressions.rs"]
mod issue419_console_repl_channel_regressions;
#[path = "issues_0400_0599/issue419_real_readline_regressions.rs"]
mod issue419_real_readline_regressions;
#[path = "issues_0400_0599/issue421_prompt_username_env_independent_regressions.rs"]
mod issue421_prompt_username_env_independent_regressions;
#[path = "issues_0400_0599/issue423_interactive_cd_child_cwd_regressions.rs"]
mod issue423_interactive_cd_child_cwd_regressions;
#[path = "issues_0400_0599/issue424_redirect_extglob_interactive_parse.rs"]
mod issue424_redirect_extglob_interactive_parse;
#[path = "issues_0400_0599/issue426_sourced_exit_regressions.rs"]
mod issue426_sourced_exit_regressions;
#[path = "issues_0400_0599/issue427_complete_dashed_funcname_regressions.rs"]
mod issue427_complete_dashed_funcname_regressions;
#[path = "issues_0400_0599/issue428_assign_default_split_regressions.rs"]
mod issue428_assign_default_split_regressions;
#[path = "issues_0400_0599/issue429_pipeline_stdin_redirect_regressions.rs"]
mod issue429_pipeline_stdin_redirect_regressions;
#[path = "issues_0400_0599/issue431_prompt_marker_render_regressions.rs"]
mod issue431_prompt_marker_render_regressions;
#[path = "issues_0400_0599/issue431_readline_surface_regressions.rs"]
mod issue431_readline_surface_regressions;
#[path = "issues_0400_0599/issue432_compound_quoted_default_regressions.rs"]
mod issue432_compound_quoted_default_regressions;
#[path = "issues_0400_0599/issue433_prompt_command_exit_regressions.rs"]
mod issue433_prompt_command_exit_regressions;
#[path = "issues_0400_0599/issue434_bridge_control_byte_regressions.rs"]
mod issue434_bridge_control_byte_regressions;
#[path = "issues_0400_0599/issue435_multiline_dparen_regressions.rs"]
mod issue435_multiline_dparen_regressions;
#[path = "issues_0400_0599/issue436_inherited_stdin_stage_gate_regressions.rs"]
mod issue436_inherited_stdin_stage_gate_regressions;
#[path = "issues_0400_0599/issue438_procsub_fd_arg_regressions.rs"]
mod issue438_procsub_fd_arg_regressions;
#[path = "issues_0400_0599/issue439_err_trap_indirect_expansion.rs"]
mod issue439_err_trap_indirect_expansion;
#[path = "issues_0400_0599/issue440_broken_pipe_shell_survival.rs"]
mod issue440_broken_pipe_shell_survival;
#[path = "issues_0400_0599/issue443_func_line_trailing_tokens.rs"]
mod issue443_func_line_trailing_tokens;
#[path = "issues_0400_0599/issue451_source_parse_discard_regressions.rs"]
mod issue451_source_parse_discard_regressions;
#[path = "issues_0400_0599/issue460_terminator_less_then_regressions.rs"]
mod issue460_terminator_less_then_regressions;
#[path = "issues_0400_0599/issue461_regexp_rhs_reserved_word_regressions.rs"]
mod issue461_regexp_rhs_reserved_word_regressions;
#[path = "issues_0400_0599/issue462_funcdef_name_cmdsub_regressions.rs"]
mod issue462_funcdef_name_cmdsub_regressions;
#[path = "issues_0400_0599/issue463_multiline_procsub_word_regressions.rs"]
mod issue463_multiline_procsub_word_regressions;
#[path = "issues_0400_0599/issue481_bare_drive_command_regressions.rs"]
mod issue481_bare_drive_command_regressions;
#[path = "issues_0400_0599/issue485_comsub_status_propagation.rs"]
mod issue485_comsub_status_propagation;
#[path = "issues_0400_0599/issue485_comsub_status_word_propagation.rs"]
mod issue485_comsub_status_word_propagation;
#[path = "issues_0400_0599/issue493_du_is_external_residual.rs"]
mod issue493_du_is_external_residual;
#[path = "issues_0400_0599/issue503_dolbrace_walker_regressions.rs"]
mod issue503_dolbrace_walker_regressions;
#[path = "issues_0400_0599/issue505_multiline_cond_folded_arith_regressions.rs"]
mod issue505_multiline_cond_folded_arith_regressions;
#[path = "issues_0400_0599/issue507_errexit_body_andor_regressions.rs"]
mod issue507_errexit_body_andor_regressions;
#[path = "issues_0400_0599/issue508_stdin_parse_error_status_regressions.rs"]
mod issue508_stdin_parse_error_status_regressions;
#[path = "issues_0400_0599/issue509_dirstack_usage_status_regressions.rs"]
mod issue509_dirstack_usage_status_regressions;
#[path = "issues_0400_0599/issue510_printf_write_error_status_regressions.rs"]
mod issue510_printf_write_error_status_regressions;
#[path = "issues_0400_0599/issue511_cat_quoted_operand_regressions.rs"]
mod issue511_cat_quoted_operand_regressions;
#[path = "issues_0400_0599/issue512_dollar_paren_cmdsub_fallback_regressions.rs"]
mod issue512_dollar_paren_cmdsub_fallback_regressions;
#[path = "issues_0400_0599/issue513_comsub_comment_close_regressions.rs"]
mod issue513_comsub_comment_close_regressions;
#[path = "issues_0400_0599/issue514_pipeline_ambiguous_redirect_regressions.rs"]
mod issue514_pipeline_ambiguous_redirect_regressions;
#[path = "issues_0400_0599/issue515_backtick_parse_error_recovery_regressions.rs"]
mod issue515_backtick_parse_error_recovery_regressions;
#[path = "issues_0400_0599/issue516_command_position_paren_regressions.rs"]
mod issue516_command_position_paren_regressions;
#[path = "issues_0400_0599/issue517_xtrace_case_word_regressions.rs"]
mod issue517_xtrace_case_word_regressions;
#[path = "issues_0400_0599/issue518_redirect_message_regressions.rs"]
mod issue518_redirect_message_regressions;
#[path = "issues_0400_0599/issue519_caller_stack_limit_regressions.rs"]
mod issue519_caller_stack_limit_regressions;
#[path = "issues_0400_0599/issue519_dev_tty_redirect_regressions.rs"]
mod issue519_dev_tty_redirect_regressions;
#[path = "issues_0400_0599/issue520_err_trap_display_inheritance_regressions.rs"]
mod issue520_err_trap_display_inheritance_regressions;
#[path = "issues_0400_0599/issue521_cr_retention_regressions.rs"]
mod issue521_cr_retention_regressions;
#[path = "issues_0400_0599/issue521_extdebug_debug_skip_regressions.rs"]
mod issue521_extdebug_debug_skip_regressions;
#[path = "issues_0400_0599/issue522_syntax_error_echo_regressions.rs"]
mod issue522_syntax_error_echo_regressions;
#[path = "issues_0400_0599/issue523_compgen_quoted_tilde_regressions.rs"]
mod issue523_compgen_quoted_tilde_regressions;
#[path = "issues_0400_0599/issue524_trap_exit_unwind_regressions.rs"]
mod issue524_trap_exit_unwind_regressions;
#[path = "issues_0400_0599/issue525_pipeline_stage_redirect_regressions.rs"]
mod issue525_pipeline_stage_redirect_regressions;
#[path = "issues_0400_0599/issue526_sigquit_noninteractive_ignore.rs"]
mod issue526_sigquit_noninteractive_ignore;
#[path = "issues_0400_0599/issue527_restricted_shell_entry.rs"]
mod issue527_restricted_shell_entry;
#[path = "issues_0400_0599/issue528_readonly_attr_change_refused.rs"]
mod issue528_readonly_attr_change_refused;
#[path = "issues_0400_0599/issue529_indirect_declared_unset_regressions.rs"]
mod issue529_indirect_declared_unset_regressions;
#[path = "issues_0400_0599/issue530_declare_na_drops_nameref.rs"]
mod issue530_declare_na_drops_nameref;
#[path = "issues_0400_0599/issue531_err_trap_single_fire.rs"]
mod issue531_err_trap_single_fire;
#[path = "issues_0400_0599/issue532_unclosed_brace_subscript_regressions.rs"]
mod issue532_unclosed_brace_subscript_regressions;
#[path = "issues_0400_0599/issue533_arith_dollar_brace_regressions.rs"]
mod issue533_arith_dollar_brace_regressions;
#[path = "issues_0400_0599/issue534_export_array_env_regressions.rs"]
mod issue534_export_array_env_regressions;
#[path = "issues_0400_0599/issue535_redirect_nounset_regressions.rs"]
mod issue535_redirect_nounset_regressions;
#[path = "issues_0400_0599/issue536_malformed_subscript_regressions.rs"]
mod issue536_malformed_subscript_regressions;
#[path = "issues_0400_0599/issue537_pwd_posix_persona.rs"]
mod issue537_pwd_posix_persona;
#[path = "issues_0400_0599/issue538_export_tempenv_allexport_regressions.rs"]
mod issue538_export_tempenv_allexport_regressions;
#[path = "issues_0400_0599/issue539_substring_quote_extquote_regressions.rs"]
mod issue539_substring_quote_extquote_regressions;
#[path = "issues_0400_0599/issue540_raw_byte_escape_regressions.rs"]
mod issue540_raw_byte_escape_regressions;
#[path = "issues_0400_0599/issue541_dynamic_variable_regressions.rs"]
mod issue541_dynamic_variable_regressions;
#[path = "issues_0400_0599/issue542_compound_assignment_eof_rc_regressions.rs"]
mod issue542_compound_assignment_eof_rc_regressions;
#[path = "issues_0400_0599/issue543_dollar_bracket_eof_heredoc_cap_regressions.rs"]
mod issue543_dollar_bracket_eof_heredoc_cap_regressions;
#[path = "issues_0400_0599/issue543_dollar_bracket_eof_regressions.rs"]
mod issue543_dollar_bracket_eof_regressions;
#[allow(non_snake_case)]
#[path = "issues_0400_0599/issue544_declare_aA_conflict_regressions.rs"]
mod issue544_declare_aA_conflict_regressions;
#[path = "issues_0400_0599/issue545_procsub_lifetime_xtrace_regressions.rs"]
mod issue545_procsub_lifetime_xtrace_regressions;
#[path = "issues_0400_0599/issue546_trap_semantics_regressions.rs"]
mod issue546_trap_semantics_regressions;
#[path = "issues_0400_0599/issue547_bash_o_listing_regressions.rs"]
mod issue547_bash_o_listing_regressions;
#[path = "issues_0400_0599/issue548_arith_for_carrier_echo_regressions.rs"]
mod issue548_arith_for_carrier_echo_regressions;
#[path = "issues_0400_0599/issue549_jobs_alias_leniency_regressions.rs"]
mod issue549_jobs_alias_leniency_regressions;
#[path = "issues_0400_0599/issue550_job_notice_and_tilde_regressions.rs"]
mod issue550_job_notice_and_tilde_regressions;
#[path = "issues_0400_0599/issue551_message_format_family.rs"]
mod issue551_message_format_family;
#[path = "issues_0400_0599/issue555_file_builtin_family_regressions.rs"]
mod issue555_file_builtin_family_regressions;
#[path = "issues_0400_0599/issue564_operator_procsub_continuation_regressions.rs"]
mod issue564_operator_procsub_continuation_regressions;
#[path = "issues_0400_0599/issue565_empty_fnhead_paren_newline_regressions.rs"]
mod issue565_empty_fnhead_paren_newline_regressions;
#[path = "issues_0400_0599/issue566_bare_drive_root_enoent_regressions.rs"]
mod issue566_bare_drive_root_enoent_regressions;
#[path = "issues_0400_0599/issue575_exec_child_stdin_regressions.rs"]
mod issue575_exec_child_stdin_regressions;
#[path = "issues_0400_0599/issue585_invocation_aware_help_regressions.rs"]
mod issue585_invocation_aware_help_regressions;
#[path = "issues_0400_0599/issue586_stdin_script_on_demand_regressions.rs"]
mod issue586_stdin_script_on_demand_regressions;
#[path = "issues_0400_0599/issue587_pipeline_function_lookup.rs"]
mod issue587_pipeline_function_lookup;
#[path = "issues_0400_0599/issue588_path_starve_lookup_contract.rs"]
mod issue588_path_starve_lookup_contract;
#[path = "issues_0400_0599/issue589_posix_special_fatal_c_exit_regressions.rs"]
mod issue589_posix_special_fatal_c_exit_regressions;
#[path = "issues_0400_0599/issue590_dollar0_invocation_face_regressions.rs"]
mod issue590_dollar0_invocation_face_regressions;
#[path = "issues_0400_0599/issue591_stdin_script_dollar_minus_regressions.rs"]
mod issue591_stdin_script_dollar_minus_regressions;
#[path = "issues_0400_0599/issue592_argv_translation_completeness.rs"]
mod issue592_argv_translation_completeness;
