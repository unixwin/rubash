mod pathname;
mod quote_and_null;
pub(in crate::executor) use pathname::*;
pub(in crate::executor) use quote_and_null::*;

use super::*;

/// Word-shape classification for the rubash#1568 mixed assignment
/// statement, from one walk over cmd.words: every word is an
/// assignment word (plain via split_assignment_word, or an
/// array-element word via the parser's records / cooked-text rule),
/// and whether the words include an element word and a plain word.
/// A node with any non-assignment word is a command, not a statement.
struct MixedStatementShape {
    all_assignment_words: bool,
    has_element: bool,
    has_plain: bool,
}

fn mixed_statement_shape(cmd: &CommandNode) -> MixedStatementShape {
    let mut shape = MixedStatementShape {
        all_assignment_words: !cmd.words.is_empty(),
        has_element: false,
        has_plain: false,
    };
    for index in 0..cmd.words.len() {
        if command_word_is_array_element_assignment(cmd, index) {
            shape.has_element = true;
        } else if split_assignment_word(&cmd.words[index]).is_some() {
            shape.has_plain = true;
        } else {
            shape.all_assignment_words = false;
            return shape;
        }
    }
    shape
}

/// rubash#1568 admission for the mixed assignment statement: every
/// word is an assignment word and at least one word is an element
/// word. Plain-only statements are peeled into cmd.assignments by the
/// parser and never reach here. This is the PIPELINE-stage admission
/// (pipeline_exec.rs): an all-assignment stage — element-only
/// included — is a statement in the element's subshell (GNU
/// execute_simple_command's WORDS==0 arm in the forked child), so it
/// takes the compound route for isolation.
pub(in crate::executor) fn mixed_assignment_statement_admission(cmd: &CommandNode) -> bool {
    let shape = mixed_statement_shape(cmd);
    shape.all_assignment_words && shape.has_element
}

/// Top-level admission for execute_mixed_assignment_statement: the
/// mixed arm exists for nodes the pre-existing dispatch cannot
/// execute — an element word followed by a plain assignment word
/// (stranded in cmd.words by the parser's plain-run peel), or a
/// peeled plain run (cmd.assignments) in front of element words.
/// An element-only node with no peeled run is the plain
/// assignment-only statement execute_array_element_assignment has
/// always owned (single- and multi-word alike — the mixed arm only
/// delegated each word to it through a full CommandNode clone), so
/// the mixed arm declines it and the native arm runs without the
/// per-statement clone. (Perf round 2026-10-28: the clone admission
/// cost +26–31% on element-write loops — assoc_fill_100k,
/// array_fill_30000, array_fill_4000 — against the 2026-10-25
/// baseline; classification and bind order for every node the mixed
/// arm still takes are unchanged.)
pub(super) fn mixed_arm_admission(cmd: &CommandNode) -> bool {
    let shape = mixed_statement_shape(cmd);
    shape.all_assignment_words
        && shape.has_element
        && (shape.has_plain || !cmd.assignments.is_empty())
}

/// rubash#4684: Under the owner-ruled rubash#2919 Windows-path contract,
/// `src/lexer/quotes.rs` keeps an unquoted `\` before `[A-Za-z0-9._]` as
/// `DATA_BACKSLASH` so unquoted Windows paths (`C:\Users`, `\\server\share`,
/// `..\..\foo`, `.venv\Scripts\activate`) survive verbatim. In command-name
/// position, however, POSIX/modernish's alias-bypass idiom writes a single
/// leading unquoted backslash before a plain command word (`\exit`, `\command`,
/// `\.`). Strip that leading `DATA_BACKSLASH` when the raw command word starts
/// with a single unquoted `\` followed by a `#2919` path-segment byte and has
/// no further path separators (`\` or `/`), so:
/// - `\exit`, `\command`, `\.`, `\ex"it"` resolve to `exit`, `command`, `.`, `exit`;
/// - quoted controls (`'\exit'`, `"\ex"it`, `\\exit`) keep their literal `\`;
/// - `#2919` Windows paths (`C:\...`, `\\srv\share`, `.\foo`, `..\foo`,
///   `.venv\Scripts\activate`, `\Windows\System32\cmd.exe`) stay untouched;
/// - `word_metadata[0].raw` stays `\exit`, so the alias-expansion gate
///   (`raw_word_suppresses_alias_expansion` in `arithmetic_aliases.rs`,
///   combining `raw_word_is_quoted` with a leading unquoted `\` check)
///   suppresses alias expansion on both the streamed and direct-AST paths
///   (matching POSIX/GNU).
pub(in crate::executor) fn strip_unquoted_command_word_escape<'a>(
    word: &'a str,
    raw: Option<&str>,
) -> &'a str {
    let Some(raw) = raw else {
        return word;
    };
    let bytes = raw.as_bytes();
    if bytes.len() >= 2
        && bytes[0] == b'\\'
        && matches!(
            bytes[1],
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'_'
        )
        && !raw[1..].contains('\\')
        && !raw[1..].contains('/')
    {
        if let Some(stripped) = word.strip_prefix(crate::executor::markers::DATA_BACKSLASH) {
            return stripped;
        }
    }
    word
}

