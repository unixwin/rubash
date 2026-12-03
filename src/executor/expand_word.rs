use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

thread_local! {
    /// Whether the fragment currently being dispatched sits inside a
    /// quoted word context (double quotes or a here-document body) for
    /// the extquote `$'name'` decode gate in the embedded walker.
    ///
    /// GNU translates a `$'...'` parameter name while READING the word
    /// (parse.y parse_matched_pair), so the verdict is a property of
    /// the enclosing word's quoting, and it reaches fragments nested
    /// inside that word's pattern / replacement sub-words (the
    /// DOLBRACE_QUOTE / DOLBRACE_QUOTE2 regions). The pattern pipeline
    /// expands those sub-words through the context-free embedded
    /// walker, which would otherwise re-judge the nested fragment as
    /// unquoted and reject a name the enclosing word's quoting admits
    /// (rubash#2650: `"${x#${$'x1'%$'t'}}"` was a bad substitution while
    /// the same fragment in a default word expanded). The whole-word
    /// dispatchers and the walker's own `${` arm record the context
    /// here for the duration of one fragment dispatch; the scope is
    /// always restored, so an unquoted fragment nested inside a quoted
    /// one (a command-substitution body runs its own dispatches, which
    /// record their own context) is judged on its own quoting.
    static EXTQUOTE_NAME_QUOTED_CONTEXT: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

thread_local! {
    /// rubash#4325: the reusable key buffer behind
    /// `Executor::with_redirect_target_memo_key` — memo LOOKUPS write
    /// the key text here instead of allocating it per consultation.
    static REDIRECT_MEMO_KEY_SCRATCH: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
}

/// Capacity headroom for a redirect-target memo key beyond its
/// operator and target text: the kind name, the fd spelling and the
/// three separators.
const REDIRECT_MEMO_KEY_SLACK: usize = 32;

/// The derived `Debug` spelling of a `RedirectKind` (a fieldless
/// enum, so the derive prints the bare variant name) — written
/// without the formatting machinery for the memo key.
fn redirect_kind_debug_name(kind: &crate::parser::RedirectKind) -> &'static str {
    use crate::parser::RedirectKind;
    match kind {
        RedirectKind::Input => "Input",
        RedirectKind::Output => "Output",
        RedirectKind::Append => "Append",
        RedirectKind::ReadWrite => "ReadWrite",
        RedirectKind::DuplicateInput => "DuplicateInput",
        RedirectKind::DuplicateOutput => "DuplicateOutput",
        RedirectKind::CloseInput => "CloseInput",
        RedirectKind::CloseOutput => "CloseOutput",
        RedirectKind::ClobberOutput => "ClobberOutput",
        RedirectKind::CombinedOutput => "CombinedOutput",
        RedirectKind::CombinedAppend => "CombinedAppend",
        RedirectKind::HereString => "HereString",
        RedirectKind::HereDoc => "HereDoc",
        RedirectKind::Unknown => "Unknown",
    }
}

/// Append the redirect-target memo key text for `redirect` to `key`:
/// `"{kind:?}\x1f{operator}\x1f{fd:?}\x1f{target}"`, the spelling
/// `Executor::redirect_target_memo_key` has always used, written
/// without `format!`.
fn push_redirect_target_memo_key(key: &mut String, redirect: &crate::parser::Redirect) {
    key.push_str(redirect_kind_debug_name(&redirect.kind));
    key.push('\x1f');
    key.push_str(&redirect.operator);
    key.push('\x1f');
    match redirect.fd {
        Some(fd) => {
            key.push_str("Some(");
            push_decimal_u32(key, fd);
            key.push(')');
        }
        None => key.push_str("None"),
    }
    key.push('\x1f');
    key.push_str(&redirect.target);
}

/// Append the decimal digits of `value` to `out` (no allocation).
fn push_decimal_u32(out: &mut String, value: u32) {
    let mut digits = [0u8; 10];
    let mut index = digits.len();
    let mut rest = value;
    loop {
        index -= 1;
        digits[index] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    for &digit in &digits[index..] {
        out.push(char::from(digit));
    }
}

/// The rubash#3089 field-verdict key prefix. A plain target-memo key
/// always begins with a `RedirectKind` name, so neither prefix can
/// collide with one.
fn redirect_target_field_memo_prefix(single: bool) -> &'static str {
    if single {
        "field-single"
    } else {
        "field-multi"
    }
}

/// Run `f` with the extquote-name quoted-context record set to
/// `quoted` (see [`EXTQUOTE_NAME_QUOTED_CONTEXT`]); the previous value
/// is restored on return.
pub(in crate::executor) fn with_extquote_name_quoted_context<T>(
    quoted: bool,
    f: impl FnOnce() -> T,
) -> T {
    let previous = EXTQUOTE_NAME_QUOTED_CONTEXT.with(|slot| slot.replace(quoted));
    let result = f();
    EXTQUOTE_NAME_QUOTED_CONTEXT.with(|slot| slot.set(previous));
    result
}

/// The recorded extquote-name quoted context for the fragment being
/// dispatched (see [`EXTQUOTE_NAME_QUOTED_CONTEXT`]).
pub(in crate::executor) fn extquote_name_quoted_context() -> bool {
    EXTQUOTE_NAME_QUOTED_CONTEXT.with(|slot| slot.get())
}

/// GNU bash accepts an ANSI-C quoted span as the parameter name (the extquote
/// feature: subst.c expand_brace_dollar decodes the name word and re-dispatches
/// the expansion). Only $'...' is accepted; single-quoted, double-quoted, and
/// nested-braced names are bad substitutions, so they are deliberately not tried
/// here. The span may be the whole name (${$'x1'}) or the leading part of an
/// operator form (${$'x1'%t}, ${$'x1'-fallback}). Returns the rewritten
/// body, or None when the name is not a decodable dollar-quoted span.
pub(in crate::executor) fn resolve_dollar_quoted_parameter_name(name: &str) -> Option<String> {
    if !name.starts_with("$'") {
        return None;
    }
    let chars: Vec<char> = name.chars().collect();
    if chars.len() < 3 || chars[0] != '$' || chars[1] != '\'' {
        return None;
    }
    let mut body = String::new();
    let mut index = 2usize;
    while index < chars.len() {
        if chars[index] == '\'' {
            break;
        }
        if chars[index] == '\\' && index + 1 < chars.len() {
            body.push(chars[index]);
            body.push(chars[index + 1]);
            index += 2;
            continue;
        }
        body.push(chars[index]);
        index += 1;
    }
    if index >= chars.len() {
        return None;
    }
    let decoded = crate::lexer::ansi::decode_ansi_c_quoted(&body);
    // The decoded word re-dispatches parameter_brace_expand, whose
    // valid_brace_expansion_word accepts shell names, positional digits and
    // the special parameters (`${$'1'}` reads $1, `${$'#'}` reads $#) —
    // the same class parameter_ops::is_parameter_error_name covers
    // (rubash#539: `"${x:${$'1'}}"` offsets through $1).
    if !crate::executor::parameter_ops::is_parameter_error_name(&decoded) {
        return None;
    }
    let rest: String = chars[index + 1..].iter().collect();
    let resolved = if rest.is_empty() {
        decoded
    } else {
        format!("{}{}", decoded, rest)
    };
    (resolved != name).then_some(resolved)
}

/// Skip a bracketed expansion span in a raw word, starting at the
/// opening bracket: depth-counted, and an escaped bracket neither nests
/// nor closes. Returns the index just past the matching close, or the
/// end of input for an unterminated span.
fn skip_raw_expansion_span(chars: &[char], mut index: usize, open: char, close: char) -> usize {
    let mut depth = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            ch if ch == open => depth += 1,
            ch if ch == close => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    index
}

