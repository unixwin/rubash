#[cfg(test)]
mod group_text_scans_tests {
    use super::super::{
        fnbody_residuals_advance, stdin_source_has_unclosed_function_delimited_body,
        stdin_source_is_function_signature, stdin_source_text_needs_more, FnBodyResidualState,
        GroupTextScans,
    };

    /// Drive one FnBody delimiter scanner exactly like
    /// GroupTextScans::advance_fnbody (raw line + '\n' per prefix) and
    /// assert the answer equals the oracle's at EVERY prefix.
    fn assert_fnbody_matches_full(lines: &[&str], delim: char) {
        let mut chars: Vec<char> = Vec::new();
        let mut pending = String::new();
        let mut resume = 0usize;
        let mut snapshot = FnBodyResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            chars.push('\n');
            pending.push_str(line);
            pending.push('\n');
            let mut state = snapshot.clone();
            let park = fnbody_residuals_advance(&chars, resume, &mut state, delim, &pending);
            assert_eq!(
                state.is_open(),
                stdin_source_has_unclosed_function_delimited_body(&pending, delim),
                "fnbody {delim} answer at prefix {line_index} of {lines:?} ({pending:?})"
            );
            match park {
                Some(park) => {
                    resume = park.pos;
                    snapshot = park.snapshot;
                }
                None => {
                    resume = chars.len();
                    snapshot = state;
                }
            }
        }
    }

    #[test]
    fn fnbody_incremental_matches_full_required_shapes() {
        // Classic function definitions: the body delimiter holds the group
        // open until its closer arrives.
        for delim in ['{', '('] {
            assert_fnbody_matches_full(&["f() {", "  :", "}"], delim);
            assert_fnbody_matches_full(&["function f {", "  :", "}"], delim);
            assert_fnbody_matches_full(&["f()", "{", "}"], delim);
            // Non-signature prefixes: the delimiter is found but the
            // signature check fails — never open.
            assert_fnbody_matches_full(&["echo {", "a", "}"], delim);
            assert_fnbody_matches_full(&["x=(1", "2)", "y"], delim);
            // Quoted/commented delimiters are not openers.
            assert_fnbody_matches_full(&["f() '#{'", "x", "y"], delim);
            // Deeply nested same-delimiter bodies.
            assert_fnbody_matches_full(&["f() {", "{ {", "} }", "}"], delim);
            // Subshell in the signature area (rejected `(` for the paren
            // scanner, plain text for the brace scanner).
            assert_fnbody_matches_full(&["(a", "b)", "f() {", "}"], delim);
        }
    }

    #[test]
    fn fnbody_incremental_matches_full_park_shapes() {
        // The paren scanner's undecided `(`-followed-by-whitespace tail:
        // prefix 1 accepts the `(` as the body delimiter (EOF decides),
        // prefix 2's `)` flips the rejection and the search restarts fresh
        // from just past it.
        assert_fnbody_matches_full(&["f (", ")", "{ :; }"], '(');
        assert_fnbody_matches_full(&["f (  ", "\t)", "{ :; }"], '(');
        assert_fnbody_matches_full(&["f (", ") { :; }", ""], '(');
        assert_fnbody_matches_full(&["a=1 f (", ")"], '(');
        // The brace scanner has no park (monotone search + depth fold) but
        // must still agree on every shape that CAN flip: a `{` arriving on
        // a later line inside a still-open group.
        assert_fnbody_matches_full(&["f() {", "{", "}"], '{');
        // CRLF-shaped input: the '\r' before '\n' is word data.
        assert_fnbody_matches_full(&["f() {\r", "\r}\r"], '{');
    }

    /// Deterministic LCG so a failure reproduces bit for bit.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    /// Seeded fuzz (>=2000 required; 4000 for parity) over both delimiters.
    #[test]
    fn fnbody_incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "f() ",
            "function f ",
            "{ ",
            "} ",
            "( ",
            ") ",
            "((",
            ")) ",
            "'q'",
            "\"q",
            "q\"",
            "$( ",
            "$(( ",
            "` ",
            "${x}",
            "#c ",
            "case ",
            "esac",
            " in ",
            "; ",
            "&&",
            "|",
            " a ",
            "echo ",
            "x=( ",
            "\\ ",
            "f1 (",
            ") ",
            "name ()",
            " { ",
            "if ",
            "then",
            "fi",
        ];
        let mut rng = Lcg(0x292_0000_0005);
        for case in 0..4000u64 {
            let fragment_count = 2 + (rng.next() % 6) as usize;
            let mut fragments = Vec::with_capacity(fragment_count);
            for _ in 0..fragment_count {
                fragments.push(FRAGMENTS[(rng.next() as usize) % FRAGMENTS.len()]);
            }
            let max_lines = 4.min(fragment_count) as u64;
            let line_count = (1 + (rng.next() % max_lines)) as usize;
            let mut lines: Vec<String> = vec![String::new(); line_count];
            for (i, fragment) in fragments.iter().enumerate() {
                let target = if line_count == 1 {
                    0
                } else {
                    (i * line_count / fragment_count).min(line_count - 1)
                };
                lines[target].push_str(fragment);
            }
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_fnbody_matches_full(&lines, if case % 2 == 0 { '{' } else { '(' });
        }
    }

    /// The whole battery: GroupTextScans::needs_more must equal
    /// stdin_source_text_needs_more (the fresh scan it replaces) at EVERY
    /// appended-line prefix, for both POSIX modes — covering the quotes and
    /// comsub machines re-driven over the pending mirror as well as the
    /// perf9 machines and the fresh-tail probes.
    fn assert_battery_matches_fresh(lines: &[&str], posix: bool) {
        let mut scans = GroupTextScans::new(posix);
        let mut pending = String::new();
        for (line_index, line) in lines.iter().enumerate() {
            let raw = format!("{line}\n");
            pending.push_str(&raw);
            scans.push_raw_line(&raw);
            assert_eq!(
                scans.needs_more(&pending, false),
                stdin_source_text_needs_more(&pending, posix),
                "battery at prefix {line_index} of {lines:?} posix={posix} ({pending:?})"
            );
        }
    }

    #[test]
    fn battery_matches_fresh_required_shapes() {
        for posix in [false, true] {
            // Multi-line quotes / comsub / subshell / funsub / subscript.
            assert_battery_matches_fresh(&["echo 'a", "b' c"], posix);
            assert_battery_matches_fresh(&["echo $(a", "b) c"], posix);
            assert_battery_matches_fresh(&["echo ${ a", "; } b"], posix);
            assert_battery_matches_fresh(&["(a", "b)"], posix);
            assert_battery_matches_fresh(&["x=(1", "2)"], posix);
            assert_battery_matches_fresh(&["a[b", "c"], posix);
            // Function bodies keep the group open (the delimiter scans).
            assert_battery_matches_fresh(&["f() {", "  :", "}"], posix);
            assert_battery_matches_fresh(&["f (", ") { :; }", ""], posix);
            assert_battery_matches_fresh(&["function f {", ":"], posix);
            // Backslash continuations.
            assert_battery_matches_fresh(&["echo a \\", "b"], posix);
            assert_battery_matches_fresh(&["f() { \\", ":"], posix);
            // The residual-false-positive override family: the corrected
            // balancer says balanced, the group must NOT stay open on this
            // arm (whatever the token level does with it).
            assert_battery_matches_fresh(&["echo $(case a in a) echo x", "esac)"], posix);
            // POSIX Interp 221: `'` inside `"${...}"` is literal.
            assert_battery_matches_fresh(&["echo \"${IFS+'bar", "}\" x"], posix);
            // Closed everything.
            assert_battery_matches_fresh(&["echo a b", "c d"], posix);
        }
    }

    #[test]
    fn battery_matches_fresh_park_shapes() {
        for posix in [false, true] {
            // Every tail-lookahead park, exercised by a second line that
            // materializes the lookahead.
            assert_battery_matches_fresh(&["echo ${", " x; } b"], posix);
            assert_battery_matches_fresh(&["echo $(", "(1+2))"], posix);
            assert_battery_matches_fresh(&["echo $", "'a'"], posix);
            assert_battery_matches_fresh(&["echo x=\\", "(1 2)"], posix);
            assert_battery_matches_fresh(&["a[$", "(b)]"], posix);
            assert_battery_matches_fresh(&["a[`b", "c`]", "=1"], posix);
            assert_battery_matches_fresh(&["echo $(case a in x) esac)", ";; )"], posix);
            // The fnbody paren park flipping on the next line.
            assert_battery_matches_fresh(&["f (", ")", "{ :; }"], posix);
        }
    }

    /// Seeded fuzz (>=2000 required; 4000, both POSIX modes).
    #[test]
    fn battery_matches_fresh_randomized() {
        const FRAGMENTS: &[&str] = &[
            "$( ",
            ") ",
            "$((",
            ")) ",
            "` ",
            "${",
            "${ ",
            "${x}",
            "}",
            "'a'",
            "\"q",
            "q\"",
            "\\",
            "#c ",
            "case ",
            "esac",
            "esac)",
            " in ",
            "; ",
            ";; ",
            "&&",
            "|",
            "f() ",
            "function f ",
            "{ ",
            "} ",
            "( ",
            "a[",
            "] ",
            "x=(",
            " a ",
            "echo ",
            " $' ",
            "'",
            "\"",
            "$(",
            "`",
            ")",
            "${a:-${b",
            "name ()",
            "if ",
            "then",
            "fi",
        ];
        let mut rng = Lcg(0x292_0000_0006);
        for case in 0..4000u64 {
            let fragment_count = 2 + (rng.next() % 6) as usize;
            let mut fragments = Vec::with_capacity(fragment_count);
            for _ in 0..fragment_count {
                fragments.push(FRAGMENTS[(rng.next() as usize) % FRAGMENTS.len()]);
            }
            let max_lines = 4.min(fragment_count) as u64;
            let line_count = (1 + (rng.next() % max_lines)) as usize;
            let mut lines: Vec<String> = vec![String::new(); line_count];
            for (i, fragment) in fragments.iter().enumerate() {
                let target = if line_count == 1 {
                    0
                } else {
                    (i * line_count / fragment_count).min(line_count - 1)
                };
                lines[target].push_str(fragment);
            }
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            assert_battery_matches_fresh(&lines, case % 2 == 0);
        }
    }

    /// The fresh signature probe the battery keeps (fast-reject) must agree
    /// with the oracle's own shapes at group prefixes.
    #[test]
    fn function_signature_probe_shapes() {
        assert!(stdin_source_is_function_signature("f()\n"));
        assert!(stdin_source_is_function_signature("function f\n"));
        assert!(stdin_source_is_function_signature("'a b c' ()\n"));
        assert!(!stdin_source_is_function_signature("echo hi\n"));
        assert!(!stdin_source_is_function_signature("a=2 (\n"));
    }
}

