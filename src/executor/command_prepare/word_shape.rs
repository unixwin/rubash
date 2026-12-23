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
pub(super) fn strip_unquoted_command_word_escape<'a>(word: &'a str, raw: Option<&str>) -> &'a str {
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
    if index == 0 || split_assignment_word(word).is_none() {
        return false;
    }
    is_unquoted_declaration_builtin(cmd)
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
pub(in crate::executor) fn restore_pathname_escape_markers(word: &str) -> String {
    let word = crate::expand::tilde::tilde::strip_assignment_quote_marker(word);
    let word = word
        .split_once('=')
        .and_then(|(name, value)| {
            value
                .strip_prefix(crate::expand::tilde::tilde::QUOTED_ASSIGNMENT_VALUE)
                .map(|value| format!("{name}={value}"))
        })
        .unwrap_or_else(|| word.to_string());
    word.replace(crate::executor::markers::CTLESC, "")
}

pub(in crate::executor) fn raw_word_suppresses_pathname_expansion(
    raw: Option<&str>,
    metadata: Option<&WordMetadata>,
) -> bool {
    // GNU quoting suppresses pathname expansion per CHARACTER, not per
    // word: a word that mixes unquoted pattern syntax with quoted literal
    // text still expands its unquoted parts. An UNQUOTED extglob opener
    // (`@(`, `!(`, `+(`, `*(`, `?(` — read_token_word's PATTERN_CHAR arm,
    // parse.y:5466-5489, consumes the group as pattern text) keeps the
    // whole word a live pattern even when the group's characters are
    // quoted: `@('a b')` matches the file `a b` with the quoted space
    // literal (rubash#350; glob.c udequote_pathname strips the quoting
    // inside the group). The recorded-patterns half stays as the
    // suppression for words whose glob characters were all quoted away.
    raw_word_is_quoted(raw)
        && !raw.is_some_and(raw_has_unquoted_extglob_operator)
        && !raw
            .is_some_and(|raw| raw_has_unquoted_expansion(raw) && !raw_has_quoted_glob_chars(raw))
        && metadata
            .map(|metadata| metadata.pathname_patterns.is_empty())
            .unwrap_or(true)
}

