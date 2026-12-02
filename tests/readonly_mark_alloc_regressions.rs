//! Regression pin (captain perf lane, 2026-12-02): the `readonly`
//! builtin's already-readonly membership check must not render the full
//! readonly variable list per operand. The old `marked_vars` call in
//! `apply_readonly_arg` cost O(n) allocations per mark in the number of
//! readonly variables (shellbench readonly_assign / readonly_space at
//! 25.0x GNU; per-mark cost grew ~0.73us per existing readonly variable
//! in decomposition probes). The check is now the O(1) structured-flag
//! query `VarTable::is_marked`, like every other declare-family reader.
//!
//! The allocation assertions need `--features alloc-counter` (the
//! rubash#2812 facility); the default build keeps a presence test only.

use std::process::Command;

#[cfg(not(feature = "alloc-counter"))]
#[test]
fn readonly_mark_pin_present_in_default_build() {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(bin)
        .args(["-c", "readonly z=1; readonly z; echo $z"])
        .output()
        .expect("run rubash binary");
    assert!(output.status.success(), "rubash failed: {:?}", output);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1");
}

#[cfg(feature = "alloc-counter")]
mod alloc_counter_enabled {
    use super::*;

    fn alloc_count_for(script: &str) -> u64 {
        let bin = env!("CARGO_BIN_EXE_rubash");
        let output = Command::new(bin)
            .env("RUBASH_ALLOC_STATS", "1")
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert!(output.status.success(), "rubash failed: {:?}", output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for tok in stderr.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                if k == "alloc_count" {
                    if let Ok(n) = v.parse::<u64>() {
                        return n;
                    }
                }
            }
        }
        panic!("no alloc_count in stats output: {stderr}");
    }

    #[test]
    fn readonly_remark_allocations_do_not_scale_with_readonly_population() {
        let create =
            "for ((k=0;k<2000;k++)); do readonly rv$k=1; done";
        let remark = "for ((k=0;k<2000;k++)); do readonly rv$k=1; done; \
                      y=1; readonly y; \
                      for ((k=0;k<2000;k++)); do readonly y; done";
        let base = alloc_count_for(create);
        let probe = alloc_count_for(remark);
        assert!(
            probe < base + 200_000,
            "2000 attr-only re-marks over a 2000-entry readonly population \
             must be O(1) per mark: base={base} probe={probe}"
        );
    }
}
