use super::super::*;

fn executor_with(spec: &str) -> Executor {
    let mut executor = Executor::new();
    run_source(&mut executor, spec, false);
    executor
}

fn state(buffer: &str) -> EditState {
    EditState {
        buffer: buffer.to_string(),
        cursor: buffer.len(),
        ..Default::default()
    }
}

/// rubash#2905: TAB in the standalone editor used to fall
/// through to the inert catch-all (the #1722 residual), so no
/// completion ever ran interactively. The attempt now runs and
/// inserts the common prefix.
#[test]
fn tab_inserts_common_prefix_without_display() {
    let mut executor = executor_with("_f() { COMPREPLY=(apple apricot); }; complete -F _f f");
    let mut st = state("f a");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f ap");
    assert_eq!(st.cursor, 4);
    assert!(st.completion_display.is_none());
}

#[test]
fn tab_unique_match_appends_space() {
    let mut executor = executor_with("_f() { COMPREPLY=(apple); }; complete -F _f f");
    let mut st = state("f a");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f apple ");
    assert_eq!(st.cursor, 8);
}

/// pcomplete.c:1156 gen_command_matches keeps the backslash and the
/// newline in the same candidate. The list renders it in caret notation.
#[test]
fn command_completion_preserves_escaped_newlines() {
    let mut executor = executor_with(
        r#"emit() { printf '%s\n' 'line\' 'two' 'long'; }
           complete -C emit f
           bind 'set completion-display-width 0'"#,
    );
    let mut st = state("f l");
    apply_edit_char(&mut executor, &mut st, '\t');
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f l");
    assert_eq!(
        st.completion_display.unwrap(),
        format!("line\\^Jtwo{}long", gnu_match_list_eol())
    );

    let mut executor = executor_with(
        r#"emit() { printf '%s\n' 'line\' 'two'; }
           complete -C emit f"#,
    );
    let mut st = state("f line");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f line\\\ntwo ");
    assert_eq!(st.cursor, st.buffer.len());
}

/// complete.def:767 array_from_argv receives matches, including their
/// prefix and suffix, without another split at the embedded newline.
#[test]
fn compgen_array_preserves_candidate_boundaries() {
    let executor = executor_with(
        r#"emit() { printf '%s\n' 'line\' 'two' '' 'long'; }
           compgen -V matches -P '<' -S '>' -C emit l 2>/dev/null
           count=${#matches[@]}
           first=${matches[0]}
           second=${matches[1]}"#,
    );
    assert_eq!(executor.get_env("count"), Some("2"));
    assert_eq!(executor.get_env("first"), Some("<line\\\ntwo>"));
    assert_eq!(executor.get_env("second"), Some("<long>"));
}

#[test]
fn function_completion_renders_newline_without_changing_the_edit_buffer() {
    let mut executor = executor_with(r#"_f() { COMPREPLY=($'ab\ncd'); }; complete -F _f f"#);
    let mut st = state("f ab");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f ab\ncd ");
    assert_eq!(
        crate::console_readline::redraw_line("$ ", &st.buffer, st.cursor),
        "\r$ f ab^Jcd \x1b[K\r\x1b[11C"
    );
    #[cfg(unix)]
    assert_eq!(
        crate::console_readline::back_over("\ncd "),
        "\x08".repeat(5)
    );
}

/// The second consecutive TAB stages the match list (one per
/// line at this width) without touching the buffer.
#[test]
fn second_tab_stages_match_list() {
    let mut executor =
        executor_with("_f() { COMPREPLY=(apple apricot); }; complete -F _f f; COLUMNS=10");
    let mut st = state("f a");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f ap");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f ap");
    let want = format!("apple{}apricot", gnu_match_list_eol());
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
}

/// The match-list line terminator as the staged text must carry
/// it, byte-exact per platform: the GNU readline WIRE bytes with
/// the tty's ONLCR expansion undone. lib/readline/complete.c:1594
/// rl_display_match_list ends every listed line with rl_crlf()
/// (terminal.c:845 — a bare `\n` on a termios system), and
/// prepare_terminal_settings (rltty.c:515) leaves c_oflag alone,
/// so the kernel's ONLCR supplies the CR: exactly one `\r\n` per
/// listed line on the wire (WSL bash 5.3.20, raw pty, `cat pe` TAB
/// -> `\r\nperl/\r\nperldoc/\r\n`). A literal `\r\n` in the list
/// doubles the carriage return (`\r\r\n`; rubash#4685 — the #2905
/// bash-completion battery read an empty item between every pair
/// of candidates). The Windows console has no output
/// post-processing, so the explicit `\r\n` stays there.
fn gnu_match_list_eol() -> &'static str {
    if cfg!(windows) {
        "\r\n"
    } else {
        "\n"
    }
}

