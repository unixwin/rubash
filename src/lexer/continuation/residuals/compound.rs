//! Compound-statement and case-depth residual scanner.

use super::*;

const DECLARATION_COMMAND_WORDS: [&str; 5] = ["declare", "typeset", "local", "export", "readonly"];

pub(super) fn is_identifier_head(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

pub(super) fn is_identifier_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

pub(super) fn valid_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if is_identifier_head(first) => {}
        _ => return false,
    }
    chars.all(is_identifier_char)
}

/// `name=` / `name+=` / `name[subscript]=...` prefix (anything may follow `=`).
pub(super) fn assignment_prefix_word(word: &str) -> bool {
    let Some(eq) = word.find('=') else {
        return false;
    };
    let head = &word[..eq];
    let head = head.strip_suffix('+').unwrap_or(head);
    let Some(open) = head.find('[') else {
        return valid_identifier(head);
    };
    head.ends_with(']') && valid_identifier(&head[..open])
}

/// True when the logical line ends inside an unclosed compound array
/// assignment: a `name=(` / `name+=(` word whose parentheses are still open
/// at end of line. GNU parse.y keeps reading physical lines until the
/// matching `)` closes the compound assignment word, so the line-oriented
/// collector must not finalize the logical line there (ISSUE #78: a
/// multi-line `plugins=(...)` rc assignment used to execute its elements as
/// commands).
///
/// GNU only continues for an assignment word in command position, in the
/// assignment-prefix region of a command (`x=1 a=(...`), or as an operand of
/// a declaration builtin (`declare -a b=(...`). Any other adjacent `name=(`
/// (`echo a=(b`) is an immediate syntax error in GNU, so it must NOT swallow
/// the following lines: the collector finalizes the logical line and the
/// parser reports the error.
#[cfg(test)]
pub(in crate::lexer::continuation) fn has_unclosed_compound_assignment(input: &str) -> bool {
    // rubash#292 plan-B shape (perf8): this is the full-buffer oracle; the
    // join gate (GroupScanFeeder::advance_compound_scan) drives
    // compound_residuals_advance incrementally over the same bytes.
    let chars = input.chars().collect::<Vec<_>>();
    let mut state = CompoundResidualState::default();
    let _ = compound_residuals_advance(&chars, 0, &mut state);
    state.is_open()
}

/// rubash#2309: the compound scan's state at a logical-line boundary —
/// `state` replayed through the newline that ends the line, exactly the
/// state the full-buffer scan reaches between the two lines. Every
/// other residual machine's state genuinely restarts per logical line
/// (an open quote/substitution holds its own line open, so a commit
/// implies it closed), but the case region (parse.y:3379/3396
/// PST_CASEPAT) spans logical lines without holding any gate open: the
/// feeder commits `case WORD in` as its own logical line, and the arm
/// line that follows must still be scanned inside the region or the
/// pattern `)` poisons the arm body's first word. The feeder's
/// checkpoint driver carries this boundary state into the next logical
/// line's checkpoint instead of resetting to `Default` whenever a case
/// is open; with no case open the replayed state equals the reset for
/// every field the next line can observe (a pending word is flushed by
/// the newline either way it is carried).
pub(in crate::lexer) fn compound_line_boundary_state(
    state: &CompoundResidualState,
) -> CompoundResidualState {
    let mut boundary = state.clone();
    let _ = compound_residuals_advance(&['\n'], 0, &mut boundary);
    boundary
}

