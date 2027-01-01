use std::env;
use std::fs;
// Only the cfg(not(windows)) ash-named probe below spawns a raw Command.
#[cfg(not(windows))]
use std::process::Command;

#[test]
fn posix_parameter_word_can_contain_single_quoted_closing_brace() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "set -o posix; (echo 1 $",
            "{IFS+'}'z}) 2>&- || echo failed",
        ))
        .output()
        .expect("run POSIX parameter brace probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1 }z\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn posix_dq_parameter_word_single_quotes_are_literal() {
    // GNU 5.3.0 parse.y:4032-4035 parse_matched_pair (Austin Group Interp
    // 221 "big hammer"): inside a double-quoted ${...} a single quote is
    // skipped as non-special unless the dolbrace state is DOLBRACE_QUOTE
    // or DOLBRACE_QUOTE2 (the %#/^,/ pattern ops). For ${IFS+'}'z} the
    // `+` puts the state at DOLBRACE_OP/WORD, so the `'` never protects
    // the `}` and the FIRST `}` closes the expansion: word `'` plus
    // trailing text `'z}` -> `2 ''z}`. Probed against WSL GNU Bash 5.3.0
    // in script-file and -c forms (both print `2 ''z}`); bash 5.2.21
    // printed `2 '}'z`, which is where the previous expectation came
    // from. Rubash matches 5.3.0 byte-for-byte.
    let output = crate::rubash_command()
        .arg("-c")
        .arg("set -o posix; (echo 2 \"${IFS+'}'z}\")")
        .output()
        .expect("run quoted POSIX parameter brace probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2 ''z}\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}
#[test]
fn quoted_native_wildcards_and_special_arguments_survive_argv_boundary() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"printf '<%s>\n' "a*b" "q?x" "/CN=test" --send-only"#)
        .output()
        .expect("run native argv literal probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<a*b>\n<q?x>\n</CN=test>\n<--send-only>\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[cfg(windows)]
#[test]
fn rubash_to_powershell_preserves_native_argument_literals() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"pwsh -NoProfile -Command 'Write-Output (Get-Variable args -ValueOnly)' -- "a*b" "q?x" "/CN=test" --send-only"#,
        )
        .output()
        .expect("run Rubash to PowerShell argv probe");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "a*b\r\nq?x\r\n/CN=test\r\n--send-only\r\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn quoted_positional_at_keeps_suffix_expansion_unquoted() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"set -- a ""; space=" "; printf '<%s>\n' "$@"$space"#)
        .output()
        .expect("run quoted positional suffix probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a>\n<>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn unquoted_parameter_expansion_splits_on_custom_ifs_empty_fields() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"IFS=":"; x=":a:"; set x $x; shift; printf "[%s](%s)(%s)\n" "$#" "$1" "$2"; IFS=" "; x="  "; set x $x; shift; printf "[%s]\n" "$#""#)
        .output()
        .expect("run custom IFS field-splitting probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "[2]()(a)\n[0]\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn escaped_brace_expansion_preserves_literal_suffix() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"echo {x,y,\{a,b,c}}"#)
        .output()
        .expect("run escaped brace expansion");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "x} y} {a} b} c}\n",);
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn quoted_parameter_assignment_preserves_escaped_space_for_equals() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/parameter_assignment_escaped_space.sh"
    );
    let output = crate::rubash_command()
        .arg(script)
        .output()
        .expect("run parameter assignment escape probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<a\\ b> <x> <a\\ b> \n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn quoted_parameter_pattern_braces_match_bash() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"x=foo*bar; printf '%s\n' "${x##"}"}"; printf '%s\n' "${x##'}'}""#)
        .output()
        .expect("run quoted parameter pattern probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "foo*bar\nfoo*bar\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn heredoc_parameter_error_writes_to_stderr_and_continues() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("M=AAA; cat <<EOF; echo Y\n${D?$M}\nEOF")
        .output()
        .expect("run heredoc parameter error probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Y\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("D: AAA"), "stderr was {stderr:?}");
}

#[test]
fn malformed_script_preserves_valid_prefix_before_status_two() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/malformed_parameter_prefix.sh"
    );
    let output = crate::rubash_command()
        .arg(script)
        .output()
        .expect("run multiline malformed expansion fixture");

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "a\nb\na b\n");
    // GNU parse_matched_pair: `line 5: unexpected EOF while looking for
    // matching `}'`.
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("unexpected EOF while looking for matching `}'"));
}

#[test]
fn nested_parameter_pattern_removal_keeps_argument_boundaries() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r##"v=a
echo "${v#?}"
echo "${v%"${v#?}"}"
v=ab
echo "${v#?}"
echo "${v%"${v#?}"}"
"##,
        )
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "\na\nb\na\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn parameter_replacement_consumes_quoted_backslashes_like_bash() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"value=x; printf '<%s>|<%s>\n' "${value//x/\n}" "${value//x/\\n}""#)
        .output()
        .expect("run parameter replacement escape probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<n>|<\\n>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn parameter_replacement_keeps_escaped_command_substitution_literal() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"v=abc; printf '<%s>\n' "${v//a/\$(printf X)}""#)
        .output()
        .expect("run escaped replacement command substitution probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<$(printf X)bc>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn nested_parameter_subscript_rejects_recursive_indirection_without_stack_overflow() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("a=(zero one); i=1; printf '<%s>\\n' \"${a[${i}]}\"; y=${a[${${i}}]}")
        .output()
        .expect("run nested parameter recursion probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<one>\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("bad substitution"));
}

#[test]
fn printf_integer_conversion_keeps_valid_prefix_before_invalid_suffix() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            "printf '%d:%d:%d\\n' '1.2' '08' '10#12'; status=$?; printf 'status=%s\\n' \"$status\"",
        )
        .output()
        .expect("run printf integer prefix probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1:0:10\nstatus=1\n"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().count(), 3, "stderr: {stderr}");
    assert!(stderr.contains("1.2: invalid number"));
    assert!(stderr.contains("08: invalid octal number"));
    assert!(stderr.contains("10#12: invalid number"));
}

#[test]
fn printf_b_emits_octals_as_raw_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("printf '%b|%b|%b' '\\400' '\\777' '\\377'")
        .output()
        .expect("run printf raw octal probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"\0|\xff|\xff");
    assert!(output.stderr.is_empty());
}

#[test]
fn scalar_command_substitution_round_trips_c0_1d_byte() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("x=$(printf '\\035'); printf '%s' \"$x\" | od -An -tx1")
        .output()
        .expect("run scalar C0 assignment probe");

    assert!(output.status.success(), "stderr: {:?}", output.stderr);
    assert_eq!(output.stdout, b" 1d\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn printf_q_uses_ansi_c_quotes_for_control_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("printf '<%q>\\n' $'a\\x01b'")
        .output()
        .expect("run printf control quoting probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<$'a\\001b'>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn command_substitution_preserves_printf_raw_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=\"$(printf '\\377')\"; printf '%s' \"$value\"")
        .output()
        .expect("run command substitution raw byte probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"\xff");
    assert!(output.stderr.is_empty());
}

#[test]
fn timed_command_substitution_preserves_printf_raw_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=\"$(time printf '\\377')\"; printf '%s' \"$value\"")
        .output()
        .expect("run timed substitution raw byte probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"\xff");
}

#[test]
fn command_substitution_pipeline_preserves_printf_raw_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=\"$(printf '\\377' | tr x y)\"; printf '%s' \"$value\"")
        .output()
        .expect("run pipeline raw byte probe");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"\xff");
    assert!(output.stderr.is_empty());
}

