//! rubash#4755 (residual of niubash#1330): mid-word backslash escapes in
//! the COMMAND word (`b\uiltin`, `ec\ho`, `l\s`).
//!
//! Owner-ruled rule (b) (verdict probe-4755-midword-verdict-2026-12-18):
//! the command word is looked up LITERALLY first (function -> builtin ->
//! path/PATH, the #2919 contract: a real `foo\bar` path always wins);
//! only when the literal form misses everywhere and the word carries an
//! unquoted DATA_BACKSLASH carrier (a `\` before a path-segment byte,
//! outside any quotes) is the GNU dequoted form looked up once, in the
//! same order. When both forms miss the command is still 127, and the
//! diagnostic names the DEQUOTED form (GNU's spelling). Quoted forms
//! (`'b\uiltin'`, `"ec\ho"`) carry no such carrier and stay literal;
//! argument words are untouched (`echo a\b` keeps printing `a\b`).
//!
//! All probes are script FILES (never `-c`), per the repo probing
//! discipline, so no extra quoting layer can rewrite the backslashes.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn run_script(script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash4755_{}_{}.sh", std::process::id(), seq));
    {
        let mut f = std::fs::File::create(&path).expect("create probe");
        f.write_all(script.as_bytes()).expect("write probe");
    }
    let output = Command::new(BIN)
        .arg(&path)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn run_script_in(
    dir: &Path,
    script: &str,
    extra_env: &[(&str, String)],
) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let path = dir.join(format!("probe4755_{seq}.sh"));
    std::fs::write(&path, script).expect("write probe");
    let mut cmd = Command::new(BIN);
    cmd.arg(&path)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null());
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// Pin 1: escaped builtin names resolve after the literal miss.
#[test]
fn issue4755_escaped_builtin_names_hit() {
    let script = "\
b\\uiltin echo B1
ec\\ho E1
tr\\ue; echo true_rc=$?
f\\alse; echo false_rc=$?
";
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout, "B1\nE1\ntrue_rc=0\nfalse_rc=1\n",
        "stderr: {stderr}"
    );
}

/// Pin 3: an escaped function name resolves after the literal miss.
#[test]
fn issue4755_escaped_function_name_hits() {
    let script = "\
myfn() { echo FNBODY; }
my\\fn
";
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "FNBODY\n", "stderr: {stderr}");
}

/// Pin 6: an escaped word never takes the alias path (GNU: a word with
/// quoting is not alias-expanded); `ec\ho` under `alias ec=...` is the
/// builtin echo, not the alias body.
#[test]
fn issue4755_escaped_word_skips_alias() {
    let script = "\
alias ec='echo ALIASED'
ec\\ho A1
";
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "A1\n", "stderr: {stderr}");
}

/// Pin 7: quoted forms carry no DATA_BACKSLASH carrier and stay literal —
/// both miss with 127, exactly as before the fallback existed.
#[test]
fn issue4755_quoted_forms_stay_literal() {
    let script = "\
'b\\uiltin' echo Q1; echo q1_rc=$?
\"ec\\ho\" Q2; echo q2_rc=$?
";
    let (stdout, stderr, _code) = run_script(script);
    assert_eq!(stdout, "q1_rc=127\nq2_rc=127\n", "stderr: {stderr}");
    // The diagnostic wording for a backslash-bearing name is the
    // path-miss form in this codebase; what the pin guards is that the
    // name in it stays the LITERAL quoted spelling (never dequoted).
    assert!(
        stderr.contains("b\\uiltin:"),
        "single-quoted name must be reported literally, stderr: {stderr}"
    );
    assert!(
        stderr.contains("ec\\ho:"),
        "double-quoted name must be reported literally, stderr: {stderr}"
    );
}

/// Pin 8: both forms missing is still 127, and the diagnostic names the
/// DEQUOTED form (the GNU spelling), not the literal one.
#[test]
fn issue4755_both_missing_127_names_dequoted() {
    let script = "\
zz\\qq arg; echo miss_rc=$?
";
    let (stdout, stderr, _code) = run_script(script);
    assert_eq!(stdout, "miss_rc=127\n", "stderr: {stderr}");
    assert!(
        stderr.contains("zzqq: command not found"),
        "diagnostic must name the dequoted form, stderr: {stderr}"
    );
    assert!(
        !stderr.contains("zz\\qq: command not found"),
        "diagnostic must not name the literal form, stderr: {stderr}"
    );
}

/// Pin 9: argument words are outside #4755 — `echo a\b` keeps the #2919
/// literal rendering.
#[test]
fn issue4755_argument_word_unaffected() {
    let (stdout, stderr, code) = run_script("echo a\\b\n");
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "a\\b\n");
}

