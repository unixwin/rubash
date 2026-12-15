//! Regression tests for rubash#4653:
//! Quotes and backslashes inside `$(...)` / `` `...` `` in parameter pattern
//! words (`${v#pat}`, `${v%pat}`, `${v/pat/rep}`, `${v^^pat}`) must not be
//! decoded as the outer pattern's own quotes, `DATA_DOLLAR` from substitution
//! output must be restored at the pattern tail, `U+E319<hex><hex>;` payload
//! carriers must survive `push_literal_pattern_str`, and single-quoted
//! `'${x}'` in a pattern must stay literal.

use std::process::Command;

fn run_rubash(script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4653_all_seven_repro_cases_match_gnu_bash() {
    let (code, stdout, stderr) = run_rubash(
        r#"
v='ab-cd'
x=${v#*$(printf "%s" "b")};   echo "1 [$x]"
x=${v/$(echo "cd")/_};         echo "2 [$x]"
x=${v##*$(printf '\055')};     echo "3 [$x]"
x=${v#*$(printf %s b)};        echo "4 [$x]"
y=Z; v='a$yb'
x=${v#*$(echo '$y')};          echo "5 [$x]"
x=${v#*$(echo "\$y")};         echo "5b [$x]"
v=$'ab\001cd'
x=${v#*"$(printf '\001')"};    echo "6 [$x]"
v='a${x}b'
r=${v#*'${x}'};                echo "7 [$r]"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "1 [-cd]\n2 [ab-_]\n3 [cd]\n4 [-cd]\n5 [b]\n5b [b]\n6 [cd]\n7 [b]\n"
    );
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4653_backtick_and_case_modification_patterns() {
    let (code, stdout, stderr) = run_rubash(
        r#"
v='ab-cd'
x=${v#*`printf "%s" "b"`};     echo "bt1 [$x]"
x=${v%%`printf '\055'`*};      echo "bt2 [$x]"
w='abc'
x=${w^^$(printf "%s" "b")};    echo "case1 [$x]"
v='a${x}b'
r=${v#*$'\x24{x}'};            echo "ansic [$r]"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "bt1 [-cd]\nbt2 [ab]\ncase1 [aBc]\nansic [b]\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4653_quoted_comsub_dollar_and_control_bytes() {
    let (code, stdout, stderr) = run_rubash(
        r#"
y=Z; v='a$yb'
x=${v#*"$(echo '$y')"};        echo "q5 [$x]"
x=${v#*"$(echo "\$y")"};       echo "q5b [$x]"
v=$'ab\001cd'
x=${v#*$(printf '\001')};      echo "u6 [$x]"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "q5 [b]\nq5b [b]\nu6 [cd]\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}
