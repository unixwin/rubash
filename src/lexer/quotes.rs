use super::ansi::decode_ansi_c_quoted;
use super::dolbrace::{scan_braced_parameter, BraceContext, DolbraceState};
use crate::executor::markers::{
    CTLESC, DATA_BACKTICK, DATA_DOLLAR, DATA_DOLLAR_STR, DATA_DQUOTE, DATA_SQUOTE,
};

/// Emitted by quote removal right before a quote boundary that terminates
/// an unbraced `$name` parameter. Quote removal deletes the quote, which
/// would otherwise let the expansion stage read `a$x"b"` as the variable
/// `xb` (bash keeps the name boundary in the word's quote structure,
/// subst.c param_expand). The marker is a non-name character: name
/// collection stops at it, and the expansion walkers drop it from output.
pub(crate) const PARAM_NAME_END_MARKER: char = crate::executor::markers::PARAM_NAME_END_MARKER;

/// Quote markers emitted by `escape_decoded_ansi_c_quotes` for quote
/// characters produced by ANSI-C decoding of a `$'...'` word. They travel
/// through assignment storage and are restored to `'` / `"` by the
/// consumers that end the assignment path.
///
/// The C0 range and the first three private-use code points are all taken:
/// U+0011/14/17/1F carry the walker's protection markers, U+0013 is
/// PARAM_NAME_END_MARKER, and U+E000/E001 are the assignment data-quote
/// sentinels while U+E002 is QUOTED_NULL_MARKER (embedded_mutations.rs).
/// Using U+E002 here is what made `recho "\a"` print garbage in the
/// builtins/quote/tilde2/trap suites: `recho` (tests/recho.c) renders every
/// byte below 0x20 as `^X`, and U+E002 is a three-byte UTF-8 sequence
/// (EE 80 82) whose bytes all pass the `>= ' '` check, so it printed raw
/// instead of as the `^W` that U+0017 produces. Start at U+E010 to keep a
/// margin between the two marker families.
pub(crate) const ANSI_C_QUOTE_MARKER: char = crate::executor::markers::ANSI_C_QUOTE_MARKER;
pub(crate) const ANSI_C_DQUOTE_MARKER: char = crate::executor::markers::ANSI_C_DQUOTE_MARKER;

/// `&str` forms for the `.replace(...)` restore sites, whose receivers are
/// already `String` and therefore require `&str` arguments.
pub(crate) const ANSI_C_QUOTE_MARKER_STR: &str = crate::executor::markers::ANSI_C_QUOTE_MARKER_STR;
pub(crate) const ANSI_C_DQUOTE_MARKER_STR: &str =
    crate::executor::markers::ANSI_C_DQUOTE_MARKER_STR;

pub(crate) fn remove_shell_quotes(raw: &str) -> String {
    remove_shell_quotes_with_posix(raw, false)
}

/// Replace every `'` that is NOT inside a substitution unit (`${...}`,
/// `$(...)`, `` `...` ``) with the ANSI-C quote data marker.
///
/// GNU parse.y:3877 parse_matched_pair / parse.y:4451 parse_comsub own the
/// quoting inside a substitution: a quote there belongs to the
/// substitution's own grammar — the pattern quotes of `${x#'foo'}` (POSIX
/// 2.6.2: "quoting characters within the braces shall have this effect" on
/// the pattern characters), the default value of `${x:-'v'}`, the words of
/// an inner command — never to the enclosing double-quoted word. Only a
/// `'` in the word's own text is literal data that must survive downstream
/// quote removal (parse.y skip_double_quoted: `'` is ordinary inside
/// `"..."`). Blanket `.replace('\'', marker)` across a double-quoted body
/// corrupts the substitution's quotes into data markers (rubash#258
/// BUG_PSUBSQUOT: `v="${x#'foo'}"` kept `'foo'` literal and stopped
/// stripping the prefix).
pub(crate) fn mark_data_squotes_around_substitutions(body: &str) -> String {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut index = 0usize;
    while index < chars.len() {
        let unit_start = index;
        if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
            if let Some(close) = skip_braced_unit_quotes(&chars, index + 1, '}') {
                out.extend(&chars[unit_start..=close]);
                index = close + 1;
                continue;
            }
        }
        if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
            if let Some(close) = skip_braced_unit_quotes(&chars, index + 1, ')') {
                out.extend(&chars[unit_start..=close]);
                index = close + 1;
                continue;
            }
        }
        if chars[index] == '`' {
            index += 1;
            while index < chars.len() && chars[index] != '`' {
                if chars[index] == '\\' && index + 1 < chars.len() {
                    index += 1;
                }
                index += 1;
            }
            if index < chars.len() {
                index += 1;
            }
            out.extend(&chars[unit_start..index]);
            continue;
        }
        if chars[index] == '\'' {
            out.push(crate::executor::markers::ANSI_C_QUOTE_MARKER);
        } else {
            out.push(chars[index]);
        }
        index += 1;
    }
    out
}

/// Cook the raw content of one `"..."` segment to the lexer's carrier
/// spelling for a pattern builder (quote_aware_glob_rhs, the `=~` marked
/// stream, quote_aware_case_word/pattern).
///
/// GNU parse.y read_token_word + subst.c expand_word_internal expand a
/// double-quoted segment WITH its quoting intact: `\$`, `\\`, `\"` and
/// `` \` `` are escapes resolving to literal `$`, `\`, `"`, `` ` ``, and
/// `'` is data (the double-quote scanner never opens single-quote state).
/// The pattern builders used to re-expand the quote-stripped body as a
/// bare fragment, which loses that context: `\$` misreads as `\` + a live
/// `$name` expansion, `\\` never collapses, and a `'` hand-tagged with the
/// U+E010 decoded-quote marker survives whenever a backslash routes the
/// fragment through the mutable walker (which never decodes that marker)
/// — so `[[ "\`x'" == ... ]]`, `[[ "a\$b" == ... ]]` and
/// `[[ "a\\b" == ... ]]` all fail against GNU (rubash#2981).
///
/// This is the double-quote cooker's escape table
/// (remove_double_quoted_into_cursor) WITHOUT its CTLESC-marking arm:
/// quote-removal marks bare `*?[@+!` with CTLESC so pathname expansion
/// treats them as literals, but a pattern segment needs the plain literal
/// text — the builder's own append_literal_glob_text /
/// escape_case_pattern_literal does the glob-escaping, and a stray CTLESC
/// byte in the value breaks the match (`[[ "a*b" == "a*b" ]]`).
/// Nested `$(...)`/`${...}`/`$[...]`/backtick units are copied verbatim
/// (parse.y:3877 parse_matched_pair owns their quoting); `'` outside them
/// becomes DATA_SQUOTE, the lexer's own data carrier, decoded by both
/// expansion walkers. A `$'...'` span is NOT decoded: its quotes become
/// DATA_SQUOTE individually, so the text stays literal exactly as the
/// pre-fix fragment expansion left it (GNU agrees — `[[ "ab" ==
/// "a$'b'" ]]` is a non-match).
pub(crate) fn cook_double_quoted_segment(body: &str) -> String {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut index = 0usize;
    while index < chars.len() {
        let unit_start = index;
        if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
            if let Some(close) = skip_braced_unit_quotes(&chars, index + 1, '}') {
                out.extend(&chars[unit_start..=close]);
                index = close + 1;
                continue;
            }
        }
        if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
            if let Some(close) = skip_braced_unit_quotes(&chars, index + 1, ')') {
                out.extend(&chars[unit_start..=close]);
                index = close + 1;
                continue;
            }
        }
        if chars[index] == '$' && chars.get(index + 1) == Some(&'[') {
            if let Some(end) = dollar_bracket_body_end_chars(&chars, index + 2) {
                out.extend(&chars[unit_start..end]);
                index = end;
                continue;
            }
        }
        if chars[index] == '`' {
            index += 1;
            while index < chars.len() && chars[index] != '`' {
                if chars[index] == '\\' && index + 1 < chars.len() {
                    index += 1;
                }
                index += 1;
            }
            if index < chars.len() {
                index += 1;
            }
            out.extend(&chars[unit_start..index]);
            continue;
        }
        if chars[index] == '\\' {
            match chars.get(index + 1) {
                Some('$') => {
                    out.push(crate::executor::markers::DATA_DOLLAR);
                    index += 2;
                }
                Some('`') => {
                    out.push(crate::executor::markers::DATA_BACKTICK);
                    index += 2;
                }
                Some('"') => {
                    out.push(crate::executor::markers::DATA_DQUOTE);
                    index += 2;
                }
                Some('\\') => {
                    out.push(crate::executor::markers::DATA_BACKSLASH);
                    index += 2;
                }
                // Double-quote line continuation: both characters go
                // (parse.y read_token_word drops `\<newline>` in `"..."`).
                Some('\n') => {
                    index += 2;
                }
                // GNU dquote rule: a backslash before any other character
                // is literal data — keep both and let the next iteration
                // handle the following character normally.
                _ => {
                    out.push('\\');
                    index += 1;
                }
            }
            continue;
        }
        if chars[index] == '\'' {
            out.push(crate::executor::markers::DATA_SQUOTE);
        } else {
            // The body is raw source text handed to a pattern builder: a
            // literal byte colliding with a transport carrier is data and
            // rides owner-tagged (rubash#3816; GNU parse.y:5695-5700
            // got_character, reached from the double-quote scanner too).
            super::ansi::push_tagged_source_char(&mut out, chars[index]);
        }
        index += 1;
    }
    out
}

