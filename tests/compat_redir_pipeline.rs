mod common;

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
