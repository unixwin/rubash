//! Backslashes inside `$( )` and backquotes in an unquoted here-document
//! body belong to the substitution's own source (subst.c expand_word_internal,
//! backquote case and de_backslash). Expected output is GNU bash 5.3.20's.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("HOME", "/home/x")
        .args(["-c", script])
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "{script}"
    );
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[test]
fn backquote_quoted_runs() {
    check(
        r##"cat <<E
`printf %s '\'`|`printf %s '\\'`|`printf %s '\\\'`|`printf %s '\\\\'`
`printf %s '\\\\x'`|`echo '\\x'`|`printf %s '\$'`|`printf %s '\\$'`|`printf %s "\$HOME"`|`printf %s '\"'`
E
"##,
        r##"\|\|\\|\\
\\x|\x|$|\$|/home/x|\"
"##,
    );
}

#[test]
fn comsub_quoted_runs() {
    check(
        r##"cat <<E
$(printf %s '\')|$(printf %s '\\')|$(printf %s '\\\')|$(printf %s '\\\\')
$(printf %s '\$')|$(printf %s '\\$')|$(printf %s "\$HOME")|$(printf %s '\"')|$(printf %s '\`')
E
"##,
        r##"\|\\|\\\|\\\\
\$|\\$|$HOME|\"|\`
"##,
    );
}

#[test]
fn backquote_inside_param_default() {
    check(
        r##"cat <<E
${u:-`printf %s '\\\\y'`} ${u:-$(printf %s '\\z')} ${u:-"`printf %s '\\\\q'`"}
E
"##,
        r##"\\y \\z \\q
"##,
    );
}

#[test]
fn arithmetic_and_backquote() {
    check(
        r##"cat <<E
$((`echo 1`+1)) `printf %s '\\\\a'` \`lit\` \\ \$HOME
E
"##,
        r##"2 \\a `lit` \ $HOME
"##,
    );
}

#[test]
fn heredoc_in_backquote() {
    check(
        r##"v=`cat <<E
\`printf %s '\\\\\\\\y'\`
E
`; printf '%s\n' "$v"
"##,
        r##"\\y
"##,
    );
}

#[test]
fn continuation_inside_substitution() {
    check(
        r##"cat <<E
$(printf %s 'a\
b') `printf %s 'c\
d'`
E
"##,
        r##"ab cd
"##,
    );
}