/// Quote-aware skip from an opener (the `{` of `${` or the `(` of `$(`) to
/// its matching closer at nesting depth 0, honoring `'...'`/`"..."` spans
/// and backslash escapes outside single quotes (the same state machine GNU
/// parse_matched_pair runs; the executor's
/// skip_braced_case_pattern_unit is its twin). Returns the index OF the
/// closing character.
fn skip_braced_unit_quotes(chars: &[char], open: usize, closer: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        match chars[index] {
            '\\' if !single => {
                index += 2;
                continue;
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '{' if !single && !double && closer == '}' => depth += 1,
            '(' if !single && !double && closer == ')' => depth += 1,
            ')' if !single && !double && closer == ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            '}' if !single && !double && closer == '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Quote removal with the lexer's POSIX mode. Inside double quotes the
/// `${...}` span scan must agree with the tokenizing skip phase: in POSIX
/// mode the Interp 221 big hammer closes the span at the first `}` (single
/// quotes are literal), otherwise the de-quoted value keeps quote structure
/// the expansion stage cannot interpret (posixexp2 case 28).
pub(crate) fn remove_shell_quotes_with_posix(raw: &str, posix: bool) -> String {
    remove_shell_quotes_inner_cursor(raw, posix)
}

/// Assignment-word quote removal: identical to
/// `remove_shell_quotes_with_posix` except that expansion-trigger characters
/// inside `'...'` spans travel as the walker's data carriers.
///
/// GNU parse.y:5366-5398 read_token_word: a backslash-escaped quote
/// consumes two characters and never opens quote state, so the `'` right
/// after `\'` re-enters parse_matched_pair (parse.y:5419-5437) as a fresh
/// single-quoted span. Inside that span every byte is quoted data —
/// subst.c:11882-11886 expand_word_internal case '\'' hands the whole span
/// to add_quoted_string without ever consulting the command-substitution
/// scanner — and dequote_string (subst.c:4807) later removes only the
/// delimiters. A `name=value` word whose RHS mixes spans (`x='a'\''`b`'`)
/// must therefore keep `` `b` `` as literal data, not as a comsub opener the
/// assignment expander (expand_backtick_substitution_typed /
/// expand_mixed_command_substitution_assignment) would execute.
pub(super) fn remove_shell_quotes_assignment(raw: &str, posix: bool) -> String {
    remove_shell_quotes_inner_cursor(raw, posix)
}

fn is_lexer_shell_name_start(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic()
}

fn is_lexer_shell_name_char(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

// ---------------------------------------------------------------------------
// quoterm22: byte-cursor span-copy substrate for the hot walk.
//
// GNU anchor: parse.y:5305 read_token_word assembles the token text once,
// character by character (parse.y:3557 read_token's streaming model); GNU's
// per-character lex walk inserts CTLESC carriers but never memcpy-runs — this
// port's walk BOTH strips quotes and inserts the rubash carrier bytes
// (DATA_DOLLAR/DATA_BACKTICK/DATA_SQUOTE/DATA_BACKSLASH/CTLESC), so the
// per-character `Peekable<Chars>` state machine was the tokenize pass's
// dominant cost (feeder21: word_finish 20-25ms of a 45-50ms tokenize on
// configure, 40,163 words).
//
// The cursor family below is a SUBSTRATE-ONLY conversion of the original
// per-character `Peekable<Chars>` state machines (the main walk it replaced
// was removed after the differential run; the iterator-based subscanners it
// still shares — remove_double_quoted_into and friends, used by the rare
// outside-backticks path — remain verbatim above): every arm, guard, carrier
// choice, and state transition was transcribed arm-for-arm; only the
// iteration mechanics change — a byte
// cursor over `&str` with bulk `push_str` spans between the ASCII trigger
// bytes. Equivalence relies on three facts, each checked against the
// original code:
//   1. every trigger byte the state machines match on is ASCII, so a UTF-8
//      continuation byte (>= 0x80) is never a trigger and can be span-copied
//      verbatim;
//   2. `pending_name` (the only cross-character state in the `_` arms) can
//      only be ARMED at a `$` — itself a trigger byte — and only CONTINUED by
//      [A-Za-z0-9_] (all non-trigger ASCII), so a trigger-free span either
//      extends the pending name to its end or breaks it at its first
//      non-name byte;
//   3. subscanners that consume verbatim report their consumption by
//      returning the remaining slice; the dequoting subscanners (ANSI-C
//      span, double-quote machinery) are cursor transcriptions of their
//      originals.
// A lane-local differential run compared the cursor walk against the
// original character-machine walk over every token of the vendored GNU test
// corpus (737 files, 354,153 tokens x posix on/off), nvm.sh, and bash's own
// configure — zero mismatches; the full 83-suite true-baseline A/B (base
// binary vs lane binary, rb.out/rb.err/rb.rc all byte-identical) is the
// durable proof recorded in docs/PERF-BASELINE.md (quoterm22 round).
// ---------------------------------------------------------------------------

/// Bytes that can make any arm of the cursor walk emit something other than
/// the input verbatim (or change state): the seven de-quote bytes minus `]`,
/// which is only stateful inside an array subscript.
#[inline]
fn q22_walk_trigger(b: u8) -> bool {
    matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`' | b'[')
}

#[inline]
fn q22_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn q22_name_start_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic()
}

/// True when `s` is exactly an assignment prefix (`name=` or `name+=`):
/// the text before an escape is then the start of the RHS, which counts
/// as a word start for the rubash#2919 UNC rule.
#[inline]
fn q22_assignment_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    let Some(eq) = b.iter().position(|&c| c == b'=') else {
        return false;
    };
    if eq != b.len() - 1 {
        return false;
    }
    let mut name = &b[..eq];
    if name.last() == Some(&b'+') {
        name = &name[..name.len() - 1];
    }
    !name.is_empty() && q22_name_start_byte(name[0]) && name.iter().all(|&c| q22_name_byte(c))
}

/// The raw->value dequote walk (GNU read_token_word quote removal,
/// parse.y:5305+): `rest` walks the raw word byte-by-byte and runs of
/// non-trigger bytes are pushed as one `&str` span.
fn remove_shell_quotes_inner_cursor(raw: &str, posix: bool) -> String {
    // rubash#3816: the fast path's admission ("no trigger byte") is not
    // "provably trivial": a trigger-free word can still hold a literal
    // control byte that collides with a transport carrier (`V=<0x11>`),
    // which must be tagged as a raw-byte marker pair, not returned bare.
    // A carrier byte therefore disqualifies the fast path exactly like a
    // trigger byte does; the walk below tags it in its bulk span.
    // (ESC is excluded from the carrier set here: niubash#200 owns it —
    // word-initial tagged by tag_word_initial_raw_esc, mid-word verbatim.)
    if !raw.as_bytes().iter().any(|&b| {
        matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`' | b'[' | b']')
            || super::ansi::is_literal_source_carrier_byte(b as u32)
    }) {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    // Array-subscript regions keep `\"` as a bare data quote (see the
    // original walk's comment); `]` only matters while a subscript is open.
    let mut subscript_depth = 0usize;
    // True while the emitted tail is an unbraced `$name` parameter.
    let mut pending_name = false;

    while !rest.is_empty() {
        let first = rest.as_bytes()[0];
        match first {
            b'[' => {
                subscript_depth += 1;
                pending_name = false;
                out.push('[');
                rest = &rest[1..];
            }
            b']' if subscript_depth > 0 => {
                subscript_depth -= 1;
                pending_name = false;
                out.push(']');
                rest = &rest[1..];
            }
            b'$' => {
                // rubash#742: an unbraced `$name` ends at the next `$` — the
                // following `$'...'` / `$"..."` / `$other` is a new
                // expansion, not name bytes. Without the marker the cooked
                // text glues them together (`$v$'b'` became `$vb`).
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                match rest.as_bytes().get(1) {
                    Some(&b'$') => {
                        // rubash#4634: `$$` is the 2-char PID special
                        // parameter; consume both `$` together so the second
                        // `$` never forms `$'...'` / `$"..."` with a
                        // following quote (`$$'hi'` -> `<pid>hi`).
                        out.push_str("$$");
                        rest = &rest[2..];
                    }
                    Some(&b'(') => {
                        rest = copy_dollar_paren_substitution_cursor(&mut out, rest);
                    }
                    Some(&b'\'') => {
                        rest = decode_ansi_c_span_cursor(&mut out, &rest[2..]);
                    }
                    Some(&b'"') => {
                        rest = &rest[2..];
                        // `$"..."` cooks by the same rules as `"..."` —
                        // including preserve_backticks so a backtick body's
                        // `\"` folds the same way (the locale prefix is
                        // translation markup only; the dquote scan and
                        // subst.c:925-932 backquote mode apply identically).
                        // The `false` left over from d59517c8 routed the
                        // body through the plain dquote triggers and shipped
                        // `\"` as DATA_DQUOTE data — `$"a`echo \"x\"`"$w`
                        // printed `"x"` (PR#898 review, rubash#880 Face 2
                        // family). The assignment walk's `$"` arm already
                        // passes `true`.
                        let seg_out_start = out.chars().count();
                        let (next, cut) =
                            remove_double_quoted_into_cursor(&mut out, rest, true, posix);
                        rest = next;
                        if cut {
                            reopen_doomed_segment(&mut out, seg_out_start);
                        }
                    }
                    Some(&b'{') => {
                        rest = copy_braced_parameter_unquoted_cursor(&mut out, rest);
                    }
                    Some(&b'[') => {
                        // rubash#2375: `$[...]` is a self-contained unit
                        // in the unquoted walk too (the double-quote
                        // cookers already had this arm via
                        // copy_dollar_bracket_arithmetic_cursor); without
                        // it the body's quotes and glob characters were
                        // cooked as word text and a quoted body never
                        // evaluated.
                        rest = copy_dollar_bracket_verbatim_cursor(&mut out, rest);
                    }
                    next => {
                        // `$` with none of the four special followers: the
                        // original falls to the `_` arm, which arms
                        // pending_name iff the next char is a name start.
                        pending_name = next.is_some_and(|&b| q22_name_start_byte(b));
                        out.push('$');
                        rest = &rest[1..];
                    }
                }
            }
            b'\'' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                rest = &rest[1..];
                // Single-quoted span: every byte is literal data; the three
                // expansion-trigger bytes travel as carriers (original
                // `'` arm; GNU subst.c:11882-11886 never consults the
                // comsub scanner inside `'...'`).
                loop {
                    let bytes = rest.as_bytes();
                    let mut idx = 0usize;
                    while idx < bytes.len() && !matches!(bytes[idx], b'\'' | b'$' | b'`' | b'"') {
                        idx += 1;
                    }
                    // rubash#3816: tag literal carrier bytes in the span
                    // as raw-byte marker pairs (see
                    // ansi::push_tagged_source_span) so a literal C0 byte
                    // can never ride bare into transport text.
                    super::ansi::push_tagged_source_span(&mut out, &rest[..idx]);
                    rest = &rest[idx..];
                    match rest.as_bytes().first() {
                        Some(&b'\'') => {
                            rest = &rest[1..];
                            break;
                        }
                        Some(&b'$') => {
                            out.push(DATA_DOLLAR);
                            rest = &rest[1..];
                        }
                        Some(&b'`') => {
                            out.push(crate::executor::markers::DATA_BACKTICK);
                            rest = &rest[1..];
                        }
                        Some(&b'"') => {
                            out.push(crate::executor::markers::DATA_DQUOTE);
                            rest = &rest[1..];
                        }
                        None => break, // unterminated span: consumed to end
                        _ => unreachable!("span loop stops only at the four bytes"),
                    }
                }
            }
            b'"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                rest = &rest[1..];
                let seg_out_start = out.chars().count();
                let (next, cut) = remove_double_quoted_into_cursor(&mut out, rest, true, posix);
                rest = next;
                if cut {
                    reopen_doomed_segment(&mut out, seg_out_start);
                }
            }
            b'`' => {
                pending_name = false;
                out.push('`');
                rest = copy_backtick_body_cursor(&mut out, &rest[1..], false);
            }
            b'\\' => {
                // rubash#742: same boundary for a backslash escape. `$v\tb`
                // is `$v` followed by the literal `tb`, not `${vtb}`; without
                // the marker the name scan swallowed the escape's payload.
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                let Some(&escaped) = rest.as_bytes().get(1) else {
                    // Trailing backslash: the original pushes it verbatim.
                    out.push('\\');
                    rest = &rest[1..];
                    continue;
                };
                match escaped {
                    b'$' => {
                        out.push(DATA_DOLLAR);
                        rest = &rest[2..];
                    }
                    b'`' => {
                        out.push(crate::executor::markers::DATA_BACKTICK);
                        rest = &rest[2..];
                    }
                    b'\'' => {
                        out.push(crate::executor::markers::DATA_SQUOTE);
                        rest = &rest[2..];
                    }
                    b'"' => {
                        // Both subscript branches of the original emit the
                        // same DATA_DQUOTE carrier for `\"`.
                        out.push(crate::executor::markers::DATA_DQUOTE);
                        rest = &rest[2..];
                    }
                    b'\\' => {
                        // rubash#2919: a leading `\\` pair is the UNC
                        // prefix, not an escaped backslash, when a path
                        // segment byte follows the pair — both backslashes
                        // stay literal so `\\server\share` survives
                        // verbatim. "Leading" is the start of the word or
                        // the start of an assignment RHS (`P=\\srv\share`).
                        let pos = raw.len() - rest.len();
                        let unc_leading = (pos == 0 || q22_assignment_prefix(&raw[..pos]))
                            && rest
                                .as_bytes()
                                .get(2)
                                .is_some_and(|&b| q22_name_byte(b) || b == b'.');
                        out.push(crate::executor::markers::DATA_BACKSLASH);
                        if unc_leading {
                            out.push(crate::executor::markers::DATA_BACKSLASH);
                        }
                        rest = &rest[2..];
                    }
                    // rubash#742: escaped IFS whitespace is quoted data. GNU's
                    // `\ ` yields one word ("AB b"), not two: the escaped
                    // space must not field-split. The generic ASCII arm pushed
                    // it bare, so the splitter saw an ordinary space.
                    b' ' | b'\t' | b'\n' => {
                        // The blank guard is the same carrier the ANSI-C
                        // decoder uses for a decoded blank: field-split call
                        // sites convert it to IFS_GLUE and boundary strips
                        // drop it, so the byte stays literal word data. CTLESC
                        // is the glob-metacharacter region and the splitter
                        // does not consult it.
                        out.push_str(crate::executor::markers::ANSI_C_IFS_GUARD_STR);
                        out.push(char::from(escaped));
                        rest = &rest[2..];
                    }
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'_' => {
                        // rubash#2919 (owner-ruled deviation from GNU
                        // parse.y:5366 read_token_word): a backslash before
                        // a Windows path-segment byte (letter, digit, `.`,
                        // `_`) is a literal path separator, not an escape.
                        // Unquoted UNC (`\\server\share`), drive
                        // (`C:\Users`) and relative (`..\..\foo`,
                        // `.venv\Scripts\activate`) paths therefore survive
                        // verbatim instead of silently collapsing to a
                        // different path. The backslash travels as the
                        // DATA_BACKSLASH carrier (the same literal the `\\`
                        // arm emits), the follower as plain data. Escapes
                        // before shell-meaningful bytes ($ ` " ' \ blank,
                        // glob and operator punctuation) keep GNU semantics
                        // in the sibling arms; the accepted cost is that a
                        // non-path `\b` also stays literal (`a\b` -> `a\b`).
                        out.push(crate::executor::markers::DATA_BACKSLASH);
                        out.push(char::from(escaped));
                        rest = &rest[2..];
                    }
                    b'*' | b'?' | b'[' | b']' | b'@' | b'+' | b'!' | b'(' | b')' | b'|' | b'/'
                    | b'-' | b'^' | b'=' | b':' => {
                        // GNU parse.y:5694-5706 got_escaped_character marks
                        // pattern-significant escaped chars with CTLESC.
                        out.push(crate::executor::markers::CTLESC);
                        out.push(char::from(escaped));
                        rest = &rest[2..];
                    }
                    b if b < 0x80 => {
                        // rubash#3816: a backslash-escaped control byte
                        // is literal data — tag it so it cannot be read
                        // as the carrier it collides with.
                        super::ansi::push_tagged_source_char(&mut out, char::from(b));
                        rest = &rest[2..];
                    }
                    _ => {
                        // Non-ASCII escaped char: push the whole char.
                        if let Some(ch) = rest[1..].chars().next() {
                            out.push(ch);
                            rest = &rest[1 + ch.len_utf8()..];
                        } else {
                            rest = &rest[1..];
                        }
                    }
                }
            }
            _ => {
                // Trigger-free span: bulk push. `]` at subscript depth 0 is
                // data (the guarded arm above missed), so it participates in
                // the span; every other span byte is a non-trigger.
                let bytes = rest.as_bytes();
                let mut idx = 0usize;
                while idx < bytes.len() {
                    let b = bytes[idx];
                    if q22_walk_trigger(b) || (b == b']' && subscript_depth > 0) {
                        break;
                    }
                    idx += 1;
                }
                if pending_name {
                    // pending_name can only be continued by name bytes; the
                    // first non-name byte of the span breaks it silently
                    // (PARAM_NAME_END_MARKER is only emitted at quotes).
                    let name_run = bytes[..idx]
                        .iter()
                        .position(|&b| !q22_name_byte(b))
                        .unwrap_or(idx);
                    if name_run < idx {
                        pending_name = false;
                    }
                }
                // rubash#3816: tag literal carrier bytes in the span as
                // raw-byte marker pairs (see ansi::push_tagged_source_span).
                super::ansi::push_tagged_source_span(&mut out, &rest[..idx]);
                rest = &rest[idx..];
            }
        }
    }

    out
}

/// Cursor form of `copy_dollar_paren_substitution` (rest at the `$`).
fn copy_dollar_paren_substitution_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    out.push('$');
    let rest = &rest[1..]; // past '$'
    if !rest.starts_with('(') {
        return rest; // unreachable from the dispatcher; keeps parity
    }
    if rest.as_bytes().get(1) == Some(&b'(') && super::skip::dollar_double_paren_is_arithmetic(rest)
    {
        // `$((` arithmetic expansion — see copy_dollar_paren_substitution.
        out.push('(');
        out.push('(');
        let consumed = copy_arith_paren_body_cursor(out, &rest[2..]);
        return &rest[2 + consumed..];
    }
    out.push('(');
    copy_dollar_paren_body_raw_cursor(out, &rest[1..])
}

/// Cursor form of `copy_dollar_bracket_arithmetic` (rest at the `$` of a
/// `$[...]` old-style arithmetic expansion — GNU subst.c param_expand
/// case '['). The whole span is copied verbatim with the `$` LIVE. The
/// generic `$`-follower arm of the double-quote cookers marks a `$` not
/// followed by `(`, `{`, a special, or a name start as DATA_DOLLAR;
/// before this arm that is what left `$[1+1]` unexpanded inside double
/// quotes (rubash#2217). Cooking the contents byte-by-byte instead
/// would let a `"` inside the expression (e.g. `$["1+1"]`) end the
/// quoted span early, so — exactly like the `$(` arm above — the span
/// travels as one unit and the expansion walkers re-collect it.
fn copy_dollar_bracket_arithmetic_cursor<'a>(out: &mut String, rest: &'a str) -> (&'a str, bool) {
    out.push('$');
    let rest = &rest[1..]; // past '$'
    if !rest.starts_with('[') {
        return (rest, false); // unreachable from the dispatcher; keeps parity
    }
    out.push('[');
    copy_dollar_bracket_body_raw_cursor(out, &rest[1..], true)
}

