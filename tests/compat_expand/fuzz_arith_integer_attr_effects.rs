//! Integer-attribute assignments evaluate on the live variables, so
//! assignments made inside the value persist (GNU variables.c
//! make_variable_value -> expr.c evalexp). Expectations are GNU bash 5.3.20
//! output.

use std::process::Command;

#[test]
fn integer_attribute_assignment_keeps_side_effects() {
    let script = r#"
declare -i t="h=7"; echo "$h $t"
declare -i t="arr[4]++"; echo "${arr[*]} $t"
declare -i t="neg=010"; echo "$neg"
declare -i u; u="a=5"; echo "$a $u"
u+="b=2"; echo "$b $u"
declare -i arr2; arr2[1]="c=3"; echo "$c ${arr2[1]}"
arr2[1]+="d=4"; echo "$d ${arr2[1]}"
f(){ local -i l="g=9"; echo "$g $l"; }; f; echo "$g"
declare -ix w="k=13"; echo "$k $w"
s=1; declare -i r="s++"; echo "$s $r"
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "7 7\n1 0\n8\n5 5\n2 7\n3 3\n4 7\n9 9\n9\n13 13\n2 1\n"
    );
}
