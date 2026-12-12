mod common;

#[path = "issues_1700_1999/issue1703_function_call_loop_stdin_regressions.rs"]
mod issue1703_function_call_loop_stdin_regressions;
#[path = "issues_1700_1999/issue1704_background_respawn_text_regressions.rs"]
mod issue1704_background_respawn_text_regressions;
#[path = "issues_1700_1999/issue1706_conditional_quoted_bang_lhs_regressions.rs"]
mod issue1706_conditional_quoted_bang_lhs_regressions;
#[path = "issues_1700_1999/issue1707_conditional_dash_v_nameref_regressions.rs"]
mod issue1707_conditional_dash_v_nameref_regressions;
#[path = "issues_1700_1999/issue1708_conditional_dash_o_g_devnull_regressions.rs"]
mod issue1708_conditional_dash_o_g_devnull_regressions;
#[path = "issues_1700_1999/issue1709_conditional_nounset_bare_name_regressions.rs"]
mod issue1709_conditional_nounset_bare_name_regressions;
#[path = "issues_1700_1999/issue1710_export_readonly_integer_array_append.rs"]
mod issue1710_export_readonly_integer_array_append;
#[path = "issues_1700_1999/issue1713_read_empty_ifs_regressions.rs"]
mod issue1713_read_empty_ifs_regressions;
#[path = "issues_1700_1999/issue1714_array_junction_split_regressions.rs"]
mod issue1714_array_junction_split_regressions;
#[path = "issues_1700_1999/issue1715_empty_scalar_split_regressions.rs"]
mod issue1715_empty_scalar_split_regressions;
#[path = "issues_1700_1999/issue1716_read_last_var_delimiter_regressions.rs"]
mod issue1716_read_last_var_delimiter_regressions;
#[path = "issues_1700_1999/issue1717_regex_class_name_regressions.rs"]
mod issue1717_regex_class_name_regressions;
#[path = "issues_1700_1999/issue1719_local_redeclare_array_sync_regressions.rs"]
mod issue1719_local_redeclare_array_sync_regressions;
#[path = "issues_1700_1999/issue1720_function_call_redirect_leg_regressions.rs"]
mod issue1720_function_call_redirect_leg_regressions;
#[path = "issues_1700_1999/issue1721_grouped_case_keyword_arg_regressions.rs"]
mod issue1721_grouped_case_keyword_arg_regressions;
#[path = "issues_1700_1999/issue1722_bind_dispatch.rs"]
mod issue1722_bind_dispatch;
#[path = "issues_1700_1999/issue1723_negative_lookup_selfheal.rs"]
mod issue1723_negative_lookup_selfheal;
#[path = "issues_1700_1999/issue1727_arith_for_underscore_name_regressions.rs"]
mod issue1727_arith_for_underscore_name_regressions;
#[path = "issues_1700_1999/issue1765_pipeline_function_stage_tempenv_regressions.rs"]
mod issue1765_pipeline_function_stage_tempenv_regressions;
#[path = "issues_1700_1999/issue1766_host_env_prefix_regressions.rs"]
mod issue1766_host_env_prefix_regressions;
#[path = "issues_1700_1999/issue1768_diagnostic_prefix_matrix_regressions.rs"]
mod issue1768_diagnostic_prefix_matrix_regressions;
#[path = "issues_1700_1999/issue1769_redirect_ambiguity_space_match_regressions.rs"]
mod issue1769_redirect_ambiguity_space_match_regressions;
#[path = "issues_1700_1999/issue1777_stands_down_bridge_regressions.rs"]
mod issue1777_stands_down_bridge_regressions;
#[path = "issues_1700_1999/issue1785_time_pipeline_middle_regressions.rs"]
mod issue1785_time_pipeline_middle_regressions;
#[path = "issues_1700_1999/issue1786_time_compound_assignment_regressions.rs"]
mod issue1786_time_compound_assignment_regressions;
#[path = "issues_1700_1999/issue1787_alias_time_assignment_regressions.rs"]
mod issue1787_alias_time_assignment_regressions;
#[path = "issues_1700_1999/issue1790_coproc_stale_fd_read_regressions.rs"]
mod issue1790_coproc_stale_fd_read_regressions;
#[path = "issues_1700_1999/issue1794_user_group_completion.rs"]
mod issue1794_user_group_completion;
#[path = "issues_1700_1999/issue1795_command_completion_order.rs"]
mod issue1795_command_completion_order;
#[path = "issues_1700_1999/issue1796_compgen_command_comp_vars.rs"]
mod issue1796_compgen_command_comp_vars;
#[path = "issues_1700_1999/issue1797_compgen_wordlist_ifs.rs"]
mod issue1797_compgen_wordlist_ifs;
#[path = "issues_1700_1999/issue1798_compgen_redirect_frame.rs"]
mod issue1798_compgen_redirect_frame;
#[path = "issues_1700_1999/issue1799_variable_completion_set.rs"]
mod issue1799_variable_completion_set;
#[path = "issues_1700_1999/issue1805_nested_time_assignment_regressions.rs"]
mod issue1805_nested_time_assignment_regressions;
#[path = "issues_1700_1999/issue1806_prefix_env_composition_regressions.rs"]
mod issue1806_prefix_env_composition_regressions;
#[path = "issues_1700_1999/issue1807_pipeline_stage_fd1_rebind_regressions.rs"]
mod issue1807_pipeline_stage_fd1_rebind_regressions;
#[path = "issues_1700_1999/issue1820_fifo_redirect_regressions.rs"]
mod issue1820_fifo_redirect_regressions;
#[path = "issues_1700_1999/issue1822_stdin_feed_race_regressions.rs"]
mod issue1822_stdin_feed_race_regressions;
#[path = "issues_1700_1999/issue1823_pipeline_function_redirect_regressions.rs"]
mod issue1823_pipeline_function_redirect_regressions;
#[path = "issues_1700_1999/issue1825_wait_sigint_discard_regressions.rs"]
mod issue1825_wait_sigint_discard_regressions;
#[path = "issues_1700_1999/issue1830_history_interactive_rc_diag_regressions.rs"]
mod issue1830_history_interactive_rc_diag_regressions;
#[path = "issues_1700_1999/issue1832_exec_replace_tail_shlvl_regressions.rs"]
mod issue1832_exec_replace_tail_shlvl_regressions;
#[path = "issues_1700_1999/issue1835_pipeline_stage_stderr_redirect_regressions.rs"]
mod issue1835_pipeline_stage_stderr_redirect_regressions;
#[path = "issues_1700_1999/issue1837_no_locale_default_regressions.rs"]
mod issue1837_no_locale_default_regressions;
#[path = "issues_1700_1999/issue1838_executor_host_fd_ownership_regressions.rs"]
mod issue1838_executor_host_fd_ownership_regressions;
#[path = "issues_1700_1999/issue1839_time_pipeline_compound_regressions.rs"]
mod issue1839_time_pipeline_compound_regressions;
#[path = "issues_1700_1999/issue1840_bang_after_word_regressions.rs"]
mod issue1840_bang_after_word_regressions;
#[path = "issues_1700_1999/issue1842_comsub_herestring_carrier_regressions.rs"]
mod issue1842_comsub_herestring_carrier_regressions;
#[path = "issues_1700_1999/issue1843_pipeline_element_line.rs"]
mod issue1843_pipeline_element_line;
#[path = "issues_1700_1999/issue1844_redirect_failure_pipeline.rs"]
mod issue1844_redirect_failure_pipeline;
#[path = "issues_1700_1999/issue1845_group_fifo_mirror_residue.rs"]
mod issue1845_group_fifo_mirror_residue;
#[path = "issues_1700_1999/issue1846_sim_diagnostics_channel_regressions.rs"]
mod issue1846_sim_diagnostics_channel_regressions;
#[path = "issues_1700_1999/issue1847_rm_preserve_root_regressions.rs"]
mod issue1847_rm_preserve_root_regressions;
#[path = "issues_1700_1999/issue1852_history_read_silence_regressions.rs"]
mod issue1852_history_read_silence_regressions;
#[path = "issues_1700_1999/issue1853_last_line_signal_notice_regressions.rs"]
mod issue1853_last_line_signal_notice_regressions;
#[path = "issues_1700_1999/issue1861_compound_fifo_streaming.rs"]
mod issue1861_compound_fifo_streaming;
#[path = "issues_1700_1999/issue1862_background_fifo_redirect.rs"]
mod issue1862_background_fifo_redirect;
#[path = "issues_1700_1999/issue1867_numbered_herestring_compound_regressions.rs"]
mod issue1867_numbered_herestring_compound_regressions;
#[path = "issues_1700_1999/issue1868_fifo_double_open_regressions.rs"]
mod issue1868_fifo_double_open_regressions;
#[path = "issues_1700_1999/issue1869_coproc_group_grammar_regressions.rs"]
mod issue1869_coproc_group_grammar_regressions;
#[path = "issues_1700_1999/issue1870_printf_percent_b_locale_gate_regressions.rs"]
mod issue1870_printf_percent_b_locale_gate_regressions;
#[path = "issues_1700_1999/issue1871_executor_tests_triage_regressions.rs"]
mod issue1871_executor_tests_triage_regressions;
#[path = "issues_1700_1999/issue1872_trap_visible_state_regressions.rs"]
mod issue1872_trap_visible_state_regressions;
#[path = "issues_1700_1999/issue1873_pipeline_first_stage_stdin_regressions.rs"]
mod issue1873_pipeline_first_stage_stdin_regressions;
#[path = "issues_1700_1999/issue1877_exec_stdin_comsub_offset_regressions.rs"]
mod issue1877_exec_stdin_comsub_offset_regressions;
#[path = "issues_1700_1999/issue1882_coproc_stderr_seam_regressions.rs"]
mod issue1882_coproc_stderr_seam_regressions;
#[path = "issues_1700_1999/issue1898_dev_zero_full_regressions.rs"]
mod issue1898_dev_zero_full_regressions;
#[path = "issues_1700_1999/issue1899_dev_shm_regressions.rs"]
mod issue1899_dev_shm_regressions;
#[path = "issues_1700_1999/issue1901_proc_test_consistency_regressions.rs"]
mod issue1901_proc_test_consistency_regressions;
#[path = "issues_1700_1999/issue1902_fd_alias_fact_regressions.rs"]
mod issue1902_fd_alias_fact_regressions;
#[path = "issues_1700_1999/issue1907_subshell_umask_regressions.rs"]
mod issue1907_subshell_umask_regressions;
#[path = "issues_1700_1999/issue1908_tilde_passwd_fallback_regressions.rs"]
mod issue1908_tilde_passwd_fallback_regressions;
#[path = "issues_1700_1999/issue1910_nocase_anchored_patsub_regressions.rs"]
mod issue1910_nocase_anchored_patsub_regressions;
#[path = "issues_1700_1999/issue1915_procsub_nounset_regressions.rs"]
mod issue1915_procsub_nounset_regressions;
#[path = "issues_1700_1999/issue1927_patsub_typed_glyph_regressions.rs"]
mod issue1927_patsub_typed_glyph_regressions;
#[path = "issues_1700_1999/issue1930_nounset_redirect_quote_regressions.rs"]
mod issue1930_nounset_redirect_quote_regressions;
#[path = "issues_1700_1999/issue1931_quoted_procsub_redirect_regressions.rs"]
mod issue1931_quoted_procsub_redirect_regressions;
#[path = "issues_1700_1999/issue1932_conditional_procsub_spans_regressions.rs"]
mod issue1932_conditional_procsub_spans_regressions;
#[path = "issues_1700_1999/issue1933_conditional_procsub_suffix_regressions.rs"]
mod issue1933_conditional_procsub_suffix_regressions;
#[path = "issues_1700_1999/issue1935_proc_readwrite_regressions.rs"]
mod issue1935_proc_readwrite_regressions;
#[path = "issues_1700_1999/issue1936_proc_unary_wx_regressions.rs"]
mod issue1936_proc_unary_wx_regressions;
#[path = "issues_1700_1999/issue1937_proc_self_cwd_read_regressions.rs"]
mod issue1937_proc_self_cwd_read_regressions;
#[path = "issues_1700_1999/issue1941_1948_sim_layer_option_regressions.rs"]
mod issue1941_1948_sim_layer_option_regressions;
#[path = "issues_1700_1999/issue1949_cat_substitution_error_regressions.rs"]
mod issue1949_cat_substitution_error_regressions;
#[path = "issues_1700_1999/issue1953_nested_default_blowup_regressions.rs"]
mod issue1953_nested_default_blowup_regressions;
#[path = "issues_1700_1999/issue1959_procsub_argv_streaming.rs"]
mod issue1959_procsub_argv_streaming;
#[path = "issues_1700_1999/issue1960_assign_word_operator_regressions.rs"]
mod issue1960_assign_word_operator_regressions;
#[path = "issues_1700_1999/issue1963_dev_fd_redirect_family_regressions.rs"]
mod issue1963_dev_fd_redirect_family_regressions;
#[path = "issues_1700_1999/issue1964_append_registry_regressions.rs"]
mod issue1964_append_registry_regressions;
#[path = "issues_1700_1999/issue1965_numbered_fd_herestring_guard_regressions.rs"]
mod issue1965_numbered_fd_herestring_guard_regressions;
#[path = "issues_1700_1999/issue1966_numbered_herestring_read_regressions.rs"]
mod issue1966_numbered_herestring_read_regressions;
#[path = "issues_1700_1999/issue1968_builtin_input_redirect_validation_regressions.rs"]
mod issue1968_builtin_input_redirect_validation_regressions;
#[path = "issues_1700_1999/issue1973_leading_zero_fd_aliases_regressions.rs"]
mod issue1973_leading_zero_fd_aliases_regressions;
#[path = "issues_1700_1999/issue1974_proc_pid_fd_alias_regressions.rs"]
mod issue1974_proc_pid_fd_alias_regressions;
#[path = "issues_1700_1999/issue1977_dump_strings_regressions.rs"]
mod issue1977_dump_strings_regressions;
#[path = "issues_1700_1999/issue1981_heredoc_comsub_operand_regressions.rs"]
mod issue1981_heredoc_comsub_operand_regressions;
#[path = "issues_1700_1999/issue1982_heredoc_header_close_warning_regressions.rs"]
mod issue1982_heredoc_header_close_warning_regressions;
#[path = "issues_1700_1999/issue1983_coproc_assignment_bang_regressions.rs"]
mod issue1983_coproc_assignment_bang_regressions;
#[path = "issues_1700_1999/issue1990_1991_signal_job_regressions.rs"]
mod issue1990_1991_signal_job_regressions;
#[path = "issues_1700_1999/issue1993_dollar_star_regressions.rs"]
mod issue1993_dollar_star_regressions;
#[path = "issues_1700_1999/issue1994_compgen_path_cache_regressions.rs"]
mod issue1994_compgen_path_cache_regressions;
#[path = "issues_1700_1999/issue1997_sigint_first_line_regressions.rs"]
mod issue1997_sigint_first_line_regressions;