/// End of a `$[...]` body in a byte slice (index just past the matching
/// `]`, body starting at `start`), by GNU's extraction machine —
/// subst.c:1361 extract_delimited_string via subst.c:1301
/// extract_arithmetic_subst: a backslash or CTLESC passes the next byte
/// (it can neither delimit nor nest), single/double-quoted and backquote
/// units are skipped whole, and nested `[` / `$[` openers nest. Returns
/// None when the span is unterminated. The byte scan is safe: every
/// sentinel is ASCII and UTF-8 continuation bytes (>= 0x80) never match.
fn dollar_bracket_body_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            // subst.c:1420-1425: a backslash or CTLESC passes the next
            // byte. DATA_BACKSLASH (0x14) does NOT pass: it is one
            // already-quoted backslash unit (a collapsed `\\` pair),
            // so the byte after it delimits freely (rubash#2374).
            b'\\' | 0x11 => index += 2,
            b'\'' | 0x17 => {
                index += 1;
                // The closer may be spelled raw or as DATA_SQUOTE.
                while index < bytes.len() && bytes[index] != b'\'' && bytes[index] != 0x17 {
                    index += 1;
                }
                if index >= bytes.len() {
                    return None;
                }
                index += 1;
            }
            b'"' | b'`' | 0x18 | 0x1a => {
                // The closer may wear the family's data spelling
                // (DATA_DQUOTE 0x18 / DATA_BACKTICK 0x1a).
                let closers: &[u8] = match bytes[index] {
                    b'`' | 0x1a => &[b'`', 0x1a],
                    _ => &[b'"', 0x18],
                };
                index += 1;
                let mut closed = false;
                while index < bytes.len() {
                    match bytes[index] {
                        b'\\' | 0x11 => index += 2,
                        byte if closers.contains(&byte) => {
                            index += 1;
                            closed = true;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                if !closed {
                    return None;
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'[') => {
                depth += 1;
                index += 2;
            }
            b'[' => {
                depth += 1;
                index += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// Skip a quote unit starting at `open` in a byte slice (index just
/// past the closer, or bytes.len() when unterminated). The closer may
/// wear the family's data spelling; backslash passes apply only where
/// the quoted syntax has escapes (not in single quotes).
fn skip_quote_unit_bytes(
    bytes: &[u8],
    open: usize,
    closers: &[u8],
    backslash_passes: bool,
) -> usize {
    let mut index = open + 1;
    while index < bytes.len() {
        if backslash_passes && matches!(bytes[index], b'\\' | 0x11) {
            index += 2;
            continue;
        }
        if closers.contains(&bytes[index]) {
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_paren_unit_bytes(bytes: &[u8], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' | 0x11 => index += 2,
            b'\'' | 0x17 => index = skip_quote_unit_bytes(bytes, index, &[b'\'', 0x17], false),
            b'"' | 0x18 => index = skip_quote_unit_bytes(bytes, index, &[b'"', 0x18], true),
            b'`' | 0x1a => index = skip_quote_unit_bytes(bytes, index, &[b'`', 0x1a], true),
            b'(' => {
                depth += 1;
                index += 1;
            }
            b')' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    bytes.len()
}

fn skip_braced_unit_bytes(bytes: &[u8], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' | 0x11 => index += 2,
            b'\'' | 0x17 => index = skip_quote_unit_bytes(bytes, index, &[b'\'', 0x17], false),
            b'"' | 0x18 => index = skip_quote_unit_bytes(bytes, index, &[b'"', 0x18], true),
            b'`' | 0x1a => index = skip_quote_unit_bytes(bytes, index, &[b'`', 0x1a], true),
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    bytes.len()
}

/// End of the double-quoted segment whose content starts at `start` in
/// a byte slice: the index of the segment-closing `"`, or bytes.len()
/// at EOF. GNU subst.c:1014 skip_double_quoted delimits the segment
/// BEFORE extraction runs on it: a backslash passes the next byte,
/// backquote units and $( ) / ${ } units are skipped whole, and
/// $[...] is NOT special — a quote after `$[` closes the segment.
/// That asymmetry is rubash#2441: extraction over the truncated
/// segment then finds no `]`.
fn dquote_segment_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' | 0x11 => index += 2,
            b'`' | 0x1a => index = skip_quote_unit_bytes(bytes, index, &[b'`', 0x1a], true),
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                index = skip_paren_unit_bytes(bytes, index + 1);
            }
            b'$' if bytes.get(index + 1) == Some(&b'{') => {
                index = skip_braced_unit_bytes(bytes, index + 1);
            }
            b'"' => return index,
            _ => index += 1,
        }
    }
    bytes.len()
}

/// Char-slice form of `dollar_bracket_body_end` (same extraction
/// machine, subst.c:1361 via subst.c:1301).
fn dollar_bracket_body_end_chars(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = start;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '\'' | DATA_SQUOTE => {
                index += 1;
                while index < chars.len() && chars[index] != '\'' && chars[index] != DATA_SQUOTE {
                    index += 1;
                }
                if index >= chars.len() {
                    return None;
                }
                index += 1;
            }
            '"' | '`' | DATA_DQUOTE | DATA_BACKTICK => {
                let closers: &[char] = match chars[index] {
                    '`' | DATA_BACKTICK => &['`', DATA_BACKTICK],
                    _ => &['"', DATA_DQUOTE],
                };
                index += 1;
                let mut closed = false;
                while index < chars.len() {
                    match chars[index] {
                        '\\' | CTLESC => index += 2,
                        ch if closers.contains(&ch) => {
                            index += 1;
                            closed = true;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                if !closed {
                    return None;
                }
            }
            '$' if chars.get(index + 1) == Some(&'[') => {
                depth += 1;
                index += 2;
            }
            '[' => {
                depth += 1;
                index += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

pub(crate) fn skip_quote_unit_chars(
    chars: &[char],
    open: usize,
    closers: &[char],
    backslash_passes: bool,
) -> usize {
    let mut index = open + 1;
    while index < chars.len() {
        if backslash_passes && matches!(chars[index], '\\' | CTLESC) {
            index += 2;
            continue;
        }
        if closers.contains(&chars[index]) {
            return index + 1;
        }
        index += 1;
    }
    chars.len()
}

pub(crate) fn skip_paren_unit_chars(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '\'' | DATA_SQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['\'', DATA_SQUOTE], false)
            }
            '"' | DATA_DQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['"', DATA_DQUOTE], true)
            }
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(chars, index, &['`', DATA_BACKTICK], true)
            }
            '(' => {
                depth += 1;
                index += 1;
            }
            ')' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    chars.len()
}

pub(crate) fn skip_braced_unit_chars(chars: &[char], open: usize) -> usize {
    let mut depth = 1usize;
    let mut index = open + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '\'' | DATA_SQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['\'', DATA_SQUOTE], false)
            }
            '"' | DATA_DQUOTE => {
                index = skip_quote_unit_chars(chars, index, &['"', DATA_DQUOTE], true)
            }
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(chars, index, &['`', DATA_BACKTICK], true)
            }
            '{' => {
                depth += 1;
                index += 1;
            }
            '}' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => index += 1,
        }
    }
    chars.len()
}

/// Char-slice form of `dquote_segment_end` (subst.c:1014
/// skip_double_quoted; see the byte form for the rules).
fn dquote_segment_end_chars(chars: &[char], start: usize) -> usize {
    let mut index = start;
    while index < chars.len() {
        match chars[index] {
            '\\' | CTLESC => index += 2,
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(chars, index, &['`', DATA_BACKTICK], true)
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_paren_unit_chars(chars, index + 1);
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_braced_unit_chars(chars, index + 1);
            }
            '"' => return index,
            _ => index += 1,
        }
    }
    chars.len()
}

/// Cursor copier for a `$[...]` span in the unquoted word walk (rest at
/// the `$`): the whole span is pushed verbatim — `$`, `[`, body, `]` —
/// with no carrier cooking of the body bytes. GNU read_token_word hands
/// the bracket hunt (parse.y:5527 parse_matched_pair with P_ARITH) the
/// body as one unit and the expansion walkers re-collect it; cooking the
/// body byte by byte let an inner `"` open the walk's double-quote arm,
/// which CTLESC-prefixed the arithmetic characters and dropped the
/// quotes, so `$["1+1"]` in assignment or prefixed position reached the
/// evaluator as the corrupted token `1\u{11}+1` (rubash#2375). An
/// unterminated span copies to the end of input (the EOF verdict
/// machinery owns that diagnostic).
fn copy_dollar_bracket_verbatim_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    match dollar_bracket_body_end(rest.as_bytes(), 2) {
        Some(end) => {
            out.push_str(&rest[..end]);
            &rest[end..]
        }
        None => {
            out.push_str(rest);
            &rest[rest.len()..]
        }
    }
}

/// Cursor form of `copy_dollar_bracket_body_raw` (rest just past the
/// `$[`). Returns the remainder just past the matching `]`, or the
/// empty slice when the span runs to the end of input (the EOF verdict
/// machinery owns that diagnostic), plus whether the span was CUT by the
/// double-quote segment end (rubash#2227: the caller then re-emits the
/// segment's opening `"` so the expansion walker can name the segment
/// as GNU's expansion-level string, subst.c:11692-11723). The span
/// boundary is GNU's extraction end (subst.c:1361, see
/// dollar_bracket_body_end above) in both paths — never plain bracket
/// counting: a `]` inside the body's own quotes or after a backslash
/// pass does not close the span. The copied bytes are verbatim either
/// way, but the boundary decides where the enclosing copier resumes
/// scanning, and plain counting misplaces it (rubash#2227 t_s3: in
/// `$(echo "a=$["]"] b) c")` the raw path cut the span at the quoted
/// `]`, the double-quote raw copier then closed the segment early, and
/// the comsub body ended at the inner `)` — rubash reported
/// unexpected EOF where GNU reports the span's own bad substitution).
///
/// With `deescape_dq` (the double-quote cookers) the `\"` pair GNU's
/// read_token_word resolves inside double quotes before expansion is
/// emitted as the single escaped character: `$[\"1+1\"]` evaluates the
/// quote-stripped `1+1`, and rubash's arithmetic pre-expansion strips
/// a bare `"` pair exactly like the unquoted form. The `\\` pair
/// deliberately stays RAW: it is extraction pass structure
/// (subst.c:1420-1425 — the first backslash passes the second, so the
/// `]` after `$[1\\` is the free delimiter), and collapsing it here
/// left a lone backslash that passed that `]` in the collectors and
/// the span never closed (`"t6=$[1\\]+2"` printed literally,
/// rubash#2374). The pair's post-resolution collapse to one backslash
/// is expand_arith_string's job (string_quote_removal drops a
/// backslash before a backslash), and its diagnostics still expose
/// the resolved string (`$[1\\+1]` inside quotes errors on `1\+1`).
/// `\$` and `` \` `` also stay raw: the pre-expansion already treats
/// them as quoted dollars/backticks, matching GNU's CTLESC-quoted
/// outcome (`$[\$x+1]` errors on the unexpanded `$x+1` in both). The
/// raw copiers pass false — their spans are re-cooked later, and
/// translating there would double-apply.
/// rubash#2227: re-emit a double-quote segment's opening `"` after the
/// segment's `$[...]` span was CUT by the segment end (the #2441 cut).
/// GNU expand_word_internal (subst.c:11692-11723) hands the extracted
/// segment (`string_extract_double_quoted`, subst.c:852) to a recursive
/// expansion level, so a `$[...]` extraction that fails there names THE
/// SEGMENT in its diagnostic (`bad substitution: no closing `]' in
/// <string>`, subst.c:1505) — not the whole word prefix. The cookers
/// strip the segment delimiters, which loses the level's start; this
/// splice re-marks it. It only ever lands in a word whose walk ends in
/// that discarded-command verdict, so no other consumer observes it.
/// `segment_start_chars` is the cooked-output char count where the
/// segment content began (recorded before the segment cooker ran).
fn reopen_doomed_segment(out: &mut String, segment_start_chars: usize) {
    let byte_index = out
        .char_indices()
        .nth(segment_start_chars)
        .map(|(index, _)| index)
        .unwrap_or(out.len());
    out.insert(byte_index, '"');
}

fn copy_dollar_bracket_body_raw_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    deescape_dq: bool,
) -> (&'a str, bool) {
    if deescape_dq {
        // rubash#2441: this copier serves a double-quoted segment, and
        // GNU delimits the segment before extracting the span
        // (subst.c:1014 skip_double_quoted has no $[...] case, so a
        // quote after `$[` closes the segment). When the extraction
        // end (subst.c:1361) lies inside the segment, copy exactly the
        // extracted span with the `\"` deescape as before. When it
        // does not — the span is cut by the segment's closing quote or
        // unterminated — copy the body bytes up to the segment end
        // verbatim plus the closing quote itself (left unconsumed, so
        // the enclosing segment cooker closes there) and stop: the
        // cooked word then hands the expansion walker a span whose
        // collector runs off the string, which is what raises GNU's
        // `bad substitution: no closing `]'` verdict. Plain bracket
        // counting diverged on both halves: it cut the span at a `]`
        // inside the body's own quotes and let the segment close at
        // the wrong quote.
        let bytes = rest.as_bytes();
        let seg_end = dquote_segment_end(bytes, 0);
        match dollar_bracket_body_end(bytes, 0) {
            Some(end) if end <= seg_end => {
                let mut idx = 0usize;
                let mut seg_start = 0usize;
                while idx < end {
                    if bytes[idx] == b'\\' && bytes.get(idx + 1) == Some(&b'"') {
                        out.push_str(&rest[seg_start..idx]);
                        out.push('"');
                        idx += 2;
                        seg_start = idx;
                        continue;
                    }
                    idx += 1;
                }
                out.push_str(&rest[seg_start..end]);
                return (&rest[end..], false);
            }
            _ => {
                out.push_str(&rest[..seg_end]);
                if seg_end < bytes.len() {
                    out.push('"');
                }
                // CUT (rubash#2227): the doomed span's segment opener must
                // survive into the cooked word so the walker's verdict can
                // name the segment — GNU's expansion-level string.
                return (&rest[seg_end..], true);
            }
        }
    }
    // Raw path (deescape_dq == false; the cooker path above always
    // returns): copy through GNU's extraction end (subst.c:1361 via
    // subst.c:1301 — quote units skipped whole, backslash passes the
    // next byte, `[`/`$[` nest). An unterminated span copies to the
    // end of input; the EOF verdict machinery owns that diagnostic.
    let bytes = rest.as_bytes();
    match dollar_bracket_body_end(bytes, 0) {
        Some(end) => {
            out.push_str(&rest[..end]);
            (&rest[end..], false)
        }
        None => {
            out.push_str(rest);
            (&rest[rest.len()..], false)
        }
    }
}