/// rubash#3089: does the raw word carry anything whose IFS protection
/// depends on mark_quoted_ifs_from_raw's raw simulation? That pass
/// protects exactly two things, and only when its simulation reproduces
/// the cooked word (a mismatch returns the word with no quoted marks
/// applied): IFS characters inside quoted spans, recorded per character
/// (its push_quoted_char), and expansion results at quoted sites,
/// recorded per introducer. Everything else is protected without it:
/// literal non-whitespace IFS characters are glued by
/// mark_literal_ifs_chars unconditionally, and `$'...'`-decoded or
/// backslash-escaped blanks ride their ANSI_C_IFS_GUARD pairs from the
/// decode itself. So when the raw word contains neither a quoted IFS
/// character nor a quoted expansion introducer, a simulation bail
/// cannot leave an IFS character unprotected in the marked expansion,
/// and the field splitter's count on it is trustworthy even when no
/// protection carrier survives into the expansion (a quoted character
/// that is not an IFS character at all — IFS=`:` and a quoted space —
/// needs no carrier).
///
/// Conservative by construction (a hit only ever withholds trust):
/// expansion spans outside quotes are skipped whole (quotes inside
/// them are the expansion's own syntax, not word quoting), and an IFS
/// character inside a `$'...'` / `$"..."` span counts as dependent —
/// its decoded form is word data, and only the span's blanks are
/// self-guarded.
fn raw_word_has_simulation_dependent_ifs(raw: &str, ifs: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            // Single-quoted span: every char is data (a backslash does
            // not escape here); an IFS char is simulation-recorded.
            if ch == '\'' {
                in_single = false;
            } else if ifs.contains(ch) {
                return true;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            // Outside single quotes a backslash escapes the next char —
            // inside double quotes only before $ ` " \ or newline; before
            // anything else there the backslash itself is span data and
            // the next char keeps its normal reading (the marking walk's
            // double-quote backslash arm).
            if in_double {
                match chars.get(index + 1).copied() {
                    Some('$' | '`' | '"' | '\\' | '\n') => index += 2,
                    _ => {
                        if ifs.contains(ch) {
                            return true;
                        }
                        index += 1;
                    }
                }
            } else {
                index += 2;
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                // A quoted expansion site: its result's protection is
                // one of the simulation's recordings.
                '$' | '`' => return true,
                _ if ifs.contains(ch) => return true,
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => {
                // Command substitution outside quotes: command text,
                // not word data — skip to the closing backquote.
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
            }
            '$' => match chars.get(index + 1).copied() {
                Some(quote @ ('\'' | '"')) => {
                    // $'...' / $"..." span: skip it, counting any IFS
                    // character in the span as dependent (see the doc).
                    index += 2;
                    while index < chars.len() && chars[index] != quote {
                        if chars[index] == '\\' {
                            index += 1;
                        } else if ifs.contains(chars[index]) {
                            return true;
                        }
                        index += 1;
                    }
                }
                Some('{') => {
                    index = skip_raw_expansion_span(&chars, index + 1, '{', '}');
                    continue;
                }
                Some('(') => {
                    index = skip_raw_expansion_span(&chars, index + 1, '(', ')');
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

/// The literal a redirect operand becomes when pathname expansion does not
/// apply to it (no match, or globbing suppressed for the word). GNU runs
/// dequote_string on the word at that point (subst.c:12645-12649 for the
/// no-match retention, subst.c:12683-12688 for the no-glob branch), so the
/// retained filename is QUOTE-REMOVED data. Rubash's expansion carries
/// quote protection in-band (markers.rs: CTLESC \x11 prefixes a quoted glob
/// metachar; \u{17}..\u{1a} carry quoted `/` `"` `$` `` ` ``), so decode
/// them at this value boundary or the open() receives carrier bytes
/// (rubash#424: `>"@(zz)q"` failed open with ERROR_INVALID_NAME because the
/// CTLESC byte led the name).
fn redirect_operand_literal(expanded: &str) -> String {
    if !crate::executor::markers::contains_word_marker_bytes(expanded) {
        return expanded.to_string();
    }
    let decoded = crate::executor::markers::strip_split_on_spaces_sentinel(
        &crate::executor::markers::decode_word_position_carriers(
            &expanded.replace(crate::executor::markers::CTLESC, ""),
        ),
    );
    // The operand is now a FILENAME: GNU redir.c:298
    // redirection_expand returns the string do_redirection_internal
    // opens verbatim, so a stored value's E400 literal-char escape
    // pairs — transport for the raw chars — fold here through the
    // same boundary decoder the argv/env crossings use (rubash#2881,
    // rubash#3040); left in, the pair lands in the on-disk name.
    crate::executor::substitution_metadata::fold_literal_char_escapes(&decoded)
}

impl Executor {
    /// GNU redir.c:298 redirection_expand: a redirect word is expanded
    /// exactly once, inside do_redirections' left-to-right pass. Rubash
    /// resolves targets over several passes (ambiguity precheck, fd-scope
    /// binding, pipeline stream routing) and each pass may see a different
    /// Redirect object for the same source redirect (the ordered `redirects`
    /// list entry vs the legacy mirror fields vs materialized clones), so
    /// the memo keys on the redirect's semantic identity. Side effects
    /// (`$((n+=1))`, `$(cmd)`) in a target run once per command execution;
    /// the memo is cleared at each execute_command entry.
    /// Consume a pending redirect-target failglob (set by
    /// expand_redirect_operand_fields, GNU subst.c:12663-12668): the
    /// `no match: WORD' diagnostic has already printed; the caller aborts
    /// the command list with ExpansionFailure(1) so nothing opens,
    /// anchors, or splices the failed target (the compound appliers call
    /// this immediately after expand_redirect_target, before
    /// create/anchor).
    pub(in crate::executor) fn redirect_failglob_aborted(&mut self) -> bool {
        let aborted = self.shell_state.redirect_failglob_error.replace(false);
        self.shell_state.redirect_failglob_seen.set(false);
        if aborted {
            // rubash#753: GNU's redirect no-match is the same
            // exp_jump_to_top_level(DISCARD) as the argument-word failglob
            // — the whole logical line is abandoned (`{ echo x > nope*; };
            // echo after` prints neither side; oracle probe). Every
            // consumer of this gate is a failure observer (the Err sites
            // abort the command list, the redirect_failed site skips the
            // command), so arming here covers them all; the class flag
            // lets the eval/source boundary contain the discard when the
            // redirect sat inside their text.
            self.raise_evalerror_abort();
            self.evalerror_failglob_pending.set(true);
        }
        aborted
    }

    /// The file-redirect ambiguity gate with the POSIX-mode notes item 10
    /// rule: a non-interactive POSIX shell does not field-split redirect
    /// operands, so whitespace in the expanded target that came from the
    /// (suppressed) split is literal filename data — `f="two words";
    /// echo hi > $f` opens the single file `two words` (oracle probe E,
    /// rc=0) instead of reporting AMBIGUOUS_REDIRECT. Pathname expansion is
    /// already suppressed by the same mode gate (`posix_noglob`), and brace
    /// alternatives stay ambiguous: they are a multi-field word list from
    /// brace expansion, not a field split (`> a{b,c}` still fails).
    pub(in crate::executor) fn redirect_operand_ambiguous(
        &self,
        redirect: &crate::parser::Redirect,
        raw: &str,
        target: &str,
    ) -> bool {
        let extglob = crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob");
        let posix_nosplit = self.posix_mode_enabled() && !self.invocation_interactive();
        // rubash#3089: the expansion's own field-count verdict (recorded
        // by expand_redirect_target from the IFS-marked expansion, the
        // #1769 single-glob fact's sibling) wins over the textual gate in
        // both directions: a quoted segment's whitespace is one field
        // however many unquoted introducers the raw word carries, and an
        // unquoted result that splits on a non-whitespace IFS character
        // is several fields however little whitespace the target shows.
        // POSIX mode suppresses the split itself (W_NOSPLIT), so the
        // verdict — computed with splitting — does not apply there.
        if !posix_nosplit {
            if self.redirect_target_resolved_single_field(redirect) {
                return false;
            }
            if self.redirect_target_resolved_multi_field(redirect) {
                return true;
            }
        }
        if !target.chars().any(char::is_whitespace) {
            return redirect_target_is_ambiguous(raw, target, extglob);
        }
        if posix_nosplit {
            let branched = self.is_brace_expand_enabled()
                && super::command_prepare::expand_braces_with_optional_raw(
                    &redirect.target,
                    Some(raw),
                )
                .len()
                    > 1;
            if !branched {
                return false;
            }
        }
        // rubash#1769: one glob match is one field (redir.c:298 count),
        // whatever whitespace its name contains — the textual gate below
        // cannot tell it from a multi-field join, so the expansion's own
        // field-count fact wins. Every other shape still falls through to
        // the textual gate (an unquoted `$var` that word-splits stays
        // ambiguous). The #1673 extglob introducer class (3rd arg) is
        // preserved, not replaced.
        if self.redirect_target_resolved_single_glob_match(redirect) {
            return false;
        }
        redirect_target_is_ambiguous(raw, target, extglob)
    }

    /// rubash#4197: the redirect-word counterpart of
    /// `expand_command_word`'s site-frame stamp. GNU parses the command
    /// substitution in the redirect word at the word's own physical
    /// position (parse.y:5305 read_token_word -> parse.y:4451
    /// parse_comsub; the heredoc gather warning is make_cmd.c:627
    /// make_here_document via parse.y:3120 gather_here_documents), so a
    /// compound command's trailing redirect must not inherit the legacy
    /// command-start seed merely because it never passes the command-word
    /// driver. The frame uses the same generation + element-slot identity
    /// as command words; the slot is the redirect target token's physical
    /// position, which is stable across the list/mirror clones of one
    /// redirect and distinct across two textual duplicates.
    fn comsub_site_frame_for_redirect(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> Option<crate::executor::ComsubSiteFrame> {
        let (line, column) = redirect.target_start_position?;
        Some(crate::executor::ComsubSiteFrame {
            generation: self.preopened_generation.get(),
            slot: crate::executor::ComsubElementSlot::RedirectWord { line, column },
            line,
        })
    }

    /// Mutable-entry twin of the frame bracket in `expand_redirect_target`:
    /// here-string words expand through redir.c:348 heredoc_expand rather
    /// than redirection_expand, but their command substitutions are the
    /// same per-occurrence mechanism. The caller supplies the redirect
    /// metadata carrier for the here-string word it is expanding.
    pub(in crate::executor) fn with_redirect_comsub_site_frame_mut<T>(
        &mut self,
        redirect: Option<&crate::parser::Redirect>,
        expand: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some(frame) =
            redirect.and_then(|redirect| self.comsub_site_frame_for_redirect(redirect))
        else {
            return expand(self);
        };
        let saved_frame = self.comsub_site_frame.replace(Some(frame));
        let expanded = expand(self);
        self.comsub_site_frame.set(saved_frame);
        expanded
    }

    pub(crate) fn expand_redirect_target(&self, redirect: &crate::parser::Redirect) -> String {
        let Some(frame) = self.comsub_site_frame_for_redirect(redirect) else {
            return self.expand_redirect_target_inner(redirect);
        };
        let saved_frame = self.comsub_site_frame.replace(Some(frame));
        let expanded = self.expand_redirect_target_inner(redirect);
        self.comsub_site_frame.set(saved_frame);
        expanded
    }

    fn expand_redirect_target_inner(&self, redirect: &crate::parser::Redirect) -> String {
        // A heredoc delimiter word is NEVER word-expanded (rubash#2686):
        // GNU make_cmd.c make_here_document stores `here_doc_eof =
        // string_quote_removal(word)` when the redirect is built, and
        // the executor consumes that dequoted string — the delimiter is
        // not a redirection_expand operand (redir.c:298 covers file
        // operands only), so a `$(...)` or backquote in the delimiter
        // word must not execute. The dequoted delimiter is the operand
        // value every consumer of this function means for a heredoc
        // entry (the parser computes the same value into
        // `command.heredoc_delimiter` for the fd-less case).
        if redirect.kind == crate::parser::RedirectKind::HereDoc {
            return crate::parser::heredoc_delimiter_text(&redirect.target);
        }
        // GNU redir.c:298 redirection_expand → expand_words_no_vars →
        // subst.c:11349-11378 (`expand_word_internal`, cases '<'/'>'): a
        // redirect word that IS a process substitution expands to the
        // substitution's /dev/fd filename — the body is extracted verbatim
        // (extract_process_subst, subst.c:1311) and forked
        // (process_substitute, subst.c:6362); generic word expansion never
        // sees the body. Rubash carries the substitution as the verbatim
        // `>(...)` target text (the persistent-fd owners — e.g.
        // open_persistent_output_process_substitution — execute the body
        // later), so return it unchanged. Running expand_word here would
        // strip the body's quoting and expand its parameters at redirect
        // time (`exec 9> >(printf 'a%sb\n' "$v")` mangled to `printf a%snb`
        // before the body ever ran).
        let operand_is_procsub =
            |text: &str| (text.starts_with(">(") || text.starts_with("<(")) && text.ends_with(')');
        // rubash#1223: after process-substitution materialization rewrites
        // redirect.target to the carrier temp path, target_metadata.raw
        // still holds the original `>({ cat; })` word. GNU's operand for
        // that word is ONE field — redir.c:298 redirection_expand ->
        // expand_word_internal's '<'/'>' cases (subst.c:11349-11378
        // extract_process_subst -> subst.c:6362 process_substitute) return
        // the substitution filename directly, and the `{ ...; }` body is
        // never a brace-expansion candidate. The fields pipeline below
        // re-expands the raw word through expand_braces_with_optional_raw,
        // where `{ cat; }` reads as a brace group and the whole raw word
        // comes back as the "expanded" operand — whitespace -> spurious
        // `ambiguous redirect`. When the raw operand is a substitution
        // word the carrier path IS the expansion; return it verbatim.
        if operand_is_procsub(&redirect.target) || operand_is_procsub(&redirect.target_metadata.raw)
        {
            // rubash#3808: a bare process-substitution operand expands to
            // exactly ONE field — GNU redir.c:296-333 redirection_expand
            // returns NULL (the AMBIGUOUS_REDIRECT condition) only for
            // zero or several fields, and expand_word_internal's `<`/`>`
            // cases (subst.c:11364-11391) extract the substitution whole
            // (extract_process_subst, subst.c:1311) and splice the single
            // /dev/fd/N filename in, so the body's characters are never
            // this word's expansion introducers: a `{ ...; }` group body's
            // `{` is a compound-command opener, not a brace-expansion
            // candidate. Record the single-field verdict here (the #3089
            // memo both ambiguity gates consult) so the textual gate
            // below never misreads the body's `{` as a multi-field
            // expansion — the subshell-list body passed only because it
            // carries no such character, while the group body was
            // rejected as ambiguous.
            self.redirect_target_memo.borrow_mut().insert(
                Self::redirect_target_field_memo_key(redirect, true),
                String::new(),
            );
            // rubash#394: while a compound command whose target IS a
            // process substitution is in scope, the substitution's carrier
            // path stands in for the text — the compound fd-table walk runs
            // on the ORIGINAL node (only the executor's clone got its
            // mirror slots rewritten) and must bind fd 1/2 to the carrier
            // like GNU's dup2 onto the pipe (redir.c:832-838), never open()
            // the literal `>(` text (Windows ERROR_INVALID_NAME).
            if let Some(carrier) = self.procsub_carrier_memo.borrow().get(&redirect.target) {
                return carrier.clone();
            }
            return redirect.target.clone();
        }
        // rubash#4325: every walk of the command consults this memo
        // (the gate, the probes, the mirror arms), so the hit path is
        // the hot one — look it up through the scratch key and build
        // the owned key only for the one insert a miss performs.
        if let Some(hit) = Self::with_redirect_target_memo_key(redirect, None, |key| {
            self.redirect_target_memo.borrow().get(key).cloned()
        }) {
            return hit;
        }
        let key = Self::redirect_target_memo_key(redirect);
        // rubash#4325 whitelist: a target that is one fast-literal word
        // (assignment_helpers::is_expand_fast_literal_word — no
        // expansion, quote, escape, brace, tilde, glob, procsub or
        // carrier byte) spelled the same in its raw source expands to
        // itself through every stage below: no IFS marking (no `$` or
        // backquote), no quoted `$@` segment, expand_word is the
        // identity, brace expansion finds no `{`, pathname expansion
        // finds no pattern byte (NoMatch keeps the operand literal,
        // which has nothing to dequote and no transport to record), and
        // with no field count no field verdict is derived. Record the
        // memo entry the full pipeline records and skip the pipeline —
        // `>/dev/null`, `2>err.log` and the like no longer pay it on
        // every redirected command. A dup spelling (`&1`, `&3-`, `&-`)
        // takes the same path: `&` is plain word text to every stage
        // above, and the final carrier strip below re-prefixes the `&`
        // onto the unchanged tail, so `&` + a fast-literal tail is the
        // identity too (`2>&1` in `cmd >/dev/null 2>&1`).
        let literal_tail = redirect
            .target
            .strip_prefix('&')
            .unwrap_or(&redirect.target);
        if !matches!(
            redirect.kind,
            crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
        ) && (redirect.target_metadata.raw.is_empty()
            || redirect.target_metadata.raw == redirect.target)
            && super::assignment_helpers::is_expand_fast_literal_word(literal_tail)
        {
            let expanded = redirect.target.clone();
            self.redirect_target_memo
                .borrow_mut()
                .insert(key, expanded.clone());
            return expanded;
        }
        // rubash#3089: expand through the SAME IFS marking the argument
        // pipeline applies (command_prepare.rs expand_command_word):
        // GNU's walk CTLESC-protects quoted characters as it goes
        // (subst.c:4773 quote_string, via subst.c:11862 add_quoted_string),
        // so word_list_split (subst.c:12397) never splits inside a quoted
        // segment, while an unquoted expansion result splits on the live
        // IFS. The cooked redirect word has lost its quote positions, so
        // without the marking pass the ambiguity gate had only the joined
        // String and misread a quoted segment's space as a field split
        // whenever an unquoted suffix expansion stood next to it
        // (`> 'a b c'$(printf '')` reported ambiguous; GNU creates the
        // file). The marked expansion runs ONCE (side effects still run
        // exactly once); the field count the splitter reports on the
        // marked form rides the memo (below) as the gate's verdict, and
        // a trusted single field IS the filename (below).
        //
        // The verdict is trusted under either of two conditions. (a)
        // mark_quoted_ifs_from_raw_checked reports that its raw-to-cooked
        // simulation succeeded (`quoted_simulation_ok`): every quoted IFS
        // character and quoted expansion site in the word received its
        // protection marker, so the splitter saw quoted whitespace as data
        // (rubash#3263: checking for `IFS_GLUE` / `ANSI_C_IFS_GUARD` in
        // `marked_expanded` is not sound because `mark_literal_ifs_chars`
        // places `IFS_GLUE` on literal non-whitespace IFS chars even when
        // the quoted-IFS simulation bails out, leaving quoted IFS
        // whitespace unprotected). (b) The raw word carries nothing whose
        // protection depends on mark_quoted_ifs_from_raw's simulation
        // (raw_word_has_simulation_dependent_ifs): that pass protects
        // exactly the quoted IFS characters and the quoted expansion
        // sites it records, and only when its simulation reproduces the
        // cooked word — but when the raw word contains neither, a
        // simulation bail cannot leave an IFS character unprotected
        // (literal non-whitespace IFS characters are glued by
        // mark_literal_ifs_chars either way, and decoded/escaped blanks
        // ride their guard pairs), so the count is sound even when the
        // simulation bails. Every other shape keeps the textual gate's
        // behavior.
        let raw = redirect.target_metadata.raw.as_str();
        let needs_ifs_marking = !redirect.target.starts_with(STORAGE_WORD_PREFIX)
            && !redirect
                .target
                .starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
            && (super::command_words::raw_word_has_unquoted_parameter_expansion(raw)
                || super::execution_misc::word_has_unquoted_command_substitution(raw));
        let mut field_count: Option<usize> = None;
        let mut zero_field_ambiguous = false;
        let segment_fields = if !raw.is_empty()
            && !redirect.target.starts_with(STORAGE_WORD_PREFIX)
            && !redirect
                .target
                .starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
        {
            self.quoted_positional_at_word_values_readonly_with_raw(raw)
        } else {
            None
        };
        let expanded = if let Some(fields) = segment_fields {
            // rubash#4276 (b): GNU redir.c:298 redirection_expand runs the
            // same word-list pipeline as command arguments (`subst.c:12590
            // expand_words_no_vars`), so quoted/mixed `$*`/`$@`/`${arr[@]}`
            // segments must keep their quote provenance and field count here
            // rather than falling back to cooked `expand_word` (which lost
            // quotes, space-joined `"[$*]"`, and leaked U+E31C).
            field_count = Some(fields.len());
            if fields.is_empty() {
                zero_field_ambiguous = true;
                String::new()
            } else if fields.len() == 1 {
                fields.into_iter().next().unwrap_or_default()
            } else {
                fields.join(" ")
            }
        } else if needs_ifs_marking {
            let ifs = self
                .shell_state
                .env_vars
                .get("IFS")
                .map(String::as_str)
                .unwrap_or("");
            let marked = super::command_prepare::mark_literal_ifs_chars(&redirect.target, ifs);
            let (marked, quoted_simulation_ok) =
                super::command_prepare::mark_quoted_ifs_from_raw_checked(
                    raw,
                    &marked,
                    ifs,
                    self.posix_mode_enabled(),
                );
            let marked_expanded = if !raw.is_empty() {
                with_pending_diagnostic_raw(raw, false, || self.expand_word(&marked))
            } else {
                self.expand_word(&marked)
            };
            let fields = crate::executor::arrays::field_split_values_with_ifs(
                &crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&marked_expanded),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            );
            let mut single_field: Option<String> = None;
            if quoted_simulation_ok || !raw_word_has_simulation_dependent_ifs(raw, ifs) {
                field_count = Some(fields.len());
                if fields.len() == 1 {
                    single_field = fields.into_iter().next();
                }
            }
            match single_field {
                // GNU's operand is the field itself (redir.c:298 takes
                // the one word of the expanded list): the splitter has
                // already consumed the IFS delimiters at the field's
                // edges, so an expansion result's leading/trailing IFS
                // whitespace is gone — the joined carrier-stripped
                // expansion would keep a trailing IFS blank and name a
                // file GNU never opens (`> 'a b'${V}`, V='x ', is the
                // single field `a bx`, not `a bx `).
                Some(field) => field,
                // No trusted single field: the filename stays the
                // joined marked expansion with its protection carriers
                // stripped, exactly as before (multi-field operands are
                // never opened; untrusted and zero-field shapes keep
                // the callers' existing rules).
                None => crate::executor::markers::strip_split_on_spaces_sentinel(
                    &crate::executor::markers::strip_ansi_c_ifs_guard(
                        &marked_expanded.replace(crate::executor::markers::IFS_GLUE, ""),
                    ),
                ),
            }
        } else if !redirect.target_metadata.raw.is_empty() {
            with_pending_diagnostic_raw(&redirect.target_metadata.raw, false, || {
                self.expand_word(&redirect.target)
            })
        } else {
            self.expand_word(&redirect.target)
        };
        // GNU redir.c:905 do_redirection_internal resolves every file-redirect
        // operand through redirection_expand (redir.c:298), which runs the
        // full word-list pipeline (expand_words_no_vars): brace expansion,
        // the word expansion, then pathname expansion. Heredoc/herestring
        // operands do NOT (redir.c:396-397 heredoc_expand uses
        // expand_string_to_string — single string, no field list, no glob).
        let (expanded, single_glob_match, field_verdict) = self.expand_redirect_operand_fields(
            redirect,
            expanded,
            field_count,
            zero_field_ambiguous,
        );
        // The lexer's fully-quoted-word role marker (lexer/word.rs, the
        // STORAGE_WORD_PREFIX sentinel for words that are wholly quoted and
        // contain ${..}) is word-LEVEL role information — GNU's
        // redirection_expand output is a field list and never carries a
        // counterpart. Leaving it in the expanded operand corrupted dup-word
        // classification (`<&"${X[0]}"` with X set-empty classified as a
        // non-digit word instead of an anchored empty field) and leaked the
        // 0x1d byte into diagnostics (issue #518). A user-typed 0x1d byte is
        // pair-encoded at the lexer boundary, so a bare leading marker here
        // is always the role sentinel, never data.
        let expanded = match expanded.strip_prefix('&') {
            Some(rest) => {
                let rest = rest.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(rest);
                format!("&{rest}")
            }
            None => expanded
                .strip_prefix(STORAGE_WORD_PREFIX)
                .map(str::to_string)
                .unwrap_or(expanded),
        };
        self.redirect_target_memo
            .borrow_mut()
            .insert(key.clone(), expanded.clone());
        if single_glob_match {
            self.redirect_target_single_glob_match
                .borrow_mut()
                .insert(key);
        }
        // rubash#3089: record the field verdict under derived memo keys
        // (same span and clearing as the target memo itself). Only the
        // literal outcomes of expand_redirect_operand_fields carry one;
        // glob, brace and failglob outcomes leave the gate to its
        // existing facts, exactly like the single-glob set.
        if let Some(single) = field_verdict {
            self.redirect_target_memo.borrow_mut().insert(
                Self::redirect_target_field_memo_key(redirect, single),
                String::new(),
            );
        }
        expanded
    }

    /// The memo key shared by `redirect_target_memo` and
    /// `redirect_target_single_glob_match`: one entry per redirect node
    /// per command execution span. The text is the
    /// `"{kind:?}\x1f{operator}\x1f{fd:?}\x1f{target}"` tuple; every
    /// producer and consumer of the key goes through this function
    /// (or [`Self::with_redirect_target_memo_key`], which writes the
    /// same text), so the spelling only has to be injective — the
    /// derived-Debug kind name, an operator token, `Some(N)`/`None`,
    /// then the target, never a `field-` prefix (see
    /// `redirect_target_field_memo_key`).
    pub(in crate::executor) fn redirect_target_memo_key(
        redirect: &crate::parser::Redirect,
    ) -> String {
        let mut key = String::with_capacity(
            redirect.operator.len() + redirect.target.len() + REDIRECT_MEMO_KEY_SLACK,
        );
        push_redirect_target_memo_key(&mut key, redirect);
        key
    }

    /// rubash#4325: run `lookup` against `redirect`'s memo key (with
    /// the rubash#3089 field-verdict prefix when `field` is
    /// `Some(single)`) without allocating the key. The redirect walks
    /// consult the memo maps many times per entry — the gate, the
    /// probes, the ambiguity verdicts, the transport-spelling lookup —
    /// and each consultation used to `format!` a fresh key with the
    /// Debug machinery only to drop it after one hash probe. The key
    /// text is written into a thread-local scratch buffer instead; a
    /// re-entrant use (a lookup closure that itself needs a key)
    /// falls back to an owned key, so the result never depends on
    /// which buffer served it. Inserts keep taking the owned key from
    /// `redirect_target_memo_key` / `redirect_target_field_memo_key`.
    pub(in crate::executor) fn with_redirect_target_memo_key<T>(
        redirect: &crate::parser::Redirect,
        field: Option<bool>,
        lookup: impl FnOnce(&str) -> T,
    ) -> T {
        REDIRECT_MEMO_KEY_SCRATCH.with(|scratch| match scratch.try_borrow_mut() {
            Ok(mut key) => {
                key.clear();
                if let Some(single) = field {
                    key.push_str(redirect_target_field_memo_prefix(single));
                    key.push('\x1f');
                }
                push_redirect_target_memo_key(&mut key, redirect);
                lookup(key.as_str())
            }
            Err(_) => {
                let key = match field {
                    Some(single) => Self::redirect_target_field_memo_key(redirect, single),
                    None => Self::redirect_target_memo_key(redirect),
                };
                lookup(key.as_str())
            }
        })
    }

    /// True when this redirect's expansion resolved through pathname
    /// expansion to exactly one match (see
    /// `expand_redirect_operand_fields`): one field by the
    /// redir.c:298/subst.c:12602 count, whatever whitespace its name
    /// contains. Consulted by the ambiguity gates; false when the target
    /// was never expanded through that arm (procsub carrier, memo state
    /// from another span) and the caller falls back to the textual gate.
    pub(in crate::executor) fn redirect_target_resolved_single_glob_match(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        let set = self.redirect_target_single_glob_match.borrow();
        !set.is_empty()
            && Self::with_redirect_target_memo_key(redirect, None, |key| set.contains(key))
    }

    /// The derived memo key for a redirect target's field verdict
    /// (rubash#3089): prefixed so it can never collide with a plain
    /// target-memo key, which always begins with the Debug form of the
    /// redirect kind.
    fn redirect_target_field_memo_key(redirect: &crate::parser::Redirect, single: bool) -> String {
        let prefix = redirect_target_field_memo_prefix(single);
        let mut key = String::with_capacity(
            prefix.len()
                + 1
                + redirect.operator.len()
                + redirect.target.len()
                + REDIRECT_MEMO_KEY_SLACK,
        );
        key.push_str(prefix);
        key.push('\x1f');
        push_redirect_target_memo_key(&mut key, redirect);
        key
    }

    /// True when this redirect's IFS-marked expansion field-split into
    /// exactly one field (see expand_redirect_target): one field by the
    /// redir.c:298/subst.c:12397 count, so a quoted segment's whitespace
    /// is filename data, not a split (rubash#3089). False when no
    /// verdict was recorded (glob/brace outcomes, unmarkable words,
    /// another span) and the caller falls back to its existing facts.
    pub(in crate::executor) fn redirect_target_resolved_single_field(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        let memo = self.redirect_target_memo.borrow();
        !memo.is_empty()
            && Self::with_redirect_target_memo_key(redirect, Some(true), |key| {
                memo.contains_key(key)
            })
    }

    /// True when this redirect's IFS-marked expansion field-split into
    /// more than one field (rubash#3089): the AMBIGUOUS_REDIRECT
    /// condition even when the joined target carries no whitespace of
    /// its own (a split on a non-whitespace IFS character). Same
    /// fallback contract as the single-field verdict.
    pub(in crate::executor) fn redirect_target_resolved_multi_field(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        let memo = self.redirect_target_memo.borrow();
        !memo.is_empty()
            && Self::with_redirect_target_memo_key(redirect, Some(false), |key| {
                memo.contains_key(key)
            })
    }

    /// Record the byte spelling of a redirect target's literal
    /// outcome (see `redirect_target_transport_spellings`): the
    /// spelling is computed HERE, from the pre-literal expansion,
    /// because the folded target string alone cannot tell a byte char
    /// (e.g. U+009C for byte 0x9C) from a genuine char of the same
    /// code point (rubash#3218). The word-position decode below
    /// mirrors redirect_operand_literal's own pre-fold steps, so the
    /// spelling describes exactly the literal it is keyed by. The
    /// record is stored under BOTH the folded literal (for consumers
    /// that only have the string) and the redirect node (for the
    /// redirect walks): two redirects in one command can fold to the
    /// same string with different transport verdicts, and both
    /// expansions are recorded before either open runs, so only the
    /// node key can give each open its own redirect's spelling
    /// (rubash#3218 face 2). (rubash#3104 p23, rubash#3218)
    fn note_redirect_target_transport(
        &self,
        redirect: &crate::parser::Redirect,
        literal: &str,
        expanded: &str,
    ) {
        if !crate::executor::markers::contains_decodable_transport(expanded) {
            return;
        }
        // The `>&`/`<&` stored operand carries a synthetic leading `&`
        // (parser/redirections.rs redirect_target /
        // input_redirect_target) that is operator syntax, never
        // filename content — GNU redir.c:832-838 opens `word` for
        // `>&word`. The recorded spelling is the filename's bytes,
        // so the `&` comes off before decoding; every `&`-stripping
        // consumer (and the node-aware opens) then resolves the same
        // name GNU opens. A literal `&` inside the word survives:
        // `>&"&$a"` stores `&&...` and loses only the synthetic one.
        let expanded = match redirect.kind {
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput
            | crate::parser::RedirectKind::CloseInput
            | crate::parser::RedirectKind::CloseOutput => {
                expanded.strip_prefix('&').unwrap_or(expanded)
            }
            _ => expanded,
        };
        let decoded = crate::executor::markers::decode_word_position_carriers(
            &expanded.replace(crate::executor::markers::CTLESC, ""),
        );
        let spelling =
            crate::executor::substitution_metadata::transport_name_spelling_bytes(&decoded);
        self.redirect_target_transport_spellings
            .borrow_mut()
            .insert(literal.to_string(), spelling.clone());
        self.redirect_target_node_spellings
            .borrow_mut()
            .insert(Self::redirect_target_memo_key(redirect), spelling);
    }

    /// GNU redir.c:298 redirection_expand → subst.c:12590
    /// expand_words_no_vars: a file-redirect operand goes through the same
    /// word-list pipeline as command arguments — brace expansion first (on
    /// the quoted raw word: braces.c find_first_valid_brace skips quoted
    /// spans, so `> "li{teral"` keeps its literal braces), then pathname
    /// expansion (glob_expand_word_list). A word list of zero or more than
    /// one field is the AMBIGUOUS_REDIRECT condition (redir.c:325-333
    /// returns NULL; redir.c:911-912 reports). The carrier here is a single
    /// String, so multiple fields are joined with ' ' — the representation
    /// field-split `$var` operands already use — and the ambiguity gate
    /// (`redirect_target_is_ambiguous`) recognizes them through the raw
    /// word's unquoted expansion introducers.
    ///
    /// The returned bool is the field-count fact the gate cannot recover
    /// from the joined String: true only when pathname expansion resolved
    /// to exactly one match. GNU redir.c:298 redirection_expand returns
    /// NULL exactly when the expanded word list has zero or more than one
    /// field, and subst.c:12602 glob_expand_word_list makes one list entry
    /// per match without word-splitting the matches — so one match is one
    /// field even when its name contains whitespace (rubash#1769). Every
    /// other arm returns false and leaves the gate's existing behavior
    /// untouched (an unquoted `$var` that word-splits stays ambiguous).
    ///
    /// The third return is the rubash#3089 field verdict derived from
    /// `field_count` (the IFS-marked expansion's split count, computed by
    /// expand_redirect_target): `Some(true)` for exactly one field,
    /// `Some(false)` for more than one, `None` when this call's outcome
    /// is not the marked expansion's literal word — glob matches are
    /// judged by the single-glob fact and the textual gate, brace
    /// alternatives by their own join, a brace-rewritten single branch
    /// by its re-expansion (the marked count described the un-rewritten
    /// word), and a zero-field count by the callers' anchored-empty
    /// rules — so those arms all report `None` and keep prior behavior.
    fn expand_redirect_operand_fields(
        &self,
        redirect: &crate::parser::Redirect,
        expanded: String,
        field_count: Option<usize>,
        zero_field_ambiguous: bool,
    ) -> (String, bool, Option<bool>) {
        use crate::parser::RedirectKind;
        if matches!(
            redirect.kind,
            RedirectKind::HereDoc | RedirectKind::HereString
        ) {
            return (expanded, false, None);
        }
        let raw = redirect.target_metadata.raw.as_str();
        // Pathname expansion obeys quoting exactly like an argument word
        // (pathexp.c unquoted_glob_pattern_p): a glob metachar inside
        // quotes is literal data (`> "a?b"` creates that literal file,
        // never a match). GNU redir.c:902-912 (do_redirection_internal)
        // additionally sets W_NOGLOB on the redirectee when
        // `posixly_correct && interactive_shell == 0': in POSIX mode a
        // non-interactive shell performs NO filename expansion on redirect
        // operands, even one that would expand to a single filename
        // (redir.tests 178-184: `set -o posix; cat < redir1.*' fails with
        // redir1.*: No such file or directory).
        let posix_noglob = self.posix_mode_enabled() && !self.invocation_interactive();
        let suppress_glob = posix_noglob
            || super::command_prepare::raw_word_suppresses_pathname_expansion(
                Some(raw),
                Some(&redirect.target_metadata),
            );
        let branches = if self.is_brace_expand_enabled() {
            super::command_prepare::expand_braces_with_optional_raw(&redirect.target, Some(raw))
        } else {
            vec![redirect.target.clone()]
        };
        if branches.len() > 1 {
            // Each brace alternative is one field of the operand word list;
            // more than one alternative is already the ambiguous condition
            // (`> a{b,c}` -> `ab ac`), so join for the gate exactly like a
            // field-split expansion.
            return (
                branches
                    .iter()
                    .map(|branch| self.expand_word(branch))
                    .collect::<Vec<_>>()
                    .join(" "),
                false,
                None,
            );
        }
        // A single branch that the brace machinery rewrote (`> out{1..1}`
        // -> `out1`) replaces the operand for the rest of the pipeline;
        // an unchanged word keeps the already-expanded string so word
        // substitution side effects still run exactly once. The marked
        // field count described the UN-rewritten word, so a rewritten
        // branch drops the verdict (conservative: the textual gate keeps
        // its prior say for those shapes).
        let branch_rewritten = branches.len() == 1 && branches[0] != redirect.target;
        let expanded = if branch_rewritten {
            self.expand_word(&branches[0])
        } else {
            expanded
        };
        let field_verdict = if branch_rewritten {
            None
        } else {
            match field_count {
                Some(0) if zero_field_ambiguous => Some(false),
                Some(1) => Some(true),
                Some(n) if n > 1 => Some(false),
                _ => None,
            }
        };
        // The operand becomes a FILENAME -- a value boundary: drop the
        // ANSI_C_IFS_GUARD pairs (decoded `$'...'` blanks) here, or the
        // guard byte reaches the ambiguity gate and the open() call
        // (rubash#379: `> $'out tab1.txt'` must write that literal name).
        // E400-aware: user U+E401 data (E400 E401) must survive (rubash#735).
        // IFS_GLUE pairs ride the same boundary: protect_ifs_field_chars
        // marks the IFS whitespace of a double-quoted `${var op word}`
        // result (parameter_words.rs unescape_parameter_operator_result,
        // subst.c:2673-2678) so word-list splitting keeps it glued, but a
        // redirect operand that reaches this point is already a single
        // field — the pair decodes to the literal character
        // (`> "g${W:-h i}"` opens `gh i`, not a name carrying \x1c;
        // rubash#4004). SPLIT_ON_SPACES_SENTINEL (U+E31C) is likewise a
        // word-level split directive and must never reach filenames
        // (rubash#4276).
        let expanded = crate::executor::markers::strip_split_on_spaces_sentinel(
            &crate::executor::markers::strip_ansi_c_ifs_guard(
                &crate::executor::command_substitution_values::decode_protected_ifs_chars(
                    &expanded,
                ),
            ),
        );
        if suppress_glob {
            // GNU subst.c:12683-12688 (expand_words_no_vars else-branch): a
            // word that does not glob is still DEQUOTED before it becomes
            // the literal filename.
            let literal = redirect_operand_literal(&expanded);
            self.note_redirect_target_transport(redirect, &literal, &expanded);
            return (literal, false, field_verdict);
        }
        let glob_pattern =
            glob::source_literal_glob_pattern(raw).unwrap_or_else(|| expanded.clone());
        match glob::pathname_expand_word(
            &glob_pattern,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &self.open_fds(),
        ) {
            // Multiple matches are multiple fields (`> $multi` where the
            // value globs to two files, or a literal `> amb*` with two
            // matches): joined for the ambiguity gate, GNU reports
            // AMBIGUOUS_REDIRECT and opens nothing.
            glob::PathnameExpansion::Matches(matches) if matches.len() > 1 => {
                (matches.join(" "), false, None)
            }
            // A single match is the resolved filename GNU opens
            // (`> amb1*` with one match opens amb1); an empty match list
            // (nullglob) is the zero-field ambiguous condition carried as
            // the empty string the gate already reports. Only this arm
            // reports a field count of one: the match is one field even
            // when its name contains whitespace (rubash#1769).
            glob::PathnameExpansion::Matches(matches) => {
                let single = matches.len() == 1;
                (matches.into_iter().next().unwrap_or_default(), single, None)
            }
            // NoMatch keeps the literal pattern (nullglob off, glob.c
            // returns the pattern itself) — DEQUOTED, because GNU replaces
            // the no-match word with dequote_string's output before
            // reusing it as the literal (subst.c:12645-12649: the word is
            // dequoted "in case we have to use it", then kept unchanged at
            // subst.c:12676). Rubash's expansion carries the quoting
            // protection in-band (markers.rs CTLESC / word-position data
            // carriers), so the retained literal must decode them at this
            // boundary — a `>"@(zz)q"` target opens `@(zz)q`, not a name
            // led by the CTLESC byte \x11 (rubash#424: Windows open()
            // failed ERROR_INVALID_NAME on the carrier byte).
            glob::PathnameExpansion::NoMatch => {
                let literal = redirect_operand_literal(&expanded);
                self.note_redirect_target_transport(redirect, &literal, &expanded);
                (literal, false, field_verdict)
            }
            // GNU subst.c:12663-12668 (fail_glob_expansion): report_error
            // `no match: WORD' (the dequoted word) and exp_jump_to_
            // top_level(DISCARD) — the redirection NEVER opens and the
            // command list aborts with status 1. The diagnostic prints
            // here, exactly once per expansion (expand_redirect_target's
            // memo); the flag aborts the command at the first expansion
            // site (redirect gate / compound binding), mirroring the
            // argument-word failglob port (command_prepare.rs).
            glob::PathnameExpansion::Fail(pattern) => {
                // The diagnostic names the operand being finalized as
                // a filename, so its E400 pairs fold like the literal
                // outcomes above (rubash#3040).
                let pattern =
                    crate::executor::substitution_metadata::fold_literal_char_escapes(&pattern);
                // GNU performs ONE do_redirections per command, so the
                // word expands (and reports) exactly once. Rubash's
                // multi-phase redirect pipeline can expand the same operand
                // again (splice pass, null-command pass); `seen' collapses
                // the repeat report — every consumer of the abort clears
                // both latches, so the NEXT command occurrence reports
                // again (`echo x >p; echo y >p' prints twice, like GNU).
                if !self.shell_state.redirect_failglob_seen.get() {
                    eprintln!("{}no match: {pattern}", self.diagnostic_prefix());
                }
                self.shell_state.redirect_failglob_error.set(true);
                self.shell_state.redirect_failglob_seen.set(true);
                (pattern, false, None)
            }
        }
    }

    /// One-shot gate for the `bad substitution` diagnostic (rubash#3499):
    /// returns true only for the first report in the current latch
    /// lifetime. GNU subst.c:10277-10288 reports the FIRST expansion
    /// failure of a word list and abandons the rest, so a word (or
    /// pipeline element) expanded on several paths — the stage scan
    /// plus the dispatch arms, a speculative concurrent attempt plus
    /// the sequential re-expansion, the compound stage's assignment
    /// pre-pass plus its subshell execution — must print the
    /// diagnostic exactly once. The verdict latch
    /// (`parameter_bad_substitution`) still sets at every site; only
    /// the print is deduplicated. The budget clears wherever the
    /// verdict is consumed (abort_on_expansion_errors, the assignment
    /// loop, the pipeline stage harvest, command-substitution
    /// boundaries) and rides the save/restore brackets that keep a
    /// read-side walk transparent, so a spent budget can neither
    /// suppress a later command's diagnostic nor re-print inside one
    /// command's expansion. Same shape as the arithmetic print latch
    /// (`arithmetic_expansion_error.replace(true)`).
    pub(in crate::executor) fn bad_substitution_report_first(&self) -> bool {
        !self.shell_state.bad_substitution_reported.replace(true)
    }

    /// rubash#3969: report and latch one brace product's expansion-layer
    /// failure — GNU subst.c:11568-11593 (expand_word_internal's `` ` ``
    /// case, SX_REQMATCH string_extract). brace_expand_word_list hands
    /// each product to expansion as a fresh word, so a sequence element
    /// that is a raw backquote glued to further text (`` `x ``, `` `1 ``,
    /// `` `$x `` — `{a..A}x`, `{a..A}{1..2}`, `{a..A}$x`) reads as an
    /// unclosed command substitution and fails the WHOLE word list:
    /// expand_word_error -> exp_jump_to_top_level(DISCARD)
    /// (subst.c:13093-13110). `tail` is the product's raw text from the
    /// backquote to the end of the word (string+t_index), matching
    /// report_error's `bad substitution: no closing "`" in %s`. The
    /// command-list consumers of parameter_bad_substitution own the
    /// abort; the diagnostic print joins the report-once budget like
    /// every `bad substitution` site. The verdict latches with the
    /// discard-only class marker (`bad_substitution_discard_only`):
    /// GNU's `` ` `` case returns &expand_wdesc_error, never the fatal
    /// sentinel, so no consumer may promote this class to FORCE_EOF
    /// under posixly_correct.
    pub(in crate::executor) fn report_brace_product_backquote_failure(&self, tail: &str) {
        if self.bad_substitution_report_first() {
            let line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_LINE")
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1);
            self.write_diagnostic_fd2(
                format!(
                    "{}bad substitution: no closing \"`\" in {}\n",
                    self.error_prefix_at_line(line),
                    tail
                )
                .as_bytes(),
            );
        }
        // First verdict wins (GNU abandons the word list at its first
        // expansion failure): only a latch this report actually raises
        // takes the discard-only class — a verdict already latched by
        // the `${...}` class keeps that class.
        if !self.shell_state.parameter_bad_substitution.replace(true) {
            self.shell_state.bad_substitution_discard_only.set(true);
        }
    }

    pub(crate) fn expand_word(&self, word: &str) -> String {
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
        if let Some(value) = self.expand_marked_or_special_word(word) {
            return value;
        }

        if let Some(value) = self.expand_assignment_word(word) {
            return value;
        }

        if let Some(value) = self.expand_substitution_word(word) {
            return value;
        }

        // rubash#3045: take the whole-word `${...}` arm only when the word
        // IS one `${...}` fragment. The naive strip_prefix/strip_suffix
        // below pairs the first `${` with the LAST `}` — for a
        // multi-fragment word ending in `}` (`${a:-d}/${a:=x}`) it
        // mis-extracts the body as `a:-d}/${a:=x` and, worse, installs a
        // spurious fragment site (word, 0) before delegating to the
        // embedded walker, which then keys the same fragments one level
        // deeper ([0, 0] / [0, 1]). The cross-pass memos the apply pass
        // keys at [0] / [1] — the rubash#1169 frozen-fragment map and the
        // `:=` applied-value memo — then miss on the render, so an
        // earlier fragment re-derives against the post-assignment value
        // and a `$(...)` alternate can re-execute. The same
        // strip-prefix/strip-suffix pitfall is documented at
        // parameter_ops.rs:345-351; use the brace-matching whole-word
        // check here, so multi-fragment words fall through to the
        // embedded walker (which is also the arm's own delegation for
        // them, via expand_braced_parameter_word) with no spurious
        // site. Genuine whole-word fragments — including the `${ cmd; }`
        // / `${| cmd; }` nofork forms above, whose braces match at the
        // word end — still take this arm unchanged.
        if braced_parameter_spans_whole_word(word) {
            if let Some(name) = word
                .strip_prefix("${")
                .and_then(|rest| rest.strip_suffix('}'))
            {
                // GNU parser.h:85 FUNSUB_CHAR + parse.y:4475-4516: `${` +
                // blank/newline/`|` is a bash-5.3 nofork command substitution
                // (`${ cmd; }` / `${| cmd; }`), executed by function_substitute
                // (subst.c:6917) rather than the parameter machinery. The body
                // must be a terminated command list (`;`/newline before `}`).
                if let Some(introducer) = name.chars().next() {
                    if crate::executor::command_substitution::funsub_introducer(introducer)
                        .is_some()
                    {
                        let body = &name[1..];
                        if crate::executor::command_substitution::funsub_body_is_terminated(body) {
                            let valsub = introducer == '|';
                            return protect_command_substitution_output(
                                &substitution_result_visible_text(
                                    &self.function_substitute(body, valsub),
                                ),
                            );
                        }
                    }
                }
                // When the word IS the `${}` fragment being expanded (no
                // enclosing fragment site), record site (word, 0) so the
                // `:=`/`-=` layered re-checks dedup subscript side effects
                // (SUB_RES_XPASS). An active site means the `${` walker arm
                // already named this fragment — keep it.
                let _site_guard = (!crate::executor::expand_braced_indices::sub_site_active())
                    .then(|| crate::executor::expand_braced_indices::SubSiteGuard::new(0));
                return self.expand_braced_parameter_word(word, name);
            }
        }

        if let Some(name) = word.strip_prefix('$') {
            if is_shell_name(name) {
                return self
                    .dynamic_parameter_value(name)
                    .or_else(|| self.shell_variable_value(name))
                    .unwrap_or_default();
            }
        }

        // rubash#2216: the walk runs with expansion-result protection
        // (see expand_embedded_parameters_protecting_results) because
        // the trailing unescape pass below — gated on the source word
        // containing `$(` or a backtick, exactly like the mut walker's
        // — runs over the assembled string and would otherwise eat
        // backslashes that arrived as expansion DATA (a sibling
        // variable's value in a redirect operand is the filed shape).
        let expanded = self.expand_embedded_parameters_protecting_results(word);
        let expanded = if word.contains("$(") || word.contains('`') {
            restore_command_substitution_output(
                &restore_protected_replacement_quotes(&unescape_remaining_shell_escapes(&expanded))
                    .replace("\\\\'", "'")
                    .replace("\\'", "'"),
            )
        } else {
            restore_protected_replacement_quotes(&expanded)
        };
        // Restore the protection carrier now that the unescape pass has
        // run (it could not see the carried backslashes, which is the
        // point). GNU subst.c:4807 dequote_string strips only CTLESC
        // bytes; the carrier is this boundary's CTLESC port.
        crate::executor::markers::restore_bare_sentinels(
            &expanded,
            &[(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\")],
        )
    }

    /// GNU `expand_word` + `string_list` over one command line — the
    /// expansion tail of bashline.c:2982 `shell_expand_line`, after
    /// the host's history/alias legs. The line is split into shell
    /// words with quote information preserved
    /// (`parse.y`/`quotes.rs` quote removal), each word expands
    /// through the engine (`expand_word`), unquoted results
    /// field-split on IFS (subst.c `expand_word` → `word_list_split`),
    /// and the fields rejoin with single spaces (`string_list`).
    ///
    /// Filename globbing is deliberately NOT performed: GNU's
    /// `expand_string`/`expand_word` comment says globbing belongs to
    /// command expansion, never to word or string expansion, and
    /// `shell_expand_line` calls `expand_word` (bashline.c:3031).
    /// A quoted expansion keeps its spacing (`"$v"` with `a  b`
    /// stays one word); an unquoted one splits (`echo $v` → `echo
    /// a b`).
    pub(crate) fn expand_shell_words(&self, line: &str) -> String {
        let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
        let mut fields: Vec<String> = Vec::new();
        for (word, quoted) in
            crate::executor::alias_helpers::split_shell_words_with_quote_info(line)
        {
            let expanded = self.expand_word(&word);
            if quoted {
                fields.push(expanded);
            } else {
                fields.extend(crate::executor::arrays::field_split_values_with_ifs(
                    &expanded, ifs,
                ));
            }
        }
        fields.join(" ")
    }

    pub(in crate::executor) fn expand_braced_parameter_word(
        &self,
        word: &str,
        name: &str,
    ) -> String {
        if !braced_parameter_spans_whole_word(word) {
            return self.expand_embedded_parameters(word);
        }
        if let Some(resolved) = resolve_dollar_quoted_parameter_name(name) {
            return without_pending_diagnostic_raw(|| {
                self.expand_braced_parameter_word(word, &resolved)
            });
        }

        // rubash#1169: a pure fragment that precedes a `:=`/`=` assignment
        // to a variable it reads was frozen by the assignment pre-scan at
        // its pre-assignment value (GNU evaluates a word's fragments
        // strictly left-to-right); the live env already carries the
        // assignment, so re-deriving here would leak it backwards.
        if let Some(key) = crate::executor::expand_braced_indices::sub_site_key(name) {
            if let Some(frozen) =
                crate::executor::expand_braced_indices::frozen_fragment_lookup(&key)
            {
                return frozen;
            }
        }

        // The bad-substitution diagnostic reports the word GNU was expanding
        // (subst.c:10278), which for a walked fragment is the ENCLOSING word
        // the walker recorded. Consume the one-shot record here so a nested
        // fragment cannot inherit it (rubash#758). A word with no record —
        // a `${...}` fragment handed to expand_word directly — is parser
        // text by construction (runtime strings always arrive through a
        // walker that records), so it cites canonical comsub spans.
        let diagnostic_word = take_pending_diagnostic_word_for_display(word, false);

        // GNU subst.c:10272-10288 (parameter_brace_expand): the parameter
        // name is terminated by the first character that cannot be part of
        // it; when that character starts no operator the switch default
        // raises "bad substitution". A quote at name position
        // (`${'x1'%'t'}`, `${x'y'}`) hits it — quotes are only legal in the
        // word part, after a real operator. Detected here (not in the
        // command pre-scan) because a nested `${}` inside a pattern or
        // alternate word reaches expansion only when that word is actually
        // evaluated (`${x-${'x1'%'t'}}` with x set is silent in GNU).
        if braced_name_ends_on_quote(name) {
            // rubash#3499: one diagnostic per latch lifetime — a word
            // re-expanded on the stage scan, the dispatch arms, or a
            // speculative attempt must not print again.
            if self.bad_substitution_report_first() {
                self.write_diagnostic_fd2(
                    format!(
                        "{}{}: bad substitution\n",
                        self.diagnostic_prefix(),
                        diagnostic_word
                    )
                    .as_bytes(),
                );
            }
            self.shell_state.parameter_bad_substitution.set(true);
            return String::new();
        }

        // GNU subst.c:10042-10046: `valid_brace_expansion_word` gates the
        // extracted parameter name BEFORE any operator arm; every failure is
        // the subst.c:10276-10288 `bad substitution` default. Detected here
        // (like the quote check above) rather than in a command pre-scan so
        // a bad name nested in an unevaluated word (`${x:-${(M)y}}` with x
        // set) stays silent, matching GNU's lazy expansion.
        if braced_name_is_bad_substitution(name) {
            // rubash#3499: one diagnostic per latch lifetime (see
            // bad_substitution_report_first).
            if self.bad_substitution_report_first() {
                self.write_diagnostic_fd2(
                    format!(
                        "{}{}: bad substitution\n",
                        self.diagnostic_prefix(),
                        diagnostic_word
                    )
                    .as_bytes(),
                );
            }
            self.shell_state.parameter_bad_substitution.set(true);
            return String::new();
        }

        // GNU subst.c:9978-10007 parameter_brace_expand: `${!PREFIX@}` /
        // `${!PREFIX*}` with a valid-name prefix lists every variable name
        // beginning with PREFIX (all_variables_matching_prefix, strcmp
        // order) — `@` joins with spaces (one field per name after field
        // splitting, "$@" semantics), `*` joins with IFS[0] ("$*"
        // semantics). Detected before valid_brace_expansion_word so the
        // trailing `@`/`*` is the list marker, never an operator tail
        // (rubash#338: `${!v@}` listed as bad substitution).
        if let Some(rest) = name.strip_prefix('!') {
            if let Some(prefix) = rest.strip_suffix(['@', '*']) {
                if !prefix.is_empty() && is_shell_name(prefix) {
                    let mut names: Vec<String> = self
                        .shell_state
                        .env_vars
                        .keys()
                        .filter(|candidate| {
                            is_shell_name(candidate) && candidate.starts_with(prefix)
                        })
                        .cloned()
                        .collect();
                    names.sort_unstable();
                    let separator = if rest.ends_with('*') {
                        self.ifs_first_char_separator()
                    } else {
                        " ".to_string()
                    };
                    return names.join(&separator);
                }
            }
        }

        if let Some(value) =
            self.expand_braced_special_or_indirect_parameter(name, !extquote_name_quoted_context())
        {
            return value;
        }

        if let Some(value) = self.expand_braced_indexed_parameter(name) {
            return value;
        }

        if let Some(value) = self.expand_braced_replacement_parameter(name) {
            return value;
        }

        // rubash#3581: the `${}` fragment's recorded quote context
        // (EXTQUOTE_NAME_QUOTED_CONTEXT: `in_double || double_quoted ||
        // heredoc` at the embedded-walker dispatch sites) is what GNU's
        // `quoted` flag means for the `#`/`%` silent gate — a quoted or
        // heredoc-context list subject keeps QUOTED_NULL and diagnoses
        // where the unquoted joined "" stays silent.
        if let Some(value) =
            self.expand_braced_pattern_or_transform_parameter(name, extquote_name_quoted_context())
        {
            return value;
        }

        if let Some(value) = self.expand_braced_operator_or_array_parameter(name) {
            return value;
        }

        self.dynamic_parameter_value(name)
            .or_else(|| {
                self.shell_variable_value(name)
                    .map(|value| shell_safe_value(&value))
            })
            .unwrap_or_default()
    }

    fn expand_marked_or_special_word(&self, word: &str) -> Option<String> {
        if let Some(word) = word.strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX) {
            return Some(self.expand_embedded_parameters(word));
        }

        if let Some(word) = word.strip_prefix(STORAGE_WORD_PREFIX) {
            return Some(self.expand_quoted_parameter_word(word));
        }

        match word {
            "$?" => Some(self.dollar_question_status().to_string()),
            "$$" => Some(self.shell_pid_value().to_string()),
            "$!" => Some(self.last_background_pid_value()),
            "$@" => Some(self.shell_state.positional_window().join(" ")),
            // Bash joins `$*` with the first character of IFS, not a space.
            "$*" => Some(
                self.shell_state
                    .positional_window()
                    .join(&self.ifs_first_char_separator()),
            ),
            "$#" => Some(self.shell_state.positional_window().len().to_string()),
            "$-" => Some(self.shell_option_flags()),
            _ => {
                if let Some(expanded) = self.expand_tilde_prefix_word(word) {
                    return Some(expanded);
                }
                tilde_expand::expand_word_prefix(word, &self.shell_state.env_vars)
            }
        }
    }

    /// GNU subst.c:11497-11512 (expand_word_internal, case '~'): the
    /// tilde pass inside the word walk. The resolved prefix joins the
    /// word as a quoted string (add_quoted_string, subst.c:11862 —
    /// [`tilde_expand::protect_tilde_prefix`]) and the walk CONTINUES
    /// with the remainder: expansions in the remainder run, split and
    /// quote exactly as if the prefix were literal text in front of
    /// them. The recursion into expand_word is the continuation — the
    /// remainder always starts at the `/` that ended the prefix, so it
    /// re-enters every stage below this one and can never re-trigger
    /// the tilde pass itself.
    ///
    /// Falls back (None) when there is nothing to continue with: a
    /// word that is exactly a tilde prefix, or a prefix that does not
    /// resolve — the historical whole-word
    /// [`tilde_expand::expand_word_prefix`] owns those shapes verbatim
    /// (including its `:`-glued user tails).
    fn expand_tilde_prefix_word(&self, word: &str) -> Option<String> {
        let (prefix, remainder) =
            tilde_expand::tilde_prefix_split(word, &self.shell_state.env_vars)?;
        if remainder.is_empty() {
            return None;
        }
        let protected = tilde_expand::protect_tilde_prefix(&prefix, self.current_ifs());
        Some(format!("{protected}{}", self.expand_word(remainder)))
    }

    /// The IFS value field splitting will use for a word expanded
    /// right now: the live variable, or the default whitespace when
    /// unset (field_split_values_with_ifs's contract in arrays.rs).
    pub(in crate::executor) fn current_ifs(&self) -> &str {
        self.shell_state
            .env_vars
            .get("IFS")
            .map(String::as_str)
            .unwrap_or(" \t\n")
    }

    fn expand_assignment_word(&self, word: &str) -> Option<String> {
        // GNU general.c:480 assignment(): assignment-ness is decided on the
        // raw token before expansion (see the matching removal in
        // expand_word_mut_with_context); expanding the name portion here
        // applied side effects for words that are not assignments at all.
        let (name, value) = split_assignment_word(word)?;
        // rubash#3441 (F1): mirror the mut path's split arm
        // (parameter_core.rs): this arm splits the word at `=` and expands
        // the RHS as its own word, so record the whole word for the RHS
        // expansion — GNU subst.c:10278 names the whole word
        // expand_word_internal was expanding, and the walker's `${` arm
        // keeps an already-recorded enclosing word (install-if-absent).
        // Compound values are excluded, as there: GNU names the ELEMENT
        // word there (`[0]=${-x}` for `a=([0]=${-x})`), which needs
        // element-boundary tracking of its own. Quoted values are excluded
        // too, as there: the word carries the QUOTED_ASSIGNMENT_VALUE
        // transport byte after `=`, which must never reach a diagnostic.
        if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            || value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE)
        {
            return Some(self.expand_plain_assignment_word(name, value));
        }
        // `expand_word` only ever sees parser-read text (here-document
        // bodies and prompt strings expand through the embedded walkers,
        // never this entry), so the record is never runtime text
        // (rubash#3543). When a raw record is active the citation is
        // rebuilt from the raw word instead, so no cooked record is
        // installed (rubash#4029).
        with_pending_diagnostic_word_if(!pending_diagnostic_raw_active(), word, false, || {
            Some(self.expand_plain_assignment_word(name, value))
        })
    }

    fn expand_plain_assignment_word(&self, name: &str, value: &str) -> String {
        let quoted = value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE);
        let value = tilde_expand::strip_assignment_quote_marker(value);
        if quoted {
            if let Some(expanded) = self.expand_quoted_array_assignment_value(value) {
                return format!("{name}={expanded}");
            }
        }
        let compound_assignment = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
        let raw_value = value
            .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
            .unwrap_or(value);
        // GNU subst.c:4357 expand_string_assignment (W_ASSIGNMENT,
        // subst.c:11432): unquoted element values of a compound assignment
        // undergo the assignment tilde pass on the RAW word, before
        // parameter expansion, so tilde text produced by $params is never
        // re-expanded (array.tests: aa=([0]=~/a:~/b) expands both segments
        // while w=([0]=~/a [1]=$p) keeps $p's result literal). Quoted
        // elements stay literal; quoted whole-RHS values skip the pass.
        let tilde_raw_owned;
        let raw_value = if !quoted && raw_value.starts_with('(') && raw_value.ends_with(')') {
            tilde_raw_owned = self.expand_tilde_in_compound_assignment(name, raw_value);
            &tilde_raw_owned
        } else {
            raw_value
        };
        // Compound-claim gate (rubash#3034): the two functions below
        // implement GNU expand_compound_array_assignment (arrayfunc.c:557),
        // which only ever runs on a genuine compound assignment — a decision
        // the parser makes positionally (parse.y:5648-5657: only an unquoted
        // `(` immediately after `=` starts parse_compound_assignment,
        // parse.y:7104) and records as COMPOUND_ASSIGNMENT_MARKER. A
        // parenthesized word WITHOUT the marker is a quoted scalar whose
        // parens are literal data (subst.c:4357 expand_string_assignment);
        // claiming it as an element list let the
        // ARRAY_FIELD_SPLIT_MARKER-tagged field transport (`\x10"..."`)
        // leak into scalar storage (`y="($x)"` stored `(\x10"v1.0")`).
        if compound_assignment {
            if let Some(expanded) = self.expand_unquoted_parameter_compound_assignment(raw_value) {
                let marker = COMPOUND_ASSIGNMENT_MARKER.to_string();
                return format!("{name}={marker}{expanded}");
            }
            if let Some(expanded) = self.expand_compound_positional_at_assignment(
                raw_value,
                quoted,
                self.compound_assignment_is_assoc(name),
            ) {
                let marker = COMPOUND_ASSIGNMENT_MARKER.to_string();
                return format!("{name}={marker}{expanded}");
            }
        }
        // GNU arrayfunc.c:557 expand_compound_array_assignment tokenizes the
        // raw parenthesized text first; the preserve variant keeps element
        // quote syntax so the storage tokenizer sees GNU's raw words
        // (assoc11.sub quote elements, d=(x $(echo 'y z') w) assoc glue).
        // GNU subst.c: expand_word_internal applies tilde expansion to the
        // RAW word BEFORE parameter expansion. A tilde that comes from
        // ${param} expansion is never re-expanded (unicode1.sub: EChar=${Array[0x7e]}
        // where the value is "~" must stay literal), and a glued `~$u` is
        // judged on its raw text: the would-be user name `$u` fails the
        // passwd lookup, so the segment stays literal and the parameter is
        // expanded afterwards into the unexpanded text (rubash#1417:
        // `u=/x; v=~$u` is `~/x`, not `$HOME/x`). GNU expands `~` at the
        // start of the RHS and after every `:` in an assignment value
        // (subst.c:11410-11460 internal_tilde + assignoff tracking).
        // A compound `( ... )` RHS already took its per-element tilde pass
        // (assign_assoc_from_kvlist key/value split, arrayfunc.c:630) — a
        // whole-text `:`-tilde would wrongly expand `~` inside key-position
        // elements like `p:~/r` that GNU leaves literal.
        let tilde_first = !quoted
            && !compound_assignment
            && tilde_expand::assignment_value_needs_tilde_expansion(value, true)
            && (self
                .shell_state
                .env_vars
                .get("__RUBASH_POSIX_MODE")
                .map(String::as_str)
                != Some("1")
                || value.starts_with("~/"));
        let expanded = if compound_assignment {
            self.expand_embedded_parameters_compound(value)
        } else if tilde_first {
            // rubash#2651: the tilde pass result is data for the rest
            // of the walk (GNU subst.c:11862 add_quoted_string); the
            // protected form carrier-encodes the resolved prefixes so
            // this second walk cannot rescan them.
            self.expand_embedded_parameters(&self.expand_assignment_tilde_protected(value))
        } else {
            self.expand_embedded_parameters(value)
        };
        let expanded = if quoted {
            expanded.replace(crate::executor::markers::CTLESC, "")
        } else {
            expanded
        };

        format!("{name}={expanded}")
    }

    fn expand_substitution_word(&self, word: &str) -> Option<String> {
        if let Some(expanded) = self.expand_backtick_substitution(word) {
            return Some(restore_command_substitution_output(
                &command_substitution_word_split(&expanded),
            ));
        }

        if let Some(value) = self.expand_dirstack_tilde(word) {
            return Some(value);
        }

        // rubash#376: admit only a REAL whole-word `$((...))` — the first
        // balanced `))` must be the word's last characters. A prefix+suffix
        // strip pairs the first `$((` with the LAST `))` and merges
        // `$((1+1)):$((2+2))` into one bogus expression; GNU closes each
        // `$((` independently (parse.y:4470 parse_comsub ->
        // parse.y:3877 parse_matched_pair) and keeps walking the word
        // (parse.y:5521).
        if let Some(expression) =
            crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(word)
        {
            let expression = self.expand_arithmetic_special_parameters(expression);
            // Pending deferred arithmetic writes are part of the effective
            // environment for this expansion (GNU applies redirect-side-effect
            // assignments immediately, so a later `$((` in the same command
            // sees them).
            let overlaid =
                crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
                    &self.shell_state.env_vars,
                );
            // rubash#2701 — a `${x:?word}` inside `$((...))` text is a
            // parameter-expansion error in the same class as anywhere
            // else (subst.c:10347 case '?' -> 10414/10418
            // parameter_brace_expand_error -> expand_wdesc_fatal ->
            // FORCE_EOF). The word pre-scan skips `$((` units as
            // arith-owned (rubash#533), so scan the arith text at its
            // own expansion boundary; the nounset latch carries the
            // same fatal class as the unbound-variable arm below.
            if let Some((name, message, _)) =
                self.parameter_expansion_error_in_word_isolated(&expression)
            {
                if !self.shell_state.arithmetic_expansion_error.replace(true) {
                    self.write_diagnostic_fd2(
                        format!("{}{}: {}\n", self.error_prefix(), name, message).as_bytes(),
                    );
                }
                self.shell_state.arithmetic_nounset_error.set(true);
                return Some(String::new());
            }
            if crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "nounset") {
                // GNU expr.c:1190-1216 expr_streval traps only a name the
                // evaluator actually reads — never under a noeval
                // short-circuit (`0 && u`), never an assignment target
                // (rubash#3496/#3563 row 1). Judge the body with the real
                // evaluator on a scratch copy (arith_body_nounset_trap),
                // never with the expression-text scan it replaces: the
                // scan trapped `u` in `$(( 0 && u ))` on for-list words
                // and redirect targets, where GNU expands to 0.
                if let Some(name) =
                    crate::executor::arithmetic::arith_body_nounset_trap(&expression, &overlaid)
                {
                    if !self.shell_state.arithmetic_expansion_error.replace(true) {
                        self.write_diagnostic_fd2(
                            format!("{}{}: unbound variable\n", self.error_prefix(), name)
                                .as_bytes(),
                        );
                    }
                    // GNU expr.c expr_streval: an unbound variable under `set
                    // -u` raises FORCE_EOF and exits the shell (127 in -c
                    // mode), regardless of the other words in the command.
                    self.shell_state.arithmetic_nounset_error.set(true);
                    return Some(String::new());
                }
            }
            // GNU redir.c:298 redirection_expand / subst.c word expansion run
            // in the live shell context, so `$((n+=1))` side effects commit.
            // This `&self` path cannot write env_vars; capture the eval deltas
            // into the deferred-write queue (same channel as the embedded
            // parameter walker's arithmetic arm) for the mutable caller to
            // apply.
            // GNU subst.c:10873-10878 arithsub clears
            // this_command_name around evalexp (rubash#3295).
            let (value, writes, actual_category) = {
                let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                eval_conditional_arith_value_categorized_with_writes(&expression, &overlaid)
            };
            if !writes.is_empty() {
                crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                    .with(|pending| pending.borrow_mut().extend(writes));
            }
            if let Some(value) = value {
                return Some(value.to_string());
            }
            self.shell_state
                .arithmetic_last_error_category
                .set(actual_category);
            // GNU expr.c:1190-1216 expr_streval: a body the verdict-only
            // scan above could not judge (it holds an expansion
            // character, so arith_body_nounset_trap yields no verdict)
            // still traps at this real evaluation — report the
            // evaluator's name and take the nounset fatal class instead
            // of synthesizing a syntax error from the expression text
            // (rubash#3563 row 1: the `di=undef+1` face of the same gap
            // is fixed at eval_integer_assignment_checked).
            if actual_category
                == Some(crate::executor::arithmetic::ArithmeticErrorCategory::UnboundVariable)
            {
                if let Some(name) = crate::executor::arithmetic::take_arith_unbound_name() {
                    if !self.shell_state.arithmetic_expansion_error.replace(true) {
                        self.write_diagnostic_fd2(
                            format!("{}{}: unbound variable\n", self.error_prefix(), name)
                                .as_bytes(),
                        );
                    }
                    self.shell_state.arithmetic_nounset_error.set(true);
                    return Some(String::new());
                }
            }
            // Bash reports arithmetic expansion errors (floating point,
            // negative exponent, division by zero, ...) on stderr instead of
            // silently producing nothing, and abandons the enclosing command
            // list (status 1; GNU probe d2: `echo $((1/0)); echo after` never
            // prints "after").
            let message = crate::executor::arithmetic::arithmetic_error_message(
                &expression,
                true,
                &self.shell_state.env_vars,
            )
            .unwrap_or_else(|| {
                format!(
                    "{expression}: arithmetic syntax error in expression (error token is \"{expression}\")"
                )
            });
            let actual_fatal = self
                .shell_state
                .arithmetic_last_error_category
                .take()
                .is_some();
            if !actual_fatal
                && !crate::executor::arithmetic::arithmetic_expansion_is_fatal(&expression)
            {
                self.shell_state.arithmetic_nonfatal_error.set(true);
            } else {
                self.shell_state.arithmetic_fatal_error.set(true);
            }
            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                self.write_diagnostic_fd2(
                    format!("{}{}\n", self.error_prefix(), message).as_bytes(),
                );
            }
            // The word WAS admitted as a whole-word arithmetic expansion
            // above, so its failure is final: never fall through to the
            // `$(` command-substitution arm below, which re-reads
            // `$((1/0))` as `$(` + `(1/0)` + `)` and executes `1/0` as a
            // command — rubash#1241's phantom `1/0: No such file or
            // directory` printed after the real diagnostic in for-loop
            // and case word lists. GNU decides `$((` vs `$(` at parse
            // time (parse.y parse_comsub / parse_matched_pair); an
            // arithmetic word can never become a command substitution.
            return Some(String::new());
        }

        if let Some(source) = word
            .strip_prefix("$(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            if command_substitution_spans_whole_word(word) {
                // rubash#4190: the word is exactly this one substitution
                // — occurrence ordinal 0 at offset 0 of the site frame
                // (no frame outside command-word expansion; the mark
                // then never resolves).
                self.comsub_site_mark
                    .set(Some(crate::executor::ComsubSiteMark {
                        ordinal: 0,
                        line_offset: 0,
                    }));
                return Some(self.expand_command_substitution(source));
            }
        }

        None
    }
}

