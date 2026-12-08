//! Grouped integration-test crate for rubash issues #4400-#4499
//! (rubash#4202: one test binary per issue range instead of one per
//! issue -- every top-level `tests/*.rs` file is a separately linked
//! binary). Add a pin for an issue in this range as a module here, not
//! as a new top-level `tests/issueNNNN_*.rs` stem.

#[path = "issues_4400_4499/issue4411_function_ignored_trap_display.rs"]
mod issue4411_function_ignored_trap_display;
