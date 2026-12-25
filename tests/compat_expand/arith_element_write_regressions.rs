//! Arithmetic writes to one array element go through the in-place element
//! write. Expected output is GNU bash 5.3.20's for the same script.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stdout of {script}"
    );
}

#[test]
fn element_writes_keep_reads_and_listing_in_step() {
    check(
        r#"a=(1 2 3); declare -A m=([k]=1 [j]=2); ((a[1]++)); ((a[1]+=10, a[5]=a[1]*2)); ((m[k]++, m[w]=m[k]+1)); echo "${a[@]} ${!a[@]} ${#a[@]} ${m[k]} ${m[w]} ${#m[@]}"; let 'a[-1]+=1' 'm[j]-=5'; echo "${a[5]} ${m[j]} ${a[-1]}"; x=$((a[0]=7)); y=$((m[k]<<=2)); echo "$x $y ${a[0]} ${m[k]}"; declare -p a m"#,
        "1 13 3 26 0 1 2 5 4 2 3 3\n27 -3 27\n7 8 7 8\ndeclare -a a=([0]=\"7\" [1]=\"13\" [2]=\"3\" [5]=\"27\")\ndeclare -A m=([w]=\"3\" [k]=\"8\" [j]=\"-3\" )\n",
    );
}

#[test]
fn repeated_element_writes_fold_to_one_binding() {
    check(
        r#"a=(0 0 0); declare -A m=([k]=0 [j]=0); for ((i=0;i<50;i++)); do ((a[i%3]++, m[k]++)); m[j]=$i; ((m[j]+=1)); done; echo "${a[@]} ${m[k]} ${m[j]} ${#a[@]} ${#m[@]}"; declare -p a m; unset 'm[k]' 'a[1]'; ((a[2]++, m[j]++)); declare -p a m"#,
        "17 17 16 50 50 3 2\ndeclare -a a=([0]=\"17\" [1]=\"17\" [2]=\"16\")\ndeclare -A m=([k]=\"50\" [j]=\"50\" )\ndeclare -a a=([0]=\"17\" [2]=\"17\")\ndeclare -A m=([j]=\"51\" )\n",
    );
}

#[test]
fn element_writes_after_an_assoc_is_first_filled() {
    check(
        r#"declare -A c; for w in x y x z x y; do ((c[$w]++)); echo -n "${c[$w]} ${#c[@]};"; done; echo; declare -p c; c[y]+=0; ((c[y]++)); echo "${c[y]}""#,
        "1 1;1 2;2 2;1 3;3 3;2 3;\ndeclare -A c=([z]=\"1\" [y]=\"2\" [x]=\"3\" )\n21\n",
    );
}

#[test]
fn failing_and_skipped_element_writes() {
    check(
        r#"a=(1 2); declare -A m=([k]=1); ((a[0]++, 1/0, a[1]++)) 2>/dev/null; echo "$? ${a[@]}"; ((0 && a[0]++, 1 || m[k]++)); ((1 ? m[k]++ : a[0]++)); echo "${a[@]} ${m[k]}"; readonly a; ((a[0]++)) 2>/dev/null; echo "$? ${a[@]}""#,
        "1 2 2\n2 2 2\n1 2 2\n",
    );
}

#[test]
fn element_writes_in_scopes_subshells_and_namerefs() {
    check(
        r#"a=(1 2); declare -A m=([k]=1); declare -n r=a; ((r[0]++)); (( a[1]++ )); echo "${a[@]}"; (( a[0]+=10 )); ( ((a[0]++, m[k]++)); echo "${a[0]} ${m[k]}" ); echo "${a[0]} ${m[k]}"; f(){ local -a a=(5 6); local -A m=([k]=9); ((a[0]++, m[k]++)); echo "${a[@]} ${m[k]}"; }; f; ((a[0]++, m[k]++)); echo "${a[@]} ${m[k]}""#,
        "2 3\n13 2\n12 1\n6 6 10\n13 3 2\n",
    );
}

#[test]
fn element_writes_keep_case_and_integer_attributes() {
    check(
        r#"declare -ai n=(1 2); declare -Au u=([k]=1); declare -x e=(3); ((n[0]+=5, u[k]+=5, e[0]++)); n[0]+=1; u[k]+=1; echo "${n[@]} ${u[k]} ${e[0]}"; declare -p n u"#,
        "7 2 61 4\ndeclare -ai n=([0]=\"7\" [1]=\"2\")\ndeclare -Au u=([k]=\"61\" )\n",
    );
}

#[test]
fn failed_conditional_leaves_no_write_to_replay_later() {
    check(
        r#"a=(1 2 3); declare -A m=([k]=1); [[ "a[0]++, m[k]++, 1/0" -eq 0 ]] 2>/dev/null; unset a; a=x; declare -A m=([k]=50); [[ 1+1 -eq 2 ]]; declare -p a; echo "${m[k]}""#,
        "declare -- a=\"x\"\n50\n",
    );
}

#[test]
fn array_name_in_arithmetic_text_is_element_zero_not_the_storage_string() {
    check(
        r#"x='b[$a]'; y='b[${h}]'; a=(1 2); b=(5 6); declare -A h=([0]=1 [k]=3); ((a[1]++, h[k]++)); ((a[1]++, h[k]++)); echo $((x)) $((y))"#,
        "6 6\n",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(r#"a=("a b" 2); declare -A m=([0]="m x" [k]=1); ((a[1]++)); ((a[1]++, m[k]++)); ((a)); ((m)); a[0]='a+1'; ((a[0]++))"#)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    let messages: Vec<String> = String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(|line| line.split_once(": ((: ").map_or(line, |x| x.1).to_string())
        .collect();
    assert_eq!(
        messages,
        [
            "a b: expression recursion level exceeded (error token is \"a b\")",
            "m x: expression recursion level exceeded (error token is \"m x\")",
            "a+1: expression recursion level exceeded (error token is \"a+1\")",
        ]
    );
}

#[test]
fn an_element_write_does_not_make_readers_trust_other_cells() {
    // The failed element of `m=(...)` leaves m's typed cell behind its storage.
    // The first write comes before it so that a debug build's cell verifier,
    // which also sees that older defect, is already standing down.
    check(
        "a=(1); ((a[0]++))\ndeclare -A m; m=([k]=1 [\"\"]=v)\n((a[0]++)); echo \"${m[k]} ${a[0]}\"",
        "1 3\n",
    );
}
