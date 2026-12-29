//! rubash#4846:
//! 1. indirect pattern substitution (`${!ref/*/X}`, `${!ref//?/X}`) with special
//!    parameter targets (`$`, `#`, `?`, `-`, `!`) must resolve the target value.
//! 2. `$#` prefix/suffix pattern removal (`${##pat}`, `${###pat}`, `${#%pat}`,
//!    `${#%%pat}`) must distinguish shortest (`##` / `#%`) vs longest (`###` / `#%%`)
//!    without breaking `${##}` length.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn indirect_patsub_resolves_dollar_and_special_targets() {
    let out = run_script(
        r#"
set -- a b
ref='$'
printf 'dollar:%s\n' "${!ref/*/X}"
ref='#'
printf 'hash:%s|%s\n' "${!ref/*/X}" "${!ref/2/two}"
ref='?'
false
printf 'qmark:%s\n' "${!ref/*/X}"
ref='-'
printf 'flags:%s\n' "${!ref/*/X}"
ref='!'
printf 'bang_unset:%s\n' "${!ref/*/X}"
true &
bg=$!
wait "$bg"
printf 'bang_set:%s\n' "${!ref/*/X}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "dollar:X\nhash:X|two\nqmark:X\nflags:X\nbang_unset:\nbang_set:X\n"
    );
}

#[test]
fn dollar_hash_shortest_and_longest_prefix_suffix_removal_match_gnu() {
    let out = run_script(
        r#"
set -- a b
printf 'len2:%s\n' "${##}"
printf 'p2:%s|%s|%s|%s\n' "${##2}" "${###2}" "${##*}" "${###*}"
printf 's2:%s|%s|%s|%s\n' "${#%2}" "${#%%2}" "${#%*}" "${#%%*}"
set -- a b c d e f g h i j k l
printf 'len12:%s\n' "${##}"
printf 'p12:%s|%s|%s|%s\n' "${##1}" "${###1}" "${##1*}" "${###1*}"
printf 's12:%s|%s\n' "${#%2}" "${#%%2}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "len2:1\np2:||2|\ns2:||2|\nlen12:2\np12:2|2|2|\ns12:1|1\n"
    );
}
