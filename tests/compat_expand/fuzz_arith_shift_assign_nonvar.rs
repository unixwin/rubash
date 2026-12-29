//! `<<=` and `>>=` after a non-variable are one assignment token (GNU
//! expr.c readtok / expassign). Expectations are GNU bash 5.3.20 output.

use std::process::Command;

#[test]
fn shift_assign_on_non_variable_is_assignment_error() {
    let dir = std::env::temp_dir().join(format!("rubash-shiftassign-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("s.sh"),
        r#"let "1<<="; echo "rc=$?"
let "1>>= 2"; echo "rc=$?"
x=5; let "$x<<=1"; echo "rc=$? x=$x"
(( 1 >>= )); echo "rc=$?"
(( (x) <<= 2 )); echo "rc=$? x=$x"
(( 63==x<<= )); echo "rc=$?"
(( x<<=2, x>>=1, 1<<2 <= 4, 8>>1 >= 4, x )); echo "rc=$? x=$x"
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("s.sh")
        .current_dir(&dir)
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "rc=1\nrc=1\nrc=1 x=5\nrc=1\nrc=1 x=5\nrc=1\nrc=0 x=10\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "s.sh: line 1: let: 1<<=: attempted assignment to non-variable (error token is \"<<=\")\n\
         s.sh: line 2: let: 1>>= 2: attempted assignment to non-variable (error token is \">>= 2\")\n\
         s.sh: line 3: let: 5<<=1: attempted assignment to non-variable (error token is \"<<=1\")\n\
         s.sh: line 4: ((: 1 >>= : attempted assignment to non-variable (error token is \">>= \")\n\
         s.sh: line 5: ((: (x) <<= 2 : attempted assignment to non-variable (error token is \"<<= 2 \")\n\
         s.sh: line 6: ((: 63==x<<= : attempted assignment to non-variable (error token is \"<<= \")\n"
    );
}
