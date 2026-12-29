use crate::lexer::Token;
use crate::parser::WordMetadata;

/// rubash#1548: the outcome of scanning the operand tokens/words that
/// follow a `time` head. `next` is the index of the first word of the
/// timed command (relative to the same slice the caller scanned).
pub(crate) struct TimePrefixScan {
    pub next: usize,
    pub posix_format: bool,
    pub inverted: bool,
}

/// GNU decides which words after `time` are its OWN operands in the
/// lexer, not at execution time (parse.y `special_case_tokens`):
/// `-p` is returned as TIMEOPT only when the immediately preceding
/// token was TIME, and `--` as TIMEIGN only when the preceding token
/// was TIME or TIMEOPT; the grammar (timespec) admits at most one of
/// each, in that order, and TIMEIGN also selects the POSIX report
/// format (TIME TIMEIGN -> CMD_TIME_POSIX). The comparison is against
/// the token's RAW spelling, so a quoted or escaped spelling ('-p',
/// "-p", \-p, -'p') never matches: it is an ordinary word — the timed
/// command's name. `!` is not part of the timespec at all (it is the
/// pipeline's BANG); the crate folds it into the prefix, but once a
/// `!` — or any non-option word — intervenes, the option window is
/// closed for good: in `time ! -p x` and `time -p ! -p x` the second
/// `-p` is the command name (oracle-verified, GNU 5.3.20).
struct TimePrefixWindow {
    seen_opt: bool,
    seen_ign: bool,
    options_open: bool,
    posix_format: bool,
    inverted: bool,
}

impl TimePrefixWindow {
    fn new() -> Self {
        Self {
            seen_opt: false,
            seen_ign: false,
            options_open: true,
            posix_format: false,
            inverted: false,
        }
    }

    /// Consume one PLAIN-spelled word (see the raw-spelling gate at the
    /// call sites). Returns true when the word belongs to the prefix.
    fn step(&mut self, text: &str) -> bool {
        match text {
            "-p" if self.options_open && !self.seen_opt && !self.seen_ign => {
                self.seen_opt = true;
                self.posix_format = true;
                true
            }
            "--" if self.options_open && !self.seen_ign => {
                self.seen_ign = true;
                self.posix_format = true;
                true
            }
            "!" => {
                self.inverted = !self.inverted;
                self.options_open = false;
                true
            }
            _ => false,
        }
    }
}

/// The plain spelling of a token: its value when the raw source text
/// is exactly the value (an unquoted token), or when no raw text was
/// recorded (synthetic tokens keep the legacy value-based reading). A
/// quoted/escaped token's raw text carries the quote characters, so it
/// never reports a plain spelling for the option words.
fn token_plain_text(token: &Token) -> Option<&str> {
    if token.raw.is_empty() || token.raw == token.value {
        Some(token.value.as_str())
    } else {
        None
    }
}

/// Scan the tokens following the `time` token at `start`.
pub(crate) fn scan_time_prefix_tokens(tokens: &[Token], start: usize) -> TimePrefixScan {
    let mut window = TimePrefixWindow::new();
    let mut next = start + 1;
    while let Some(token) = tokens.get(next) {
        match token_plain_text(token) {
            Some(text) if window.step(text) => next += 1,
            _ => break,
        }
    }
    TimePrefixScan {
        next,
        posix_format: window.posix_format,
        inverted: window.inverted,
    }
}

/// Scan the words following the `time` head word of a parsed command.
/// `metadata`, when aligned with `words`, supplies each word's raw
/// source spelling for the same raw gate the token scanner applies;
/// without it (synthesized words) the reading is value-based.
pub(crate) fn scan_time_prefix_words(
    words: &[String],
    metadata: Option<&[WordMetadata]>,
) -> TimePrefixScan {
    let aligned = metadata.filter(|entries| entries.len() == words.len());
    let mut window = TimePrefixWindow::new();
    let mut next = 1;
    while let Some(word) = words.get(next) {
        let plain = match aligned {
            Some(entries) => {
                let raw = &entries[next].raw;
                if raw.is_empty() || raw == word {
                    Some(word.as_str())
                } else {
                    None
                }
            }
            None => Some(word.as_str()),
        };
        match plain {
            Some(text) if window.step(text) => next += 1,
            _ => break,
        }
    }
    TimePrefixScan {
        next,
        posix_format: window.posix_format,
        inverted: window.inverted,
    }
}