/// `<<`/`<<-` here-document skip inside a `$(...)' body being copied
/// verbatim — the same consumption `skip.rs`
/// `skip_heredoc_in_command_substitution` performs for the span
/// extractor, so the cooked span and the extracted span always agree on
/// where the substitution closes (GNU parse.y:4451 parse_comsub gathers
/// pending here-documents; make_cmd.c:602-627 reads the delimiter line).
/// `rest` begins at the SECOND `<` of the operator. Returns the byte
/// count consumed from `rest` — the caller copies that region verbatim —
/// and whether a `)` on the header line closed the substitution, in
/// which case the substitution span ends after the gathered body.
fn comsub_heredoc_skip(rest: &str) -> (usize, bool) {
    let mut lexer = super::scanner::Lexer::new(rest, false);
    let closes = lexer.skip_heredoc_in_command_substitution();
    (lexer.position, closes)
}

/// Cursor form of skip.rs `skip_arith_paren`: copy a `$((...))'
/// arithmetic body through its closing `))' verbatim. `rest` begins just
/// past the second `(' of the opener. Returns the bytes consumed.
fn copy_arith_paren_body_cursor(out: &mut String, rest: &str) -> usize {
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut idx = 0usize;
    while let Some(ch) = rest[idx..].chars().next() {
        out.push(ch);
        idx += ch.len_utf8();
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double && depth > 0 => depth -= 1,
            ')' if !single && !double && rest[idx..].starts_with(')') => {
                out.push(')');
                idx += 1;
                break;
            }
            _ => {}
        }
    }
    idx
}

/// Char form of `copy_arith_paren_body_cursor` (chars just past the
/// second `(' of a `$((` opener).
fn copy_arith_paren_body_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        out.push(ch);
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double && depth > 0 => depth -= 1,
            ')' if !single && !double && chars.peek() == Some(&')') => {
                chars.next();
                out.push(')');
                break;
            }
            _ => {}
        }
    }
}

/// Cursor form of `copy_dollar_paren_body_raw` (rest just past the `$(`).
/// Every consumed byte is pushed verbatim; the case-depth tracker and the
/// `rest` lookahead are transcribed unchanged (the lookahead now passes the
/// remaining slice instead of collecting a fresh String).
fn copy_dollar_paren_body_raw_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#380: previous significant char fed to the case word machine
    // (the `esac` previous-token witness, parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // Same comment rule as copy_dollar_paren_body_raw (parse.y:3630-3643,
    // issue #513): a boundary `#` comment runs to end of line and its `)`
    // never closes the body; the copy still carries the bytes.
    let mut token_boundary = true;
    // rubash#3605: paren depth of a `$(` nested inside the case context
    // (`$(case $(w) in e) ...`) — arm-for-arm with the parser
    // extractor (parser/command_substitution.rs nested_case_subst).
    // Counted in `depth` unconditionally below; this counter only
    // marks how many `)`s the nested substitution owns.
    let mut nested_case_subst = 0usize;
    let mut idx = 0usize;
    while let Some(ch) = rest[idx..].chars().next() {
        out.push(ch);
        idx += ch.len_utf8();
        if ch == '\\' {
            // A backslash-quoted character is word text, never a reserved
            // word; push the same placeholder the original uses.
            if let Some(escaped) = rest[idx..].chars().next() {
                out.push(escaped);
                idx += escaped.len_utf8();
                word.push('\u{1}');
            }
            token_boundary = false;
            continue;
        }
        if ch == '#' && token_boundary {
            while let Some(comment) = rest[idx..].chars().next() {
                out.push(comment);
                idx += comment.len_utf8();
                if comment == '\n' {
                    break;
                }
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            continue;
        }
        // `case WORD in' chain tracker lookahead (rubash#276/#284): the
        // machine only needs the char after `ch` (the `;;`/`;&`
        // pattern-list re-arm of parse.y:3710/3759); `idx` already points
        // past `ch`.
        let next = rest[idx..].chars().next();
        super::skip::update_command_substitution_case_depth(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            next,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if crate::lexer::skip::esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        match ch {
            '$' if rest.as_bytes().get(idx) == Some(&b'$') => {
                idx += 1;
                out.push('$');
                word.push('$');
                word_boundary = false;
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'{')
                && rest
                    .as_bytes()
                    .get(idx + 1)
                    .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'|')) =>
            {
                if let Some(len) = super::alias_stream::skip_funsub_body_byte_len(&rest[idx..]) {
                    out.push_str(&rest[idx..idx + len]);
                    idx += len;
                    word.push('\u{1}');
                    word_boundary = false;
                    token_boundary = false;
                    continue;
                }
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'\'') => {
                idx += 1;
                out.push('\'');
                idx += copy_ansi_c_single_quoted_raw_cursor(out, &rest[idx..]);
                word.clear();
                word_boundary = false;
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'(') => {
                if rest.as_bytes().get(idx + 1) == Some(&b'(')
                    && super::skip::dollar_double_paren_is_arithmetic(&rest[idx..])
                {
                    // `$((` arithmetic expansion: copy through the closing
                    // `))' verbatim (skip.rs skip_arith_paren's contract)
                    // so a shift `<<` inside is never read as a
                    // here-document operator (rubash#2930's guard).
                    idx += 1;
                    out.push('(');
                    idx += 1;
                    out.push('(');
                    idx += copy_arith_paren_body_cursor(out, &rest[idx..]);
                } else {
                    idx += 1;
                    out.push('(');
                    depth += 1;
                    if case_depth > 0 {
                        nested_case_subst += 1;
                    }
                    // rubash#3605: feed the skipped `(` to the case word
                    // machine — `(` ends a token, so `case` right after `$(`
                    // is a command-position keyword; otherwise `$(case` never
                    // armed the tracker and the pattern `)` closed the body
                    // one `)` early.
                    super::skip::update_command_substitution_case_depth(
                        '(',
                        false,
                        false,
                        &mut word,
                        &mut case_depth,
                        &mut word_boundary,
                        &mut current_word_boundary,
                        rest[idx..].chars().next(),
                        &mut case_in_stage,
                        &mut case_pattern_region,
                        prev_sig,
                    );
                    if crate::lexer::skip::esac_prev_token_char('(') {
                        prev_sig = Some('(');
                    }
                }
            }
            '\'' => {
                idx += copy_single_quoted_raw_cursor(out, &rest[idx..]);
                word.clear();
                word_boundary = false;
            }
            '"' => {
                idx += copy_double_quoted_raw_cursor(out, &rest[idx..]);
                word.clear();
                word_boundary = false;
            }
            '`' => {
                let rem = copy_backtick_body_cursor(out, &rest[idx..], true);
                idx = rest.len() - rem.len();
                word.clear();
                word_boundary = false;
            }
            '<' if rest.as_bytes().get(idx) == Some(&b'<')
                && rest.as_bytes().get(idx + 1) != Some(&b'<') =>
            {
                // `<<`/`<<-` here-document inside the substitution body:
                // consume the gathered body with the same skip the span
                // extractor uses so a `)` on a delimiter-prefixed line
                // cannot close the copy early and drop the IFS_GLUE
                // bookkeeping byte into quote removal (rubash#3817).
                let (consumed, closes) = comsub_heredoc_skip(&rest[idx..]);
                out.push_str(&rest[idx..idx + consumed]);
                idx += consumed;
                if closes {
                    return &rest[idx..];
                }
            }
            '(' if case_depth == 0 || nested_case_subst > 0 => {
                depth += 1;
                if nested_case_subst > 0 {
                    nested_case_subst += 1;
                }
            }
            ')' if case_depth == 0 || nested_case_subst > 0 => {
                // Plain subtraction like the original: an unbalanced `)`
                // underflows/wraps identically (never observed on real
                // scripts; the case_depth tracker owns pattern parens).
                depth -= 1;
                nested_case_subst = nested_case_subst.saturating_sub(1);
                if depth == 0 {
                    return &rest[idx..];
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
    &rest[idx..]
}

/// Cursor form of `copy_single_quoted_raw`: copy through the closing `'`.
fn copy_single_quoted_raw_cursor(out: &mut String, rest: &str) -> usize {
    let bytes = rest.as_bytes();
    match bytes.iter().position(|&b| b == b'\'') {
        Some(pos) => {
            out.push_str(&rest[..=pos]);
            pos + 1
        }
        None => {
            out.push_str(rest);
            rest.len()
        }
    }
}

/// Cursor form of `copy_ansi_c_single_quoted_raw`: `\\` pairs are copied
/// through, an unescaped `'` closes.
fn copy_ansi_c_single_quoted_raw_cursor(out: &mut String, rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut idx = 0usize;
    let mut escaped = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            idx += 1;
            continue;
        }
        if b == b'\'' {
            idx += 1;
            break;
        }
        idx += 1;
    }
    out.push_str(&rest[..idx]);
    idx
}

/// Cursor form of `copy_double_quoted_raw`: copy through the closing `"`,
/// honoring `\\` pairs and nested `$(...)` bodies verbatim.
fn copy_double_quoted_raw_cursor(out: &mut String, rest: &str) -> usize {
    let mut idx = 0usize;
    while let Some(ch) = rest[idx..].chars().next() {
        out.push(ch);
        idx += ch.len_utf8();
        match ch {
            '"' => return idx,
            '\\' => {
                if let Some(escaped) = rest[idx..].chars().next() {
                    out.push(escaped);
                    idx += escaped.len_utf8();
                }
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'(') => {
                idx += 1;
                out.push('(');
                let consumed = copy_dollar_paren_body_raw_cursor(out, &rest[idx..]);
                idx = rest.len() - consumed.len();
            }
            '$' if rest.as_bytes().get(idx) == Some(&b'[') => {
                idx += 1;
                out.push('[');
                let (consumed, _cut) =
                    copy_dollar_bracket_body_raw_cursor(out, &rest[idx..], false);
                idx = rest.len() - consumed.len();
            }
            _ => {}
        }
    }
    idx
}

/// Cursor form of `copy_backtick_body_preserving_syntax` (rest just past the
/// opening backtick). Returns the remaining slice; the closing backtick is
/// pushed. `\`+newline (and `\`+CRLF) inside the body is elided — the one
/// place consumption is NOT verbatim, which is why this function returns the
/// remainder instead of letting callers measure `out`.
fn copy_backtick_body_cursor<'a>(out: &mut String, rest: &'a str, dq: bool) -> &'a str {
    let bytes = rest.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'`' => {
                out.push('`');
                return &rest[idx + 1..];
            }
            b'\\' => match bytes.get(idx + 1) {
                Some(&b'\n') => {
                    idx += 2;
                }
                // rubash#745: when the backtick sits inside a double-quoted
                // word, GNU has already consumed this escape while scanning
                // the double quotes (parse.y parse_matched_pair in the dquote
                // branch), so the body the backtick decoder sees holds a bare
                // `"`. rubash copied the body verbatim and left `\"` for the
                // backtick decoder, which keeps it — `recho "`echo \"x\"`"`
                // then printed the quotes as data.
                //
                // Only `"` is folded here: `\\` and `\$` reach the same
                // result either way (the backtick decoder strips them too),
                // while folding them twice would not.
                Some(&b'"') if dq => {
                    out.push('"');
                    idx += 2;
                }
                Some(&b'\r') if bytes.get(idx + 2) == Some(&b'\n') => {
                    idx += 3;
                }
                _ => {
                    // Backslash + following char (possibly multi-byte),
                    // pushed verbatim like the original.
                    let escaped = rest[idx + 1..].chars().next();
                    match escaped {
                        Some(ch) => {
                            out.push('\\');
                            out.push(ch);
                            idx += 1 + ch.len_utf8();
                        }
                        None => {
                            out.push('\\');
                            idx += 1;
                        }
                    }
                }
            },
            _ => {
                let start = idx;
                while idx < bytes.len() && bytes[idx] != b'`' && bytes[idx] != b'\\' {
                    idx += 1;
                }
                out.push_str(&rest[start..idx]);
            }
        }
    }
    &rest[idx..]
}

/// Cursor form of `decode_ansi_c_span` (rest just past `$'`): collect the
/// escape-honoring span, decode it, push the carrier-escaped decode, and
/// return the remainder after the closing `'`.
fn decode_ansi_c_span_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    let bytes = rest.as_bytes();
    let mut quoted = String::new();
    let mut escaped = false;
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if escaped {
            escaped = false;
            quoted.push('\\');
            if b < 0x80 {
                quoted.push(char::from(b));
                idx += 1;
            } else if let Some(ch) = rest[idx..].chars().next() {
                quoted.push(ch);
                idx += ch.len_utf8();
            } else {
                break;
            }
            continue;
        }
        if b == b'\\' {
            escaped = true;
            idx += 1;
            continue;
        }
        if b == b'\'' {
            idx += 1;
            break;
        }
        if b < 0x80 {
            quoted.push(char::from(b));
            idx += 1;
        } else if let Some(ch) = rest[idx..].chars().next() {
            quoted.push(ch);
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    if escaped {
        quoted.push('\\');
    }
    out.push_str(&escape_decoded_ansi_c_quotes(&decode_ansi_c_quoted(
        &quoted,
    )));
    &rest[idx..]
}

/// Cursor form of `copy_braced_parameter_unquoted` (rest at the `$`).
pub(crate) fn copy_braced_parameter_unquoted_cursor<'a>(
    out: &mut String,
    rest: &'a str,
) -> &'a str {
    copy_braced_parameter_inner_cursor(out, rest, false, false)
}

/// Cursor form of `copy_braced_parameter_after_dollar` (rest at the `$`).
pub(crate) fn copy_braced_parameter_after_dollar_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    posix: bool,
) -> &'a str {
    copy_braced_parameter_inner_cursor(out, rest, true, posix)
}

