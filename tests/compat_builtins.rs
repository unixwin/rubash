mod common;

#[path = "compat_builtins/a3_f1_sparse_declare_order.rs"]
mod a3_f1_sparse_declare_order;

#[path = "compat_builtins/a3_f3_read_ifs_backslash.rs"]
mod a3_f3_read_ifs_backslash;

#[path = "compat_builtins/a3_f4_mapfile_callback_modifies.rs"]
mod a3_f4_mapfile_callback_modifies;

#[path = "compat_builtins/a3_r58b_type_slash_names.rs"]
mod a3_r58b_type_slash_names;

#[path = "compat_builtins/empty_operand_funnel_regressions.rs"]
mod empty_operand_funnel_regressions;

#[path = "compat_builtins/enable_dynamic_loading.rs"]
mod enable_dynamic_loading;

#[path = "compat_builtins/help_pages.rs"]
mod help_pages;

#[path = "compat_builtins/help_pattern_scan_regressions.rs"]
mod help_pattern_scan_regressions;

#[path = "compat_builtins/pr2822_compgen_directory_symlinks_regressions.rs"]
mod pr2822_compgen_directory_symlinks_regressions;

#[path = "compat_builtins/readonly_mark_alloc_regressions.rs"]
mod readonly_mark_alloc_regressions;

#[path = "compat_builtins/rm_directory_semantics.rs"]
mod rm_directory_semantics;

#[path = "compat_builtins/script_driver_history_in_regressions.rs"]
mod script_driver_history_in_regressions;

#[path = "compat_builtins/set_shopt_option_state_regressions.rs"]
mod set_shopt_option_state_regressions;

#[path = "compat_builtins/shift_count_edge_regressions.rs"]
mod shift_count_edge_regressions;

#[path = "compat_builtins/type_p_flag_regressions.rs"]
mod type_p_flag_regressions;

#[path = "compat_redir_pipeline/case_command_head_bash_command_regressions.rs"]
mod case_command_head_bash_command_regressions;

#[path = "compat_redir_pipeline/cat_redirect_stream_regressions.rs"]
mod cat_redirect_stream_regressions;

#[path = "compat_redir_pipeline/d11_pipeline_squote_carrier_regressions.rs"]
mod d11_pipeline_squote_carrier_regressions;

#[path = "compat_redir_pipeline/fd0_consumption_cursor_transport_units.rs"]
mod fd0_consumption_cursor_transport_units;

#[path = "compat_redir_pipeline/heredoc_regressions.rs"]
mod heredoc_regressions;

#[path = "compat_redir_pipeline/mapfile_procsub_redirect_drain.rs"]
mod mapfile_procsub_redirect_drain;

#[path = "compat_redir_pipeline/o1_parse_expand_exec_regressions.rs"]
mod o1_parse_expand_exec_regressions;

#[path = "compat_redir_pipeline/parser_heredoc_fifo.rs"]
mod parser_heredoc_fifo;

#[path = "compat_redir_pipeline/parser_redirection_tests.rs"]
mod parser_redirection_tests;

#[path = "compat_redir_pipeline/pipeline_dev_stdin_operand_streaming.rs"]
mod pipeline_dev_stdin_operand_streaming;

#[path = "compat_redir_pipeline/pipeline_escaped_blank_operand_regressions.rs"]
mod pipeline_escaped_blank_operand_regressions;

#[path = "compat_redir_pipeline/pipeline_stderr_redirect_streaming.rs"]
mod pipeline_stderr_redirect_streaming;

#[path = "compat_redir_pipeline/pipeline_streaming_regressions.rs"]
mod pipeline_streaming_regressions;

#[path = "compat_redir_pipeline/stdin_mirror_record_regressions.rs"]
mod stdin_mirror_record_regressions;

#[path = "compat_redir_pipeline/stdin_multibyte_regressions.rs"]
mod stdin_multibyte_regressions;

#[path = "compat_windows/bash_shim_tests.rs"]
mod bash_shim_tests;

#[path = "compat_windows/c_stub_regressions.rs"]
mod c_stub_regressions;

#[path = "compat_windows/console_window_gate.rs"]
mod console_window_gate;

#[path = "compat_windows/dual_layer_etc_fallback_regressions.rs"]
mod dual_layer_etc_fallback_regressions;

#[path = "compat_windows/ms_stopbleed_regressions.rs"]
mod ms_stopbleed_regressions;

#[path = "compat_windows/native_tmpdir_prefix.rs"]
mod native_tmpdir_prefix;

#[path = "compat_windows/winux_purge_s3_shell_root_bridge_regressions.rs"]
mod winux_purge_s3_shell_root_bridge_regressions;

#[path = "niubash_regressions/issue_niubash1001_env_posix_path_conv.rs"]
mod issue_niubash1001_env_posix_path_conv;

#[path = "niubash_regressions/niubash1182_group_function_keyword_names.rs"]
mod niubash1182_group_function_keyword_names;

#[path = "niubash_regressions/niubash1183_respawn_extglob_import.rs"]
mod niubash1183_respawn_extglob_import;

#[path = "niubash_regressions/niubash1508_env_import_extglob.rs"]
mod niubash1508_env_import_extglob;

#[path = "niubash_regressions/niubash508_arith_bare_empty_array_regressions.rs"]
mod niubash508_arith_bare_empty_array_regressions;

#[path = "niubash_regressions/niubash529_532_533_534_536_engine_regressions.rs"]
mod niubash529_532_533_534_536_engine_regressions;

#[path = "niubash_regressions/niubash993_command_v_emulated.rs"]
mod niubash993_command_v_emulated;

#[path = "niubash_regressions/niubash993_declare_a_dynamic_listing.rs"]
mod niubash993_declare_a_dynamic_listing;

#[path = "niubash_regressions/niubash993_drive_root_pwd.rs"]
mod niubash993_drive_root_pwd;

#[path = "niubash_regressions/niubash993_e2big_wording.rs"]
mod niubash993_e2big_wording;

#[path = "niubash_regressions/niubash993_nounset_assign_visibility.rs"]
mod niubash993_nounset_assign_visibility;

#[path = "niubash_regressions/niubash993_pwd_w.rs"]
mod niubash993_pwd_w;

#[path = "niubash_regressions/niubash995_compound_bare_element_backslash.rs"]
mod niubash995_compound_bare_element_backslash;

#[path = "niubash_regressions/niubash1312_array_dquote_escape.rs"]
mod niubash1312_array_dquote_escape;

#[path = "compat_redir_pipeline/compound_writer_redirect_streaming.rs"]
mod compound_writer_redirect_streaming;