/// Every scan local of the unclosed-compound-assignment checker,
/// checkpointable across physical lines (rubash#292 plan-B shape, perf8
/// lane).
///
/// GNU anchor: parse.y:3557 read_token streams tokens (the `name=(`
/// compound-assignment word keeps the reader open until its matching `)`,
/// parse.y read_token_word assignment handling / gather the array list);
/// this checker's char-machine is a left-to-right DFA over the same bytes,
/// so its locals are resumable in isolation. The non-position-local
/// decisions are the atomic forward skips (`${` span, `$(...)`/backtick
/// units) plus the two EARLY TERMINALS (`return false` on an unbalanced
/// `$(`/backtick unit): both overrode any accumulated `compound_depth`,
/// which [`CompoundResidualState::forced_closed`] records so the parked
/// answer stays exact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompoundResidualState {
    pub(crate) compound_depth: usize,
    pub(crate) single: bool,
    pub(crate) double: bool,
    pub(crate) ansi_single: bool,
    pub(crate) escaped: bool,
    pub(crate) in_comment: bool,
    pub(crate) comment_start: bool,
    pub(crate) word: String,
    pub(crate) word_pure: bool,
    pub(crate) seen_command_word: bool,
    pub(crate) declaration_context: bool,
    /// rubash#2309: case-region tracking (GNU's PST_CASEPAT model,
    /// parse.y:3379/3396 sets it at the case `in`, parse.y:3438 clears
    /// it at `esac`). `case_depth` counts open `case` commands;
    /// `case_stage` is the preamble progression (0 = none, 1 = saw
    /// `case`, 2 = subject completed, 3 = saw `in`); while
    /// `case_pattern_region` holds, the scan is between `in` (or an arm
    /// terminator) and the pattern list's closing `)`: pattern words
    /// are data (no assignment is acceptable there, parse.y:3163-3164)
    /// and the `)` ends the list instead of closing a command.
    pub(crate) case_depth: usize,
    pub(crate) case_stage: u8,
    pub(crate) case_pattern_region: bool,
    /// Pattern-internal parenthesis depth (extglob groups) while
    /// `case_pattern_region` holds: a `)` at depth > 0 is group text,
    /// one at depth 0 ends the pattern list.
    pub(crate) case_pattern_depth: usize,
    /// Whether the current pattern list has consumed any pattern
    /// content yet (a word segment, a group, or the list's own leading
    /// paren). Only a `(` read before any pattern content is the list's
    /// leading paren (parse.y:1227-1234: `'(' pattern ')'`); a `(` after
    /// content — including at the very start of a pattern that begins
    /// with an extglob operator word like `@` — nests
    /// `case_pattern_depth` instead, so `@(foo|bar))` keeps its first
    /// `)` as group text and its second as the list close.
    pub(crate) case_pattern_has_content: bool,
    /// Whether the next completed word starts where a reserved word is
    /// live (the staged case machine's `word_boundary`: set by
    /// separators and by keywords that admit a following keyword,
    /// cleared by plain-word completion and by expansion units).
    pub(crate) case_word_boundary: bool,
    /// An unbalanced `$(`/backtick unit forced the original loop's early
    /// `return false` — the terminal answer is false regardless of the
    /// accumulated `compound_depth` at that point.
    pub(crate) forced_closed: bool,
}

impl Default for CompoundResidualState {
    fn default() -> Self {
        // The original scan's initial locals: comment_start and word_pure
        // start set; everything else is empty/false.
        Self {
            compound_depth: 0,
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            in_comment: false,
            comment_start: true,
            word: String::new(),
            word_pure: true,
            seen_command_word: false,
            declaration_context: false,
            case_depth: 0,
            case_stage: 0,
            case_pattern_region: false,
            case_pattern_depth: 0,
            case_pattern_has_content: false,
            case_word_boundary: true,
            forced_closed: false,
        }
    }
}

impl CompoundResidualState {
    /// The join gate's question: is a `name=(` compound assignment still
    /// open? `forced_closed` encodes the original scan's early `return
    /// false` (an unbalanced `$(`/backtick unit reports "no compound
    /// assignment" even at compound_depth > 0).
    pub(crate) fn is_open(&self) -> bool {
        !self.forced_closed && self.compound_depth > 0
    }
}

/// A re-derivation point returned by [`compound_residuals_advance`] (same
/// soundness rules as [`QuotesResidualPark`] / [`ComsubResidualPark`],
/// rubash#292).
pub(crate) struct CompoundResidualPark {
    /// Char index (absolute, into the buffer passed to the advance fn)
    /// where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: CompoundResidualState,
}