/// Whether `raw` contains an expansion unit — `$name`, `${...}`, `$(...)`,
/// `$((...))`, or a backtick substitution — OUTSIDE every quoted span.
/// Bytes produced by such a unit are glob-active in GNU: subst.c
/// expand_word_internal CTLESC-protects only characters that were quoted,
/// so an unquoted expansion's result merges into the word unprotected and
/// its metacharacters pathname-expand even when another segment of the
/// word is quoted. A word carrying one must therefore not take the
/// whole-word suppression above (rubash#4444: modernish's countfiles does
/// `set -- "${_Msh_cF_dir}"/${_Msh_cF_pat}` — quoted dir, pattern from a
/// variable — and the literal pattern came back unexpanded, so the count
/// stayed 0 and builtin.t 029 reported 'wrong number' against the correct
/// `command set --` result). Expansions inside `"..."` are quoted and do
/// not count; `$'...'` is a literal span, not an expansion; `\$` is a
/// literal dollar.
fn raw_has_unquoted_expansion(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            // Outside single quotes a backslash escapes the next byte, so
            // `\$` is a literal dollar, never an expansion introducer.
            // (Inside double quotes the same skip covers the CBSDQUOTE
            // set; before any other byte the backslash is literal, and
            // skipping its follower cannot hide a `$` or backtick.)
            index += 2;
            continue;
        }
        if in_double {
            // Quoted expansions do not count, but their bodies must be
            // skipped whole so a quote byte inside one cannot desync the
            // span tracking.
            match ch {
                '"' => in_double = false,
                '$' if chars.get(index + 1) == Some(&'{') => {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                    continue;
                }
                '$' if chars.get(index + 1) == Some(&'(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                '`' => {
                    index = skip_raw_backtick(&chars, index + 1);
                    continue;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => return true,
            '$' => match chars.get(index + 1) {
                Some('\'') => {
                    index = skip_raw_ansi_c_span(&chars, index + 2);
                    continue;
                }
                Some('"') => {
                    // $"..." locale string: a quoted span.
                    in_double = true;
                    index += 2;
                    continue;
                }
                Some(&next) if is_unquoted_expansion_start(next) => return true,
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

/// Whether any quoted span of `raw` carries a glob metacharacter
/// (`*`, `?`, `[`) in its raw text. Spans counted: single-quoted,
/// double-quoted and ANSI-C spans, plus quoted spans nested inside a
/// `${...}` body — quotes there are expansion-word syntax, so
/// `${x:-'*.mm'}` produces a literal `*.mm` in GNU. Spans inside
/// `$(...)` and backticks are the inner command's own syntax and are
/// skipped whole (their results are unquoted data), as are `$(...)`
/// bodies inside double quotes.
///
/// This bounds the carve-out in raw_word_suppresses_pathname_
/// expansion: expansion results are glob-active, but characters that
/// were quoted are protected in GNU by CTLESC, and rubash's
/// expansion does not CTLESC-protect every quoted producer (single-
/// quoted segments adjacent to an expansion, quoted defaults inside
/// `${...}`) — the glob stage would treat their metacharacters as
/// live. When a quoted span carries a metacharacter the whole-word
/// suppression therefore stays, exactly as on master; the residual
/// divergence (an unquoted expansion pattern in the SAME word as a
/// quoted metacharacter stays literal too) is pre-existing and
/// narrower than the mispredicted glob. Words whose quoted spans
/// carry no metacharacters — the modernish shape, quoted directory
/// plus expansion pattern — are unaffected.
fn raw_has_quoted_glob_chars(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if matches!(ch, '*' | '?' | '[') {
                return true;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '*' | '?' | '[' => return true,
                '$' if chars.get(index + 1) == Some(&'{') => {
                    // A ${...} inside double quotes is still quoted
                    // text: scan the body bytes for metacharacters
                    // without letting quote bytes inside it desync
                    // the span.
                    let end = skip_raw_braced_parameter(&chars, index + 2).min(chars.len());
                    if chars[index + 2..end]
                        .iter()
                        .any(|c| matches!(c, '*' | '?' | '['))
                    {
                        return true;
                    }
                    index = end;
                    continue;
                }
                '$' if chars.get(index + 1) == Some(&'(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                '`' => {
                    index = skip_raw_backtick(&chars, index + 1);
                    continue;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '$' => match chars.get(index + 1) {
                Some('\'') => {
                    let end = skip_raw_ansi_c_span(&chars, index + 2);
                    if chars[index + 2..end]
                        .iter()
                        .any(|c| matches!(c, '*' | '?' | '['))
                    {
                        return true;
                    }
                    index = end;
                    continue;
                }
                Some('"') => {
                    in_double = true;
                    index += 2;
                    continue;
                }
                // Step INTO a ${...} body rather than skipping it:
                // quoted spans inside are expansion-word syntax and
                // their metacharacters count (see the doc above).
                // A $(...) body is an inner command: skip it whole.
                Some('{') => {
                    index += 2;
                    continue;
                }
                Some('(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

/// Bytes that can follow an unquoted `$` to open an expansion: a name
/// start, a digit or special parameter, or a `${`/`$(`/`$((` introducer.
/// Anything else (notably end-of-word and whitespace) leaves `$` literal.
fn is_unquoted_expansion_start(ch: char) -> bool {
    matches!(
        ch,
        'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '{' | '(' | '@' | '*' | '#' | '?' | '-' | '$'
            | '!'
    )
}

/// Whether the raw word text contains an extglob operator group introducer
/// (`@(`, `!(`, `+(`, `*(`, `?(`) outside any quoting span. Mirrors the
/// lexer's PATTERN_CHAR check (parse.y:5466: the operator must be unquoted
/// for read_token_word to consume `(` as pattern-group text).
fn raw_has_unquoted_extglob_operator(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if !single {
            if let Some(next) =
                crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
            {
                index = next;
                continue;
            }
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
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
        if !single
            && !double
            && matches!(ch, '@' | '!' | '+' | '*' | '?')
            && chars.get(index + 1) == Some(&'(')
        {
            return true;
        }
        index += 1;
    }
    false
}

pub(in crate::executor) fn raw_word_is_fully_single_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Quote-aware tiling: the raw word is fully single quoted only when
    // single-quoted spans cover every character. A naive starts/ends check
    // misread ''"$@"'' and ''$v'' (single spans around unquoted content) as
    // literal data, so the word reached argv unexpanded (quote4.sub).
    // Whitelist admission: tiling from position 0 needs the first byte to
    // be `'`, so skip the Vec<char> collect on every unquoted word (the
    // loop-body common case). A leading `'` runs the full tiler unchanged.
    if !raw.as_bytes().starts_with(b"'") {
        return false;
    }
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() < 2 || chars[0] != '\'' {
        return false;
    }
    let mut in_single = false;
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                in_single = !in_single;
                index += 1;
            }
            // A backslash escape outside quotes is lexer-resolved literal
            // data (e.g. the '\'' splice inside eval bodies): it must not
            // demote the word to the expansion path, or the eval reparse
            // sees mangled text (bashdb_compat eval_reparse case).
            '\\' if !in_single => {
                if index + 1 >= chars.len() {
                    return false;
                }
                index += 2;
            }
            _ if in_single => {
                index += 1;
            }
            _ => return false,
        }
    }
    !in_single
}

/// Does the raw word contain a quoted-null contributor: an empty
/// `''`/`""`/`$''` span, or a quoted pure reference that expands empty?
/// GNU retains an all-empty expansion as one empty argument whenever the
/// word saw one: expand_word_internal's discard branch is
/// `had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)`
/// (subst.c:12026-12035; the ''/"" cases add CTLNUL and set
/// had_quoted_null at 11841-11847 / 11940-11944). Reaching this check
/// already means the word carried a positional-`@`-list source whose
/// expansion came back empty, so no @-recognition is needed here:
/// `''"${a[@]}"`, `""${@/*}"` and `"$x""${@#p}"` (x unset) all retain
/// `<>` — quote4.sub `n "$@"''` with no positional parameters is 1,
/// not 0.
pub(in crate::executor) fn raw_quoted_at_word_has_quoted_null(
    raw: &str,
    executor: &Executor,
) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut saw_quoted_null = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index < chars.len() && index == start + 1 {
                    saw_quoted_null = true;
                }
                index += 1;
            }
            '"' => {
                index += 1;
                let mut content = String::new();
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        content.push(chars[index + 1]);
                        index += 2;
                        continue;
                    }
                    content.push(chars[index]);
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                    if content.is_empty() || quoted_pure_reference_expands_empty(&content, executor)
                    {
                        saw_quoted_null = true;
                    }
                }
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                // ANSI-C span: $'' is an empty quoted string; any other
                // $'...' has content.
                index += 2;
                let start = index;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == start {
                    saw_quoted_null = true;
                }
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // The braced body keeps its quotes: scan it verbatim so a
                // ${x+"$@"''} alternate still exposes its quoted-null spans.
                index += 2;
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    saw_quoted_null
}

/// GNU subst.c:12026-12052 expand_word_internal tail for a word whose
/// expansion came back EMPTY: one empty field survives iff
///
///     had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)
///
/// and the word is discarded for UNQUOTED, for quoted_dollar_at, and for
/// WHOLLY_QUOTED without a quoted null (both else arms drop the word).
///
/// quoted_dollar_at (raw-level): a double-quoted span containing a
/// positional/array @-list (`$@`, `${@}`, `${...[@]}`) — its pieces merge
/// into the list, and an empty list swallows them WITHOUT flagging a
/// quoted null: `"$xxx$@"` is 0 fields while `"$xxx""$@"` is 1.
///
/// had_quoted_null (raw-level): a word-level ''/""/$'' literal-empty
/// span, or — reaching this check means the whole word expanded to
/// nothing — a "..." span carrying an expansion but no @-list (it must
/// have produced empty output itself: "$(true)" in `"$(true)""$@"`).
/// Quoting inside a ${...} body or a substitution does not count: those
/// are operands of that expansion, not the word's own quoting
/// (`recho ${v= ''}` on empty output is ZERO fields — UNQUOTED).
pub(in crate::executor) fn raw_empty_word_keeps_field(raw: &str, executor: &Executor) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut saw_quote = false;
    let mut quoted_dollar_at = false;
    let mut had_quoted_null = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            // Quotes inside a ${...} body or a command/arithmetic
            // substitution are operands of that expansion — not the word's
            // own quoting (quoted_state keys on word-level quote state):
            // `${v= ''}` is UNQUOTED, and GNU discards its empty result.
            '$' if chars.get(index + 1) == Some(&'{') => {
                let rest: String = chars[index + 2..].iter().collect();
                match matching_parameter_brace(&rest) {
                    Some(end) => {
                        index += 2 + rest[..end].chars().count() + 1;
                    }
                    None => index += 2,
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            '\'' => {
                saw_quote = true;
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == start + 1 {
                    had_quoted_null = true;
                }
                index += 1;
            }
            '"' => {
                saw_quote = true;
                index += 1;
                let start = index;
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        index += 2;
                        continue;
                    }
                    // A `${...}`/`$(...)` inside the span nests its own
                    // quoting (parse.y:3877 parse_matched_pair /
                    // parse_comsub): a `"` there does not close this span.
                    if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
                        let rest: String = chars[index + 2..].iter().collect();
                        match matching_parameter_brace(&rest) {
                            Some(end) => {
                                index += 2 + rest[..end].chars().count() + 1;
                                continue;
                            }
                            None => break,
                        }
                    }
                    if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
                        index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                            .unwrap_or(chars.len());
                        continue;
                    }
                    index += 1;
                }
                let content: String = chars[start..index].iter().collect();
                index += 1;
                match quoted_span_at_list(&content, executor) {
                    // An @-list with ZERO elements: chk_atstar set
                    // quoted_dollar_at and the empty list swallowed the
                    // span's other empty pieces — no quoted null
                    // ("$xxx$@" is 0 fields).
                    Some(true) => quoted_dollar_at = true,
                    // An @-list with elements — all necessarily empty (the
                    // word expanded to nothing): each is a quoted null
                    // element, like "${arr[@]:+x}" on arr=('') — keep.
                    Some(false) => had_quoted_null = true,
                    // "" is a literal quoted null; a nonempty span at this
                    // gate expanded empty — a quoted null too
                    // (subst.c:11841-11847).
                    None => had_quoted_null = true,
                }
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                saw_quote = true;
                index += 2;
                let span_start = index;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == span_start {
                    had_quoted_null = true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    if had_quoted_null {
        return true;
    }
    if quoted_dollar_at {
        return false;
    }
    // PARTIALLY_QUOTED: the raw word has quoting but is not wholly quoted
    // (raw_word_is_quoted). At this point the expansion produced nothing,
    // so the quoted section produced an empty result and GNU keeps one
    // empty field (subst.c:12031).
    saw_quote && !raw_word_is_quoted(Some(raw))
}