#[test]
fn command_substitution_pipeline_applies_tr_translation() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=\"$(printf 'x\\n' | tr x y)\"; printf '<%s>\\n' \"$value\"")
        .output()
        .expect("run command substitution pipeline probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<y>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn command_substitution_pipeline_applies_common_filters() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            "printf '<%s>|<%s>|<%s>\\n' \"$(printf 'b\\na\\n' | grep a)\" \"$(printf 'b\\na\\n' | head -n 1)\" \"$(printf 'b\\na\\n' | wc -l)\"",
        )
        .output()
        .expect("run command substitution filter probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a>|<b>|<2>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn command_substitution_pipeline_preserves_last_filter_status() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            "value=\"$(printf 'x\\n' | grep y)\"; printf 'value=<%s> status=%s\\n' \"$value\" \"$?\"",
        )
        .output()
        .expect("run command substitution status probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "value=<> status=1\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn command_substitution_pipeline_applies_tail_and_uniq() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            "printf '<%s>|<%s>\\n' \"$(printf 'b\\nb\\na\\n' | uniq)\" \"$(printf 'b\\nb\\na\\n' | tail -n 1)\"",
        )
        .output()
        .expect("run command substitution tail/uniq probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<b\na>|<a>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn command_substitution_nested_pipeline_expands_tr_ranges() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            "inner(){ printf 'inner'; }; outer(){ printf '%s:%s' \"$1\" \"$(printf '%s' \"$1\" | tr a-z A-Z)\"; }; echo \"$(outer \"$(inner)\")\"",
        )
        .output()
        .expect("run nested tr range probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "inner:INNER\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn arithmetic_empty_quoted_operand_with_operator_fails() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("(( 1 - \"\" )); printf 'status=%s\\n' \"$?\"")
        .output()
        .expect("run empty arithmetic operand probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status=1\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("operand expected"));
}

#[test]
fn arithmetic_empty_array_subscript_defaults_to_zero() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"declare -a a; let a[" "]=13; declare -p a"#)
        .output()
        .expect("run empty array subscript probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -a a=([0]=\"13\")\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn arithmetic_empty_quoted_array_subscript_fails_outside_let() {
    // GNU Bash 5.2.21 probe (2026-09-01, WSL): `(( a[""]=24 ))` reports
    // `` `a[]': not a valid identifier `` and continues with status 0; the
    // word-expansion form `: $(( a[""]=25 ))` reports the same diagnostic
    // and the next command still runs (rc 0).
    let command_output = crate::rubash_command()
        .arg("-c")
        .arg("declare -a a; (( a[\"\"]=24 )); printf 'status=%s\\n' \"$?\"")
        .output()
        .expect("run empty quoted arithmetic command subscript probe");

    assert!(
        command_output.status.success(),
        "status={:?}, stdout={:?}, stderr={:?}",
        command_output.status.code(),
        String::from_utf8_lossy(&command_output.stdout),
        String::from_utf8_lossy(&command_output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&command_output.stdout),
        "status=0\n"
    );

    let expansion_output = crate::rubash_command()
        .arg("-c")
        .arg("declare -a a; : $(( a[\"\"]=25 )); echo after")
        .output()
        .expect("run empty quoted arithmetic expansion subscript probe");

    assert_eq!(expansion_output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&expansion_output.stdout), "after\n");
}

#[test]
fn parameter_substring_empty_length_is_zero() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            "v=12345; printf '<%s>|<%s>|<%s>\\n' \
             \"${v:2:}\" \"${v::}\" \"${v:2}\"",
        )
        .output()
        .expect("run empty parameter substring length probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<>|<>|<345>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn umask_symbolic_output_takes_precedence_over_reusable_output() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("umask -Sp 0002")
        .output()
        .expect("run umask option precedence probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "u=rwx,g=rwx,o=rx\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn custom_space_ifs_does_not_create_empty_fields() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"value="a  b"; IFS=" "; printf '<%s>\n' $value"#)
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a>\n<b>\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn quoted_arithmetic_expansion_survives_test_builtin_word_expansion() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("set 4 '' opt no-highlight 0 '' x; if [ \"$(($2 + 2))\" -gt \"$#\" ]; then echo yes; else echo no; fi")
        .output()
        .expect("run quoted arithmetic test operand");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "no\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn arithmetic_nounset_errors_exit_127_like_bash() {
    for command in [
        "set -u; ((missing + 1))",
        r#"set -u; printf '%s\n' "$((missing + 1))""#,
    ] {
        let output = crate::rubash_command()
            .arg("-c")
            .arg(command)
            .output()
            .expect("run rubash");

        assert_eq!(output.status.code(), Some(127), "command: {command}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("missing: unbound variable"));
    }
}

#[test]
fn aliases_stay_disabled_in_noninteractive_shells_by_default() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"alias ll="echo hi"; ll"#)
        .output()
        .expect("run rubash");

    assert_eq!(output.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("ll: command not found"));
}

#[test]
fn aliases_expand_when_expand_aliases_is_enabled() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("shopt -s expand_aliases\nalias ll=\"echo hi\"\nll\n")
        .output()
        .expect("run rubash");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hi\n");
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn aliases_defined_on_the_same_line_are_not_expanded() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"shopt -s expand_aliases; alias ll="echo hi"; ll"#)
        .output()
        .expect("run same-line alias probe");

    assert_eq!(output.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains("ll: command not found"));
}

#[test]
fn arithmetic_conditional_false_branch_assignment_matches_bash() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("x=0; (( 1 ? x=4 : x=9 )); printf 'status:%s x:%s\n' \"$?\" \"$x\"")
        .output()
        .expect("run rubash");

    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:1 x:4\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("attempted assignment to non-variable"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("error token is \"=9"), "stderr: {stderr}");
}

// GNU Bash 5.2.37 evidence (2026-08-24 probes): every ordinary-word
// arithmetic expansion error aborts the whole noninteractive run with
// status 1; later commands never execute. Command-context evaluation
// (`let`, `(( ))`) keeps its own nonfatal status-1 continuation.
#[test]
fn arithmetic_word_errors_abort_noninteractive_scripts() {
    for expression in ["1=2", "1++", "1/0", "08"] {
        let output = crate::rubash_command()
            .arg("-c")
            .arg(format!("echo $(({expression})); echo after"))
            .output()
            .expect("run ordinary-word arithmetic probe");

        assert_eq!(output.status.code(), Some(1), "expression: {expression}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "",
            "expression: {expression}"
        );
        assert!(
            !output.stderr.is_empty(),
            "expected arithmetic diagnostic for {expression}"
        );
    }
}

#[test]
fn arithmetic_invalid_octal_reports_bash_base_diagnostic() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("printf '%s\n' $((08))")
        .output()
        .expect("run invalid octal arithmetic probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("value too great for base"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("error token is \"08\""), "stderr: {stderr}");
}

