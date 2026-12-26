//! Parse-time mode-flip scanning (`extglob`, `set -o posix`, and POSIX `time -`).

use super::{Token, TokenKind};

/// What a top-level line's tokens say about the parse-time extglob gate.
pub(super) enum ExtglobFlip {
    None,
    /// `shopt -s extglob` seen: later lines parse with the gate open.
    Enable,
    /// `shopt -u extglob` seen: later lines parse with the gate closed.
    Disable,
}

/// Separate effects detected on a top-level logical line so a `set -n` does
/// not discard an earlier `shopt` flip, and later `shopt` commands after
/// `set -n` do not flip the gate.
pub(super) struct ExtglobLineEffect {
    pub(super) flip: ExtglobFlip,
    pub(super) execution_off: bool,
}

/// Detect a top-level `shopt -s/-u extglob` (or `set -n`) command in a
/// tokenized logical line. `shopt` commands nested inside a compound
/// (function body, brace group, subshell, if/while/for/case) do not count:
/// GNU parses the whole enclosing definition before any of its body
/// commands could execute (verified: GNU 5.3.0 rejects
/// `g() { shopt -s extglob; case x in ?(a)) :;; esac; }` with rc 2).
pub(super) fn line_extglob_mode_change(tokens: &[Token]) -> ExtglobLineEffect {
    let mut flip = ExtglobFlip::None;
    let mut execution_off = false;
    let mut command_start = true;
    // Compound opener stack (innermost last). A closer pops only when it
    // matches the top, so a case-clause `)` inside `case ... esac` never
    // pops the case frame, and a folded `{ ... }' keyword token (a complete
    // compound in one token) neither opens nor closes a frame.
    let mut compound: Vec<&'static str> = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        let is_separator = token.line_break
            || matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Pipe
                    | TokenKind::PipeErr
            );
        if is_separator {
            command_start = true;
            index += 1;
            continue;
        }
        if token.kind == TokenKind::Keyword {
            let closes = match token.value.as_str() {
                "}" => Some("}"),
                ")" => Some(")"),
                "fi" => Some("fi"),
                "done" => Some("done"),
                "esac" => Some("esac"),
                "]]" => Some("]]"),
                _ => None,
            };
            let opens = match token.value.as_str() {
                "{" => Some("}"),
                "(" => Some(")"),
                "if" => Some("fi"),
                "while" | "until" | "for" | "select" => Some("done"),
                "case" => Some("esac"),
                "[[" => Some("]]"),
                _ => None,
            };
            if let Some(closer) = closes {
                if compound.last() == Some(&closer) {
                    compound.pop();
                }
            } else if let Some(closer) = opens {
                if !token.value.starts_with('{') || token.value.trim() == "{" {
                    compound.push(closer);
                }
            }
        }
        if command_start && compound.is_empty() {
            if token.kind == TokenKind::Word && token.value == "shopt" {
                if let Some(enabled) = shopt_extglob_change(&tokens[index + 1..]) {
                    flip = if enabled {
                        ExtglobFlip::Enable
                    } else {
                        ExtglobFlip::Disable
                    };
                }
            } else if token.kind == TokenKind::Word
                && token.value == "set"
                && tokens[index + 1..]
                    .iter()
                    .take_while(|next| next.kind == TokenKind::Word)
                    .any(|next| next.value == "-n")
            {
                execution_off = true;
                break;
            }
        }
        command_start = false;
        index += 1;
    }
    ExtglobLineEffect {
        flip,
        execution_off,
    }
}