/// True when the command head is a literal, unquoted declaration builtin
/// (`export`, `readonly`, `declare`, `typeset`, `local`).
///
/// Matches GNU bash's parse-time `W_ASSIGNMENT` rule: quoting or escaping any
/// character of the command word (`\declare`, `\typeset`, `\local`, `"export"`,
/// `'declare'`) prevents declaration-builtin operand-assignment recognition,
/// so its operands undergo normal word splitting and `"$@"` expansion rather
/// than `W_ASSIGNMENT` / `PF_ASSIGNRHS` semantics (rubash#4831).
pub(in crate::executor) fn is_unquoted_declaration_builtin(cmd: &CommandNode) -> bool {
    let head = cmd
        .word_metadata
        .first()
        .map(|m| m.raw.as_str())
        .or_else(|| cmd.words.first().map(String::as_str));
    matches!(
        head,
        Some("export" | "readonly" | "declare" | "typeset" | "local")
    )
}

pub(super) fn assignment_builtin_receives_assignment_word(
    cmd: &CommandNode,
    index: usize,
    word: &str,
) -> bool {
    // execute_cmd.c:4284 fix_assignment_words sets W_NOSPLIT and
    // W_NOGLOB on assignment operands, including subscripted names.
    // The words of an assignment statement (`a[0]=x b=$y`) carry the same
    // flags from the parser (parse.y:5786).
    index != 0
        && (is_unquoted_declaration_builtin(cmd) || in_leading_assignment_run(cmd, index))
        && (split_assignment_word(word).is_some()
            || cmd
                .word_metadata
                .get(index)
                .is_some_and(|metadata| Executor::raw_word_is_assignment(&metadata.raw)))
}

/// True when the word at `index` belongs to a run of assignment words that
/// starts with an element assignment. The parser moves a leading run of plain
/// assignments out of the words, so only such a run is left in them.
pub(super) fn in_leading_assignment_run(cmd: &CommandNode, index: usize) -> bool {
    command_word_is_array_element_assignment(cmd, 0)
        && (1..=index).all(|position| {
            cmd.word_metadata
                .iter()
                .find(|metadata| metadata.word_index == position)
                .is_some_and(|metadata| Executor::raw_word_is_assignment(&metadata.raw))
        })
}

/// Operand names this command is about to declare as associative arrays
/// (rubash#3500): a `declare -A` / `typeset -A` / `local -A` operand's
/// compound value expands during command word expansion — before the
/// builtin runs and marks ASSOC_VARS — so the expansion-time assoc check
/// would otherwise see a fresh name as indexed. `expand_command_words`
/// installs the returned names as the declare-assoc hint for the
/// command's word expansion. Only the ordered flag scan is modelled
/// (flags before the first operand; `-A` after an operand is not picked
/// up — GNU declare.def's getopt order — and `-f`/`-F`/`-p` end the scan
/// since their operands are not assignments). `command`/`builtin`
/// wrappers around a declaration builtin are recognised; anything else
/// yields no names.
pub(super) fn declare_assoc_operand_names(cmd: &CommandNode) -> Vec<String> {
    let words = &cmd.words;
    let first = words.first().map(|w| {
        strip_unquoted_command_word_escape(
            w.as_str(),
            cmd.word_metadata.first().map(|m| m.raw.as_str()),
        )
    });
    let mut index = match first {
        Some("declare" | "typeset" | "local") => 1,
        Some("command" | "builtin")
            if matches!(
                words.get(1).map(String::as_str),
                Some("declare" | "typeset" | "local")
            ) =>
        {
            2
        }
        _ => return Vec::new(),
    };
    let mut assoc = false;
    let mut flags_done = false;
    let mut names = Vec::new();
    while index < words.len() {
        let word = &words[index];
        index += 1;
        if !flags_done {
            if word == "--" {
                flags_done = true;
                continue;
            }
            if word.len() > 1 && (word.starts_with('-') || word.starts_with('+')) {
                let negated = word.starts_with('+');
                let mut stop = false;
                for flag in word[1..].chars() {
                    match flag {
                        'A' => assoc = !negated,
                        'a' => assoc = false,
                        'f' | 'F' | 'p' => {
                            stop = true;
                            break;
                        }
                        _ => {}
                    }
                }
                if stop {
                    break;
                }
                continue;
            }
            flags_done = true;
        }
        if assoc {
            if let Some((name, _)) = split_assignment_word(word) {
                let base = name.strip_suffix('+').unwrap_or(name);
                let base = base.split('[').next().unwrap_or(base);
                if is_shell_name(base) {
                    names.push(base.to_string());
                }
            }
        }
    }
    names
}

