use super::*;
use crate::executor::assignment_helpers::is_expand_fast_literal_word;

fn parse_one(src: &str) -> crate::parser::CommandNode {
    let tokens = crate::lexer::tokenize(src);
    let ast = crate::parser::parse(&tokens);
    assert_eq!(ast.commands.len(), 1, "{src:?} should parse to one command");
    ast.commands.into_iter().next().unwrap()
}

/// rubash#2493: GNU closes a brace group through
/// print_cmd.c:693-728 print_group_command's `semicolon()'
/// (print_cmd.c:1520-1530), which prints NOTHING after a body
/// ending `... &' — only a newline_list may follow `&'
/// (parse.y:1275/1290). The brace, coproc-body and nested
/// function-definition renderers emitted `... &; }' —
/// unparseable — so every respawned async child whose prelude
/// carried a function with the modernish die trap's
/// `{ { ...; } & } 8<&0' died at parse. Pin the newline spellings
/// (the #294 convention) for all three closers.
#[test]
fn closers_after_trailing_background_take_newline_not_semicolon() {
    // Brace group whose last body command is backgrounded.
    let cmd = parse_one("{ { echo hi; } & } 8<&0");
    let text = bash_command_source_text(&cmd);
    assert!(
        text.contains("&\n}"),
        "brace closer must be a newline after `&': {text:?}"
    );
    assert!(!text.contains("&;"), "brace closer corrupted: {text:?}");

    // coproc body ending in a background command.
    let cmd = parse_one("coproc C { echo hi & }");
    let text = bash_command_source_text(&cmd);
    assert!(
        text.contains("&\n}"),
        "coproc closer must be a newline after `&': {text:?}"
    );
    assert!(!text.contains("&;"), "coproc closer corrupted: {text:?}");

    // A nested function definition whose body ends in `&'.
    let cmd = parse_one("g() { echo hi & }");
    let text = bash_command_source_text(&cmd);
    assert!(
        text.contains("&\n}"),
        "function-def closer must be a newline after `&': {text:?}"
    );
    assert!(
        !text.contains("&;"),
        "function-def closer corrupted: {text:?}"
    );

    // The non-`&' spelling is unchanged: `; }' after a plain body.
    let cmd = parse_one("{ echo hi; }");
    assert_eq!(bash_command_source_text(&cmd), "{ echo hi; }");
}

/// The fast render must agree byte-for-byte with the full renderer on
/// every admitted shape (including dispatch verbs whose expansion is
/// unaffected: `command`, `builtin`, `eval`, `declare`, `export`,
/// `unset`, `test`), and must decline every shape the full renderer
/// could treat specially (quotes, substitutions, assignments,
/// redirects, compound forms, case — the head special-case stays on
/// the slow path).
#[test]
fn literal_render_matches_full_renderer() {
    let admitted = [
        "[ 1 -eq 2 ]",
        "test 1 -eq 2",
        "true",
        ":",
        "true 1 2 3",
        "echo a b c",
        "command true",
        "builtin echo hi",
        "declare -a foo",
        "export foo",
        "unset foo",
        "eval true",
        "wait",
        "echo -n x",
        "printf %s x",
    ];
    for src in admitted {
        let cmd = parse_one(src);
        let fast =
            try_render_literal_command(&cmd).unwrap_or_else(|| panic!("{src:?} should admit"));
        assert_eq!(fast, bash_command_source_text(&cmd), "{src:?} fast != slow");
    }
    let declined = [
        "[ $x -eq 2 ]",
        "[ \"a\" = b ]",
        "echo a$b",
        "echo a b > out",
        "A=1 true",
        "echo $(date)",
        "echo `date`",
        "echo 'a b'",
        "echo \"a b\"",
        "for i in 1 2; do echo $i; done",
        "echo a{b,c}",
        "echo ~",
        "echo *",
    ];
    for src in declined {
        let cmd = parse_one(src);
        assert!(
            try_render_literal_command(&cmd).is_none(),
            "{src:?} should fall through"
        );
    }
    // Admission requires raw == word for every word.
    for word in ["[", "1", "-eq", "2", "]", "true", "="] {
        assert!(is_expand_fast_literal_word(word), "{word:?} should admit");
    }
}

/// The raw-join twin must agree byte-for-byte with the full renderer on
/// every admitted shape (unquoted `$name` words print as their raw
/// source), and must decline everything the full renderer could treat
/// specially (quotes, `$(`/backtick spans, assignments, redirects,
/// compound forms, raw/word mismatches).
#[test]
fn raw_join_render_matches_full_renderer() {
    let admitted = [
        "export BK_V$i=x",
        "unset BK_V$i",
        "export A$B C$D",
        "echo a$b c",
        "export X=1 Y=2",
        "unset foo bar",
    ];
    for src in admitted {
        let cmd = parse_one(src);
        let fast =
            try_render_raw_join_command(&cmd).unwrap_or_else(|| panic!("{src:?} should admit"));
        assert_eq!(fast, bash_command_source_text(&cmd), "{src:?} fast != slow");
    }
    let declined = [
        "echo a$b > out",
        "A=1 true",
        "echo $(date)",
        "echo `date`",
        "echo 'a b'",
        "echo \"a b\"",
        "for i in 1 2; do echo $i; done",
        "echo a | cat",
    ];
    for src in declined {
        let cmd = parse_one(src);
        assert!(
            try_render_raw_join_command(&cmd).is_none(),
            "{src:?} should fall through"
        );
    }
    // Subscript operands: whichever bucket they land in, the render
    // must agree with the full renderer.
    for src in ["export X[$i]=v", "unset 'a b'", "export A=\"x y\""] {
        let cmd = parse_one(src);
        if let Some(fast) = try_render_raw_join_command(&cmd) {
            assert_eq!(fast, bash_command_source_text(&cmd), "{src:?} fast != slow");
        }
    }
}

