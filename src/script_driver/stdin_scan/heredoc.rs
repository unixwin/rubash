/// Net heredoc bodies still unread after processing `text`, which may span
/// multiple physical lines (an alias value can carry an entire heredoc:
/// `alias 'heredoc=cat <<EOF\nhello\nworld\nEOF'` — GNU reads the pushed
/// text on the same input stream, so the body lines inside it satisfy the
/// declaration and the next SOURCE line is normal input, parse.y:2055
/// push_string + here_document_to_fd). Lines consumed as body text are
/// never scanned for `<<` operators.
pub fn stdin_heredoc_declarations(text: &str) -> Vec<(String, bool)> {
    let mut state = HeredocScanState::default();
    stdin_heredoc_declarations_with_state(text, &mut state)
}

/// stdin_heredoc_declarations with the caller's scan state: the
/// line-at-a-time drivers (interactive reader, stdin script reader) pass a
/// state that lives as long as their pending group, so a quote or
/// substitution opened on one line still suppresses `<<` on the
/// continuation lines (rubash#3962).
pub(in super::super) fn stdin_heredoc_declarations_with_state(
    text: &str,
    state: &mut HeredocScanState,
) -> Vec<(String, bool)> {
    let mut pending: Vec<(String, bool)> = Vec::new();
    for line in text.split('\n') {
        if let Some((delimiter, strip_tabs)) = pending.first().cloned() {
            let candidate = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if candidate == delimiter {
                pending.remove(0);
            }
            continue;
        }
        pending.extend(scan_heredoc_operators_with_state(line, state));
    }
    pending
}

/// rubash#351 oracle: the first line of `input` whose heredoc delimiter word
/// leaves a quote open, with that quote character and the 1-based line.
pub fn heredoc_delimiter_unclosed_quote(input: &str) -> Option<(char, usize)> {
    let mut state = HeredocScanState::default();
    for (line_index, line) in input.split('\n').enumerate() {
        let (_, unclosed) = scan_heredoc_operators_full(line, &mut state);
        if let Some(quote) = unclosed {
            return Some((quote, line_index + 1));
        }
    }
    None
}

/// Cross-line lexical context for the heredoc-declaration scan. GNU
/// read_token lexes `<<` at token level only — the `case '<'` arm
/// (parse.y:3692-3701) returning LESS_LESS / LESS_LESS_MINUS /
/// LESS_LESS_LESS, each later registered by push_heredoc (parse.y:3106).
/// Inside a word, quote or substitution body — the state read_token_word
/// (parse.y:5305) carries across a physical line — `<<` is literal text
/// and declares nothing. The scan previously carried only the `((`/`$((`
/// arithmetic depth, so a `<<` on a line that began inside an open
/// `"`/`'`/`$(`/`` ` ``/`${` span declared a phantom heredoc whose body
/// never arrived, gluing the rest of the file into one incomplete group
/// (rubash#3962).
#[derive(Clone, Debug, Default)]
pub struct HeredocScanState {
    /// Open contexts at the current scan point, innermost last. Empty is
    /// token-level state, where `<<` is a redirection operator.
    contexts: Vec<HeredocScanContext>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeredocScanContext {
    /// `'…` or `$'…` body. `ansi` marks the ANSI-C form, whose `\` escapes
    /// the next char (parse.y:3992 LEX_PASSNEXT under P_ALLOWESC), so
    /// `\'` does not close.
    SingleQuote { ansi: bool },
    /// `"…` or `$"…` body: `\` escapes the next char (the CBSDQUOTE table
    /// behind parse.y:5384-5387) and `$(` / `${` / `` ` `` open live
    /// nested contexts (read_token_word's dstack recursion through
    /// parse_matched_pair, parse.y:3877).
    DoubleQuote,
    /// `` ` `` … `` ` `` body: collected verbatim for the inner reparse —
    /// a `<<` inside belongs to that reparse, never to this reader.
    Backquote,
    /// `$(`, `<(`, `>(` or bare `(` … `)`: operator-live — a `<<` inside
    /// is a real redirection whose body gathers from this same input
    /// stream (parse.y:3120 gather_here_documents).
    Live,
    /// `${` … `}` body: expansion word text — `<<` inside is data
    /// (parse.y:3877 parse_matched_pair); nested `$(`/`${`/quotes/`` ` ``
    /// still nest.
    Brace,
    /// `((` / `$((` … `))` body at the carried paren depth: `<<` inside
    /// is the shift operator (parse.y:3727-3728 parse_dparen).
    Arith(i64),
}

/// One physical line of the driver's heredoc-declaration scan, carrying the
/// lexical contexts a multi-line `((`/quote/substitution leaves open so a
/// continuation line is judged by its real context, not as token-level
/// text.
pub fn stdin_heredoc_line_declarations(
    line: &str,
    state: &mut HeredocScanState,
) -> Vec<(String, bool)> {
    scan_heredoc_operators_with_state(line, state)
}

#[path = "heredoc_operators.rs"]
mod heredoc_operators;
use heredoc_operators::{scan_heredoc_operators_full, scan_heredoc_operators_with_state};