/// Quote state carried across the literal fragments of
/// `expand_simple_substitution_fragments` (rubash#354 fragment-splice
/// class). `None` is unquoted word text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LiteralFragmentQuoteState {
    None,
    Single,
    Double,
}

/// Advance the literal-fragment quote state over a fragment's RAW text.
/// The fragment admission (expand_simple_substitution_fragments) already
/// rejected every `$`, backtick and brace, so only `'`/`"`/`\` carry quote
/// meaning here — the same per-character rules as GNU read_token_word
/// (parse.y:5366-5398): `\` outside single quotes escapes the next
/// character, `'` toggles single when not double-quoted, `"` toggles double
/// when not single-quoted.
pub(super) fn advance_literal_fragment_quote_state(
    state: LiteralFragmentQuoteState,
    text: &str,
) -> LiteralFragmentQuoteState {
    let mut state = state;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match (state, ch) {
            (LiteralFragmentQuoteState::Single, '\'') => state = LiteralFragmentQuoteState::None,
            (LiteralFragmentQuoteState::Single, _) => {}
            (_, '\\') => {
                let _ = chars.next();
            }
            (LiteralFragmentQuoteState::Double, '"') => state = LiteralFragmentQuoteState::None,
            (LiteralFragmentQuoteState::Double, _) => {}
            (LiteralFragmentQuoteState::None, '\'') => state = LiteralFragmentQuoteState::Single,
            (LiteralFragmentQuoteState::None, '"') => state = LiteralFragmentQuoteState::Double,
            (LiteralFragmentQuoteState::None, _) => {}
        }
    }
    state
}

/// GNU parse.y marks a `name=(...)` / `name[sub]=(...)` operand to a
/// declaration builtin W_COMPASSIGN: expand_word_internal hands the list to
/// expand_compound_array_assignment (arrayfunc.c:557), which pathname-expands
/// each ELEMENT word, instead of globbing the whole operand. Without this
/// `declare -a e[10]=(zzz-*)` under failglob would report
/// `no match: e[10]=(zzz-*)` — the operand text — instead of the failing
/// element pattern `no match: zzz-*` (niubash #121).
pub(super) fn compound_assignment_operand_word(
    cmd: &CommandNode,
    index: usize,
    word: &str,
) -> bool {
    if index == 0 || !word.contains(COMPOUND_ASSIGNMENT_MARKER) {
        return false;
    }
    is_unquoted_declaration_builtin(cmd)
}

pub(super) fn raw_word_contains_process_substitution(raw: Option<&str>) -> bool {
    // Sole implementation: the parser's quote-aware DFA (subst.c:11349-
    // 11378 `expand_word_internal` cases '<' and '>'). This Option adapter
    // and the external_setup call sites used to carry verbatim copies of
    // the same scan; all of them now delegate to the one implementation so
    // the answers can never drift apart.
    raw.is_some_and(crate::parser::raw_word_has_unquoted_process_substitution)
}

pub(super) fn expanded_word_has_process_substitution(word: &str) -> bool {
    !WordMetadata::new(0, word.to_string(), word.to_string())
        .process_substitutions
        .is_empty()
}

/// One brace-expansion product for command-word assembly: its text
/// (after the quote-removal strip expand_braces_with_optional_raw
/// applies) plus whether an empty text is nevertheless a real word.
pub(in crate::executor) struct BraceExpansionWord {
    pub text: String,
    pub raw: Option<String>,
    /// True when `text` is empty but the word exists: quote removal
    /// reduced a non-empty product to nothing (a quoted member such as
    /// `''`), or the brace layer flagged the product as a character
    /// sequence's backslash element (BraceProduct::sequence_null).
    /// GNU keeps such quoted nulls as fields; only bare alternative
    /// nulls (`{a,}`) are discarded as unquoted null results
    /// (rubash#337).
    pub quoted_null: bool,
    /// rubash#3969: the expansion-layer failure GNU's re-scan of this
    /// product reaches — expand_word_internal's `` ` `` case
    /// (subst.c:11568-11593) string_extracts a raw backquote to its
    /// closing backquote and reports
    /// `bad substitution: no closing "`" in …` when none exists,
    /// abandoning the whole word list (subst.c:13093-13110
    /// exp_jump_to_top_level(DISCARD)). The value is the diagnostic
    /// tail — the product's RAW text from the backquote byte to the
    /// end of the word (string+t_index), quotes and escapes intact —
    /// so it is computed before the quote-removal strip; a backquote
    /// that closes (`{a..A}`cmd``) or that is the word's last
    /// character (the lone `` ` `` product, kept literal by
    /// subst.c:11574-11576) yields no verdict. See
    /// crate::expand::braces::unclosed_backquote_index.
    pub unclosed_backquote_tail: Option<String>,
}

