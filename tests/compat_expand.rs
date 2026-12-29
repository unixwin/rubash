#[path = "compat_expand/fuzz_declare_quoted_compound_status.rs"]
mod fuzz_declare_quoted_compound_status;

#[path = "compat_expand/fuzz_arith_shift_assign_nonvar.rs"]
mod fuzz_arith_shift_assign_nonvar;

#[path = "compat_expand/split_arith_beside_quotes_regressions.rs"]
mod split_arith_beside_quotes_regressions;

#[path = "compat_expand/arith_cache_fallback_regressions.rs"]
mod arith_cache_fallback_regressions;

#[path = "compat_expand/fuzz_arith_equality_precedence.rs"]
mod fuzz_arith_equality_precedence;

#[path = "compat_expand/fuzz_arith_integer_attr_effects.rs"]
mod fuzz_arith_integer_attr_effects;

#[path = "compat_expand/fuzz_arith_subscript_equals.rs"]
mod fuzz_arith_subscript_equals;

#[path = "compat_expand/array_compound_quote_regressions.rs"]
mod array_compound_quote_regressions;

#[path = "compat_expand/fuzz_arith_substring_parens.rs"]
mod fuzz_arith_substring_parens;

#[path = "compat_expand/array_length_view_regressions.rs"]
mod array_length_view_regressions;

#[path = "compat_expand/array_store_parity.rs"]
mod array_store_parity;

#[path = "compat_expand/arrdefault_quoted_array_default_regressions.rs"]
mod arrdefault_quoted_array_default_regressions;

#[path = "compat_expand/assign_prefix_subshell_regressions.rs"]
mod assign_prefix_subshell_regressions;

#[path = "compat_expand/assignment_chain_regressions.rs"]
mod assignment_chain_regressions;

#[path = "compat_expand/assignment_quote_roundtrip_regressions.rs"]
mod assignment_quote_roundtrip_regressions;

#[path = "compat_expand/cond_quoted_operator_regressions.rs"]
mod cond_quoted_operator_regressions;
#[path = "compat_expand/fuzz_brace_quoted_at_regressions.rs"]
mod fuzz_brace_quoted_at_regressions;

#[path = "compat_expand/brace_inert_word_regressions.rs"]
mod brace_inert_word_regressions;

#[path = "compat_expand/fuzz_positional_digit_split_regressions.rs"]
mod fuzz_positional_digit_split_regressions;

#[path = "compat_expand/carrier_byte_class_regressions.rs"]
mod carrier_byte_class_regressions;

#[path = "compat_expand/cond_regex_empty_branch_regressions.rs"]
mod cond_regex_empty_branch_regressions;

#[path = "compat_expand/cond_rhs_operator_regressions.rs"]
mod cond_rhs_operator_regressions;

#[path = "compat_expand/cond_syntax_near_regressions.rs"]
mod cond_syntax_near_regressions;

#[path = "compat_expand/comsub_nonascii_span_regressions.rs"]
mod comsub_nonascii_span_regressions;

#[path = "compat_expand/cond_xtrace_pattern_regressions.rs"]
mod cond_xtrace_pattern_regressions;

#[path = "compat_expand/decode_to_visible_text.rs"]
mod decode_to_visible_text;

#[path = "compat_expand/marker_leak_golden.rs"]
mod marker_leak_golden;

#[path = "compat_expand/marker_leak_golden_pty.rs"]
mod marker_leak_golden_pty;

// The marker registry source file, included so the registry-driven
// roundtrip module below iterates the live `MARKERS` table (rubash#2885
// E6; rustfmt resolves a crate-root `#[path]` against `tests/`, so the
// `../src/...` form is only valid here).
// The dead-code allow preserves the standalone crate-wide
// `#![allow(dead_code)]` the folded file used to carry: only a subset of
// the registry's helpers is consumed here.
#[allow(dead_code)]
#[path = "../src/executor/markers.rs"]
mod markers;

#[path = "compat_expand/marker_registry_roundtrips.rs"]
mod marker_registry_roundtrips;

#[path = "compat_expand/fuzz_at_word_escape_regressions.rs"]
mod fuzz_at_word_escape_regressions;

#[path = "compat_expand/fuzz_at_word_substitution_regressions.rs"]
mod fuzz_at_word_substitution_regressions;

#[path = "compat_expand/perf_assoc_element_miss_regressions.rs"]
mod perf_assoc_element_miss_regressions;

#[path = "compat_expand/posixexp2_comsub_regressions.rs"]
mod posixexp2_comsub_regressions;

#[path = "compat_expand/fuzz_quoted_star_split_regressions.rs"]
mod fuzz_quoted_star_split_regressions;

#[path = "compat_expand/quote_in_double_quote_regressions.rs"]
mod quote_in_double_quote_regressions;

#[path = "compat_expand/slice_view_regressions.rs"]
mod slice_view_regressions;

