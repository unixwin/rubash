//! Brace products that are literals plus plain scalar references skip the
//! word pipeline. Expected output from GNU bash 5.3.20.

use std::process::Command;

fn rubash(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn literal_and_scalar_products_keep_per_product_side_effects() {
    assert_eq!(
        rubash(
            "l=a; v=; i=0; printf '<%s>' {1..3}$l {a,b}${l}z {1,2}$v {a,b}$((i++))$l \
             {a,b}$(echo q)$l x{1,2}-$l/$l; echo \" $i\""
        ),
        "<1a><2a><3a><aaz><baz><1><2><a0a><b1a><aqa><bqa><x1-a/a><x2-a/a> 2\n"
    );
}

#[test]
fn ifs_glob_and_nameref_values_take_the_full_pipeline() {
    assert_eq!(
        rubash("IFS=a; l=a; printf '<%s>' {1..3}$l x$l {x,y}a; echo"),
        "<1><2><3><x><xa><ya>\n"
    );
    assert_eq!(
        rubash("l='p q'; printf '<%s>' {1,2}$l; declare -n r=l; l=t; printf '<%s>' {1,2}$r"),
        "<1p><q><2p><q><1t><2t>"
    );
}

#[test]
fn unset_reference_still_reports_nounset() {
    assert_eq!(rubash("set -u; printf '<%s>' {1,2}$nope; echo no"), "");
}
