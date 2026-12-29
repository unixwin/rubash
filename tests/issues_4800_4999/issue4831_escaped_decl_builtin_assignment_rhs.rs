//! rubash#4831: GNU bash only marks declaration-builtin operands with
//! `W_ASSIGNMENT` / `PF_ASSIGNRHS` when the command word is a literal,
//! unquoted declaration builtin (`declare`, `typeset`, `local`, `export`,
//! `readonly`). Backslash-escaped (`\typeset`, `\local`, `\export`,
//! `\readonly`) and quoted (`"typeset"`, `"export"`, `'declare'`) heads still
//! dispatch to the builtin, but their operands undergo normal word splitting
//! and `"$@"` splitting instead of assignment-RHS semantics.

use std::io::Write;
use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash4831_{}_{}.sh", std::process::id(), seq));
    {
        let mut f = std::fs::File::create(&path).expect("create probe script");
        f.write_all(script.as_bytes()).expect("write probe script");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn escaped_and_quoted_declaration_builtins_split_dollar_at_like_gnu() {
    // Plain unquoted `typeset` uses PF_ASSIGNRHS: `"x$@y"` joins with `' '`.
    let (stdout, stderr, code) =
        run_script("set -- a b\nIFS=,\ntypeset t=\"x$@y\"\nprintf '<%s>\\n' \"$t\"\n");
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "<xa by>\n");

    // Backslash-escaped `\typeset` and quoted `"typeset"` do NOT get
    // W_ASSIGNMENT / PF_ASSIGNRHS: `t="x$@y"` splits into `t=xa` and `by`.
    for head in ["\\typeset", "\"typeset\"", "'typeset'"] {
        let script = format!(
            "set -- a b\nIFS=,\n{head} t=\"x$@y\"\nprintf '<%s>\\n' \"$t\"\ndeclare -p by >/dev/null && echo BY_DECLARED\n"
        );
        let (stdout, stderr, code) = run_script(&script);
        assert_eq!(code, Some(0), "head={head} stderr: {stderr}");
        assert_eq!(stdout, "<xa>\nBY_DECLARED\n", "head={head}");
    }
}

#[test]
fn escaped_and_quoted_declaration_builtins_word_split_unquoted_rhs() {
    let cases = [
        (
            "f() { y='a b'; \\local x=$y; printf '<%s>\\n' \"$x\"; }; f\n",
            "<a>\n",
        ),
        (
            "f() { y='a b'; local x=$y; printf '<%s>\\n' \"$x\"; }; f\n",
            "<a b>\n",
        ),
        ("y='a b'; \\export x=$y; printf '<%s>\\n' \"$x\"\n", "<a>\n"),
        (
            "y='a b'; \"export\" x=$y; printf '<%s>\\n' \"$x\"\n",
            "<a>\n",
        ),
        ("y='a b'; export x=$y; printf '<%s>\\n' \"$x\"\n", "<a b>\n"),
        (
            "y='a b'; \\readonly x=$y; printf '<%s>\\n' \"$x\"\n",
            "<a>\n",
        ),
        (
            "y='a b'; 'declare' x=$y; printf '<%s>\\n' \"$x\"\n",
            "<a>\n",
        ),
        // Quoted RHS still stays intact because the quotes protect the spaces.
        (
            "f() { \\local x=\"a b\"; printf '<%s>\\n' \"$x\"; }; f\n",
            "<a b>\n",
        ),
    ];
    for (script, expected) in cases {
        let (stdout, stderr, code) = run_script(script);
        assert_eq!(code, Some(0), "script={script:?} stderr: {stderr}");
        assert_eq!(stdout, expected, "script={script:?}");
    }
}