/// Extra (verdict condition 2): the fallback also covers the command
/// word behind the `command` / `builtin` prefixes.
#[test]
fn issue4755_fallback_behind_command_and_builtin_prefixes() {
    let script = "\
command ec\\ho W1
builtin ec\\ho W2
";
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "W1\nW2\n", "stderr: {stderr}");
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-4755-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Plant a runnable copy of the rubash binary under `path` (extension
/// included by the caller on Windows), so a PATH / path lookup that
/// reaches it can be told apart from any builtin by its `-c` behaviour.
fn plant_rubash_copy(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("plant parent");
    }
    std::fs::copy(BIN, path).expect("plant rubash copy");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("plant mode");
    }
}

/// `C:\x\y` -> `/c/x/y` on Windows (the shell form rubash presents PATH
/// in); the native path elsewhere.
fn shell_form_of(path: &Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) {
        let bytes = text.as_bytes();
        if bytes.len() >= 3 && bytes[1] == b':' {
            return format!(
                "/{}{}",
                (bytes[0] as char).to_ascii_lowercase(),
                text[2..].replace('\\', "/")
            );
        }
    }
    text
}

/// Pin 2: an escaped external name resolves through PATH after the
/// literal miss, and the found program's exit status passes through.
#[test]
fn issue4755_escaped_external_name_hits_path_and_passes_rc() {
    let dir = scratch("path");
    let bin_dir = dir.join("bin");
    let fake_name = if cfg!(windows) { "ls.exe" } else { "ls" };
    plant_rubash_copy(&bin_dir.join(fake_name));
    let script = "\
PATH=$FIXBIN:$PATH
l\\s -c 'echo FAKELS'; echo rc1=$?
l\\s -c 'exit 2'; echo rc2=$?
";
    let (stdout, stderr, code) =
        run_script_in(&dir, script, &[("FIXBIN", shell_form_of(&bin_dir))]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "FAKELS\nrc1=0\nrc2=2\n", "stderr: {stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pin 4 (the #2919 anti-pin): when the literal form DOES resolve — here
/// `ec\ho` is a real path to a planted program — the literal path wins
/// and the dequoted builtin (`echo`) must not steal the command. The
/// planted program is a rubash copy, so a path win answers `-c` like a
/// shell (`PATHBODY`), while an echo steal would print the `-c` words.
#[test]
fn issue4755_literal_path_wins_over_dequoted_builtin() {
    let dir = scratch("pathpriority");
    if cfg!(windows) {
        plant_rubash_copy(&dir.join("ec").join("ho.exe"));
    } else {
        // On unix a backslash is a filename byte: the literal command
        // name is one file named `ec\ho` in the current directory.
        plant_rubash_copy(&dir.join("ec\\ho"));
    }
    let script = "\
PATH=.:$PATH
ec\\ho -c 'echo PATHBODY'; echo rc=$?
";
    let (stdout, stderr, code) = run_script_in(&dir, script, &[]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "PATHBODY\nrc=0\n", "stderr: {stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// rubash#5175: the #4755 fallback belongs to the raw command word. A
/// backslash produced by parameter expansion remains data in an assignment
/// value or an expanded command name, so it must not be dequoted during
/// dispatch (GNU parse.y:5366-5398 read_token_word).
#[test]
fn issue5175_expanded_backslashes_remain_data() {
    let script = "\
x='a\\Mic \\\\srv\\d'
a[0]=$x;   echo \"a=${a[0]}\"
a[1]=\"$x\"; echo \"a1=${a[1]}\"
declare -A m; m[k]=$x; echo \"m=${m[k]}\"
c='ec\\ho'
$c hi; echo rc1=$?
\"$c\" hi; echo rc2=$?
";
    let (stdout, stderr, _code) = run_script(script);
    assert_eq!(
        stdout,
        "a=a\\Mic \\\\srv\\d\na1=a\\Mic \\\\srv\\d\nm=a\\Mic \\\\srv\\d\nrc1=127\nrc2=127\n",
        "stderr: {stderr}"
    );
}

/// rubash#5176: every pipeline element uses the same command-word quote
/// removal as a standalone command (GNU execute_cmd.c:2620 and
/// parse.y:5366-5398). This covers the leading, mid-word, builtin-wrapper,
/// and external-name forms.
#[test]
fn issue5176_escaped_command_words_work_in_pipelines() {
    let script = "\
echo h | \\cat
\\echo h | cat; echo rc1=$?
x=$(\\builtin echo h | cat); echo \"x=[$x]\"
printf 'b\\na\\n' | \\sort
echo h | c\\at
";
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "h\nh\nrc1=0\nx=[h]\na\nb\nh\n", "stderr: {stderr}");
    assert!(stderr.is_empty(), "stderr: {stderr}");
}