/// `shopt` argument scan: does this command turn `extglob` on or off?
/// Mirrors the argument walk of GNU `shopt_builtin`
/// (builtins/shopt.def:292-340) and `toggle_shopts` (shopt.def:469-485):
/// internal_getopt consumes the `-p/-s/-u/-o/-q` flags, then EVERY
/// remaining word is an option NAME — each recognized name is set or unset,
/// and an unrecognized name only fails that one entry (shopt_error,
/// shopt.def:472-476) while the walk continues. So `shopt -s nullglob
/// extglob` DOES turn extglob on for later parses (shopt.def:640 propagates
/// extglob_flag to the parser's extended_glob; read_token_word then accepts
/// `@(` at parse.y:5464-5466) — the printf.tests line-358 form. Two GNU
/// error paths set nothing and must report no flip: `-s` and `-u` together
/// ("cannot set and unset shell options simultaneously", shopt.def:327-330)
/// and an unknown flag letter (builtin_usage, shopt.def:317-318). A `-o`
/// invocation routes extglob through set_shopt_o_options, where it is not
/// a -o option name and is never set (shopt.def:337-341) — also no flip.
fn shopt_extglob_change(args: &[Token]) -> Option<bool> {
    // The single mode GNU collects from the flags (-s/-u; both = error).
    let mut mode = None;
    // `shopt -o(-s|-u) ...` sets only -o option names, never extglob.
    let mut o_names_only = false;
    let mut flags_ended = false;
    for token in args {
        if token.kind != TokenKind::Word {
            // A redirection (`shopt -s extglob 2>/dev/null`) is not part of
            // the builtin's WORD_LIST (GNU loptend skips it), so it only
            // ENDS the scan here — an `extglob' name already seen still
            // counts.
            break;
        }
        if !flags_ended {
            if token.value == "--" {
                flags_ended = true;
                continue;
            }
            if token.value.starts_with('-') && token.value != "-" {
                for flag in token.value[1..].chars() {
                    match flag {
                        's' => {
                            if mode == Some(false) {
                                // -s and -u together: GNU fails the whole builtin.
                                return None;
                            }
                            mode = Some(true);
                        }
                        'u' => {
                            if mode == Some(true) {
                                return None;
                            }
                            mode = Some(false);
                        }
                        'o' => o_names_only = true,
                        'p' | 'q' => {}
                        // Unknown flag letter: GNU prints usage and sets nothing.
                        _ => return None,
                    }
                }
                continue;
            }
            flags_ended = true;
        }
        match token.value.as_str() {
            "extglob" => return if o_names_only { None } else { mode },
            // Any other word is one more option NAME for the same mode;
            // GNU continues past names it does not recognize.
            _ => continue,
        }
    }
    None
}

/// GNU parse.y:3286 `time_command_acceptable()`, consulted from
/// `CHECK_FOR_RESERVED_WORD` (parse.y:3179) at the moment the `time`
/// token is read: when POSIX mode is in effect for the reader unit
/// being read AND the next token in the current input line begins with
/// `-`, `time` is not returned as the TIME reserved word (POSIX interp
/// 267). The decision belongs to read time, under the mode the unit
/// STARTED under — a `set -o posix` executed later in the same unit
/// cannot reach back into it (rubash#1520). Freeze it into the token
/// stream here, in the feeder's two pass engines (the sole producers
/// of command token streams): under a POSIX pass, a keyword `time`
/// directly followed by a dash word is reclassified as a plain word,
/// which every downstream consumer already honours — the parser's
/// `is_keyword` folds stay closed and the recorded `word_kinds[0]`
/// tells the executor the head was an ordinary command name. The
/// rubash#1218 execution-time recheck consulted the LIVE mode and so
/// let a same-unit `set` leak into the decision.
pub(super) fn freeze_posix_time_dash_tokens(tokens: &mut [Token], posix: bool) {
    if !posix {
        return;
    }
    for index in 0..tokens.len() {
        let is_time_keyword =
            tokens[index].kind == TokenKind::Keyword && tokens[index].value == "time";
        if !is_time_keyword {
            continue;
        }
        // GNU's peek is character-level over the raw input line: skip
        // blanks, then look at the next character. The next token's raw
        // spelling is exactly that character run — a quoted or escaped
        // dash (`'-p'`, `\-p`) does NOT trigger the rule, an unquoted
        // one does, however short (`time -` included).
        let dash_follows = tokens
            .get(index + 1)
            .is_some_and(|next| next.kind == TokenKind::Word && next.raw.starts_with('-'));
        if dash_follows {
            tokens[index].kind = TokenKind::Word;
        }
    }
}