/// GNU subst.c:10272-10288 — parameter_brace_expand extracts the parameter
/// name and switches on the character that terminated it; a `'`/`"` there
/// matches no operator arm and lands on the `bad substitution` default.
/// The name head is an identifier run or a leading special-parameter char,
/// followed by an optional `[...]` subscript (quotes inside a subscript are
/// legal — `a[' ']` is an associative-style key, not a name terminator).
pub(in crate::executor) fn braced_name_ends_on_quote(name: &str) -> bool {
    let bytes = name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i == 0 {
        if matches!(
            bytes.first(),
            Some(b'!' | b'@' | b'*' | b'#' | b'?' | b'$' | b'-')
        ) {
            i = 1;
        }
    }
    if i < bytes.len() && bytes[i] == b'[' {
        // The name extraction this verdict mirrors is string_extract
        // (subst.c:791), whose subscript skip is skipsubscript
        // (subst.c:816, flags 0): quoted spans, backquote spans and
        // `$(...)` / `${...}` constructs are units, so a `]` inside
        // one of them does not terminate the subscript — the shared
        // scan (arrays/storage.rs `skipsubscript_close`). An
        // unterminated subscript leaves no terminator to judge, the
        // same end-of-name state the previous depth scan reached.
        match brace_subscript_end(bytes, i) {
            Some(end) => i = end + 1,
            None => i = bytes.len(),
        }
    }
    // \x17/\x18 are the SQ/DQ data sentinels: an operator word quote-
    // decoded before re-expansion (decode_double_quotes_in_quoted_
    // parameter_word, "${x-${'u'%'v'}}") reaches here with quote evidence
    // erased; a sentinel at name position can only come from a source
    // quote, which lands on the same bad-substitution default.
    i < bytes.len() && matches!(bytes[i], b'\'' | b'"' | 0x17 | 0x18)
}