/// rubash#3969: for a `name=(` ... `)` / `name+=(` ... `)` word (the
/// declare-family compound-assignment shape) GNU never hands the parens
/// to brace_expand — the parser strips them as compound delimiters and
/// expand_words_no_vars expands the BODY words (arrayfunc.c:581-605), so
/// expand_word_internal's `` ` `` diagnostic (subst.c:11587
/// `string+t_index`) stops at the end of the body product, not the glued
/// `)`: `declare -a i=(p{a..A}q)` reports `` `q ``, not `` `q) ``. When
/// the product is not `name=(` … `)` whole — `h=(a)y`, or `x=h=(` —
/// the parens are word text and the tail runs to the real end
/// (`declare -a h=({a..A}x)y` reports `` `x)y ``). Only the diagnostic
/// text changes; the verdict is identical either way.
fn compound_paren_diagnostic_tail(text: &str, index: usize) -> &str {
    let bytes = text.as_bytes();
    let Some(open) = bytes.iter().position(|&b| b == b'(') else {
        return &text[index..];
    };
    if open == 0 || bytes[open - 1] != b'=' || index <= open || !text.ends_with(')') {
        return &text[index..];
    }
    // A compound `(` follows `name=` or `name+=`; the text before `=`
    // must be a shell identifier (optionally `+`-suffixed). `x=h=(`
    // leaves the `(` as ordinary word text.
    let name = text[..open - 1]
        .strip_suffix('+')
        .unwrap_or(&text[..open - 1]);
    let is_name = !name.is_empty()
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !is_name {
        return &text[index..];
    }
    &text[index..text.len() - 1]
}

fn tag_brace_products(
    products: Vec<crate::expand::braces::BraceProduct>,
    strip: bool,
) -> Vec<BraceExpansionWord> {
    products
        .into_iter()
        .map(|product| {
            // Judge the verdict on the product's raw text: GNU scans
            // the pre-dequote word, so `'x'`/`"`/`\) bytes are still
            // present (a quote inside the extraction is ordinary data;
            // `\' is an escaped char that cannot close). Quote removal
            // below would erase exactly the structure the scan reads.
            let unclosed_backquote_tail =
                crate::expand::braces::unclosed_backquote_index(&product.text)
                    .map(|index| compound_paren_diagnostic_tail(&product.text, index).to_string());
            let text = if strip {
                crate::lexer::remove_shell_quotes(&product.text)
            } else {
                product.text.clone()
            };
            let quoted_null =
                text.is_empty() && (!product.text.is_empty() || product.sequence_null);
            let raw = strip.then_some(product.text);
            BraceExpansionWord {
                text,
                raw,
                quoted_null,
                unclosed_backquote_tail,
            }
        })
        .collect()
}

fn untagged_brace_word(text: String) -> BraceExpansionWord {
    BraceExpansionWord {
        text,
        raw: None,
        quoted_null: false,
        unclosed_backquote_tail: None,
    }
}

pub(in crate::executor) fn expand_braces_with_optional_raw(
    word: &str,
    raw: Option<&str>,
) -> Vec<String> {
    expand_braces_with_optional_raw_tagged(word, raw)
        .into_iter()
        .map(|product| product.text)
        .collect()
}