/// Advance the compound-assignment scan over `chars[from..]` starting from
/// `state`, leaving `state` as the scan's end state, and return the FIRST
/// undecided position, if any. See [`quotes_residuals_advance`] for the
/// equivalence contract; the compound machine's parks are:
/// - a `${` span whose body scan did not close on this buffer (the
///   committed path steps past `${` and scans the body as ordinary text,
///   whose `(`/`)`/quote bytes a longer buffer would jump wholesale);
/// - a `$(` unit whose atomic skip failed (the original loop's early
///   `return false` — `forced_closed` — is committed for THIS prefix, and
///   the park re-derives the skip on the next line);
/// - a unit that closed through an off-the-end `esac)` lookahead;
/// - an unclosed backtick unit (early `return false`, same treatment).
///   niubash#1152: a word made only of quoted/escaped spans (`"$X"`,
///   `'x'`, `\x`, `$'x'`) never reaches `state.word` — the quote and
///   backslash arms only flip flags — but it is still one completed word
///   token (GNU read_token returns one word per token), and the case
///   tracker must hear about it exactly as it hears about a buffered
///   word: the tracker's impure branch fills the case subject slot and
///   ends the directly-after-`in` window. Without this, a purely-quoted
///   case subject never registers, `in` fills the subject slot itself,
///   the pattern region never arms, and the first arm body's multi-line
///   `name=(` misses `opens_compound` — the feeder then cuts the group
///   mid-array and the parser meets an orphaned `)`. Because the buffer
///   is empty, no bare keyword can be read out of the word, so quoted
///   `esac`/`case`/`in` text stays data, never a keyword. Returns the
///   tracker's esac verdict, always false for an unbuffered word.
pub(super) fn case_region_after_unbuffered_word(
    state: &mut CompoundResidualState,
    end_ch: char,
    chars: &[char],
    end_index: usize,
) -> bool {
    if state.case_pattern_region {
        // A word segment inside the pattern list is pattern content,
        // mirroring the non-empty branch of case_region_after_word.
        state.case_pattern_has_content = true;
    }
    case_region_after_word(state, end_ch, chars, end_index)
}