/// rubash#4685: one listed candidate per line (display width 0, or
/// a terminal too narrow for columns) is joined with the GNU
/// terminator above.
#[test]
fn match_list_eol_matches_gnu_wire_bytes() {
    for spec in [
        "_f() { COMPREPLY=(a1 b1 c1); }; complete -F _f f; COLUMNS=4",
        "_f() { COMPREPLY=(a1 b1 c1); }; complete -F _f f; bind 'set completion-display-width 0'",
    ] {
        let mut executor = executor_with(spec);
        let mut st = state("f ");
        apply_edit_char(&mut executor, &mut st, '\t');
        apply_edit_char(&mut executor, &mut st, '\t');
        let display = st.completion_display.expect("match list staged");
        let eol = gnu_match_list_eol();
        assert_eq!(display, format!("a1{eol}b1{eol}c1"), "spec: {spec}");
        if !cfg!(windows) {
            assert!(
                !display.contains('\r'),
                "POSIX list must not embed literal CRs (ONLCR would double them): {display:?}"
            );
        }
    }
}

/// rubash#4685: the column layout (complete.c:1594, items down
/// each column, rows padded to the column width) joins its ROWS
/// with the same GNU terminator.
#[test]
fn match_list_column_rows_use_gnu_eol() {
    let mut executor =
        executor_with("_f() { COMPREPLY=(a1 a2 a3 a4 a5); }; complete -F _f f; COLUMNS=12");
    let mut st = state("f ");
    apply_edit_char(&mut executor, &mut st, '\t');
    apply_edit_char(&mut executor, &mut st, '\t');
    let display = st.completion_display.expect("match list staged");
    let eol = gnu_match_list_eol();
    assert_eq!(display, format!("a1  a3  a5{eol}a2  a4"));
}