#[test]
fn inherit_errexit_aborts_command_substitution_body() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("set -e; shopt -s inherit_errexit; x=$(false; echo sub); echo after")
        .output()
        .expect("run inherit_errexit probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

// GNU Bash 5.2.37 (probe 2026-08-24): an integer-declared assignment
// with a literal ternary assignment target fails with "attempted
// assignment to non-variable" and aborts the run (status 1).
#[test]
fn arithmetic_assignment_error_aborts_without_errexit() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("declare -i x=2; y=$((1 ? 20 : x+=2)); echo after:$? y:$y x:$x")
        .output()
        .expect("run nonfatal arithmetic assignment probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("attempted assignment to non-variable"));
    assert!(
        stderr.contains("error token is \"+=2\""),
        "stderr: {stderr}"
    );
}

#[test]
fn associative_arithmetic_subscript_preserves_escaped_command_substitution() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("declare -A a; key=\"x],b[\\$(echo uname >&2)\"; (( a[$key]++ )); declare -p a")
        .output()
        .expect("run associative arithmetic subscript probe");

    assert_eq!(output.status.code(), Some(0));
    // GNU bash 5.2.21 and 5.3.0 both keep the protective backslash in the
    // declare -p key rendering (quote_assoc_key escapes the `$` metachar);
    // the escaped command substitution stays unevaluated either way.
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -A a=([\"x],b[\\$(echo uname >&2)\"]=\"1\" )\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

// GNU Bash 5.2.37 (2026-08-24): $((4 ? 20 : )) aborts the run with
// status 1 and prints one diagnostic; "after" never executes.
// GNU Bash 5.2.37 (probes f3/f4, 2026-08-24): a word-expansion failure
// inside a function body ends only that invocation; the caller keeps its
// remaining list and observes status 1 (`end-sub:1`).
#[test]
fn arithmetic_word_error_inside_function_returns_early_only() {
    let script_dir = env!("CARGO_MANIFEST_DIR");
    let output = crate::rubash_command()
        .arg("-c")
        .arg("f() { x=$((08)); echo post; }\nf\necho end-sub:$?")
        .current_dir(script_dir)
        .output()
        .expect("run function containment probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "end-sub:1\n",
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("value too great for base"),
        "stderr: {stderr}"
    );
}

#[test]
fn arithmetic_conditional_requires_false_branch_expression() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("echo $((4 ? 20 : )); echo after")
        .output()
        .expect("run empty arithmetic conditional probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("expression expected"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn nameref_to_array_element_expands_value_and_indirect_name() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("arr=(zero 'one two'); declare -n ref='arr[1]'; printf '<%s>|<%s>\n' \"${ref}\" \"${!ref}\"")
        .output()
        .expect("run nameref array element probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<one two>|<arr[1]>\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn positional_slice_offset_zero_includes_script_name() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("set -- alpha beta; got=\"${@:0:1}\"; [ \"$got\" = \"$0\" ]")
        .output()
        .expect("run positional offset-zero probe");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn explicit_read_reply_trims_like_normal_scalar_name() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"printf '%s\n' '  \abc  d\ef  ' | (read REPLY; printf '<%s>\n' "$REPLY")"#)
        .output()
        .expect("run explicit read REPLY probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<abc  def>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn read_without_r_joins_backslash_newline() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"printf '%s\n%s\n' 'test\' 'best' | (read reply; printf '<%s>\n' "$reply")"#)
        .output()
        .expect("run read backslash-newline probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<testbest>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn read_mixed_ifs_splits_like_bash() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"printf 'a ,, c
a ,, c d
	,	a	,,	b	c
' | { IFS=" ," read a b c; printf '<%s><%s><%s>
' "$a" "$b" "$c"; IFS=" ," read a b c d; printf '<%s><%s><%s><%s>
' "$a" "$b" "$c" "$d"; IFS=$(printf ' 	,') read a b c d e; printf '<%s><%s><%s><%s><%s>
' "$a" "$b" "$c" "$d" "$e"; }"#,
        )
        .output()
        .expect("run read mixed IFS probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<a><><c>
<a><><c><d>
<><a><><b><c>
"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn empty_command_substitution_command_word_preserves_previous_status() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"true; $(); printf 'a:%s
' "$?"; false; $(); printf 'b:%s
' "$?""#,
        )
        .output()
        .expect("run empty command substitution command-word probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "a:0\nb:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn redirection_target_glob_uses_single_match() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"rm -f z.tmp; >z.tmp; echo TEST >?.tmp; printf '<%s>\n' "$(cat z.tmp)"; rm -f z.tmp"#,
        )
        .output()
        .expect("run redirection glob probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<TEST>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[cfg(not(windows))]
#[test]
fn posix_redirection_target_does_not_glob() {
    let output = crate::rubash_command()
        .arg("--posix")
        .arg("-c")
        .arg(
            r#"rm -f z.tmp '?.tmp'; >z.tmp; echo TEST >?.tmp; printf 'z.tmp:<%s>\n' "$(cat z.tmp)"; printf '?.tmp:<%s>\n' "$(cat '?.tmp')"; rm -f z.tmp '?.tmp'"#,
        )
        .output()
        .expect("run posix redirection glob probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "z.tmp:<>\n?.tmp:<TEST>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[cfg(not(windows))]
#[test]
fn ash_named_invocation_uses_posix_redirection_glob_rules() {
    let dir = env::temp_dir().join(format!("rubash-ash-glob-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create ash invocation temp dir");
    let ash_path = dir.join(if cfg!(windows) { "ash.exe" } else { "ash" });
    fs::copy(env!("CARGO_BIN_EXE_rubash"), &ash_path).expect("copy rubash as ash");

    let output = Command::new(&ash_path)
        // ash-named probe: strip the same host-install variables as every
        // other spawn (cfg(not(windows)), so it cannot use the Windows-only
        // helper's import graph, but the env contract is identical).
        .env_remove("WINUXSH_ROOT")
        .env_remove("__RUBASH_SHELL_ROOT")
        .arg("-c")
        .arg(
            r#"rm -f z.tmp '?.tmp'; >z.tmp; echo TEST >?.tmp; printf 'z.tmp:<%s>\n' "$(cat z.tmp)"; printf '?.tmp:<%s>\n' "$(cat '?.tmp')"; rm -f z.tmp '?.tmp'"#,
        )
        .current_dir(&dir)
        .output()
        .expect("run ash-named redirection glob probe");

    let _ = fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "z.tmp:<>\n?.tmp:<TEST>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn glob_backslash_literal_in_unquoted_variable_matches_filename() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -rf testdir.TMP; mkdir testdir.TMP; >testdir.TMP/name; b="test*.TMP/\name"; printf '<%s>\n' $b; rm -f testdir.TMP/name; rmdir testdir.TMP"#)
        .output()
        .expect("run glob backslash variable probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<testdir.TMP/name>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn escaped_glob_from_parameter_expansion_stays_literal() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -f Zf; >Zf; v='\*'; printf '<%s>\n' Z$v; rm -f Zf"#)
        .output()
        .expect("run escaped glob parameter probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<Z\\*>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn escaped_glob_in_parameter_alternate_stays_literal() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -f glob_altvalue1.tests; >glob_altvalue1.tests; x=x; printf '<%s>\n' ${x:+glob_altvalue1.t\*}; rm -f glob_altvalue1.tests"#)
        .output()
        .expect("run escaped alternate glob probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<glob_altvalue1.t*>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}
#[test]
fn unquoted_parameter_default_preserves_escaped_space_field_boundary() {
    // posixexp2 case 37: an unquoted default word keeps a backslash-escaped
    // space inside a single field instead of letting it become a separator.
    // `${v-foo\\bar}` must stay untouched - the String-based operator path
    // already handles non-whitespace escapes, so only escaped IFS whitespace
    // is routed through the quote-aware fragment expansion.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"set -- ${v-a\ b}; printf '1=%s\n' "$#"; printf '2=<%s>\n' "$1"; set -- ${v:-a\ b}; printf '3=<%s>\n' "$1"; printf '4=<%s>\n' ${v-foo\\bar}; set -- ${IFS+a\ b}; printf '5=<%s>\n' "$1""#)
        .output()
        .expect("run escaped-space parameter default probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1=1\n2=<a b>\n3=<a b>\n4=<foo\\bar>\n5=<a b>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn parameter_alternate_preserves_nested_literal_double_quotes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"x=a; printf '<%s>\n' ${x:+"b c" d}; printf '<%s>\n' "${x:+"b c" d}""#)
        .output()
        .expect("run nested quote parameter alternate probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<b c>\n<d>\n<b c d>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn quoted_process_substitution_stays_literal() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("echo \"<(echo \\\"hello 0\\\")\"")
        .output()
        .expect("run quoted process substitution probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<(echo \"hello 0\")
"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn process_substitution_external_redirect_preserves_printf_raw_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("cat <(printf '\\377')")
        .output()
        .expect("run process substitution external raw byte probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, [0xff]);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn assignment_process_substitution_preserves_printf_raw_bytes() {
    // rubash#545 cell 2: the raw bytes still travel through the live fd
    // WITHIN the creating command (`cat <(printf '\377')` above), but the
    // assignment-carried `/dev/fd/N` is dead for the later `cat` — GNU
    // 5.3.0(1) probe 2026-10-12: ENOENT, rc 1, nothing on stdout.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"x=<(printf '\377'); cat "$x""#)
        .output()
        .expect("run assignment process substitution raw byte probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, []);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("No such file or directory"),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn output_process_substitution_preserves_printf_raw_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"printf '\377' > >(od -An -tx1)"#)
        .output()
        .expect("run output process substitution raw byte probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b" ff\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn shell_read_with_input_and_output_process_substitutions_preserves_streams() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"f() { read value; printf 'value=%s\n' "$value"; }; f < <(printf 'hello\n') > >(cat)"#)
        .output()
        .expect("run combined process substitution probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"value=hello\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_preserves_quoted_empty_word() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("set -- \"$(printf '')\"; printf 'q:%d:<%s>\\n' \"$#\" \"$1\"; set -- $(printf ''); printf 'u:%d\\n' \"$#\"")
        .output()
        .expect("run quoted empty substitution probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "q:1:<>\nu:0\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_does_not_split_literal_ifs_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("IFS=:; set -- a$(printf '')b::c; printf 'ifs:%d:%s:%s:%s:%s\\n' \"$#\" \"$1\" \"$2\" \"$3\" \"$4\"")
        .output()
        .expect("run literal IFS fragment probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ifs:1:ab::c:::\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_multiple_fragments_split_independently() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r###"printf '<%s>\n' pre$(printf '%s' a)mid$(printf '%s' 'b c')post; printf '<%s>\n' pre$(printf '%s' a)mid"$(printf '%s' 'b c')"post"###)
        .output()
        .expect("run multiple substitution fragment probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<preamidb>\n<cpost>\n<preamidb cpost>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_mixed_fragments_follow_quote_context() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r###"printf '<%s>\n' pre$(printf '%s' 'a b')post; printf '<%s>\n' pre"$(printf '%s' 'a b')"post"###)
        .output()
        .expect("run mixed substitution fragment probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<prea>\n<bpost>\n<prea bpost>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_echo_handles_escaped_parens_and_nested_backticks() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"echo $(echo \(\(TEST\) BEST); echo $(echo \)); echo $(echo a"`echo ")"`"c ); echo OK: $?"#)
        .output()
        .expect("run escaped paren command substitution probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "((TEST) BEST
)
a)c
OK: 0
"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn quoted_backtick_command_substitution_preserves_newlines_through_pipeline() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -f __rubash_cmdsubst_pipe_lines.tmp; printf '%s\n' one two three > __rubash_cmdsubst_pipe_lines.tmp; printf '<%s>\n' "`cat __rubash_cmdsubst_pipe_lines.tmp`" | cat; rm -f __rubash_cmdsubst_pipe_lines.tmp"#)
        .output()
        .expect("run quoted backtick pipeline newline probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<one\ntwo\nthree>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn quoted_backtick_command_substitution_preserves_internal_newlines() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -f __rubash_cmdsubst_lines.tmp; printf '%s\n' one two three > __rubash_cmdsubst_lines.tmp; printf '<%s>\n' "`cat __rubash_cmdsubst_lines.tmp`"; rm -f __rubash_cmdsubst_lines.tmp"#)
        .output()
        .expect("run quoted backtick newline probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<one\ntwo\nthree>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn assignment_with_null_command_word_uses_assignment_substitution_status() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"v=v; v=`exit 2` `false`; printf 'Two:%s v:[%s]\n' "$?" "$v""#)
        .output()
        .expect("run assignment plus null command word probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Two:2 v:[]\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn assignment_only_redirect_failure_sets_status_and_continues() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -rf __rubash_missing_redirect_dir__; a=$(exit 2) >__rubash_missing_redirect_dir__/out; printf 'status:%s\n' "$?"; printf 'after\n'"#)
        .output()
        .expect("run assignment-only redirect failure probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "status:1\nafter\n");
    assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn failed_empty_output_command_substitution_sets_command_status() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"true; $(""); printf 'status:%s
' "$?""#,
        )
        .output()
        .expect("run failed empty-output command substitution probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "status:127
"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("command not found"));
}

#[test]
fn read_timeout_keeps_partial_pipeline_input() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"{ echo -n te; sleep 2; echo st; } | (read -t 1 reply; echo ">$reply<")"#)
        .output()
        .expect("run read timeout partial pipeline probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), ">te<\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn read_timeout_followup_printf_sees_partial_status() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"{ echo -n te; sleep 2; echo st; } | (read -t 1 reply; printf ">%s<[%s]\n" "$reply" "$?")"#)
        .output()
        .expect("run read timeout printf follow-up probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), ">te<[142]\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn read_timeout_zero_reports_pipe_readiness() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"echo Ok | { sleep 0.1; read -t 0 reply; echo ">$reply<[$?]"; }; sleep 0.2 | { read -t 0 reply; echo ">$reply<[$?]"; }"#)
        .output()
        .expect("run read timeout zero readiness probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "><[0]\n><[1]\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn read_prompt_is_suppressed_for_pipeline_input() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"echo data | { read -p IGNORED_PROMPT reply; printf '<%s>\n' "$reply"; }"#)
        .output()
        .expect("run noninteractive read prompt probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<data>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn assignment_shaped_command_argument_still_gets_pathname_expansion() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"rm -f RUBASH_GLOB_ASSIGN=one.rg one.rg; >RUBASH_GLOB_ASSIGN=one.rg; >one.rg; echo RUBASH_GLOB_ASSIGN=*.rg "RUBASH_GLOB_ASSIGN=*.rg"; rm -f RUBASH_GLOB_ASSIGN=one.rg one.rg"#)
        .output()
        .expect("run assignment-shaped glob argument probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "RUBASH_GLOB_ASSIGN=one.rg RUBASH_GLOB_ASSIGN=*.rg\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn getopts_inline_option_argument_starts_after_option() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"set -- -w2; while getopts "w:" var; do printf '%s:%s:%s\n' "$var" "$OPTARG" "$OPTIND"; done"#)
        .output()
        .expect("run getopts inline option argument probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "w:2:2\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn getopts_invalid_option_diagnostic_has_bash_separator() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"while getopts "a" var -d; do :; done"#)
        .output()
        .expect("run getopts invalid option diagnostic probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(String::from_utf8_lossy(&output.stderr).contains(": illegal option -- d"));
}

#[test]
fn assignment_shaped_argument_preserves_quoted_rhs_spaces() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"jv=16; let jv="$jv / 2"; printf '<%s>\n' jv="$jv / 2"; echo rc:$? jv:$jv"#)
        .output()
        .expect("run quoted assignment-shaped argument probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<jv=8 / 2>\nrc:0 jv:8\n"
    );
}

// GNU Bash 5.2.37 (2026-08-24): the subshell frame ends on the word
// error, so only "outer:9" is printed and the parent continues with
// status 0.
#[test]
fn arithmetic_error_aborts_current_subshell_only() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/arithmetic_error_subshell_continues_outer.sh"
    );
    let output = crate::rubash_command()
        .arg(script)
        .output()
        .expect("run arithmetic subshell error probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "outer:9\n");
    assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
}

// GNU Bash 5.2.37 (2026-08-24): even behind a false && left side the
// literal assignment target fails with "attempted assignment to
// non-variable" and aborts the run; status 1, stdout empty.
#[test]
fn arithmetic_logical_short_circuit_literal_assignment_aborts() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("B=9; echo $((0 && B=42)); echo after")
        .output()
        .expect("run arithmetic short-circuit assignment probe");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("attempted assignment to non-variable"),
        "stderr: {stderr}"
    );
}

#[test]
fn separated_double_parentheses_parse_as_nested_subshells() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("((echo abc; echo def;); echo ghi); echo after")
        .output()
        .expect("run nested subshell disambiguation probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "abc\ndef\nghi\nafter\n"
    );
}

#[test]
fn subshell_keeps_variable_assignment_and_positional_params_local() {
    // GNU keeps `(v=x)`, `set --`, and `IFS` changes local to the subshell.
    // The subshell body runs in place on the parent executor, so the typed
    // variable store and positional parameters must be saved and restored
    // like env_vars (posixexp2 case 36/37).
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"unset v; set -- p1 p2; ( v=hello ); printf '1=%s\n' "${v-unset}"; v=outer; ( v=inner ); printf '2=%s\n' "$v"; ( set -- a b ); printf '3=%s\n' "$#:$1"; unset IFS; ( IFS=: ); printf '4=[%s]\n' "$IFS""#)
        .output()
        .expect("run subshell isolation probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1=unset\n2=outer\n3=2:p1\n4=[]\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn double_quoted_parameter_alternate_keeps_quotes_literal() {
    // Inside a double-quoted ${IFS+word} or ${v-word} the inner single
    // quotes are literal and $key still expands (posixexp2 cases 24/38).
    // The word carries the lexer's \x1d double-quote marker, so brace
    // expansion must not rebuild it from the unmarked raw: that recursion
    // drops the marker, re-expands the alternate as unquoted, and the
    // inner quotes become real single quotes that suppress $key.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"set -o posix; shopt -u xpg_echo; unset v; key=value; printf "1=[%s]\n" "${IFS+'$key'}"; printf "2=[%s]\n" "${IFS+x'a'y}"; printf "3=[%s]\n" "${IFS+'quoted word'}"; printf "4=[%s]\n" "${v-'a b'}"; printf "5=[%s]\n" "${v-foo\bar}""#)
        .output()
        .expect("run double-quoted parameter alternate probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1=['value']\n2=[x'a'y]\n3=['quoted word']\n4=['a b']\n5=[foo\\bar]\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn double_quoted_parameter_default_keeps_escaped_space_literal() {
    // Inside a double-quoted ${v-word} the backslash of an escaped space
    // is literal: bash lets \ escape only $, `, ", \, and newline inside
    // double quotes. The unquoted form drops the backslash and keeps the
    // space as one field (escspace C-quoted/D-alt-narrow/H-narrow-q).
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"unset v; printf "1=<%s>\n" "${v-a\ b}"; printf "2=<%s>\n" "${v:-a\ b}"; printf "3=<%s>\n" ${v-a\ b}; printf "4=<%s>\n" ${v-foo\\bar}"#)
        .output()
        .expect("run double-quoted escaped-space probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1=<a\\ b>\n2=<a\\ b>\n3=<a b>\n4=<foo\\bar>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn double_quoted_parameter_alternate_keeps_escaped_space_literal() {
    // Inside a double-quoted ${v-word} a backslash escapes only $, `,"',\, and
    // a newline, so an escaped space keeps its backslash (a\ b) rather than
    // collapsing to a space. Unquoted, the backslash is dropped and the space
    // stays one field. Separately, an unquoted expansion of a value that
    // already contains a backslash keeps it: w='a\ b' yields fields a\ and
    // b, not a and b.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"unset v; printf '1=<%s>\n' "${v-a\ b}"; printf '2=<%s>\n' "${v:-a\ b}"; printf '3=<%s>\n' ${v-a\ b}; printf '4=<%s>\n' ${v-foo\\bar}"#)
        .output()
        .expect("run double-quoted escaped-space probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1=<a\\ b>\n2=<a\\ b>\n3=<a b>\n4=<foo\\bar>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn quoted_parameter_pattern_glob_chars_are_literal() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"x='*'; printf '<%s>\n' "${x#'*'}"; x='a*b'; printf '<%s>\n' "${x#'a*'}""#)
        .output()
        .expect("run quoted parameter pattern glob probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<>\n<b>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn unquoted_heredoc_backslash_and_parameter_errors_match_bash() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "cat <<EOF\n",
            "a\\\n",
            "b\n",
            "c\\\\\n",
            "d\n",
            "EOF\n",
            "x='*'; printf '<%s>\\n' \"${x#'*'}\"\n",
            "M=ERR; cat <<EOF; printf 'status=%s\\n' \"$?\"\n",
            "${D?$M}\n",
            "EOF\n",
            "printf 'after\\n'\n",
        ))
        .output()
        .expect("run heredoc backslash and parameter error probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        // GNU 5.3.0 probe (2026-09-27, WSL script-file fed to bash -c):
        // a fatal `${D?msg}` in an external command's heredoc body is
        // confined to the forked child (execute_cmd.c:5884 child
        // do_redirections; the child inherits top_level, exits with the
        // mode's FORCE_EOF status), so `-c` reports status=127 (script
        // mode 1) and the remaining commands still run.
        "ab\nc\\\nd\n<>\nstatus=127\nafter\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("D: ERR"));
}

#[test]
fn heredoc_old_style_backticks_preserve_single_quoted_literals() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "a=qwerty\n",
            "cat <<EOF\n",
            "`echo '$a \\` \\*'`\n",
            "EOF\n",
        ))
        .output()
        .expect("run heredoc old-style backtick quote probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "$a ` \\*\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn comsub_arithmetic_body_preserves_escaped_quote_tokens() {
    // GNU parse.y:4451 parse_comsub keeps the body raw (PST_NOEXPAND,
    // parse.y:5366-5375): a `\"` inside `$(...)` is an escaped quote the
    // inner lexer dequotes at execution. Words routed through the mutable
    // embedded walker (anything containing `$((`) lost the backslash, so
    // the inner parse saw a syntactic quote and dropped it.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "echo $(echo $(( x )) | echo \"${x:-d}\" '$x' \"\\\"q\\\"\" \"${x:-d}\")\n",
            "echo $(echo \"\\\"a\\\" \\\"b\\\"\")\n",
            "echo $(echo $((x))\"\\\"q\\\"\")\n",
        ))
        .output()
        .expect("run comsub escaped-quote probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "d $x \"q\" d\n\"a\" \"b\"\n0\"q\"\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn empty_ifs_for_list_drops_null_unquoted_expansion() {
    // GNU subst.c:13219 expand_word_list_internal: an unquoted expansion
    // that produces nothing contributes no field, regardless of IFS.
    // `IFS=''` disables splitting only — an empty `$x` must still vanish.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "unset x\n",
            "IFS=''\n",
            "for v in 1 a $x; do echo \"<$v>\"; done\n",
            "x=' '\n",
            "for v in 1 $x a; do echo \"[$v]\"; done\n",
            "unset x\n",
            "for v in 1 \"$x\" a; do echo \"{$v}\"; done\n",
        ))
        .output()
        .expect("run empty-IFS for-list probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<1>\n<a>\n[1]\n[ ]\n[a]\n{1}\n{}\n{a}\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn malformed_heredoc_reports_offending_source_line() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("<<EOF; then <W")
        .output()
        .expect("run malformed heredoc diagnostic probe");

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("syntax error near unexpected token `then'"));
    assert!(stderr.contains("`<<EOF; then <W'"));
}

#[test]
#[cfg(unix)]
fn background_constant_builtins_keep_distinct_waitable_pids() {
    // GNU execute_cmd.c:4550,5562 and jobs.c:wait_for_single_pid.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"
            true & p=$!; : & q=$!; false & r=$!
            [[ $p != "$q" && $r != "$q" && $p != "$r" ]] || exit 2
            wait "$p" "$q" "$r"; echo "last=$?"
            jobs
            wait "$p"; a=$?; wait "$q"; b=$?; wait "$r"; c=$?
            echo "saved=$a,$b,$c"
            true() { return 19; }
            true & wait "$!"; echo "shadow=$?"
            false "$(echo expanded >&2)" & wait "$!"; echo "argument=$?"
        "#,
        )
        .output()
        .expect("run async builtin probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        output.stdout,
        b"last=1\nsaved=0,0,1\nshadow=19\nargument=1\n"
    );
    assert_eq!(output.stderr, b"expanded\n");
}

#[test]
fn grouped_background_trap_receives_kill_from_parent() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"{ trap "echo got TERM" TERM; sleep 2; }& sleep 1; kill $!; wait; echo "Done: $?""#)
        .output()
        .expect("run grouped background trap probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "got TERM\nDone: 0\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn background_redirected_job_releases_stdout_pipe_at_exit() {
    // niubash#122: `sleep 2 >/dev/null 2>&1 &` must leave no copy of the
    // caller's stdout/stderr pipe write ends in the background child, so a
    // caller draining the pipe sees EOF when the shell exits — not when the
    // sleep finishes. GNU leaves the async subshell's descriptors already
    // redirected (execute_cmd.c:1761 do_redirections in execute_in_subshell).
    use std::io::Read;
    use std::process::Stdio;
    use std::time::Duration;

    let mut child = crate::rubash_command()
        .arg("-c")
        .arg("sleep 2 >/dev/null 2>&1 & echo ok")
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        let _ = tx.send(buf);
    });
    child.wait().expect("wait for shell exit");
    let buf = rx
        .recv_timeout(Duration::from_millis(1500))
        .expect("stdout pipe must reach EOF well before the 2s sleep ends");
    assert_eq!(buf.replace("\r\n", "\n"), "ok\n");
}

#[test]
fn background_dup_redirects_share_one_file_description() {
    // niubash#122 companion invariant: for `{ ...; } >f 2>&1 &` GNU runs
    // do_redirections then dispose_redirects in the async subshell
    // (execute_cmd.c:1761-1763), so fd1/fd2 name the SAME open file
    // description and "err" must append after "out", not overwrite it.
    use std::fs;
    let dir = env::temp_dir().join(format!("rubash-bg-dup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create bg dup temp dir");

    let output = crate::rubash_command()
        .arg("-c")
        .arg("{ echo out; echo err >&2; } >bg-log.txt 2>&1 & wait; cat bg-log.txt")
        .current_dir(&dir)
        .output()
        .expect("run background shared-file-description probe");

    let _ = fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "out\nerr\n"
    );
}

#[test]
fn external_pipeline_preserves_quoted_awk_field_separator_argument() {
    // The probe asserts GNU-awk `-F` escape semantics, so it needs a real
    // gawk-compatible awk reachable from the sanitized engine environment
    // (spawns strip WINUXSH_ROOT, so install-root fallbacks don't count).
    // Skip where no awk is reachable: external resolution is not what this
    // test measures, and a missing host tool is not a rubash regression.
    let awk_available = crate::rubash_command()
        .arg("-c")
        .arg("command -v awk")
        .output()
        .expect("probe awk availability for pipeline regression test")
        .status
        .success();
    if !awk_available {
        eprintln!("skipping: no gawk-compatible awk reachable from the sanitized test environment");
        return;
    }
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"printf 'a\tb\n' | awk -F '\t' 'BEGIN { print "FS=[" FS "]" }'"#)
        .output()
        .expect("run quoted awk field separator pipeline probe");

    assert!(output.status.success());
    // POSIX XCU awk `-F sepstring`: escape sequences in the separator
    // value are processed as awk string escapes, so the shell-quoted two
    // characters `\t` reach awk and become a real TAB. Verified against
    // the WSL GNU baseline (gawk 5.2.1) and the local gawk 5.4.0 — both
    // print `FS=[<TAB>]`, and rubash's pipeline output is byte-identical
    // (od: `F S = [ \t ] \n` with a single tab byte). The former literal
    // `\\t` expectation asserted a backslash-t that neither GNU awk nor
    // rubash ever produced on this pipeline.
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "FS=[\t]\n"
    );
}

#[test]
fn command_substitution_preserves_shifted_arguments_across_builtin_and_function() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(
            r#"f() { shift; printf '%s\n\n' "$1"; set -- local; return 7; }
set -- skip "a b" "" tail
shift
x=$(echo hi)
y=$(f one two)
printf '%s|%s|%s|%s\n' "$?" "$x" "$y" "$#"
printf '<%s>\n' "$@"
"#,
        )
        .output()
        .expect("run shifted arguments through command substitutions");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"7|hi|two|3\n<a b>\n<>\n<tail>\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn unquoted_function_substitution_preserves_quoted_positional_arguments() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("f(){ printf '%s\\n' \"$@\"; }; set -- a b; set -- $(f \"$@\"); printf '<%s>\\n' \"$@\"")
        .output()
        .expect("run function substitution positional probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<a>\n<b>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_sed_restores_shell_sentinels() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("v=5.3; a=`echo $v | sed 's:\\\\..*$::'`; b=$(echo $v | sed 's:^.*\\.::'); printf '%s:%s\\n' \"$a\" \"$b\"")
        .output()
        .expect("run command substitution sed sentinel probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "5:3\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn mixed_backtick_assignment_uses_typed_fragments() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=pre`printf x`post; printf '<%s>\\n' \"$value\"")
        .output()
        .expect("run mixed backtick assignment probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<prexpost>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn mixed_dollar_and_backtick_assignment_uses_typed_fragments() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=a$(printf b)`printf c`d; printf '<%s>\\n' \"$value\"")
        .output()
        .expect("run mixed dollar and backtick assignment probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<abcd>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn quoted_mixed_assignment_preserves_substitution_context() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("value=\"pre$(printf 'a b')`printf c`post\"; printf '<%s>\\n' \"$value\"")
        .output()
        .expect("run quoted mixed assignment probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "<prea bcpost>\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_assignment_preserves_c0_payload_bytes() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"x=$(printf '\024'); printf '14 '; printf '%s' "$x" | od -An -tx1; x=$(printf '\025'); printf '15 '; printf '%s' "$x" | od -An -tx1; x=$(printf '\032'); printf '1a '; printf '%s' "$x" | od -An -tx1; x=$(printf '\037'); printf '1f '; printf '%s' "$x" | od -An -tx1"#)
        .output()
        .expect("run command substitution C0 payload probe");

    assert!(output.status.success());
    let normalized = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(normalized, "14 14 15 15 1a 1a 1f 1f");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn backtick_command_substitution_preserves_raw_c0_variable_payload() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r#"x=$(printf '\024'); y=`printf '%s' "$x"`; printf '14 '; printf '%s' "$y" | od -An -tx1; x=$(printf '\025'); y=`printf '%s' "$x"`; printf '15 '; printf '%s' "$y" | od -An -tx1; x=$(printf '\032'); y=`printf '%s' "$x"`; printf '1a '; printf '%s' "$y" | od -An -tx1; x=$(printf '\037'); y=`printf '%s' "$x"`; printf '1f '; printf '%s' "$y" | od -An -tx1"#)
        .output()
        .expect("run backtick raw C0 payload probe");

    assert!(output.status.success());
    let normalized = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(normalized, "14 14 15 15 1a 1a 1f 1f");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

// GNU Bash expr.c: an expression ending right after an operator has
// no right-hand operand.  Every 5.3.0 evalerror message carries the
// `arithmetic` prefix unconditionally (expr.c:1120/1507; probe 2026-09-27,
// WSL /usr/local/bin/bash 5.3.0(1) script file: `echo $((j=))` →
// `j=: arithmetic syntax error: operand expected (error token is "=")`),
// and evalerror prints the suffix of the expression from the start of that
// operator token (lasttp). `j=` used to be silent in rubash; the earlier
// "plain syntax error" wording here was a 5.2.21 probe (5.2 drops the
// prefix in the expansion context; 5.3 never does).
#[test]
fn arithmetic_empty_assignment_rhs_reports_operand_expected() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("echo $((j=)); echo after:$?")
        .output()
        .expect("run empty assignment RHS probe");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("j=: arithmetic syntax error: operand expected (error token is \"=\")"),
        "stderr: {stderr}"
    );
}

// GNU 5.2.21: `for ((j=;;))` fails while evaluating the init part and
// never runs the body; rubash used to skip it silently.
#[test]
fn arithmetic_for_empty_assignment_init_reports_error() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("for ((j=;;)); do echo body; done; echo after:$?")
        .output()
        .expect("run arith-for empty init probe");

    assert_eq!(String::from_utf8_lossy(&output.stdout), "after:1\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("((: j=: arithmetic syntax error: operand expected (error token is \"=\")"),
        "stderr: {stderr}"
    );
}

// GNU 5.3.0 readtok: `7++` after a number splits into two single `+`
// operators, so the error token is the second `+`, not `++` (probe
// 2026-09-27: `7++: arithmetic syntax error: operand expected (error
// token is "+")`).
#[test]
fn arithmetic_trailing_increment_after_number_token_is_single_plus() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("echo $((7++))")
        .output()
        .expect("run trailing increment probe");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("7++: arithmetic syntax error: operand expected (error token is \"+\")"),
        "stderr: {stderr}"
    );
}

// GNU 5.3.0: trailing multi-char operators report the full operator as
// the error token (`**`, `<=`, `+=`), and only real assignment operators
// with a numeric left-hand side are "attempted assignment to non-variable"
// (all messages carry the `arithmetic` prefix in every context — matrix
// probe 2026-09-27 against WSL /usr/local/bin/bash 5.3.0(1)).
#[test]
fn arithmetic_trailing_operator_tokens_match_gnu() {
    for (expr, expected) in [
        (
            "3**",
            "3**: arithmetic syntax error: operand expected (error token is \"**\")",
        ),
        (
            "7<=",
            "7<=: arithmetic syntax error: operand expected (error token is \"<=\")",
        ),
        (
            "7&&",
            "7&&: arithmetic syntax error: operand expected (error token is \"&&\")",
        ),
        (
            "j==",
            "j==: arithmetic syntax error: operand expected (error token is \"==\")",
        ),
        (
            "j+=",
            "j+=: arithmetic syntax error: operand expected (error token is \"+=\")",
        ),
        (
            "7+=",
            "7+=: attempted assignment to non-variable (error token is \"+=\")",
        ),
    ] {
        let output = crate::rubash_command()
            .arg("-c")
            .arg(format!("echo $(({expr}))"))
            .output()
            .expect("run trailing operator probe");

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "expr {expr}: expected {expected} in stderr: {stderr}"
        );
    }
}

#[test]
fn standalone_assignment_persists_but_prefix_assignment_restores() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("( IFS=:; printf 'standalone=%s\\n' \"${#IFS}\" ); IFS=:; IFS=' ' true; printf 'prefix-after=%s\\n' \"${#IFS}\"")
        .output()
        .expect("run standalone versus prefix assignment probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "standalone=1\nprefix-after=1\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).is_empty());
}

#[test]
fn command_substitution_preserves_nested_quote_literals() {
    // split_shell_words strips quote delimiters from the body words, so a
    // body whose quotes must survive into the output (JSON one-liners,
    // quoted python -c code) detours through the real parser/executor;
    // GNU subst.c always parses the body. Top-level quote delimiters keep
    // the fast paths on purpose: stripping them matches bash, and the
    // heredoc backtick / IFS read probes rely on it.
    //
    // Every display wrapper is DOUBLE-QUOTED (rubash#832): an unquoted
    // `[...]` word around a command substitution is a glob bracket
    // expression over the substituted characters (subst.c:12601
    // glob_expand_word_list -> pathexp.c:66 unquoted_glob_pattern_p; the
    // substituted quotes are data per subst.c:6643 comsub_shouldquote), so
    // `echo [$(echo "'s'")]` legitimately prints `s` — the matched
    // FILENAME — whenever a 0-byte `s` sits in the test process's CWD (the
    // package root under `cargo test`). The quoted wrappers keep the probe
    // on the quote-preservation face and CWD-independent; the CWD-sensitive
    // glob face itself is pinned byte-exact against GNU in
    // tests/issue832_cmdsub_cwd_glob_regressions.rs.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "v=$(echo '{\"a\":1}')\n",
            "echo \"[$v]\"\n",
            "echo \"[$(echo \"{\\\"b\\\":2}\")]\"\n",
            "echo \"A[$(echo '{\"c\":3}')]\"\n",
            "echo \"W=[$(echo '{\"d\":4}')]\"\n",
            "echo \"[$(printf '{\"p\":6}\n' | head -1)]\"\n",
            "echo \"[$(echo \"'s'\")]\"\n",
        ))
        .output()
        .expect("run cmdsub quote preservation probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "[{\"a\":1}]\n[{\"b\":2}]\nA[{\"c\":3}]\nW=[{\"d\":4}]\n[{\"p\":6}]\n['s']\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn cmdsub_inline_filters_run_real_commands_for_unmodeled_flags() {
    // The inline emulations of sort/head/grep/uniq inside $(...) pipelines
    // silently swallowed flags they do not model: `sort -r` printed
    // ascending, `head -c` counted lines, `grep -c` treated "-c" as the
    // pattern and printed nothing, and any uniq flag was ignored. They must
    // bail out to the real commands; the expectation is GNU bash's
    // byte-exact output for the same script.
    //
    // Shapes are `n=$(...)` rather than `[$(...)]` because a `[` directly
    // after the opening quote of a double-quoted word triggers a separate
    // preexisting bug (the 0x11 glob carrier leaks into the output) and
    // would mask what this test is meant to pin.
    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "echo \"n=$(printf 'b\\na\\nc\\n' | sort -r)\"\n",
            "echo \"n=$(printf 'foo\\nbar\\nfoo\\n' | grep -c foo)\"\n",
            "echo \"n=$(printf 'a\\na\\nb\\n' | uniq -d)\"\n",
            "echo \"n=$(printf 'x\\ny\\nz\\n' | head -c 4)\"\n",
        ))
        .output()
        .expect("run cmdsub inline-filter bail-out probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "n=c\nb\na\nn=2\nn=a\nn=x\ny\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn command_substitution_literal_arithmetic_text_is_not_stubbed() {
    // rubash#117: the removed contains("128")+contains('+')+contains('1')
    // stub hijacked any body carrying those characters into a hardcoded
    // "129". `$(echo 1280+1)` must reach the real parser and echo the
    // literal text, while `$(echo $((128+1)))` computes through the real
    // arithmetic path.
    let output = crate::rubash_command()
        .arg("-c")
        .arg("echo \"$(echo 1280+1)\" \"$(echo $((128+1)))\"")
        .output()
        .expect("run command-substitution stub probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1280+1 129\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn set_option_pipeline_in_substitution_uses_real_line_count() {
    // rubash#117: the removed `set -o -B ... wc -l` stub hardcoded "4"; the
    // body must run the real pipeline. GNU emits more than 3 `set -o`
    // lines (builtins.tests sigone expectation).
    let output = crate::rubash_command()
        .arg("-c")
        .arg("n=$(set -o -B 2>&1 | wc -l); if [ \"$n\" -gt 3 ]; then echo ok; else echo \"bad:$n\"; fi")
        .output()
        .expect("run set-option pipeline probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn parameter_length_brace_is_not_an_unclosed_substitution() {
    // The continuation scanner's `${` branch must not treat the `#` in
    // `${#x}` as a comment introducer (parse.y parse_matched_pair: inside
    // `${...}` `#` is the length operator). A swallowed `}` reported
    // "unexpected EOF while looking for matching ')'" and killed the
    // script.
    let output = crate::rubash_command()
        .arg("-c")
        .arg("x=abcd; echo ${#x}; y=${#x}z; echo $y")
        .output()
        .expect("run parameter-length brace probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "4\n4z\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn alias_injected_operator_body_routes_to_real_parser() {
    // The whitelist must judge the alias-spliced body text: alias `p`
    // expands to a pipeline, so the substitution must run the real
    // parser/executor, not a word-level shortcut. The fixture also covers
    // the heredoc embedded-expansion decode boundary (`x\"y` must not leak
    // C0 carrier bytes).
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/comsub_alias_injected_operator.sh"
    );
    let output = crate::rubash_command()
        .arg(script)
        .output()
        .expect("run alias-injected operator probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n[x\\\"y]\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn cp_dot_slash_source_copies_contents_into_existing_directory() {
    // GNU coreutils cp.c copy_internal: a source operand ending in `/.`
    // names the directory's CONTENTS (dotfiles included), not the
    // directory itself. With an existing directory destination the
    // children land inside it; there is no `dst/src` subdirectory.
    let dir = env::temp_dir().join(format!("rubash-cp-dotslash-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create cp dot-slash probe dir");

    let output = crate::rubash_command()
        .arg("-c")
        .arg(concat!(
            "mkdir -p src/sub dst && ",
            "echo A > src/a.txt && echo B > src/sub/b.txt && echo H > src/.hidden && ",
            "cp -r src/. dst && ",
            "{ [ -f dst/a.txt ] && [ -f dst/sub/b.txt ] && [ -f dst/.hidden ] && [ ! -e dst/src ]; } && echo C1OK; ",
            "cp -r src/. dst2 && ",
            "{ [ -f dst2/a.txt ] && [ -f dst2/.hidden ] && [ ! -e dst2/src ]; } && echo C2OK; ",
            "cp src/. dst3 2>e3.txt; echo \"rc3=$?\"; cat e3.txt; ",
            "echo F > f.txt; cp -r src/. f.txt 2>e5.txt; echo \"rc5=$?\"; cat e5.txt; ",
            "cp -r f.txt/. dst 2>e6.txt; cat e6.txt"
        ))
        .current_dir(&dir)
        .output()
        .expect("run cp dot-slash probe");

    let _ = fs::remove_dir_all(&dir);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        concat!(
            "C1OK\nC2OK\n",
            "rc3=1\n",
            // rubash#1596: the emulated cp's diagnostics are the
            // program's own stderr — bare `cp: ...` lines, never the
            // shell's `bash: line 1:` envelope (GNU coreutils verbatim).
            "cp: -r not specified; omitting directory 'src/.'\n",
            "rc5=1\n",
            "cp: cannot overwrite non-directory 'f.txt' with directory 'src/.'\n",
            "cp: cannot stat 'f.txt/.': Not a directory\n"
        )
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn history_builtin_rejects_extra_and_malformed_arguments() {
    // GNU builtins/history.def + common.c get_numeric_arg()/no_args():
    // the listing form takes at most one numeric operand — a second one
    // is `too many arguments` (EX_USAGE), a non-numeric one is `numeric
    // argument required`, and -d's optarg is mandatory. no_args
    // (builtins/common.c:139) ends in jump_to_top_level(DISCARD), so on
    // the two `too many arguments` probes the rest of the line —
    // including the trailing `; echo "rN=$?"` — never runs: GNU 5.3.20
    // prints no r1/r3 lines at all (rubash#2175; measured byte-for-byte
    // against the oracle, rubash output identical).
    let dir = env::temp_dir().join(format!("rubash-history-args-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create history args probe dir");
    let script = dir.join("probe.sh");
    fs::write(
        &script,
        concat!(
            "set -o history\n",
            "history -s alpha beta gamma\n",
            "history 10 42 2>e1.txt; echo \"r1=$?\"\n",
            "history abc 2>e2.txt; echo \"r2=$?\"\n",
            "history 5 abc 2>e3.txt; echo \"r3=$?\"\n",
            "history -d 2>e4.txt; echo \"r4=$?\"\n",
            "history -d xyz 2>e5.txt; echo \"r5=$?\"\n",
            "history -ar 2>e6.txt; echo \"r6=$?\"\n",
            "history 2\n",
            "for f in e1 e2 e3 e4 e5 e6; do cat \"$f.txt\"; done\n"
        ),
    )
    .expect("write history args probe script");

    let output = crate::rubash_command()
        .arg("probe.sh")
        .current_dir(&dir)
        .output()
        .expect("run history args probe");

    let _ = fs::remove_dir_all(&dir);
    let name = "probe.sh";

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            concat!(
                "r2=2\nr4=2\nr5=1\nr6=1\n",
                "    7  history -ar 2>e6.txt; echo \"r6=$?\"\n",
                "    8  history 2\n",
                "{name}: line 3: history: too many arguments\n",
                "{name}: line 4: history: abc: numeric argument required\n",
                "{name}: line 5: history: too many arguments\n",
                "{name}: line 6: history: -d: option requires an argument\n",
                "history: usage: history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]\n",
                "{name}: line 7: history: xyz: invalid number\n",
                "{name}: line 8: history: cannot use more than one of -anrw\n"
            ),
            name = name
        )
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn history_append_without_histfile_reports_failure_and_continues() {
    // Fixture setup: HISTFILE explicitly removed (unset). GNU 5.3.20
    // measured: with HISTFILE unset — and equally with HISTFILE set to
    // the empty string — `history -a` reports
    // `history: HISTFILE: parameter null or not set` and the script
    // continues (rubash#2175; the old `filename not specified` wording
    // is not a GNU 5.3.20 message on either path).
    let output = crate::rubash_command()
        .env_remove("HISTFILE")
        .arg("-c")
        .arg("echo pre; history -a; echo AFTER")
        .output()
        .expect("run history append without HISTFILE probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "pre\nAFTER\n");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("history: HISTFILE: parameter null or not set"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn c_command_multiline_set_h_enables_history_expansion() {
    // GNU shell.c run_one_command -> parse_and_execute reads a `-c`
    // string line-by-line; bashhist.c pre_process_line applies history
    // expansion to each line AS IT IS READ, so a `set -o history` +
    // `set -H` on earlier lines takes effect for later lines. The whole
    // first line is read before `set -H` runs, so a single-line
    // `;`-joined command keeps `!!` literal.
    let output = crate::rubash_command()
        .arg("-c")
        .arg("set -o history\nset -H\necho alpha\necho !!")
        .output()
        .expect("run -c history expansion probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "alpha\necho alpha\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "echo echo alpha\n");

    let output = crate::rubash_command()
        .arg("-c")
        .arg("set -o history; set -H; echo alpha; echo !!")
        .output()
        .expect("run -c single-line history probe");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "alpha\n!!\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}
