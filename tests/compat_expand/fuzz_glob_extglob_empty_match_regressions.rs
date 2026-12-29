//! An extglob group matches the empty string when it is reached directly, but
//! after a `*` an `@(..)` or `+(..)` is not tried at the end of the string.
//! Expected output recorded from GNU bash 5.3.20 (lib/glob/sm_loop.c EXTMATCH
//! and GMATCH, subst.c match_upattern).

use std::process::Command;

#[test]
fn extglob_groups_match_empty_like_gnu() {
    let dir = std::env::temp_dir().join(format!(
        "rubash-extglob_groups_match_empty_like_gnu-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch tree");
    std::fs::write(
        dir.join("s.sh"),
        r#"shopt -s extglob
p(){ printf '<%s>' "$@"; echo; }
y=a; p "${y#@(a|)}" "${y##@(a|)}" "${y%@(a|)}" "${y%%@(a|)}"
y=abc; p "${y/@()/>}" "${y//@()/>}" "${y/#@()/>}" "${y/%@()/>}" "${y/?()/>}" "${y/+()/>}"
p "${y%@(*()*)}" "${y#@(*()*)}"
y=abcab; p "${y#@(+(||)z|**)}" "${y%a*+(*(|x))**}" "${y//ab+(|-x)c/_}"
e=; p "${e/@()/>}" "${e/#?()/>}" "${e/%?()/>}" "${e//*()/>}"
for pt in '@()' '+(a|)' '*@()' '*+(x|)' '*!(*)' 'a*!(x)b' '*?@(|b)'; do
  for s in '' a ab; do
    [[ $s == $pt ]] && r=Y || r=N
    p "$s" "$pt" "$r" "${s/$pt/>}" "${s//$pt/>}" "${s/#$pt/>}" "${s/%$pt/>}"
  done
done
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
        "<a><><a><>\n\
         <>abc><>a>b>c><>abc><abc><>abc><>abc>\n\
         <abc><abc>\n\
         <abcab><abc><_ab>\n\
         <><><>><>>\n\
         <><@()><Y><><><><>\n\
         <a><@()><N><>a><>a><>a><a>\n\
         <ab><@()><N><>ab><>a>b><>ab><ab>\n\
         <><+(a|)><Y><><><><>\n\
         <a><+(a|)><Y><>><>><>><>>\n\
         <ab><+(a|)><N><>b><>>b><>b><ab>\n\
         <><*@()><N><><><><>\n\
         <a><*@()><N><a><a><a><a>\n\
         <ab><*@()><N><ab><ab><ab><ab>\n\
         <><*+(x|)><N><><><><>\n\
         <a><*+(x|)><N><a><a><a><a>\n\
         <ab><*+(x|)><N><ab><ab><ab><ab>\n\
         <><*!(*)><Y><>><>><>><>>\n\
         <a><*!(*)><N><a><a><a><a>\n\
         <ab><*!(*)><N><ab><ab><ab><ab>\n\
         <><a*!(x)b><N><><><><>\n\
         <a><a*!(x)b><Y><>><>><>><>>\n\
         <ab><a*!(x)b><Y><>><>><>><>>\n\
         <><*?@(|b)><N><><><><>\n\
         <a><*?@(|b)><N><a><a><a><a>\n\
         <ab><*?@(|b)><Y><>><>><>><>>\n"
    );
}