thread_local! {
    /// Read-time extquote pin for word re-derivation (rubash#2772).
    ///
    /// GNU evaluates the `$'...'` translation verdict when a line is READ
    /// (parse.y:4053 parse_matched_pair consults `extended_quote` at that
    /// moment): inside a `${...}` body in a double-quoted word, a span in
    /// a WORD region (default / alternate / assignment / error word) is
    /// translated only when extquote held at read time; with extquote
    /// off the span text stays literal. Rubash lexes upfront, so the
    /// executor records the per-line read-time extquote state and
    /// re-derives affected words under this pin (the same shape as the
    /// rubash#353 read-time locale pin); the braced-copy functions below
    /// consult it when copying a double-quoted `${...}` body. Outside a
    /// re-derivation there is no pin and copying is exactly as before.
    static LEX_EXTQUOTE_PIN: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Run `f` with the lex-time extquote pin set to `enabled`
/// (see [`LEX_EXTQUOTE_PIN`]); the previous pin is restored on return.
pub(crate) fn with_lex_extquote_pin<T>(enabled: bool, f: impl FnOnce() -> T) -> T {
    let previous = LEX_EXTQUOTE_PIN.with(|slot| slot.replace(Some(enabled)));
    let result = f();
    LEX_EXTQUOTE_PIN.with(|slot| slot.set(previous));
    result
}

/// The lex-time extquote verdict for the word being cooked: the pin when
/// one is active, otherwise the standing default (extquote on — the
/// state the upfront lex has always assumed).
fn lex_extquote_enabled() -> bool {
    LEX_EXTQUOTE_PIN.with(|slot| slot.get()).unwrap_or(true)
}

/// Carrier-encode one raw `$'...'` span (the full span text, quotes
/// included) so the expansion stage emits it byte-for-byte as data:
/// every byte that could act as syntax in a `${...}` body or in the
/// operator-word expansion travels as its data carrier (the CTLESC
/// port), the rest verbatim.
fn encode_literal_ansi_c_span(span: &[char], out: &mut String) {
    for &ch in span {
        match ch {
            '$' => out.push(DATA_DOLLAR),
            '\'' => out.push(DATA_SQUOTE),
            '"' => out.push(DATA_DQUOTE),
            '`' => out.push(DATA_BACKTICK),
            '\\' => out.push(crate::executor::markers::DATA_BACKSLASH),
            '{' | '}' => {
                out.push(CTLESC);
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
}

/// Consume a `$'...'` span starting at `chars[start] == '$'`, honoring
/// backslash escapes; returns the index just past the closing quote.
fn ansi_c_span_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 2;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        i += 1;
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '\'' {
            return Some(i);
        }
    }
    None
}

/// Consume a `'...'` span starting at `chars[start] == '\''`.
fn single_quote_span_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < chars.len() {
        if chars[i] == '\'' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Consume a `$(...)` / `$((...))` unit starting at `chars[start] == '$'`
/// (its body is a separate read unit at execution; never rewritten).
fn paren_unit_end(chars: &[char], start: usize) -> Option<usize> {
    crate::lexer::skip_parenthesized_unit_corrected(chars, start + 1)
}

/// Consume a `` `...` `` unit starting at `chars[start] == '`'`.
fn backtick_unit_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '`' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Consume a `[...]` subscript starting at `chars[start] == '['`.
fn subscript_unit_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut depth = 1usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '\'' => i = single_quote_span_end(chars, i)?,
            '"' => i = double_quote_span_end(chars, i)?,
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Consume a `"..."` span starting at `chars[start] == '"'` (units inside
/// are skipped whole so a quote inside one cannot close the span early).
fn double_quote_span_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => return Some(i + 1),
            '$' if chars.get(i + 1) == Some(&'(') => i = paren_unit_end(chars, i)?,
            '$' if chars.get(i + 1) == Some(&'{') => {
                i = braced_unit_end(chars, i)?;
            }
            '`' => i = backtick_unit_end(chars, i)?,
            _ => i += 1,
        }
    }
    None
}

/// The index just past the `}` matching the `${` at `chars[start]`,
/// skipping quoted spans and nested units as indivisible.
fn braced_unit_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 2;
    let mut depth = 1usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '\'' => i = single_quote_span_end(chars, i)?,
            '"' => i = double_quote_span_end(chars, i)?,
            '$' if chars.get(i + 1) == Some(&'\'') => i = ansi_c_span_end(chars, i)?,
            '$' if chars.get(i + 1) == Some(&'(') => i = paren_unit_end(chars, i)?,
            '$' if chars.get(i + 1) == Some(&'{') => {
                depth += 1;
                i += 2;
            }
            '`' => i = backtick_unit_end(chars, i)?,
            '}' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BracedRegion {
    /// Default / alternate / assignment / error word (DOLBRACE_WORD):
    /// `$'...'` spans stay literal when extquote was off at read time.
    Word,
    /// Pattern / replacement / case-modification regions
    /// (DOLBRACE_QUOTE / QUOTE2) and arithmetic regions: spans are
    /// copied verbatim (translated regardless of extquote).
    Verbatim,
}

/// Rewrite one `${...}` unit (starting at `chars[start] == '$'`) for a
/// double-quoted word read while extquote was OFF: `$'...'` spans in
/// WORD regions are carrier-encoded so expansion reproduces them
/// literally; everything else — the name region, pattern and
/// replacement regions, nested units' own regions — is classified and
/// copied by the same walk, recursing into nested `${...}` units.
/// Returns the rewritten text and the index just past the unit, or
/// `None` when the unit is unbalanced or nothing needed rewriting.
fn rewrite_braced_for_extquote_off(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    out.push_str("${");
    let mut changed = false;
    let end = rewrite_braced_body(chars, start + 2, &mut out, &mut changed)?;
    if !changed {
        return None;
    }
    out.push('}');
    Some((out, end))
}

/// Walk one `${...}` body from `start` (just past `${`) to its matching
/// `}` (consumed, not emitted); returns the index just past it.
fn rewrite_braced_body(
    chars: &[char],
    start: usize,
    out: &mut String,
    changed: &mut bool,
) -> Option<usize> {
    let mut i = start;
    // Param region: prefixes (`!`, `#` length), the name (which may
    // itself be a `$'...'` span or a nested expansion), and a subscript
    // — copied verbatim up to the operator.
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '}' => return Some(i + 1),
            '\\' => {
                out.push(ch);
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                let end = ansi_c_span_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (text, end) = rewrite_braced_for_extquote_off(chars, i).unwrap_or_else(|| {
                    let end = braced_unit_end(chars, i).unwrap_or(chars.len());
                    (chars[i..end].iter().collect(), end)
                });
                out.push_str(&text);
                i = end;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let end = paren_unit_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '`' => {
                let end = backtick_unit_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '\'' => {
                let end = single_quote_span_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '"' => {
                let end = double_quote_span_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '[' => {
                let end = subscript_unit_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            ':' if matches!(chars.get(i + 1), Some('-' | '=' | '+' | '?')) => {
                out.push(':');
                out.push(chars[i + 1]);
                return rewrite_braced_region(chars, i + 2, out, changed, BracedRegion::Word);
            }
            '-' | '=' | '+' | '?' => {
                out.push(ch);
                return rewrite_braced_region(chars, i + 1, out, changed, BracedRegion::Word);
            }
            '#' | '%' | '/' | '^' | ',' => {
                // Pattern-bearing operators (removal, patsub, case
                // modification): the region decodes regardless.
                out.push(ch);
                if chars.get(i + 1) == Some(&ch) && ch != '/' {
                    out.push(ch);
                    i += 1;
                }
                return rewrite_braced_region(chars, i + 1, out, changed, BracedRegion::Verbatim);
            }
            ':' | '@' => {
                // Substring offsets / transforms: no word region.
                out.push(ch);
                return rewrite_braced_region(chars, i + 1, out, changed, BracedRegion::Verbatim);
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    None
}

/// Walk a post-operator region of one `${...}` body to its matching `}`
/// (consumed, not emitted); returns the index just past it.
fn rewrite_braced_region(
    chars: &[char],
    start: usize,
    out: &mut String,
    changed: &mut bool,
    region: BracedRegion,
) -> Option<usize> {
    let mut i = start;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '}' => return Some(i + 1),
            '\\' => {
                out.push(ch);
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                let end = ansi_c_span_end(chars, i)?;
                if region == BracedRegion::Word {
                    encode_literal_ansi_c_span(&chars[i..end], out);
                    *changed = true;
                } else {
                    out.extend(&chars[i..end]);
                }
                i = end;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                match rewrite_braced_for_extquote_off(chars, i) {
                    Some((text, end)) => {
                        out.push_str(&text);
                        *changed = true;
                        i = end;
                    }
                    None => {
                        let end = braced_unit_end(chars, i)?;
                        out.extend(&chars[i..end]);
                        i = end;
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let end = paren_unit_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '`' => {
                let end = backtick_unit_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '\'' => {
                let end = single_quote_span_end(chars, i)?;
                out.extend(&chars[i..end]);
                i = end;
            }
            '"' => {
                // A quoted span inside the region: in a WORD region the
                // span's own `$'...'` spans share the region's verdict
                // (the enclosing word's quoting already decided it);
                // walk it instead of copying blind.
                if region == BracedRegion::Word {
                    out.push(ch);
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        let inner = chars[i];
                        match inner {
                            '"' => {
                                out.push(inner);
                                i += 1;
                                closed = true;
                                break;
                            }
                            '\\' => {
                                out.push(inner);
                                if let Some(&next) = chars.get(i + 1) {
                                    out.push(next);
                                    i += 2;
                                } else {
                                    i += 1;
                                }
                            }
                            '$' if chars.get(i + 1) == Some(&'\'') => {
                                let end = ansi_c_span_end(chars, i)?;
                                encode_literal_ansi_c_span(&chars[i..end], out);
                                *changed = true;
                                i = end;
                            }
                            '$' if chars.get(i + 1) == Some(&'{') => {
                                match rewrite_braced_for_extquote_off(chars, i) {
                                    Some((text, end)) => {
                                        out.push_str(&text);
                                        *changed = true;
                                        i = end;
                                    }
                                    None => {
                                        let end = braced_unit_end(chars, i)?;
                                        out.extend(&chars[i..end]);
                                        i = end;
                                    }
                                }
                            }
                            '$' if chars.get(i + 1) == Some(&'(') => {
                                let end = paren_unit_end(chars, i)?;
                                out.extend(&chars[i..end]);
                                i = end;
                            }
                            '`' => {
                                let end = backtick_unit_end(chars, i)?;
                                out.extend(&chars[i..end]);
                                i = end;
                            }
                            _ => {
                                out.push(inner);
                                i += 1;
                            }
                        }
                    }
                    if !closed {
                        return None;
                    }
                } else {
                    let end = double_quote_span_end(chars, i)?;
                    out.extend(&chars[i..end]);
                    i = end;
                }
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    None
}

/// The extquote-off braced rewrite for the copy functions: when the
/// `${...}` unit at the head of `text` sits in a double-quoted word and
/// the lex pin says extquote was OFF at read time, return the rewritten
/// unit text and its byte length in `text`; otherwise `None` and the
/// caller copies verbatim exactly as before (rubash#2772).
fn extquote_off_braced_rewrite(text: &str, outer_double_quote: bool) -> Option<(String, usize)> {
    if !outer_double_quote || lex_extquote_enabled() || !text.starts_with("${") {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let (rewritten, end) = rewrite_braced_for_extquote_off(&chars, 0)?;
    let byte_len: usize = chars[..end].iter().map(|ch| ch.len_utf8()).sum();
    Some((rewritten, byte_len))
}

/// Cursor form of `copy_braced_parameter_inner` (rest at the `$`). The
/// `${...}` unit is copied verbatim; only the consumption accounting changes
/// (bytes consumed instead of chars counted).
fn copy_braced_parameter_inner_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    outer_double_quote: bool,
    posix: bool,
) -> &'a str {
    // rubash#2772: a double-quoted unit re-derived under a read-time
    // extquote-off pin gets its WORD-region `$'...'` spans rewritten to
    // literal carriers before the verbatim copy below can freeze the
    // translated form in.
    if let Some((rewritten, byte_len)) = extquote_off_braced_rewrite(rest, outer_double_quote) {
        out.push_str(&rewritten);
        return &rest[byte_len..];
    }
    out.push('$');
    let rest = &rest[1..]; // past '$'
    if !rest.starts_with('{') {
        return rest; // unreachable from the dispatchers; keeps parity
    }
    let remaining = &rest[1..]; // past '{'
    if braced_body_contains_ansi_c(remaining) {
        return copy_braced_parameter_with_ansi_c_cursor(out, rest);
    }
    let mut wrapped = String::with_capacity(rest.len() + 1);
    wrapped.push('$');
    wrapped.push_str(rest);
    let context = BraceContext {
        outer_double_quote,
        posix,
        replacement_context: false,
        initial_state: DolbraceState::Param,
    };
    if let Some(scan) = scan_braced_parameter(&wrapped, context) {
        // Original counts consumed CHARS of `wrapped[..scan.end]` minus the
        // synthetic '$' and re-pushes them; the same bytes are `rest[..take]`.
        let take = scan.end.saturating_sub(1).min(rest.len());
        // The body is SOURCE text handed to the expansion stage as
        // transport without passing through the dequote walk, so the
        // walk's entry contract applies here (rubash#3816): a literal
        // byte that collides with a transport carrier is owner-tagged as
        // a raw-byte marker pair instead of riding bare. GNU read_token_word
        // routes every character of the body through got_character
        // (parse.y:5695-5700), which puts a CTLESC in front of a raw
        // CTLESC/CTLNUL byte for the same reason: the byte is data and
        // must never be read as the quoting it collides with.
        super::ansi::push_tagged_source_span(out, &rest[..take]);
        return &rest[take..];
    }
    // Fallback: byte walk with nested `${` tracking, pushing verbatim.
    out.push('{');
    let bytes = rest.as_bytes();
    let mut idx = 1usize; // past '{'
    let mut depth = 1usize;
    while let Some(ch) = rest[idx..].chars().next() {
        super::ansi::push_tagged_source_char(out, ch);
        idx += ch.len_utf8();
        if ch == '$' && bytes.get(idx) == Some(&b'{') {
            out.push('{');
            idx += 1;
            depth += 1;
            continue;
        }
        if ch == '}' {
            // Plain subtraction like the original fallback loop.
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
    }
    &rest[idx..]
}

/// Cursor form of `copy_braced_parameter_with_ansi_c` (rest at the `{`).
fn copy_braced_parameter_with_ansi_c_cursor<'a>(out: &mut String, rest: &'a str) -> &'a str {
    out.push('{');
    let bytes = rest.as_bytes();
    let mut idx = 1usize; // past '{'
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while let Some(ch) = rest[idx..].chars().next() {
        // Same verbatim-source entry contract as the scan path above
        // (rubash#3816 owner-tagging of literal carrier bytes).
        super::ansi::push_tagged_source_char(out, ch);
        idx += ch.len_utf8();
        if ch == '$' && bytes.get(idx) == Some(&b'$') && !single && !double {
            out.push('$');
            idx += 1;
            continue;
        }
        // $'...' ANSI-C quoting: consume to the closing ' (honoring \').
        if ch == '$' && bytes.get(idx) == Some(&b'\'') && !single && !double {
            out.push('\'');
            idx += 1;
            let mut escaped = false;
            while let Some(sub) = rest[idx..].chars().next() {
                super::ansi::push_tagged_source_char(out, sub);
                idx += sub.len_utf8();
                if escaped {
                    escaped = false;
                    continue;
                }
                if sub == '\\' {
                    escaped = true;
                    continue;
                }
                if sub == '\'' {
                    break;
                }
            }
            continue;
        }
        // Backslash escaping (not in single quotes)
        if ch == '\\' && !single {
            if let Some(escaped) = rest[idx..].chars().next() {
                super::ansi::push_tagged_source_char(out, escaped);
                idx += escaped.len_utf8();
            }
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            continue;
        }
        if ch == '$' && bytes.get(idx) == Some(&b'{') && !single && !double {
            out.push('{');
            idx += 1;
            depth += 1;
            continue;
        }
        if ch == '}' && !single && !double {
            // Plain subtraction like the original.
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
    }
    &rest[idx..]
}

/// Cursor form of `remove_double_quoted_into` (rest just inside the opening
/// `"`; returns the remainder just past the closing `"` or, if unterminated,
/// an empty slice). Trigger bytes inside double quotes: `"`, `$`, `\`, `'`,
/// the glob set `* ? [ ] - @ + !`, and `` ` `` when backtick bodies must be
/// preserved.
pub(crate) fn remove_double_quoted_into_cursor<'a>(
    out: &mut String,
    rest: &'a str,
    preserve_backticks: bool,
    posix: bool,
) -> (&'a str, bool) {
    let mut rest = rest;
    let mut pending_name = false;
    // rubash#2227: a `$[...]` span cut by this segment's closing quote
    // must let the caller re-emit the opening `"` (the segment becomes
    // GNU's expansion-level string, subst.c:11692-11723).
    let mut segment_cut = false;
    while !rest.is_empty() {
        let first = rest.as_bytes()[0];
        if first == b'$' {
            match rest.as_bytes().get(1) {
                Some(&b'(') => {
                    pending_name = false;
                    rest = copy_dollar_paren_substitution_cursor(&mut *out, rest);
                    continue;
                }
                Some(&b'{') => {
                    pending_name = false;
                    rest = copy_braced_parameter_after_dollar_cursor(&mut *out, rest, posix);
                    continue;
                }
                Some(&b'[') => {
                    pending_name = false;
                    let (next, cut) = copy_dollar_bracket_arithmetic_cursor(&mut *out, rest);
                    rest = next;
                    segment_cut |= cut;
                    continue;
                }
                Some(&b @ (b'?' | b'$' | b'!' | b'#' | b'-' | b'@' | b'*' | b'0'..=b'9')) => {
                    pending_name = false;
                    out.push('$');
                    out.push(char::from(b));
                    rest = &rest[2..];
                    continue;
                }
                _ => {}
            }
            // `$` with a name-start follower arms pending_name and pushes the
            // `$` raw; any other follower is a literal dollar that travels as
            // DATA_DOLLAR (GNU parse.y skip_double_quoted: `$` not starting
            // an expansion is literal).
            if rest
                .as_bytes()
                .get(1)
                .is_some_and(|&b| q22_name_start_byte(b))
            {
                pending_name = true;
                out.push('$');
                rest = &rest[1..];
            } else {
                pending_name = false;
                out.push(DATA_DOLLAR);
                rest = &rest[1..];
            }
            continue;
        }
        match first {
            b'"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                return (&rest[1..], segment_cut);
            }
            b'`' if preserve_backticks => {
                pending_name = false;
                out.push('`');
                rest = copy_backtick_body_cursor(&mut *out, &rest[1..], true);
            }
            b'\\' => {
                pending_name = false;
                match rest.as_bytes().get(1) {
                    Some(&b @ (b'\\' | b'"' | b'$' | b'`' | b'\n')) => {
                        rest = &rest[2..];
                        if b != b'\n' {
                            match b {
                                b'$' => out.push(DATA_DOLLAR),
                                b'`' => out.push(crate::executor::markers::DATA_BACKTICK),
                                b'\\' => out.push(crate::executor::markers::DATA_BACKSLASH),
                                // De-escaped `"` travels as the data-double-
                                // quote marker (see the original's comment).
                                _ => out.push(crate::executor::markers::DATA_DQUOTE),
                            }
                        }
                    }
                    _ => {
                        out.push('\\');
                        rest = &rest[1..];
                    }
                }
            }
            b'\'' => {
                pending_name = false;
                out.push(crate::executor::markers::DATA_SQUOTE);
                rest = &rest[1..];
            }
            // rubash#4126: `]` and `-` are glob-significant inside a
            // bracket expression (closer / range operator), so a quoted
            // one must carry the same CTLESC literal mark as the rest of
            // the set — left bare, `[a"]"b]` closed at the quoted `]`
            // and `[a"-"z]` read the quoted `-` as a range.
            b @ (b'*' | b'?' | b'[' | b']' | b'-' | b'@' | b'+' | b'!') => {
                pending_name = false;
                out.push(crate::executor::markers::CTLESC);
                out.push(char::from(b));
                rest = &rest[1..];
            }
            _ => {
                // Trigger-free span inside the quotes. `pending_name` can
                // only be armed at the `$` handled above; a span continues it
                // through name bytes and breaks it at the first other byte.
                let bytes = rest.as_bytes();
                let mut idx = 0usize;
                while idx < bytes.len() {
                    let b = bytes[idx];
                    if matches!(
                        b,
                        b'"' | b'$'
                            | b'\\'
                            | b'\''
                            | b'*'
                            | b'?'
                            | b'['
                            | b']'
                            | b'-'
                            | b'@'
                            | b'+'
                            | b'!'
                    ) || (preserve_backticks && b == b'`')
                    {
                        break;
                    }
                    idx += 1;
                }
                if pending_name {
                    let name_run = bytes[..idx]
                        .iter()
                        .position(|&b| !q22_name_byte(b))
                        .unwrap_or(idx);
                    if name_run < idx {
                        pending_name = false;
                    }
                }
                // rubash#3816: tag literal carrier bytes in the span as
                // raw-byte marker pairs (see ansi::push_tagged_source_span).
                super::ansi::push_tagged_source_span(&mut *out, &rest[..idx]);
                rest = &rest[idx..];
            }
        }
    }
    (rest, segment_cut)
}

pub(super) fn remove_shell_quotes_outside_backticks(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    let mut pending_name = false;

    while let Some(ch) = chars.next() {
        match ch {
            '`' => {
                pending_name = false;
                out.push(ch);
                copy_backtick_body_preserving_syntax(&mut out, &mut chars);
            }
            '$' if chars.peek() == Some(&'$') => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                chars.next();
                out.push_str("$$");
            }
            '$' if chars.peek() == Some(&'"') => {
                pending_name = false;
                chars.next();
                let seg_out_start = out.chars().count();
                if remove_double_quoted_into(&mut out, &mut chars, true, false) {
                    reopen_doomed_segment(&mut out, seg_out_start);
                }
            }
            '$' if chars.peek() == Some(&'{') => {
                pending_name = false;
                copy_braced_parameter_unquoted(&mut out, &mut chars);
            }
            '$' if chars.peek() == Some(&'\'') => {
                pending_name = false;
                chars.next();
                // GNU parse.y:5546-5558 read_token_word: `$'` hands the span
                // to parse_matched_pair (parse.y:3877) with P_ALLOWESC, so
                // `\'` does not close the string and a backtick inside the
                // span is an ordinary character — never a command-substitution
                // opener. Without this arm the `'` after `$` fell into the
                // plain single-quote case below, which does not honor the
                // escape: `\'` closed the span early, the surviving raw
                // backtick then tripped the executor's unclosed-`$(` gate
                // ("unexpected EOF while looking for matching `)' —
                // rubash#215) and, without a backtick, left a live `$` that
                // the assignment expander read as a parameter name
                // (`x=$'a`b'` stored `b`).
                out.push_str(&decode_ansi_c_span(&mut chars));
            }
            '\'' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                // GNU parse.y:5366-5398 read_token_word: `\'` consumes the
                // escaped quote without opening quote state, so the next `'`
                // starts a fresh single-quoted span (parse.y:5419-5437), and
                // inside that span subst.c:11882-11886 never consults the
                // command-substitution scanner — every byte is quoted data.
                // Since this function already strips the `'` delimiters, the
                // expansion-trigger bytes must travel as the walker's data
                // carriers (the protect_fully_single_quoted_assignment
                // convention, classification.rs) or the assignment expander
                // re-reads `x='a'\''`b`'` as `a'` plus a live `` `b` ``
                // substitution and executes `b` (rubash#144).
                for quoted in chars.by_ref() {
                    if quoted == '\'' {
                        break;
                    }
                    match quoted {
                        '$' => out.push(DATA_DOLLAR),
                        '`' => out.push(crate::executor::markers::DATA_BACKTICK),
                        '"' => out.push(crate::executor::markers::DATA_DQUOTE),
                        // rubash#3816: a literal control byte inside the
                        // quotes is user data — tag it as a raw-byte
                        // marker pair so no downstream decoder can claim
                        // it as the carrier it collides with. ESC (0x1b)
                        // is excluded: niubash#200 owns it (word-initial
                        // tagged by tag_word_initial_raw_esc, mid-word
                        // verbatim).
                        quoted
                            if crate::lexer::ansi::is_literal_source_carrier_byte(
                                quoted as u32,
                            ) =>
                        {
                            crate::lexer::ansi::push_tagged_source_char(&mut out, quoted);
                        }
                        _ => out.push(quoted),
                    }
                }
            }
            '"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                let seg_out_start = out.chars().count();
                if remove_double_quoted_into(&mut out, &mut chars, true, false) {
                    reopen_doomed_segment(&mut out, seg_out_start);
                }
            }
            '\\' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                let Some(escaped) = chars.next() else {
                    out.push(ch);
                    continue;
                };
                if escaped == '$' {
                    out.push(DATA_DOLLAR);
                } else if escaped == '\'' {
                    out.push(crate::executor::markers::DATA_SQUOTE);
                } else if escaped == '"' {
                    out.push(crate::executor::markers::DATA_DQUOTE);
                } else if escaped == '\\' {
                    out.push(crate::executor::markers::DATA_BACKSLASH);
                } else if escaped == '`' {
                    out.push(crate::executor::markers::DATA_BACKTICK);
                } else {
                    // rubash#3816: a backslash-escaped control byte is
                    // literal data — tag it as a raw-byte marker pair.
                    super::ansi::push_tagged_source_char(&mut out, escaped);
                }
            }
            _ => {
                if ch == '$' {
                    pending_name = chars
                        .peek()
                        .is_some_and(|next| is_lexer_shell_name_start(*next));
                } else if !(pending_name && is_lexer_shell_name_char(ch)) {
                    pending_name = false;
                }
                // rubash#3816: a literal control byte in the unquoted word
                // is user data — tag it as a raw-byte marker pair.
                super::ansi::push_tagged_source_char(&mut out, ch);
            }
        }
    }

    out
}

pub(super) fn normalize_backtick_command_substitution(raw: &str) -> String {
    let mut chars = raw.chars().peekable();
    if chars.next() != Some('`') {
        return raw.to_string();
    }
    let mut out = String::from("`");
    copy_backtick_body_preserving_syntax(&mut out, &mut chars);
    out.extend(chars);
    out
}

fn remove_double_quoted_into(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    preserve_backticks: bool,
    posix: bool,
) -> bool {
    // Unbraced `$name` inside double quotes keeps collecting name characters
    // up to the closing quote (bash: `"$xb"` reads the variable `xb`); the
    // closing quote must therefore emit PARAM_NAME_END_MARKER so the
    // expansion stage stops the name there instead of swallowing the
    // following literal text.
    let mut pending_name = false;
    // rubash#2227: a `$[...]` span cut by this segment's closing quote
    // must let the caller re-emit the opening `"` (see
    // reopen_doomed_segment).
    let mut segment_cut = false;
    while let Some(quoted) = chars.next() {
        if quoted == '$' && chars.peek() == Some(&'(') {
            pending_name = false;
            copy_dollar_paren_substitution(out, chars);
            continue;
        }
        if quoted == '$' && chars.peek() == Some(&'{') {
            pending_name = false;
            copy_braced_parameter_after_dollar(out, chars, posix);
            continue;
        }
        if quoted == '$' && chars.peek() == Some(&'[') {
            pending_name = false;
            segment_cut |= copy_dollar_bracket_arithmetic(out, chars);
            continue;
        }
        if quoted == '$'
            && matches!(
                chars.peek().copied(),
                Some('?' | '$' | '!' | '#' | '-' | '@' | '*' | '0'..='9')
            )
        {
            pending_name = false;
            out.push('$');
            if let Some(param) = chars.next() {
                out.push(param);
            }
            continue;
        }
        match quoted {
            '"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                break;
            }
            '`' if preserve_backticks => {
                pending_name = false;
                out.push(quoted);
                // Inside the double-quoted span the dq rule applies: GNU
                // consumed the escape while scanning the quotes
                // (subst.c:921-931 string_extract_double_quoted stripdq),
                // so `\"` reaches the backtick body as a bare `"`.
                copy_backtick_body_preserving_syntax_dq(out, chars, true);
            }
            '\\' => {
                pending_name = false;
                if let Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) = chars.peek().copied() {
                    chars.next();
                    if escaped != '\n' {
                        match escaped {
                            '$' => out.push(DATA_DOLLAR),
                            '`' => out.push(crate::executor::markers::DATA_BACKTICK),
                            '\\' => out.push(crate::executor::markers::DATA_BACKSLASH),
                            // A de-escaped `"` must travel as the walker's
                            // data-double-quote marker (same as `\"` outside
                            // quotes): downstream expansion scanners toggle
                            // quote state on a bare quote and would swallow
                            // it (`echo "a\"b"` printed `ab`, bash prints
                            // `a"b`).
                            '"' => out.push(crate::executor::markers::DATA_DQUOTE),
                            _ => out.push(escaped),
                        }
                    }
                } else {
                    out.push('\\');
                }
            }
            '\'' => {
                // GNU parse.y skip_double_quoted: only ", \, $ and ` are
                // special inside double quotes; a single quote is an ordinary
                // literal character. Carry it with the same protected-literal
                // marker as \' so the expansion stage keeps it as data instead
                // of re-reading it as a single-quote delimiter (which would
                // also suppress parameter expansion across the pseudo span).
                pending_name = false;
                out.push(crate::executor::markers::DATA_SQUOTE);
            }
            _ if matches!(quoted, '*' | '?' | '[' | ']' | '-' | '@' | '+' | '!') => {
                pending_name = false;
                out.push(crate::executor::markers::CTLESC);
                out.push(quoted);
            }
            _ => {
                if quoted == '$' {
                    if chars
                        .peek()
                        .is_some_and(|next| is_lexer_shell_name_start(*next))
                    {
                        pending_name = true;
                    } else {
                        // GNU parse.y skip_double_quoted: `$` not followed
                        // by a valid expansion start is a literal dollar
                        // (e.g. `"hello, $"world""` → `hello, $world`).
                        // Mark it as protected so the expansion walker
                        // does not re-interpret the following text as a
                        // variable reference.
                        pending_name = false;
                        out.push(DATA_DOLLAR);
                        continue;
                    }
                } else if !(pending_name && is_lexer_shell_name_char(quoted)) {
                    pending_name = false;
                }
                // rubash#3816: a literal control byte inside double
                // quotes is user data — tag it as a raw-byte marker pair
                // so no downstream decoder can claim it as the carrier
                // it collides with.
                super::ansi::push_tagged_source_char(&mut *out, quoted);
            }
        }
    }
    segment_cut
}

fn copy_dollar_paren_substitution(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    out.push('$');
    if chars.peek() != Some(&'(') {
        chars.next();
        return;
    }
    // `$((` arithmetic expansion (skip.rs skip_arith_paren's contract):
    // copy through the closing `))' verbatim so a shift `<<` inside is
    // never read as a here-document operator (rubash#2930's guard).
    let mut probe = chars.clone();
    probe.next();
    if probe.next() == Some('(')
        && super::skip::dollar_double_paren_is_arithmetic(&chars.clone().collect::<String>())
    {
        chars.next();
        out.push('(');
        chars.next();
        out.push('(');
        copy_arith_paren_body_raw(out, chars);
        return;
    }
    chars.next();
    out.push('(');
    copy_dollar_paren_body_raw(out, chars);
}

/// Char form of `copy_dollar_bracket_arithmetic_cursor` (chars just past
/// the `$` of a `$[...]` span); returns whether the span was cut by the
/// double-quote segment end (rubash#2227). See the cursor form for the
/// GNU anchors and the rubash#2217 rationale.
fn copy_dollar_bracket_arithmetic(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> bool {
    out.push('$');
    if chars.next() != Some('[') {
        return false;
    }
    out.push('[');
    copy_dollar_bracket_body_raw(out, chars, true)
}

/// Char form of `copy_dollar_bracket_body_raw_cursor` (chars just past
/// the `$[`): copy through GNU's extraction end (subst.c:1361 — never
/// plain bracket counting; see the cursor form for the t_s3 boundary
/// failure), with the same `deescape_dq` rule, and — like the
/// cursor form — report whether the span was CUT by the double-quote
/// segment end (rubash#2227). In a double-quoted segment
/// (`deescape_dq`) the segment containment rule of the cursor form
/// applies (rubash#2441): the span is copied through its extraction end
/// only when that end lies inside the segment; otherwise the body is
/// copied up to the segment end plus the segment-closing quote (left
/// unconsumed so the enclosing cooker closes there), which makes the
/// expansion walker report the span unclosed, as GNU does.
fn copy_dollar_bracket_body_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    deescape_dq: bool,
) -> bool {
    if deescape_dq {
        let snapshot: Vec<char> = chars.clone().collect();
        let seg_end = dquote_segment_end_chars(&snapshot, 0);
        match dollar_bracket_body_end_chars(&snapshot, 0) {
            Some(end) if end <= seg_end => {
                let mut consumed = 0usize;
                while consumed < end {
                    let Some(ch) = chars.next() else {
                        break;
                    };
                    consumed += 1;
                    if ch == '\\' && consumed < end && matches!(chars.peek(), Some('"')) {
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                        }
                        consumed += 1;
                        continue;
                    }
                    out.push(ch);
                }
                return false;
            }
            _ => {
                for _ in 0..seg_end {
                    match chars.next() {
                        Some(ch) => out.push(ch),
                        None => break,
                    }
                }
                if seg_end < snapshot.len() {
                    out.push('"');
                }
                // CUT (rubash#2227): see the cursor form.
                return true;
            }
        }
    }
    // Raw path (deescape_dq == false; the cooker path above always
    // returns): copy through GNU's extraction end, or to the end of
    // input when the span is unterminated (the EOF verdict machinery
    // owns that diagnostic). Same boundary rule as the cursor form.
    let snapshot: Vec<char> = chars.clone().collect();
    let end = dollar_bracket_body_end_chars(&snapshot, 0).unwrap_or(snapshot.len());
    for _ in 0..end {
        match chars.next() {
            Some(ch) => out.push(ch),
            None => break,
        }
    }
    false
}

fn copy_single_quoted_raw(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for ch in chars.by_ref() {
        out.push(ch);
        if ch == '\'' {
            break;
        }
    }
}

fn copy_ansi_c_single_quoted_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    let mut escaped = false;
    for ch in chars.by_ref() {
        out.push(ch);
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '\'' {
            break;
        }
    }
}

