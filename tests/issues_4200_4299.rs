mod common;
#[path = "issues_4200_4299/issue4200_compound_mixed_quote_elements.rs"]
mod issue4200_compound_mixed_quote_elements;

#[path = "issues_4200_4299/issue4201_walker_escape_pair_regressions.rs"]
mod issue4201_walker_escape_pair_regressions;
#[path = "issues_4200_4299/issue4227_case_syntax_error_token.rs"]
mod issue4227_case_syntax_error_token;
#[path = "issues_4200_4299/issue4247_fc_sole_current_entry.rs"]
mod issue4247_fc_sole_current_entry;
#[path = "issues_4200_4299/issue4248_compound_ansic_operator_rhs.rs"]
mod issue4248_compound_ansic_operator_rhs;
#[path = "issues_4200_4299/issue4252_macos_procsub_output_race.rs"]
mod issue4252_macos_procsub_output_race;
#[path = "issues_4200_4299/issue4254_arith_error_follows_function_stderr_redirect.rs"]
mod issue4254_arith_error_follows_function_stderr_redirect;
#[path = "issues_4200_4299/issue4255_procsub_broken_pipe_write_error.rs"]
mod issue4255_procsub_broken_pipe_write_error;
#[path = "issues_4200_4299/issue4266_loop_head_this_command_name.rs"]
mod issue4266_loop_head_this_command_name;
#[path = "issues_4200_4299/issue4272_compgen_globpat_literal_and_noglob.rs"]
mod issue4272_compgen_globpat_literal_and_noglob;
#[path = "issues_4200_4299/issue4273_ifs_null_quoted_dollar_star.rs"]
mod issue4273_ifs_null_quoted_dollar_star;
#[path = "issues_4200_4299/issue4274_concurrent_anchor_moves.rs"]
mod issue4274_concurrent_anchor_moves;
#[path = "issues_4200_4299/issue4276_dollar_star_at_carrier_residuals.rs"]
mod issue4276_dollar_star_at_carrier_residuals;

#[path = "issues_4200_4299/issue4279_wait_signal_notice_single_space.rs"]
pub mod issue4279_wait_signal_notice_single_space;

#[path = "issues_4200_4299/issue4285_if_body_stray_close_paren.rs"]
pub mod issue4285_if_body_stray_close_paren;

#[path = "issues_4200_4299/issue4296_procsub_finish_detached.rs"]
mod issue4296_procsub_finish_detached;

#[path = "issues_4200_4299/issue4300_redirect_target_arith_error.rs"]
pub mod issue4300_redirect_target_arith_error;

#[path = "issues_4200_4299/issue4301_emulated_cat_compound_redirect.rs"]
pub mod issue4301_emulated_cat_compound_redirect;

#[path = "issues_4200_4299/issue4303_compound_redirect_arith_error.rs"]
pub mod issue4303_compound_redirect_arith_error;
#[path = "issues_4200_4299/issue4304_fdvar_walk_stops_at_arith_error.rs"]
pub mod issue4304_fdvar_walk_stops_at_arith_error;

#[path = "issues_4200_4299/issue4315_case_redirect_failglob_literal.rs"]
pub mod issue4315_case_redirect_failglob_literal;

#[path = "issues_4200_4299/issue4310_fdvar_walk_openfail_undo.rs"]
pub mod issue4310_fdvar_walk_openfail_undo;

#[path = "issues_4200_4299/issue4346_quoted_comsub_single_quoted_extglob.rs"]
pub mod issue4346_quoted_comsub_single_quoted_extglob;

#[path = "issues_4200_4299/issue4307_compound_redir_exec_close.rs"]
pub mod issue4307_compound_redir_exec_close;

#[path = "issues_4200_4299/issue4305_pipeline_stage_word_memo.rs"]
pub mod issue4305_pipeline_stage_word_memo;

#[path = "issues_4200_4299/issue4366_tr_pipeline_quoted_set_ctlesc.rs"]
pub mod issue4366_tr_pipeline_quoted_set_ctlesc;

