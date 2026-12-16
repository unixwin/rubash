//! Grouped integration-test crate for rubash issues #4300-#4399
//! (rubash#4202: one test binary per issue range instead of one per
//! issue -- every top-level `tests/*.rs` file is a separately linked
//! binary). Add a pin for an issue in this range as a module here, not
//! as a new top-level `tests/issueNNNN_*.rs` stem. The #43xx pins that
//! were grouped before this crate existed live in `issues_4200_4299.rs`.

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
