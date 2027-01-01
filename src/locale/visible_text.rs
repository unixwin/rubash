//! Boundary decoder turning shell-transport carriers into visible text.

/// Decode rubash's internal transport text into user-visible text.
///
/// Rubash ports GNU's `CTLESC`/`CTLNUL` mechanism (parse.y:5694-5706
/// `got_escaped_character`, subst.c:4692 `dequote_escapes`,
/// subst.c:4807 `dequote_string`) as in-band carrier code points between
/// the lexer, parser, and executor. Hosts that read token `value`/`raw`
/// fields or word text before execution see those carriers; this function
/// is the single boundary decoder that removes them and restores the
/// source characters they protect.
///
/// This is the Phase 0 decode-at-boundary API of the host-semantic-layer
/// elimination plan: `--dump-strings`/`--dump-po-strings` (GNU
/// locale.c:550 `dump_translatable_strings`, shell.c:507-509) and host AST
/// consumers must use it instead of hand-stripping individual markers.
///
/// Carrier table (decode is a single left-to-right pass):
///
/// | Transport | Meaning | Emits |
/// |---|---|---|
/// | `\x11` + c | CTLESC port: quoted glob char (`*?[@+!`) | `c` |
/// | `\x03` | DEFERRED_COMPOUND_BODY protocol byte | nothing |
/// | `\x13` | PARAM_NAME_END_MARKER (name boundary after quote removal) | nothing |
/// | `\x14` | data backslash | `\` |
/// | `\x16` | protected escaped single quote | `'` |
/// | `\x17` | data single quote | `'` |
/// | `\x18` | data double quote | `"` |
/// | `\x1a` | data backtick | `` ` `` |
/// | `\x1b`/`\x1c`/`\x1d` | word-level prefix markers (quoted tilde, IFS glue, storage/comsub tag) | nothing |
/// | `\x1f` | data dollar | `$` |
/// | `U+E002` | QUOTED_NULL_MARKER (empty quoted field) | nothing |
/// | `U+E010`/`U+E011` | ANSI-C `$'...'` decoded `'`/`"` data | `'`/`"` |
/// | `U+E000` + `U+E0xx` | raw-byte marker pair | byte `xx` as char |
/// | `U+E400` + `c` | literal-char escape (markers::push_literal_char) | `c` |
/// | `U+E301`..=`U+E308` | assignment DATA_* sentinels (quote/backtick/backslash data) | the data char |
/// | `U+E309` | COMPOUND_EXPANSION_WS_TAG (field-splitting glue) | nothing |
/// | `U+E31A` | COMPOUND_ASSIGNMENT_MARKER (compound assignment tag;
/// whitelisted carrier — the interactive line-editing boundary delivers
/// it inside pre-execution AST words, #802) | nothing |
/// | `U+E31B` | QUOTED_EXPANSION_SITE (quoted expansion-site verdict;
/// a bare occurrence is protocol — the walkers consume it on sight, and
/// the only text that still carries it at a decode boundary is a
/// diagnostic word recorded pre-walk, rubash#3433 — while an E400-escaped
/// occurrence is user data, restored by the E400 arm below) | nothing |
/// | `__RUBASH_CA1__`/`__RUBASH_HD1__`/`__RUBASH_CSB1_` | the retired
/// (pre-#1634) ASCII compound-assignment prefix, QUOTED_HEREDOC_MARKER
/// and the retired (pre-#840) ASCII comsub payload prefix — the live
/// introducers are the U+E31A and U+E319 sentinels | passes through
/// verbatim — plain typeable ASCII with no entry-side encoding; HD1's
/// live tag is consumed at its execution boundary before anything is
/// displayed, and CA1/CSB1 have no live producer at all, so an
/// occurrence here is user data (#824, #840, #1634) |
/// | `U+E100`..=`U+E1FF` | conditional-pattern byte-chars | byte `(cp - E100)` as char |
///
/// Ordering follows the storage-boundary contract documented in
/// assignment_expansion.rs: carriers are restored while raw-byte marker
/// pairs are still tagged, then pairs decode to bytes — decoded output is
/// appended directly and never rescanned, so a pair carrying byte 0x11
/// cannot be mistaken for CTLESC.
///
/// The DATA_* sentinels live in the registry block U+E301..=U+E30C —
/// they were moved out of U+E101..=U+E10C, which sits inside the
/// BYTE_CHAR_BASE byte-char range (U+E100..=U+E1FF) and collided with
/// pattern byte-chars 0x01-0x0C (same bug class as the retired E10A
/// FAILED_SUBSCRIPT_SENTINEL split).
pub fn decode_to_visible_text(text: &str) -> String {
    decode_visible(text, true)
}

