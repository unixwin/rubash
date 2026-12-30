{
  "nbformat": 4,
  "nbformat_minor": 5,
  "metadata": {
    "jupytext": {
      "main_language": "rust",
      "notebook_metadata_filter": "-all",
      "cell_metadata_filter": "-all",
      "text_representation": {
        "extension": ".rs",
        "format_name": "light"
      }
    }
  },
  "cells": [
    {
      "id": "a61da5e5",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "mod common;",
      "outputs": []
    },
    {
      "id": "7d171ea0",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/a3_f1_sparse_declare_order.rs\"]\nmod a3_f1_sparse_declare_order;",
      "outputs": []
    },
    {
      "id": "2fbc02a2",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/a3_f3_read_ifs_backslash.rs\"]\nmod a3_f3_read_ifs_backslash;",
      "outputs": []
    },
    {
      "id": "35143f3d",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/a3_f4_mapfile_callback_modifies.rs\"]\nmod a3_f4_mapfile_callback_modifies;",
      "outputs": []
    },
    {
      "id": "4a4d01d8",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/a3_r58b_type_slash_names.rs\"]\nmod a3_r58b_type_slash_names;",
      "outputs": []
    },
    {
      "id": "36b54239",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/empty_operand_funnel_regressions.rs\"]\nmod empty_operand_funnel_regressions;",
      "outputs": []
    },
    {
      "id": "a410f496",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/enable_dynamic_loading.rs\"]\nmod enable_dynamic_loading;",
      "outputs": []
    },
    {
      "id": "ebf08da6",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/help_pages.rs\"]\nmod help_pages;",
      "outputs": []
    },
    {
      "id": "e8bf77e8",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/help_pattern_scan_regressions.rs\"]\nmod help_pattern_scan_regressions;",
      "outputs": []
    },
    {
      "id": "c1947f20",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/pr2822_compgen_directory_symlinks_regressions.rs\"]\nmod pr2822_compgen_directory_symlinks_regressions;",
      "outputs": []
    },
    {
      "id": "bd11aac3",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/readonly_mark_alloc_regressions.rs\"]\nmod readonly_mark_alloc_regressions;",
      "outputs": []
    },
    {
      "id": "07c6ead4",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/rm_directory_semantics.rs\"]\nmod rm_directory_semantics;",
      "outputs": []
    },
    {
      "id": "dfb3c8e0",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/script_driver_history_in_regressions.rs\"]\nmod script_driver_history_in_regressions;",
      "outputs": []
    },
    {
      "id": "7371a483",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/set_shopt_option_state_regressions.rs\"]\nmod set_shopt_option_state_regressions;",
      "outputs": []
    },
    {
      "id": "71533945",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/shift_count_edge_regressions.rs\"]\nmod shift_count_edge_regressions;",
      "outputs": []
    },
    {
      "id": "db685fdb",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_builtins/type_p_flag_regressions.rs\"]\nmod type_p_flag_regressions;",
      "outputs": []
    },
    {
      "id": "9ba1b35b",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/case_command_head_bash_command_regressions.rs\"]\nmod case_command_head_bash_command_regressions;",
      "outputs": []
    },
    {
      "id": "35f2db3f",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/cat_redirect_stream_regressions.rs\"]\nmod cat_redirect_stream_regressions;",
      "outputs": []
    },
    {
      "id": "9e16d6c4",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/d11_pipeline_squote_carrier_regressions.rs\"]\nmod d11_pipeline_squote_carrier_regressions;",
      "outputs": []
    },
    {
      "id": "1cdb10dd",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/fd0_consumption_cursor_transport_units.rs\"]\nmod fd0_consumption_cursor_transport_units;",
      "outputs": []
    },
    {
      "id": "185edfd8",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/heredoc_regressions.rs\"]\nmod heredoc_regressions;",
      "outputs": []
    },
    {
      "id": "ab48fb75",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/mapfile_procsub_redirect_drain.rs\"]\nmod mapfile_procsub_redirect_drain;",
      "outputs": []
    },
    {
      "id": "5a5b9464",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/o1_parse_expand_exec_regressions.rs\"]\nmod o1_parse_expand_exec_regressions;",
      "outputs": []
    },
    {
      "id": "0b7a1597",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/parser_heredoc_fifo.rs\"]\nmod parser_heredoc_fifo;",
      "outputs": []
    },
    {
      "id": "742a5dea",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/parser_redirection_tests.rs\"]\nmod parser_redirection_tests;",
      "outputs": []
    },
    {
      "id": "cc3de699",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/pipeline_escaped_blank_operand_regressions.rs\"]\nmod pipeline_escaped_blank_operand_regressions;",
      "outputs": []
    },
    {
      "id": "baaeacb6",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/pipeline_stderr_redirect_streaming.rs\"]\nmod pipeline_stderr_redirect_streaming;",
      "outputs": []
    },
    {
      "id": "50992097",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/pipeline_streaming_regressions.rs\"]\nmod pipeline_streaming_regressions;",
      "outputs": []
    },
    {
      "id": "bb66dd0f",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/stdin_mirror_record_regressions.rs\"]\nmod stdin_mirror_record_regressions;",
      "outputs": []
    },
    {
      "id": "3e3ef3da",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_redir_pipeline/stdin_multibyte_regressions.rs\"]\nmod stdin_multibyte_regressions;",
      "outputs": []
    },
    {
      "id": "ec8a7877",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/bash_shim_tests.rs\"]\nmod bash_shim_tests;",
      "outputs": []
    },
    {
      "id": "a8a1068c",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/c_stub_regressions.rs\"]\nmod c_stub_regressions;",
      "outputs": []
    },
    {
      "id": "fcdb99da",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/console_window_gate.rs\"]\nmod console_window_gate;",
      "outputs": []
    },
    {
      "id": "d3d06fa3",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/dual_layer_etc_fallback_regressions.rs\"]\nmod dual_layer_etc_fallback_regressions;",
      "outputs": []
    },
    {
      "id": "1fd0d2f5",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/ms_stopbleed_regressions.rs\"]\nmod ms_stopbleed_regressions;",
      "outputs": []
    },
    {
      "id": "78bceadd",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/native_tmpdir_prefix.rs\"]\nmod native_tmpdir_prefix;",
      "outputs": []
    },
    {
      "id": "34a8db8a",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"compat_windows/winux_purge_s3_shell_root_bridge_regressions.rs\"]\nmod winux_purge_s3_shell_root_bridge_regressions;",
      "outputs": []
    },
    {
      "id": "5675f175",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/issue_niubash1001_env_posix_path_conv.rs\"]\nmod issue_niubash1001_env_posix_path_conv;",
      "outputs": []
    },
    {
      "id": "27da8510",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash1182_group_function_keyword_names.rs\"]\nmod niubash1182_group_function_keyword_names;",
      "outputs": []
    },
    {
      "id": "ecf515e8",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash1183_respawn_extglob_import.rs\"]\nmod niubash1183_respawn_extglob_import;",
      "outputs": []
    },
    {
      "id": "f5102a06",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash1508_env_import_extglob.rs\"]\nmod niubash1508_env_import_extglob;",
      "outputs": []
    },
    {
      "id": "dbf17b23",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash508_arith_bare_empty_array_regressions.rs\"]\nmod niubash508_arith_bare_empty_array_regressions;",
      "outputs": []
    },
    {
      "id": "738fc7d2",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash529_532_533_534_536_engine_regressions.rs\"]\nmod niubash529_532_533_534_536_engine_regressions;",
      "outputs": []
    },
    {
      "id": "adde928b",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash993_command_v_emulated.rs\"]\nmod niubash993_command_v_emulated;",
      "outputs": []
    },
    {
      "id": "41f24daa",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash993_declare_a_dynamic_listing.rs\"]\nmod niubash993_declare_a_dynamic_listing;",
      "outputs": []
    },
    {
      "id": "9126db79",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash993_drive_root_pwd.rs\"]\nmod niubash993_drive_root_pwd;",
      "outputs": []
    },
    {
      "id": "79ee43cf",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash993_e2big_wording.rs\"]\nmod niubash993_e2big_wording;",
      "outputs": []
    },
    {
      "id": "6c617a7a",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash993_nounset_assign_visibility.rs\"]\nmod niubash993_nounset_assign_visibility;",
      "outputs": []
    },
    {
      "id": "68e6e715",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash993_pwd_w.rs\"]\nmod niubash993_pwd_w;",
      "outputs": []
    },
    {
      "id": "50580317",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash995_compound_bare_element_backslash.rs\"]\nmod niubash995_compound_bare_element_backslash;",
      "outputs": []
    },
    {
      "id": "bc0f0ba5",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "#[path = \"niubash_regressions/niubash1312_array_dquote_escape.rs\"]\nmod niubash1312_array_dquote_escape;",
      "outputs": []
    }
  ]
}