#[cfg(test)]
mod issue302_tests {
    use super::super::*;

    #[test]
    fn function_keyword_paren_form_is_a_signature() {
        // parse.y:1056 FUNCTION WORD '(' ')' newline_list function_body:
        // `function f()` awaits its body exactly like `f()` (parse.y:1054)
        // and `function f` (parse.y:1058).
        assert!(stdin_source_is_function_signature("function f()"));
        assert!(stdin_source_is_function_signature("function f ()"));
        assert!(stdin_source_is_function_signature("function f"));
        assert!(stdin_source_is_function_signature("f()"));
        assert!(stdin_source_is_function_signature("f ()"));
        // Complete constructs are not bare signatures.
        assert!(!stdin_source_is_function_signature("function f() { :; }"));
        assert!(!stdin_source_is_function_signature("echo function f()"));
    }

    #[test]
    fn function_keyword_paren_form_keeps_body_open() {
        assert!(stdin_source_text_needs_more("function f()\n", false));
        assert!(stdin_source_text_needs_more("function f()\n{\n", false));
        assert!(!stdin_source_text_needs_more(
            "function f()\n{ :; }\n",
            false
        ));
    }
}

/// perf10 token-reuse differential: the source driver's gather
/// (read_next_source_group) may hand its committed tokens to the group parse
/// in place of a fresh whole-text re-lex, under the three certified
/// conditions (non-alias arm / complete break / no effective extglob
/// toggle — see read_next_source_group's doc). These tests drive the real
/// gather over corpus texts and assert, for every group the PRODUCT
/// actually parses through reuse, that the reused stream (after the
/// caller's tokenize_comsub_body_with_origin trailing-separator pop) is
/// byte-identical — every Token field — to a fresh re-lex of the same
/// group bytes, with the same gather-then-parse interleaving production
/// uses (so the extglob global's timeline matches too).
///
/// Trim-empty groups are outside that contract and skipped by the
/// comparison, mirroring the consumer exactly: run_source_groups gates
/// `if exec_text.trim().is_empty() { continue; }` BEFORE the token stage
/// (builtins/source/execution.rs), and the fresh route short-circuits the
/// same predicate inside tokenize_comsub_body_with_origin — so a group
/// whose text is Rust-trim-empty parses NOTHING through either route and
/// the two representations are never compared or parsed. Their internal
/// difference is real but product-unreachable and platform-dependent: on
/// non-Windows a `\r`-only line keeps its CR (push_main_line's
/// cfg!(windows) strip) and reaches scanner.rs's `'\r'` arm, which lexes
/// it as a line-break Semicolon (GNU keeps `\r` as word data — a CRLF
/// script under GNU prints `$'\r': command not found`), while the fresh
/// route's trim shortcut returns []. The skipped-group assertion below
/// pins the fresh side of that carve-out so the predicate cannot drift
/// silently.
#[cfg(test)]
mod perf10_token_reuse_tests {
    use super::super::*;

