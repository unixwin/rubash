//! Issue rubash#4483: `[[ == ]]`, `case`, and `nocaseglob` folded only
//! ASCII letters (`eq_ignore_ascii_case` / `to_ascii_lowercase`),
//! diverging from `${^^}` / `${,,}` (`locale::simple_case_lower`) on
//! non-ASCII Unicode letters in UTF-8 locales.

use std::path::Path;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn run_rubash(script: &str, locale: &str, cwd: Option<&Path>) -> (String, String, Option<i32>) {
    let mut cmd = Command::new(BIN);
    cmd.args(["-c", script])
        .env("LC_ALL", locale)
        .stdin(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd.output().expect("run rubash");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code(),
    )
}

#[test]
fn issue4483_nocasematch_nonascii_in_utf8_locale() {
    let script = r#"
shopt -s nocasematch
[[ ÄBC == äbc ]] && echo "cond_lit:YES" || echo "cond_lit:NO"
[[ ÄBC == "äbc" ]] && echo "cond_quoted:YES" || echo "cond_quoted:NO"
[[ ÄBC == ä* ]] && echo "cond_glob:YES" || echo "cond_glob:NO"
case Äpfel in
  äpfel) echo "case_lit:YES" ;;
  *) echo "case_lit:NO" ;;
esac
case Äpfel in
  ä*) echo "case_glob:YES" ;;
  *) echo "case_glob:NO" ;;
esac
"#;
    let (stdout, stderr, code) = run_rubash(script, "C.UTF-8", None);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "cond_lit:YES\ncond_quoted:YES\ncond_glob:YES\ncase_lit:YES\ncase_glob:YES\n"
    );
}

#[test]
fn issue4483_nocaseglob_nonascii_in_utf8_locale() {
    let dir = std::env::temp_dir().join(format!("rubash-4483-glob-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("Äpfel"), "").expect("create Äpfel");

    let (stdout, stderr, code) = run_rubash("shopt -s nocaseglob; echo ä*", "C.UTF-8", Some(&dir));
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "Äpfel\n");
}

#[test]
fn issue4483_c_locale_keeps_ascii_only_folding() {
    let script = r#"
shopt -s nocasematch
[[ ÄBC == äbc ]] && echo "nonascii:YES" || echo "nonascii:NO"
[[ ABC == abc ]] && echo "ascii:YES" || echo "ascii:NO"
"#;
    let (stdout, stderr, code) = run_rubash(script, "C", None);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "nonascii:NO\nascii:YES\n");
}
