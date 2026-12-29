//! Substring and slice expansions read only what they return. Expected output
//! from GNU bash 5.3.20.

use std::process::Command;

fn run(script: &str) -> (String, bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.success(),
    )
}

#[test]
fn scalar_offsets_and_lengths() {
    assert_eq!(
        run("s=abcdefgh; printf '<%s>' \"${s:3:2}\" \"${s: -3}\" \"${s:2:-2}\" \"${s:8}\" \"${s:9}\" \"${s: -9}\" \"${s: -8:1}\" \"${s:1:99999999999999999999}\"; echo"),
        ("<de><fgh><cdef><><><><a><bcdefgh>\n".to_string(), true)
    );
}

#[test]
fn multibyte_text() {
    assert_eq!(
        run("s=aé日本bé; printf '<%s>' \"${s:1:2}\" \"${s: -3}\" \"${s:2:-2}\" \"${s:6}\" \"${s:7}\" ${#s}; echo"),
        ("<é日><本bé><日本><><><6>\n".to_string(), true)
    );
}

#[test]
fn byte_locale_cuts_characters() {
    assert_eq!(
        run("export LC_ALL=C; s=aébc; printf '<%s>' \"${s:1:1}\" \"${s:2}\" ${#s} | od -An -tx1"),
        (" 3c c3 3e 3c a9 62 63 3e 3c 35 3e\n".to_string(), true)
    );
}

#[test]
fn control_and_private_use_values() {
    assert_eq!(
        run("s=$'a\\001b\\uE000c\\uE400d'; printf '<%s>' \"${s:1:3}\" \"${s: -3}\" ${#s} | od -An -tx1"),
        (" 3c 01 62 ee 80 80 3e 3c 63 ee 90 80 64 3e 3c 37\n 3e\n".to_string(), true)
    );
}

#[test]
fn sparse_array_slice() {
    assert_eq!(
        run("a=([1]=p [5]=q [9]=r); printf '<%s>' \"${a[@]:2:1}\" \"${a[@]: -5}\" \"${a[@]:10}\" \"${a[@]: -20}\"; echo; x=\"${a[*]:5}\"; echo \"$x\""),
        ("<q><q><r>\nq r\n".to_string(), true)
    );
}

#[test]
fn slice_side_effects_run_once() {
    assert_eq!(
        run("s=abcdef; i=0; x=${s:i++:++i}; echo \"$x $i\"; a=(p q r s); i=0; x=\"${a[@]:i++:++i}\"; echo \"$x $i\""),
        ("ab 2\np q 2\n".to_string(), true)
    );
}

#[test]
fn empty_and_unset_arrays_skip_operands() {
    assert_eq!(
        run("a=(); i=0; printf '<%s>' \"${a[@]:i++:1}\"; echo \" $i\"; printf '<%s>' \"${nope[@]:i++:1}\"; echo \" $i\""),
        ("<> 0\n<> 0\n".to_string(), true)
    );
}

#[test]
fn assoc_and_nameref_slices() {
    assert_eq!(
        run("declare -A m=([k]=v); declare -n r=m; printf '<%s>' \"${m[@]: -1}\" \"${r[@]:0:1}\"; a=(x y z); declare -n q=a; printf '<%s>' \"${q[@]:1}\"; echo"),
        ("<v><v><y><z>\n".to_string(), true)
    );
}

#[test]
fn negative_array_length_is_an_error() {
    assert_eq!(
        run("a=(p q); echo \"${a[@]:0:-1}\"; echo after"),
        ("".to_string(), false)
    );
}