/// rubash#2905 rework (CWE-78): with no governing compspec,
/// the filename fallback inserted candidates UNQUOTED, so a
/// file named `x;id;#` completed verbatim and Enter ran the
/// embedded command. Filename quoting keys off the attempt's
/// filename intent; the metacharacters take backslashes.
#[test]
fn tab_quotes_metachar_filename_without_compspec() {
    let dir = std::env::temp_dir().join(format!("rubash2905-cwe78-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("x;id;#"), "FILECONTENT").unwrap();
    let mut executor = executor_with("");
    // The `cd` operand is a shell word: a native Windows
    // path's backslashes would be eaten as escapes, so hand
    // `cd` the forward-slash form (accepted on every OS).
    let cd_arg = dir.display().to_string().replace('\\', "/");
    run_source(&mut executor, &format!("cd {}", cd_arg), false);
    let mut st = state("cat x");
    apply_edit_char(&mut executor, &mut st, '\t');
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(st.buffer, "cat x\\;id\\;# ");
}

/// The -o noquote opt-out still wins over filename intent:
/// with -o filenames -o noquote the insertion stays raw.
#[test]
fn noquote_keeps_filename_insertion_raw() {
    let mut executor =
        executor_with("_f() { COMPREPLY=('a;b'); }; complete -F _f -o filenames -o noquote f");
    let mut st = state("f a");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f a;b ");
}

/// rubash#2905 rework: the directory stat for a kind-less
/// candidate resolves against the SESSION cwd, not the
/// process cwd (which in this test is the crate root, where
/// `thedir` does not exist).
#[test]
fn directory_stat_uses_session_cwd() {
    let dir = std::env::temp_dir().join(format!("rubash2905-cwd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("thedir")).unwrap();
    let mut executor = executor_with("_f() { COMPREPLY=(thedir); }; complete -F _f -o filenames f");
    // The `cd` operand is a shell word: a native Windows
    // path's backslashes would be eaten as escapes, so hand
    // `cd` the forward-slash form (accepted on every OS).
    let cd_arg = dir.display().to_string().replace('\\', "/");
    run_source(&mut executor, &format!("cd {}", cd_arg), false);
    let mut st = state("f t");
    apply_edit_char(&mut executor, &mut st, '\t');
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(st.buffer, "f thedir/");
}

/// rubash#4686: a word inside an unclosed quote is completed the way
/// readline does it (lib/readline/complete.c:1137 _rl_find_completion_word,
/// :1867 insert_match, :1924 append_to_match): the typed opening quote
/// stays, the match goes in after it in that quote's style, and a single
/// match gets the closing quote. Expected lines are GNU 5.3.20's on a
/// raw pty; the first is bash-completion's test_unit_compgen_filedir
/// test_9 (`f 'a$b/` + TAB). `-o filenames` is what the filedir
/// completion asks for (`compopt -o filenames`), and with it readline
/// quotes the match.
#[test]
fn tab_in_open_quote_single_keeps_the_quote_and_closes_after_the_match() {
    let mut executor =
        executor_with("_f() { COMPREPLY=('a$b/h'); }; complete -F _f -o filenames f");
    let mut st = state("f 'a$b/");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 'a$b/h' ");
    assert_eq!(st.cursor, st.buffer.len());
}

/// A match with nothing to quote goes in unquoted and the closing quote
/// follows it (test_11: `f "ab/` → `f "ab/e" `).
#[test]
fn tab_in_open_quote_double_inserts_a_plain_match_and_closes() {
    let mut executor = executor_with("_f() { COMPREPLY=(ab/e); }; complete -F _f -o filenames f");
    let mut st = state("f \"ab/");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f \"ab/e\" ");
    assert_eq!(st.cursor, st.buffer.len());
}

/// The typed quote's style quotes a match that needs it: inside `"`
/// sh_double_quote (test_12 `f "a b/` → `f "a b/i" `, test_23
/// `f "a\"b/` → `f "a\"b/d" `), and a `$` in the match stays live in
/// the double quotes (COMPLETE_DQUOTE2; GNU `f "a$b/h` + TAB →
/// `f "a$b/h" `).
#[test]
fn tab_in_open_quote_double_quotes_the_match_in_double_quotes() {
    let mut executor =
        executor_with("_f() { COMPREPLY=('a b/i'); }; complete -F _f -o filenames f");
    let mut st = state("f \"a b/");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f \"a b/i\" ");

    let mut executor =
        executor_with("_f() { COMPREPLY=('a\"b/d'); }; complete -F _f -o filenames f");
    let mut st = state("f \"a\\\"b/");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f \"a\\\"b/d\" ");

    let mut executor =
        executor_with("_f() { COMPREPLY=('a$b/h'); }; complete -F _f -o filenames f");
    let mut st = state("f \"a$b/h");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f \"a$b/h\" ");
}

