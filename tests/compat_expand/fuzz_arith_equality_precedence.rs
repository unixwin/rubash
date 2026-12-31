//! `==` and `!=` bind looser than `<` `>` `<=` `>=` (GNU expr.c expeq above
//! expcompare). Expectations are GNU bash 5.3.20 output.

use std::process::Command;

#[test]
fn equality_binds_looser_than_relational() {
    let script = r#"
echo $((1 != 63 >= 64)) $((0 == 5 > 6)) $((5 > 6 == 0)) $((1 < 2 == 2 > 1))
(( 1 != 63 >= 64 )); echo $?
let 'v = 0 == 5 > 6'; echo $v
for ((i=0; i<3 == 1; i++)); do echo -n $i; done; echo
[[ "0 == 5 > 6" -eq 1 ]]; echo $?
a[0 == 5 > 6]=k; echo ${!a[@]}
s=abcdef; echo ${s:0 == 5 > 6} ${s:0:1 != 63 >= 64}
declare -i d='0 == 5 > 6'; echo $d
x=5; for n in 1 2 3; do echo -n "$((x != n >= 3)) "; done; echo
set -- 0 5 6; echo $(($1 == $2 > $3)) $(($# == $? < 1))
b=(0 5 6); echo $((b[0] == b[1] > b[2])) $((${#b[@]} != ${b[9]:-1} >= 2))
declare -ai c=([1!=0]=4 [0==5>6]=7); echo ${!c[@]}
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1 1 1 1\n0\n1\n012\n0\n1\nbcdef a\n1\n1 1 1 \n1 0\n1 1\n1\n"
    );
}