/// Detect top-level `set -o posix` / `set +o posix` commands in a tokenized
/// logical line, returning the POSIX mode that should apply to later lines.
/// rubash#1955: resumable state of the `set -o posix` flip scan over one
/// accumulating logical line's token list. The scan is a left-to-right
/// fold whose only non-local step is the argument probe after a
/// command-start `set` word; that probe is decisive unless it runs off
/// the end of the list (an argument list cut by the pass boundary), in
/// which case `pending_set` parks the `set` word's index and the next
/// pass re-probes from there before folding the appended delta. The
/// running `result` therefore equals the from-scratch scan's answer over
/// the tokens folded so far, on every pass.
#[derive(Clone)]
pub(super) struct LinePosixScan {
    result: Option<bool>,
    command_start: bool,
    pending_set: Option<usize>,
    upto: usize,
}

impl LinePosixScan {
    pub(super) fn new() -> Self {
        LinePosixScan {
            result: None,
            command_start: true,
            pending_set: None,
            upto: 0,
        }
    }

    pub(super) fn reset(&mut self) {
        *self = LinePosixScan::new();
    }
}

pub(super) fn line_posix_mode_change(
    scan: &mut LinePosixScan,
    tokens: &[Token],
    tail_resumed: bool,
) -> Option<bool> {
    if !tail_resumed || scan.upto > tokens.len() {
        scan.reset();
    }
    // A parked `set` word is re-probed first: it sits at a command start,
    // and the tokens after it up to the old watermark were all Words (the
    // probe consumed them), so re-entering the fold at its index with
    // `command_start` set replays the from-scratch scan exactly.
    let mut index = match scan.pending_set {
        Some(set_index) => {
            scan.command_start = true;
            set_index
        }
        None => scan.upto,
    };
    while index < tokens.len() {
        let token = &tokens[index];
        let is_separator = token.line_break
            || matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Pipe
                    | TokenKind::PipeErr
            );
        if is_separator {
            scan.command_start = true;
            index += 1;
            continue;
        }
        if scan.command_start && token.kind == TokenKind::Word && token.value == "set" {
            match set_command_posix_probe(&tokens[index + 1..]) {
                SetPosixProbe::Flip(enabled) => scan.result = Some(enabled),
                SetPosixProbe::Decided => {}
                SetPosixProbe::Undecided => {
                    scan.pending_set = Some(index);
                    scan.command_start = false;
                    scan.upto = tokens.len();
                    return scan.result;
                }
            }
        }
        scan.command_start = false;
        index += 1;
    }
    scan.pending_set = None;
    scan.upto = tokens.len();
    scan.result
}

/// The `set` argument probe, classified. `Decided` covers every outcome
/// the pre-#1955 `set_command_posix_change` reached without exhausting
/// the token slice (including "no flip"); `Undecided` is exactly the
/// exhaustion outcomes — all-Word arguments with no verdict, or a
/// trailing `-o`/`+o` whose option name has not been lexed yet — where
/// appended tokens can still change the answer.
enum SetPosixProbe {
    Flip(bool),
    Decided,
    Undecided,
}

fn set_command_posix_probe(tokens: &[Token]) -> SetPosixProbe {
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        if token.kind != TokenKind::Word {
            return SetPosixProbe::Decided;
        }
        let value = token.value.as_str();
        if value == "--" {
            return SetPosixProbe::Decided;
        }
        if value == "-o" || value == "+o" {
            let Some(next) = tokens.get(index + 1) else {
                return SetPosixProbe::Undecided;
            };
            if next.kind == TokenKind::Word && next.value == "posix" {
                return SetPosixProbe::Flip(value == "-o");
            }
            return SetPosixProbe::Decided;
        }
        if value.starts_with('-') || value.starts_with('+') {
            index += 1;
            continue;
        }
        return SetPosixProbe::Decided;
    }
    SetPosixProbe::Undecided
}