thread_local! {
    /// One-shot display word for the next bad-substitution diagnostic: the
    /// ENCLOSING word a walked `${}` fragment belongs to. GNU's
    /// `report_error (_("%s: bad substitution"), string)` names the whole
    /// word `expand_word_internal` was expanding (subst.c:10278), so
    /// `echo A${x[0]y}B` reports `A${x[0]y}B`, not the braced span
    /// (rubash#758). Consumed by the first gate evaluation so a NESTED
    /// fragment (`${x-${y[0]z}}`) keeps its own word.
    ///
    /// Stored as a raw `(ptr, len, runtime_text)` borrow rather than a
    /// `String`: the guard is created once per walked `${}` fragment and
    /// the value is read only on the bad-substitution path, so the
    /// historical `word.to_string()` paid one allocation per fragment to
    /// describe an error that almost never fires. The referent is the
    /// walker's `word: &str`, which the guard's scope cannot outlive (the
    /// slot is restored on drop and the one-shot `take` only runs inside
    /// that scope), so the pointer is valid for every read — see the
    /// safety note on `take_pending_diagnostic_word`. `runtime_text` marks
    /// words GNU never ran parse_comsub on (here-document bodies,
    /// prompt strings — redir.c:348 heredoc_expand /
    /// parse.y:6689 expand_prompt_string expand runtime text), whose
    /// `$(` spans GNU cites raw (rubash#3543).
    static PENDING_DIAGNOSTIC_WORD: std::cell::Cell<Option<(*const u8, usize, bool)>> =
        const { std::cell::Cell::new(None) };
    /// The raw source word of the enclosing expansion level, recorded by
    /// `PendingDiagnosticRawGuard`: the citation for a fragment is
    /// rebuilt from it by `bad_substitution_diagnostic_word_from_raw`, so
    /// quote delimiters and backslashes survive into the diagnostic
    /// (rubash#4029). The bool is the outer-double-quoted state at the
    /// record site.
    static PENDING_DIAGNOSTIC_RAW: std::cell::Cell<Option<(*const u8, usize, bool)>> =
        const { std::cell::Cell::new(None) };
}

