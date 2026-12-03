//! rubash#4284: a compound-assignment token error is a READ-time DISCARD.
//!
//! GNU anchor (bash 5.3, vendored parse.y): parse_compound_assignment's
//! token loop (parse.y:7140-7158) hands the first non-WORD token of the
//! list to yyerror; report_syntax_error names it at `line_number` — the
//! physical line the TOKEN was read on — and print_offending_line echoes
//! that one physical input line (parse.y:6814-6869). reset_parser frees
//! the rest of that line (parse.y:3515-3521, "resynchronize to the next
//! newline"), and the loop then runs set_exit_status (EXECUTION_FAILURE)
//! and jump_to_top_level (DISCARD) — FORCE_EOF in a non-interactive posix
//! shell (parse.y:7167-7179). The whole reader unit being parsed is
//! abandoned (same-line commands and an enclosing function/`if`/`{ }`
//! included) and reading resumes on the NEXT physical line as fresh input.
//!
//! The rubash defects: a list whose quote carried the operator onto a
//! later line reported and echoed the list's FIRST line (the unclosed-shape
//! scan skipped newlines inside single quotes) and then aborted the whole
//! script as an EOF verdict; complete inputs reported at execution time,
//! echoed the whole multi-line list, ran the unit's other commands and
//! never reported at all inside an uncalled function.
//!
//! Every expected byte below is GNU bash 5.3.20 (WSL /usr/local/bin/bash),
//! captured from the same script files run by bare name.

use std::process::Command;

fn run_files(files: &[(&str, &str)]) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4284-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    for (name, text) in files {
        std::fs::write(dir.join(name), text).expect("write script file");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(files[0].0)
        .current_dir(&dir)
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn assert_gnu(files: &[(&str, &str)], stdout: &str, stderr: &str, code: i32) {
    let (got_out, got_err, got_code) = run_files(files);
    let label = files[0].1;
    assert_eq!(got_out, stdout, "stdout for {label:?}");
    assert_eq!(got_err, stderr, "stderr for {label:?}");
    assert_eq!(
        got_code,
        Some(code),
        "status for {label:?}\nstderr: {got_err}"
    );
}

fn assert_script(script: &str, stdout: &str, stderr: &str, code: i32) {
    assert_gnu(&[("case.sh", script)], stdout, stderr, code);
}

/// The issue's reproducer: the quote opened in `'c)` carries the `<`
/// onto line 2; GNU names and echoes line 2, discards it and runs on.
#[test]
fn issue_reproducer_reports_token_line_and_resumes() {
    let report = r#"case.sh: line 2: syntax error near unexpected token `<'
case.sh: line 2: `printf '<%s>\n' "${f[0]}"'
"#;
    assert_script(
        "f=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "",
        report,
        1,
    );
    assert_script(
        "f=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\necho next $?\necho done\n",
        "next 1\ndone\n",
        report,
        0,
    );
}

/// A newline inside the list (or a quoted one) puts the operator on a
/// later physical line: only THAT line is echoed, trailing same-line text
/// included, and the rest of that line never runs.
#[test]
fn multi_line_list_echoes_only_the_offending_physical_line() {
    assert_script(
        "g=(one\ntwo\nthree ; four)\necho next $?\ndeclare -p g\n",
        "next 1\n",
        "case.sh: line 3: syntax error near unexpected token `;'\n\
         case.sh: line 3: `three ; four)'\n\
         case.sh: line 5: declare: g: not found\n",
        1,
    );
    assert_script(
        "h=('x\ny' 'z\nw' | bad)\necho next $?\ndeclare -p h\n",
        "next 1\n",
        "case.sh: line 3: syntax error near unexpected token `|'\n\
         case.sh: line 3: `w' | bad)'\n\
         case.sh: line 5: declare: h: not found\n",
        1,
    );
    assert_script(
        "g=(one\ntwo ; four) ; echo same-line\necho next $?\n",
        "next 1\n",
        "case.sh: line 2: syntax error near unexpected token `;'\n\
         case.sh: line 2: `two ; four) ; echo same-line'\n",
        0,
    );
    assert_script(
        "f=(a\n# comment ; with ) stuff\nb > c)\necho next $?\n",
        "next 1\n",
        "case.sh: line 3: syntax error near unexpected token `>'\n\
         case.sh: line 3: `b > c)'\n",
        0,
    );
    // A `\<newline>` continuation inside the list is still a physical
    // line for GNU's counter and echo.
    assert_script(
        "f=(a \\\nb ; c)\necho next $?\n",
        "next 1\n",
        "case.sh: line 2: syntax error near unexpected token `;'\n\
         case.sh: line 2: `b ; c)'\n",
        0,
    );
}

