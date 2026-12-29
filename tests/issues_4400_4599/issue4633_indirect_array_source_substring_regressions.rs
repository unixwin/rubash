//! Issue rubash#4633: `${!y[@]:off:len}`, `${!y[*]:off:len}`, and `${!y[0]:off:len}`
//! indirect substring expansion when the indirect source resolves to an array
//! reference (such as `arr[@]` / `arr[*]`), positional parameter (`@` / `*`),
//! or scalar target.
//!
//! GNU bash's `parameter_brace_expand_indir` resolves the subscripted indirect
//! holder (`y[@]`, `y[*]`, `y[0]`) to its target name `t`, validates `t`, and
//! then slices `t` (positive, negative, and out-of-range offsets; negative
//! lengths on scalar vs list targets). Previously, rubash's
//! `indirect_holder_target_name` returned `None` for scalar `y[@]`/`y[*]`,
//! `indirect_substring_parameter` looked up raw `env_vars.get(indirect_name)`,
//! `array_at_word_values` dropped the `!` prefix on unquoted `${!y[@]:...}`,
//! and `substring_offset_bound` measured `!src` directly instead of the
//! resolved target.
//!
//! Expected outputs verified against GNU bash.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4633_indirect_array_source_positive_negative_and_oor_offsets() {
    let (stdout, stderr, code) = rubash(
        r#"
arr=(a b c)
y='arr[@]'
printf 'p02:'; printf '<%s>' "${!y[@]:0:2}"; printf '\n'
printf 'p12:'; printf '<%s>' "${!y[@]:1:2}"; printf '\n'
printf 'n11:'; printf '<%s>' "${!y[@]: -1:1}"; printf '\n'
printf 'n22:'; printf '<%s>' "${!y[@]: -2:2}"; printf '\n'
printf 'n32:'; printf '<%s>' "${!y[@]: -3:2}"; printf '\n'
printf 'n42:'; printf '<%s>' "${!y[@]: -4:2}"; printf '\n'
printf 'open:'; printf '<%s>' "${!y[@]:1}"; printf '\n'
printf 'nopen:'; printf '<%s>' "${!y[@]: -2}"; printf '\n'
printf 'unq:'; printf '<%s>' ${!y[@]:0:2}; printf '\n'
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "p02:<a><b>\n",
            "p12:<b><c>\n",
            "n11:<c>\n",
            "n22:<b><c>\n",
            "n32:<a><b>\n",
            "n42:<>\n",
            "open:<b><c>\n",
            "nopen:<b><c>\n",
            "unq:<a><b>\n",
        )
    );
}

#[test]
fn issue4633_indirect_star_zero_and_single_element_array_holders() {
    let (stdout, stderr, code) = rubash(
        r#"
arr=(a b c)
y='arr[@]'
printf 'star:'; printf '<%s>' "${!y[*]:0:2}"; printf '\n'
printf 'star_neg:'; printf '<%s>' "${!y[*]: -2:2}"; printf '\n'
printf 'zero:'; printf '<%s>' "${!y[0]:0:2}"; printf '\n'
printf 'zero_neg:'; printf '<%s>' "${!y[0]: -2:2}"; printf '\n'
y=('arr[@]')
printf 'arr1:'; printf '<%s>' "${!y[@]:0:2}"; printf '\n'
printf 'arr1_neg:'; printf '<%s>' "${!y[@]: -2:2}"; printf '\n'
y=('arr[@]' 'other')
printf 'arr2_zero:'; printf '<%s>' "${!y[0]: -2:2}"; printf '\n'
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "star:<a><b>\n",
            "star_neg:<b><c>\n",
            "zero:<a><b>\n",
            "zero_neg:<b><c>\n",
            "arr1:<a><b>\n",
            "arr1_neg:<b><c>\n",
            "arr2_zero:<b><c>\n",
        )
    );
}

