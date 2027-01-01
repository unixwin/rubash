//! Pathname expansion: after a `*`, an `@(..)` or `+(..)` is not tried at the
//! end of the name. Expected output recorded from GNU bash 5.3.20
//! (lib/glob/sm_loop.c GMATCH).

use std::process::Command;

#[test]
fn extglob_after_star_in_filenames() {
    let dir = std::env::temp_dir().join(format!(
        "rubash-extglob_after_star_in_filenames-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch tree");
    std::fs::create_dir_all(dir.join("d")).expect("scratch tree");
    std::fs::create_dir_all(dir.join("d")).expect("scratch tree");
    for name in ["a", "ab", "b", "x", "foo.c", "d/a", "d/bb"] {
        std::fs::write(dir.join(name), "").expect("scratch file");
    }
    std::fs::write(
        dir.join("s.sh"),
        r#"shopt -s extglob globstar
p(){ printf '<%s>' "$@"; echo; }
p *@()
p ?*@(|b*)
p *(|)**+(?(-a))
p *!(*) d/*@()
p *!(x)
p a*+(b|)
p *?@(|)
p *?(x)@()
p **(x)@()
p **/@()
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
        "<*@()>\n\
         <ab>\n\
         <*(|)**+(?(-a))>\n\
         <*!(*)><d/*@()>\n\
         <a><ab><b><d><foo.c><s.sh>\n\
         <ab>\n\
         <*?@(|)>\n\
         <x>\n\
         <x>\n\
         <**/@()>\n"
    );
}
