//! A quoted `~`, `^` or `,` in a `${...}` operand was read as a case-modification
//! operator wherever it stood, so `${u-'~'}x` expanded the text after it as a
//! pattern and died on the stray quote. GNU reads the operator only from the
//! character after the parameter (`parameter_brace_expand()`, subst.c:9777). The
//! operand's tilde pass also ran on expanded text; GNU tests the source word
//! (`expand_word_internal()`, subst.c:11497), so only a bare leading `~` expands.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20 with
//! script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_quoted_operator_operand_regressions_{name}_{}.sh",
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
fn quoted_operator_characters_in_an_operand_are_text() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'
p ${u-'~'}x; p ${u-"~"}x; p x${u-'~'}; p ${u-'a~'}x; p ${u-$'~'}x; p ${v+'~'}x
p ${u-'^'}x; p ${u-','}x; p ${u:='a,b'}x; p ${u2-'~':~}x
"#;
    let expected = r#"<1><~x>
<1><~x>
<1><x~>
<1><a~x>
<1><~x>
<1><~x>
<1><^x>
<1><,x>
<1><a,bx>
<1><~:~x>
"#;
    assert_eq!(
        run_script("quoted_operator_characters_in_an_operand_are_text", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn only_a_bare_leading_tilde_in_an_operand_expands() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
HOME=/home/x; h='~'
p ${u-'~'}; p ${u-"~"}; p ${u-\~}; p ${u-\~}x; p ${u-$h}x; p ${u-"$h"}x
p ${u-~}; p ${u-~}x; p ${u-~/a}x; p x${u-~}; t=${u-'~'}x; p "$t"
"#;
    let expected = r#"<1><~>
<1><~>
<1><~>
<1><~x>
<1><~x>
<1><~x>
<1></home/x>
<1></home/xx>
<1></home/x/ax>
<1><x/home/x>
<1><~x>
"#;
    assert_eq!(
        run_script("only_a_bare_leading_tilde_in_an_operand_expands", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn case_modification_reads_the_operator_after_the_parameter() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v=abc; V=AbC; a=(one two); declare -A m=([c^d]=y [a,b]=x); set -- pos; w=v
p ${v^}x ${v^^}x ${v^^[ab]}x ${V,}x ${V,,}x ${V~}x ${V~~}x ${v,^^}x
p ${a[0]^^}x ${a[@]^} "${a[*]^^}"; p ${m[c^d]^}x ${m[a,b]^^}x; p ${1^^}x ${@^} ${!w^^}x
V=a/b; p ${V^^[a//b]}x; V=a,b; p ${V%,*}${V#*,} ${V//,/^}x
"#;
    let expected = r#"<8><Abcx><ABCx><ABcx><abCx><abcx><abCx><aBcx><abcx>
<4><ONEx><One><Two><ONE TWO>
<2><Yx><Xx>
<3><POSx><Pos><ABCx>
<1><A/Bx>
<2><ab><a^bx>
"#;
    assert_eq!(
        run_script(
            "case_modification_reads_the_operator_after_the_parameter",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}
