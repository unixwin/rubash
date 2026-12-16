mod common;

#[path = "issues_2800_2999/issue2802_procsub_respawn_serialization.rs"]
mod issue2802_procsub_respawn_serialization;
#[path = "issues_2800_2999/issue2803_exec_dup_redirects.rs"]
mod issue2803_exec_dup_redirects;
#[path = "issues_2800_2999/issue2810_session_cancel_token.rs"]
mod issue2810_session_cancel_token;
#[path = "issues_2800_2999/issue2811_fault_injection_harness.rs"]
mod issue2811_fault_injection_harness;
#[path = "issues_2800_2999/issue2812_alloc_counter.rs"]
mod issue2812_alloc_counter;
#[path = "issues_2800_2999/issue2819_c_locale_multibyte_ifs.rs"]
mod issue2819_c_locale_multibyte_ifs;
#[path = "issues_2800_2999/issue2820_pushd_invalid_number_operand_regressions.rs"]
mod issue2820_pushd_invalid_number_operand_regressions;
#[path = "issues_2800_2999/issue2821_exec_multiple_redirects.rs"]
mod issue2821_exec_multiple_redirects;
#[path = "issues_2800_2999/issue2824_script_history_records_trap_line.rs"]
mod issue2824_script_history_records_trap_line;
#[path = "issues_2800_2999/issue2826_arith_compile_cache.rs"]
mod issue2826_arith_compile_cache;
#[path = "issues_2800_2999/issue2827_regex_compile_cache.rs"]
mod issue2827_regex_compile_cache;
#[path = "issues_2800_2999/issue2828_runtime_parse_cache.rs"]
mod issue2828_runtime_parse_cache;
#[path = "issues_2800_2999/issue2829_platform_signal_table.rs"]
mod issue2829_platform_signal_table;
#[path = "issues_2800_2999/issue2830_eval_continuation_regressions.rs"]
mod issue2830_eval_continuation_regressions;
#[path = "issues_2800_2999/issue2834_stopped_notice_newline_regressions.rs"]
mod issue2834_stopped_notice_newline_regressions;
#[path = "issues_2800_2999/issue2835_2837_reader_sigint_regressions.rs"]
mod issue2835_2837_reader_sigint_regressions;
#[path = "issues_2800_2999/issue2836_emulated_cat_job_control_regressions.rs"]
mod issue2836_emulated_cat_job_control_regressions;
#[path = "issues_2800_2999/issue2836_interactive_stop_signals_ignored_regressions.rs"]
mod issue2836_interactive_stop_signals_ignored_regressions;
#[path = "issues_2800_2999/issue2836_pipeline_subshell_job_control_regressions.rs"]
mod issue2836_pipeline_subshell_job_control_regressions;
#[path = "issues_2800_2999/issue2838_loop_stop_break_regressions.rs"]
mod issue2838_loop_stop_break_regressions;
#[path = "issues_2800_2999/issue2846_drive_letter_completion.rs"]
mod issue2846_drive_letter_completion;
#[path = "issues_2800_2999/issue2849_kill_exit_reap_timing_regressions.rs"]
mod issue2849_kill_exit_reap_timing_regressions;
#[path = "issues_2800_2999/issue2851_subshell_loop_stop_regressions.rs"]
mod issue2851_subshell_loop_stop_regressions;
#[path = "issues_2800_2999/issue2856_b511_empty_initial_compspec_regressions.rs"]
mod issue2856_b511_empty_initial_compspec_regressions;
#[path = "issues_2800_2999/issue2871_bind_set_validation_regressions.rs"]
mod issue2871_bind_set_validation_regressions;
#[path = "issues_2800_2999/issue2872_bind_macro_listing_regressions.rs"]
mod issue2872_bind_macro_listing_regressions;
#[path = "issues_2800_2999/issue2873_bind_malformed_spec_regressions.rs"]
mod issue2873_bind_malformed_spec_regressions;
#[path = "issues_2800_2999/issue2874_bind_x_listing_regressions.rs"]
mod issue2874_bind_x_listing_regressions;
#[path = "issues_2800_2999/issue2876_eval_extglob_array_regressions.rs"]
mod issue2876_eval_extglob_array_regressions;
#[path = "issues_2800_2999/issue2880_fifo_pairing_regressions.rs"]
mod issue2880_fifo_pairing_regressions;
#[path = "issues_2800_2999/issue2881_boundary_decode_regressions.rs"]
mod issue2881_boundary_decode_regressions;
#[path = "issues_2800_2999/issue2883_read_prompt_carrier_regressions.rs"]
mod issue2883_read_prompt_carrier_regressions;
#[path = "issues_2800_2999/issue2884_env_import_entry_encoding_regressions.rs"]
mod issue2884_env_import_entry_encoding_regressions;
#[path = "issues_2800_2999/issue2886_disown_stopped_current_regressions.rs"]
mod issue2886_disown_stopped_current_regressions;
#[path = "issues_2800_2999/issue2890_coproc_empty_body_regressions.rs"]
mod issue2890_coproc_empty_body_regressions;
#[path = "issues_2800_2999/issue2891_disown_coproc_fds_regressions.rs"]
mod issue2891_disown_coproc_fds_regressions;
#[path = "issues_2800_2999/issue2892_coproc_read_eof_regressions.rs"]
mod issue2892_coproc_read_eof_regressions;
#[path = "issues_2800_2999/issue2893_coproc_pipeline_sigpipe_regressions.rs"]
mod issue2893_coproc_pipeline_sigpipe_regressions;
#[path = "issues_2800_2999/issue2894_coproc_trap_inheritance_regressions.rs"]
mod issue2894_coproc_trap_inheritance_regressions;
#[path = "issues_2800_2999/issue2895_coproc_pipeline_tail_regressions.rs"]
mod issue2895_coproc_pipeline_tail_regressions;
#[path = "issues_2800_2999/issue2896_wait_rewait_regressions.rs"]
mod issue2896_wait_rewait_regressions;
#[path = "issues_2800_2999/issue2897_subshell_wait_isolation_regressions.rs"]
mod issue2897_subshell_wait_isolation_regressions;
#[path = "issues_2800_2999/issue2898_wait_pid_range_regressions.rs"]
mod issue2898_wait_pid_range_regressions;
#[path = "issues_2800_2999/issue2900_bash_completion_chain.rs"]
mod issue2900_bash_completion_chain;
#[path = "issues_2800_2999/issue2902_shellquote_escaped_dollar_backtick.rs"]
mod issue2902_shellquote_escaped_dollar_backtick;
#[path = "issues_2800_2999/issue2905_bash_completion_battery_gnu_parity.rs"]
mod issue2905_bash_completion_battery_gnu_parity;
#[path = "issues_2800_2999/issue2905_compgen_word_unescape_scope.rs"]
mod issue2905_compgen_word_unescape_scope;
#[path = "issues_2800_2999/issue2905_completion_split_escapes.rs"]
mod issue2905_completion_split_escapes;
#[path = "issues_2800_2999/issue2905_ecosuite_mvdan_fixtures.rs"]
mod issue2905_ecosuite_mvdan_fixtures;
#[path = "issues_2800_2999/issue2905_printf_v_declared_unset_regressions.rs"]
mod issue2905_printf_v_declared_unset_regressions;
#[path = "issues_2800_2999/issue2906_mvdan_pinned_snippets.rs"]
mod issue2906_mvdan_pinned_snippets;
#[path = "issues_2800_2999/issue2906_mvdan_sh_execution_differential.rs"]
mod issue2906_mvdan_sh_execution_differential;
#[path = "issues_2800_2999/issue2907_git_contrib_chain.rs"]
mod issue2907_git_contrib_chain;
#[path = "issues_2800_2999/issue2914_bind_old_style_keyname_regressions.rs"]
mod issue2914_bind_old_style_keyname_regressions;
#[path = "issues_2800_2999/issue2915_bind_set_colon_regressions.rs"]
mod issue2915_bind_set_colon_regressions;
#[path = "issues_2800_2999/issue2916_bind_keymap_option_case_regressions.rs"]
mod issue2916_bind_keymap_option_case_regressions;
#[path = "issues_2800_2999/issue2918_coproc_diagnostic_line_echo_regressions.rs"]
mod issue2918_coproc_diagnostic_line_echo_regressions;
#[path = "issues_2800_2999/issue2919_windows_path_backslash.rs"]
mod issue2919_windows_path_backslash;
#[path = "issues_2800_2999/issue2923_bind_prefix_meta_keymap_regressions.rs"]
mod issue2923_bind_prefix_meta_keymap_regressions;
#[path = "issues_2800_2999/issue2924_inputrc_old_style_binding_regressions.rs"]
mod issue2924_inputrc_old_style_binding_regressions;
#[path = "issues_2800_2999/issue2925_kill_int_async_job_regressions.rs"]
mod issue2925_kill_int_async_job_regressions;
#[path = "issues_2800_2999/issue2926_kill_pseudo_signals_regressions.rs"]
mod issue2926_kill_pseudo_signals_regressions;
#[path = "issues_2800_2999/issue2927_kill_whitespace_pid_regressions.rs"]
mod issue2927_kill_whitespace_pid_regressions;
#[path = "issues_2800_2999/issue2928_job_death_notice_c_mode_regressions.rs"]
mod issue2928_job_death_notice_c_mode_regressions;
#[path = "issues_2800_2999/issue2929_killed_notice_exec_redirect_regressions.rs"]
mod issue2929_killed_notice_exec_redirect_regressions;
#[path = "issues_2800_2999/issue2930_arith_shift_in_word_regressions.rs"]
mod issue2930_arith_shift_in_word_regressions;
#[path = "issues_2800_2999/issue2931_jobs_x_form_check_regressions.rs"]
mod issue2931_jobs_x_form_check_regressions;
#[path = "issues_2800_2999/issue2932_times_real_rusage_regressions.rs"]
mod issue2932_times_real_rusage_regressions;
#[path = "issues_2800_2999/issue2933_wait_double_p_regressions.rs"]
mod issue2933_wait_double_p_regressions;
#[path = "issues_2800_2999/issue2936_umask_option_machine_regressions.rs"]
mod issue2936_umask_option_machine_regressions;
#[path = "issues_2800_2999/issue2937_stack_loop_continuation_regressions.rs"]
mod issue2937_stack_loop_continuation_regressions;
#[path = "issues_2800_2999/issue2938_enable_list_filter_regressions.rs"]
mod issue2938_enable_list_filter_regressions;
#[path = "issues_2800_2999/issue2939_builtin_dashdash_names_regressions.rs"]
mod issue2939_builtin_dashdash_names_regressions;
#[path = "issues_2800_2999/issue2940_type_prescan_regressions.rs"]
mod issue2940_type_prescan_regressions;
#[path = "issues_2800_2999/issue2942_enable_colon_name_regressions.rs"]
mod issue2942_enable_colon_name_regressions;
#[path = "issues_2800_2999/issue2943_type_a_empty_path_elements.rs"]
mod issue2943_type_a_empty_path_elements;
#[path = "issues_2800_2999/issue2944_allexport_local_readonly_regressions.rs"]
mod issue2944_allexport_local_readonly_regressions;
#[path = "issues_2800_2999/issue2945_allexport_array_no_export_regressions.rs"]
mod issue2945_allexport_array_no_export_regressions;
#[path = "issues_2800_2999/issue2946_assoc_subscript_single_eval_regressions.rs"]
mod issue2946_assoc_subscript_single_eval_regressions;
#[path = "issues_2800_2999/issue2947_posix_source_diagnostic_regressions.rs"]
mod issue2947_posix_source_diagnostic_regressions;
#[path = "issues_2800_2999/issue2948_monitor_flag_regressions.rs"]
mod issue2948_monitor_flag_regressions;
#[path = "issues_2800_2999/issue2955_shopt_help_regressions.rs"]
mod issue2955_shopt_help_regressions;
#[path = "issues_2800_2999/issue2956_numeric_arg_order_regressions.rs"]
mod issue2956_numeric_arg_order_regressions;
#[path = "issues_2800_2999/issue2957_set_apply_question_regressions.rs"]
mod issue2957_set_apply_question_regressions;
#[path = "issues_2800_2999/issue2958_valid_number_vtab_regressions.rs"]
mod issue2958_valid_number_vtab_regressions;
#[path = "issues_2800_2999/issue2959_set_keyword_lexical_harvest_regressions.rs"]
mod issue2959_set_keyword_lexical_harvest_regressions;
#[path = "issues_2800_2999/issue2960_set_onecmd_reader_regressions.rs"]
mod issue2960_set_onecmd_reader_regressions;
#[path = "issues_2800_2999/issue2961_set_ovi_forced_interactive_regressions.rs"]
mod issue2961_set_ovi_forced_interactive_regressions;
#[path = "issues_2800_2999/issue2963_allexport_scalar_over_indexed_array_regressions.rs"]
mod issue2963_allexport_scalar_over_indexed_array_regressions;
#[path = "issues_2800_2999/issue2964_declare_compound_in_function_allexport_regressions.rs"]
mod issue2964_declare_compound_in_function_allexport_regressions;
#[path = "issues_2800_2999/issue2965_printf_char_constant_locale_regressions.rs"]
mod issue2965_printf_char_constant_locale_regressions;
#[path = "issues_2800_2999/issue2966_shift_erange_word_regressions.rs"]
mod issue2966_shift_erange_word_regressions;
#[path = "issues_2800_2999/issue2969_debug_trap_break_continue_regressions.rs"]
mod issue2969_debug_trap_break_continue_regressions;
#[path = "issues_2800_2999/issue2970_getopts_optarg_bind_regressions.rs"]
mod issue2970_getopts_optarg_bind_regressions;
#[path = "issues_2800_2999/issue2971_setattr_array_assoc_priority_regressions.rs"]
mod issue2971_setattr_array_assoc_priority_regressions;
#[path = "issues_2800_2999/issue2972_declare_listing_filter_regressions.rs"]
mod issue2972_declare_listing_filter_regressions;
#[path = "issues_2800_2999/issue2973_declare_dynamic_cell_rendering_regressions.rs"]
mod issue2973_declare_dynamic_cell_rendering_regressions;
#[path = "issues_2800_2999/issue2974_local_f_nameless_regressions.rs"]
mod issue2974_local_f_nameless_regressions;
#[path = "issues_2800_2999/issue2975_unalias_bare_status_regressions.rs"]
mod issue2975_unalias_bare_status_regressions;
#[path = "issues_2800_2999/issue2979_printf_locale_guard_faces_regressions.rs"]
mod issue2979_printf_locale_guard_faces_regressions;
#[path = "issues_2800_2999/issue2980_declare_subscript_allexport_regressions.rs"]
mod issue2980_declare_subscript_allexport_regressions;
#[path = "issues_2800_2999/issue2981_conditional_pattern_regressions.rs"]
mod issue2981_conditional_pattern_regressions;
#[path = "issues_2800_2999/issue2982_background_wrapper_trap_prelude_regressions.rs"]
mod issue2982_background_wrapper_trap_prelude_regressions;
#[path = "issues_2800_2999/issue2983_background_wrapper_pgrp_kill_regressions.rs"]
mod issue2983_background_wrapper_pgrp_kill_regressions;
#[path = "issues_2800_2999/issue2984_function_comsub_regressions.rs"]
mod issue2984_function_comsub_regressions;
#[path = "issues_2800_2999/issue2984_source_special_filename_regressions.rs"]
mod issue2984_source_special_filename_regressions;
#[path = "issues_2800_2999/issue2987_respawn_conditional_word_quoting.rs"]
mod issue2987_respawn_conditional_word_quoting;
#[path = "issues_2800_2999/issue2991_debug_trap_comsub_hang_regressions.rs"]
mod issue2991_debug_trap_comsub_hang_regressions;
#[path = "issues_2800_2999/issue2999_comsub_suffix_backslash_fold.rs"]
mod issue2999_comsub_suffix_backslash_fold;
