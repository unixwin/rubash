#[cfg(test)]
mod balanced_residual_incremental_tests {
    use super::super::balanced_residuals_advance;
    use super::super::BalancedResidualState;
    use crate::lexer::skip::command_substitutions_balanced as oracle;

    /// Drive the checkpoint exactly like `GroupTextScans::advance_balanced`
    /// (restore snapshot at `resume`, advance over the pending mirror,
    /// store park or stable end) and assert at EVERY appended-line prefix
    /// that the committed answer equals the oracle's answer for that
    /// prefix, and the end state equals the full scan of that prefix. The
    /// mirror grows one RAW line (text + '\n') per prefix, exactly like
    /// read_next_source_group accumulates `pending`.
    fn assert_incremental_matches_full(lines: &[&str]) {
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = BalancedResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            chars.push('\n');
            let mut state = snapshot.clone();
            let park = balanced_residuals_advance(&chars, resume, &mut state);
            let mut full = BalancedResidualState::default();
            let _ = balanced_residuals_advance(&chars, 0, &mut full);
            let text: String = chars.iter().collect();
            assert_eq!(
                state, full,
                "end state at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_unbalanced(),
                !oracle(&text),
                "answer at prefix {line_index} of {lines:?} ({text:?})"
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
        // The same driving pattern without the final '\n' (the group's last
        // line may be un-terminated): parks cover the tail lookahead.
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = BalancedResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            if line_index + 1 < lines.len() {
                chars.push('\n');
            }
            let mut state = snapshot.clone();
            let park = balanced_residuals_advance(&chars, resume, &mut state);
            let mut full = BalancedResidualState::default();
            let _ = balanced_residuals_advance(&chars, 0, &mut full);
            let text: String = chars.iter().collect();
            assert_eq!(state, full, "no-final-nl state at prefix {line_index}");
            assert_eq!(
                state.is_unbalanced(),
                !oracle(&text),
                "no-final-nl answer at prefix {line_index} of {lines:?} ({text:?})"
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
    fn incremental_matches_full_required_shapes() {
        // Multi-line plain command substitution.
        assert_incremental_matches_full(&["echo $(a", "b)"]);
        // The residual false-positive override this checker exists for
        // (skip.rs bb09aa28): `$(case x in x) esac)` is BALANCED.
        assert_incremental_matches_full(&["echo $(case a in a) echo x", "esac)"]);
        assert_incremental_matches_full(&["$(case x in", "a) :;;", "esac)"]);
        // Unclosed `$(`: unbalanced until the closing line arrives.
        assert_incremental_matches_full(&["x=$(gzip", "-dc file.gz)"]);
        // Backtick substitutions, open and closed.
        assert_incremental_matches_full(&["echo `date", "+%s` after"]);
        assert_incremental_matches_full(&["echo `cat f", "| sort`"]);
        // `$((` arithmetic fallback shapes.
        assert_incremental_matches_full(&["echo $((", "1+", "2))"]);
        assert_incremental_matches_full(&["echo $((", "case x in x) esac;; ", ")"]);
        // `${...}` span skipping with nested quotes in the body.
        assert_incremental_matches_full(&["x=${a:-${b", "}}"]);
        assert_incremental_matches_full(&["x=\"${IFS+'}'z", "}\""]);
        // `$'...'` ANSI-C strings.
        assert_incremental_matches_full(&["echo $'a\\n", "b'"]);
        // Comments and escapes across lines.
        assert_incremental_matches_full(&["echo a #c (", "d", "e"]);
        assert_incremental_matches_full(&["echo a \\", "b ( c"]);
        // Heredoc bodies inside a comsub unit stay opaque to the balancer.
        assert_incremental_matches_full(&["echo $(cat <<eof", "here ) doc", "eof", ")"]);
    }

    #[test]
    fn incremental_matches_full_park_shapes() {
        // B1: a `${` span that only closes on a later line.
        assert_incremental_matches_full(&["echo ${a", "} x"]);
        assert_incremental_matches_full(&["echo ${a:-'", "'}"]);
        // B2: a backtick that only closes on a later line.
        assert_incremental_matches_full(&["echo `a", "b` c"]);
        // B3: a `$(` that only closes on a later line (the failing skip is
        // re-derived per line until the unit closes).
        assert_incremental_matches_full(&["echo $(a", "(b) c)"]);
        assert_incremental_matches_full(&["x=\"$(fo", "o)\""]);
        // B4: a `$` at the buffer tail (`$` then a line break, then the
        // two-character lookahead materializes).
        assert_incremental_matches_full(&["echo $", "(a) b"]);
        assert_incremental_matches_full(&["echo $", "'a' b"]);
        assert_incremental_matches_full(&["echo $", "{a} b"]);
        // B5: closure through an `esac)` lookahead that runs off the buffer
        // end undecided; the following `;;` / `esac` flips the decision.
        assert_incremental_matches_full(&["echo $(case a in x) esac)", ";; )"]);
        assert_incremental_matches_full(&["echo $(case a in x) esac)", "esac)"]);
        // Nested units closing in the opposite order they opened.
        assert_incremental_matches_full(&["echo $(a $(b", "c))"]);
        // quote state straddling a line boundary inside a unit.
        assert_incremental_matches_full(&["echo $(echo 'q", "z')"]);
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

    /// Seeded fuzz (>=2000 required; 4000 for parity with the perf8
    /// classes): construct-dense random token soups must satisfy the
    /// incremental == full contract at every prefix.
    #[test]
    fn incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "$( ",
            ") ",
            "$((",
            ")) ",
            "` ",
            "${x}",
            "${ ",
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
            "<<EOF",
            "EOF",
            "<<<",
            " x ",
            "echo ",
            "$(case a in b) esac)",
            " a(",
            "(( ",
            " $' ",
            "'",
            "\"",
            "$(",
            "`",
            ")",
            "${a:-${b",
            "${x}'",
            "$('",
            "}\"",
        ];
        let mut rng = Lcg(0x292_0000_0002);
        for _case in 0..4000u64 {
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
            assert_incremental_matches_full(&lines);
        }
    }
}

#[cfg(test)]
mod subscript_residual_incremental_tests {
    use super::super::subscript_residuals_advance;
    use super::super::SubscriptResidualState;
    use crate::lexer::skip::unclosed_array_subscript_line as oracle;

    /// Same driving pattern as the balanced tests: one raw line (with its
    /// '\n') per prefix; end state and reported payload must equal the full
    /// scan / the skip.rs oracle at every prefix.
    fn assert_incremental_matches_full(lines: &[&str]) {
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = SubscriptResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            chars.push('\n');
            let mut state = snapshot.clone();
            let park = subscript_residuals_advance(&chars, resume, &mut state);
            let mut full = SubscriptResidualState::default();
            let _ = subscript_residuals_advance(&chars, 0, &mut full);
            let text: String = chars.iter().collect();
            assert_eq!(
                state, full,
                "end state at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.reported,
                oracle(&text),
                "reported payload at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_open(),
                oracle(&text).is_some(),
                "open flag at prefix {line_index} of {lines:?} ({text:?})"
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
        // Without the final '\n'.
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = SubscriptResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            if line_index + 1 < lines.len() {
                chars.push('\n');
            }
            let mut state = snapshot.clone();
            let park = subscript_residuals_advance(&chars, resume, &mut state);
            let mut full = SubscriptResidualState::default();
            let _ = subscript_residuals_advance(&chars, 0, &mut full);
            let text: String = chars.iter().collect();
            assert_eq!(state, full, "no-final-nl state at prefix {line_index}");
            assert_eq!(
                state.reported,
                oracle(&text),
                "no-final-nl reported at prefix {line_index} of {lines:?} ({text:?})"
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
    fn incremental_matches_full_required_shapes() {
        // parse.y:5635-5643: an unclosed `[` at a command-position
        // identifier swallows the rest of the input (rubash#221).
        assert_incremental_matches_full(&["a[b", "c"]);
        assert_incremental_matches_full(&["arr[x", "=1"]);
        // Inside a compound assignment the subscript reports compassign.
        assert_incremental_matches_full(&["x=([a", "b]=1)"]);
        assert_incremental_matches_full(&["declare -a d=([0", "]=a [1]=b)"]);
        // `echo a[b` stays literal: `a` is an argument, not command
        // position (parse.y:5899).
        assert_incremental_matches_full(&["echo a[b", "c"]);
        // x=a[b has no identifier prefix at `[` — stays an assignment value.
        assert_incremental_matches_full(&["x=a[b", "c"]);
        // Closed subscripts never report.
        assert_incremental_matches_full(&["arr[0]=1", "arr[1]=2"]);
        assert_incremental_matches_full(&["x=([a]=1", "[b]=2)"]);
        // Reserved words keep the next word in command position.
        assert_incremental_matches_full(&["if a[b", "then", "fi"]);
        // Command substitutions own their internals (balanced units skip).
        assert_incremental_matches_full(&["echo $(a [b", "c)"]);
        // Backtick bodies.
        assert_incremental_matches_full(&["echo `a [b", "c`"]);
        // Comments: `#` at word start swallows the line.
        assert_incremental_matches_full(&["# a[b", "c"]);
        // $'...' ANSI-C bodies.
        assert_incremental_matches_full(&["echo $'a[b'", "x[y"]);
    }

    #[test]
    fn incremental_matches_full_park_shapes() {
        // S1: the `[` only closes on a later line — the report fires on
        // every intermediate prefix and clears when the `]` arrives.
        assert_incremental_matches_full(&["a[b", "] =1", "c"]);
        assert_incremental_matches_full(&["a[0", "]", "+1]=x"]);
        // Nested `[ ... ]` pairs inside the subscript.
        assert_incremental_matches_full(&["a[b[0", "]]", "=x"]);
        // Quotes inside the subscript body.
        assert_incremental_matches_full(&["a['b", "']", "=1"]);
        assert_incremental_matches_full(&["a[\"b", "\"]", "=1"]);
        // S2: a `$(...` unit whose skip fails per line until it closes.
        assert_incremental_matches_full(&["a[$(b", "c)]", "=1"]);
        assert_incremental_matches_full(&["a[$(case x in x) esac)", ";; )]", "=1"]);
        // S3: a backtick that only closes on a later line.
        assert_incremental_matches_full(&["a[`b", "c`]", "=1"]);
        // S4: a `$` at the buffer tail whose `$'`/`$(` lookahead
        // materializes on the next line.
        assert_incremental_matches_full(&["a[$", "(b)]"]);
        assert_incremental_matches_full(&["a[$", "'b']"]);
        // Command position tracking across newlines and separators.
        assert_incremental_matches_full(&["x=1;", "a[b", "] =2"]);
        assert_incremental_matches_full(&["f () {", "a[b", "] =1;", "}"]);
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

    /// Seeded fuzz (>=2000 required; 4000 for parity).
    #[test]
    fn incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "a[",
            "b]",
            "[",
            "]",
            "=[",
            "x=(",
            "(",
            ")",
            "'q'",
            "\"q",
            "q\"",
            "$(",
            "))",
            "$((",
            "`",
            "`x",
            "$'",
            "'",
            "\"",
            "\\",
            "#c ",
            "if ",
            "then",
            "fi",
            "while ",
            "do",
            "done",
            "case ",
            "esac",
            " in ",
            "; ",
            "&&",
            "|",
            " a ",
            "echo ",
            " ] ",
            "$(case a in b) esac)",
            " a[0]",
            "[[",
            "]]",
            "${x[",
            "]}",
        ];
        let mut rng = Lcg(0x292_0000_0003);
        for _case in 0..4000u64 {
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
            assert_incremental_matches_full(&lines);
        }
    }
}

#[cfg(test)]
mod close_char_residual_incremental_tests {
    use super::super::close_char_residuals_advance;
    use super::super::unclosed_input_close_char_posix as oracle;
    use super::super::CloseCharResidualState;

    fn assert_incremental_matches_full(lines: &[&str], posix: bool) {
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = CloseCharResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            chars.push('\n');
            let mut state = snapshot.clone();
            let park = close_char_residuals_advance(&chars, resume, &mut state, posix);
            let mut full = CloseCharResidualState::default();
            let _ = close_char_residuals_advance(&chars, 0, &mut full, posix);
            let text: String = chars.iter().collect();
            assert_eq!(
                state, full,
                "end state at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_open(),
                oracle(&text, posix).is_some(),
                "open flag at prefix {line_index} of {lines:?} ({text:?})"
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
        // Without the final '\n'.
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = CloseCharResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            chars.extend(line.chars());
            if line_index + 1 < lines.len() {
                chars.push('\n');
            }
            let mut state = snapshot.clone();
            let park = close_char_residuals_advance(&chars, resume, &mut state, posix);
            let mut full = CloseCharResidualState::default();
            let _ = close_char_residuals_advance(&chars, 0, &mut full, posix);
            let text: String = chars.iter().collect();
            assert_eq!(state, full, "no-final-nl state at prefix {line_index}");
            assert_eq!(
                state.is_open(),
                oracle(&text, posix).is_some(),
                "no-final-nl open at prefix {line_index} of {lines:?} ({text:?})"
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

    fn assert_both_modes(lines: &[&str]) {
        assert_incremental_matches_full(lines, false);
        assert_incremental_matches_full(lines, true);
    }

    #[test]
    fn incremental_matches_full_required_shapes() {
        // Multi-line quotes, backticks, `$(...)`, `${...}`.
        assert_both_modes(&["echo 'a", "b' c"]);
        assert_both_modes(&["echo \"a", "b\" c"]);
        assert_both_modes(&["echo `a", "b` c"]);
        assert_both_modes(&["echo $(a", "b) c"]);
        assert_both_modes(&["echo ${a", "} c"]);
        assert_both_modes(&["echo $((", "1+2))"]);
        // Subshells and array lists at command position.
        assert_both_modes(&["(a", "b)"]);
        assert_both_modes(&["x=(1", "2)"]);
        assert_both_modes(&["declare -a d=(a", "b)"]);
        // `${ x; }` function substitution (parse.y:5506 FUNSUB_CHAR).
        assert_both_modes(&["echo ${ a", "; } b"]);
        assert_both_modes(&["echo ${ a", "b"]); // never closed
                                                // `{ cmd; }` group inside a funsub.
        assert_both_modes(&["echo ${ { a; }", "} b"]);
        // Nested subshell inside `$( )`.
        assert_both_modes(&["echo $(( (a", ") ))"]);
        assert_both_modes(&["echo $( (a", ") )"]);
        // Comments at top level and inside substitutions.
        assert_both_modes(&["echo a # ) ' \"", "b"]);
        assert_both_modes(&["echo $(a # ) ' ", "b)"]);
        // `$'` ANSI-C inside grouping constructs (rubash#222).
        assert_both_modes(&["echo ${foo/$a/$'", "'}"]);
        // Escapes and word continuations.
        assert_both_modes(&["echo a\\", "b"]);
        assert_both_modes(&["echo $(a \\", "b)"]);
        // POSIX Interp 221: `'` inside `"${...}"` is literal text.
        assert_both_modes(&["echo \"${IFS+'bar", "}\" x"]);
        // Closed everything.
        assert_both_modes(&["echo a b", "c d"]);
    }

    #[test]
    fn incremental_matches_full_unclosed_case_shapes() {
        // rubash#2789: the reclassification predicate and its
        // checkpointed bookkeeping — the staged state (including the
        // four new fields) must equal the oracle's verdict at every
        // line prefix, with and without parking.
        // The pre-#3241 shapes (predicate leaves them to the #2784
        // witness), glued and spaced, bare and double-quoted.
        assert_both_modes(&["echo $(case x in)"]);
        assert_both_modes(&["echo $(case x in )"]);
        assert_both_modes(&["echo \"$(case x in)\""]);
        assert_both_modes(&["echo $(case x)"]);
        // The predicate's own coverage: pattern separator tail and
        // outer-case pattern pollution. The pattern-list opener and
        // clause-terminator shapes are agreement shapes only: the
        // opener disarms the region (stage 4) in both machines, and
        // a terminator re-arms it only at the next pattern, so both
        // machines still hold those units.
        assert_both_modes(&["echo $(case x in a|)"]);
        assert_both_modes(&["echo $(case x in a| )"]);
        assert_both_modes(&["echo $(case x in ()"]);
        assert_both_modes(&["echo $(case x in ("]);
        assert_both_modes(&["case a in a) echo $(case x in);; esac"]);
        assert_both_modes(&["echo $(case x in a;;)"]);
        // Split across lines: parking inside the case preamble must
        // carry the bookkeeping to the pop arm intact.
        assert_both_modes(&["echo $(case x in", "a|)"]);
        assert_both_modes(&["echo $(case x in a|", ")"]);
        // Controls: pattern content closed (still held), complete
        // case (still closed by the unit's own close).
        assert_both_modes(&["echo $(case x in a) echo x)"]);
        assert_both_modes(&["echo $(case x in a|b) x;; esac)"]);
        assert_both_modes(&["echo $(case x in esac)"]);
    }

    #[test]
    fn incremental_matches_full_park_shapes() {
        // K1: `${` at the buffer tail — the FUNSUB_CHAR lookahead
        // materializes on the next line (both outcomes).
        assert_both_modes(&["echo ${", " x; } b"]);
        assert_both_modes(&["echo ${", "a} b"]);
        assert_both_modes(&["echo ${", ""]);
        // K2: `$(` at the buffer tail — the `$((` lookahead decides the
        // stack shape (one push vs two).
        assert_both_modes(&["echo $(", "(1+2))"]);
        assert_both_modes(&["echo $(", "a)"]);
        assert_both_modes(&["echo $(", ""]);
        // K3: `$` at the buffer tail.
        assert_both_modes(&["echo $", "'a'"]);
        assert_both_modes(&["echo $", "x"]);
        assert_both_modes(&["echo $", ""]);
        // K4: top-level `\` at the buffer tail.
        assert_both_modes(&["echo a\\", "b"]);
        assert_both_modes(&["echo x=\\", "(a)"]);
        // term_ready funsub closure across lines (`${ a` then `; }`).
        assert_both_modes(&["echo ${ a", "; }"]);
        assert_both_modes(&["echo ${ a; }", ""]);
        // Empty same-line funsub (`${ }`, `${  }`, `${\t}`, `${| }`) closes immediately
        // (parse.y:1115 `funsub: DOLBRACE newline_list '}'`, rubash#3972).
        assert_both_modes(&["echo ${ }", ""]);
        assert_both_modes(&["echo ${  }", ""]);
        assert_both_modes(&["echo ${\t}", ""]);
        assert_both_modes(&["echo ${| }", ""]);
        // Non-empty funsub without terminator still stays open across lines.
        assert_both_modes(&["echo ${ a }", ""]);
        // The funsub `}` only closes at command position after a
        // terminator; a closed subshell inside arms it.
        assert_both_modes(&["echo ${ (a)", "; }"]);
        assert_both_modes(&["echo ${ (a", "); }"]);
        // Mid-command `(` is not a delimiter (echo ( stays open? no —
        // oracle decides; the incremental must just agree).
        assert_both_modes(&["echo (a", "b)"]);
        // Backslash-escaped newlines feeding cur_word (array list shape).
        assert_both_modes(&["x=a\\", "=(1 2)"]);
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

    /// Seeded fuzz (>=2000 required; 4000 for parity) over both POSIX
    /// modes.
    #[test]
    fn incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "$( ", ") ", "$((", ")) ", "` ", "${", "${ ", "${x}", "}", "'a'", "\"q", "q\"", "\\",
            "#c ", "case ", "esac", " in ", "; ", ";; ", "&&", "|", " x ", "echo ", " a(", "(( ",
            " $' ", "'", "\"", "$(", "`", ")", "={", "${a:-${b", "${x'}", "}\"", "( ", " { ", "} ",
            "a=(", "a=(1 ", "$('", "((", "time ", "coproc ",
        ];
        let mut rng = Lcg(0x292_0000_0004);
        for _case in 0..4000u64 {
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
            let posix = _case % 2 == 0;
            assert_incremental_matches_full(&lines, posix);
        }
    }
}

#[cfg(test)]
mod quote_leak_tests {
    use super::super::has_unclosed_quotes;

    #[test]
    fn command_substitution_quotes_do_not_leak_from_outer_double_quote() {
        let input = r#"echo \"$(echo \"\${IFS+'}'z}\")\""#;
        assert!(!has_unclosed_quotes(input));
    }
}

#[cfg(test)]
mod comsub_residual_incremental_tests {
    use super::super::{comsub_residuals_advance, ComsubResidualState};

    /// Drive the checkpoint exactly like `GroupScanFeeder::advance_comsub_scan`
    /// (restore snapshot at `resume`, advance over the buffer, store park or
    /// stable end) and assert at EVERY physical-line prefix that:
    ///   1. the advance's end state equals the full scan of that prefix
    ///      (all fourteen fields), and
    ///   2. the open flag the join gate would read equals the full-scan flag.
    ///      The logical line is '\n'-joined like `push_main_line` appends (the
    ///      no-separator backslash-join is a feeder-level invalidation, covered by
    ///      the lexer tokenize tests).
    fn assert_incremental_matches_full(lines: &[&str]) {
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = ComsubResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            if line_index > 0 {
                chars.push('\n');
            }
            chars.extend(line.chars());
            let mut state = snapshot.clone();
            let park = comsub_residuals_advance(&chars, resume, &mut state);
            let mut full = ComsubResidualState::default();
            let _ = comsub_residuals_advance(&chars, 0, &mut full);
            assert_eq!(state, full, "end state at prefix {line_index} of {lines:?}");
            assert_eq!(
                state.is_open(),
                full.is_open(),
                "open flag at prefix {line_index} of {lines:?}"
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
    fn incremental_matches_full_required_shapes() {
        // rubash#292 plan B equivalence shapes (task list):
        // cross-line $(case ... esac)
        assert_incremental_matches_full(&["echo $(case a in a) echo x", "esac)"]);
        assert_incremental_matches_full(&["$(case x in", "a) :;;", "esac)"]);
        // nested ${...}
        assert_incremental_matches_full(&["echo ${ printf '%s' a", "} ${x}", "}"]);
        assert_incremental_matches_full(&["echo ${x^${y", "}}"]);
        // heredoc inside a command substitution (body bytes stay opaque)
        assert_incremental_matches_full(&["echo $(cat <<eof", "here doc with )", "eof", ")"]);
        assert_incremental_matches_full(&["echo $(cat <<eof", "body ( \" x", "eof`", ")"]);
        // backslash continuation state (escaped char on the next line)
        assert_incremental_matches_full(&["echo $(echo a\\", "b)"]);
        assert_incremental_matches_full(&["echo $(echo 'q\\", "z')"]);
        // plain multi-line comsub
        assert_incremental_matches_full(&["$(echo a", "b)"]);
        // top-level backtick comsub spanning lines
        assert_incremental_matches_full(&["echo `date", "+%s` after"]);
        // $'...' spanning lines
        assert_incremental_matches_full(&["echo $'a\\n", "b'"]);
    }

    #[test]
    fn quoted_nested_brace_in_parameter_expansion_keeps_comsub_open() {
        // rubash#4442 (modernish process.t 004/008/009): the pattern
        // substitution `${y//a/'${B}'}` carries a single-quoted nested
        // expansion. Its `}` is quoted text inside the outer expansion
        // and must not close it; when it did, the closing `'` leaked
        // into the outer single-quote flag and a `$(` later on the same
        // logical line was never registered, so the line was cut
        // inside the substitution.
        use super::super::has_unclosed_command_substitution;
        assert!(has_unclosed_command_substitution("x=${y//a/'${B}'}; z=$("));
        assert!(!has_unclosed_command_substitution(
            "x=${y//a/'${B}'}; z=$(\necho hi\n); echo done"
        ));
        assert_incremental_matches_full(&["x=${y//a/'${B}'}; z=$(", "echo hi", "); echo done"]);
    }

    #[test]
    fn backslash_before_closing_quote_in_parameter_word_stays_literal() {
        // rubash#3605 via the #4442 rework: inside the single-quoted
        // region of a `${...}` word a backslash is literal text, so
        // in "${a-'$(\'}" the quote after the backslash still closes
        // the region and the `}` closes the expansion. Treating the
        // backslash as an escape ate the closing quote, left
        // parameter_single set, and the `}` gate then refused to
        // close the expansion -- the line scanned as unclosed and
        // the script died with a generic EOF error instead of
        // running (and reporting the comsub EOF at expansion time).
        use super::super::has_unclosed_command_substitution;
        assert!(!has_unclosed_command_substitution("echo \"${a-'$(\\'}\""));
        assert_incremental_matches_full(&["echo \"${a-'$(\\'}\""]);
    }

    #[test]
    fn incremental_matches_full_park_shapes() {
        // A `$(` opened inside a double-quoted word: the atomic unit skip is
        // what lets the full scan close the unit past the residual
        // double-quote state, so the checkpoint MUST re-derive the skip on
        // the next line (`"$(fo` + `o)"` closes at prefix 2 only via the park).
        assert_incremental_matches_full(&["x=\"$(fo", "o)\""]);
        assert_incremental_matches_full(&["x=\"$(a $(b", "c))\""]);
        // `$((` arithmetic that only balances on a later line.
        assert_incremental_matches_full(&["echo $((", "1+", "2))"]);
        // P2: the unit closes through an `esac)` lookahead that runs off the
        // buffer end undecided; the next line's `;;` flips the internal case
        // decision and keeps the unit open.
        assert_incremental_matches_full(&["echo $(case a in x) esac)", ";; )"]);
        assert_incremental_matches_full(&["echo $(case a in x) esac)", "esac)"]);
        // P3: a heredoc opened inside a top-level backtick substitution.
        assert_incremental_matches_full(&["echo `cat <<EOF", "body ) x", "EOF", "` x"]);
        // Backtick substitution inside a `$(` that stays open across lines.
        assert_incremental_matches_full(&["echo $(x `date", "`)"]);
        // Comment at depth 0 split across lines.
        assert_incremental_matches_full(&["echo a #c", "d", "e"]);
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

    /// Seeded fuzz: random token soups from a construct-dense alphabet,
    /// split into physical lines at fragment boundaries, must satisfy the
    /// incremental == full contract at every prefix. This is the class
    /// proof for the park mechanism (a green targeted list only proves the
    /// listed cases).
    #[test]
    fn incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "$( ",
            ") ",
            "$((",
            ")) ",
            "` ",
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
            "<<EOF",
            "EOF",
            "<<-E",
            " x ",
            " y",
            "echo ",
            "$(case a in b) esac)",
            "<<<",
            " a(",
            "(( ",
            " $' ",
            "'",
            "\"",
            "$(",
            "`",
            ")",
            "${ ",
            "${a:-${b",
            "}",
            "\\n",
        ];
        let mut rng = Lcg(0x292_0000_0001);
        for _case in 0..4000u64 {
            let fragment_count = 2 + (rng.next() % 6) as usize;
            let mut fragments = Vec::with_capacity(fragment_count);
            for _ in 0..fragment_count {
                fragments.push(FRAGMENTS[(rng.next() as usize) % FRAGMENTS.len()]);
            }
            // Split the fragment list into 1..=4 physical lines.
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
            assert_incremental_matches_full(&lines);
        }
    }
}

#[cfg(test)]
mod quotes_residual_incremental_tests {
    use super::super::{has_unclosed_quotes, quotes_residuals_advance, QuotesResidualState};

    /// Drive the checkpoint exactly like `GroupScanFeeder::advance_quotes_scan`
    /// (restore snapshot at `resume`, advance over the buffer, store park or
    /// stable end) and assert at EVERY physical-line prefix that:
    ///   1. the advance's end state equals the full scan of that prefix
    ///      (all six fields), and
    ///   2. the open flag the join gate would read equals the full-scan flag
    ///      (and the full-buffer oracle `has_unclosed_quotes`).
    ///      The logical line is '\n'-joined like `push_main_line` appends (the
    ///      no-separator backslash-join is a feeder-level invalidation, covered by
    ///      the lexer tokenize tests).
    fn assert_incremental_matches_full(lines: &[&str]) {
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = QuotesResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            if line_index > 0 {
                chars.push('\n');
            }
            chars.extend(line.chars());
            let mut state = snapshot.clone();
            let park = quotes_residuals_advance(&chars, resume, &mut state);
            let mut full = QuotesResidualState::default();
            let _ = quotes_residuals_advance(&chars, 0, &mut full);
            let text: String = chars.iter().collect();
            assert_eq!(
                state, full,
                "end state at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_open(),
                full.is_open(),
                "open flag at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_open(),
                has_unclosed_quotes(&text),
                "oracle answer at prefix {line_index} of {lines:?} ({text:?})"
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
    fn incremental_matches_full_required_shapes() {
        // plain multi-line comsub keeps quotes inside the unit
        assert_incremental_matches_full(&["echo $(echo 'a", "b') x"]);
        // nested ${...} inside a comsub body
        assert_incremental_matches_full(&["echo $(echo ${x", "})"]);
        // heredoc inside a command substitution (body bytes stay opaque)
        assert_incremental_matches_full(&["echo $(cat <<eof", "here doc with )", "eof", ")"]);
        // backslash continuation state (escaped char on the next line)
        assert_incremental_matches_full(&["echo $(echo a\\", "b)"]);
        assert_incremental_matches_full(&["echo $(echo 'q\\", "z')"]);
        // top-level backtick comsub spanning lines
        assert_incremental_matches_full(&["echo `date", "+%s` after"]);
        // $'...' spanning lines
        assert_incremental_matches_full(&["echo $'a\\n", "b'"]);
        // plain multi-line single/double quotes
        assert_incremental_matches_full(&["echo 'a", "b'"]);
        assert_incremental_matches_full(&["echo \"a", "b\""]);
        // comments do not eat quote state
        assert_incremental_matches_full(&["echo a # 'x", "b"]);
    }

    #[test]
    fn incremental_matches_full_park_shapes() {
        // A `$(` opened inside a double-quoted word: the atomic unit skip is
        // what lets the full scan close the unit past the residual
        // double-quote state, so the checkpoint MUST re-derive the skip on
        // the next line (`x="$(fo` + `o)"` closes at prefix 2 only via the park).
        assert_incremental_matches_full(&["x=\"$(fo", "o)\""]);
        assert_incremental_matches_full(&["x=\"$(a $(b", "c))\""]);
        // `$(` whose body only closes on a later line.
        assert_incremental_matches_full(&["echo $(a", "b)"]);
        // `${` span that only closes on a later line: the park must
        // re-derive the span jump (body quotes are data inside the span).
        assert_incremental_matches_full(&["echo ${x", "\"} y"]);
        assert_incremental_matches_full(&["echo ${a:-${b", "}}"]);
        // `${` span inside double quotes: the two-context scan (posix then
        // non-posix) is re-derived per line until one closes.
        assert_incremental_matches_full(&["v=\"${IFS+'}", "'z}\" x"]);
        // backtick unit that only closes on a later line.
        assert_incremental_matches_full(&["echo `a", "b` c"]);
        // P2: the unit closes through an `esac)` lookahead that runs off the
        // buffer end undecided; the next line's `;;` flips the internal case
        // decision and moves the closure point.
        assert_incremental_matches_full(&["echo $(case a in x) esac)", ";; )"]);
        assert_incremental_matches_full(&["echo $(case a in x) esac)", "esac)"]);
        // Comment at top level split across lines.
        assert_incremental_matches_full(&["echo a #c", "d", "e"]);
    }

    /// Deterministic LCG (same generator as the comsub fuzz module).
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

    /// Seeded fuzz for the quotes class (rubash#292 discipline, perf8):
    /// random quote/comsub/span-dense soups split into physical lines must
    /// satisfy incremental == full at every prefix, and the incremental open
    /// flag must equal the `has_unclosed_quotes` oracle.
    #[test]
    fn incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "'",
            "\"",
            "`",
            "$(",
            "${",
            "$'",
            "}",
            ")",
            "'a'",
            "\"q",
            "q\"",
            "`x`",
            "${x}",
            "${a:-${b",
            "$( ",
            "$((",
            ")) ",
            "\\",
            "\\\\",
            "#c ",
            " x ",
            "echo ",
            "case ",
            "esac",
            "esac)",
            ";; ",
            "; ",
            "&&",
            "in ",
            "<<EOF",
            "EOF",
            "<<<",
            "a=(",
            "declare -a ",
            "local ",
        ];
        let mut rng = Lcg(0x7066_3800_0001);
        for _case in 0..3000u64 {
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
            assert_incremental_matches_full(&lines);
        }
    }
}

#[cfg(test)]
mod compound_residual_incremental_tests {
    use super::super::{
        compound_residuals_advance, has_unclosed_compound_assignment, CompoundResidualState,
    };

    /// Drive the checkpoint exactly like
    /// `GroupScanFeeder::advance_compound_scan` and assert at EVERY
    /// physical-line prefix that the advance's end state equals the full
    /// scan of that prefix (all twelve fields, `forced_closed` included)
    /// and the open flag equals both the full scan and the
    /// `has_unclosed_compound_assignment` oracle.
    fn assert_incremental_matches_full(lines: &[&str]) {
        let mut chars: Vec<char> = Vec::new();
        let mut resume = 0usize;
        let mut snapshot = CompoundResidualState::default();
        for (line_index, line) in lines.iter().enumerate() {
            if line_index > 0 {
                chars.push('\n');
            }
            chars.extend(line.chars());
            let mut state = snapshot.clone();
            let park = compound_residuals_advance(&chars, resume, &mut state);
            let mut full = CompoundResidualState::default();
            let _ = compound_residuals_advance(&chars, 0, &mut full);
            let text: String = chars.iter().collect();
            assert_eq!(
                state, full,
                "end state at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_open(),
                full.is_open(),
                "open flag at prefix {line_index} of {lines:?} ({text:?})"
            );
            assert_eq!(
                state.is_open(),
                has_unclosed_compound_assignment(&text),
                "oracle answer at prefix {line_index} of {lines:?} ({text:?})"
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
    fn incremental_matches_full_required_shapes() {
        // ISSUE #78 family: multi-line compound array assignment.
        assert_incremental_matches_full(&["plugins=(", "a", "b", ")"]);
        assert_incremental_matches_full(&["declare -a d=(", "1", "2", ")"]);
        assert_incremental_matches_full(&["local arr+=(", "x", ")"]);
        // nested parens inside the compound list
        assert_incremental_matches_full(&["a=(", "b (", "c))"]);
        // words straddling the line boundary (word accumulation is carried)
        assert_incremental_matches_full(&["plug", "ins=(a b", ")"]);
        // `${` span inside the list closing on a later line
        assert_incremental_matches_full(&["arr=(${x", "})"]);
        // `$(` inside the list closing on a later line
        assert_incremental_matches_full(&["arr=($(echo a", "))"]);
        // comments inside the list do not close it
        assert_incremental_matches_full(&["a=(", "1 # ) not a closer", "2", ")"]);
        // quotes inside the list elements
        assert_incremental_matches_full(&["a=(", "'b ()'", "\"c )\"", ")"]);
        // backtick unit inside the list closing on a later line
        assert_incremental_matches_full(&["a=(x `echo y", "`)"]);
    }

    #[test]
    fn incremental_matches_full_park_shapes() {
        // Unbalanced `$(` inside a compound list: forced_closed (the
        // original early `return false`) commits for every prefix where the
        // unit does not close, and the park re-derives it so the prefix
        // that finally closes the unit re-opens the compound answer.
        assert_incremental_matches_full(&["a=(x $(b", "c"]);
        assert_incremental_matches_full(&["a=(x $(b", "c))"]);
        assert_incremental_matches_full(&["a=(x $(b", "c)", ")"]);
        // Unbalanced backtick: same forced_closed discipline.
        assert_incremental_matches_full(&["a=(x `b", "c"]);
        assert_incremental_matches_full(&["a=(x `b", "c`)"]);
        // `${` span whose jump is only decided on the later line.
        assert_incremental_matches_full(&["a=(${x:-'", "'} b", ")"]);
        // An `esac)` lookahead inside a `$(` unit that runs off the end.
        assert_incremental_matches_full(&["a=($(case a in x) esac)", ";; )"]);
        // A `name=(` that only appears on the second line.
        assert_incremental_matches_full(&["echo x", "a=(b", ")"]);
    }

    /// Deterministic LCG (same generator as the comsub fuzz module).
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

    /// Seeded fuzz for the compound class: random assignment/command-dense
    /// soups split into physical lines must satisfy incremental == full at
    /// every prefix (including the forced_closed early-terminal).
    #[test]
    fn incremental_matches_full_randomized() {
        const FRAGMENTS: &[&str] = &[
            "a=(",
            "b=(",
            "declare -a ",
            "declare ",
            "local ",
            "export ",
            "readonly ",
            "typeset ",
            "a+=",
            "a=",
            "echo ",
            "x ",
            ")",
            "(",
            "${",
            "}",
            "${x}",
            "$(",
            "$( ",
            ")) ",
            "`",
            "`x`",
            "'",
            "\"",
            "'q'",
            "\"q\"",
            "$'",
            "\\",
            "#c ",
            "; ",
            "&&",
            "|",
            " in ",
            "case ",
            "esac",
            "esac)",
            ";; ",
            "-a ",
            "-f ",
        ];
        let mut rng = Lcg(0x636f_6d70_0001);
        for _case in 0..3000u64 {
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
            assert_incremental_matches_full(&lines);
        }
    }
}
