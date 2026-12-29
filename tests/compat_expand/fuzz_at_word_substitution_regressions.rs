//! The unquoted run beside `"$@"` had every IFS character marked before
//! expansion, `$(...)` source included, so `"$@"$(echo k)` ran a command named
//! `echo\034`. Backticks made the scanner decline and join the positionals. GNU
//! expands a substitution body verbatim (`command_substitute()`, subst.c:7143);
//! only literal characters are data.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20 with
//! script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_at_word_substitution_regressions_{name}_{}.sh",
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
fn substitution_beside_quoted_at_runs_its_own_source() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; set -- p1 'p 2' '' x:y
p "$@"$(echo k); p "$@"$(echo k l); p $(echo a b)"$@"$(echo c d); p "$@"$(echo "$@")
p "$@"$(echo ")" k); p "$@"$((1 + 1)); p "$@"$(echo a\ b); p $@$(echo k l)
p "$@"\:$(echo k); for i in "$@"$(echo k l); do p "$i"; done
set --; p "$@"$(echo k l); p "$@"$(echo)
"#;
    let expected = r#"<4><p1><p 2><><x:yk>
<5><p1><p 2><><x:yk><l>
<6><a><bp1><p 2><><x:yc><d>
<7><p1><p 2><><x:yp1><p><2><x:y>
<5><p1><p 2><><x:y)><k>
<4><p1><p 2><><x:y2>
<5><p1><p 2><><x:ya><b>
<5><p1><p><2><x:yk><l>
<4><p1><p 2><><x:y:k>
<1><p1>
<1><p 2>
<1><>
<1><x:yk>
<1><l>
<2><k><l>
<0>
"#;
    assert_eq!(
        run_script("substitution_beside_quoted_at_runs_its_own_source", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn backticks_beside_quoted_at_keep_the_word_list() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; set -- p1 'p 2' '' x:y
p "$@"`echo k l`; p `echo k l`"$@"; p "$@"`echo "k l"`"$@"; p "$@"`echo \$v`
p "$@""`echo k l`"; p "$@""`echo "k l"`"; p "$@""\`"; p "$@"$(echo k)`echo m`
"#;
    let expected = r#"<5><p1><p 2><><x:yk><l>
<5><k><lp1><p 2><><x:y>
<8><p1><p 2><><x:yk><lp1><p 2><><x:y>
<5><p1><p 2><><x:ya><b>
<4><p1><p 2><><x:yk l>
<4><p1><p 2><><x:yk l>
<4><p1><p 2><><x:y`>
<4><p1><p 2><><x:ykm>
"#;
    assert_eq!(
        run_script("backticks_beside_quoted_at_keep_the_word_list", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn expansions_beside_quoted_at_split_and_literals_do_not() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; set -- p1 'p 2' x:y
p "$@"${u-a b}; p ${u-a b}"$@"; p "$@"${u-"a b"}
IFS=:; p "$@"$(echo a:b); p "$@"x:y$(echo a:b)
IFS=v; p "$@"$v; p "$@"${v}; p "$@"vx
"#;
    let expected = r#"<4><p1><p 2><x:ya><b>
<4><a><bp1><p 2><x:y>
<3><p1><p 2><x:ya b>
<4><p1><p 2><x:ya><b>
<4><p1><p 2><x:yx:ya><b>
<3><p1><p 2><x:ya b>
<3><p1><p 2><x:ya b>
<3><p1><p 2><x:yvx>
"#;
    assert_eq!(
        run_script(
            "expansions_beside_quoted_at_split_and_literals_do_not",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn for_list_globs_unquoted_positional_segments() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 '/et[c]' 'x y'
for i in $@; do p "$i"; done; for i in x$@; do p "$i"; done
for i in "a"$@\"; do p "$i"; done; for i in $@`echo k`; do p "$i"; done
for i in "$@"; do p "$i"; done; for i in "$@"\"; do p "$i"; done
set -f; for i in $@; do p "$i"; done
"#;
    let expected = r#"<1><p1>
<1></etc>
<1><x>
<1><y>
<1><xp1>
<1></etc>
<1><x>
<1><y>
<1><ap1>
<1></etc>
<1><x>
<1><y">
<1><p1>
<1></etc>
<1><x>
<1><yk>
<1><p1>
<1></et[c]>
<1><x y>
<1><p1>
<1></et[c]>
<1><x y">
<1><p1>
<1></et[c]>
<1><x>
<1><y>
"#;
    assert_eq!(
        run_script("for_list_globs_unquoted_positional_segments", script),
        (0, expected.to_string(), String::new())
    );
}
