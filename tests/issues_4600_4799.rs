//! Grouped regression tests for rubash issues #4600-#4799.

mod common;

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
#[path = "issues_4600_4799/issue4689_guarded_array_pathnames.rs"]
mod issue4689_guarded_array_pathnames;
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
#[path = "issues_4600_4799/issue4726_printf_file_order.rs"]
mod issue4726_printf_file_order;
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