#[path = "issues_4200_4299/issue4284_cross_line_compound_assign_recovery.rs"]
pub mod issue4284_cross_line_compound_assign_recovery;

#[path = "issues_4200_4299/issue4211_windows_socket_raii.rs"]
pub mod issue4211_windows_socket_raii;

// Folded from tests/issues_4300_4399.rs (rubash#4202)
#[path = "issues_4300_4399/issue4322_quoted_nested_comsub_regressions.rs"]
mod issue4322_quoted_nested_comsub_regressions;
#[path = "issues_4300_4399/issue4323_arith_prescan_verdict_regressions.rs"]
mod issue4323_arith_prescan_verdict_regressions;
#[path = "issues_4300_4399/issue4323_arith_seed_scratch_regressions.rs"]
mod issue4323_arith_seed_scratch_regressions;
#[path = "issues_4300_4399/issue4324_expansion_operator_fastpath_regressions.rs"]
mod issue4324_expansion_operator_fastpath_regressions;
#[path = "issues_4300_4399/issue4325_redirect_walk_collapse_regressions.rs"]
mod issue4325_redirect_walk_collapse_regressions;
#[path = "issues_4300_4399/issue4332_foreground_wait_quantum_regressions.rs"]
mod issue4332_foreground_wait_quantum_regressions;
#[path = "issues_4300_4399/issue4334_subscript_expansion_regressions.rs"]
mod issue4334_subscript_expansion_regressions;
#[path = "issues_4300_4399/issue4338_let_fast_ticket_regressions.rs"]
mod issue4338_let_fast_ticket_regressions;
#[path = "issues_4300_4399/issue4350_child_env_construction_regressions.rs"]
mod issue4350_child_env_construction_regressions;
#[path = "issues_4300_4399/issue4391_read_exact_utf8_c_locale.rs"]
mod issue4391_read_exact_utf8_c_locale;

// issues_4400_4599
#[path = "issues_4400_4599/issue4411_function_ignored_trap_display.rs"]
mod issue4411_function_ignored_trap_display;
#[path = "issues_4400_4599/issue4418_printf_v_declared_unset.rs"]
mod issue4418_printf_v_declared_unset;
#[path = "issues_4400_4599/issue4419_quoted_at_slice.rs"]
mod issue4419_quoted_at_slice;
#[path = "issues_4400_4599/issue4421_pattern_escaped_backtick.rs"]
mod issue4421_pattern_escaped_backtick;

#[path = "issues_4400_4599/issue4440_exported_function_comsub_case_subject.rs"]
mod issue4440_exported_function_comsub_case_subject;

#[path = "issues_4400_4599/issue4443_self_dup_redirect_regressions.rs"]
mod issue4443_self_dup_redirect_regressions;
#[path = "issues_4400_4599/issue4445_putioerr_write_error.rs"]
mod issue4445_putioerr_write_error;

#[path = "issues_4400_4599/issue4446_nonfork_subsh_ppid.rs"]
mod issue4446_nonfork_subsh_ppid;

#[path = "issues_4400_4599/issue4441_posparam_at_in_braced_op.rs"]
mod issue4441_posparam_at_in_braced_op;

#[path = "issues_4400_4599/issue4444_glob_quoted_segment_posix_tempenv.rs"]
mod issue4444_glob_quoted_segment_posix_tempenv;

#[path = "issues_4400_4599/issue4452_conditional_data_operand_dequote.rs"]
mod issue4452_conditional_data_operand_dequote;
#[path = "issues_4400_4599/issue4460_globignore_fastpath_regressions.rs"]
mod issue4460_globignore_fastpath_regressions;

#[path = "issues_4400_4599/issue4447_negative_length_declare_slice.rs"]
mod issue4447_negative_length_declare_slice;

#[path = "issues_4400_4599/issue4416_raw_pre_scan_quoting.rs"]
mod issue4416_raw_pre_scan_quoting;

