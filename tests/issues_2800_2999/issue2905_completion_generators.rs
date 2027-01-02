//! Completion regressions reduced from the bash-completion 2.18.0 battery.
use rubash::{executor::Executor, lexer::tokenize, parser::parse};
use std::process::Command;

fn execute(shell: &mut Executor, source: &str) {
    shell.execute_ast(&parse(&tokenize(source))).unwrap();
}

#[test]
fn loader_retries_on_the_same_tab_and_discards_stale_reply() {
    let mut shell = Executor::new();
    execute(
        &mut shell,
        r#"load() { COMPREPLY=(stale); complete -F real "$1"; return 124; }
           real() { COMPREPLY=("$1:$2:$COMP_CWORD"); }
           complete -D -F load"#,
    );
    let line = r"\sample -";
    assert_eq!(shell.complete_line(line, line.len()), [r"\sample:-:1"]);
}

#[test]
fn unchanged_registration_is_not_retried() {
    // GNU pcomplete.c:1504 skips the unchanged spec. With found reset
    // at :1577, bashline.c:1801 leaves filename completion available.
    let dir = std::env::temp_dir().join(format!("rubash-retry-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut shell = Executor::new();
    shell.set_env("PWD", dir.to_str().unwrap());
    execute(
        &mut shell,
        r#"count=0
           once() { ((count++)); COMPREPLY=(stale); return 124; }
           observe() { COMPREPLY=("$count"); }
           complete -F once sample
           complete -F observe check"#,
    );
    assert!(shell.complete_line("sample ", 7).is_empty());
    assert_eq!(shell.complete_line("check ", 6), ["1"]);

    let file = dir.join("fixture");
    std::fs::write(&file, b"").unwrap();
    assert_eq!(shell.complete_line("sample ", 7), ["fixture"]);
    assert_eq!(shell.complete_line("check ", 6), ["2"]);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn hostcomplete_updates_both_word_splitting_and_the_shell_variable() {
    let mut shell = Executor::new();
    execute(
        &mut shell,
        r#"COMP_WORDBREAKS=' @:@'
           shopt -u hostcomplete
           words() { COMPREPLY=("${COMP_WORDS[1]}|$COMP_WORDBREAKS"); }
           complete -F words f"#,
    );
    assert_eq!(shell.complete_line("f u@h", 5), ["u@h| :"]);
    execute(&mut shell, "shopt -s hostcomplete");
    assert_eq!(shell.complete_line("f u@h", 5), ["u|@ :"]);
}

fn run(source: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", source])
        .env_remove("BASH_ENV")
        .env_remove("GLOBIGNORE")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn expanded_extglob_next_to_escaped_spaces() {
    let script = r#"p='!(-*|*[ Y]*)'
        [[ 'cc -Y x' == *\ -${p}Y\ * ]] && echo match
        [[ 'cc -Y x' != *\ -"${p}"Y\ * ]] && echo literal"#;
    assert_eq!(run(script), "match\nliteral\n");
}

#[cfg(unix)]
#[test]
fn redirected_list_keeps_the_pipeline_and_fd_order() {
    let script = r#"{ echo first || echo second; } 2>/dev/null | cat
        { false || echo fallback >&2; } 2>&1 | cat
        __missing_completion_tool__ 2>&1 >/dev/null | grep -q __missing_completion_tool__ && echo diagnostic"#;
    assert_eq!(run(script), "first\nfallback\ndiagnostic\n");
}

#[cfg(unix)]
#[test]
fn null_ifs_preserves_members_for_individual_globbing() {
    let script = r#"IFS=
        paths=('two words' '' '/dev/nul[l]')
        expanded=(${paths[@]})
        printf '<%s>\n' "${expanded[@]}""#;
    assert_eq!(run(script), "<two words>\n</dev/null>\n");
}

#[cfg(target_os = "linux")]
#[test]
fn bare_parent_directory_is_an_explicit_filename_prefix() {
    assert_eq!(run("compgen -d -- .. | grep -Fx .."), "..\n");
}
