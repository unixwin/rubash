//! A here-string word must be expanded once on `eval`, compound commands,
//! and `exec N<<<` (GNU bash expands `<<<word` once at do_redirections;
//! rubash#5580).
#![cfg(unix)]

use std::process::Command;

fn run(tag: &str, script: &str) -> (Option<i32>, String, String) {
    let dir = std::env::temp_dir().join(format!("rubash-hs-once-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn herestring_comsub_runs_once_across_eval_compounds_and_exec() {
    let script = r#"
log=calls.log
: > "$log"
c() { echo call >> "$log"; echo v; }
n() { echo "$1: $(grep -c call "$log")"; : > "$log"; }
eval ':' <<<"$(c)";                      n 'eval'
{ :; } <<<"$(c)";                        n '{ }'
( : ) <<<"$(c)";                         n '( )'
if :; then :; fi <<<"$(c)";              n 'if'
while read -r x; do :; done <<<"$(c)";   n 'while'
exec 5<<<"$(c)";                         n 'exec 5'
"#;
    let got = run("comsub", script);
    assert_eq!(
        got,
        (
            Some(0),
            "eval: 1\n{ }: 1\n( ): 1\nif: 1\nwhile: 1\nexec 5: 1\n".into(),
            String::new(),
        )
    );
}

#[test]
fn exec_numbered_herestring_arith_side_effect_runs_once() {
    let got = run(
        "exec-arith",
        r#"i=0; exec 5<<<"$((++i))"; read -r x <&5; echo "got $x, i=$i""#,
    );
    assert_eq!(got, (Some(0), "got 1, i=1\n".into(), String::new()));
}

#[test]
fn compound_herestring_arith_side_effect_runs_once() {
    let got = run(
        "compound-arith",
        r#"i=0; { read -r x; } <<<"$((++i))"; echo "got $x, i=$i""#,
    );
    assert_eq!(got, (Some(0), "got 1, i=1\n".into(), String::new()));
}
