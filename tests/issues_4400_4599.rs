//! Grouped integration-test crate for rubash issues #4400-#4599
//! (rubash#4202: one test binary per issue range). Add a pin for an
//! issue in this range as a module here, not as a new top-level
//! `tests/issueNNNN_*.rs` stem.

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
