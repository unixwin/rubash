//! rubash#4682 (Repro 2 / upstream `exp8.sub:30`):
//! On GNU bash's compound indexed-array assignment path
//! (`assign_compound_array_list` -> `array_expand_index` -> `expand_arith_string`
//! -> `remove_quoted_escapes`), the element word has already been expanded once
//! by `expand_words_no_vars`, so any surviving SOH (`0x01`, GNU's internal
//! `CTLESC`) byte inside an indexed subscript is consumed as an unquoted escape
//! prefix (`\001c` -> `c`, trailing `\001` dropped, lone `\001` preserved for
//! `evalexp`). Associative compound keys, standalone `a[$var]=1`, `${a[$var]}`,
//! and `$(( $var ))` must keep `\001` intact.

use std::process::Command;

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4682_exp8_compound_indexed_subscript_strips_gnu_ctlesc() {
    for script in [
        r#"var=$'x\001y\177z'; declare -a array=( [$var]=1 )"#,
        r#"var=$'x\001y\177z'; array=( [$var]=1 )"#,
        r#"var=$'x\001y\177z'; array=( ["$var"]=1 )"#,
        r#"var=$'x\001y\177z'; declare -a array='([$var]=1)'"#,
        r#"var=$'x\001y\177z'; declare -a array; array+=( [$var]=1 )"#,
    ] {
        let (_out, err, code) = run_rubash(script);
        assert_eq!(code, Some(1), "script={script}");
        assert!(
            err.contains("xy\x7fz: arithmetic syntax error: invalid arithmetic operator (error token is \"\x7fz\")"),
            "script={script}\nerr={err:?}"
        );
    }
}

#[test]
fn issue4682_compound_indexed_subscript_ctlesc_pairs_and_edges() {
    // Doubled \001 collapses to a single literal \001.
    let (_out, err, code) = run_rubash(r#"var=$'x\001\001y\177z'; array=( [$var]=1 )"#);
    assert_eq!(code, Some(1));
    assert!(
        err.contains(
            "x\x01y\x7fz: arithmetic syntax error: invalid arithmetic operator (error token is \"\x01y\x7fz\")"
        ),
        "err={err:?}"
    );

    // Stripping \001 turns `1\001+2` into `1+2` -> index 3.
    let (out, err, code) = run_rubash(r#"var=$'1\001+2'; array=( [$var]=ok ); declare -p array"#);
    assert_eq!(code, Some(0), "err={err:?}");
    assert_eq!(out.trim(), r#"declare -a array=([3]="ok")"#);

    // Trailing \001 after identifier drops cleanly (`x\001` -> `x` -> 0).
    let (out, err, code) = run_rubash(r#"var=$'x\001'; array=( [$var]=ok ); declare -p array"#);
    assert_eq!(code, Some(0), "err={err:?}");
    assert_eq!(out.trim(), r#"declare -a array=([0]="ok")"#);

    // Lone \001 stays \001 so evalexp reports operand expected (not bad array subscript).
    let (_out, err, code) = run_rubash(r#"var=$'\001'; array=( [$var]=1 )"#);
    assert_eq!(code, Some(1));
    assert!(
        err.contains("\x01: arithmetic syntax error: operand expected (error token is \"\x01\")"),
        "err={err:?}"
    );

    // \001@ and \001* bypass ALL_ELEMENT_SUB before stripping, then fail evalexp on @ / *.
    for (v, tok) in [(r#"\001@"#, "@"), (r#"\001*"#, "*")] {
        let script = format!("var=$'{v}'; array=( [$var]=1 )");
        let (_out, err, code) = run_rubash(&script);
        assert_eq!(code, Some(1), "script={script}");
        assert!(
            err.contains(&format!(
                "{tok}: arithmetic syntax error: operand expected (error token is \"{tok}\")"
            )),
            "script={script}\nerr={err:?}"
        );
    }
}

#[test]
fn issue4682_non_compound_and_assoc_paths_preserve_ctlesc() {
    // Associative compound assignment preserves both \001 and \177.
    let (out, err, code) =
        run_rubash(r#"var=$'x\001y\177z'; declare -A assoc=( [$var]=ok ); declare -p assoc"#);
    assert_eq!(code, Some(0), "err={err:?}");
    assert_eq!(out.trim(), r#"declare -A assoc=([$'x\001y\177z']="ok" )"#);

    // Standalone indexed assignment, element read, and $(( )) keep \001 intact.
    for script in [
        r#"var=$'x\001y\177z'; declare -a a; a[$var]=1"#,
        r#"var=$'x\001y\177z'; declare -a a; echo "${a[$var]}""#,
        r#"var=$'x\001y\177z'; echo $(( $var ))"#,
    ] {
        let (_out, err, code) = run_rubash(script);
        assert_eq!(code, Some(1), "script={script}");
        assert!(
            err.contains("x\x01y\x7fz")
                && err.contains("invalid arithmetic operator (error token is \"\x01y\x7fz"),
            "script={script}\nerr={err:?}"
        );
    }
}