/// Run `f` with `word` recorded as the enclosing word for a walked `${}`
/// fragment's bad-substitution diagnostic. `runtime_text` marks words GNU
/// expands without parse_comsub (here-document bodies, prompt strings) —
/// their `$(` spans are cited raw (rubash#3543). The record is one-shot
/// (see [`take_pending_diagnostic_word`]); on return the previous record
/// (if any) is restored, so the frame's record can never leak past the
/// fragment.
///
/// The record is install-if-absent, like `PendingDiagnosticWordGuard`:
/// an outer record belongs to a word the caller is already expanding
/// (rubash#3441: the assignment split in `expand_word` expands the RHS
/// as a fresh word, so without this the `${` arm would re-root the
/// diagnostic at the RHS — GNU subst.c:10278 names the whole word
/// `expand_word_internal` was expanding). A nested fragment still keeps
/// its own word: the outer fragment's gate evaluation consumes the record
/// (take) before any nested operator word expands, so the slot is empty
/// again by then.
pub(in crate::executor) fn with_pending_diagnostic_word<T>(
    word: &str,
    runtime_text: bool,
    f: impl FnOnce() -> T,
) -> T {
    let _guard = PendingDiagnosticWordGuard::new(word, runtime_text);
    f()
}

/// Run `f` with `word` recorded only when `install` is true. This is the
/// closure-scoped form of the conditional diagnostic-record installation used
/// where a raw diagnostic record already owns the citation; it keeps the guard
/// unavailable to callers while preserving the no-op path exactly.
///
/// There is intentionally no separate rendered-word helper: the historical
/// `new` and `new_rendered` constructors had identical install semantics. A
/// word rebuilt from the raw source is passed through this same helper.
pub(in crate::executor) fn with_pending_diagnostic_word_if<T>(
    install: bool,
    word: &str,
    runtime_text: bool,
    f: impl FnOnce() -> T,
) -> T {
    if install {
        with_pending_diagnostic_word(word, runtime_text, f)
    } else {
        f()
    }
}