/// A single directory match goes in by its name and gets `/` after the
/// closing quote — never a space (complete.c:1955-1967, the directory
/// arm inserts only the slash). GNU: `f 'a$b` + TAB → `f 'a$b'/`,
/// `f 'ab` + TAB → `f 'ab/`.
#[test]
fn tab_directory_in_open_quote_gets_a_slash_after_the_match() {
    let dir = std::env::temp_dir().join(format!("rubash4686-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["a$b", "ab"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let mut executor = executor_with("_f() { COMPREPLY=('a$b'); }; complete -F _f -o filenames f");
    let cd_arg = dir.display().to_string().replace('\\', "/");
    run_source(&mut executor, &format!("cd {cd_arg}"), false);
    let mut st = state("f 'a$b");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 'a$b'/");
    assert_eq!(st.cursor, st.buffer.len());

    let mut executor = executor_with("_f() { COMPREPLY=(ab); }; complete -F _f -o filenames f");
    run_source(&mut executor, &format!("cd {cd_arg}"), false);
    let mut st = state("f 'ab");
    apply_edit_char(&mut executor, &mut st, '\t');
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(st.buffer, "f 'ab/");
    assert_eq!(st.cursor, st.buffer.len());
}

/// `-o nospace` closes the quote and appends nothing (GNU:
/// `f 'a$b/h` + TAB with nospace → `f 'a$b/h'`).
#[test]
fn tab_nospace_in_open_quote_closes_the_quote_only() {
    let mut executor = executor_with(
        "_f() { compopt -o nospace; COMPREPLY=('a$b/h'); }; complete -F _f -o filenames f",
    );
    let mut st = state("f 'a$b/h");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 'a$b/h'");
}

/// An ambiguous attempt inserts the common denominator into the still
/// open quote — quoted, closing quote cut (bashline.c
/// `bash_quote_filename`, MULT_MATCH; GNU: `f 'qq/q` + TAB → `f 'qq/q `
/// and the list) — and an empty one leaves the typed quote alone (GNU:
/// `f '` + TAB → line as is).
#[test]
fn tab_ambiguous_in_open_quote_inserts_the_denominator_or_nothing() {
    let mut executor =
        executor_with("_f() { COMPREPLY=('qq/q 1' 'qq/q 2'); }; complete -F _f -o filenames f");
    let mut st = state("f 'qq/q");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 'qq/q ");
    assert_eq!(st.cursor, st.buffer.len());

    let mut executor = executor_with("_f() { COMPREPLY=(ab brackets); }; complete -F _f f");
    let mut st = state("f '");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f '");
    assert_eq!(st.cursor, 3);
}

/// Text after the cursor survives, and a closing quote already on the
/// line is not doubled (complete.c:1890-1892). GNU: `f 'a$b/e' x` with
/// the cursor on the closing quote stays as is; `f 'a$b/ x` with the
/// cursor after the slash becomes `f 'a$b/h' x`.
#[test]
fn tab_in_open_quote_keeps_the_rest_of_the_line() {
    let mut executor =
        executor_with("_f() { COMPREPLY=('a$b/e'); }; complete -F _f -o filenames f");
    let mut st = state("f 'a$b/e' x");
    st.cursor = "f 'a$b/e".len();
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 'a$b/e' x");
    assert_eq!(st.cursor, "f 'a$b/e".len());

    let mut executor =
        executor_with("_f() { COMPREPLY=('a$b/h'); }; complete -F _f -o filenames f");
    let mut st = state("f 'a$b/ x");
    st.cursor = "f 'a$b/".len();
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 'a$b/h' x");
    assert_eq!(st.cursor, "f 'a$b/h'".len());
}

/// rubash#4686, end to end through the engine: a completion function
/// that hands `compgen -f` the spelling of the current word
/// bash-completion's `_comp_compgen_filedir` builds (`printf %q`, the
/// leading `'` of a single-quoted word stripped; matches collected
/// with `compgen -V`). GNU 5.3.20, raw pty: `f "q b/` + TAB →
/// `f "q b/i" `; `f "q\$b/` + TAB → `f "q$b/h" `; `f 'q$b/` + TAB →
/// `f 'q$b/h' `.
#[test]
fn tab_compgen_for_an_open_quote_word_matches_through_the_completion_function() {
    let dir = std::env::temp_dir().join(format!("rubash4686-compgen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (sub, file) in [("q b", "i"), ("q$b", "h")] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        std::fs::write(dir.join(sub).join(file), "x").unwrap();
    }
    let mut executor = executor_with(
        "_g() { local cur=$2 q; if [[ $cur == \\'* ]]; then q=${cur:1}; else printf -v q %q \"$cur\"; fi; \
         COMPREPLY=(); compgen -V COMPREPLY -f -- \"$q\"; compopt -o filenames; }; \
         complete -F _g g",
    );
    let cd_arg = dir.display().to_string().replace('\\', "/");
    run_source(&mut executor, &format!("cd {cd_arg}"), false);
    for (typed, completed) in [
        ("g \"q b/", "g \"q b/i\" "),
        ("g \"q\\$b/", "g \"q$b/h\" "),
        ("g 'q$b/", "g 'q$b/h' "),
    ] {
        let mut st = state(typed);
        apply_edit_char(&mut executor, &mut st, '\t');
        assert_eq!(st.buffer, completed, "{typed:?} + TAB");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// rubash#2905 rework: cursor movement is by code point.
/// Byte-wise movement landed inside `é` and the next repaint
/// (or TAB) panicked on the non-boundary slice.
#[test]
fn cursor_moves_by_code_point_over_multibyte() {
    let mut executor = executor_with("");
    let mut st = state("f \u{e9}");
    assert_eq!(st.cursor, 4);
    // ESC [ D (Left)
    apply_edit_char(&mut executor, &mut st, '\x1b');
    apply_edit_char(&mut executor, &mut st, '[');
    apply_edit_char(&mut executor, &mut st, 'D');
    assert_eq!(st.cursor, 2);
    // C-f / C-b are code-point moves too.
    apply_edit_char(&mut executor, &mut st, '\x06');
    assert_eq!(st.cursor, 4);
    apply_edit_char(&mut executor, &mut st, '\x02');
    assert_eq!(st.cursor, 2);
    // Typing and TAB at the boundary-safe point must not panic.
    apply_edit_char(&mut executor, &mut st, 'x');
    assert_eq!(st.buffer, "f x\u{e9}");
    apply_edit_char(&mut executor, &mut st, '\t');
}

/// rubash#2905 rework: `complete` bound to a non-TAB key
/// still lists on the second consecutive press — the chain
/// flag must survive the key sequence's introducer chars.
#[test]
fn bound_complete_key_lists_on_second_press() {
    let mut executor = executor_with(
        "_f() { COMPREPLY=(apple apricot); }; complete -F _f f; COLUMNS=10; bind '\"\\e?\": complete'",
    );
    let mut st = state("f a");
    apply_edit_char(&mut executor, &mut st, '\x1b');
    apply_edit_char(&mut executor, &mut st, '?');
    assert_eq!(st.buffer, "f ap");
    assert!(st.completion_display.is_none());
    apply_edit_char(&mut executor, &mut st, '\x1b');
    apply_edit_char(&mut executor, &mut st, '?');
    let want = format!("apple{}apricot", gnu_match_list_eol());
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
}

#[test]
fn word_span_covers_plain_and_gap_words() {
    let breaks = crate::builtins::complete::DEFAULT_COMP_WORDBREAKS;
    assert_eq!(
        crate::builtins::complete::completion_word_span("f ab/", 5, breaks),
        (2, 5)
    );
    assert_eq!(
        crate::builtins::complete::completion_word_span("f a", 3, breaks),
        (2, 3)
    );
    assert_eq!(
        crate::builtins::complete::completion_word_span("f ", 2, breaks),
        (2, 2)
    );
    assert_eq!(
        crate::builtins::complete::completion_word_span("", 0, breaks),
        (0, 0)
    );
}

/// The replaced range starts PAST an unquoted word-break character
/// (lib/readline/complete.c:1137 _rl_find_completion_word: "If we
/// are at an unquoted word break, then advance past it"), even
/// though the COMP_WORDS split reports that break token as the
/// current word on an abutting boundary (`f a=` -> [f a =],
/// COMP_CWORD 2 — GNU bash 5.3.20 and 5.2.21, matched by
/// split_for_completion). A quoted or escaped break character is
/// word content.
#[test]
fn word_span_starts_past_a_word_break_run() {
    let breaks = crate::builtins::complete::DEFAULT_COMP_WORDBREAKS;
    let span = crate::builtins::complete::completion_word_span;
    // on, inside, or right after a break run: the empty text at the cursor
    assert_eq!(span("f a=", 4, breaks), (4, 4));
    assert_eq!(span("f a==", 5, breaks), (5, 5));
    assert_eq!(span("f a==b", 4, breaks), (4, 4));
    assert_eq!(span("f a=b", 4, breaks), (4, 4));
    // past the run: the word after it
    assert_eq!(span("f a=b", 5, breaks), (4, 5));
    // quoted / escaped break characters are word content
    assert_eq!(span("f \"a=\"", 6, breaks), (2, 6));
    assert_eq!(span("f \"=\"", 5, breaks), (2, 5));
    assert_eq!(span("f '='", 5, breaks), (2, 5));
    assert_eq!(span("f \\=", 4, breaks), (2, 4));
    assert_eq!(span("f a\\=b", 6, breaks), (2, 6));
}

/// rubash#2905 battery: the five `fio` faces (`fio --unlink=`,
/// `--kb_base=`, `--crctest=`, `--debug=`, `--ioengine=` + TAB) came
/// back `<CompletionResult []>` after a 30 s pexpect timeout. The
/// editor replaced the split's current-word token — the `=` itself
/// — with the candidates' common prefix, so the `=` vanished from
/// the edit line and the suite's re-prompt regex never matched.
/// GNU readline keeps the break character in all three insertion
/// shapes (WSL bash 5.3.20, raw pty, `_f` + TAB on `f a=`):
/// ambiguous (0 1) -> line unchanged, list shown; unique (x) ->
/// `f a=x `; common prefix (abc abd) -> `f a=ab`.
#[test]
fn tab_after_word_break_char_keeps_the_break_char() {
    // Ambiguous: nothing is inserted, the break character stays.
    let mut executor = executor_with("_f() { COMPREPLY=(0 1); }; complete -F _f f; COLUMNS=240");
    let mut st = state("f a=");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f a=");
    assert_eq!(st.cursor, 4);
    // Unique: the match is inserted AFTER the break character.
    let mut executor = executor_with("_f() { COMPREPLY=(x); }; complete -F _f f; COLUMNS=240");
    let mut st = state("f a=");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f a=x ");
    assert_eq!(st.cursor, 6);
    // Common prefix: extended in place, after the break character.
    let mut executor =
        executor_with("_f() { COMPREPLY=(abc abd); }; complete -F _f f; COLUMNS=240");
    let mut st = state("f a=");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f a=ab");
    assert_eq!(st.cursor, 6);
}

/// rubash#2905 battery: an ambiguous attempt whose candidates share no
/// prefix with the typed word deleted the word outright (`f 42,` +
/// TAB with `0 1 2` gave `f `; `kcov -l 42,` likewise) and the
/// suite's re-prompt regex timed out on the repaint. GNU readline
/// edits the line only on its own terms (lib/readline/complete.c:2163
/// rl_complete_internal): with the list shown at once (`!`/`@`), the
/// lowest common denominator is inserted only when it is at least as
/// long as the typed text (`mlen >= tlen`); on a plain TAB it is
/// inserted when non-empty, and an empty one over a non-empty word is
/// the word itself (complete.c:1453 compute_lcd_of_matches). GNU
/// bytes, WSL bash 5.3.20 raw pty, `_f` + TAB on `f 42,`:
///   show-all-if-ambiguous, `0 1 2` | `ab ac` | `42x 42y`: line
///     unchanged, list shown
///   show-all-if-unmodified, `0 1 2`: line unchanged, list shown
///   plain TAB, `0 1 2`: the first TAB leaves `f 42,` (bell), the
///     second lists; plain TAB, `ab ac`: `f a` (the denominator `a`
///     replaces the word).
#[test]
fn ambiguous_list_never_deletes_the_typed_word() {
    const SHOW_ALL: &str =
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'";
    const PLAIN_TAB: &str =
        "bind 'set show-all-if-ambiguous off'; bind 'set completion-display-width 0'";
    let eol = gnu_match_list_eol();
    for (reply, list) in [
        ("0 1 2", format!("0{eol}1{eol}2")),
        ("ab ac", format!("ab{eol}ac")),
        ("42x 42y", format!("42x{eol}42y")),
    ] {
        let mut executor = executor_with(&format!(
            "_f() {{ COMPREPLY=({reply}); }}; complete -F _f f; {SHOW_ALL}"
        ));
        let mut st = state("f 42,");
        apply_edit_char(&mut executor, &mut st, '\t');
        assert_eq!(st.buffer, "f 42,", "show-all, {reply}");
        assert_eq!(st.cursor, 5, "show-all, {reply}");
        assert_eq!(
            st.completion_display.as_deref(),
            Some(list.as_str()),
            "show-all, {reply}"
        );
    }
    // show-all-if-unmodified alone: `@`, the same length rule.
    let mut executor = executor_with(
        "_f() { COMPREPLY=(0 1 2); }; complete -F _f f; \
         bind 'set show-all-if-ambiguous off'; bind 'set show-all-if-unmodified on'; \
         bind 'set completion-display-width 0'",
    );
    let mut st = state("f 42,");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 42,");
    let want = format!("0{eol}1{eol}2");
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
    // A plain TAB: nothing inserted, nothing listed; the second TAB lists.
    let mut executor = executor_with(&format!(
        "_f() {{ COMPREPLY=(0 1 2); }}; complete -F _f f; {PLAIN_TAB}"
    ));
    let mut st = state("f 42,");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 42,");
    assert_eq!(st.cursor, 5);
    assert_eq!(st.completion_display, None);
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f 42,");
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
    // A plain TAB with a non-empty denominator: it replaces the word.
    let mut executor = executor_with(&format!(
        "_f() {{ COMPREPLY=(ab ac); }}; complete -F _f f; {PLAIN_TAB}"
    ));
    let mut st = state("f 42,");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "f a");
    assert_eq!(st.cursor, 3);
    assert_eq!(st.completion_display, None);
}

#[test]
fn issue4691_printable_part_matches_readline_rules() {
    assert_eq!(completion_printable_part("plain"), "plain");
    assert_eq!(completion_printable_part("/"), "/");
    assert_eq!(completion_printable_part("//"), "/");
    assert_eq!(completion_printable_part("a/"), "a/");
    assert_eq!(completion_printable_part("/a/"), "a/");
    assert_eq!(completion_printable_part("xz/a"), "a");
    assert_eq!(completion_printable_part("xz/a/"), "a/");
    assert_eq!(
        completion_printable_part("-Ishared/default/bar bar.d/"),
        "bar bar.d/"
    );
    assert_eq!(completion_printable_part("-Ishared/default/foo.d"), "foo.d");
}

#[test]
fn issue4691_filename_completion_display_strips_dir_prefix() {
    let mut executor = executor_with(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; complete -o filenames -W 'xz/a/ xz/bashcomp.lzma xz/bashcomp.xz' xc",
    );
    let mut st = state("xc xz/");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "xc xz/");
    let eol = gnu_match_list_eol();
    let want = format!("a/{eol}bashcomp.lzma{eol}bashcomp.xz");
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
}

#[test]
fn issue4691_non_filename_completion_display_keeps_full_text() {
    let mut executor = executor_with(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; complete -W 'xz/a xz/b' xc",
    );
    let mut st = state("xc xz/");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "xc xz/");
    let want = format!("xz/a{}xz/b", gnu_match_list_eol());
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
}

#[test]
fn issue4691_filename_completion_keeps_duplicate_basenames_from_distinct_dirs() {
    let mut executor = executor_with(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; complete -o filenames -W 'dir1/a dir2/a' xc",
    );
    let mut st = state("xc d");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "xc dir");
    let want = format!("a{}a", gnu_match_list_eol());
    assert_eq!(st.completion_display.as_deref(), Some(want.as_str()));
}

#[test]
fn tab_unique_match_before_tail_does_not_append_space() {
    let mut executor = executor_with("complete -W apple fruit");
    let mut st = state("fruit aX");
    st.cursor -= 1;
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "fruit appleX");
    assert_eq!(st.cursor, "fruit apple".len());
}