    fn assert_reuse_matches_fresh(text: &str) -> usize {
        crate::lexer::set_parse_extended_glob(false);
        let mut executor = Executor::new();
        executor.shell_state.aliases.clear();
        executor.shell_state.bump_alias_generation();
        let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut index = 0usize;
        let mut reused = 0usize;
        while let Some((pending, _start_line, _group, feeder_tokens, _info)) =
            read_next_source_group(&executor, &raw_lines, &mut index)
        {
            // run_source_groups' own first gate: a trim-empty group is
            // skipped before any tokens exist on either route.
            if pending.trim().is_empty() {
                assert!(
                    tokenize_with_initial_posix(&pending, false).is_empty(),
                    "trim-empty group {:?} must lex to nothing via the fresh route",
                    &pending[..pending.len().min(80)]
                );
                continue;
            }
            let Some(mut tokens) = feeder_tokens else {
                continue;
            };
            if tokens
                .last()
                .is_some_and(|token| token.kind == TokenKind::Semicolon)
            {
                tokens.pop();
            }
            let fresh = tokenize_with_initial_posix(&pending, false);
            let head = &pending[..pending.len().min(160)];
            assert_eq!(
                format!("{tokens:?}"),
                format!("{fresh:?}"),
                "reused vs fresh token streams differ for group starting {head:?}"
            );
            reused += 1;
        }
        assert!(
            reused > 0,
            "no group exercised token reuse for text starting {:?}",
            &text[..text.len().min(80)]
        );
        reused
    }