// Names the current command is declaring as associative arrays
// (`declare -A` / `typeset -A` / `local -A` operands, rubash#3500): GNU
// declare.def creates the variable — with its assoc attribute — BEFORE
// expanding the operand value (arrayfunc.c:594-599 defers assoc elements
// and expands key/value separately), but rubash expands command words
// before the builtin runs, so a fresh `declare -A h=(...)` operand would
// otherwise look indexed at expansion time. `expand_command_words`
// installs the operand names for the duration of the command's word
// expansion; the assoc computation consults this set alongside
// ASSOC_VARS. Nest-safe: a nested expansion restores the outer set.
thread_local! {
    static DECLARE_ASSOC_HINT: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// RAII guard installing `names` as the declare-assoc hint for the
/// duration of a command's word expansion; the previous set is restored on
/// drop, so nested expansions cannot leak the hint.
pub(in crate::executor) struct DeclareAssocHintGuard {
    previous: Vec<String>,
}

impl DeclareAssocHintGuard {
    pub(in crate::executor) fn new(names: Vec<String>) -> Self {
        let previous =
            DECLARE_ASSOC_HINT.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), names));
        DeclareAssocHintGuard { previous }
    }
}

impl Drop for DeclareAssocHintGuard {
    fn drop(&mut self) {
        DECLARE_ASSOC_HINT.with(|slot| {
            *slot.borrow_mut() = std::mem::take(&mut self.previous);
        });
    }
}

/// Whether `name` is among the current command's declare-assoc hint names.
pub(in crate::executor) fn declare_assoc_hint_contains(name: &str) -> bool {
    DECLARE_ASSOC_HINT.with(|slot| slot.borrow().iter().any(|hint| hint == name))
}

/// Consume the pending enclosing word, if any. Evaluating a fragment that is
/// itself valid consumes the record so a nested fragment cannot inherit the
/// outer word.
///
/// # Safety
/// The stored pointer was taken from a `&str` that is still borrowed by the
/// enclosing guard/`with_pending_diagnostic_word` frame; the slot is restored
/// (to the outer pointer or `None`) when that frame ends, and this take is
/// only reachable while the frame is live. The referent therefore outlives
/// the read and cannot have been moved (it is borrowed immutably for the
/// whole frame).
pub(in crate::executor) fn take_pending_diagnostic_word() -> Option<(String, bool)> {
    PENDING_DIAGNOSTIC_WORD.with(|slot| {
        slot.take().map(|(ptr, len, runtime_text)| {
            // SAFETY: see the function-level safety note.
            let word =
                unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr, len)) };
            (word.to_string(), runtime_text)
        })
    })
}

/// Consume the pending diagnostic word (or fall back to the active raw word /
/// `fallback_word`) and return it ready for `bad substitution` display.
///
/// Captain graft synthesis (rubash#4029 × rubash#3543): the raw channel
/// names WHICH word is cited — a word rebuilt from the raw source keeps
/// its quote delimiters and backslashes — and `bad_substitution_display`
/// decides how a parser word's comsub spans print (canonicalized,
/// rubash#3543), with runtime text cited raw. A rebuilt word therefore
/// goes through the same display as a cooked parser word.
/// `fallback_runtime_text` is the caller's own runtime classification of
/// `fallback_word` for the no-record case (a record, when present, carries
/// its own flag; a rebuilt word is a parser word by construction).
pub(in crate::executor) fn take_pending_diagnostic_word_for_display(
    fallback_word: &str,
    fallback_runtime_text: bool,
) -> String {
    if let Some((word, runtime_text)) = take_pending_diagnostic_word() {
        return bad_substitution_display(&word, runtime_text);
    }
    if let Some(rendered) = diagnostic_word_for_fragment(0) {
        return bad_substitution_display(&rendered, false);
    }
    bad_substitution_display(fallback_word, fallback_runtime_text)
}

/// Compute the GNU-accurate diagnostic word for fragment `frag_index` from the
/// active `PENDING_DIAGNOSTIC_RAW` slot, if any (without consuming the slot,
/// because sibling fragments in the same outer word share it).
pub(in crate::executor) fn diagnostic_word_for_fragment(frag_index: usize) -> Option<String> {
    if PENDING_DIAGNOSTIC_WORD.with(|slot| slot.get().is_some()) {
        return None;
    }
    PENDING_DIAGNOSTIC_RAW.with(|slot| {
        slot.get().map(|(ptr, len, outer_dq)| {
            // SAFETY: `PendingDiagnosticRawGuard` borrows `raw` for its whole scope.
            let raw =
                unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr, len)) };
            let offset =
                nth_quoted_parameter_expansion_start(raw, frag_index, outer_dq).unwrap_or(0);
            bad_substitution_diagnostic_word_from_raw(raw, offset, outer_dq)
        })
    })
}

pub(in crate::executor) fn pending_diagnostic_raw_active() -> bool {
    PENDING_DIAGNOSTIC_RAW.with(|slot| slot.get().is_some())
}

/// RAII scope arm: records `raw` as the raw source word for the enclosing
/// expansion level, restoring the previous record on drop. Unlike
/// `PendingDiagnosticWordGuard`, an inner raw guard overrides any outer one
/// (e.g. expanding an operator RHS word `${v:-...}` replaces the outer word).
///
/// The guard is private and is never returned from its closure-scoped helpers:
/// the lifetime parameter ties the raw pointer in the thread-local slot to the
/// borrowed source text, while the helper scope makes it impossible for safe
/// callers to forget the guard or let it outlive that text.
struct PendingDiagnosticRawGuard<'a> {
    previous: Option<(*const u8, usize, bool)>,
    _referent: std::marker::PhantomData<&'a str>,
}

impl<'a> PendingDiagnosticRawGuard<'a> {
    fn new(raw: &'a str, outer_double_quoted: bool) -> Self {
        let previous = PENDING_DIAGNOSTIC_RAW
            .with(|slot| slot.replace(Some((raw.as_ptr(), raw.len(), outer_double_quoted))));
        Self {
            previous,
            _referent: std::marker::PhantomData,
        }
    }

    fn suppressed() -> Self {
        let previous = PENDING_DIAGNOSTIC_RAW.with(|slot| slot.replace(None));
        Self {
            previous,
            _referent: std::marker::PhantomData,
        }
    }
}

impl Drop for PendingDiagnosticRawGuard<'_> {
    fn drop(&mut self) {
        PENDING_DIAGNOSTIC_RAW.with(|slot| slot.set(self.previous));
    }
}

pub(in crate::executor) fn with_pending_diagnostic_raw<T>(
    raw: &str,
    outer_double_quoted: bool,
    f: impl FnOnce() -> T,
) -> T {
    let _guard = PendingDiagnosticRawGuard::new(raw, outer_double_quoted);
    f()
}

pub(in crate::executor) fn without_pending_diagnostic_raw<T>(f: impl FnOnce() -> T) -> T {
    let _guard = PendingDiagnosticRawGuard::suppressed();
    f()
}

/// RAII scope arm: records `word` as the enclosing word for the duration of
/// one `${}` fragment in a walker, restoring the previous record on drop.
/// The record is install-if-absent: an outer record belongs to a word the
/// caller is already expanding (rubash#3441: the assignment split in
/// `expand_word_mut_with_context` expands the RHS as a fresh word, so
/// without this the RHS walker's `${` arm would re-root the diagnostic at
/// the RHS — GNU subst.c:10278 names the whole word `expand_word_internal`
/// was expanding). A nested fragment still keeps its own word: the outer
/// fragment's gate evaluation consumes the record (take) before any nested
/// operator word expands, so the slot is empty again by then.
///
/// The guard is private and is never returned from its closure-scoped helpers:
/// the lifetime parameter ties the raw pointer in the thread-local slot to the
/// borrowed source text, while the helper scope makes it impossible for safe
/// callers to forget the guard or let it outlive that text.
struct PendingDiagnosticWordGuard<'a> {
    previous: Option<(*const u8, usize, bool)>,
    _referent: std::marker::PhantomData<&'a str>,
}

impl<'a> PendingDiagnosticWordGuard<'a> {
    /// `runtime_text` marks a word GNU expands without parse_comsub —
    /// a here-document body (redir.c:348 heredoc_expand -> expand_string)
    /// or a prompt string (parse.y:6689 expand_prompt_string) — whose
    /// `$(` spans the diagnostic cites raw (rubash#3543).
    fn new(word: &'a str, runtime_text: bool) -> Self {
        let previous = PENDING_DIAGNOSTIC_WORD.with(|slot| {
            let previous = slot.get();
            if previous.is_none() {
                slot.set(Some((word.as_ptr(), word.len(), runtime_text)));
            }
            previous
        });
        Self {
            previous,
            _referent: std::marker::PhantomData,
        }
    }
}

impl Drop for PendingDiagnosticWordGuard<'_> {
    fn drop(&mut self) {
        PENDING_DIAGNOSTIC_WORD.with(|slot| slot.set(self.previous));
    }
}

#[cfg(test)]
mod diagnostic_guard_tests {
    use super::{
        take_pending_diagnostic_word, with_pending_diagnostic_raw, with_pending_diagnostic_word,
        without_pending_diagnostic_raw, PENDING_DIAGNOSTIC_RAW, PENDING_DIAGNOSTIC_WORD,
    };

    fn pending_word_snapshot() -> Option<(String, bool)> {
        PENDING_DIAGNOSTIC_WORD.with(|slot| {
            slot.get().map(|(ptr, len, runtime_text)| {
                let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
                (std::str::from_utf8(bytes).unwrap().to_owned(), runtime_text)
            })
        })
    }

    fn pending_raw_snapshot() -> Option<(String, bool)> {
        PENDING_DIAGNOSTIC_RAW.with(|slot| {
            slot.get().map(|(ptr, len, outer_double_quoted)| {
                let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
                (
                    std::str::from_utf8(bytes).unwrap().to_owned(),
                    outer_double_quoted,
                )
            })
        })
    }

