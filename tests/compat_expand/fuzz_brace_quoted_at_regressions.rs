//! The word-list scanner claimed a word holding `"$@"` before brace expansion ran,
//! so `{"$@",z}` kept its braces. GNU expands braces first, on the source word
//! (`expand_word_list_internal()`, subst.c:13219, calls `brace_expand_word_list()`),
//! and each product is then an ordinary word.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20 with
//! script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_brace_quoted_at_regressions_{name}_{}.sh",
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
fn braces_around_quoted_at_expand_first() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2' ''; a=(one 'two 3')
p {"$@",z}; p "$@"{a,b}; p {a,b}"$@"; p {1..2}"$@"; p {"${a[@]}",z}; p {$@,z}
p x{"$@",z}y; p {"x$@y",z}; p {"$@","$@"}
"#;
    let expected = r#"<4><p1><p 2><><z>
<6><p1><p 2><a><p1><p 2><b>
<6><ap1><p 2><><bp1><p 2><>
<6><1p1><p 2><><2p1><p 2><>
<3><one><two 3><z>
<4><p1><p><2><z>
<4><xp1><p 2><y><xzy>
<4><xp1><p 2><y><z>
<6><p1><p 2><><p1><p 2><>
"#;
    assert_eq!(
        run_script("braces_around_quoted_at_expand_first", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn quoted_or_disabled_braces_beside_at_stay_literal() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2'
p "{$@,z}"; p {'$@',z}; p "$@"{a}; p "$@"'{a,b}'; p {"$@"}; t=({"$@",z}); p "${t[@]}"
set +B; p {"$@",z}
"#;
    let expected = r#"<2><{p1><p 2,z}>
<2><$@><z>
<2><p1><p 2{a}>
<2><p1><p 2{a,b}>
<2><{p1><p 2}>
<3><p1><p 2><z>
<2><{p1><p 2,z}>
"#;
    assert_eq!(
        run_script("quoted_or_disabled_braces_beside_at_stay_literal", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn for_list_braces_around_quoted_at_expand_first() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2' ''; a=(one 'two 3')
for i in {"$@",z}; do p "$i"; done; for i in "$@"{a,b}; do p "$i"; done
for i in {"${a[@]}",z}; do p "$i"; done; for i in {'$@',z}; do p "$i"; done
set -- '/et[c]' 'x y'; for i in {$@,z}; do p "$i"; done; for i in {"$@",z}; do p "$i"; done
"#;
    let expected = r#"<1><p1>
<1><p 2>
<1><>
<1><z>
<1><p1>
<1><p 2>
<1><a>
<1><p1>
<1><p 2>
<1><b>
<1><one>
<1><two 3>
<1><z>
<1><$@>
<1><z>
<1></etc>
<1><x>
<1><y>
<1><z>
<1></et[c]>
<1><x y>
<1><z>
"#;
    assert_eq!(
        run_script("for_list_braces_around_quoted_at_expand_first", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn empty_at_keeps_only_explicit_quoted_nulls_in_brace_products() {
    let script = r#"set --
p(){ printf '<%s>' "$#" "$@"; echo; }
p {"$@",z}
p {"""$@",z}
p {"$@"'',z}
for i in {"$@",z} {"""$@",z} {"$@"'',z}; do printf '[%s]' "$i"; done
echo
"#;
    let expected = "<1><z>\n<2><><z>\n<2><><z>\n[z][][z][][z]\n";
    assert_eq!(
        run_script("empty_at_brace_products", script),
        (0, expected.to_string(), String::new())
    );
}