/// The whole reader unit is abandoned: commands parsed into it from the
/// same line never run; the single-line control stays as before.
#[test]
fn same_line_unit_mates_are_discarded() {
    assert_script(
        "echo before; f=(a < b); echo after\necho next $?\n",
        "next 1\n",
        "case.sh: line 1: syntax error near unexpected token `<'\n\
         case.sh: line 1: `echo before; f=(a < b); echo after'\n",
        0,
    );
    assert_script(
        "f=(a < b)\necho next $?\n",
        "next 1\n",
        "case.sh: line 1: syntax error near unexpected token `<'\n\
         case.sh: line 1: `f=(a < b)'\n",
        0,
    );
}

/// An enclosing function definition, `{ }` group or `if` carrying the
/// list is never defined/executed: the reader resumes on the next line,
/// where the stranded body lines parse on their own and the orphaned
/// closer is a (fatal) syntax error.
#[test]
fn enclosing_compound_is_discarded_and_stranded_lines_parse_fresh() {
    assert_script(
        "fn() {\n  f=(a < b)\n  echo in-fn\n}\necho next $?\n",
        "in-fn\n",
        "case.sh: line 2: syntax error near unexpected token `<'\n\
         case.sh: line 2: `  f=(a < b)'\n\
         case.sh: line 4: syntax error near unexpected token `}'\n\
         case.sh: line 4: `}'\n",
        2,
    );
    assert_script(
        "{\necho in-group\nf=(a\nb ; c)\necho still\n}\necho next $?\n",
        "still\n",
        "case.sh: line 4: syntax error near unexpected token `;'\n\
         case.sh: line 4: `b ; c)'\n\
         case.sh: line 6: syntax error near unexpected token `}'\n\
         case.sh: line 6: `}'\n",
        2,
    );
    assert_script(
        "if true; then\n  f=('a\nb' | c)\n  echo in-if\nfi\necho next $?\n",
        "in-if\n",
        "case.sh: line 3: syntax error near unexpected token `|'\n\
         case.sh: line 3: `b' | c)'\n\
         case.sh: line 5: syntax error near unexpected token `fi'\n\
         case.sh: line 5: `fi'\n",
        2,
    );
}

/// A quote opened in the discarded remainder of the offending line is
/// never read: the text-level "unclosed to EOF" view must not swallow
/// the following lines — whether the list stayed open or closed.
#[test]
fn quote_in_discarded_remainder_does_not_swallow_later_lines() {
    assert_script(
        "f=('a\nb\nc' > x 'd\necho e\necho next $?\n",
        "e\nnext 0\n",
        "case.sh: line 3: syntax error near unexpected token `>'\n\
         case.sh: line 3: `c' > x 'd'\n",
        0,
    );
    assert_script(
        "x=1\nf=('a'\"b\"'c) ; echo semi\nprintf '<%s>\\n' \"${f[0]}\" ; echo tail\necho next $? x=$x\n",
        "next 1 x=1\n",
        r#"case.sh: line 3: syntax error near unexpected token `<'
case.sh: line 3: `printf '<%s>\n' "${f[0]}" ; echo tail'
"#,
        0,
    );
    assert_script(
        "echo one\nf=(a < b) 'x\necho two\n",
        "one\ntwo\n",
        "case.sh: line 2: syntax error near unexpected token `<'\n\
         case.sh: line 2: `f=(a < b) 'x'\n",
        0,
    );
}