#[test]
fn issue4633_indirect_array_negative_length_and_oor_precedence() {
    let (stdout, stderr, code) = rubash(
        r#"
arr=(a b c)
y='arr[@]'
printf 'oor_neg:'; printf '<%s>' "${!y[@]: -9:-1}"; printf '\n'
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "oor_neg:<>\n");

    let (stdout, stderr, code) = rubash(
        r#"
arr=(a b c)
y='arr[@]'
printf '<%s>\n' "${!y[@]:0:-1}"
"#,
    );
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4633_indirect_scalar_sparse_ifs_and_nameref_holders() {
    let (stdout, stderr, code) = rubash(
        r#"
str='abcdef'
y='str'
printf 's02:<%s>\n' "${!y[@]:0:2}"
printf 's1n1:<%s>\n' "${!y[@]:1:-1}"
printf 'sn32:<%s>\n' "${!y[@]: -3:2}"
printf 'sstar:<%s>\n' "${!y[*]:1:-1}"
printf 's0:<%s>\n' "${!y[0]:1:-1}"

sparse=([2]=a [5]=b [9]=c)
y='sparse[@]'
printf 'sp_n5:'; printf '<%s>' "${!y[@]: -5:2}"; printf '\n'
printf 'sp_2:'; printf '<%s>' "${!y[@]:2:2}"; printf '\n'

IFS=:
arr=(a b c)
y='arr[*]'
printf 'ifs_q:'; printf '<%s>' "${!y[@]:0:2}"; printf '\n'
printf 'ifs_u:'; printf '<%s>' ${!y[@]:0:2}; printf '\n'

unset IFS
x='arr[@]'
declare -n r=x
printf 'nref:'; printf '<%s>' "${!r[@]: -2:2}"; printf '\n'
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "s02:<ab>\n",
            "s1n1:<bcde>\n",
            "sn32:<de>\n",
            "sstar:<bcde>\n",
            "s0:<bcde>\n",
            "sp_n5:<b><c>\n",
            "sp_2:<a><b>\n",
            "ifs_q:<a:b>\n",
            "ifs_u:<a><b>\n",
            "nref:<b><c>\n",
        )
    );

    let (stdout, stderr, code) = rubash(
        r#"
str='abcdef'
y='str'
printf '<%s>\n' "${!y[@]:4:-3}"
"#,
    );
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-3: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4633_indirect_positional_targets_and_invalid_holders() {
    let (stdout, stderr, code) = rubash(
        r#"
set -- x y z
y='@'
printf 'at_q:'; printf '<%s>' "${!y[@]:1:2}"; printf '\n'
printf 'at_u:'; printf '<%s>' ${!y[@]:1:2}; printf '\n'
y='*'
printf 'star_u:'; printf '<%s>' ${!y[@]:1:2}; printf '\n'
IFS=:
printf 'star_ifs_q:'; printf '<%s>' "${!y[@]:1:2}"; printf '\n'
printf 'star_ifs_u:'; printf '<%s>' ${!y[@]:1:2}; printf '\n'
unset IFS
set --
y='@'
printf 'at_empty:'; printf '<%s>' "${!y[@]:0:1}"; printf '\n'
y=()
printf 'empty_arr:'; printf '<%s>' "${!y[@]:0:2}"; printf '\n'
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "at_q:<x><y>\n",
            "at_u:<x><y>\n",
            "star_u:<x><y>\n",
            "star_ifs_q:<x y>\n",
            "star_ifs_u:<x y>\n",
            "at_empty:<>\n",
            "empty_arr:<>\n",
        )
    );

    let (stdout, stderr, code) = rubash(
        r#"
aa=111 bb=222
y=(aa bb)
printf '<%s>\n' "${!y[@]:0:2}"
"#,
    );
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(stderr.contains("invalid variable name"), "stderr: {stderr}");

    let (stdout, stderr, code) = rubash(
        r#"
unset y
printf '<%s>\n' "${!y[@]:0:2}"
"#,
    );
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("invalid indirect expansion"),
        "stderr: {stderr}"
    );
}
