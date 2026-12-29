//! `-v`, `printf -v` and `read` on one array element answer and write through
//! the element paths instead of walking the whole storage string. Expected
//! output is GNU bash 5.3.20's.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .env_remove("BASH_COMPAT")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "{script}"
    );
}

#[test]
fn dash_v_assoc_keys() {
    check(
        r#"declare -A m=([k]=1 ["a b"]="x [z]=y" [é]="" [']']=2); for k in k "a b" é ']' z nope; do [[ -v m[$k] ]]; printf '%s ' $?; done; echo
test -v 'm[a b]'; echo $?; [ -v 'm[z]' ]; echo $?; unset 'm[k]'; [[ -v m[k] ]]; echo $?; m[k]=; [[ -v m[k] ]]; echo $?"#,
        "0 0 0 0 1 1\x20\n0\n1\n1\n0\n",
    );
}

#[test]
fn dash_v_at_and_star() {
    check(
        r#"a=(x y); e=(); declare -A m=([k]=1) n=() o=([@]=1); for v in 'a[@]' 'a[*]' 'e[@]' 'm[@]' 'm[*]' 'n[@]' 'o[@]' 'o[*]'; do test -v "$v"; echo "$v $?"; done
BASH_COMPAT=51; for v in 'm[@]' 'm[*]' 'n[@]'; do test -v "$v"; echo "$v $?"; done"#,
        r#"a[@] 0
a[*] 0
e[@] 1
m[@] 1
m[*] 1
n[@] 1
o[@] 0
o[*] 1
m[@] 0
m[*] 0
n[@] 1
"#,
    );
}

#[test]
fn dash_v_indexed_and_nameref() {
    check(
        r#"a=([1]="a [5]=b" [7]=x); i=7; for v in 0 1 5 7 i 'i-6' -1 -7 -8; do [[ -v a[$v] ]]; printf '%s ' $?; done; echo
declare -A m=([k]=1); declare -n ra=a rm=m; [[ -v ra[7] ]]; echo $?; [[ -v rm[z] ]]; echo $?; [[ -v ra ]]; echo $?"#,
        "1 0 1 0 0 0 0 0 1\x20\n0\n1\n1\n",
    );
}

#[test]
fn printf_v_element() {
    check(
        r#"a=(p q); declare -A m=([k]=1); printf -v 'a[1]' %s 'x y'; printf -v 'a[5]' %05d 3; printf -v 'a[-1]' '%s!' z; i=2; printf -v 'a[i+1]' '%q' "a b"; printf -v 'm[n w]' %s "it's"; printf -v'm[k]' 'a\nb'; printf -v 'a[0]' %d zz; echo $?; declare -p a m"#,
        r#"1
declare -a a=([0]="0" [1]="x y" [3]="a\\ b" [5]="z!")
declare -A m=([k]=$'a\nb' ["n w"]="it's" )
"#,
    );
}

#[test]
fn printf_v_element_refused_targets() {
    check(
        r#"declare -ar r=(1); printf -v 'r[0]' x; echo $?; declare -ai n=(1); printf -v 'n[0]' %s 2+3; declare -au u=(a); printf -v 'u[1]' %s bc; printf -v 'new[2]' y; a=(1); printf -v 'a[-5]' x; echo $?; printf -v 'a[0]' '%n' a; printf -v 'm[]]' x; echo $?; declare -p r n u new a"#,
        r#"1
1
2
declare -ar r=([0]="1")
declare -ai n=([0]="5")
declare -au u=([0]="A" [1]="BC")
declare -a new=([2]="y")
declare -a a=([0]="")
"#,
    );
}