/// GNU setattr.def:528 show_var_attributes quotes a stored value cell.
/// Pattern matching's byte characters never enter that cell. A literal
/// U+E1xx (e.g. from consecutive octal escapes) is data here.
pub(crate) fn decode_listing_value(text: &str) -> String {
    decode_visible(text, false)
}

fn decode_visible(text: &str, decode_pattern_bytes: bool) -> String {
    use crate::executor::conditional::pattern::BYTE_CHAR_BASE;
    use crate::executor::embedded_mutations::{COMPOUND_EXPANSION_WS_TAG, QUOTED_NULL_MARKER};
    use crate::executor::substitution_metadata::{
        RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
    };
    use crate::executor::types::DEFERRED_COMPOUND_BODY;
    use crate::lexer::{ANSI_C_DQUOTE_MARKER, ANSI_C_QUOTE_MARKER, PARAM_NAME_END_MARKER};

    const CTLESC: char = crate::executor::markers::CTLESC;
    // DATA_* sentinels owned by assignment_expansion.rs (declared as
    // fn-local consts there): data quote/backtick/backslash carriers.
    const DATA_SINGLE_QUOTE: char = crate::executor::markers::ASSIGN_DATA_SQUOTE;
    const DATA_DOUBLE_QUOTE: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
    const DATA_BACKTICK: char = crate::executor::markers::ASSIGN_DATA_BACKTICK;
    const DATA_ESCAPED_DQUOTE: char = crate::executor::markers::ASSIGN_ESCAPED_DQUOTE;
    const DATA_ESCAPED_SQUOTE: char = crate::executor::markers::ASSIGN_ESCAPED_SQUOTE;
    const DATA_ESCAPED_BACKSLASH: char = crate::executor::markers::ASSIGN_ESCAPED_BACKSLASH;
    const HOISTED_SINGLE_QUOTE: char = crate::executor::markers::ASSIGN_HOISTED_SQUOTE;
    const HOISTED_BACKSLASH: char = crate::executor::markers::ASSIGN_HOISTED_BACKSLASH;

    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        // #802 entry-inventory whitelist: the compound assignment carrier
        // is a legal resident of transport text on the interactive
        // line-editing boundary. The parser pushes it into
        // compound-assignment words (parser/token_actions.rs) and the
        // assignment boundary consumes it before a value is stored
        // (assignment_dispatch.rs / command_words.rs / execution_misc.rs
        // strip it on every post-expansion display path), but hosts
        // inspect AST words BETWEEN parse and execution — the interactive
        // REPL decodes each command word for its easter-egg routing and
        // this-shell dispatch (niubash shell.rs decoded_words). That text
        // legitimately still carries the marker, so the decoder consumes
        // it instead of rejecting it. Since the #1634 protocol revision
        // the carrier is the single registry-zone char U+E31A (the former
        // ASCII spelling `__RUBASH_CA1__` was typeable user text and is
        // now plain data here, like every other retired named-string
        // carrier — #824, #840); the drop arm sits in the match below.
        match ch {
            CTLESC => {
                if let Some(data) = chars.next() {
                    out.push(data);
                }
            }
            crate::executor::markers::LITERAL_CHAR_ESCAPE => {
                // E400 + c is the literal-char escape used for user data
                // that would otherwise alias a registry marker
                // (markers::push_literal_char): emit the char alone.
                out.push(chars.next().unwrap_or(ch));
            }
            c if c as u32 == RAW_BYTE_MARKER_ESCAPE => match chars.clone().next() {
                Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                    chars.next();
                    out.push(c);
                }
                Some(next)
                    if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
                {
                    chars.next();
                    if let Some(decoded) = char::from_u32(next as u32 - RAW_BYTE_MARKER_FIRST) {
                        out.push(decoded);
                    }
                }
                // E000 + <non-payload char> is user data, not a marker:
                // a literal U+E000 that reached the boundary unescaped
                // (rubash#1060). Emit it; `next` decodes on its own.
                Some(_) => out.push(c),
                None => out.push(c),
            },
            DEFERRED_COMPOUND_BODY
            | PARAM_NAME_END_MARKER
            | QUOTED_NULL_MARKER
            | crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER_CHAR
            | crate::executor::markers::QUOTED_EXPANSION_SITE
            | COMPOUND_EXPANSION_WS_TAG
            | crate::executor::markers::QUOTED_WORD_PREFIX
            | crate::executor::markers::IFS_GLUE
            | crate::executor::markers::STORAGE_WORD_PREFIX
            | crate::executor::markers::ARRAYREF_FLAG
            | crate::executor::markers::PATSUB_QUOTED_VALUE_START
            | crate::executor::markers::PATSUB_QUOTED_VALUE_END
            | crate::executor::markers::ANSI_C_IFS_GUARD => {}
            c if crate::executor::markers::FAILED_SUBSCRIPT_SENTINEL.contains(c) => {}
            crate::executor::markers::PATSUB_QUOTED_AMP => out.push('&'),
            crate::executor::markers::PATSUB_QUOTED_BACKSLASH => out.push('\\'),
            // Guard sentinels are protect-prefixes: GUARD + c marks c as
            // literal data (the original `\` was consumed at encode time).
            crate::executor::markers::PARAM_WORD_BACKSLASH_GUARD
            | crate::executor::markers::ESCAPED_IFS_GUARD
            | crate::executor::markers::PROMPT_ESCAPE_GUARD
            | crate::executor::markers::CASE_PATTERN_BACKSLASH_GUARD => {
                if let Some(data) = chars.next() {
                    out.push(data);
                }
                // else: missing data char - drop the guard (recovery path)
            }
            crate::executor::markers::DATA_BACKSLASH
            | HOISTED_BACKSLASH
            | DATA_ESCAPED_BACKSLASH => out.push('\\'),
            crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
            | crate::executor::markers::DATA_SQUOTE
            | ANSI_C_QUOTE_MARKER
            | DATA_SINGLE_QUOTE
            | DATA_ESCAPED_SQUOTE
            | HOISTED_SINGLE_QUOTE => out.push('\''),
            crate::executor::markers::DATA_DQUOTE
            | ANSI_C_DQUOTE_MARKER
            | DATA_DOUBLE_QUOTE
            | DATA_ESCAPED_DQUOTE => out.push('"'),
            crate::executor::markers::DATA_BACKTICK | DATA_BACKTICK => out.push('`'),
            crate::executor::markers::DATA_DOLLAR => out.push('$'),
            c if decode_pattern_bytes
                && (BYTE_CHAR_BASE..BYTE_CHAR_BASE + 0x100).contains(&(c as u32)) =>
            {
                if let Some(decoded) = char::from_u32(c as u32 - BYTE_CHAR_BASE) {
                    out.push(decoded);
                }
            }
            _ => out.push(ch),
        }
    }
    // #824 entry-inventory audit (the #729 carrier-consumer methodology
    // applied to this decoder's OUTPUT side): a registered marker codepoint
    // in `out` is not evidence of a decode failure, so there are no
    // output-side "leaked" assertions here. Every family has a legitimate
    // user-data path to the output:
    //   - C0 carriers (0x11..=0x1f): the user's own bytes ride raw-byte
    //     marker pairs at every entry (registry `user_reachable` contract)
    //     and the E000+E0xx arm restores them as literal chars —
    //     `x=$'\x11'; set -x; echo "$x"` traces byte 0x11, and GNU 5.3.0
    //     prints it verbatim in the xtrace output too.
    //   - PUA markers (the registry zone): user chars are E400
    //     literal-char-escaped at entry (push_literal_char, rubash#735) and
    //     the E400 arm restores them verbatim — `x=$'\uE314Z'; declare -p x`
    //     must print U+E314 (GNU oracle: `declare -- x="\uE314Z"` raw). A
    //     bare guard sentinel cannot survive the scan (the guard arm above
    //     consumes each guard with its next char), so a guard codepoint in
    //     `out` is restored user data, never a live guard.
    //   - Named ASCII markers: `__RUBASH_HD1__` / `__RUBASH_CSB1_` /
    //     `__RUBASH_CA1__` are simply typeable text with no entry-side
    //     encoding to tell them apart; HD1's live producer is consumed at
    //     the heredoc-body execution boundary, CSB1 is the retired
    //     (pre-#840) payload prefix whose introducer moved to the U+E319
    //     sentinel, and CA1 is the retired (pre-#1634) compound prefix
    //     whose introducer moved to the U+E31A sentinel — so an
    //     occurrence on this boundary is user data by contract — GNU
    //     prints it verbatim, and so do the scan's fallthrough arms.
    // Output-side debug_asserts over these codepoints could therefore only
    // ever fire on well-formed user data — each had a two-to-three-line
    // user-literal repro through `declare -p` or xtrace in a debug build
    // (#824; e.g. `x=a__RUBASH_HD1__b; declare -p x`,
    // `set -x; v=$'\uE314Z'; echo "$v"`). Leak detection stays where
    // protocol and data can be told apart: in the scan arms above (a bare
    // marker is always consumed or decoded in-pass) and at the integration
    // boundary on marker-free inputs (tests/marker_leak_golden.rs).
    out
}