pub(in crate::executor) fn expand_braces_with_optional_raw_tagged(
    word: &str,
    raw: Option<&str>,
) -> Vec<BraceExpansionWord> {
    if let Some(raw) = raw {
        if raw != word {
            let braced = crate::expand::braces::expand_braces_tagged(raw);
            // GNU braces.c brace_expand is a textual rewrite of the word;
            // when it returns the raw word byte-identical there IS no
            // expansion product, so the pass must be transparent: the word
            // continues into expand_word_internal (subst.c:11229) in its
            // original cooked form, quotes and parser markers intact.
            // Quote removal (subst.c:4807 dequote_string) is a late step
            // of that pass, never a pre-pass — flattening the raw text
            // here destroys the W_QUOTED structure that
            // expand_compound_array_assignment (arrayfunc.c:557) reads
            // from the raw body, so `a=('{}' "a $v")` field-split the
            // quoted element (rubash#1504). A quoted or invalid brace
            // group (`'{}'`, `{y}`) makes brace expansion a no-op exactly
            // like an escaped one; only real expansion products (len > 1,
            // or a rewritten single word) take the strip below.
            if braced.len() == 1 && braced[0].text == raw {
                return vec![untagged_brace_word(word.to_string())];
            }
            if braced.len() > 1 || word_contains_brace_group(raw) {
                // The raw-based expansion kept backslash escapes that the
                // lexer would otherwise strip. Strip them so escaped chars
                // render literally, matching GNU bash, while real brace
                // expansion still yields multiple words.
                return tag_brace_products(braced, true);
            }
            // When raw has escaped braces that prevent expansion,
            // but word has lost the escapes and would expand, preserve the
            // raw result to avoid incorrect brace expansion.
            if crate::expand::braces::has_brace_expansion(word) {
                return vec![untagged_brace_word(word.to_string())];
            }
        }
    }

    let braced = crate::expand::braces::expand_braces_tagged(word);
    // GNU bash runs brace expansion on the raw word (backslash escapes
    // intact) and applies quote removal to each result word afterwards
    // (subst.c brace expansion runs before the quote-removal pass on the
    // expanded word list). BraceExpand tokens skip lexer-level quote
    // removal, so strip the escapes here: {a,b\,c} must yield b,c and
    // \{a,b} must yield {a,b} once no expansion is possible.
    if braced.len() > 1 {
        tag_brace_products(braced, true)
    } else if word_contains_brace_group(word) {
        // A brace group can be syntactically present without producing
        // multiple words; quote removal still applies to its escaped text.
        tag_brace_products(braced, true)
    } else {
        tag_brace_products(braced, false)
    }
}

pub(super) fn word_contains_brace_group(word: &str) -> bool {
    // GNU braces.c brace_expand: braces inside a `${...}`/`$(...)` body are
    // expansion syntax, not brace-expansion candidates -- `a${u-{x,y}}z`
    // renders literally and `declare a=("${x[@]}" "y")` must not be dequoted
    // by the raw re-expansion path. Skip each `$`-opened body through its
    // matching close, tracking nested opens.
    //
    // Braces inside quotes are literal text, never a brace group:
    // brace_gobbler (braces.c) walks the word with quoting state and
    // find_first_valid_brace only accepts an UNQUOTED `{`. A quote-blind
    // scan made `a=('{}' "a $v")` look brace-bearing, so the raw
    // re-expansion path quote-removed the whole operand before parameter
    // expansion and the quoted element field-split (rubash#1504; same
    // false-positive class as the DATA_DOLLAR body case, rubash#416).
    // Single-quoted spans are fully literal; inside double quotes braces
    // are literal too, while `$`-opened bodies stay skipped as above.
    //
    // Fast reject (rubash#437): a brace group needs a literal `{`; without
    // one there is nothing to find and the Vec<char> collection is wasted.
    // (DATA_DOLLAR is multi-byte UTF-8, its bytes >= 0x80, so the byte test
    // cannot produce a false negative for it either.)
    if !word.as_bytes().contains(&b'{') {
        return false;
    }
    let chars: Vec<char> = word.chars().collect();
    let mut escaped = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut open = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '\'' && !in_double {
            in_single = true;
        } else if ch == '"' {
            in_double = !in_double;
        } else if (ch == '$' || ch == crate::executor::markers::DATA_DOLLAR)
            && matches!(chars.get(index + 1), Some(&next) if next == '{' || next == '(')
        {
            let open_ch = chars[index + 1];
            let close_ch = if open_ch == '{' { '}' } else { ')' };
            let mut depth = 1usize;
            let mut inner = index + 2;
            let mut inner_escaped = false;
            while inner < chars.len() && depth > 0 {
                let inner_ch = chars[inner];
                if inner_escaped {
                    inner_escaped = false;
                } else if inner_ch == '\\' {
                    inner_escaped = true;
                } else if inner_ch == open_ch {
                    depth += 1;
                } else if inner_ch == close_ch {
                    depth -= 1;
                }
                inner += 1;
            }
            index = inner;
            continue;
        } else if !in_double && ch == '{' {
            open = true;
        } else if !in_double && ch == '}' && open {
            return true;
        }
        index += 1;
    }
    false
}
