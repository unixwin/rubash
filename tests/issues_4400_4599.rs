//! Grouped integration-test crate for rubash issues #4400-#4599
//! (rubash#4202: one test binary per issue range). Add a pin for an
//! issue in this range as a module here, not as a new top-level
//! `tests/issueNNNN_*.rs` stem.

#[path = "issues_4400_4599/issue4419_quoted_at_slice.rs"]
mod issue4419_quoted_at_slice;
#[path = "issues_4400_4599/issue4421_pattern_escaped_backtick.rs"]
mod issue4421_pattern_escaped_backtick;

#[path = "issues_4400_4599/issue4440_exported_function_comsub_case_subject.rs"]
mod issue4440_exported_function_comsub_case_subject;

#[path = "issues_4400_4599/issue4445_putioerr_write_error.rs"]
mod issue4445_putioerr_write_error;

#[path = "issues_4400_4599/issue4441_posparam_at_in_braced_op.rs"]
mod issue4441_posparam_at_in_braced_op;

#[path = "issues_4400_4599/issue4444_glob_quoted_segment_posix_tempenv.rs"]
mod issue4444_glob_quoted_segment_posix_tempenv;

#[path = "issues_4400_4599/issue4452_conditional_data_operand_dequote.rs"]
mod issue4452_conditional_data_operand_dequote;

#[path = "issues_4400_4599/issue4447_negative_length_declare_slice.rs"]
mod issue4447_negative_length_declare_slice;

#[path = "issues_4400_4599/issue4489_skip_raw_comsub_quote_fallthrough.rs"]
mod issue4489_skip_raw_comsub_quote_fallthrough;
#[path = "issues_4400_4599/issue4519_quoted_braces_no_exponential_expand.rs"]
mod issue4519_quoted_braces_no_exponential_expand;
#[path = "issues_4400_4599/issue4520_for_quoted_at_ctlesc_leak.rs"]
mod issue4520_for_quoted_at_ctlesc_leak;
#[path = "issues_4400_4599/issue4569_embedded_argv0_funcname.rs"]
mod issue4569_embedded_argv0_funcname;
