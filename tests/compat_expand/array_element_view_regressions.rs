//! One-element array writes patch the parsed view the length reads use, and
//! `wait -p 'name[key]'` keeps the typed cell in step. Expected output is GNU
//! bash 5.3.20's for the same script.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr, "", "stderr of {script}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stdout of {script}"
    );
}

#[test]
fn wait_p_element_is_visible_to_reads() {
    check(
        r#"declare -A m=([x]=1); sleep 0 & wait -p 'm[k]' $!; echo ${#m[@]} $((${#m[k]}>0)) "${m[k]:+set}"; unset 'm[k]'; echo ${#m[@]} "${m[@]}"; m[k]=a; m[k]=b; sleep 0 & p=$!; wait -p 'm[k]' $p; [[ ${m[k]} == $p ]] && echo bound; echo ${#m[@]}; a=(1 2 3); sleep 0 & p=$!; wait -p 'a[1]' $p; [[ ${a[1]} == $p ]] && echo bound; unset 'a[-1]'; echo ${#a[@]}"#,
        "2 1 set\n1 1\nbound\n2\nbound\n2\n",
    );
}

#[test]
fn reads_follow_one_element_writes() {
    check(
        r#"a=(x yy zzz); declare -A m=([k]=v); n(){ echo "${#a[@]} ${#m[@]} ${#a[-1]} ${a[-1]} ${#m[n]} ${m[n]-U}"; }; n; a[3]=four; m[n]=12; n; unset 'a[-1]'; unset 'm[n]'; n; a[${#a[@]}]=q; m[n]=1; n; a[1]=r; m[n]=333; n; unset 'a[1]'; unset 'm[k]'; n; a[-1]=s; a[1]+=t; m[n]+=4; n; declare -p a m"#,
        "3 1 3 zzz 0 U\n4 2 4 four 2 12\n3 1 3 zzz 0 U\n4 2 1 q 1 1\n4 2 1 q 3 333\n3 1 1 q 3 333\n4 1 1 s 4 3334\ndeclare -a a=([0]=\"x\" [1]=\"t\" [2]=\"zzz\" [3]=\"s\")\ndeclare -A m=([n]=\"3334\" )\n",
    );
}

#[test]
fn one_element_writes_in_subshells_and_functions() {
    check(
        r#"a=(1 2); declare -A m=([k]=1); declare -n r=a s=m; echo ${#r[@]} ${#s[@]}; (r[2]=3; s[j]=2; echo ${#a[@]} ${#m[@]}; unset 'r[-1]' 's[k]'; echo ${#a[@]} ${#m[@]}); echo ${#a[@]} ${#m[@]}; f(){ local -a a=(l); a[1]=m; echo ${#a[@]} ${#r[@]}; unset 'a[-1]'; echo ${#a[@]}; }; f; g(){ local -n q=$1; q[n]=9; echo ${#q[@]}; unset 'q[n]'; echo ${#q[@]}; }; g m; declare -p a m"#,
        "2 1\n3 2\n2 1\n2 1\n2 2\n1\n2\n1\ndeclare -a a=([0]=\"1\" [1]=\"2\")\ndeclare -A m=([k]=\"1\" )\n",
    );
}

#[test]
fn appended_values_that_need_a_full_render() {
    check(
        r#"declare -A m=([k]=1); echo ${#m[@]}; m[n]=$'a\nb'; unset 'm[k]'; echo ${#m[@]} ${#m[n]}; m[p]='x [k]=1 y'; m[q]='"'; unset 'm[n]'; echo ${#m[@]} ${#m[p]}; unset 'm[q]'; unset 'm[p]'; echo ${#m[@]}; a=(); a[0]=$'\t'; a[1]='[0]="z"'; echo ${#a[@]} ${#a[0]} ${#a[1]}; unset 'a[-1]'; declare -p a"#,
        "1\n1 3\n2 9\n0\n2 1 7\ndeclare -a a=([0]=$'\\t')\n",
    );
}

#[test]
fn removal_finds_the_element_not_its_text_in_another_value() {
    check(
        r#"declare -A m; m[z]='x [k]='; m[m]=' w'; m[k]=' [m]='; m[t]=t; echo ${#m[@]}; unset 'm[t]'; unset 'm[k]'; echo ${#m[@]}; declare -p m; a=(x '[2]=' 'c' 'd' 'e'); a[1]='y [3]="d"'; unset 'a[4]'; unset 'a[3]'; declare -p a"#,
        "4\n2\ndeclare -A m=([z]=\"x [k]=\" [m]=\" w\" )\ndeclare -a a=([0]=\"x\" [1]=\"y [3]=\\\"d\\\"\" [2]=\"c\")\n",
    );
}

#[test]
fn unsetting_an_unbound_element_changes_nothing() {
    check(
        r#"declare -A m=([k]=1 [j]=2); a=(1 2 3); unset 'm[no]' 'a[9]'; echo $? ${#m[@]} ${#a[@]}; m[n]=3; unset 'm[no]'; unset 'a[7]'; a[3]=4; echo ${#m[@]} ${#a[@]}; declare -p a m"#,
        "0 2 3\n3 4\ndeclare -a a=([0]=\"1\" [1]=\"2\" [2]=\"3\" [3]=\"4\")\ndeclare -A m=([n]=\"3\" [k]=\"1\" [j]=\"2\" )\n",
    );
}
