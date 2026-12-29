//! rubash#4870: GNU bash only enables `PST_ASSIGNOK` for compound-assignment
//! operands (`a=(1 2)`, `a+=(1 2)`) when the command word is a literal,
//! unquoted assignment builtin (`declare`, `typeset`, `local`, `export`,
//! `readonly`, `alias`, `eval`, `let`). Quoting any part of the command word
//! (`"declare"`, `'declare'`, `dec"l"are`, `declare""`, `$'declare'`) disables
//! `PST_ASSIGNOK`, so `(` must fail at parse time with exit status 2
//! (`syntax error near unexpected token '('`).

use std::io::Write;
use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash4870_{}_{}.sh", std::process::id(), seq));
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
fn quoted_declaration_builtin_heads_reject_compound_assignments() {
    let cases = [
        r#""declare" a=(1 2)"#,
        r#"'declare' a=(1 2)"#,
        r#"dec"l"are a=(1 2)"#,
        r#"declare"" a=(1 2)"#,
        r#"$'declare' a=(1 2)"#,
        r#""declare" -a a=(1 2)"#,
        r#""declare" a+=(1 2)"#,
        r#""typeset" a=(1 2)"#,
        r#""local" a=(1 2)"#,
        r#"f() { "local" a=(1 2); }; f"#,
        r#""export" a=(1 2)"#,
        r#""readonly" a=(1 2)"#,
        r#""eval" a=(1 2)"#,
        r#""let" a=(1 2)"#,
        r#""alias" a=(1 2)"#,
        r#"FOO=1 "declare" a=(1 2)"#,
        r#"time "declare" a=(1 2)"#,
        r#""x=1" a=(1 2)"#,
        r#""x"=1 a=(1 2)"#,
        r#"\declare a=(1 2)"#,
        r#"dec\lare a=(1 2)"#,
        r#"\typeset a=(1 2)"#,
        r#"\local a=(1 2)"#,
    ];

    for script in cases {
        let (stdout, stderr, code) = run_script(&format!("{script}\n"));
        assert_eq!(
            code,
            Some(2),
            "expected syntax error rc=2 for {script:?}, got code={code:?} stdout={stdout:?} stderr={stderr:?}"
        );
        assert!(
            stderr.contains("syntax error") && stderr.contains('('),
            "expected syntax error mentioning '(' for {script:?}, got stderr={stderr:?}"
        );
    }
}

#[test]
fn unquoted_declaration_builtin_heads_still_accept_compound_assignments() {
    let cases = [
        ("declare a=(1 2)\nprintf '%s\\n' \"${a[*]}\"\n", "1 2\n"),
        (
            "declare -a a=(1 2)\ndeclare a+=(3 4)\nprintf '%s\\n' \"${a[*]}\"\n",
            "1 2 3 4\n",
        ),
        ("typeset a=(x y)\nprintf '%s\\n' \"${a[*]}\"\n", "x y\n"),
        (
            "f() { local a=(m n); printf '%s\\n' \"${a[*]}\"; }\nf\n",
            "m n\n",
        ),
        (
            "FOO=1 declare a=(1 2)\nprintf '%s\\n' \"${a[*]}\"\n",
            "1 2\n",
        ),
        ("dec\\\nlare a=(1 2)\nprintf '%s\\n' \"${a[*]}\"\n", "1 2\n"),
        // Single-quoted string operand is a normal word at parse time, not
        // compound-assignment syntax; GNU still accepts it at runtime.
        (
            "\"declare\" -a d='(1 2)'\nprintf '%s\\n' \"${d[*]}\"\n",
            "1 2\n",
        ),
    ];

    for (script, expected) in cases {
        let (stdout, stderr, code) = run_script(script);
        assert_eq!(code, Some(0), "script={script:?} stderr={stderr:?}");
        assert_eq!(stdout, expected, "script={script:?}");
    }
}
