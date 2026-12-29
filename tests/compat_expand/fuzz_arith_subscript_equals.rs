//! An `=` inside an element subscript belongs to the subscript (GNU
//! general.c assignment() runs skipsubscript before looking for `=`).
//! Expectations are GNU bash 5.3.20 output.

use std::process::Command;

#[test]
fn equals_in_subscript_is_still_an_element_assignment() {
    let script = r#"
i=0; a[i+=1]=x; echo "$i ${!a[@]}"
a[i==1?5:6]=y; echo "${!a[@]}"
a[i*=3]=z; echo "$i ${!a[@]}"
a[i|=8]=w; echo "$i ${!a[@]}"
a[i <= 1]=q; echo "${!a[@]}"
a[i!=1]+=r; echo "${a[1]}"
b=(); b[x=2]=1; echo "$x"
b[y+=1]+=1; echo "$y"
j=0; x=1 a[j+=1]=m z=2; echo "$j $x $z ${a[1]}"
j=0; a[j+=1]=n a[j+=1]=o; echo "$j ${a[1]} ${a[2]}"
s='k=2'; a[$s]=e; echo "$k ${a[2]}"
i=0; declare c[i+=1]=v; echo "$i ${!c[@]}"
f(){ local g[n+=1]=v; echo "$n ${!g[@]}"; }; f
declare -A h; h[a=b]=1; h[k+=]=2; declare h[c=d]=3
echo "${h[a=b]} ${h[k+=]} ${h[c=d]}"
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1 1\n1 5\n3 1 3 5\n11 1 3 5 11\n0 1 3 5 11\nxr\n2\n1\n1 1 2 m\n2 n o\n2 e\n1 1\n1 1\n1 2 3\n"
    );
}
