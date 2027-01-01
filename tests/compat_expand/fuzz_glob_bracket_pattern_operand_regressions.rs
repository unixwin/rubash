//! A bracket expression in a removal or substitution pattern, followed by `-`,
//! `=`, `+` or `?`, is not an array subscript: the first operator after the
//! parameter wins. Expected output recorded from GNU bash 5.3.20 (subst.c
//! parameter_brace_expand).

use std::process::Command;

#[test]
fn bracket_pattern_is_not_a_subscript() {
    let dir = std::env::temp_dir().join(format!(
        "rubash-bracket_pattern_is_not_a_subscript-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch tree");
    std::fs::write(
        dir.join("s.sh"),
        r#"p(){ printf '<%s>' "$@"; echo; }
y=
p "${y#[[]]-}"
y=abcab
p "${y#[[]]-}" "${y##[[]}" "${y%[]]}" "${y#[[:alpha:]c]-bB}"
p "${y#[a]-}" "${y##[a]=x}" "${y%[b]?}" "${y/[c]+/x}" "${y%[a]:-b}" "${y#[a]:+b}"
y='[]-q'
unset z
p "${y#[[]]-}" "${y#\[]-}" "${y:-[[]]}" "${z-a#[b]-c}"
a=(x-y p+q)
p "${a[0]#[[]]-}" "${a[@]#[x]-}" "${a[5]-d[#]}" "${a[@]:-[%]=}"
set -- a b
true
echo "${?#[[]]-}" "${##[[]]-}" "${1#[[]]-}"
set -- -ab cd
p "${1#[[]]-}" "${@#[-]a}" "${*#[a]-}"
y=a-b
p "${y~[/]-}" "${y~~[/]-}"
"#,
    )
    .expect("script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("s.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<>\n\
         <abcab><abcab><abcab><abcab>\n\
         <abcab><abcab><abcab><abcab><abcab><abcab>\n\
         <q><q><[]-q><a#[b]-c>\n\
         <x-y><y><p+q><d[#]><x-y><p+q>\n\
         0 2 a\n\
         <-ab><b><cd><-ab cd>\n\
         <a-b><a-b>\n"
    );
}
