//! Grouped integration-test crate for rubash issues #4400-#4599
//! (rubash#4202: one test binary per issue range). Add a pin for an
//! issue in this range as a module here, not as a new top-level
//! `tests/issueNNNN_*.rs` stem.

#[path = "issues_4400_4599/issue4411_function_ignored_trap_display.rs"]
mod issue4411_function_ignored_trap_display;
#[path = "issues_4400_4599/issue4421_pattern_escaped_backtick.rs"]
mod issue4421_pattern_escaped_backtick;