#[path = "issues_4400_4599/issue4442_bg_subshell_bashpid_trap_delivery.rs"]
mod issue4442_bg_subshell_bashpid_trap_delivery;
#[path = "issues_4400_4599/issue4475_ulimit_enforcement.rs"]
mod issue4475_ulimit_enforcement;

#[path = "issues_4400_4599/issue4470_dev_tty_enxio.rs"]
mod issue4470_dev_tty_enxio;

#[path = "issues_4400_4599/issue4479_dev_fd_glob.rs"]
mod issue4479_dev_fd_glob;

#[path = "issues_4400_4599/issue4472_proc_self_environ_redirect.rs"]
mod issue4472_proc_self_environ_redirect;
#[path = "issues_4400_4599/issue4474_bg_pipeline_bang_last_member.rs"]
mod issue4474_bg_pipeline_bang_last_member;
#[path = "issues_4400_4599/issue4476_patsub_quoted_braced_replacement.rs"]
mod issue4476_patsub_quoted_braced_replacement;
#[path = "issues_4400_4599/issue4480_compgen_drive_root.rs"]
mod issue4480_compgen_drive_root;
#[path = "issues_4400_4599/issue4481_bad_interpreter_diagnostic.rs"]
mod issue4481_bad_interpreter_diagnostic;
#[path = "issues_4400_4599/issue4482_devudp_datagram_read.rs"]
mod issue4482_devudp_datagram_read;
#[path = "issues_4400_4599/issue4483_nocase_nonascii_folding.rs"]
mod issue4483_nocase_nonascii_folding;
#[path = "issues_4400_4599/issue4483_nocasematch_unicode_folding.rs"]
mod issue4483_nocasematch_unicode_folding;
#[path = "issues_4400_4599/issue4489_skip_raw_comsub_quote_fallthrough.rs"]
mod issue4489_skip_raw_comsub_quote_fallthrough;

#[path = "issues_4400_4599/issue4509_case_bracket_escaped_backslash.rs"]
mod issue4509_case_bracket_escaped_backslash;
#[path = "issues_4400_4599/issue4513_patsub_quoted_brace_span.rs"]
mod issue4513_patsub_quoted_brace_span;
#[path = "issues_4400_4599/issue4515_input_procsub_virtual_stdin_regressions.rs"]
mod issue4515_input_procsub_virtual_stdin_regressions;
#[path = "issues_4400_4599/issue4519_quoted_braces_no_exponential_expand.rs"]
mod issue4519_quoted_braces_no_exponential_expand;

#[path = "issues_4400_4599/issue4518_ambient_text_and_coproc_fds.rs"]
mod issue4518_ambient_text_and_coproc_fds;
#[path = "issues_4400_4599/issue4520_for_quoted_at_ctlesc_leak.rs"]
mod issue4520_for_quoted_at_ctlesc_leak;
#[path = "issues_4400_4599/issue4522_large_proc_redirect_no_hang.rs"]
mod issue4522_large_proc_redirect_no_hang;
#[path = "issues_4400_4599/issue4524_inline_tr_newline_set2.rs"]
mod issue4524_inline_tr_newline_set2;
#[path = "issues_4400_4599/issue4526_redirected_procsub_funsub_stdout.rs"]
mod issue4526_redirected_procsub_funsub_stdout;
#[path = "issues_4400_4599/issue4529_external_stdout_alias_generation.rs"]
mod issue4529_external_stdout_alias_generation;
#[path = "issues_4400_4599/issue4530_comsub_after_exec_stdout_restore.rs"]
mod issue4530_comsub_after_exec_stdout_restore;
#[path = "issues_4400_4599/issue4531_combined_redirect_fd_target.rs"]
mod issue4531_combined_redirect_fd_target;
#[path = "issues_4400_4599/issue4535_child_bash_stdout_stderr_fds.rs"]
mod issue4535_child_bash_stdout_stderr_fds;
#[path = "issues_4400_4599/issue4536_pipeline_stage_stdout_alias_escape.rs"]
mod issue4536_pipeline_stage_stdout_alias_escape;
#[path = "issues_4400_4599/issue4537_combined_dev_stdio_redirect.rs"]
mod issue4537_combined_dev_stdio_redirect;
#[path = "issues_4400_4599/issue4538_bg_capture_alias_fd.rs"]
mod issue4538_bg_capture_alias_fd;
#[path = "issues_4400_4599/issue4569_embedded_argv0_funcname.rs"]
mod issue4569_embedded_argv0_funcname;
#[path = "issues_4400_4599/issue4572_4594_rework_pins.rs"]
mod issue4572_4594_rework_pins;
#[path = "issues_4400_4599/issue4586_background_loop_redirect_memo.rs"]
mod issue4586_background_loop_redirect_memo;
#[path = "issues_4400_4599/issue4620_inline_external_sigpipe_write_error.rs"]
mod issue4620_inline_external_sigpipe_write_error;
#[path = "issues_4400_4599/issue4633_indirect_array_source_substring_regressions.rs"]
mod issue4633_indirect_array_source_substring_regressions;
#[path = "issues_4400_4599/issue4634_dollar_dollar_single_quote_regressions.rs"]
mod issue4634_dollar_dollar_single_quote_regressions;