    #[test]
    fn reuse_matches_fresh_plain_and_function_groups() {
        assert_reuse_matches_fresh("echo hi\necho there\n");
        assert_reuse_matches_fresh("nvm_install() {\n  echo a\n  echo b\n}\necho done\n");
        assert_reuse_matches_fresh("{\n  echo one\n  echo two\n}\nafter\n");
    }

    #[test]
    fn reuse_matches_fresh_brace_group_with_noise() {
        // `}` bytes inside strings, comments, and case patterns while the
        // outer brace group stays open (the nvm.sh shape).
        assert_reuse_matches_fresh(
            "{\n  x='str with } inside'\n  # comment with } brace\n  case $x in\n    a) echo A ;;\n    *) echo B ;;\n  esac\n}\n",
        );
    }

    #[test]
    fn reuse_matches_fresh_heredocs() {
        assert_reuse_matches_fresh("cat <<EOF\nbody line 1\nbody } line\nEOF\necho after\n");
        assert_reuse_matches_fresh("cat <<'EOF'\nquoted $body }\nEOF\necho after\n");
        assert_reuse_matches_fresh("cat <<-EOF\n\tindented body\n\tEOF\necho after\n");
        assert_reuse_matches_fresh("cat <<EOF && cat <<EOF2\nbody1\nEOF\nbody2\nEOF2\n");
    }

