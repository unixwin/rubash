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
mod completion_wiring_tests {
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
        let mut executor =
            executor_with("_f() { COMPREPLY=(thedir); }; complete -F _f -o filenames f");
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
        let mut executor =
            executor_with("_f() { COMPREPLY=(ab/e); }; complete -F _f -o filenames f");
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
        let mut executor =
            executor_with("_f() { COMPREPLY=('a$b'); }; complete -F _f -o filenames f");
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
        let mut executor =
            executor_with("_f() { COMPREPLY=(0 1); }; complete -F _f f; COLUMNS=240");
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
    fn issue4690_word_span_preserves_trailing_wordbreak_delimiter() {
        let breaks = crate::builtins::complete::DEFAULT_COMP_WORDBREAKS;
        assert_eq!(
            crate::builtins::complete::completion_word_span("ssh -vo AddressFamily=", 22, breaks),
            (22, 22)
        );
        assert_eq!(
            crate::builtins::complete::completion_word_span("tree --sort=", 12, breaks),
            (12, 12)
        );
        assert_eq!(
            crate::builtins::complete::completion_word_span("foo a=b", 5, breaks),
            (4, 5)
        );
    }

    #[test]
    fn issue4690_perform_completion_preserves_equals_delimiter() {
        let mut executor = executor_with(
            "bind 'set show-all-if-ambiguous on'; _opt() { COMPREPLY=(any inet inet6); }; complete -F _opt demo",
        );
        let mut st = state("demo opt=");
        apply_edit_char(&mut executor, &mut st, '\t');
        assert_eq!(st.buffer, "demo opt=");
        assert_eq!(st.cursor, 9);
        assert_eq!(
            st.completion_display.as_deref(),
            Some("any    inet   inet6")
        );
    }

    #[test]
    fn issue4690_dynamic_loader_exit_124_retries_on_first_tab() {
        let mut executor = executor_with(
            "bind 'set show-all-if-ambiguous on'; _loader() { complete -W 'alpha beta' \"$1\"; return 124; }; complete -D -F _loader",
        );
        let mut st = state("dyn ");
        apply_edit_char(&mut executor, &mut st, '\t');
        assert_eq!(st.buffer, "dyn ");
        assert_eq!(st.completion_display.as_deref(), Some("alpha  beta"));
    }

    #[test]
    fn issue4690_dynamic_loader_exit_124_retry_is_bounded() {
        let mut executor = executor_with("_loop() { return 124; }; complete -D -F _loop");
        let (candidates, _) = executor.complete_line_detailed("never ", 6);
        assert!(candidates.is_empty());
    }

    #[test]
    fn issue4690_static_wordbreak_candidate_does_not_duplicate_prefix() {
        let mut executor = executor_with("complete -W '=value' demo");
        let mut st = state("demo =");
        apply_edit_char(&mut executor, &mut st, '\t');
        assert_eq!(st.buffer, "demo =value ");
        assert_eq!(st.cursor, "demo =value ".len());

        // Dynamic suffix-only completions after a break delimiter still append cleanly.
        let mut dyn_executor = executor_with("_eq() { COMPREPLY=(value); }; complete -F _eq demo");
        let mut dyn_st = state("demo =");
        apply_edit_char(&mut dyn_executor, &mut dyn_st, '\t');
        assert_eq!(dyn_st.buffer, "demo =value ");
        assert_eq!(dyn_st.cursor, "demo =value ".len());
    }
}