/// Live errexit: parser_error exits 2 before the offending-line echo
/// (error.c:324-327), at the token's line.
#[test]
fn errexit_exits_2_at_token_line_without_echo() {
    assert_script(
        "set -e\nf=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\necho next $?\n",
        "",
        "case.sh: line 3: syntax error near unexpected token `<'\n",
        2,
    );
}

/// Non-interactive posix mode jumps FORCE_EOF (parse.y:7172-7173): the
/// reader stops with status 1, in the cross-line and the complete shape.
#[test]
fn posix_mode_force_eof_stops_reading() {
    assert_script(
        "set -o posix\nf=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\necho next $?\n",
        "",
        r#"case.sh: line 3: syntax error near unexpected token `<'
case.sh: line 3: `printf '<%s>\n' "${f[0]}"'
"#,
        1,
    );
    assert_script(
        "set -o posix\nf=(a < b)\necho next $?\n",
        "",
        "case.sh: line 2: syntax error near unexpected token `<'\n\
         case.sh: line 2: `f=(a < b)'\n",
        1,
    );
}

/// eval: parse_and_execute's DISCARD arm (evalstring.c:423-445)
/// `continue`s its read loop on the string's next line.
#[test]
fn eval_resumes_on_the_next_string_line() {
    assert_script(
        r#"eval "f=('a'\"b\"'c)
printf '<%s>\n' \"\${f[0]}\"
echo inner \$?"
echo next $?
"#,
        "inner 1\nnext 0\n",
        r#"case.sh: eval: line 2: syntax error near unexpected token `<'
case.sh: eval: line 2: `printf '<%s>\n' "${f[0]}"'
"#,
        0,
    );
    // Complete lines BEFORE the failing unit run; the unit's own first
    // line is not re-run as a "complete" prefix.
    assert_script(
        "eval 'echo pre\nv=(a\n(echo'\necho next $?\n",
        "pre\nnext 1\n",
        "case.sh: eval: line 3: syntax error near unexpected token `('\n\
         case.sh: eval: line 3: `(echo'\n",
        0,
    );
    assert_script(
        "eval '{\necho in-group\nf=(a\nb ; c)\necho still\n}\necho after'\necho next $?\n",
        "still\nnext 2\n",
        "case.sh: eval: line 4: syntax error near unexpected token `;'\n\
         case.sh: eval: line 4: `b ; c)'\n\
         case.sh: eval: line 6: syntax error near unexpected token `}'\n\
         case.sh: eval: line 6: `}'\n",
        0,
    );
}

/// source: the sourced file's reader resumes on its next line.
#[test]
fn source_resumes_on_the_next_file_line() {
    assert_gnu(
        &[
            ("case.sh", "source ./n.sub\necho next $?\n"),
            (
                "n.sub",
                "f=('a'\"b\"'c)\nprintf '<%s>\\n' \"${f[0]}\"\necho in-sub $?\n",
            ),
        ],
        "in-sub 1\nnext 0\n",
        r#"./n.sub: line 2: syntax error near unexpected token `<'
./n.sub: line 2: `printf '<%s>\n' "${f[0]}"'
"#,
        0,
    );
    assert_gnu(
        &[
            ("case.sh", "source ./p2.sub\necho next $?\n"),
            (
                "p2.sub",
                "{\necho in-group\nf=(a\nb ; c)\necho still\n}\necho after-group $?\n",
            ),
        ],
        "still\nnext 2\n",
        "./p2.sub: line 4: syntax error near unexpected token `;'\n\
         ./p2.sub: line 4: `b ; c)'\n\
         ./p2.sub: line 6: syntax error near unexpected token `}'\n\
         ./p2.sub: line 6: `}'\n",
        0,
    );
}

/// The comsub-body dangling-redirect scan shares the physical line
/// counter: a single-quoted newline before the operator moves the line.
#[test]
fn comsub_dangling_redirect_after_quoted_newline_reports_its_line() {
    assert_script(
        "echo $(echo 'a\nb' >\n",
        "",
        "case.sh: line 2: syntax error near unexpected token `newline' while looking for matching `)'\n\
         case.sh: line 2: `b' >'\n",
        2,
    );
}