/// rubash#3539: a simple command's OWN redirections print through the
/// shared print_redirection owner (print_cmd.c:1150,
/// ast_print::print_redirection_text) — fd duplication/move/close
/// spelled the GNU way with both descriptors, `&>`/`&>>` kept whole,
/// `<>`/`>|` preserved, numbered and `{var}` fds rendered, every
/// entry in list order, and the redirectee word printed raw (quotes
/// intact). Expected strings measured on WSL GNU Bash 5.3.x via
/// `trap 'printf "%s\n" "$BASH_COMMAND"' DEBUG`.
#[test]
fn simple_command_redirects_print_gnu_forms() {
    let cases = [
        // r_duplicating_* / r_move_* / r_close_this print BOTH fds.
        ("echo a >&2 2>/dev/null", "echo a 1>&2 2> /dev/null"),
        ("echo j >&2", "echo j 1>&2"),
        ("echo k 2>&1", "echo k 2>&1"),
        ("echo i 0<&0", "echo i 0<&0"),
        ("echo b <&3 3</dev/null", "echo b 0<&3 3< /dev/null"),
        ("echo g 3>&2-", "echo g 3>&2-"),
        ("echo a >&2-", "echo a 1>&2-"),
        ("echo c <&-", "echo c 0>&-"),
        ("echo m 2>&- >&-", "echo m 2>&- 1>&-"),
        (
            "echo o 1>&2- 2>&- 0<&- 3<&0-",
            "echo o 1>&2- 2>&- 0>&- 3<&0-",
        ),
        // &>/&>> stay single operators — never split into 1> + 2>>.
        ("echo l &>/dev/null", "echo l &> /dev/null"),
        ("echo n &>>/dev/null", "echo n &>> /dev/null"),
        // Numbered fds and {var} dynamic fds are own redirects too.
        ("echo h 3>/dev/null", "echo h 3> /dev/null"),
        ("echo t 4<>f", "echo t 4<> f"),
        ("exec {v}>>f", "exec {v}>> f"),
        ("exec {v}>&2 {w}<&0", "exec {v}>&2 {w}<&0"),
        // Operator fidelity and source order.
        ("cat 0</dev/null", "cat < /dev/null"),
        ("echo u <> f", "echo u <> f"),
        ("echo v >| f", "echo v >| f"),
        ("echo w >> f", "echo w >> f"),
        ("echo a >f 2>&1", "echo a > f 2>&1"),
        (": < /dev/null 3>&1", ": < /dev/null 3>&1"),
        // The redirectee word prints its raw (quoted) spelling.
        ("echo x > \"my file\"", "echo x > \"my file\""),
        ("echo y > 'a b'", "echo y > 'a b'"),
        ("echo z > $HOME/f", "echo z > $HOME/f"),
        ("echo p >&$v", "echo p >&$v"),
        ("echo s <<< \"hi there\"", "echo s <<< \"hi there\""),
        ("echo q > >(cat > /dev/null)", "echo q > >(cat > /dev/null)"),
        // GNU decodes ANSI-C spans at parse time (parse.y:5566-5575
        // ansiexpand + sh_single_quote), so the redirectee word prints
        // the decoded bytes re-wrapped in single quotes.
        ("echo x > $'a\\tb'", "echo x > 'a\tb'"),
        ("cat <<< $'a\\tb'", "cat <<< 'a\tb'"),
    ];
    for (src, expected) in cases {
        let cmd = parse_one(src);
        assert_eq!(bash_command_source_text(&cmd), expected, "{src:?}");
    }
}

/// rubash#3539, compound arm: a compound node's own redirections
/// print after its body (the make_command_string_internal switch
/// tail, print_cmd.c:374-378) through the same print_redirection
/// owner — list order and operator spellings identical to the
/// simple-command case (the old mirror-field pass reordered the
/// list, which re-parses to different fd bindings). Expected
/// strings measured on WSL GNU Bash 5.3.x `jobs` output.
#[test]
fn compound_command_redirects_print_gnu_forms() {
    let cases = [
        (
            "( : ) 3>/dev/null >/dev/null",
            "( : ) 3> /dev/null > /dev/null",
        ),
        ("{ :; } 2>&1 >/dev/null", "{ :; } 2>&1 > /dev/null"),
        ("( : ) >&- <&-", "( : ) 1>&- 0>&-"),
        ("( : ) <> /dev/null", "( : ) <> /dev/null"),
        ("{ :; } &>/dev/null", "{ :; } &> /dev/null"),
        ("( : ) {v}>/dev/null", "( : ) {v}> /dev/null"),
    ];
    for (src, expected) in cases {
        let cmd = parse_one(src);
        assert_eq!(bash_command_source_text(&cmd), expected, "{src:?}");
    }
}

/// rubash#3539: the serialized text must re-parse to the same
/// redirection semantics — the respawn/-c consumers lex it again,
/// so `>&2` staying fused and `2>&1 >f` keeping order is a
/// correctness requirement, not cosmetics.
#[test]
fn rendered_redirect_text_reparses() {
    for src in [
        "echo a 1>&2 2> /dev/null",
        "echo g 3>&2-",
        "echo l &> /dev/null",
        "exec {v}>> f",
        "( : ) 1>&- 0>&-",
    ] {
        let cmd = parse_one(src);
        assert_eq!(bash_command_source_text(&cmd), src, "{src:?} not stable");
    }
}