/// Gather and decode one `$'...'` ANSI-C span. `chars` is positioned just
/// after the opening `'`; the closing `'` is consumed. GNU
/// parse.y:5546-5558 read_token_word → parse_matched_pair (parse.y:3877)
/// with P_ALLOWESC: a `\` escapes the next byte (so `\'` never closes the
/// string) and everything inside — including backticks, which the grouping
/// arms of parse_matched_pair only nest when `open != close` — is string
/// data, never substitution syntax. The decoded bytes leave here through
/// `escape_decoded_ansi_c_quotes`, i.e. tagged with the walker's data
/// carriers so no later pass re-reads a quote, dollar, or backtick in the
/// value as live syntax (the CTLESC equivalent of GNU's ansiexpand +
/// sh_single_quote re-encoding at parse.y:5560-5575).
pub(super) fn decode_ansi_c_span(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut quoted = String::new();
    let mut escaped = false;
    for quoted_ch in chars.by_ref() {
        if escaped {
            quoted.push('\\');
            quoted.push(quoted_ch);
            escaped = false;
            continue;
        }
        if quoted_ch == '\\' {
            escaped = true;
            continue;
        }
        if quoted_ch == '\'' {
            break;
        }
        quoted.push(quoted_ch);
    }
    if escaped {
        quoted.push('\\');
    }
    // GNU subst.c CTLESC-quotes every byte an ANSI-C string decodes to, so
    // quote characters in the decoded value are data for every later pass
    // (posixexp7: the escaped-quote ANSI-C word kept its literal quote;
    // unescaped, the expansion walker consumed the bare quote as a
    // delimiter). Rubash's walker expresses that with backslash escapes, so
    // escape the decode output with that convention, keeping
    // backslash-prefixed runs verbatim.
    escape_decoded_ansi_c_quotes(&decode_ansi_c_quoted(&quoted))
}

