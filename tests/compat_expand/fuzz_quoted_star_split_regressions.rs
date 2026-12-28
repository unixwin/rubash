//! `"$*"` next to an unquoted expansion was field-split: `$e"$*"` with an
//! empty `e` gave one word per positional parameter. A quoted `$*` is one
//! string (GNU `string_list_dollar_star()`, subst.c:2902, reached from
//! `string_list_pos_params()`), and quoted text never splits. `"${*}"`
//! already behaved.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20 with
//! script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_quoted_star_split_regressions_{name}_{}.sh",
        std::process::id()
    ));
    std::fs::write(&path, script).expect("write case");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn quoted_star_beside_unquoted_expansion_stays_one_field() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; e=; set -- p1 'p 2' '' x:y
p $e"$*"; p $u"$*"; p "$*"$e; p $e"$*"$e; p $v"$*"$v; p "x $* y"$v
p "$*"$(echo k l); p "$*"$((1+1)); p $e$"$*"; p "$1 $*"$e; p "$*"$e"$*"
"#;
    let expected = r#"<1><p1 p 2  x:y>
<1><p1 p 2  x:y>
<1><p1 p 2  x:y>
<1><p1 p 2  x:y>
<3><a><bp1 p 2  x:ya><b>
<2><x p1 p 2  x:y ya><b>
<2><p1 p 2  x:yk><l>
<1><p1 p 2  x:y2>
<1><p1 p 2  x:y>
<1><p1 p1 p 2  x:y>
<1><p1 p 2  x:yp1 p 2  x:y>
"#;
    assert_eq!(
        run_script(
            "quoted_star_beside_unquoted_expansion_stays_one_field",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn quoted_star_joins_on_ifs_and_the_join_does_not_split() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; e=; set -- p1 'p 2' '' x:y
IFS=:; p $e"$*"; p "$*"$v
IFS=' :'; p $v"$*"
IFS=; p $e"$*"
unset IFS; p $v"$*"
"#;
    let expected = r#"<1><p1:p 2::x:y>
<1><p1:p 2::x:ya b>
<2><a><bp1 p 2  x:y>
<1><p1p 2x:y>
<2><a><bp1 p 2  x:y>
"#;
    assert_eq!(
        run_script(
            "quoted_star_joins_on_ifs_and_the_join_does_not_split",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn quoted_star_null_fields_and_glob_characters() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
e=; set --; p "$*"$e; p $e"$*"
set -- '' ''; p "$*"$e
set -- '/*' '?'; p $e"$*"; p "$*"$e
"#;
    let expected = r#"<1><>
<1><>
<1>< >
<1></* ?>
<1></* ?>
"#;
    assert_eq!(
        run_script("quoted_star_null_fields_and_glob_characters", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn neighbouring_star_and_at_forms_keep_their_splitting() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
e=; set -- p1 'p 2' x
p $*; p $e$*; p $*"y"; p $e"$@"; p "$@"$e; p $e"${*}"; p "$*"
"#;
    let expected = r#"<4><p1><p><2><x>
<4><p1><p><2><x>
<4><p1><p><2><xy>
<3><p1><p 2><x>
<3><p1><p 2><x>
<1><p1 p 2 x>
<1><p1 p 2 x>
"#;
    assert_eq!(
        run_script(
            "neighbouring_star_and_at_forms_keep_their_splitting",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn conditional_operands_with_a_quoted_site_compare_as_text() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; e=; set -- p1 'p 2' '*'
[[ $e"$*" == "$*" ]]; p $?; [[ $e"$*" == "p1 p 2 *" ]]; p $?
[[ "$*" == $e"$*" ]]; p $?; [[ $e"$v" == "$v" ]]; p $?; [[ $e"$v" == 'a b' ]]; p $?
[[ $e"$*" =~ .* ]]; p "${BASH_REMATCH[0]}"
"#;
    let expected = r#"<1><0>
<1><0>
<1><0>
<1><0>
<1><0>
<1><p1 p 2 *>
"#;
    assert_eq!(
        run_script(
            "conditional_operands_with_a_quoted_site_compare_as_text",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}
