//! Regression pin for rubash#4334: array-subscript expansion and
//! `[[ -v name[sub] ]]` must not do whole-array work per access.
//!
//! Two faces, both measured on the shipped 1.5.3 binary against the
//! GNU bash 5.3.20 oracle (captain characterization,
//! lane-condtest-perf-2026-12-02):
//! - `${arr[i]}` paid a fixed premium over `$v` (~+12 µs shipped):
//!   every fetch ran the full subscript expand + scan-carry + evalexp
//!   pipeline, even for a clean decimal literal whose expansion is
//!   the identity and whose value sits in the structured cell.
//! - `[[ -v arr[i] ]]` was O(array size) per call: the `-v` verdict
//!   full-parsed the serialized storage into a Vec of cloned Strings
//!   (~4.2 ms per call on a 10,000-element array in debug probes,
//!   linear in the size). GNU answers both with a single lookup.
//!
//! The fix adds a literal-subscript fast lane beside the existing
//! negative-literal lane in the element fetch (plus an identity bail
//! for expansion-free subscript text), and makes the `-v` storage
//! queries streaming (same yielded-index set, early exit, no clones).
//!
//! The allocation assertions need `--features alloc-counter` (the
//! rubash#2812 facility); the default build keeps a presence test
//! only (same split as the rubash#4326 readonly pin).

use std::process::Command;

#[cfg(not(feature = "alloc-counter"))]
#[test]
fn subscript_expansion_pin_present_in_default_build() {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(bin)
        .args([
            "-c",
            "arr=(a b c); sparse=(); sparse[100]=x; \
             echo ${arr[1]}; [[ -v arr[1] ]] && echo v-hit; \
             [[ -v sparse[100] ]] && echo v-sparse; \
             [[ -v arr[9] ]] || echo v-miss",
        ])
        .output()
        .expect("run rubash binary");
    assert!(output.status.success(), "rubash failed: {:?}", output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "b\nv-hit\nv-sparse\nv-miss\n"
    );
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

    fn big_array_setup(elements: usize) -> String {
        let values: Vec<String> = (0..elements).map(|i| i.to_string()).collect();
        format!("arr=({})", values.join(" "))
    }

    #[test]
    fn dash_v_allocations_do_not_scale_with_array_size() {
        // Same population in both scripts; only the measured loop
        // differs. Pre-fix, each `-v` verdict full-parsed the storage
        // and cloned every element's String: 1000 verdicts over a
        // 10,000-element array allocated >= 10,000,000 Strings.
        let setup = big_array_setup(10_000);
        let base = alloc_count_for(&setup);
        let probe = alloc_count_for(&format!(
            "{setup}; for ((i=0;i<1000;i++)); do [[ -v arr[1] ]]; done; :"
        ));
        assert!(
            probe < base + 400_000,
            "1000 `-v` verdicts over a 10,000-element array must be \
             O(1) allocations per verdict: base={base} probe={probe}"
        );
    }

    #[test]
    fn dash_v_miss_allocations_do_not_scale_with_array_size() {
        let setup = big_array_setup(10_000);
        let base = alloc_count_for(&setup);
        let probe = alloc_count_for(&format!(
            "{setup}; for ((i=0;i<1000;i++)); do [[ -v arr[50000] ]]; done; :"
        ));
        assert!(
            probe < base + 400_000,
            "1000 missed `-v` verdicts over a 10,000-element array \
             must be O(1) allocations per verdict: base={base} probe={probe}"
        );
    }
}
