//! In-place element and compound appends and the tail `unset` after them.
//! Expected stdout is GNU bash 5.3.20 output for the same script.

use std::process::Command;

fn check_status(script: &str, expected: &str, expected_status: i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    assert_eq!(
        output.status.code(),
        Some(expected_status),
        "unexpected exit status: {:?}",
        output.status
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

fn check(script: &str, expected: &str) {
    check_status(script, expected, 0);
}

#[test]
fn assoc_element_append() {
    check(
        "declare -A m; m=([k]=a [j]=b); m[k]+=x; m[k]+=$'\"q\\''; m[new]+=' ]=$'; m[j]+='é'\ndeclare -p m; echo \"${m[k]}|${m[new]}|${#m[@]}\"\nfor ((i=0;i<9;i++)); do m[k]+=$i; done; declare -p m",
        "declare -A m=([k]=\"ax\\\"q'\" [j]=\"bé\" [new]=\" ]=\\$\" )\nax\"q'| ]=$|3\ndeclare -A m=([k]=\"ax\\\"q'012345678\" [j]=\"bé\" [new]=\" ]=\\$\" )\n",
    );
}

#[test]
fn assoc_element_append_attributes() {
    check(
        "declare -Au u=([k]=a); u[k]+=bc; declare -Al l=([k]=A); l[k]+=BC\ndeclare -Ai n=([k]=1); n[k]+=2+3; declare -p u l n",
        "declare -Au u=([k]=\"ABC\" )\ndeclare -Al l=([k]=\"abc\" )\ndeclare -Ai n=([k]=\"6\" )\n",
    );
}

#[test]
fn assoc_compound_append() {
    check(
        "declare -A m=([a]=1 [b]=2); m+=([zz]=3 [a]=4); m+=([b]+=5 [b]+=6); m+=([c]+=7 [c]+=8)\nm+=(d 9 a 10); declare -p m; echo \"${#m[@]} ${m[a]} ${m[b]}\"\nfor ((i=0;i<9;i++)); do m+=([zz]=$i); done; declare -p m; unset 'm[zz]'; declare -p m",
        "declare -A m=([d]=\"9\" [c]=\"78\" [b]=\"256\" [a]=\"10\" [zz]=\"3\" )\n5 10 256\ndeclare -A m=([d]=\"9\" [c]=\"78\" [b]=\"256\" [a]=\"10\" [zz]=\"8\" )\ndeclare -A m=([d]=\"9\" [c]=\"78\" [b]=\"256\" [a]=\"10\" )\n",
    );
}

#[test]
fn assoc_compound_append_readonly_and_local() {
    check_status(
        "declare -A m=([a]=1); f(){ local -A m=([x]=1); m+=([y]=2); declare -p m; }; f; declare -p m\ng(){ m+=([g]=1); }; g; declare -p m; readonly m; m+=([b]=2); echo \"st $?\"; declare -p m",
        "declare -A m=([y]=\"2\" [x]=\"1\" )\ndeclare -A m=([a]=\"1\" )\ndeclare -A m=([g]=\"1\" [a]=\"1\" )\n",
        1,
    );
}

#[test]
fn indexed_compound_overwrite() {
    check_status(
        "a=(p q r); a+=([1]=x); a+=([1]+=y [9]=n [5]=\"a b\"); declare -p a; echo \"${#a[@]} ${a[-1]}\"\nfor ((i=0;i<12;i++)); do a+=([2]=$i [20]+=.); done; declare -p a; unset \"a[-1]\"; a+=([0]=$'\\001' [1]='\"'); declare -p a\na+=([-1]=last [-30]=bad [3]=no); echo \"st $?\"; declare -p a",
        "declare -a a=([0]=\"p\" [1]=\"xy\" [2]=\"r\" [5]=\"a b\" [9]=\"n\")\n5 n\ndeclare -a a=([0]=\"p\" [1]=\"xy\" [2]=\"11\" [5]=\"a b\" [9]=\"n\" [20]=\"............\")\ndeclare -a a=([0]=$'\\001' [1]=\"\\\"\" [2]=\"11\" [5]=\"a b\" [9]=\"n\")\n",
        1,
    );
}

#[test]
fn indexed_push_pop_quoted_values() {
    check(
        "a=(x); for v in 'a\"b' \"a'b\" '\\' '$x' '`c`' '\") [9]=\"' ' [1]=\"y' $'a\\nb' $'\\001' $'\\x7f' $'\\xff' $'\\xc3' 'é' '' \"\\$'q'\"; do\n  a+=(\"$v\"); a+=(\"$v\"); unset \"a[-1]\"; declare -p a; unset \"a[-1]\"; a+=(\"$v\" t); unset \"a[-1]\"\ndone; declare -p a; echo ${#a[@]}",
        "declare -a a=([0]=\"x\" [1]=\"a\\\"b\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb')\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001')\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177')\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177' [11]=$'\\377')\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177' [11]=$'\\377' [12]=$'\\303')\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177' [11]=$'\\377' [12]=$'\\303' [13]=\"é\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177' [11]=$'\\377' [12]=$'\\303' [13]=\"é\" [14]=\"\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177' [11]=$'\\377' [12]=$'\\303' [13]=\"é\" [14]=\"\" [15]=\"\\$'q'\")\ndeclare -a a=([0]=\"x\" [1]=\"a\\\"b\" [2]=\"a'b\" [3]=\"\\\\\" [4]=\"\\$x\" [5]=\"\\`c\\`\" [6]=\"\\\") [9]=\\\"\" [7]=\" [1]=\\\"y\" [8]=$'a\\nb' [9]=$'\\001' [10]=$'\\177' [11]=$'\\377' [12]=$'\\303' [13]=\"é\" [14]=\"\" [15]=\"\\$'q'\")\n16\n",
    );
}

#[test]
fn indexed_tail_unset_after_sparse_append() {
    check(
        "a=([2]=p); unset \"a[-1]\"; a+=(q); a+=([9]=r [5]=s); unset \"a[-1]\"; declare -p a; a[1]=t; a+=(u); unset \"a[-1]\"; declare -p a",
        "declare -a a=([0]=\"q\" [5]=\"s\")\ndeclare -a a=([0]=\"q\" [1]=\"t\" [5]=\"s\")\n",
    );
}

#[test]
fn compound_append_beside_an_ansi_c_spelled_apostrophe() {
    // `declare` loses its place behind a stored `$'..\'..'` once the string
    // holds a replaced element twice, so such an array is rendered in full.
    check(
        "a=(1 2 3 4); a[1]=$'t\\tt$\\''; a+=([2]='a b' [9]=z); declare -p a; echo \"${#a[@]}\"\nfor z in 1 2 3; do a[1]=$z; done; a[1]=$'x\\ty\\'z'; a+=([1]=q [2]+='u v'); declare -p a\nfor ((z=0;z<4;z++)); do b+=([k$z]=$z [j]+=$z); done; b[k]+=q; b[k]=$'t\\tt'; b[k]+=\"$'\"; b[1]+='a b'; declare -p b",
        "declare -a a=([0]=\"1\" [1]=$'t\\tt$\\'' [2]=\"a b\" [3]=\"4\" [9]=\"z\")\n5\ndeclare -a a=([0]=\"1\" [1]=\"q\" [2]=\"a bu v\" [3]=\"4\" [9]=\"z\")\ndeclare -a b=([0]=$'t\\tt$\\'' [1]=\"a b\")\n",
    );
}

#[test]
fn ansi_c_spelled_apostrophe_after_a_compound_overwrite() {
    check(
        "a=(1 2 3 4); for z in 1 2 3; do a[0]=$z; done; a+=([2]='a b'); a[1]=$'t\\tt$\\''; declare -p a\na=(1 2 3 4); for z in 1 2 3; do a[0]=$z; done; a+=([2]='a b'); a+=([1]=q [7]=$'x\\ty\\'z'); a+=($'\\'\\t' w); declare -p a",
        "declare -a a=([0]=\"3\" [1]=$'t\\tt$\\'' [2]=\"a b\" [3]=\"4\")\ndeclare -a a=([0]=\"3\" [1]=\"q\" [2]=\"a b\" [3]=\"4\" [7]=$'x\\ty\\'z' [8]=$'\\'\\t' [9]=\"w\")\n",
    );
}

#[test]
fn new_key_beside_a_value_printf_spelled() {
    check(
        "declare -A n; printf -v 'n[a.b]' %q $'\\t'; n+=([z]='x]=y'); declare -p n\ndeclare -A n=(); printf -v 'n[a.b]' %q $'\\t'; ((n[z]=7)); declare -p n",
        "declare -A n=([z]=\"x]=y\" [a.b]=\"\\$'\\\\t'\" )\ndeclare -A n=([z]=\"7\" [a.b]=\"\\$'\\\\t'\" )\n",
    );
}

#[test]
fn element_write_of_an_ansi_c_spelled_apostrophe_stays_last() {
    // `name[i]=value` splices such a value behind the others; rendering the
    // whole string here would put it in front of them for `declare` to misread.
    check(
        "for ((z=0;z<3;z++)); do b[z]=w$z; done; b+=($'\\ue010' $'\\001z'); b[1]=$'t\\tt\\''; declare -p b\na=(v w '\"q\"'); a[9]=$'\\xc3'; a[1]=$'x\\ty\\'z'; declare -p a\na=($'t\\tt' $'\\x7f'); a[9]+=$'\\xff'; a[0]+=\"$'\"; declare -p a",
        "declare -a b=([0]=\"w0\" [1]=$'t\\tt\\'' [2]=\"w2\" [3]=\"\u{e010}\" [4]=$'\\001z')\ndeclare -a a=([0]=\"v\" [1]=$'x\\ty\\'z' [2]=\"\\\"q\\\"\" [9]=$'\\303')\ndeclare -a a=([0]=$'t\\tt$\\'' [1]=$'\\177' [9]=$'\\377')\n",
    );
}