    #[test]
    fn reuse_matches_fresh_continuations_and_connectors() {
        assert_reuse_matches_fresh("echo one \\n  two \\n  three\necho next\n");
        assert_reuse_matches_fresh("echo one &&\n  echo two ||\n  echo three\n");
        assert_reuse_matches_fresh("a=b \\n c=d \\n echo $a$c\n");
    }

    #[test]
    fn reuse_matches_fresh_comsub_and_param_spans() {
        assert_reuse_matches_fresh("x=$(echo sub\n  continued)\necho $x\n");
        assert_reuse_matches_fresh("echo ${var:-\n  default}\n");
        assert_reuse_matches_fresh("arr=(\n  one\n  two\n)\necho ${arr[1]}\n");
    }

    #[test]
    fn reuse_matches_fresh_crlf_and_blank_lines() {
        assert_reuse_matches_fresh("echo a\r\necho b\r\n\r\necho c\n");
        assert_reuse_matches_fresh("echo a\n\n\necho b\n");
        assert_reuse_matches_fresh("echo tail-no-newline");
    }

    #[test]
    fn sourced_blank_crlf_line_executes_nothing_on_every_platform() {
        // Product-level guard for the trim-empty carve-out documented on
        // assert_reuse_matches_fresh: a line holding ONLY a CR (a blank CRLF
        // line) must not execute as a command through the source group
        // driver (where token reuse lands). run_source_groups'
        // `exec_text.trim().is_empty()` gate skips the group before tokens
        // exist on either route, and a bare `\r` never forms a word anyway
        // (scanner.rs's '\r' arm lexes a line-start CR as a line-break
        // Semicolon — `\r` only becomes word DATA when glued behind a word
        // character, which is why the commands around the blank line are
        // LF-terminated here). Observable contract, identical pre- and
        // post-reuse on every platform: the assignment AFTER the blank line
        // runs (X == 2) and no stray `$'\r': command not found` leaks into
        // the sourced status (0).
        let mut executor = Executor::new();
        executor.shell_state.aliases.clear();
        executor.shell_state.bump_alias_generation();
        crate::builtins::source::execute_text(&mut executor, "X=1\n\r\nX=2\n")
            .expect("source of a three-group text with a blank CRLF line");
        assert_eq!(
            executor.get_env("X").map(str::to_string),
            Some("2".to_string()),
            "the group after the blank CRLF line must run"
        );
        assert_eq!(
            executor.last_exit_code(),
            0,
            "blank CRLF group must be skipped, not executed as a command"
        );
    }