/// Whether a double-quoted span's content carries an @-list at depth 0,
/// and whether that list is EMPTY:
///   Some(true)  — a `$@`, `${@...}`, or `${...[@]...}` whose expansion
///                 took the @-LIST path and produced zero elements
///                 (chk_atstar's quoted_dollar_at case, subst.c:7635-7639:
///                 the empty list swallows the span's pieces — `"$xxx$@"`
///                 and `"${@:+x}"` on an empty $@ are 0 fields).
///   Some(false) — the span produced a quoted-null scalar or a list of
///                 empty elements, keeping one empty field:
///                 `"${arr[@]:+x}"` on arr=(''), `"${arr2[@]:+x}"` with
///                 arr2 unset (the `+` set-check never expands a list),
///                 `"${@:-}"` (the alternate produces a scalar).
///   None        — no top-level @-list in the span.
/// A `$@` nested inside a `${...}` operand (`"${foo=$@}"`) is NOT at word
/// level — its list merges into the braced result, not the word's
/// pieces — so it does not count.
fn quoted_span_at_list(content: &str, executor: &Executor) -> Option<bool> {
    let chars: Vec<char> = content.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '$' if chars.get(index + 1) == Some(&'@') => {
                return Some(executor.shell_state.positional_window().is_empty());
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                let rest: String = chars[index + 2..].iter().collect();
                let Some(end) = matching_parameter_brace(&rest) else {
                    index += 2;
                    continue;
                };
                let inner: String = rest[..end].chars().collect();
                if let Some(stripped) = inner.strip_prefix('@') {
                    let positional = executor.shell_state.positional_window();
                    return Some(match at_operator_kind(stripped) {
                        // `${@:-x}`-family: the operator yields a scalar
                        // word, not the positional list.
                        AtOperator::Scalar => false,
                        // List ops and the `+` set-check both expand the
                        // @-list — empty positionals mean an empty list.
                        _ => positional.is_empty(),
                    });
                }
                let name_end = inner
                    .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                    .unwrap_or(inner.len());
                if inner[name_end..].starts_with("[@]") {
                    let name = &inner[..name_end];
                    let elements = executor.array_subscript_range_values(name, 0, None);
                    return Some(match at_operator_kind(&inner[name_end + 3..]) {
                        // `${arr[@]:-x}`-family: scalar result.
                        AtOperator::Scalar => false,
                        // `+` only expands the list when the array is SET:
                        // unset -> scalar '' (quoted null, keep).
                        AtOperator::SetCheck => elements.is_some_and(|v| v.is_empty()),
                        // The list itself expands: unset OR zero-element
                        // arrays are empty lists (quoted_dollar_at).
                        AtOperator::List => elements.is_none_or(|v| v.is_empty()),
                    });
                }
                index += 2 + inner.chars().count() + 1;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// The operator family following `@` or `[@]` inside `${...}`:
///   List     — bare/slice/pattern/substitution/transform ops that expand
///              the @-list itself (`${@}`, `${@:0:2}`, `${@#p}`, `${@Q}`).
///   SetCheck — `+` (with or without `:`): GNU expands the parameter's
///              list for the set test, so chk_atstar still runs
///              (`"${@:+x}"` on an empty $@ is 0 fields).
///   Scalar   — `-`/`=`/`?` (with or without `:`): the operator produces
///              a scalar word — no @-list expansion, so an empty result
///              is a quoted null (`"${@:-}"` on an empty $@ is `argv[1] = <>`).
#[derive(Clone, Copy)]
enum AtOperator {
    List,
    SetCheck,
    Scalar,
}

fn at_operator_kind(rest: &str) -> AtOperator {
    let first = rest.chars().next();
    if first == Some(':') {
        let op = rest[1..].chars().next();
        return match op {
            Some('+') => AtOperator::SetCheck,
            Some('-' | '=' | '?') => AtOperator::Scalar,
            // `${@:0}` / `${@: -1}` — subscript slice keeps the list.
            _ => AtOperator::List,
        };
    }
    match first {
        Some('+') => AtOperator::SetCheck,
        Some('-' | '=' | '?') => AtOperator::Scalar,
        _ => AtOperator::List, // bare, slices handled above, transforms
    }
}

/// "$e" / "${e}" with a currently empty (or unset) value is a quoted null
/// for the retention rule above. Only pure name references qualify;
/// command/arithmetic substitutions stay out (they must not run twice).
fn quoted_pure_reference_expands_empty(content: &str, executor: &Executor) -> bool {
    let Some(name) = content
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .or_else(|| content.strip_prefix('$'))
    else {
        return false;
    };
    if !(is_shell_name(name)
        || name.chars().all(|ch| ch.is_ascii_digit()) && !name.is_empty()
        || matches!(name, "?" | "!" | "#" | "-" | "$"))
    {
        return false;
    }
    if name.chars().all(|ch| ch.is_ascii_digit()) {
        let position: usize = name.parse().unwrap_or(usize::MAX);
        if position == 0 {
            return executor.script_name_value().is_empty();
        }
        return executor
            .shell_state
            .positional_window()
            .get(position - 1)
            .is_none_or(|value| value.is_empty());
    }
    executor
        .dynamic_parameter_value(name)
        .or_else(|| executor.shell_variable_value(name))
        .or_else(|| executor.session_env_var_exact(name))
        .is_none_or(|value| value.is_empty())
}

/// A braced `[@]` list reference inside an alternate word, in the plain
/// form (`"${a[@]}"`) or an operator/slice form (`"${a[@]:0:2}"`,
/// `"${a[@]#p}"`, `${a[@]/x/y}`): every one of these expansions returns
/// a word list (one word per element). GNU parameter_brace_expand_rhs
/// routes the alternate through expand_string_for_rhs (subst.c:7993)
/// and a multi-word result (`l->next`, subst.c:8023-8027) sets
/// *qdollaratp, so the alternate keeps one field per element —
/// `${b[@]+"${b[@]:0:2}"}` with b=("" x) yields TWO fields, the first an
/// empty quoted field (rubash#315). The `-`/`+`/`=`/`?` operators on
/// `[@]` produce a single word and stay out of this class.
pub(super) fn alternate_contains_braced_at_list_reference(alternate: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(found) = alternate[search_from..].find("[@]") {
        let after = search_from + found + "[@]".len();
        if let Some('}' | ':' | '#' | '%' | '/' | '^' | ',') = alternate[after..].chars().next() {
            return true;
        }
        search_from += found + 1;
    }
    false
}

/// Field split an alternate expansion that carries QUOTED_NULL_MARKER
/// (empty quoted spans). The marker rides inside fields like ordinary
/// data; after the split the markers are stripped, and a field that
/// consisted only of quoted-null markers is kept as an empty argument
/// (subst.c list_string:3181-3186 QUOTED_NULL branch + remove_quoted_nulls).
pub(in crate::executor) fn field_split_values_with_quoted_nulls(
    value: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    // rubash#4682: if IFS literally contains U+E002, glue-protect bare
    // QUOTED_NULL_MARKER carriers so the splitter treats them as field-internal
    // anchors rather than delimiters while leaving E400-escaped user U+E002
    // untouched.
    let glue_pair = format!(
        "{}{}",
        crate::executor::markers::IFS_GLUE,
        crate::executor::embedded_mutations::QUOTED_NULL_MARKER
    );
    let guarded = if ifs.is_some_and(|s| {
        s.chars()
            .any(|ch| ch == crate::executor::embedded_mutations::QUOTED_NULL_MARKER)
    }) {
        std::borrow::Cow::Owned(crate::executor::markers::restore_bare_sentinels(
            value,
            &[(
                crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
                glue_pair.as_str(),
            )],
        ))
    } else {
        std::borrow::Cow::Borrowed(value)
    };
    field_split_values_with_ifs(&guarded, ifs)
        .into_iter()
        .map(|field| {
            // BARE carriers only: a typed `$'\uE002'` arrives E400-escaped
            // and is user data — the escaped member neither marks an empty
            // field nor strips here (rubash#840).
            let had_quoted_null = crate::executor::markers::contains_bare_sentinel(
                &field,
                crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
            );
            let stripped = crate::executor::markers::restore_bare_sentinels(
                &field,
                &[(crate::executor::embedded_mutations::QUOTED_NULL_MARKER, "")],
            );
            match stripped.is_empty() {
                true if had_quoted_null => String::new(),
                _ => stripped,
            }
        })
        .collect()
}

pub(in crate::executor) fn raw_word_is_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Fast reject (rubash#437): the answer can only be true when the word
    // contains a quote byte or a `$`/backtick that could introduce a quoted
    // span. Loop bodies are dominated by plain `$i`/`$((...))`/`[` words
    // that hold none of those bytes, so a byte scan avoids collecting the
    // whole word into a `Vec<char>` on every expansion. Multi-byte UTF-8
    // bytes are all >= 0x80 and never equal an ASCII delimiter, so this is
    // exact for any input.
    // expw hotspot H6: the walk below ignores every char before the first
    // byte it reacts to (`'` `"` `$` backtick `\\`), so when that first
    // byte is a quote the walk's first decision is `true` — answer it
    // without collecting the word. Exact: all five are ASCII.
    match raw
        .bytes()
        .find(|b| matches!(b, b'\'' | b'"' | b'$' | b'`' | b'\\'))
    {
        None => return false,
        Some(b'\'' | b'"') => return true,
        Some(_) => {}
    }
    if !raw.bytes().any(|b| matches!(b, b'\'' | b'"' | b'$' | b'`')) {
        return false;
    }
    let chars = raw.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' => return true,
            // A `$'...'` span is a QUOTED SEGMENT, not outer quoting of the
            // whole word: GNU sets W_QUOTED per quoted segment, and the
            // decoded bytes leave the lexer already data-protected (E010/
            // E011 quote carriers, ANSI_C_IFS_GUARD blanks, CTLESC'd glob
            // metachars — the add_quoted_string model of parse.y:5560-5575),
            // so the REST of the word keeps its unquoted split/glob
            // semantics (`$c$'\n'g` field-splits $c's result at IFS
            // whitespace, rubash#379). Skip the span like ${...}/$(...) —
            // only quotes OUTSIDE any span quote the word.
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                return true;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // Quotes inside a braced parameter expansion (e.g. the
                // double quote in a default/alternate word) are word syntax,
                // not outer quoting: bash only treats the whole word as quoted
                // when the braced expansion itself is quoted. Skip the braced
                // body so an unquoted word still word-splits its result.
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    false
}

pub(super) fn raw_has_quoted_empty_suffix(raw: &str) -> bool {
    raw.ends_with("''") || raw.ends_with("\"\"")
}

/// GNU expand_word_internal's `quoted_state != UNQUOTED` at the word's top
/// level: any `'...'`/`"..."` span, a `$'...'`/`$"..."` construct, or a
/// backslash escape makes the word PARTIALLY_QUOTED — which keeps one
/// empty field when the whole expansion is null (subst.c:12026-12048).
/// Quoting bytes inside `${...}`/`$(...)`/`` `...` `` belong to the inner
/// construct and do not count (`${v=''}` is an UNQUOTED word).
pub(super) fn raw_word_is_partially_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // expw hotspot H6: same first-reactive-byte shortcut as
    // raw_word_is_quoted — a leading quote or backslash is the walk's
    // first verdict (`true`).
    match raw
        .bytes()
        .find(|b| matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`'))
    {
        None => return false,
        Some(b'\'' | b'"' | b'\\') => return true,
        Some(_) => {}
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' | '\\' => return true,
            '$' if chars.get(index + 1) == Some(&'\'') => return true,
            '$' if chars.get(index + 1) == Some(&'"') => return true,
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// rubash#4755 rule (b): the mid-word backslash fallback for command
/// words. The #2919 lexer rule turns an unquoted `\` before a
/// path-segment byte (ASCII letter, digit, `.`, `_`) into a literal
/// DATA_BACKSLASH carrier, so the materialized command word keeps the
/// backslash (`b\uiltin`, `ec\ho`, `l\s`) and the literal lookup —
/// function, then builtin, then path/PATH — misses even though GNU
/// bash 5.3.20 dequotes the word before lookup and hits.
///
/// The fallback boundary is existence, not spelling (verdict
/// probe-4755-midword-verdict-2026-12-18): the literal form is looked
/// up first, in full, and only when it resolves NOWHERE does the GNU
/// dequoted form get its one lookup (by re-dispatching with the
/// dequoted word, which then takes the normal function -> builtin ->
/// PATH order). Every shape that runs today therefore keeps running:
/// a real `foo\bar` path, a `C:\...` program, a UNC share — and the
/// irreducible collision pair (`ec\ho` the path vs `ec\ho` the escaped
/// `echo`) is settled for the literal form whenever the path exists.
/// That literal-wins rule for the both-forms-resolve case is hereby
/// registered as a #2919 contract clause: it is an intentional,
/// owner-ruled deviation from GNU, not an accident. When NEITHER form
/// resolves, dispatch still runs with the dequoted word, so the 127
/// diagnostic names the dequoted (GNU) spelling. Quoted forms carry no
/// DATA_BACKSLASH carrier — the trigger below re-derives carrier
/// presence from the word's raw text with full quote tracking, so
/// `'b\uiltin'` and `"ec\ho"` never trigger. Argument words are never
/// rewritten: only the command word (and the word behind a
/// `command`/`builtin` prefix) passes through here.
fn is_data_backslash_segment_byte(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'
}

/// Whether `raw` (a command word's raw text) carries at least one
/// unquoted DATA_BACKSLASH carrier: a `\` outside every quote span,
/// followed by a path-segment byte. Backslashes before shell-meaningful
/// bytes are GNU escapes, not carriers, and are skipped as pairs;
/// backslashes inside single or double quotes are literal data.
pub(in crate::executor) fn raw_has_unquoted_data_backslash(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            let next = chars.get(index + 1).copied();
            if in_double {
                // Inside double quotes only `$`/`` ` ``/`"`/`\` followers
                // make the backslash an escape; any other follower is
                // literal data — never a carrier.
                index += if matches!(next, Some('$' | '`' | '"' | '\\')) {
                    2
                } else {
                    1
                };
                continue;
            }
            match next {
                Some(next) if is_data_backslash_segment_byte(next) => return true,
                Some(_) => {
                    index += 2;
                    continue;
                }
                None => {
                    index += 1;
                    continue;
                }
            }
        }
        match ch {
            '\'' if !in_double => in_single = true,
            '"' if !in_single => in_double = !in_double,
            _ => {}
        }
        index += 1;
    }
    false
}

