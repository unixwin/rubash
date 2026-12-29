//! rubash#2919: unquoted backslash handling destroyed Windows paths.
//!
//! Owner-ruled deviation from GNU bash 5.3.20 (`parse.y:5366
//! read_token_word()`, where every unquoted `\` is an escape): in rubash a
//! backslash before a Windows path-segment byte (ASCII letter, digit, `.`,
//! `_`) is a literal path separator, so unquoted UNC, drive and relative
//! paths survive verbatim. Escapes before shell-meaningful bytes keep GNU
//! semantics. The semantic owner is the `\` arm of
//! `remove_shell_quotes_inner_cursor` (`src/lexer/quotes.rs`).
//!
//! Baseline evidence (script-file probe, LC_ALL=C): before the fix the
//! probe below printed the GNU column (`C:Users`, `\servershare`,
//! `....foo`, `.venvScriptsactivate`, ...), byte-identical to the GNU
//! bash 5.3.20 oracle; after the fix it prints the expected column.

use std::io::Write;
use std::process::Command;

/// Run a script FILE through the built rubash (never `-c`: the repo's
/// probing discipline is script files so no extra quoting layer can
/// rewrite the backslashes under test).
fn rubash_script(_tag: &str, script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash2919_{}_{}.sh", std::process::id(), seq));
    {
        let mut f = std::fs::File::create(&path).expect("create probe");
        f.write_all(script.as_bytes()).expect("write probe");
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
fn unquoted_windows_paths_survive_verbatim() {
    let script = "\
echo C:\\Users
echo C:\\temp\\new
echo \\\\server\\share
echo ..\\..\\foo
echo .\\foo
echo .venv\\Scripts\\activate
printf '%s\\n' ..\\..\\foo
x=..\\..\\foo; echo \"rhs=[$x]\"
P=\\\\server\\share; echo \"uncrhs=[$P]\"
";
    let (stdout, stderr, code) = rubash_script("t", script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
C:\\Users
C:\\temp\\new
\\\\server\\share
..\\..\\foo
.\\foo
.venv\\Scripts\\activate
..\\..\\foo
rhs=[..\\..\\foo]
uncrhs=[\\\\server\\share]
"
    );
}

#[test]
fn shell_meaningful_escapes_keep_gnu_semantics() {
    // `\ ` still joins one word, `\$` still yields a literal dollar,
    // `\\` still yields one backslash, `\*` still suppresses globbing,
    // and quoted forms are untouched by the #2919 rule.
    let script = "\
echo a\\ b
echo a\\$b
echo a\\\\b
echo a\\*
echo \"\\\\server\\share\"
echo '..\\..\\foo'
echo \"C:\\Users\"
";
    let (stdout, stderr, code) = rubash_script("t", script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "\
a b
a$b
a\\b
a*
\\server\\share
..\\..\\foo
C:\\Users
"
    );
}

#[test]
fn accepted_cost_non_path_escape_stays_literal() {
    // The documented cost of the #2919 rule: a backslash before a letter
    // is literal even when the user meant a POSIX escape (`a\b`, `\n`).
    let script = "\
echo a\\b
echo \\n
";
    let (stdout, stderr, code) = rubash_script("t", script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "a\\b\n\\n\n");
}