pub(crate) fn compound_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut CompoundResidualState,
) -> Option<CompoundResidualPark> {
    let mut index = from.min(chars.len());
    let mut park: Option<CompoundResidualPark> = None;

    while index < chars.len() {
        let ch = chars[index];

        if state.in_comment {
            if ch == '\n' {
                state.in_comment = false;
                state.comment_start = true;
                if state.compound_depth == 0 {
                    state.seen_command_word = false;
                    state.declaration_context = false;
                    state.case_word_boundary = true;
                }
            }
            index += 1;
            continue;
        }

        if state.escaped {
            state.escaped = false;
            state.comment_start = false;
            index += 1;
            continue;
        }

        if ch == '\n' && !state.single && !state.double && !state.ansi_single {
            state.comment_start = true;
            if state.compound_depth == 0 {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                } else if !state.word_pure {
                    // niubash#1152: the completed word was made only of
                    // quoted/escaped spans — register it with the case
                    // tracker like a buffered word.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                }
                // rubash#2309: a separator completes the current word
                // even when nothing reached the buffer — a word made
                // only of quoted/expansion spans (`"ab"`, `$(x)`) leaves
                // the buffer empty but `word_pure` false, and that
                // impurity belongs to the completed word, never to the
                // next one (GNU read_token returns one word per token;
                // the next word starts bare). Reset it here or the next
                // word's `name=(` gate misreads it as expansion text
                // (`echo "a b"; G=(` never opened).
                state.word_pure = true;
                state.seen_command_word = false;
                state.declaration_context = false;
                state.case_word_boundary = true;
            }
            index += 1;
            continue;
        }

        if ch == '#' && !state.single && !state.double && !state.ansi_single && state.comment_start
        {
            state.in_comment = true;
            index += 1;
            continue;
        }

        if ch.is_whitespace() && !state.single && !state.double && !state.ansi_single {
            state.comment_start = true;
            if state.compound_depth == 0 {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                } else if !state.word_pure {
                    // niubash#1152: see the '\n' arm.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                }
                // See the '\n' arm: a quoted/expansion-only word leaves
                // the buffer empty; its impurity must not leak into
                // the next word.
                state.word_pure = true;
            }
            index += 1;
            continue;
        }

        if state.ansi_single {
            if ch == '\\' {
                state.escaped = true;
            } else if ch == '\'' {
                state.ansi_single = false;
            }
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if ch == '\\' && !state.single {
            state.escaped = true;
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'$') {
            index += 2;
            continue;
        }
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'\'') {
            state.ansi_single = true;
            state.comment_start = false;
            state.word_pure = false;
            index += 2;
            continue;
        }

        // A `${...}` parameter expansion is opaque to parenthesis balancing.
        // perf8 park (rubash#292 discipline): a span that did not close on
        // THIS buffer is not decided — the committed path below steps past
        // `${` and scans the body as ordinary text (its `(`/`)` bytes
        // balancing parens, its quotes toggling), but a longer buffer closes
        // the span and jumps its whole body.
        if ch == '$' && !state.single && !state.double && chars.get(index + 1) == Some(&'{') {
            // rubash#281 (captain-applied perf3 proposal): zero-copy view;
            // slice includes the `${` opener per the chars API contract.
            let body = &chars[index..];
            let context = crate::lexer::dolbrace::BraceContext {
                outer_double_quote: false,
                posix: false,
                replacement_context: false,
                initial_state: crate::lexer::dolbrace::DolbraceState::Param,
            };
            if let Some(scan) =
                crate::lexer::dolbrace::scan_braced_parameter_body_chars(body, context)
            {
                if state.compound_depth == 0 {
                    // A completed expansion unit is a word token: it can
                    // be the case subject, and a following word is no
                    // longer at a reserved-word boundary.
                    if state.case_stage == 1 {
                        state.case_stage = 2;
                    }
                    state.case_word_boundary = false;
                }
                index += 2 + scan.end;
            } else {
                if park.is_none() {
                    park = Some(CompoundResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                index += 2;
            }
            state.comment_start = false;
            state.word_pure = false;
            continue;
        }

        // A `$(...)` / `$((...))` command substitution is opaque to
        // parenthesis balancing; an unbalanced one is reported by
        // has_unclosed_command_substitution instead — the original loop
        // returned false IMMEDIATELY there (`forced_closed`), and the park
        // re-derives the skip so a longer buffer that closes the unit
        // resumes the scan instead.
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'(') {
            if let Some((end, unit_decided)) = skip_parenthesized_unit_ex(chars, index + 1) {
                if !unit_decided && park.is_none() {
                    park = Some(CompoundResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                if state.compound_depth == 0 {
                    // A completed expansion unit is a word token: it can
                    // be the case subject, and a following word is no
                    // longer at a reserved-word boundary.
                    if state.case_stage == 1 {
                        state.case_stage = 2;
                    }
                    state.case_word_boundary = false;
                }
                index = end;
                state.comment_start = false;
                state.word_pure = false;
                continue;
            }
            if park.is_none() {
                park = Some(CompoundResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
            state.forced_closed = true;
            return park;
        }

        if ch == '`' && !state.single && !state.double {
            if let Some(end) = skip_backtick_unit(chars, index) {
                if state.compound_depth == 0 {
                    // A completed expansion unit is a word token: it can
                    // be the case subject, and a following word is no
                    // longer at a reserved-word boundary.
                    if state.case_stage == 1 {
                        state.case_stage = 2;
                    }
                    state.case_word_boundary = false;
                }
                index = end;
                state.comment_start = false;
                state.word_pure = false;
                continue;
            }
            if park.is_none() {
                park = Some(CompoundResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
            state.forced_closed = true;
            return park;
        }

        if ch == '\'' && !state.double {
            state.single = !state.single;
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if ch == '"' && !state.single {
            state.double = !state.double;
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if state.single || state.double {
            index += 1;
            continue;
        }

        if ch == '(' && state.compound_depth == 0 {
            // rubash#2309: inside a case pattern list a `(` is pattern
            // text — the pattern list's own leading paren or an extglob
            // group (parse.y:1227-1234 pattern_list: `'(' pattern ')'`).
            // It opens no assignment (no assignment word is acceptable
            // under PST_CASEPAT, parse.y:3163-3164) and no subshell list
            // context; it only nests the pattern's parenthesis depth,
            // whose matching `)` the `)` arm treats as group text until
            // the depth returns to 0.
            if state.case_pattern_region {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                    state.word_pure = true;
                } else if !state.word_pure {
                    // niubash#1152: a quoted pattern segment before an
                    // extglob `(` is pattern content too.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                    state.word_pure = true;
                }
                // Only a `(` before any pattern content is the pattern
                // list's own leading paren (parse.y:1227-1234); its `)`
                // at group depth 0 closes the list. A `(` after content
                // — an extglob group, including one that starts the
                // pattern (`@(foo|bar))`) — nests the group depth, and
                // its `)` stays group text.
                if state.case_pattern_depth > 0 || state.case_pattern_has_content {
                    state.case_pattern_depth += 1;
                }
                state.case_pattern_has_content = true;
                state.comment_start = true;
                index += 1;
                continue;
            }
            let opens_compound = state.word_pure
                && state
                    .word
                    .strip_suffix('=')
                    .map(|head| {
                        let head = head.strip_suffix('+').unwrap_or(head);
                        valid_identifier(head)
                    })
                    .unwrap_or(false)
                && (!state.seen_command_word || state.declaration_context);
            if opens_compound {
                state.compound_depth = 1;
                state.word.clear();
                state.word_pure = true;
                // A `#` may start a comment right after the opening paren.
                state.comment_start = true;
                index += 1;
                continue;
            }
            // A subshell/grouping paren is not itself an assignment opener
            // (GNU reports `echo a=(b` immediately instead of continuing —
            // the `opens_compound` check above already failed on the
            // argument-position state), but the paren OPENS a list context:
            // the word after `(` is at command position again, where an
            // assignment word is acceptable (parse.y:3157-3164
            // command_token_position / assignment_acceptable over the
            // previous token; the subshell grammar reads a compound_list).
            // rubash#2274: leaving `seen_command_word` set here made
            // `( A=(\n...` read as closed, exactly like the `f() { A=(`
            // shape whose `{` the classifier now resets.
            if !state.word.is_empty() {
                case_region_after_word(state, ch, chars, index);
                let mut seen_command_word = state.seen_command_word;
                let mut declaration_context = state.declaration_context;
                classify_top_level_word(
                    &state.word,
                    &mut seen_command_word,
                    &mut declaration_context,
                );
                state.seen_command_word = seen_command_word;
                state.declaration_context = declaration_context;
                state.word.clear();
                state.word_pure = true;
            } else if !state.word_pure {
                // niubash#1152: see the pattern-region branch above.
                case_region_after_unbuffered_word(state, ch, chars, index);
                state.word_pure = true;
            }
            if state.case_pattern_region {
                // rubash#2309: the flushed word was the case `in`
                // (`case WORD in(`): this paren is the pattern list's
                // leading paren, not a subshell — the pattern region
                // owns the position model until the list's `)`, which
                // arrives at group depth 0 like every list close.
                state.case_pattern_has_content = true;
                state.comment_start = true;
                index += 1;
                continue;
            }
            state.seen_command_word = false;
            state.declaration_context = false;
            state.case_word_boundary = true;
            state.comment_start = true;
            index += 1;
            continue;
        }

        if ch == '(' && state.compound_depth > 0 {
            state.compound_depth += 1;
            state.comment_start = true;
            index += 1;
            continue;
        }

        if ch == ')' {
            if state.compound_depth > 0 {
                state.compound_depth -= 1;
                state.word.clear();
                state.word_pure = true;
            } else if state.case_pattern_region {
                // rubash#2309: in a case pattern list, the `)` that
                // returns the pattern depth to 0 ends the list and the
                // arm body begins — a compound_list at command position
                // (parse.y:1227 pattern_list: `pattern ')' compound_list`,
                // parse.y:1232 for the `'(' pattern ')'` form). The word
                // before it is pattern text, unless it is `esac`, which
                // closes the whole case instead (case_region_after_word
                // decides). Leaving `seen_command_word` set here — the
                // generic path below — made the body's first
                // `name=(` read as an argument-position paren, so a
                // multi-line array assignment opening an arm body never
                // opened at all.
                let esac_closed = if !state.word.is_empty() {
                    let esac_closed = case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                    state.word_pure = true;
                    esac_closed
                } else if !state.word_pure {
                    // niubash#1152: a quoted pattern segment (`"esac"`)
                    // is pattern data, never the keyword — the tracker
                    // call only advances the stage bookkeeping and
                    // always returns false for an unbuffered word.
                    let esac_closed = case_region_after_unbuffered_word(state, ch, chars, index);
                    state.word_pure = true;
                    esac_closed
                } else {
                    false
                };
                if esac_closed {
                    state.seen_command_word = true;
                } else if state.case_pattern_depth > 0 {
                    // An extglob group's close: group text — the
                    // pattern list goes on.
                    state.case_pattern_depth -= 1;
                    state.comment_start = true;
                    state.case_word_boundary = true;
                    index += 1;
                    continue;
                } else {
                    // The pattern list's close (its leading paren's
                    // match, or the bare-pattern form): the arm body
                    // begins at command position.
                    state.case_pattern_region = false;
                    state.case_pattern_has_content = false;
                    state.seen_command_word = false;
                    state.declaration_context = false;
                }
                state.case_word_boundary = true;
            } else {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                    state.word_pure = true;
                } else if !state.word_pure {
                    // niubash#1152: see the pattern-region branch above.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                    state.word_pure = true;
                }
                state.seen_command_word = true;
                state.case_word_boundary = true;
            }
            state.comment_start = true;
            index += 1;
            continue;
        }

        if ch == ';' || ch == '|' || ch == '&' {
            if state.compound_depth == 0 {
                let word_was_empty = state.word.is_empty();
                if !word_was_empty {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                } else if !state.word_pure {
                    // niubash#1152: the separator completes a
                    // quoted/escaped-only word (`case "$X";` shapes and
                    // pattern alternation `"a"|...` alike).
                    case_region_after_unbuffered_word(state, ch, chars, index);
                }
                // A separator ends the simple command whether or not a
                // word was pending at it: when whitespace already flushed
                // the word (`true && A=(...`), the reset must still land,
                // or the next word never re-enters the assignment-prefix
                // region (parse.y:3157-3164 command_token_position;
                // rubash#2274). The purity reset lands unconditionally
                // for the same reason (rubash#2309): a quoted-only word
                // (`echo "a b"; A=(...`) leaves an empty buffer, and its
                // impurity is the completed word's, not the next one's.
                state.word_pure = true;
                state.seen_command_word = false;
                state.declaration_context = false;
                if word_was_empty {
                    state.case_word_boundary = true;
                }
                // rubash#2309: `;;`, `;&` and `;;&` end a case arm body
                // (parse.y:1237-1247 case_clause_sequence: SEMI_SEMI /
                // SEMI_AND / SEMI_SEMI_AND) — the next pattern list
                // begins, so the pattern region re-arms. The terminator
                // is a single token: only an immediately adjacent second
                // `;` (or the `&` of `;&`) counts, never one across a
                // newline or whitespace.
                if ch == ';'
                    && state.case_depth > 0
                    && chars
                        .get(index + 1)
                        .is_some_and(|next| *next == ';' || *next == '&')
                {
                    state.case_pattern_region = true;
                    state.case_pattern_depth = 0;
                    state.case_pattern_has_content = false;
                }
            }
            state.comment_start = true;
            index += 1;
            continue;
        }

        state.word.push(ch);
        state.comment_start = false;
        index += 1;
    }

    park
}

/// Reserved words that introduce a command list (or a single command):
/// the word AFTER one of them is at command position, where an
/// assignment word is acceptable again (parse.y:3157-3164
/// command_token_position / assignment_acceptable; the grammar reads a
/// compound_list after `{`/`then`/`do`/`else`, a condition list after
/// `if`/`elif`/`while`/`until`, and a pipeline after `!`/`time`).
/// rubash#2274: without this arm the classifier marked every such word
/// as a plain command word, so a same-line `name=(` after the opener
/// (`f() { A=(`, `then A=(`, `do A=(`) never re-entered the
/// assignment-prefix region and the compound scan read the still-open
/// array list as closed.
const COMMAND_LIST_OPENER_WORDS: [&str; 10] = [
    "{", "then", "do", "else", "if", "elif", "while", "until", "!", "time",
];

/// The non-whitespace character before a word that ends at
/// `end_index` (the word's own bytes are the `word.len()` chars right
/// before it; only called for pure words, whose bytes are contiguous).
/// Mirrors the staged case machine's backward previous-token evidence
/// (parse.y:3177-3186: in a pattern list, `esac` is word data only when
/// the previous token is `|` or the pattern-list `(`).
pub(super) fn case_prev_non_ws_char(chars: &[char], end_index: usize, word: &str) -> Option<char> {
    let start = end_index.saturating_sub(word.chars().count());
    let mut back = start;
    while back > 0 && chars[back - 1].is_whitespace() {
        back -= 1;
    }
    if back > 0 {
        Some(chars[back - 1])
    } else {
        None
    }
}

/// rubash#2309: feed one completed top-level word (flushed at
/// `end_index` by the delimiter `end_ch`) to the case-region tracker.
/// The region model is GNU's (parse.y case_command, pattern_list and
/// case_clause_sequence, :1037/:1227/:1237): `case` opens a region
/// preamble, the subject word completes it, `in` arms the pattern
/// region (PST_CASEPAT, parse.y:3379/3396), the pattern list's `)`
/// leaves it (the `)` arm owns that transition), an arm terminator
/// (`;;`/`;&`/`;;&`, fed by the `;` arm) re-arms it, and `esac` closes
/// the innermost case (parse.y:3438). Inside the region a word is
/// pattern data: no keyword but `esac` is live there
/// (parse.y:3177 CHECK_FOR_RESERVED_WORD), and `esac` itself stays
/// data when the previous token is `|` or the pattern-list `(` —
/// while directly after `in` it is the ESAC token unconditionally
/// (the empty case, parse.y:3433-3441). Words inside a pattern's
/// extglob depth are group text throughout.
///
/// Returns true when the word was `esac` closing a case (the `)` arm
/// must not then treat its `)` as a pattern-list close).
pub(super) fn case_region_after_word(
    state: &mut CompoundResidualState,
    end_ch: char,
    chars: &[char],
    end_index: usize,
) -> bool {
    let word = state.word.as_str();
    let boundary = state.case_word_boundary;
    let mut esac_closed = false;
    let mut allows_next = false;
    if state.case_pattern_region && !word.is_empty() {
        // A word segment inside the pattern list is pattern content:
        // a `(` after it nests an extglob group, never the list's own
        // leading paren.
        state.case_pattern_has_content = true;
    }
    if state.word_pure && state.case_pattern_depth == 0 {
        if word == "esac" && state.case_stage == 3 {
            // parse.y:3433-3441: `esac` directly after IN is ESAC —
            // the empty case `case WORD in esac` — unconditionally.
            state.case_depth = state.case_depth.saturating_sub(1);
            state.case_stage = 0;
            state.case_pattern_region = false;
            state.case_pattern_has_content = false;
            esac_closed = true;
            allows_next = true;
        } else if word == "esac"
            && state.case_depth > 0
            && boundary
            && !matches!(
                case_prev_non_ws_char(chars, end_index, word),
                Some('|' | '(')
            )
        {
            // parse.y:3177-3186: every other boundary `esac` is the
            // keyword (after a terminator, at an arm-body start, ...).
            state.case_depth = state.case_depth.saturating_sub(1);
            state.case_stage = 0;
            state.case_pattern_region = false;
            state.case_pattern_has_content = false;
            esac_closed = true;
            allows_next = true;
        } else if word == "case" && state.case_stage == 0 && !state.case_pattern_region && boundary
        {
            state.case_depth += 1;
            state.case_stage = 1;
            // GNU returns `false` for the CASE token here: the subject
            // word that follows is not at a reserved-word boundary.
        } else if word == "in" && state.case_stage == 2 {
            // parse.y:3379/3396: the IN of a case arms PST_CASEPAT.
            // Rule 6 of special_case_tokens: `in` after the subject is
            // the IN token even off a reserved-word boundary.
            state.case_stage = 3;
            state.case_pattern_region = true;
            state.case_pattern_depth = 0;
            state.case_pattern_has_content = false;
            allows_next = true;
        } else {
            // An ordinary word: it completes the subject slot when the
            // preamble is waiting for one, and it ends the
            // directly-after-`in` window once a pattern word has begun.
            if state.case_stage == 1 {
                state.case_stage = 2;
            } else if state.case_stage == 3 {
                state.case_stage = 0;
            }
            // A list-opener keyword read at a boundary admits a
            // following keyword (the staged machine's
            // reserved_word_allows_next); as an argument it does not.
            allows_next = boundary && COMMAND_LIST_OPENER_WORDS.contains(&word);
        }
    } else {
        // A word with expansions/quoting, or a pattern segment inside
        // an extglob group: never a bare keyword, but it still fills
        // the subject slot / ends the after-`in` window.
        if state.case_stage == 1 {
            state.case_stage = 2;
        } else if state.case_stage == 3 {
            state.case_stage = 0;
        }
    }
    state.case_word_boundary = allows_next || matches!(end_ch, ';' | '|' | '&' | '(' | ')' | '\n');
    esac_closed
}

pub(super) fn classify_top_level_word(
    word: &str,
    seen_command_word: &mut bool,
    declaration_context: &mut bool,
) {
    if COMMAND_LIST_OPENER_WORDS.contains(&word) {
        *seen_command_word = false;
        *declaration_context = false;
        return;
    }
    if !*seen_command_word && DECLARATION_COMMAND_WORDS.contains(&word) {
        *declaration_context = true;
        return;
    }
    if assignment_prefix_word(word) {
        // Assignment words keep the command inside its prefix region.
        return;
    }
    if *declaration_context && (word.starts_with('-') || word.starts_with('+')) {
        // Declaration builtin flags (`declare -a`).
        return;
    }
    *seen_command_word = true;
}

/// rubash#292 plan B balanced `(` ... `)` skipper: the `Some`
/// payload additionally reports whether the closure decision is *decided*
/// by the current buffer. The unit's internal `esac)` case-pattern
/// lookahead (`case_pattern_starts_with_esac_chars_ex`) scans PAST the
/// unit's closing `)` looking for `;;` / `esac` / `)` evidence; when that
/// scan runs off the end of the buffer undecided, future text can flip the
/// internal case depth and move (or undo) this closure point, so the
/// caller must park at the `$(` instead of trusting the jump. Every other
/// internal decision is prefix-monotone (a forward scan that already
/// closed keeps its closure point on longer buffers).
pub(super) fn skip_parenthesized_unit_ex(chars: &[char], open: usize) -> Option<(usize, bool)> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    // A case pattern list owns its closing `)` (parse.y `case_item`), so the
    // pattern `)` must not balance the command-substitution parenthesis. Track
    // case depth the same way `has_unclosed_command_substitution` does; without
    // it `$(case a in a) echo x\nesac)` looks balanced at the pattern `)` and
    // the logical line is finalized before `esac)`.
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // rubash#380: pattern-list region bit (parse.y:29 PST_CASEPAT).
    let mut case_pattern_region = false;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word.is_empty()` alone is wrong: `$`, quotes and other
    // non-alphanumeric word characters never reach `word`, so `$(echo $#)`
    // and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;
    let mut undecided = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            // GNU skip_double_quoted (parse.y): inside double quotes a
            // backslash escapes the following character, so `\"` does not
            // close the quote and neither member of the pair can balance a
            // parenthesis. Consume both characters; a backslash before a
            // non-special char is harmless to skip since neither byte is
            // significant to this balancer.
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        // A `<<<` here-string is ONE redirection operator (GNU read_token
        // builds the operator word from consecutive `<`s before dispatching
        // it, parse.y redirection handling), so the second `<` must not pair
        // with the third into a `<<` heredoc header — without this arm,
        // `$(grep -- x <<< "$v")` misreads `<<` mid-operator, the delimiter
        // scan swallows to end-of-input, and the atomic unit skip fails
        // every time (the outer machine's own `<<<` arms below consume the
        // three characters plainly). token_boundary mirrors the `<<` arm:
        // the operand after the operator begins a fresh token.
        if !single
            && !double
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            token_boundary = true;
            index += 3;
            continue;
        }
        // Skip a here-document body so its ) and quote bytes stay opaque to
        // parenthesis balancing, mirroring how GNU make_here_document reads
        // the body from the input stream (parse.y gather_here_documents)
        // instead of feeding it back to the token scanner. Matches the heredoc
        // skip already present in has_unclosed_command_substitution below.
        if !single
            && !double
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            let (next, closes) = skip_heredoc_in_chars_with_closure(chars, index);
            if closes.is_some() {
                return Some((next, !undecided));
            }
            index = next;
            // A heredoc terminator ends on its own line, so the next
            // character begins a fresh token.
            token_boundary = true;
            continue;
        }
        // `parameter_depth` keeps `${#x}` out of the comment rule.
        if ch == '#' && token_boundary && parameter_depth == 0 {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            parameter_depth += 1;
            token_boundary = false;
            index += 2;
            continue;
        }
        if ch == '}' && parameter_depth > 0 {
            parameter_depth -= 1;
            token_boundary = false;
            index += 1;
            continue;
        }
        // Quoted text is a literal word and cannot begin a reserved word.
        if !single && !double {
            update_command_substitution_case_depth_ex(
                chars,
                index,
                ch,
                &mut word,
                &mut case_depth,
                &mut word_boundary,
                &mut current_word_boundary,
                &mut undecided,
                &mut case_pattern_region,
            );
            // GNU read_token_word (parse.y:5377-5397): outside quotes a
            // backslash quotes the next character — it can never act as
            // a paren delimiter, so `$(echo \)` does not close the
            // substitution (comsub-posix.tests:42). The quoted character is
            // word text (a placeholder, since `c\ase` is not `case`), so a
            // following `#` stays mid-word (`\;#` in comsub1.sub); a quoted
            // newline is a line continuation, not word content.
            if ch == '\\' {
                if chars.get(index + 1).is_some_and(|next| *next != '\n') {
                    word.push('\u{1}');
                }
                token_boundary = false;
                index += 2;
                continue;
            }
        }
        match ch {
            // ANSI-C `$'...'` (parse.y:5476-5480 → parse_matched_pair
            // P_ALLOWESC): `\'` inside is an escaped quote, not the close —
            // a plain `'` toggle truncates `$(...$'a\')b'...)` at `')`.
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                token_boundary = false;
                continue;
            }
            '\'' => single = true,
            '"' => double = true,
            '(' if case_depth == 0 => depth += 1,
            ')' if case_depth == 0 => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((index + 1, !undecided));
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}

/// Skip a backtick command substitution starting at `open` (the index of the
/// opening backtick), returning the index just past the closing backtick.
/// Returns `None` if unbalanced.
pub(super) fn skip_backtick_unit(chars: &[char], open: usize) -> Option<usize> {
    let mut index = open + 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}