// issues_4600_4799
#[path = "issues_4600_4799/dossier_printf_pins.rs"]
mod dossier_printf_pins;
#[path = "issues_4600_4799/issue4607_windows_ctrl_quit_regressions.rs"]
mod issue4607_windows_ctrl_quit_regressions;
#[path = "issues_4600_4799/issue4635_cd_physical_collapse_slashes.rs"]
mod issue4635_cd_physical_collapse_slashes;
#[path = "issues_4600_4799/issue4640_cat_heredoc_operands_regressions.rs"]
mod issue4640_cat_heredoc_operands_regressions;
#[path = "issues_4600_4799/issue4641_path_shell_form.rs"]
mod issue4641_path_shell_form;
#[path = "issues_4600_4799/issue4649_pattern_removal.rs"]
mod issue4649_pattern_removal;
#[path = "issues_4600_4799/issue4649_pattern_removal_perf.rs"]
mod issue4649_pattern_removal_perf;
#[path = "issues_4600_4799/issue4653_pattern_comsub_quoting.rs"]
mod issue4653_pattern_comsub_quoting;
#[path = "issues_4600_4799/issue4654_utf8_nested_brace_pattern_panic.rs"]
mod issue4654_utf8_nested_brace_pattern_panic;
#[path = "issues_4600_4799/issue4655_comsub_herestring_quotes.rs"]
mod issue4655_comsub_herestring_quotes;
#[path = "issues_4600_4799/issue4660_redirect_combined_single_expand.rs"]
mod issue4660_redirect_combined_single_expand;
#[path = "issues_4600_4799/issue4660_redirect_target_expanded_once.rs"]
mod issue4660_redirect_target_expanded_once;
#[path = "issues_4600_4799/issue4661_sleep_fastpath_redirects.rs"]
mod issue4661_sleep_fastpath_redirects;
#[path = "issues_4600_4799/issue4677_builtin_merged_stream_order.rs"]
mod issue4677_builtin_merged_stream_order;
#[path = "issues_4600_4799/issue4678_array_default_assign_memo.rs"]
mod issue4678_array_default_assign_memo;
#[path = "issues_4600_4799/issue4689_guarded_array_pathnames.rs"]
mod issue4689_guarded_array_pathnames;
#[path = "issues_4600_4799/issue4726_printf_file_order.rs"]
mod issue4726_printf_file_order;
#[path = "issues_4600_4799/issue4729_handout_does_not_drain_parent.rs"]
mod issue4729_handout_does_not_drain_parent;
#[path = "issues_4600_4799/issue4768_subscript_nested_arith_expansion.rs"]
mod issue4768_subscript_nested_arith_expansion;