    #[test]
    fn nested_word_scopes_restore_on_return_and_unwind() {
        let outer = String::from("outer${bad}");
        let inner = String::from("inner${bad}");

        with_pending_diagnostic_word(&outer, false, || {
            assert_eq!(
                pending_word_snapshot(),
                Some((outer.clone(), false)),
                "outer word is installed"
            );
            with_pending_diagnostic_word(&inner, true, || {
                assert_eq!(
                    pending_word_snapshot(),
                    Some((outer.clone(), false)),
                    "word installation is install-if-absent"
                );
            });
            assert_eq!(
                pending_word_snapshot(),
                Some((outer.clone(), false)),
                "the inert nested guard restores the outer record"
            );

            assert_eq!(
                take_pending_diagnostic_word(),
                Some((outer.clone(), false)),
                "consume the outer one-shot record"
            );
            with_pending_diagnostic_word(&inner, true, || {
                assert_eq!(
                    pending_word_snapshot(),
                    Some((inner.clone(), true)),
                    "inner word installs once the outer record was consumed"
                );
            });
            assert_eq!(
                pending_word_snapshot(),
                None,
                "the active nested guard restores the empty slot"
            );
        });
        assert_eq!(pending_word_snapshot(), None);

        let unwound = std::panic::catch_unwind(|| {
            with_pending_diagnostic_word(&outer, false, || {
                assert_eq!(take_pending_diagnostic_word(), Some((outer.clone(), false)));
                with_pending_diagnostic_word(&inner, true, || {
                    panic!("forced diagnostic-guard unwind");
                });
            });
        });
        assert!(unwound.is_err());
        assert_eq!(
            pending_word_snapshot(),
            None,
            "unwinding restores the thread-local word slot"
        );
    }

    #[test]
    fn nested_raw_scopes_restore_on_return_and_unwind() {
        let outer = String::from("outer raw ${bad}");
        let inner = String::from("inner raw ${bad}");

        with_pending_diagnostic_raw(&outer, false, || {
            assert_eq!(
                pending_raw_snapshot(),
                Some((outer.clone(), false)),
                "outer raw word is installed"
            );
            with_pending_diagnostic_raw(&inner, true, || {
                assert_eq!(
                    pending_raw_snapshot(),
                    Some((inner.clone(), true)),
                    "raw installation overrides the outer record"
                );
            });
            assert_eq!(
                pending_raw_snapshot(),
                Some((outer.clone(), false)),
                "the nested raw guard restores the outer record"
            );
            without_pending_diagnostic_raw(|| {
                assert_eq!(pending_raw_snapshot(), None);
            });
            assert_eq!(
                pending_raw_snapshot(),
                Some((outer.clone(), false)),
                "suppression restores the outer record"
            );
        });
        assert_eq!(pending_raw_snapshot(), None);

        let unwound = std::panic::catch_unwind(|| {
            with_pending_diagnostic_raw(&outer, false, || {
                with_pending_diagnostic_raw(&inner, true, || {
                    panic!("forced diagnostic-guard unwind");
                });
            });
        });
        assert!(unwound.is_err());
        assert_eq!(
            pending_raw_snapshot(),
            None,
            "unwinding restores the thread-local raw slot"
        );
    }
}

/// Renders a `${...}` word for the bad-substitution diagnostic: operator
/// words quote-decoded before re-expansion carry data sentinels that
/// must read back as the source characters like GNU's diagnostic.
///
/// `runtime_text` marks words GNU expands without parse_comsub —
/// here-document bodies and prompt strings (redir.c:348 heredoc_expand,
/// parse.y:6689 expand_prompt_string). For every other (parser-read)
/// word, each `$(` span was replaced at read time by its print_comsub
/// serialization (parse.y:4451 parse_comsub -> parse.y:4632), so the
/// citation goes through `canonicalize_comsub_spans` first —
/// `${-x$(echo hi >&2)}` is reported as `${-x$(echo hi 1>&2)}`
/// (rubash#3543, residual of rubash#3404).
pub(in crate::executor) fn bad_substitution_display(word: &str, runtime_text: bool) -> String {
    // GNU cites the word as the lexer stored it (subst.c:10278): the
    // `$` of a `$'...'` / `$"..."` parameter-name sigil is consumed by
    // the lexer, so a fragment cited at its `${` start keeps the quote
    // but drops the dollar — `${$'x'}` is reported as `${'x'}`
    // (rubash#1483). A `$'` that is literal data elsewhere in the word
    // (e.g. inside double quotes) keeps its dollar, so the replacement
    // is anchored at the fragment start.
    let display = if runtime_text {
        word.to_string()
    } else {
        super::print_comsub::canonicalize_comsub_spans(word)
    };
    crate::locale::decode_to_visible_text(&display)
        .replace("${$'", "${'")
        .replace("${$\"", "${\"")
}

