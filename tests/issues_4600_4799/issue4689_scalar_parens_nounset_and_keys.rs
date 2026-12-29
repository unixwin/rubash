//! rubash#4689: scalar variables whose value starts with `(` (such as
//! `COMP_WORDS=()` passed as a prefix assignment to `_get_cword` or
//! `_comp_get_words`, which binds scalar `COMP_WORDS="()"`) must not be
//! misclassified as indexed arrays by `nounset` element checks or `${!name[@]}`
//! key expansion.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn issue4689_scalar_parens_subscript_and_keys_match_gnu_under_nounset() {
    let script = r#"
set -u
X="()"
Y="(a b)"
i=0
printf 's=<%s> a=<%s> i0=<%s> ii=<%s> k=<%s>\n' "$X" "${X[@]}" "${X[0]}" "${X[i]}" "${!X[@]}"
printf 'y0=<%s> yk=<%s> yks=<%s>\n' "${Y[0]}" "${!Y[@]}" "${!Y[*]}"
f() {
    local k
    for k in "${!COMP_WORDS[@]}"; do
        printf 'fn:k=<%s> v=<%s>\n' "$k" "${COMP_WORDS[k]}"
    done
}
COMP_WORDS=() f
"#;
    let out = run_script(script);
    assert!(
        out.status.success(),
        "script failed: status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "s=<()> a=<()> i0=<()> ii=<()> k=<0>\ny0=<(a b)> yk=<0> yks=<0>\nfn:k=<0> v=<()>\n"
    );

    // Non-zero subscript on scalar "()" stays unbound under set -u.
    let out_oob = run_script(r#"set -u; X="()"; echo "${X[1]}""#);
    assert!(!out_oob.status.success());
    assert!(
        String::from_utf8_lossy(&out_oob.stderr).contains("X[1]: unbound variable"),
        "stderr={:?}",
        String::from_utf8_lossy(&out_oob.stderr),
    );

    // Declared empty array still yields empty keys and unbound element 0.
    let out_empty = run_script(r#"set -u; A=(); printf 'keys=<%s>\n' "${!A[@]}""#);
    assert!(out_empty.status.success());
    assert_eq!(String::from_utf8_lossy(&out_empty.stdout), "keys=<>\n");

    let out_empty_idx = run_script(r#"set -u; A=(); echo "${A[0]}""#);
    assert!(!out_empty_idx.status.success());
    assert!(
        String::from_utf8_lossy(&out_empty_idx.stderr).contains("A[0]: unbound variable"),
        "stderr={:?}",
        String::from_utf8_lossy(&out_empty_idx.stderr),
    );
}

#[test]
fn issue4689_inherited_env_scalar_parens_stays_bound_under_nounset() {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .env("COMP_WORDS", "()")
        .args([
            "-c",
            r#"set -u; printf '<%s>|<%s>|<%s>|<%s>\n' "$COMP_WORDS" "${COMP_WORDS[@]}" "${COMP_WORDS[0]}" "${!COMP_WORDS[@]}""#,
        ])
        .output()
        .expect("rubash binary runs");
    assert!(
        out.status.success(),
        "status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "<()>|<()>|<()>|<0>\n");
}

#[test]
fn issue4689_vendored_get_cword_and_comp_get_words_probes_exit_zero() {
    let bc = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ecosuite/bash-completion/upstream/bash_completion");
    if !bc.is_file() {
        return;
    }
    let bc_shell = bc.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
set -u
source "{bc_shell}"
COMP_WORDS=() COMP_CWORD= COMP_LINE= COMP_POINT= _get_cword >/dev/null
r1=$?
COMP_WORDS=() COMP_CWORD= COMP_POINT= COMP_LINE= _comp_get_words cur >/dev/null
r2=$?
printf 'rcs:%s,%s\n' "$r1" "$r2"
"#
    );
    let out = run_script(&script);
    assert!(
        out.status.success(),
        "status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rcs:0,0\n");
}