#[path = "issues_4600_4799/issue4679_piped_interactive_history_replay.rs"]
mod issue4679_piped_interactive_history_replay;
#[path = "issues_4600_4799/issue4681_assoc_declare_p_bucket_order.rs"]
mod issue4681_assoc_declare_p_bucket_order;
#[path = "issues_4600_4799/issue4681_declare_g_tempenv_and_nested_local.rs"]
mod issue4681_declare_g_tempenv_and_nested_local;
#[path = "issues_4600_4799/issue4681_unset_tempenv_shadow.rs"]
mod issue4681_unset_tempenv_shadow;
#[path = "issues_4600_4799/issue4682_compound_indexed_subscript_ctlesc.rs"]
mod issue4682_compound_indexed_subscript_ctlesc;
#[path = "issues_4600_4799/issue4682_quoted_null_field_anchoring.rs"]
mod issue4682_quoted_null_field_anchoring;
#[path = "issues_4600_4799/issue4684_unquoted_command_word_escape.rs"]
mod issue4684_unquoted_command_word_escape;
#[path = "issues_4600_4799/issue4685_completion_list_wire.rs"]
mod issue4685_completion_list_wire;
#[path = "issues_4600_4799/issue4688_indirect_patsub_single_expand.rs"]
mod issue4688_indirect_patsub_single_expand;
#[path = "issues_4600_4799/issue4689_arith_nonfatal_array_len_nounset.rs"]
mod issue4689_arith_nonfatal_array_len_nounset;
#[path = "issues_4600_4799/issue4689_scalar_parens_nounset_and_keys.rs"]
mod issue4689_scalar_parens_nounset_and_keys;
#[path = "issues_4600_4799/issue4691_completion_printable_part.rs"]
mod issue4691_completion_printable_part;
#[path = "issues_4600_4799/issue4696_herestring_fd_shared_offset.rs"]
mod issue4696_herestring_fd_shared_offset;
#[path = "issues_4600_4799/issue4724_eval_unmatched_dquote_backtick.rs"]
mod issue4724_eval_unmatched_dquote_backtick;
#[path = "issues_4600_4799/issue4725_sigcont_trap.rs"]
mod issue4725_sigcont_trap;
#[path = "issues_4600_4799/issue4742_nested_shell_root_inheritance.rs"]
mod issue4742_nested_shell_root_inheritance;
#[path = "issues_4600_4799/issue4755_midword_backslash_fallback.rs"]
mod issue4755_midword_backslash_fallback;
#[path = "issues_4600_4799/issue4763_completion_backslash_paths.rs"]
mod issue4763_completion_backslash_paths;
#[path = "issues_4600_4799/issue4793_msys_append_redirect.rs"]
mod issue4793_msys_append_redirect;

#[path = "issues_4600_4799/issue4683_quoted_posix_class_names.rs"]
mod issue4683_quoted_posix_class_names;
#[path = "issues_4600_4799/printf_usize_overflow_pins.rs"]
mod printf_usize_overflow_pins;
#[path = "issues_4600_4799/read_perf_hotpath_pins.rs"]
mod read_perf_hotpath_pins;