/// Mark quote characters in a decoded ANSI-C string with the walker's
/// data-quote markers so later expansion passes treat them as data (the
/// CTLESC equivalent; see the call site). The markers are the same ones the
/// lexer emits for backslash-escaped quotes in source words, so every
/// consumer already restores them. A decoded backtick additionally travels
/// as DATA_BACKTICK — the same carrier the single-quote arm uses — so
/// re-scans of assignment shell text (the executor's unclosed-`$(` gate,
/// has_unclosed_command_substitution) cannot mistake it for a live
/// command-substitution opener (rubash#215: `x=$'a`b$(echo z)'`).
pub(crate) fn escape_decoded_ansi_c_quotes(decoded: &str) -> String {
    escape_decoded_ansi_c_quotes_impl(decoded, true)
}

/// [`escape_decoded_ansi_c_quotes`] without the CTLESC glob protection for
/// `*`/`?`/`[` (and extglob introducers). The protection is only needed
/// when the decoded bytes are emitted into an UNQUOTED region, where the
/// glob engine would read them as pattern syntax. The preserve-quotes
/// caller wraps the result in the synthetic single-quoted span GNU's
/// `sh_single_quote` produces (parse.y:5564-5571), so the bytes are
/// already quoted data — prefixing them with CTLESC there leaves the
/// carrier inside the quoted span, where the escape pair is data, and it
/// leaked as a literal `\x11` into the stored element
/// (`A=([0]=$'\[a\]')`).
pub(crate) fn escape_decoded_ansi_c_quotes_unprotected(decoded: &str) -> String {
    escape_decoded_ansi_c_quotes_impl(decoded, false)
}

fn escape_decoded_ansi_c_quotes_impl(decoded: &str, protect_glob: bool) -> String {
    let chars: Vec<char> = decoded.chars().collect();
    let mut out = String::with_capacity(decoded.len());
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '\'' => out.push_str(ANSI_C_QUOTE_MARKER_STR),
            '"' => out.push_str(ANSI_C_DQUOTE_MARKER_STR),
            '$' => out.push_str(DATA_DOLLAR_STR),
            '`' => out.push_str(crate::executor::markers::DATA_BACKTICK_STR),
            // The same CTLESC-every-decoded-byte invariant (parse.y:5560-
            // 5575) makes a decoded blank LITERAL WORD DATA, never a field-
            // split separator (rubash#379): `A$((1+1))B$'\n'C$((2+2))D` is
            // one argument in GNU because read_token_word hands the decoded
            // bytes to the word as quoted characters and subst.c field
            // splitting only ever runs on EXPANSION RESULTS, never on
            // source-word bytes. The guard is a PUA codepoint outside
            // every dynamic marker range (see markers.rs) rather than the
            // C0 IFS_GLUE, so the comsub payload protection (which encodes
            // every C0 byte of `$(`/backtick-bearing words) cannot capture
            // it mid-transport; field-split call sites convert it to
            // IFS_GLUE and boundary strips drop it.
            ' ' | '\t' | '\n' => {
                out.push_str(crate::executor::markers::ANSI_C_IFS_GUARD_STR);
                out.push(ch);
            }
            // Decoded glob metacharacters are quoted data too: pathexp.c:57
            // unquoted_glob_pattern_p never sees them (CTLESC-protected in
            // GNU), so `echo $'a*b'` prints the literal text even when a
            // match exists. CTLESC (x11) is the glob engine's own
            // skip-pair carrier (glob.rs contains_glob_or_extglob), the
            // assignment boundary's dequote_ctlesc_pairs removes the pair
            // before storage, and materialize strips it at argv.
            '*' | '?' | '[' if protect_glob => {
                out.push_str(crate::executor::markers::CTLESC_STR);
                out.push(ch);
            }
            // Extglob introducers as decoded data must not open a group.
            '@' | '+' | '!' if protect_glob && chars.get(index + 1) == Some(&'(') => {
                out.push_str(crate::executor::markers::CTLESC_STR);
                out.push(ch);
            }
            _ => out.push(ch),
        }
        index += 1;
    }
    out
}

fn copy_double_quoted_raw(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(ch) = chars.next() {
        out.push(ch);
        match ch {
            '"' => break,
            '\\' => {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            }
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                out.push('(');
                copy_dollar_paren_body_raw(out, chars);
            }
            '$' if chars.peek() == Some(&'[') => {
                chars.next();
                out.push('[');
                // Raw dquote walk (deescape_dq=false): never a segment cut.
                let _cut = copy_dollar_bracket_body_raw(out, chars, false);
            }
            _ => {}
        }
    }
}