/// The GNU dequoted form of a materialized command word: every `\`
/// that stood before a path-segment byte (a DATA_BACKSLASH carrier,
/// materialized back to `\` by expand_command_words) is dropped, the
/// byte it quoted stays. Other backslashes are untouched.
pub(in crate::executor) fn dequote_data_backslashes(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && chars
                .peek()
                .is_some_and(|&next| is_data_backslash_segment_byte(next))
        {
            continue;
        }
        out.push(ch);
    }
    out
}

fn midword_backslash_fallback_with(
    word: &str,
    raw: Option<&str>,
    literal_resolves: impl Fn(&str) -> bool,
) -> Option<String> {
    if !word.contains('\\') {
        return None;
    }
    // The trigger is the DATA_BACKSLASH carrier. The expanded word has
    // already materialized carriers back to `\`, so carrier presence
    // is re-derived from the raw word text — except when the recorded
    // raw names a DIFFERENT word (nodes rebuilt by the `command` /
    // `builtin` prefixes keep the outer node's metadata) or carries no
    // backslash at all (a word produced by expansion): then the word
    // itself is the only text that can carry the trigger.
    let source = match raw {
        Some(raw) if raw == word || raw.contains('\\') => raw,
        _ => word,
    };
    if !raw_has_unquoted_data_backslash(source) {
        return None;
    }
    let dequoted = dequote_data_backslashes(word);
    if dequoted == word {
        return None;
    }
    // Literal first, in full (#2919 contract, see the header comment):
    // any literal resolution — including a real path — wins outright
    // and the word is dispatched unchanged.
    if literal_resolves(word) {
        return None;
    }
    Some(dequoted)
}

/// Rule (b) for a plain command word: the literal lookup is the full
/// function -> builtin -> path/PATH chain.
pub(in crate::executor) fn midword_backslash_fallback_word(
    executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        executor.function_name_for_command_word(name).is_some()
            || crate::executor::builtin_names::is_shell_builtin_name(name)
            || crate::executor::path::find_user_command(name, &executor.shell_state.env_vars)
                .is_some()
    })
}

/// Rule (b) behind `command`: functions are suppressed there, so the
/// literal lookup is builtin -> path/PATH only.
pub(in crate::executor) fn midword_backslash_fallback_no_function_word(
    executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        crate::executor::builtin_names::is_shell_builtin_name(name)
            || crate::executor::path::find_user_command(name, &executor.shell_state.env_vars)
                .is_some()
    })
}

/// Rule (b) behind `builtin`: only a builtin-table resolution counts
/// as a literal hit there.
pub(in crate::executor) fn midword_backslash_fallback_builtin_word(
    _executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        crate::executor::builtin_names::is_shell_builtin_name(name)
    })
}