// issues_4800_4999
#[path = "issues_4800_4999/issue4831_escaped_decl_builtin_assignment_rhs.rs"]
mod issue4831_escaped_decl_builtin_assignment_rhs;
#[path = "issues_4800_4999/issue4833_positional_indirect_array_and_special.rs"]
mod issue4833_positional_indirect_array_and_special;
#[path = "issues_4800_4999/issue4842_special_target_transforms.rs"]
mod issue4842_special_target_transforms;
#[path = "issues_4800_4999/issue4846_indirect_dollar_patsub_and_hash_prefix.rs"]
mod issue4846_indirect_dollar_patsub_and_hash_prefix;
#[path = "issues_4800_4999/issue4857_parameter_replace_nocase_and_utf8_tail.rs"]
mod issue4857_parameter_replace_nocase_and_utf8_tail;
#[path = "issues_4800_4999/issue4862_exec_shlvl_i64_min.rs"]
mod issue4862_exec_shlvl_i64_min;
#[path = "issues_4800_4999/issue4870_quoted_decl_compound_syntax_error.rs"]
mod issue4870_quoted_decl_compound_syntax_error;
#[path = "issues_4800_4999/issue4880_indirect_transform_assignment_rhs.rs"]
mod issue4880_indirect_transform_assignment_rhs;
#[path = "issues_4800_4999/issue4893_read_t_pipeline_subshell_isolation.rs"]
mod issue4893_read_t_pipeline_subshell_isolation;
#[path = "issues_4800_4999/issue4894_read_t0_pipe_eof_ready.rs"]
mod issue4894_read_t0_pipe_eof_ready;
#[path = "issues_4800_4999/issue4895_eval_syntax_error_stderr_redirect.rs"]
mod issue4895_eval_syntax_error_stderr_redirect;
#[path = "issues_4800_4999/issue4913_multibyte_ifs.rs"]
mod issue4913_multibyte_ifs;
#[path = "issues_4800_4999/issue4913_multibyte_ifs_splitting.rs"]
mod issue4913_multibyte_ifs_splitting;
#[path = "issues_4800_4999/issue4921_scalar_parens_append.rs"]
mod issue4921_scalar_parens_append;
#[path = "issues_4800_4999/issue4924_child_stdin_consumption.rs"]
mod issue4924_child_stdin_consumption;
#[path = "issues_4800_4999/issue4925_streaming_tail_output_redirects.rs"]
mod issue4925_streaming_tail_output_redirects;
#[path = "issues_4800_4999/issue4934_complete_wordlist_trailing_equals.rs"]
mod issue4934_complete_wordlist_trailing_equals;
#[path = "issues_4800_4999/issue4939_timed_read_nameref_restore.rs"]
mod issue4939_timed_read_nameref_restore;

// issues_5000_5199
#[path = "issues_5000_5199/issue5080_external_pipeline_stage_stream.rs"]
mod issue5080_external_pipeline_stage_stream;
#[path = "issues_5000_5199/issue5085_numbered_heredoc_restore_order.rs"]
mod issue5085_numbered_heredoc_restore_order;
#[path = "issues_5000_5199/issue5094_exit_trap_fd_restore_order.rs"]
mod issue5094_exit_trap_fd_restore_order;
#[path = "issues_5000_5199/issue5097_5123_comsub_exit_trap_fd_combo.rs"]
mod issue5097_5123_comsub_exit_trap_fd_combo;
#[path = "issues_5000_5199/issue5122_comsub_exit_trap_ran_isolation.rs"]
mod issue5122_comsub_exit_trap_ran_isolation;
#[path = "issues_5000_5199/issue5124_read_e_multiline_retention.rs"]
mod issue5124_read_e_multiline_retention;
#[path = "issues_5000_5199/issue5175_assignment_expanded_name_backslashes.rs"]
mod issue5175_assignment_expanded_name_backslashes;
#[path = "issues_5000_5199/issue5176_pipeline_backslash_command_word.rs"]
mod issue5176_pipeline_backslash_command_word;
#[path = "issues_5000_5199/issue5188_exec_trap_orig_ign.rs"]
mod issue5188_exec_trap_orig_ign;
#[path = "issues_5000_5199/issue5189_clean_native_env.rs"]
mod issue5189_clean_native_env;
#[path = "issues_5000_5199/issue5199_read_rsn1_esc_sequence.rs"]
mod issue5199_read_rsn1_esc_sequence;
#[path = "issues_5000_5199/issue5344_prefix_rebuild_word_metadata.rs"]
mod issue5344_prefix_rebuild_word_metadata;

#[path = "issues_5000_5199/issue5558_compound_stage_builtin_dead_pipe.rs"]
mod issue5558_compound_stage_builtin_dead_pipe;

#[path = "issues_5000_5199/issue5573_delayed_producer_dead_pipe.rs"]
mod issue5573_delayed_producer_dead_pipe;