#[test]
fn tab_directory_mark_respects_point_and_readline_variable() {
    let mut executor = executor_with("complete -o filenames -W scripts folder");
    let mut st = state("folder sc/");
    st.cursor -= 1;
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, "folder scripts/");
    assert_eq!(st.cursor, "folder scripts".len());

    run_source(&mut executor, "bind 'set mark-directories off'", false);
    for prefix in ["folder ", "folder '"] {
        let mut st = state(&format!("{prefix}sc"));
        apply_edit_char(&mut executor, &mut st, '\t');
        assert_eq!(st.buffer, format!("{prefix}scripts"));
        assert_eq!(st.cursor, st.buffer.len());
    }
}

#[test]
fn tab_quotes_both_brackets_once_filename_quoting_is_triggered() {
    let mut executor = executor_with("_f() { COMPREPLY=('[x]'); }; complete -o filenames -F _f f");
    let mut st = state(r"f \[x");
    apply_edit_char(&mut executor, &mut st, '\t');
    assert_eq!(st.buffer, r"f \[x\] ");
}

#[test]
fn completion_helper_empty_option_slice_supplies_no_argument() {
    // bash-completion's _comp_split caller forwards all but its final
    // parameter. A separate quoted empty string must still survive.
    let executor = executor_with(
        r#"capture() { result="$#:$*"; }
           forward() { capture "${@:1:$#-1}" arr "${@:$#}"; }
           forward data; empty=$result
           forward -l data; options=$result
           set -- a b
           capture "${@:9}"; beyond=$result
           capture ''"${@:1:0}"; adjacent=$result
           capture "${*:1:0}"; star=$result"#,
    );
    for (name, expected) in [
        ("empty", "2:arr data"),
        ("options", "3:-l arr data"),
        ("beyond", "0:"),
        ("adjacent", "1:"),
        ("star", "1:"),
    ] {
        assert_eq!(executor.env_vars()[name], expected, "{name}");
    }
}