    /// rubash#1961 alias-arm certification differential: with a live
    /// alias table the gather feeds the streaming expansion to the same
    /// feeder the raw arm uses. Whenever it hands back tokens, they
    /// must be byte-identical (after the caller's trailing-separator
    /// pop) to a fresh re-lex of the batch expansion of the group, and
    /// the certified text must BE that batch expansion. Groups that
    /// break on a parked candidate's batch fallback carry no tokens
    /// and no certification; EOF-tail groups must report
    /// known_incomplete and carry neither.
    fn assert_alias_reuse_matches_fresh(text: &str) -> usize {
        crate::lexer::set_parse_extended_glob(false);
        let mut executor = Executor::new();
        executor.set_env("__RUBASH_SHOPT_STATE", "expand_aliases");
        executor.shell_state.aliases.insert(
            "ll".to_string(),
            crate::builtins::alias::Alias::new("ls -l"),
        );
        executor
            .shell_state
            .aliases
            .insert("ec".to_string(), crate::builtins::alias::Alias::new("echo"));
        executor.shell_state.bump_alias_generation();
        let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut index = 0usize;
        let mut reused = 0usize;
        while let Some((pending, _start_line, _group, feeder_tokens, info)) =
            read_next_source_group(&executor, &raw_lines, &mut index)
        {
            if info.known_incomplete {
                assert!(
                    feeder_tokens.is_none(),
                    "EOF-tail group must not carry tokens: {pending:?}"
                );
                assert!(
                    info.certified_expanded.is_none(),
                    "EOF-tail group must not certify: {pending:?}"
                );
                continue;
            }
            let exec_text = expand_group_aliases(&executor, &pending);
            if exec_text.trim().is_empty() {
                continue;
            }
            let Some(mut tokens) = feeder_tokens else {
                continue;
            };
            assert_eq!(
                info.certified_expanded.as_deref(),
                Some(exec_text.as_str()),
                "certified text must be the batch expansion for group {pending:?}"
            );
            if tokens
                .last()
                .is_some_and(|token| token.kind == TokenKind::Semicolon)
            {
                tokens.pop();
            }
            let fresh = tokenize_with_initial_posix(&exec_text, false);
            assert_eq!(
                format!("{tokens:?}"),
                format!("{fresh:?}"),
                "alias-arm reused vs fresh token streams differ for group starting {:?}",
                &pending[..pending.len().min(160)]
            );
            reused += 1;
        }
        reused
    }

    #[test]
    fn alias_arm_reuse_matches_fresh_expansion() {
        assert!(assert_alias_reuse_matches_fresh("ll /tmp\nec hi\n") >= 1);
        assert!(
            assert_alias_reuse_matches_fresh("nvm_install() {\n  ll a\n  ec b\n}\nec done\n") >= 1
        );
        assert_alias_reuse_matches_fresh("cat <<EOF\nll in body stays raw\nEOF\nll after\n");
        assert_alias_reuse_matches_fresh("ec 'one\ntwo'\nll x\n");
        assert_alias_reuse_matches_fresh("x=$(ec inner)\nll after\n");
        // EOF tail: an unclosed brace group reports known_incomplete
        // and reuses nothing.
        assert_eq!(assert_alias_reuse_matches_fresh("{\n  ll a\n"), 0);
    }

    #[test]
    fn reuse_matches_fresh_posix_flip_lines_inside_group() {
        // `set -o posix` mid-file flips the feeder's internal parse mode per
        // logical line; both the streaming feed and a fresh re-lex replay
        // the same flip at the same line, so reuse stays equivalent. (The
        // EXECUTOR mode only changes at exec time, group by group.)
        assert_reuse_matches_fresh(
            "echo before\nset -o posix\necho '\"$x\"' inside\nset +o posix\necho after\n",
        );
    }

    #[test]
    fn extglob_flip_group_refuses_reuse() {
        crate::lexer::set_parse_extended_glob(false);
        let mut executor = Executor::new();
        executor.shell_state.aliases.clear();
        executor.shell_state.bump_alias_generation();
        let text = "echo before-extglob\nshopt -s extglob\ncase x in ?(a)) echo pat ;; esac\n";
        let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut index = 0usize;
        let mut refused_seen = false;
        while let Some((_pending, _start, _group, feeder_tokens, _info)) =
            read_next_source_group(&executor, &raw_lines, &mut index)
        {
            if feeder_tokens.is_none() {
                refused_seen = true;
            }
        }
        assert!(
            refused_seen,
            "a group with an effective shopt extglob toggle must refuse reuse"
        );
        crate::lexer::set_parse_extended_glob(false);
    }

    #[test]
    fn reuse_matches_fresh_nvm_corpus() {
        // The vendored nvm.sh v0.40.8 (172906 bytes): the load probe's
        // exact fixture. Exercises the whole gather over ~4500 lines.
        let text = std::fs::read_to_string("benchmarks/corpus/nvm.sh")
            .expect("benchmarks/corpus/nvm.sh vendored in-repo");
        assert_reuse_matches_fresh(&text);
    }
}

#[cfg(test)]
#[path = "script_driver_tests/completion_wiring_tests.rs"]
mod completion_wiring_tests;
