//! Issue rubash#4677 regression: builtins that walk multiple operands and
//! interleave stderr diagnostics with stdout listings (`alias`, `hash -t`,
//! `shopt`, `shopt -o`) must flush pending diagnostics before each stdout
//! write and route through `OrderedOutputLog` so merged streams (`2>&1`,
//! `$(... 2>&1)`) preserve GNU's operand-order interleaving instead of
//! emitting all stdout before all stderr.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_script(script: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes())
        .expect("write script");
    let output = child.wait_with_output().expect("wait for rubash");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4677_alias_merged_stream_preserves_operand_order() {
    let script = "\
shopt -s expand_aliases
alias e='echo inside redefine'
out=$(alias a e 2>&1)
rc=$?
printf 'RC=%d\\n%s\\n' \"$rc\" \"$out\"
";
    let (code, stdout, stderr) = run_script(script);
    assert_eq!(code, Some(0), "stdout={stdout:?} stderr={stderr:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "unexpected output: {stdout:?}");
    assert_eq!(lines[0], "RC=1");
    assert!(
        lines[1].ends_with("alias: a: not found"),
        "expected not-found diagnostic before alias definition, got {lines:?}"
    );
    assert_eq!(lines[2], "alias e='echo inside redefine'");

    // Alternating multiple operands (`a e b e`) must interleave in exact order.
    let multi = "\
shopt -s expand_aliases
alias e='echo x'
alias a e b e 2>&1
";
    let (code, stdout, _stderr) = run_script(multi);
    assert_eq!(code, Some(1));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "unexpected alternating output: {lines:?}");
    assert!(lines[0].ends_with("alias: a: not found"));
    assert_eq!(lines[1], "alias e='echo x'");
    assert!(lines[2].ends_with("alias: b: not found"));
    assert_eq!(lines[3], "alias e='echo x'");
}

#[test]
fn issue4677_shopt_merged_stream_preserves_operand_order() {
    let script = "\
out1=$(shopt -p nope extglob 2>&1)
rc1=$?
out2=$(shopt -o -p nope errexit 2>&1)
rc2=$?
printf 'RC1=%d\\n%s\\n---\\nRC2=%d\\n%s\\n' \"$rc1\" \"$out1\" \"$rc2\" \"$out2\"
";
    let (code, stdout, stderr) = run_script(script);
    assert_eq!(code, Some(0), "stdout={stdout:?} stderr={stderr:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 7, "unexpected output: {lines:?}");
    assert_eq!(lines[0], "RC1=1");
    assert!(
        lines[1].ends_with("shopt: nope: invalid shell option name"),
        "expected shopt error first, got {lines:?}"
    );
    assert_eq!(lines[2], "shopt -u extglob");
    assert_eq!(lines[3], "---");
    assert_eq!(lines[4], "RC2=1");
    assert!(
        lines[5].ends_with("shopt: nope: invalid option name"),
        "expected shopt -o error first, got {lines:?}"
    );
    assert_eq!(lines[6], "set +o errexit");
}

#[test]
fn issue4677_hash_translate_merged_stream_preserves_operand_order() {
    let script = "\
hash -p /bin/echo myecho
out=$(hash -t nope myecho 2>&1)
rc=$?
printf 'RC=%d\\n%s\\n' \"$rc\" \"$out\"
";
    let (code, stdout, stderr) = run_script(script);
    assert_eq!(code, Some(0), "stdout={stdout:?} stderr={stderr:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "unexpected output: {lines:?}");
    assert_eq!(lines[0], "RC=1");
    assert!(
        lines[1].ends_with("hash: nope: not found"),
        "expected hash not-found error before translated path, got {lines:?}"
    );
    assert!(
        lines[2].starts_with("myecho\t"),
        "expected translated entry second, got {lines:?}"
    );
}

#[test]
fn issue4677_complete_print_interleaves_missing_and_known_names() {
    let (status, stdout, stderr) =
        run_script("complete -W 'fast slow' good\ncomplete -p absent good missing good 2>&1\n");
    assert_eq!(status, Some(1));
    assert!(stderr.is_empty(), "{stderr:?}");
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{stdout:?}");
    assert!(lines[0].ends_with("complete: absent: no completion specification"));
    assert_eq!(lines[1], "complete -W 'fast slow' good");
    assert!(lines[2].ends_with("complete: missing: no completion specification"));
    assert_eq!(lines[3], lines[1]);
}

#[test]
fn issue4677_compopt_preserves_operand_order_inside_command_substitution() {
    let (status, stdout, stderr) = run_script(
        "complete -o filenames -W 'fast slow' good\n\
         output=$(compopt good absent good 2>&1)\n\
         rc=$?; printf '%s\\n' \"$output\"; exit \"$rc\"\n",
    );
    assert_eq!(status, Some(1));
    assert!(stderr.is_empty(), "{stderr:?}");
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout:?}");
    assert!(lines[0].starts_with("compopt ") && lines[0].ends_with(" good"));
    assert!(lines[1].ends_with("compopt: absent: no completion specification"));
    assert_eq!(lines[2], lines[0]);
}

#[test]
fn issue4677_complete_keeps_separate_output_channels() {
    let (status, stdout, stderr) =
        run_script("complete -W 'fast slow' good\ncomplete -p absent good\n");
    assert_eq!(status, Some(1));
    assert_eq!(stdout, "complete -W 'fast slow' good\n");
    assert!(stderr.ends_with("complete: absent: no completion specification\n"));
}

// Like run-comsub2, merge the descriptors in the parent. No redirect on
// the builtin itself should be needed to preserve the order of its writes.
fn merged_bytes(script: &str) -> Vec<u8> {
    use std::io::Read;

    let (mut reader, writer) = std::io::pipe().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script, "bash"])
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .spawn()
        .unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert!(child.wait().unwrap().success());
    bytes
}

#[test]
fn issue4677_alias_parent_merged_bytes() {
    assert_eq!(
        merged_bytes("alias e='echo inside redefine'\nalias a e\necho \"rc=$?\""),
        b"bash: line 2: alias: a: not found\nalias e='echo inside redefine'\nrc=1\n"
    );
}

#[test]
fn issue4677_completion_queries_interleave_diagnostics_and_listings() {
    for (query, name, listing) in [
        ("complete -p", "complete", "complete -W 'foo' hello"),
        (
            "compopt",
            "compopt",
            "compopt +o bashdefault +o default +o dirnames +o filenames +o fullquote +o noquote +o nosort +o nospace +o plusdirs hello",
        ),
    ] {
        // A final successful lookup must not clear the earlier failures.
        let script =
            format!("complete -W foo hello\n{query} missing hello absent hello\necho \"rc=$?\"");
        let expected = format!(
            "bash: line 2: {name}: missing: no completion specification\n\
             {listing}\n\
             bash: line 2: {name}: absent: no completion specification\n\
             {listing}\nrc=1\n"
        );
        assert_eq!(merged_bytes(&script), expected.as_bytes(), "{query}");
    }
}