fn copy_dollar_paren_body_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    // GNU parse.y:4451 parse_comsub parses the `$(...)` body with the real
    // grammar (yyparse), so a case clause inside the body owns its pattern
    // `)` — the substitution closes at the LAST `)`, not the pattern's
    // (parse.y:3465-3468 special_case_tokens: `)` in a case pattern is the
    // pattern-list delimiter, never the comsub eof token). Mirror the same
    // word-boundary case-depth tracking skip_cmd_subst uses (skip.rs
    // update_command_substitution_case_depth) so the verbatim copy spans the
    // whole `case ... esac` (rubash#276: `w=$(case z in z) printf 'z\n' ;;
    // esac)` cooked its value as `... printf z\n ;; esac)` — the body was
    // cut at the pattern `)` and the following `'z\n'` went through ordinary
    // quote removal, so the re-parse swallowed the backslash and stored
    // `zn` where GNU stores `z`).
    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see skip.rs
    // update_command_substitution_case_depth (rubash#284).
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#380: previous significant char fed to the case word machine
    // (the `esac` previous-token witness, parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` opens a comment only at a
    // token boundary — after whitespace, a separator, or the body start.
    // The comment runs to end of line; its text never participates in
    // token recognition, so a `)` inside it does not close the body
    // (issue #513). The verbatim copy still carries the comment bytes.
    let mut token_boundary = true;
    // rubash#3605: paren depth of a `$(` nested inside the case context
    // — arm-for-arm with copy_dollar_paren_body_raw_cursor and the
    // parser extractor (nested_case_subst).
    let mut nested_case_subst = 0usize;
    while let Some(ch) = chars.next() {
        out.push(ch);
        if ch == '\\' {
            // A backslash-quoted character is word text, never a reserved
            // word (`c\ase` is not `case`); push the same placeholder
            // skip_cmd_subst uses so the tracker does not see the raw bytes.
            if let Some(escaped) = chars.next() {
                out.push(escaped);
                word.push('\u{1}');
            }
            token_boundary = false;
            continue;
        }
        if ch == '#' && token_boundary {
            for comment in chars.by_ref() {
                out.push(comment);
                if comment == '\n' {
                    break;
                }
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            continue;
        }
        // The machine only needs the char after `ch` (the `;;`/`;&`
        // pattern-list re-arm of parse.y:3710/3759); the peekable cursor
        // already points at it.
        let next = chars.peek().copied();
        super::skip::update_command_substitution_case_depth(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            next,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if crate::lexer::skip::esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        match ch {
            '$' if chars.peek() == Some(&'{') => {
                // rubash#4031 graft: bounded lookahead for the FUNSUB_CHAR
                // predicate (see embedded_parameters.rs) — no full collect
                // of the remaining input for ordinary `${...}`.
                let mut lookahead = chars.clone();
                let funsub_open = lookahead.next() == Some('{')
                    && lookahead
                        .next()
                        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                if funsub_open {
                    let remaining: String = chars.clone().collect();
                    if let Some(len) = super::alias_stream::skip_funsub_body_byte_len(&remaining) {
                        out.push_str(&remaining[..len]);
                        for _ in remaining[..len].chars() {
                            chars.next();
                        }
                        word.push('\u{1}');
                        word_boundary = false;
                        token_boundary = false;
                        continue;
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                out.push('\'');
                copy_ansi_c_single_quoted_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '$' if chars.peek() == Some(&'(') => {
                // `$((` arithmetic expansion — see the cursor form's arm.
                let mut probe = chars.clone();
                probe.next();
                if probe.next() == Some('(')
                    && super::skip::dollar_double_paren_is_arithmetic(
                        &chars.clone().collect::<String>(),
                    )
                {
                    chars.next();
                    out.push('(');
                    chars.next();
                    out.push('(');
                    copy_arith_paren_body_raw(out, chars);
                } else {
                    chars.next();
                    out.push('(');
                    depth += 1;
                    if case_depth > 0 {
                        nested_case_subst += 1;
                    }
                    // rubash#3605: feed the skipped `(` to the case word
                    // machine — `(` ends a token, so `case` right after `$(`
                    // is a command-position keyword; otherwise `$(case` never
                    // armed the tracker and the pattern `)` closed the body
                    // one `)` early.
                    super::skip::update_command_substitution_case_depth(
                        '(',
                        false,
                        false,
                        &mut word,
                        &mut case_depth,
                        &mut word_boundary,
                        &mut current_word_boundary,
                        chars.peek().copied(),
                        &mut case_in_stage,
                        &mut case_pattern_region,
                        prev_sig,
                    );
                    if crate::lexer::skip::esac_prev_token_char('(') {
                        prev_sig = Some('(');
                    }
                }
            }
            '\'' => {
                copy_single_quoted_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '"' => {
                copy_double_quoted_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '`' => {
                copy_backtick_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '<' if chars.peek() == Some(&'<') => {
                // `<<`/`<<-` here-document — see the cursor form's arm.
                let mut probe = chars.clone();
                probe.next();
                if probe.next() != Some('<') {
                    let remaining: String = chars.clone().collect();
                    let (consumed, closes) = comsub_heredoc_skip(&remaining);
                    out.push_str(&remaining[..consumed]);
                    for _ in remaining[..consumed].chars() {
                        chars.next();
                    }
                    if closes {
                        break;
                    }
                }
            }
            '(' if case_depth == 0 || nested_case_subst > 0 => {
                depth += 1;
                if nested_case_subst > 0 {
                    nested_case_subst += 1;
                }
            }
            ')' if case_depth == 0 || nested_case_subst > 0 => {
                depth = depth.saturating_sub(1);
                nested_case_subst = nested_case_subst.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
}

fn copy_backtick_raw(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    copy_backtick_body_preserving_syntax(out, chars);
}

fn copy_backtick_body_preserving_syntax(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    copy_backtick_body_preserving_syntax_dq(out, chars, false);
}

/// `dq` mirrors `copy_backtick_body_cursor`'s dq flag: when the backtick
/// sits inside a double-quoted word, GNU has already folded `\"` to a bare
/// `"` while scanning the quotes (subst.c:921-931
/// string_extract_double_quoted stripdq arm; the same rule the cursor
/// variant documents for rubash#745). Outside quotes the body is copied
/// verbatim — `\` is preserved except before a newline it elides.
fn copy_backtick_body_preserving_syntax_dq(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    dq: bool,
) {
    while let Some(ch) = chars.next() {
        if ch == '`' {
            out.push(ch);
            break;
        }
        if ch == '\\' {
            match chars.next() {
                Some('\n') => {}
                Some('\r') if chars.peek().copied() == Some('\n') => {
                    chars.next();
                }
                // DQ fold: the escape was already consumed by the double
                // quote scan, so the body sees a bare `"`. Only `"` is
                // folded — `\$`, `\\`, `\`` reach the same result either
                // way through the backtick decoder, and folding them here
                // would de-escape twice.
                Some('"') if dq => {
                    out.push('"');
                }
                Some(escaped) => {
                    out.push(ch);
                    out.push(escaped);
                }
                None => out.push(ch),
            }
            continue;
        }
        out.push(ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_single_quotes_inside_double_quoted_parameter_word() {
        assert_eq!(remove_shell_quotes("\"${IFS+'}'z}\""), "${IFS+'}'z}");
    }

    #[test]
    fn double_quoted_single_quote_becomes_protected_literal_data() {
        // GNU parse.y skip_double_quoted: a single quote inside double
        // quotes is ordinary data, carried with the same protected marker
        // as an escaped quote so expansion never re-reads it as a
        // single-quote delimiter.
        assert_eq!(
            remove_shell_quotes("\"a:'b' c\""),
            format!(
                "{}{}{}{}{}",
                "a:",
                crate::executor::markers::DATA_SQUOTE_STR,
                "b",
                crate::executor::markers::DATA_SQUOTE_STR,
                " c"
            )
        );
    }
}

// Source-mapped to subst.c::extract_dollar_brace_string: quote removal
// receives explicit outer-quote and POSIX context instead of conflating them.
pub(super) fn copy_braced_parameter_after_dollar(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    posix: bool,
) {
    copy_braced_parameter_inner(out, chars, true, posix);
}

// Unquoted `${...}` units keep their body verbatim (GNU quote removal never
// strips quotes inside a parameter expansion; the expansion stage owns the
// quote state). Whole-word `${...}` tokens already bypass quote removal via
// the lexer's Variable path; this gives embedded occurrences the same shape.
fn copy_braced_parameter_unquoted(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    copy_braced_parameter_inner(out, chars, false, false);
}

/// Copy a `${...}` braced parameter verbatim for the expansion stage.
///
/// Normally `scan_braced_parameter` (dolbrace.rs) determines the span, but it
/// does not recognize `$'...'` ANSI-C quoting inside `${...}`: it treats `'`
/// as a regular single quote, so `\'` inside `$'\x5c\''` corrupts the brace
/// scan and extends the parameter past its real closing `}` (nquote2.sub
/// `${v/x/$'\x5c\''}`).  When the body contains `$'`, fall back to a local
/// scan that handles ANSI-C quoting with the same `\'` escape tracking.
fn copy_braced_parameter_inner(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    outer_double_quote: bool,
    posix: bool,
) {
    // rubash#2772: same extquote-off rewrite as the cursor form (this
    // entry sits just past the `$`; rebuild the unit text to consult it).
    if outer_double_quote && !lex_extquote_enabled() && chars.peek() == Some(&'{') {
        let remaining: String = chars.clone().collect();
        let text = format!("${remaining}");
        if let Some((rewritten, byte_len)) = extquote_off_braced_rewrite(&text, true) {
            out.push_str(&rewritten);
            let consume = text[..byte_len].chars().count().saturating_sub(1);
            for _ in 0..consume {
                chars.next();
            }
            return;
        }
    }
    out.push('$');
    if chars.peek() != Some(&'{') {
        return;
    }
    let remaining: String = chars.clone().collect();
    // If the braced parameter body contains `$'` (ANSI-C quoting),
    // scan_braced_parameter would mishandle it: it treats `'` as a regular
    // single quote, so `\'` inside `$'\x5c\''` corrupts the brace scan and
    // extends the parameter past its real closing `}` (nquote2.sub).  Use a
    // local scan that tracks `\'` escapes inside `$'...'` instead.  Only
    // check within the brace body (up to the first `}` at depth 0) so `$'`
    // in later script text does not trigger the fallback.
    if braced_body_contains_ansi_c(&remaining) {
        copy_braced_parameter_with_ansi_c(out, chars, outer_double_quote, posix);
        return;
    }
    let mut wrapped = String::from("$");
    wrapped.push_str(&remaining);
    let context = BraceContext {
        outer_double_quote,
        posix,
        replacement_context: false,
        initial_state: DolbraceState::Param,
    };
    if let Some(scan) = scan_braced_parameter(&wrapped, context) {
        let consumed = wrapped[..scan.end].chars().count().saturating_sub(1);
        for _ in 0..consumed {
            if let Some(ch) = chars.next() {
                // Verbatim source copy: rubash#3816 owner-tagging (see the
                // cursor form).
                super::ansi::push_tagged_source_char(out, ch);
            }
        }
        return;
    }
    // Fallback: copy character by character, tracking ${...} nesting.
    let Some(open) = chars.next() else {
        return;
    };
    out.push(open);
    let mut depth = 1usize;
    while let Some(ch) = chars.next() {
        super::ansi::push_tagged_source_char(out, ch);
        if ch == '$' && chars.peek() == Some(&'{') {
            chars.next();
            out.push('{');
            depth += 1;
            continue;
        }
        if ch == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                break;
            }
        }
    }
}

/// Check whether the body of a `${...}` braced parameter contains `$'`
/// (ANSI-C quoting) before its real closing `}`.  Only scans up to the
/// first `}` at depth 0 so `$'` in later script text does not trigger the
/// fallback.
fn braced_body_contains_ansi_c(remaining: &str) -> bool {
    let chars: Vec<char> = remaining.chars().collect();
    let mut index = 0usize;
    if chars.first() != Some(&'{') {
        return false;
    }
    index += 1;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '$' && index + 1 < chars.len() && chars[index + 1] == '\'' && !single && !double {
            return true;
        }
        if ch == '\\' && !single && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if ch == '$' && index + 1 < chars.len() && chars[index + 1] == '{' && !single && !double {
            depth += 1;
            index += 2;
            continue;
        }
        if ch == '}' && !single && !double {
            depth -= 1;
            if depth == 0 {
                return false;
            }
            index += 1;
            continue;
        }
        index += 1;
    }
    false
}

/// Local `${...}` scanner that handles `$'...'` ANSI-C quoting inside the
/// body.  Tracks `\'` escapes so the closing `'` of the ANSI-C string is not
/// mistaken for a single-quote toggle, and the real closing `}` of the
/// braced parameter is found (nquote2.sub).
fn copy_braced_parameter_with_ansi_c(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    _outer_double_quote: bool,
    _posix: bool,
) {
    let Some(open) = chars.next() else {
        return;
    };
    out.push(open); // '{'
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while let Some(ch) = chars.next() {
        // Verbatim source copy: rubash#3816 owner-tagging (see the cursor
        // form).
        super::ansi::push_tagged_source_char(out, ch);
        // $'...' ANSI-C quoting: consume to the closing ' (handling \' escapes)
        if ch == '$' && chars.peek() == Some(&'\'') && !single && !double {
            chars.next();
            out.push('\'');
            let mut escaped = false;
            for quoted_ch in chars.by_ref() {
                super::ansi::push_tagged_source_char(out, quoted_ch);
                if escaped {
                    escaped = false;
                    continue;
                }
                if quoted_ch == '\\' {
                    escaped = true;
                    continue;
                }
                if quoted_ch == '\'' {
                    break;
                }
            }
            continue;
        }
        // Backslash escaping (not in single quotes)
        if ch == '\\' && !single {
            if let Some(escaped) = chars.next() {
                super::ansi::push_tagged_source_char(out, escaped);
            }
            continue;
        }
        // Single quote handling
        if ch == '\'' && !double {
            single = !single;
            continue;
        }
        // Double quote handling
        if ch == '"' && !single {
            double = !double;
            continue;
        }
        // Nested ${...}
        if ch == '$' && chars.peek() == Some(&'{') && !single && !double {
            chars.next();
            out.push('{');
            depth += 1;
            continue;
        }
        // Closing brace
        if ch == '}' && !single && !double {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod probe_tests {
    #[test]
    fn probe_escaped_quote_value() {
        let _out = super::remove_shell_quotes("a[\\\" \\\"]=15");
    }
}

/// True when `raw` contains a glob metacharacter (`*`, `?`, `[`, `]`)
/// OUTSIDE every quoted region and outside `${...}` / `$(...)` / backtick
/// units. Such a word is provably not fully quoted and must keep pathname
/// expansion eligible: `"$DIR"/*"${empty}"` has the bare `*` between the
/// quoted segments (rubash#316 residue; GNU subst.c expand_word_internal
/// globs by per-character quote flags, never by first/last characters).
///
/// Conservative by construction: anything inside `${...}` bodies is
/// operator/pattern text of the expansion itself (`${x#*}`'s `*` is not a
/// pathname glob), and the body end is found by brace nesting alone — when
/// that scan runs off the end the remainder is treated as body text, so
/// the worst case keeps the previous (sentinel) behavior rather than
/// changing it. `$(...)` output and backtick output are never re-globbed
/// by the parent word either, so their bodies are opaque here too.
pub(crate) fn raw_word_has_unquoted_glob_char(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '\\' => index += 2,
            '\'' => {
                let mut scan = index + 1;
                while scan < chars.len() && chars[scan] != '\'' {
                    scan += 1;
                }
                index = scan + 1;
            }
            '"' => {
                let mut scan = index + 1;
                while scan < chars.len() {
                    match chars[scan] {
                        '\\' => scan += 2,
                        '$' if matches!(chars.get(scan + 1), Some('(')) => {
                            scan = skip_glob_opaque_unit(&chars, scan + 2, ')');
                        }
                        '$' if matches!(chars.get(scan + 1), Some('{')) => {
                            scan = skip_glob_braced_body(&chars, scan);
                        }
                        '`' => {
                            scan = skip_glob_opaque_unit(&chars, scan + 1, '`');
                        }
                        '"' => break,
                        _ => scan += 1,
                    }
                }
                index = scan + 1;
            }
            '$' if matches!(chars.get(index + 1), Some('$')) => {
                index += 2;
            }
            '$' if matches!(chars.get(index + 1), Some('\'')) => {
                // ANSI-C `$'...'`: escape-aware, no glob semantics.
                let mut scan = index + 2;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '\'' {
                        break;
                    }
                    scan += 1;
                }
                index = scan + 1;
            }
            '$' if matches!(chars.get(index + 1), Some('(')) => {
                index = skip_glob_opaque_unit(&chars, index + 2, ')');
            }
            '$' if matches!(chars.get(index + 1), Some('{')) => {
                index = skip_glob_braced_body(&chars, index);
            }
            '`' => {
                index = skip_glob_opaque_unit(&chars, index + 1, '`');
            }
            '*' | '?' | '[' | ']' => return true,
            _ => index += 1,
        }
    }
    false
}

/// Skip a `$(...)` or backtick unit starting at `open` (just past the
/// opener); returns the index just past its closer, or the slice end when
/// the unit never closes (conservative: treat the rest as opaque).
fn skip_glob_opaque_unit(chars: &[char], open: usize, closer: char) -> usize {
    let mut index = open;
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
            }
            '"' => {
                index += 1;
                while index < chars.len() {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '"' {
                        break;
                    }
                    index += 1;
                }
            }
            '$' if matches!(chars.get(index + 1), Some('(')) => {
                depth += 1;
                index += 2;
            }
            c if c == closer => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    chars.len()
}

/// Skip a `${...}` unit starting at the `$` (`open`): brace bodies are
/// opaque (operator patterns, not pathname globs). The body end is found
/// by `${`/`}` nesting alone; when it never closes, the remainder counts
/// as body (conservative).
fn skip_glob_braced_body(chars: &[char], open: usize) -> usize {
    let mut index = open + 2;
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '$' if matches!(chars.get(index + 1), Some('{')) => {
                depth += 1;
                index += 2;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    chars.len()
}