#[test]
fn read_element() {
    check(
        r#"a=(p q); declare -A m=([k]=1); read 'a[1]' <<< 'x  y'; read -r 'a[4]' <<< 'b\c'; i=2; read 'a[i]' <<< three; read 'm[n w]' <<< '"q"'; read 'm[k]' z <<< 'one two three'; echo $?; read 'a[i++]' <<< inc; echo $i; declare -p a m z"#,
        r#"0
3
declare -a a=([0]="p" [1]="x  y" [2]="inc" [4]="b\\c")
declare -A m=([k]="one" ["n w"]="\"q\"" )
declare -- z="two three"
"#,
    );
}

#[test]
fn read_element_in_function_scope() {
    check(
        r#"a=(g); f() { local -a a=(l m); read 'a[1]' <<< in; printf -v 'a[2]' %s pf; declare -p a; }; f; declare -p a"#,
        r#"declare -a a=([0]="l" [1]="in" [2]="pf")
declare -a a=([0]="g")
"#,
    );
}

#[test]
fn assoc_overwrite_leaves_one_segment_for_the_key() {
    check(
        r#"declare -A d=(); d[9]=z; d[1]=old; d[2]=two; read 'd[1]' <<< q; echo "$? ${#d[1]} ${d[1]}"; printf -v 'd[2]' %s xy; printf -v 'd[2]' %s v; echo "$? ${#d[2]} ${d[2]}"; printf -v 'd[1]' %s 'a b'; echo "$? ${#d[1]} ${d[1]}"; declare -p d"#,
        "0 1 q\n0 1 v\n0 3 a b\ndeclare -A d=([9]=\"z\" [2]=\"v\" [1]=\"a b\" )\n",
    );
}

#[test]
fn a_bind_leaves_later_plain_writes_as_they_were() {
    check(
        r#"a=(); printf -v 'a[9]' z; v=$'\033'; printf -v 'a[1]' %q "$v"; a[9]=y; declare -p a; b=(x); read 'b[0]' <<< y; b[1]=$'\047\001'; b[2]=t; declare -p b"#,
        "declare -a a=([1]=\"\\$'\\\\E'\" [9]=\"y\")\ndeclare -a b=([0]=\"y\" [1]=$'\\'\\001' [2]=\"t\")\n",
    );
}

#[test]
fn bracket_key_test_under_expand_once() {
    check(
        "declare -A m=([\"x [5]=y\"]=1 [a]=2); test -v m[\"x [5]=y\"]; echo $?; test -v 'm[x [5]=y]'; echo $?; test -v 'm[a]'; echo $?; shopt -s assoc_expand_once; test -v m[\"x [5]=y\"]; echo $?; test -v 'm[x [5]=y]'; echo $?; test -v 'm[a]'; echo $?",
        "0\n0\n0\n1\n1\n0\n",
    );
}

#[test]
fn read_element_indirect_dynamic_subscript_uses_live_context() {
    check(
        r#"a=(old); idx=SECONDS; SECONDS=7; read 'a[idx]' <<< value; test "${a[0]}" = old && test "${a[7]:-${a[8]}}" = value && echo ok"#,
        "ok\n",
    );
}

#[test]
fn dash_v_observes_live_pipeline_after_element_read() {
    check(
        r#"a=(old); read -n 2 'a[6]' <<< abc; [[ -v PIPESTATUS[@] ]]; echo $?
false | true; test -v 'PIPESTATUS[1]'; echo $?
true; [[ -v PIPESTATUS[1] ]]; echo $?
true; test -v 'PIPESTATUS[*]'; echo $?"#,
        "0\n0\n1\n0\n",
    );
}

#[test]
fn printf_element_subscripts_use_live_seconds() {
    check(
        r#"a=(old); idx=SECONDS; SECONDS=7; printf -v 'a[idx]' x; test "${a[0]}" = old && test "${a[7]:-${a[8]}}" = x && echo indirect
a=(old); SECONDS=7; printf -v 'a[SECONDS]' y; test "${a[0]}" = old && test "${a[7]:-${a[8]}}" = y && echo direct"#,
        "indirect\ndirect\n",
    );
}
