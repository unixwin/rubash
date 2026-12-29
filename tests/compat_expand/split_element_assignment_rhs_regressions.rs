//! `name[subscript]=value` is one assignment word: GNU expands its value as
//! an assignment RHS (subst.c expand_string_assignment, PF_ASSIGNRHS), so
//! `"$@"`, `$@` and `${a[@]}` join into one value instead of fanning out into
//! command words. Expected output is GNU Bash 5.3.20's.

use std::process::Command;

fn rubash(script: &str) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn indexed_element_assignment_joins_word_lists() {
    let script = r#"set -- a 'b  c'
t[0]="$@"; t[1]=$@; t[2]="x $*"
i=3; t[i]="${@} y"
t[4]=p; t[4]+="$@"
z=(one 'two 3' ''); t[5]="${z[@]}"; t[6]=${z[@]}
IFS=:
t[7]="$@"; t[8]="$*"; t[9]="${z[@]}"
unset IFS
declare -p t"#;
    let expected = concat!(
        "declare -a t=([0]=\"a b  c\" [1]=\"a b  c\" [2]=\"x a b  c\" ",
        "[3]=\"a b  c y\" [4]=\"pa b  c\" [5]=\"one two 3 \" [6]=\"one two 3 \" ",
        "[7]=\"a b  c\" [8]=\"a:b  c\" [9]=\"one two 3 \")\n"
    );
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}

#[test]
fn associative_element_assignment_joins_word_lists() {
    let script = r#"set -- a 'b  c'
z=(one 'two 3' '')
declare -A h; h[k]="$@"; h[j]="${z[@]}"; k="a b"; h[$k]="$@"
echo "${h[k]}|${h[j]}|${h[a b]}|${#h[@]}""#;
    assert_eq!(
        rubash(script),
        ("a b  c|one two 3 |a b  c|3\n".to_string(), String::new())
    );
}

#[test]
fn quoted_at_joins_with_a_space_under_custom_ifs() {
    let script = r#"set -- a 'b  c'
declare -A h; k='x y'; IFS=:
h[lit]="$@"; h[$k]="$@"; t[0]="$@"; t[1]=$@
printf '<%s>' "${h[lit]}" "${h[x y]}" "${t[@]}"; echo"#;
    assert_eq!(
        rubash(script),
        (
            "<a b  c><a b  c><a b  c><a b  c>\n".to_string(),
            String::new()
        )
    );
}

#[test]
fn element_assignment_is_not_brace_expanded() {
    let script = r#"x=X; y=()
t[0]={a,b}; t[1]={a,b}$x; t[2]={a,b}${y[@]}; t[3]=p{1..3}$(echo q)
declare -p t"#;
    let expected = "declare -a t=([0]=\"{a,b}\" [1]=\"{a,b}X\" [2]=\"{a,b}\" [3]=\"p{1..3}q\")\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}

#[test]
fn quoted_at_slices_use_ifs_while_unsliced_at_joins_with_spaces() {
    let script = r#"set -- a b c; z=(a b c); IFS=:
t[0]="${@:2}"; t[1]=${@:2}; t[2]="${z[@]:1}"; t[3]=${z[@]:1}
t[4]="$@"; t[5]="${z[@]}"; t[6]="pre${@:2}post"
IFS=; t[7]="${@:2}"
printf '<%s>' "${t[@]}""#;
    assert_eq!(
        rubash(script),
        (
            "<b:c><b c><b:c><b c><a b c><a b c><preb:cpost><b c>".to_string(),
            String::new()
        )
    );
}

#[test]
fn declaration_element_operand_stays_one_word() {
    let script = r#"set -- a 'b c'; IFS=:
declare t[1]="$@"; declare t[2]=$@
printf '<%s>' "${t[@]}""#;
    assert_eq!(
        rubash(script),
        ("<a b c><a b c>".to_string(), String::new())
    );
}
