//! Grouped integration-test crate for rubash issues #4400-#4499
//! (rubash#4202: one test binary per issue range instead of one per
//! issue -- every top-level `tests/*.rs` file is a separately linked
//! binary). Add a pin for an issue in this range as a module here, not
//! as a new top-level `tests/issueNNNN_*.rs` stem.

#[path = "issues_4400_4499/issue4421_pattern_word_escaped_backtick.rs"]
mod issue4421_pattern_word_escaped_backtick;