/// GNU `sh_single_quote` (`parse.y:5572`): wrap `text` in single quotes,
/// escaping each embedded `'` as `'\''`.
fn sh_single_quote_for_diag(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn skip_diag_backtick(text: &str, start_after_tick: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_tick;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if i + 1 < bytes.len() {
                let ch = text[i + 1..].chars().next().unwrap();
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'`' {
            return i + 1;
        }
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    bytes.len()
}

fn skip_diag_ansi_c(text: &str, start_after_quote: usize) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut i = start_after_quote;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if i + 1 < bytes.len() {
                let ch = text[i + 1..].chars().next().unwrap();
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'\'' {
            return (i, true);
        }
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    (bytes.len(), false)
}

fn skip_diag_dollar_paren(text: &str, start_after_open: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_open;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if i + 1 < bytes.len() {
                let ch = text[i + 1..].chars().next().unwrap();
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'\'') && !single && !double {
            let (end, closed) = skip_diag_ansi_c(text, i + 2);
            i = if closed { end + 1 } else { end };
            continue;
        }
        match b {
            b'\'' if !double => {
                single = !single;
                i += 1;
            }
            b'"' if !single => {
                double = !double;
                i += 1;
            }
            b'(' if !single && !double => {
                depth += 1;
                i += 1;
            }
            b')' if !single && !double => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {
                let ch = text[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
    }
    bytes.len()
}

fn skip_diag_dollar_bracket(text: &str, start_after_open: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_open;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if i + 1 < bytes.len() {
                let ch = text[i + 1..].chars().next().unwrap();
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        match b {
            b'\'' if !double => {
                single = !single;
                i += 1;
            }
            b'"' if !single => {
                double = !double;
                i += 1;
            }
            b'[' if !single && !double => {
                depth += 1;
                i += 1;
            }
            b']' if !single && !double => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {
                let ch = text[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
    }
    bytes.len()
}

fn skip_diag_dollar_brace(text: &str, start_after_open: usize, outer_double: bool) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_open;
    let mut quote_stack: Vec<(bool, bool)> = Vec::new();
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if i + 1 < bytes.len() {
                let ch = text[i + 1..].chars().next().unwrap();
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'\'') && !single && !double {
            let (end, closed) = skip_diag_ansi_c(text, i + 2);
            i = if closed { end + 1 } else { end };
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'{') && !single {
            quote_stack.push((single, double));
            single = false;
            double = false;
            i += 2;
            continue;
        }
        let effective_outer_double = outer_double && quote_stack.is_empty();
        if b == b'\'' && !double && !effective_outer_double {
            single = !single;
            i += 1;
            continue;
        }
        if b == b'"' && !single {
            double = !double;
            i += 1;
            continue;
        }
        if b == b'}' && !single && !double {
            i += 1;
            match quote_stack.pop() {
                Some((prev_single, prev_double)) => {
                    single = prev_single;
                    double = prev_double;
                }
                None => return i,
            }
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    bytes.len()
}

/// Find the end of a double-quoted segment starting at `seg_start` (byte after
/// the opening `"`). Returns `(seg_end, closed)` where `seg_end` is the byte
/// index of the closing `"` (or `text.len()` if unterminated). Mirrors
/// `subst.c:852 string_extract_double_quoted`.
fn find_diag_double_quote_end(text: &str, seg_start: usize) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut i = seg_start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if i + 1 < bytes.len() {
                    let ch = text[i + 1..].chars().next().unwrap();
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'`' => {
                i = skip_diag_backtick(text, i + 1);
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = skip_diag_dollar_paren(text, i + 2);
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                i = skip_diag_dollar_brace(text, i + 2, false);
            }
            b'"' => return (i, true),
            _ => {
                let ch = text[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
    }
    (bytes.len(), false)
}

/// GNU `subst.c:852 string_extract_double_quoted` for diagnostic formatting:
/// extracts the text inside a double-quoted segment, removing `\<newline>` and
/// (when `stripdq == false`) removing `\` only before `"` (`subst.c:901`),
/// while preserving `\$`, `\\`, `` \` ``, and `\other`. When `stripdq == true`
/// (`subst.c:7985 parameter_brace_expand_rhs` under `Q_DOUBLE_QUOTES`),
/// unescaped `"` delimiters are stripped and `dquote` governs backslash
/// retention (`subst.c:901-902`).
pub(in crate::executor) fn extract_double_quoted_diagnostic_segment(
    segment: &str,
    stripdq: bool,
) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0usize;
    let mut dquote = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if i + 1 >= bytes.len() {
                    out.push('\\');
                    break;
                }
                let next_ch = segment[i + 1..].chars().next().unwrap();
                if next_ch == '\n' {
                    i += 2;
                    continue;
                }
                let keep_bs = if stripdq {
                    !dquote || matches!(next_ch, '$' | '`' | '"' | '\\' | '\n')
                } else {
                    next_ch != '"'
                };
                if keep_bs {
                    out.push('\\');
                }
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
            }
            b'`' => {
                let end = skip_diag_backtick(segment, i + 1);
                out.push_str(&segment[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                let end = skip_diag_dollar_paren(segment, i + 2);
                out.push_str(&segment[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                let end = skip_diag_dollar_brace(segment, i + 2, true);
                out.push_str(&segment[i..end]);
                i = end;
            }
            b'"' if stripdq => {
                dquote = !dquote;
                i += 1;
            }
            _ => {
                let ch = segment[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn normalize_top_level_dollar_brace_for_diag(span: &str) -> String {
    let bytes = span.as_bytes();
    let mut out = String::with_capacity(span.len());
    let mut i = 0usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            out.push('\\');
            if i + 1 < bytes.len() {
                let ch = span[i + 1..].chars().next().unwrap();
                out.push(ch);
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'\'') && !single && !double {
            let (end, closed) = skip_diag_ansi_c(span, i + 2);
            if closed {
                let decoded = crate::locale::decode_to_visible_text(
                    &crate::lexer::ansi::decode_ansi_c_quoted(&span[i + 2..end]),
                );
                out.push_str(&sh_single_quote_for_diag(&decoded));
                i = end + 1;
                continue;
            }
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'"') && !single && !double {
            out.push('"');
            double = true;
            i += 2;
            continue;
        }
        if b == b'\'' && !double {
            single = !single;
            out.push('\'');
            i += 1;
            continue;
        }
        if b == b'"' && !single {
            double = !double;
            out.push('"');
            i += 1;
            continue;
        }
        let ch = span[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Find the byte offset of the `ordinal`-th top-level `${` in `raw` using the
/// same quote/escape/arithmetic/command-substitution skipping rules as
/// `parameter_errors.rs:next_quoted_parameter_expansion_start`.
pub(in crate::executor) fn nth_quoted_parameter_expansion_start(
    raw: &str,
    ordinal: usize,
    outer_double_quoted: bool,
) -> Option<usize> {
    nth_quoted_parameter_expansion_start_and_quote_state(raw, ordinal, outer_double_quoted)
        .map(|(offset, _)| offset)
}

pub(in crate::executor) fn nth_quoted_parameter_expansion_start_and_quote_state(
    raw: &str,
    ordinal: usize,
    outer_double_quoted: bool,
) -> Option<(usize, bool)> {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut in_double = outer_double_quoted;
    let mut seen = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if i + 1 < bytes.len() {
                    let ch = raw[i + 1..].chars().next().unwrap();
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'\'' if !in_double => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    let ch = raw[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') && !in_double => {
                let (end, closed) = skip_diag_ansi_c(raw, i + 2);
                i = if closed { end + 1 } else { end };
            }
            b'$' if bytes.get(i + 1) == Some(&b'"') && !in_double => {
                in_double = true;
                i += 2;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if seen == ordinal {
                    return Some((i, in_double));
                }
                seen += 1;
                i = skip_diag_dollar_brace(raw, i + 2, in_double);
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') && bytes.get(i + 2) == Some(&b'(') => {
                i = skip_diag_dollar_paren(raw, i + 2);
            }
            b'$' if bytes.get(i + 1) == Some(&b'[') => {
                i = skip_diag_dollar_bracket(raw, i + 2);
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = skip_diag_dollar_paren(raw, i + 2);
            }
            b'`' => {
                i = skip_diag_backtick(raw, i + 1);
            }
            b'"' if !outer_double_quoted => {
                in_double = !in_double;
                i += 1;
            }
            _ => {
                let ch = raw[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
    }
    None
}

pub(in crate::executor) fn raw_dollar_brace_body_slice(
    raw: &str,
    dollar_offset: usize,
    in_double: bool,
) -> Option<&str> {
    let body_start = dollar_offset.checked_add(2)?;
    if raw.as_bytes().get(dollar_offset..body_start) != Some(b"${") {
        return None;
    }
    let end = skip_diag_dollar_brace(raw, body_start, in_double);
    if end > body_start && raw.as_bytes().get(end - 1) == Some(&b'}') {
        Some(&raw[body_start..end - 1])
    } else {
        None
    }
}

/// Compute the GNU `subst.c:10278` `report_error(_("%s: bad substitution"), string)`
/// word from the raw word token `raw` and the byte offset `dollar_offset` of
/// the failing `${` in `raw`.
///
/// GNU anchors:
/// - `parse.y:5305 read_token_word()`: preserves `'...'`, `"..."`, and `\x`
///   escapes (dropping only `\<newline>`), converts `$'...'` via `ansiexpand` +
///   `sh_single_quote`, and converts `$"..."` via `locale_expand` + `sh_mkdoublequoted`.
/// - `subst.c:11229 expand_word_internal()`: at top level passes `word->word`
///   to `param_expand` (`10464`) -> `parameter_brace_expand` (`9777`); when
///   entering `"..."` (`11687`), calls `string_extract_double_quoted` (`852`,
///   stripping outer `"` and `\"` -> `"`, keeping `\$`/`\\`/`\`/`\other`) and
///   expands that extracted segment as its own word.
pub(in crate::executor) fn bad_substitution_diagnostic_word_from_raw(
    raw: &str,
    dollar_offset: usize,
    outer_double_quoted: bool,
) -> String {
    if outer_double_quoted {
        return extract_double_quoted_diagnostic_segment(raw, true);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                    continue;
                }
                out.push('\\');
                if i + 1 < bytes.len() {
                    let ch = raw[i + 1..].chars().next().unwrap();
                    out.push(ch);
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'\'' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    let ch = raw[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
                out.push_str(&raw[start..i]);
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                let (end, closed) = skip_diag_ansi_c(raw, i + 2);
                if closed {
                    let decoded = crate::locale::decode_to_visible_text(
                        &crate::lexer::ansi::decode_ansi_c_quoted(&raw[i + 2..end]),
                    );
                    out.push_str(&sh_single_quote_for_diag(&decoded));
                    i = end + 1;
                } else {
                    out.push_str(&raw[i..]);
                    break;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'"') => {
                let seg_start = i + 2;
                let (seg_end, closed) = find_diag_double_quote_end(raw, seg_start);
                if dollar_offset >= seg_start && dollar_offset < seg_end {
                    return extract_double_quoted_diagnostic_segment(
                        &raw[seg_start..seg_end],
                        false,
                    );
                }
                out.push('"');
                for ch in raw[seg_start..seg_end].chars() {
                    out.push(ch);
                }
                if closed {
                    out.push('"');
                }
                i = if closed { seg_end + 1 } else { seg_end };
            }
            b'"' => {
                let seg_start = i + 1;
                let (seg_end, closed) = find_diag_double_quote_end(raw, seg_start);
                if dollar_offset >= seg_start && dollar_offset < seg_end {
                    return extract_double_quoted_diagnostic_segment(
                        &raw[seg_start..seg_end],
                        false,
                    );
                }
                out.push('"');
                let mut k = seg_start;
                while k < seg_end {
                    if bytes[k] == b'\\' && k + 1 < seg_end && bytes[k + 1] == b'\n' {
                        k += 2;
                        continue;
                    }
                    let ch = raw[k..].chars().next().unwrap();
                    out.push(ch);
                    k += ch.len_utf8();
                }
                if closed {
                    out.push('"');
                }
                i = if closed { seg_end + 1 } else { seg_end };
            }
            b'`' => {
                let end = skip_diag_backtick(raw, i + 1);
                out.push_str(&raw[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                let end = skip_diag_dollar_paren(raw, i + 2);
                out.push_str(&raw[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                let end = skip_diag_dollar_brace(raw, i + 2, false);
                out.push_str(&normalize_top_level_dollar_brace_for_diag(&raw[i..end]));
                i = end;
            }
            _ => {
                let ch = raw[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// The parameter-name terminator set GNU scans for in
/// `parameter_brace_expand` (subst.c:9808, the CASEMOD_TOGGLECASE spelling
/// `#%^,~:-=?+/@}` — config-top.h:113 enables the `~` arm in this build).
/// `}` ends the scan the same way in GNU's charlist.
const BRACE_NAME_TERMINATORS: &[u8] = b"#%^,~:-=?+/@}";

fn brace_name_terminator(byte: u8) -> bool {
    BRACE_NAME_TERMINATORS.contains(&byte)
}

fn is_variable_starter(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

/// general.c:288 `valid_identifier`: `legal_variable_starter` then
/// `legal_variable_name` (ASCII letters, digits, `_`).
fn valid_brace_identifier(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && is_variable_starter(bytes[0])
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// CSPECVAR — the single-character special parameters (mksyntax.c:232,
/// `@*#?-$!`; digits are covered by the all-digits arm).
fn brace_special_single(byte: u8) -> bool {
    matches!(byte, b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!')
}

/// VALID_INDIR_PARAM (subst.c:122): `@`/`*` always; `#`/`?` only outside
/// POSIX mode (rubash matches GNU's default build here).
fn brace_valid_indir_param(byte: u8) -> bool {
    matches!(byte, b'@' | b'*' | b'#' | b'?')
}

/// subst.c:791 `string_extract` with SX_VARNAME: `\X` pairs stay in the
/// name, a `[...]` subscript with a matching `]` is skipped whole, and the
/// scan stops at the first terminator (an unmatched `[` is an ordinary
/// character). Returns the extracted head slice.
pub(in crate::executor) fn brace_name_head(bytes: &[u8]) -> &[u8] {
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'[' => match brace_subscript_end(bytes, index) {
                Some(end) => index = end + 1,
                None => index += 1,
            },
            b if brace_name_terminator(b) => return &bytes[..index],
            _ => index += 1,
        }
    }
    &bytes[..index.min(bytes.len())]
}

/// GNU skipsubscript (subst.c:2186 -> skip_matched_pair, subst.c:2086)
/// with flags 0, the one scan behind both call sites here:
/// string_extract's SX_VARNAME subscript skip (subst.c:816) and
/// tokenize_array_reference's validity scan (arrayfunc.c:1318, via
/// valid_array_reference from valid_brace_expansion_word,
/// subst.c:7595). Brackets nest and `\X` pairs are units — and so are
/// quoted spans, backquote spans and `$(...)` / `${...}` constructs:
/// a `]` inside one of them is data, never the closer. (The previous
/// private scan here counted only backslash pairs and bracket depth,
/// so the quoted `]` of `m['x]y']` closed the subscript early and
/// every `${m['x]y']}` read died at this gate as a bad substitution —
/// rubash#2605 round 3. The scan itself is the shared port in
/// arrays/storage.rs, `skipsubscript_close`.)
fn brace_subscript_end(bytes: &[u8], open: usize) -> Option<usize> {
    skipsubscript_close(bytes, open)
}

/// GNU arrayfunc.c:1290 `valid_array_reference` on a name HEAD: an
/// identifier base followed by a well-formed `[subscript]` whose closing
/// `]` is the FINAL byte and whose subscript is non-empty. Quote-aware
/// through [`brace_subscript_end`] (skipsubscript). Junk after a
/// well-formed subscript (`v[0]x`) is not an array reference, so the caller
/// lands on the `bad substitution` default (rubash#758); the subscript
/// CONTENT is still validated by the indexed arms (`v[a` keeps its own
/// reporting).
fn valid_brace_array_reference(head: &[u8]) -> bool {
    let Some(open) = head.iter().position(|b| *b == b'[') else {
        return false;
    };
    if !valid_brace_identifier(&head[..open]) {
        return false;
    }
    match brace_subscript_end(head, open) {
        Some(end) => end + 1 == head.len() && end > open + 1,
        None => false,
    }
}

/// If `bytes` begins with a complete ANSI-C quoted literal `$'...'`,
/// return the index of its closing quote within `bytes` (backslash
/// escapes the next byte). rubash#1287.
pub(in crate::executor) fn ansi_c_literal_end(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&b'$') || bytes.get(1) != Some(&b'\'') {
        return None;
    }
    let mut index = 2;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'\'' => return Some(index),
            _ => index += 1,
        }
    }
    None
}

/// subst.c:7583 `valid_brace_expansion_word` minus its length arm: an array
/// reference is validated as `identifier[non-empty-subscript]` ending at the
/// `]` (subst.c:10042-10046 -> arrayfunc.c valid_array_reference), so
/// `v[0]x` fails the gate and takes the subst.c:10276 bad-substitution
/// default. Subscript CONTENT errors keep their current reporting in the
/// indexed-parameter arms (`x[a` stays deferred there).
fn valid_brace_gate_word(head: &[u8]) -> bool {
    if !head.is_empty() && head.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if head.len() == 1 && brace_special_single(head[0]) {
        return true;
    }
    if head.contains(&b'[') {
        return valid_brace_array_reference(head);
    }
    valid_brace_identifier(head)
}

/// subst.c:8244 `valid_length_expression` on the operand after `#`: empty
/// (`${#}`), a single special parameter (`${#!}`), all digits (`${#10}`),
/// an array reference (`${#a[7]}`), or an identifier (`${#PS1}`).
fn valid_length_operand(operand: &[u8]) -> bool {
    if operand.is_empty() {
        return true;
    }
    if operand.len() == 1 && brace_special_single(operand[0]) {
        return true;
    }
    if operand.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if operand.contains(&b'[') {
        return valid_brace_array_reference(operand);
    }
    valid_brace_identifier(operand)
}

/// GNU parameter_brace_expand subst.c:9777 `case ':'`: the substring operand
/// text handed to `verify_substring_values` must be non-empty. A body that
/// is exactly `<param>:` — `${v:}`, `${@:}`, `${v2:}`, `${!v:}` — is the
/// subst.c:10276 bad-substitution default, while `${v::}` (empty
/// offset/length pair), `${v: }` (space offset) and `${v:0:}` stay valid
/// (rubash#758). The check is anchored on the extracted name head, so a `:`
/// inside an operator word (`${v+a:}`) is never mistaken for the substring
/// separator.
fn braced_name_has_empty_substring_operand(name: &str) -> bool {
    let bytes = name.as_bytes();
    let head = brace_name_head(bytes);
    if !head.is_empty() {
        return head.len() + 1 == bytes.len() && bytes[head.len()] == b':';
    }
    // A single special-parameter lead (`${@:}`, `${*:}`) extracts an empty
    // head; the body is exactly `<special>:`.
    bytes.len() == 2 && brace_special_single(bytes[0]) && bytes[1] == b':'
}

/// GNU subst.c:9777 `parameter_brace_expand` name gate, mapped 1:1:
///
/// - subst.c:9800-9806: a `#` followed by an identifier starter extracts to
///   the closing `}` (terminators do not stop it), and subst.c:9929-9950
///   routes it to the length arm only when
///   `valid_length_expression` (subst.c:8244) accepts the operand —
///   `${#x:-y}` keeps its bad substitution.
/// - subst.c:9843-9853: when the scan stops at the first body character,
///   only the VALID_SPECIAL_LENGTH_PARAM leads (`-?#@`) are rebuilt from
///   that character plus the terminator-bounded remainder; any other lead
///   (`${}`, `${:-x}`, `${%x}`) keeps the empty name and fails the gate.
///   A rebuilt single character is the special parameter itself
///   (`${-}`, `${-?x}`); growth past it (`${-x}`, `${@x}`) is invalid.
/// - subst.c:9914: `!`-led names take the indirect path only when the next
///   byte is an identifier starter, a digit, or VALID_INDIR_PARAM; the
///   subst.c:9960-10021 early returns (`${!P*}` ending `*`/`@`, `${!A[@]}`
///   ending `]`) stay with their own arms, and everything else is gated on
///   the name after `!`.
/// - subst.c:10042-10046: the gate itself is `valid_brace_expansion_word`
///   (subst.c:7583) — all digits, a single special parameter, an array
///   reference, or an identifier. Everything else lands on the
///   subst.c:10276-10288 `bad substitution` default: `${(M)x}` (the zsh
///   form git-completion.bash guards behind `[[ -n $ZSH_VERSION ]]`),
///   `${x(M)}`, `${1a}`, `${x!}`, `${a\b}`, `${${x}}`, `${日本}`.
pub(in crate::executor) fn braced_name_is_bad_substitution(name: &str) -> bool {
    let bytes = name.as_bytes();

    // rubash#1287: `${#$'...'}` — a complete ANSI-C quoted literal as the
    // length operand. GNU subst.c parameter_brace_expand accepts it and
    // expands the length of the (unset) parameter, printing 0; the
    // sibling forms `${#$v}`, `${#$1}`, `${#$"..."}` and `${#'...'}`
    // stay bad substitutions in GNU too, so only the $'...' literal is
    // admitted here.
    if bytes.len() >= 2
        && bytes.first() == Some(&b'#')
        && ansi_c_literal_end(&bytes[1..]) == Some(bytes.len() - 2)
    {
        return false;
    }

    // `${#name}` with an identifier starter: whole-body length form.
    if bytes.first() == Some(&b'#') && bytes.get(1).is_some_and(|b| is_variable_starter(*b)) {
        return !valid_length_operand(&bytes[1..]);
    }

    // GNU parameter_brace_expand subst.c:9777 `case ':'`: a body that is
    // exactly `<param>:` has an empty substring operand — the subst.c:10276
    // bad-substitution default (`${v:}`, `${@:}`, `${v2:}`), while `${v::}`
    // and `${v: }` stay valid (rubash#758).
    if braced_name_has_empty_substring_operand(name) {
        return true;
    }

    let head = brace_name_head(bytes);
    if head.is_empty() {
        let Some(&lead) = bytes.first() else {
            return true; // `${}`
        };
        if !matches!(lead, b'-' | b'?' | b'#' | b'@') {
            return true; // `${%x}`, `${:=x}`: no fixup rebuilds these
        }
        let rest = brace_name_head(&bytes[1..]);
        let mut rebuilt = Vec::with_capacity(1 + rest.len());
        rebuilt.push(lead);
        rebuilt.extend_from_slice(rest);
        if rebuilt.len() == 1 {
            return false; // `${-}`, `${?}`, `${#}`, `${@}`
        }
        if rebuilt[0] == b'#' {
            return !valid_length_operand(&rebuilt[1..]); // `${#-}`, `${#10}`
        }
        return true; // `${-x}`, `${@x}`: invalid grown name
    }

    if head[0] == b'!' && head.len() >= 2 {
        let want_indir = is_variable_starter(head[1])
            || head[1].is_ascii_digit()
            || brace_valid_indir_param(head[1]);
        if !want_indir {
            return true; // `${!(M)x}`: gate sees the whole name
        }
        // `${!P*}` / `${!A[@]}` early returns: the terminator-bounded head
        // must run to the end of the body for the list/key forms.
        if head.len() == bytes.len() {
            let last = head[head.len() - 1];
            if matches!(last, b'*' | b'@') && is_variable_starter(head[1]) {
                return false;
            }
            if last == b']' {
                return false;
            }
        }
        return !valid_brace_gate_word(&head[1..]);
    }

    !valid_brace_gate_word(head)
}

#[cfg(test)]
mod braced_name_gate_tests {
    use super::braced_name_is_bad_substitution;

    // Every row verified against WSL GNU Bash 5.3.0 (probe scripts under
    // target/issue-suites/results/eco-param-paren/): `bad substitution`
    // reports the word and abandons the command with status 1.
    #[test]
    fn invalid_names_are_gated() {
        for name in [
            "(M)x",      // zsh-ism (git-completion.bash:403)
            "(M)x:-def", // ...with an operator tail
            "x(M)",
            "x (y)", // a blank is not a terminator
            "",      // ${}
            ":-x",   // empty name before the operator
            "%x",    // no VALID_SPECIAL_LENGTH_PARAM lead
            ":=x",
            "1a", // not all digits, not an identifier
            "x!",
            r"a\b", // the escape pair stays in the name
            "${x}", // nested ${ is name text
            "-x",   // -x: rebuilt from `-`, grows invalid
            "@x",
            "!(M)x", // `!` without an indirect lead
            "#(M)x", // length of an invalid operand
            "#x:-y", // length scan runs to `}` (subst.c:9800-9806)
            "!P*-x", // `${!P*}` early return needs the `*` last
            "日本",  // names are ASCII
        ] {
            assert!(
                braced_name_is_bad_substitution(name),
                "expected bad substitution: {name:?}"
            );
        }
    }

    #[test]
    fn valid_names_pass_the_gate() {
        for name in [
            "x",
            "PATH",
            "_v1",
            "10",
            "1",
            "", // placeholder; "" is invalid (tested above)
            "-",
            "?",
            "#",
            "@",
            "*",
            "$",
            "!",   // single specials
            "-?x", // `-` then operator
            "#x",
            "#10",
            "#-",
            "#!",
            "#a[7]",
            "#BASH_REMATCH",
            "!ref",
            "!1",
            "!@",
            "!P*",
            "!P@",
            "!arr[@]",
            "!x[a]",
            "x:-def",
            "x:-",
            "x:=$(cmd)",
            "x:- (y)",
            "x-y",
            "x+word",
            "x[0]",
            "x[$((1+1))]",
            "x[(1)]",
            "arr[@]",
            "arr[*]",
            "x:1:2",
            "x//a/b",
            "x^^",
            "x~U",
            "x@Q",
            "x#a",
            "x%pat",
            "x:-$(echo sub)",
        ] {
            if name.is_empty() {
                continue;
            }
            assert!(
                !braced_name_is_bad_substitution(name),
                "unexpected bad substitution: {name:?}"
            );
        }
    }
}

#[cfg(test)]
mod expand_shell_words_tests {
    use crate::executor::Executor;

    // bashline.c:2982 shell_expand_line's expansion tail: expand_word
    // (which field-splits) + string_list. GNU oracle pins (`bash
    // 5.3.20`, M-C-e followed by C-x C-e to dump the buffer):
    //   VAR='a  b'; echo $VAR        -> "echo a b"
    //   VAR='a  b'; echo "$VAR"      -> "echo a  b"  (quotes removed)
    //   echo *                       -> "echo *"     (no globbing)
    //   echo $'x\ty'                 -> "echo x<TAB>y"
    #[test]
    fn unquoted_expansions_field_split_and_rejoin_with_one_space() {
        let mut executor = Executor::new();
        executor.set_env("NIU_T", "a  b");
        assert_eq!(executor.expand_shell_words("echo $NIU_T"), "echo a b");
    }

    #[test]
    fn quoted_expansions_keep_their_spacing() {
        let mut executor = Executor::new();
        executor.set_env("NIU_T", "a  b");
        assert_eq!(executor.expand_shell_words("echo \"$NIU_T\""), "echo a  b");
        assert_eq!(executor.expand_shell_words("echo '$NIU_T'"), "echo $NIU_T");
    }

    #[test]
    fn filename_globbing_is_not_part_of_word_expansion() {
        let executor = Executor::new();
        assert_eq!(executor.expand_shell_words("echo *"), "echo *");
        assert_eq!(
            executor.expand_shell_words("echo /definitely-no-such-dir-zzz/*"),
            "echo /definitely-no-such-dir-zzz/*"
        );
    }

    #[test]
    fn ansi_c_quoted_words_stay_one_field() {
        let executor = Executor::new();
        assert_eq!(executor.expand_shell_words("echo $'x\\ty'"), "echo x\ty");
    }

    #[test]
    fn ifs_controls_the_split_set() {
        let mut executor = Executor::new();
        executor.set_env("IFS", ":");
        executor.set_env("NIU_T", "a:b");
        assert_eq!(executor.expand_shell_words("echo $NIU_T"), "echo a b");
    }

    #[test]
    fn empty_line_stays_empty() {
        let executor = Executor::new();
        assert_eq!(executor.expand_shell_words(""), "");
    }
}