#[path = "compat_expand/fuzz_glob_extglob_empty_match_regressions.rs"]
mod fuzz_glob_extglob_empty_match_regressions;
#[path = "compat_expand/fuzz_glob_extglob_star_end_regressions.rs"]
mod fuzz_glob_extglob_star_end_regressions;
#[path = "compat_expand/fuzz_quoted_operator_operand_regressions.rs"]
mod fuzz_quoted_operator_operand_regressions;

#[path = "compat_expand/split_element_assignment_rhs_regressions.rs"]
mod split_element_assignment_rhs_regressions;

#[path = "compat_expand/split_compound_quoted_null_regressions.rs"]
mod split_compound_quoted_null_regressions;

#[path = "compat_expand/typed_braced_word_regressions.rs"]
mod typed_braced_word_regressions;

#[path = "compat_expand/typed_transform_regressions.rs"]
mod typed_transform_regressions;

#[path = "compat_expand/typed_word_argument_regressions.rs"]
mod typed_word_argument_regressions;

#[path = "compat_expand/utf8_mojibake_regressions.rs"]
mod utf8_mojibake_regressions;

#[path = "compat_expand/word_byte_char_matching_regressions.rs"]
mod word_byte_char_matching_regressions;

#[path = "compat_expand/wt56_dolbrace_first_close_regressions.rs"]
mod wt56_dolbrace_first_close_regressions;

#[path = "compat_expand/array_write_path_regressions.rs"]
mod array_write_path_regressions;

#[path = "compat_expand/fuzz_suffix_replace_underflow_regressions.rs"]
mod fuzz_suffix_replace_underflow_regressions;

#[path = "compat_expand/fuzz_glob_double_slash_regressions.rs"]
mod fuzz_glob_double_slash_regressions;

#[path = "compat_expand/glob_patsub_single_pass_regressions.rs"]
mod glob_patsub_single_pass_regressions;

#[path = "compat_expand/array_element_view_regressions.rs"]
mod array_element_view_regressions;
#[path = "compat_expand/glob_removal_segment_regressions.rs"]
mod glob_removal_segment_regressions;

#[path = "compat_expand/arith_element_write_regressions.rs"]
mod arith_element_write_regressions;
#[path = "compat_expand/element_append_in_place_regressions.rs"]
mod element_append_in_place_regressions;
#[path = "compat_expand/element_builtin_regressions.rs"]
mod element_builtin_regressions;

#[path = "compat_runtime_api/debugger_flag_gnu_parity.rs"]
mod debugger_flag_gnu_parity;

#[path = "compat_runtime_api/deep_audit_b2_walks.rs"]
mod deep_audit_b2_walks;

#[path = "compat_runtime_api/deep_audit_b6_diagnostics.rs"]
mod deep_audit_b6_diagnostics;

#[path = "compat_runtime_api/host_internal_trap_suppression.rs"]
mod host_internal_trap_suppression;

#[path = "compat_runtime_api/issue_s6_subshell_state_isolation.rs"]
mod issue_s6_subshell_state_isolation;

#[path = "compat_runtime_api/multi_session_isolation.rs"]
mod multi_session_isolation;

#[path = "compat_runtime_api/profiler_regressions.rs"]
mod profiler_regressions;

#[path = "compat_runtime_api/session_api.rs"]
mod session_api;

#[path = "compat_runtime_api/session_ast.rs"]
mod session_ast;

#[path = "compat_runtime_api/session_api_interrupt.rs"]
mod session_api_interrupt;

#[path = "compat_runtime_api/session_threading_contract.rs"]
mod session_threading_contract;

#[path = "compat_runtime_api/signal_trap_coverage_regressions.rs"]
mod signal_trap_coverage_regressions;

#[path = "compat_runtime_api/typed_cell_coherence_fuzz.rs"]
mod typed_cell_coherence_fuzz;

#[path = "oils_spec_regressions/oils_spec_arith_regressions.rs"]
mod oils_spec_arith_regressions;

#[path = "oils_spec_regressions/oils_spec_array_regressions.rs"]
mod oils_spec_array_regressions;

#[path = "oils_spec_regressions/oils_spec_assoc_append_regressions.rs"]
mod oils_spec_assoc_append_regressions;

#[path = "oils_spec_regressions/oils_spec_bracket_shift_regressions.rs"]
mod oils_spec_bracket_shift_regressions;

#[path = "compat_expand/storage_ansi_c_words_regressions.rs"]
mod storage_ansi_c_words_regressions;

#[path = "compat_runtime_api/redirected_builtin_descriptors.rs"]
mod redirected_builtin_descriptors;

#[path = "compat_runtime_api/startup_fd_table.rs"]
mod startup_fd_table;

#[path = "compat_expand/fuzz_glob_array_transport_regressions.rs"]
mod fuzz_glob_array_transport_regressions;

#[path = "compat_expand/split_quoted_element_assignment_regressions.rs"]
mod split_quoted_element_assignment_regressions;
