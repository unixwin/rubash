//! GNU Bash 5.3.20 subst.c:3119 list_string, including its byte increment
//! for the non-whitespace separator immediately after IFS whitespace.
#[test]
fn multibyte_ifs_and_adjacent_spaces() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", "C.UTF-8")
        .args([
            "-c",
            r#"
IFS=' 中'
for x in 'a中 b' 'a 中b' ' 中b' 'a中 中b' $'a中 b\xff' $'a 中b\xff' $'a中 中b\xff'; do
    set -- $x
    printf '%s:' "$#"
    printf '<%s>' "$@"
    echo
done
set -- ' 中b'
printf '<%s>' $@
printf '<%s>' $*
x='a 中 中b'
printf '<%s>' $x
"#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"2:<a><b>\n4:<a><><><b>\n2:<><b>\n3:<a><><b>\n2:<a><b\xff>\n4:<a><><><b\xff>\n3:<a><><b\xff>\n<><><b><><><b><a><><><><b>");
}

#[test]
fn joined_lists_count_escaped_delimiter_payload_only() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", "C.UTF-8")
        .args([
            "-c",
            r#"
IFS=$' \uE002'
set -- $' \uE002b'
a=("$@")
printf '<%s>' $@
echo
printf '<%s>' ${a[@]}
echo
"#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"<><><b>\n<><><b>\n");
}
