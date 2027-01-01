use super::*;
use crate::executor::arrays::array_values;
use crate::executor::assignment_helpers::assoc_entries;
use crate::executor::expand_braced_ops::split_once_outside_subscript_str;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use crate::executor::parameter_core::word_contains_current_shell_command_substitution;

mod fatal_and_frames;
mod indirect_and_validation;
mod nested_prescan;
mod nounset;
mod scan_clean;
mod scan_helpers;

pub(in crate::executor) use scan_helpers::word_has_unquoted_glob_meta;
use scan_helpers::{
    clean_integer_literal_subscript, leading_reference_subscript, mask_nonlocal_expansion_spans,
    next_quoted_parameter_expansion_start_in_context, parameter_reference_len,
    parse_special_assignment_operator, speculative_arithmetic_bodies, split_leading_array_ref,
};

/// The error pre-scan's verdict for one parameter name (rubash#2595 /
/// #2762): the simulated-binding table first, then the #2527 pure
/// probe. `Undecidable` means the verdict needs an evaluating fetch —
/// a subscript the pure probe cannot settle without executing it.
enum ScanValue {
    /// Unset (no value at all).
    Unset,
    /// Set to the given value (empty counts as null for `:?`).
    Set(String),
    /// Set, but the value is unknown (bound by a non-literal `:=` /
    /// `=` word the scan must not evaluate). Decides set-ness only.
    SetUnknown,
    /// No verdict without evaluating.
    Undecidable,
}

/// The outcome of adjudicating one `:?` / `?` span in the scan.
enum QuestionOutcome {
    /// The span does not error.
    NoError,
    /// The span errors (report it).
    Error,
    /// Pure (pipeline-admission) mode and the span is undecidable:
    /// count it as pending without evaluating anything.
    ProvisionalPending,
}

impl Executor {
    pub(in crate::executor) fn parameter_assignment_error(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, &'static str)> {
        for word in &cmd.words {
            if let Some(error) = self.parameter_assignment_error_in_word(word) {
                return Some(error);
            }
        }
        for value in cmd.assignment_values() {
            if let Some(error) = self.parameter_assignment_error_in_word(value) {
                return Some(error);
            }
        }
        None
    }

    pub(in crate::executor) fn parameter_assignment_error_in_word(
        &self,
        word: &str,
    ) -> Option<(String, &'static str)> {
        // This pass diagnoses assignment operators only (subst.c:10346,
        // 10404). A plain read can still fail nounset in its own pass.
        if !word.contains('=') || !word.contains('$') {
            return None;
        }
        // rubash#1597: the bad-array-subscript class is adjudicated by
        // the shared helper below (also consulted by the word scan
        // behind for-list / case / [[ ]] positions); the
        // readonly/positional arms keep their own loop further down.
        if let Some(name) = self.bad_array_subscript_assignment_in_word(word) {
            return Some((name, "bad array subscript"));
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // rubash#1542: fragments inside a command-substitution span
        // belong to the substitution's child (subst.c:7143
        // command_substitute) — the child's own commands are scanned
        // when they run. This textual pre-scan of the ENCLOSING word
        // must not claim them: `x=$(echo ${v:=x})` reported the child's
        // failure against the parent command and discarded it at the
        // top level. Mask substitution/backtick/single-quoted spans
        // before scanning (positions preserved).
        let masked;
        let word = if word.contains("$(") || word.contains('`') || word.contains('\'') {
            masked = mask_nonlocal_expansion_spans(word);
            &masked
        } else {
            word
        };
        let mut rest = word;
        while let Some(start) = rest.find("${") {
            let after_start = &rest[start + 2..];
            let end = matching_parameter_brace(after_start)?;
            let inner = &after_start[..end];
            if let Some((name, require_non_empty)) = parse_parameter_assignment_operator(inner) {
                // GNU only reports when the assignment is actually
                // attempted against an unassignable target — check the
                // (subscript-free) target first so `${a[$((i++))]:=x}` on
                // a normal array does not evaluate the subscript here at
                // all; param_expand's single array_expand_index does it
                // once during the real expansion.
                let is_positional = name.parse::<usize>().is_ok_and(|index| index > 0);
                let target = parse_array_subscript(name)
                    .map(|(array_name, _)| array_name.to_string())
                    .unwrap_or_else(|| {
                        self.nameref_target_name(name)
                            .unwrap_or_else(|| name.to_string())
                    });
                let readonly = is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &target);
                // GNU subst.c:8153 (parameter_brace_expand_rhs): the
                // `=`/`:=` bind tests ASSIGN_DISALLOWED — an att_noassign
                // target (variables.h:243) fails exactly like a readonly
                // one (EX_BADUSAGE pre-set, expand_wdesc_error DISCARD)
                // except that bind_variable_internal prints nothing for
                // noassign (variables.c:3130/3152 diagnose only
                // readonly). The empty message encodes that silent
                // class: consumers skip the diagnostic line and keep
                // the class-2 status (rubash#2369). Readonly is tested
                // first — a user-marked readonly carrier reports
                // err_readonly in GNU too.
                let noassign =
                    !readonly && is_live_noassign_bash_array(&self.shell_state.env_vars, &target);
                if (is_positional || readonly || noassign)
                    && self.parameter_assignment_required(name, require_non_empty)
                {
                    if is_positional {
                        return Some((format!("${name}"), "cannot assign in this way"));
                    }
                    if readonly {
                        return Some((target, "readonly variable"));
                    }
                    return Some((target, ""));
                }
            } else if let Some((name, require_non_empty)) = parse_special_assignment_operator(inner)
            {
                // GNU subst.c:10404-10410: `=` / `:=` on a special parameter
                // (`!`, `@`, `*`) with the parameter unset (or null for `:=`)
                // reports "$X: cannot assign in this way" and returns
                // &expand_wdesc_error (non-fatal DISCARD, subst.c:4296).
                // #, $, ?, -, 0 are always set, so only !/@/* reach the error
                // path. parse_parameter_assignment_operator rejects these
                // names, and without this branch `${!=x}` fell into the
                // indirect-expansion scanner and misreported "bad
                // substitution" while `${@=x}` expanded silently empty.
                if self.special_assignment_required(name, require_non_empty) {
                    return Some((format!("${name}"), "cannot assign in this way"));
                }
            }
            rest = &after_start[end + 1..];
        }
        None
    }

    /// rubash#1597: the name (as written) of a triggered `=` / `:=`
    /// whose left-hand side is the all-elements spelling (`name[@]` /
    /// `name[*]`) on a base that is NOT an associative array. GNU
    /// parameter_brace_expand's `case '='` (subst.c:10346) hands the
    /// RHS to parameter_brace_expand_rhs (subst.c:8096) with the
    /// subscript text still attached, and the bind fails with
    /// `name[@]: bad array subscript` (EX_BADUSAGE). The one legal
    /// base is an associative array, where the literal "@" / "*" text
    /// is just a key. The trigger test is the operator's own set/null
    /// test over the joined elements (parameter_assignment_required),
    /// so a set array whose elements are non-null never reaches the
    /// bind. Shared by the simple-command pre-scan and the word scan
    /// behind for-list / case / [[ ]] positions
    /// (parameter_expansion_error_in_word_context).
    pub(in crate::executor) fn bad_array_subscript_assignment_in_word(
        &self,
        word: &str,
    ) -> Option<String> {
        if !word.as_bytes().contains(&b'$') || !word.contains('=') {
            return None;
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // Same #1542 masking discipline as the sibling scan: fragments
        // inside a command-substitution span belong to the child.
        let masked;
        let word = if word.contains("$(") || word.contains('`') || word.contains('\'') {
            masked = mask_nonlocal_expansion_spans(word);
            &masked
        } else {
            word
        };
        let mut rest = word;
        while let Some(start) = rest.find("${") {
            let after_start = &rest[start + 2..];
            let end = matching_parameter_brace(after_start)?;
            let inner = &after_start[..end];
            if let Some((name, require_non_empty)) = parse_parameter_assignment_operator(inner) {
                if let Some(base) = name
                    .strip_suffix("[@]")
                    .or_else(|| name.strip_suffix("[*]"))
                {
                    let resolved_base = self
                        .nameref_target_name(base)
                        .unwrap_or_else(|| base.to_string());
                    let base_is_assoc =
                        is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved_base);
                    if !base_is_assoc && self.parameter_assignment_required(name, require_non_empty)
                    {
                        return Some(name.to_string());
                    }
                }
            }
            rest = &after_start[end + 1..];
        }
        None
    }

    pub(in crate::executor) fn parameter_assignment_required(
        &self,
        name: &str,
        require_non_empty: bool,
    ) -> bool {
        match self.parameter_operator_value(name) {
            Some(value) => require_non_empty && value.is_empty(),
            None => true,
        }
    }

    /// GNU fatality condition for `=` / `:=` on a special parameter
    /// (subst.c:10404 path): the error fires only when the parameter is
    /// UNSET (`=`) or unset-or-null (`:=`). `!` is unset until the first
    /// background job; `@` / `*` are unset with zero positional parameters.
    fn special_assignment_required(&self, name: &str, require_non_empty: bool) -> bool {
        let is_set = match name {
            "!" => self.shell_state.last_background_pid.is_some(),
            "@" | "*" => !self.shell_state.positional_window().is_empty(),
            _ => true,
        };
        if require_non_empty {
            !is_set
                || self
                    .parameter_error_value(name)
                    .is_none_or(|value| value.is_empty())
        } else {
            !is_set
        }
    }

    /// GNU subst.c:8949 parameter_brace_transform returns
    /// &expand_param_fatal for an invalid `@xform` operator; subst.c:4296
    /// maps that to FORCE_EOF, so a noninteractive shell exits with status
    /// 1 instead of merely abandoning the command list like
    /// &expand_param_error (DISCARD) does. The scan reports this as a
    /// sentinel status that command_prepare translates to ExitCode(1).
    pub(in crate::executor) const FATAL_PARAMETER_EXPANSION_STATUS: i32 = i32::MIN;

    /// rubash#1915: mask a command's recorded process-substitution
    /// spans out of a text the parent-side expansion-error scans are
    /// about to judge. GNU never expands a procsub body in the parent:
    /// the word walk extracts it verbatim (subst.c:1311
    /// extract_process_subst) and process_substitute (subst.c:6362)
    /// hands it to the child shell, whose own parse owns every `$`
    /// inside; the parent only ever sees the resulting /dev/fd word
    /// (subst.c:11366-11385 expand_word_internal). The parser records
    /// each real span with its verbatim target text (on the command
    /// node, and on a redirect target's word metadata), so replacing
    /// exactly those recorded spans — in recorded
    /// order, one occurrence each — removes precisely the child text
    /// and nothing else: look-alike text that is NOT a recorded span
    /// (e.g. a `<(...)`-shaped string inside double quotes, where the
    /// `$` stays a live parent reference) remains fully scanned.
    pub(in crate::executor) fn mask_recorded_process_substitutions<'a>(
        text: &'a str,
        spans: &[crate::parser::ProcessSubstitution],
    ) -> std::borrow::Cow<'a, str> {
        Self::mask_recorded_span_targets(
            text,
            spans
                .iter()
                .map(|substitution| substitution.target.as_str()),
        )
    }

    /// The masking core behind `mask_recorded_process_substitutions`,
    /// over bare span target texts: replace each recorded span — in
    /// recorded order, one occurrence each — with a single space, so
    /// the text a scan judges no longer contains the child body. The
    /// `[[ ]]` nounset scans hold only the recorded targets (paired
    /// with their word in `Executor::conditional_procsub_span_targets`)
    /// and enter here directly.
    pub(in crate::executor) fn mask_recorded_span_targets<'a, 't>(
        text: &'a str,
        targets: impl Iterator<Item = &'t str>,
    ) -> std::borrow::Cow<'a, str> {
        let mut masked: Option<String> = None;
        for target in targets {
            if target.is_empty() {
                continue;
            }
            let current: &str = masked.as_deref().unwrap_or(text);
            if current.contains(target) {
                masked = Some(current.replacen(target, " ", 1));
            }
        }
        masked.map_or(std::borrow::Cow::Borrowed(text), std::borrow::Cow::Owned)
    }

    pub(in crate::executor) fn mask_recorded_process_substitutions_preserving_len<'a>(
        text: &'a str,
        spans: &[crate::parser::ProcessSubstitution],
    ) -> std::borrow::Cow<'a, str> {
        Self::mask_recorded_span_targets_preserving_len(
            text,
            spans
                .iter()
                .map(|substitution| substitution.target.as_str()),
        )
    }

    pub(in crate::executor) fn mask_recorded_span_targets_preserving_len<'a, 't>(
        text: &'a str,
        targets: impl Iterator<Item = &'t str>,
    ) -> std::borrow::Cow<'a, str> {
        let mut masked: Option<String> = None;
        for target in targets {
            if target.is_empty() {
                continue;
            }
            let current: &str = masked.as_deref().unwrap_or(text);
            if let Some(pos) = current.find(target) {
                let mut buf = String::with_capacity(current.len());
                buf.push_str(&current[..pos]);
                for _ in 0..target.len() {
                    buf.push(' ');
                }
                buf.push_str(&current[pos + target.len()..]);
                masked = Some(buf);
            }
        }
        masked.map_or(std::borrow::Cow::Borrowed(text), std::borrow::Cow::Owned)
    }

    pub(in crate::executor) fn parameter_expansion_error(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, String, i32)> {
        // rubash#2595/#2762: one scan call, one simulated walk — fresh
        // simulated bindings and an empty subscript carry.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        // rubash#2558: this pre-scan is a verdict-only pass layered over
        // the real expansion (GNU's single fetch is subst.c:9777
        // parameter_brace_expand). Isolate the deferred subscript writes
        // it queues: roll them back when the scan finds no error, so the
        // real expansion evaluates each subscript exactly once; keep
        // them when it reports one, because the command then aborts and
        // the scan's evaluation is the only one that will ever run.
        let mark = Self::scan_pending_writes_mark();
        let verdict = self.parameter_expansion_error_scanned(cmd);
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    fn parameter_expansion_error_scanned(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, String, i32)> {
        // GNU execute_arith_command owns the whole expansion verdict for an
        // arithmetic command: expand_arith_string (param_expand) reports
        // `<body>: bad substitution` for an unterminated `${` in the body
        // (rubash#533) and expr.c raises nounset itself, so the generic
        // word pre-scan — which models read_token_word's `${` pairing —
        // must not re-judge arithmetic body text where a `$`-`{` is
        // literal (parse.y parse_matched_pair P_ARITH).
        if cmd.arithmetic_command.is_some() {
            return None;
        }
        // rubash#319: GNU expands a command's words left-to-right
        // (subst.c:11229 expand_word_internal drives each word through
        // expand_word_list_internal order), and inside a word every
        // command substitution is forked as the walk reaches it
        // (subst.c:7143 command_substitute). By the time a later unbound
        // parameter raises the nounset fatal, every comsub to its left —
        // across the whole word list — already produced its side effects
        // (child stderr, files, ...): `w=$(echo hi >&2)${nope}` under
        // set -u prints the child's `hi` BEFORE `nope: unbound variable`.
        // The pre-scan cannot interleave, but it honors the order: walk
        // words and assignments left-to-right collecting comsub bodies,
        // and when the unbound hit comes, execute the collected prefix
        // bodies before reporting the fatal.
        let nounset = self.shell_state.env_vars.shell_option_enabled("nounset");
        if nounset {
            let mut prefix_comsubs: Vec<String> = Vec::new();
            let scan = |text: &str, prefix: &mut Vec<String>| {
                let (unbound, bodies) = self.nounset_unbound_parameter_with_comsubs(text);
                prefix.extend(bodies);
                unbound
            };
            for word in &cmd.words {
                let masked =
                    Self::mask_recorded_process_substitutions(word, &cmd.process_substitutions);
                if let Some(name) = scan(&masked, &mut prefix_comsubs) {
                    for body in &prefix_comsubs {
                        self.expand_command_substitution(body);
                    }
                    let (name, message) = self.nounset_unbound_diagnostic(name);
                    return Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS));
                }
            }
            for value in cmd.assignment_values() {
                let masked =
                    Self::mask_recorded_process_substitutions(value, &cmd.process_substitutions);
                if let Some(name) = scan(&masked, &mut prefix_comsubs) {
                    for body in &prefix_comsubs {
                        self.expand_command_substitution(body);
                    }
                    let (name, message) = self.nounset_unbound_diagnostic(name);
                    return Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS));
                }
            }
        }
        // niubash#993 §1: the nounset pass just recorded every `:=`/`=`
        // bind it passed so a later `$name` fragment adjudicated the
        // evolved state; the per-word `${...}` walk below re-records
        // each fragment as it reaches it, so the table must restart
        // empty — otherwise a `:?` earlier in the list would see a
        // later fragment's bind.
        crate::executor::expand_braced_indices::scan_sim_clear();
        // Fast exit: when `set -u` is off and no word or assignment carries
        // both `$` and `{` (necessary for any `${...}` span, even after
        // brace expansion), no word or assignment in this command can trigger
        // a parameter expansion error in this scan.
        let has_dollar_brace = cmd.words.iter().chain(cmd.assignment_values()).any(|text| {
            let bytes = text.as_bytes();
            bytes.contains(&b'$') && bytes.contains(&b'{')
        }) || cmd
            .word_metadata
            .iter()
            .map(|m| m.raw.as_str())
            .chain(cmd.assignment_raws.iter().map(String::as_str))
            .any(|raw| {
                let bytes = raw.as_bytes();
                bytes.contains(&b'$') && bytes.contains(&b'{')
            });
        if !nounset && (!has_dollar_brace || self.command_braces_cannot_fail(cmd)) {
            return None;
        }
        // Checked for the command as a whole: a bind recorded by one word
        // can change the verdict of a later one.
        if !nounset
            && cmd.process_substitutions.is_empty()
            && cmd
                .words
                .iter()
                .chain(cmd.assignment_values())
                .chain(cmd.word_metadata.iter().map(|m| &m.raw))
                .chain(cmd.assignment_raws.iter())
                .all(|text| scan_clean::scan_cannot_report(text))
        {
            return None;
        }
        // rubash#4323: the fragment walk's per-body arithmetic
        // verdict exists only to record simulated binds for later
        // judgments of this same scan — `${...}` fragment verdicts,
        // or (under `set -u`) later words' nounset adjudication.
        // When neither can occur, the verdict's clone + evaluate +
        // diff is discarded work on every command that merely
        // contains a `$((...))`; skip it for the whole command.
        let walk_records_arith_writes = self.shell_state.env_vars.shell_option_enabled("nounset")
            || cmd
                .words
                .iter()
                .chain(cmd.assignment_values())
                .any(|text| text.contains("${"));
        let mut seen_comsub = false;
        for (index, word) in cmd.words.iter().enumerate() {
            let raw = cmd
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str())
                .filter(|raw| !raw.is_empty());
            let masked =
                Self::mask_recorded_process_substitutions(word, &cmd.process_substitutions);
            // rubash#4068: a comsub to the left of — or inside — this
            // word means the scan must not adjudicate a pure bad
            // substitution here: GNU's left-to-right expansion runs the
            // comsub first and reports the bad fragment itself, so the
            // verdict defers to the real expansion.
            let has_comsub = masked.contains("$(")
                || masked.contains('`')
                || word_contains_current_shell_command_substitution(&masked);
            if cmd.process_substitutions.is_empty()
                && !word.starts_with(STORAGE_WORD_PREFIX)
                && raw.is_some_and(|raw_text| raw_text.contains('{'))
                && self.is_brace_expand_enabled()
            {
                if let Some(raw_text) = raw {
                    let braced = crate::expand::braces::expand_braces_tagged(raw_text);
                    if braced.len() > 1 {
                        for product in &braced {
                            let cooked = crate::lexer::quotes::remove_shell_quotes_with_posix(
                                &product.text,
                                self.posix_mode_enabled(),
                            );
                            let (error, deferred) = self
                                .parameter_expansion_error_in_word_with_raw_and_defer(
                                    &cooked,
                                    Some(&product.text),
                                    seen_comsub || has_comsub,
                                );
                            if deferred {
                                return None;
                            }
                            if let Some(error) = error {
                                return Some(error);
                            }
                        }
                        if has_comsub {
                            seen_comsub = true;
                        }
                        continue;
                    }
                }
            }
            let masked_raw = raw.map(|raw_text| {
                Self::mask_recorded_process_substitutions_preserving_len(
                    raw_text,
                    &cmd.process_substitutions,
                )
            });
            let raw_ctx = match (raw, masked_raw.as_deref()) {
                (Some(display_raw), Some(scan_raw)) => Some(ScanRawContext {
                    display_raw,
                    scan_raw,
                    outer_double_quoted: false,
                }),
                _ => None,
            };
            // rubash#4519: check the quote-preserving raw text when available
            // and avoid materializing the full Cartesian product just to test
            // whether any brace group expands.
            let brace_scan = masked_raw.as_deref().unwrap_or(&masked);
            let has_braces = self.is_brace_expand_enabled()
                && brace_scan.contains('{')
                && crate::expand::braces::has_brace_expansion(brace_scan);
            let (error, deferred) = self
                .parameter_expansion_error_in_word_context_with_raw_and_defer(
                    &masked,
                    true,
                    raw_ctx,
                    seen_comsub || has_comsub || has_braces,
                    true,
                    walk_records_arith_writes,
                );
            if deferred {
                return None;
            }
            if let Some(error) = error {
                return Some(error);
            }
            if has_comsub {
                seen_comsub = true;
            }
        }
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        for (index, value) in cmd.assignment_values().enumerate() {
            let raw = raws_aligned
                .then(|| cmd.assignment_raws[index].as_str())
                .filter(|raw| !raw.is_empty());
            let masked =
                Self::mask_recorded_process_substitutions(value, &cmd.process_substitutions);
            let has_comsub = masked.contains("$(")
                || masked.contains('`')
                || word_contains_current_shell_command_substitution(&masked);
            let masked_raw = raw.map(|raw_text| {
                Self::mask_recorded_process_substitutions_preserving_len(
                    raw_text,
                    &cmd.process_substitutions,
                )
            });
            let raw_ctx = match (raw, masked_raw.as_deref()) {
                (Some(display_raw), Some(scan_raw)) => Some(ScanRawContext {
                    display_raw,
                    scan_raw,
                    outer_double_quoted: false,
                }),
                _ => None,
            };
            let (error, deferred) = self
                .parameter_expansion_error_in_word_context_with_raw_and_defer(
                    &masked,
                    true,
                    raw_ctx,
                    seen_comsub || has_comsub,
                    true,
                    walk_records_arith_writes,
                );
            if deferred {
                return None;
            }
            if let Some(error) = error {
                return Some(error);
            }
            if has_comsub {
                seen_comsub = true;
            }
        }

        None
    }

    /// Side-effect-free detection twin of `parameter_expansion_error` plus
    /// the heredoc/here-string gate (`parameter_heredoc_expansion_error`):
    /// true when executing this command through the full simple-command
    /// path would report a word-expansion error. The reporting entry point
    /// cannot be probed speculatively — its nounset arm executes the
    /// collected comsub prefix bodies for their side effects — so the
    /// concurrent-pipeline admission (pipeline_exec.rs) asks this pure
    /// question instead and declines to the sequential stage executor,
    /// whose own gates then report the error exactly once (rubash#1130:
    /// a pipeline element's here-string skipped the nounset check on both
    /// the concurrent path and, for the heredoc family, the stage path).
    pub(in crate::executor) fn parameter_expansion_error_pending(&self, cmd: &CommandNode) -> bool {
        // rubash#2595: the admission predicate is side-effect-free, so
        // its scan runs in pure mode — an undecidable `:?` span counts
        // as pending (decline the fast path) instead of being evaluated.
        let _pure = crate::executor::expand_braced_indices::ScanPureGuard::new();
        // niubash#993 §1: the nounset walks below now record `:=`/`=`
        // binds as they pass them — start from a fresh table so a
        // previous scan's records never adjudicate this command.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        if cmd.arithmetic_command.is_some() {
            return false;
        }
        if self.parameter_heredoc_expansion_error(cmd).is_some() {
            return true;
        }
        if self.shell_state.env_vars.shell_option_enabled("nounset") {
            for text in cmd.words.iter().chain(cmd.assignment_values()) {
                let masked =
                    Self::mask_recorded_process_substitutions(text, &cmd.process_substitutions);
                let (unbound, _bodies) = self.nounset_unbound_parameter_with_comsubs(&masked);
                if unbound.is_some() {
                    return true;
                }
            }
        }
        cmd.words.iter().chain(cmd.assignment_values()).any(|word| {
            let masked =
                Self::mask_recorded_process_substitutions(word, &cmd.process_substitutions);
            self.parameter_expansion_error_in_word_isolated(&masked)
                .is_some()
        })
    }

    /// rubash#1540: side-effect-free prediction of the two DISCARD
    /// classes the textual pre-scan above cannot see — an arithmetic
    /// expansion error (the scan never evaluates `$(( ))`) and a
    /// failglob failure (pathname expansion depends on the live
    /// directory). Used only as concurrent-pipeline admission, beside
    /// `parameter_expansion_error_pending`: GNU forks every pipeline
    /// element and expands its words exactly once inside the child
    /// (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
    /// -> subst.c:11229 expand_word_internal), so a member predicted
    /// to fail must decline the fast path BEFORE any speculative
    /// expansion prints — the sequential stage executor then reports
    /// the error exactly once, with the element's own status. A false
    /// hit only costs the fast path; the sequential path is always
    /// semantically complete.
    pub(in crate::executor) fn pipeline_member_arith_failglob_risk(
        &self,
        cmd: &CommandNode,
    ) -> bool {
        if cmd.arithmetic_command.is_some() {
            return false;
        }
        // Evaluate each command-substitution-free `$((...))` body
        // against the current environment on the evaluator's scratch
        // clone (its writes are dropped): the same verdict the real
        // expansion would reach for state-independent bodies
        // (division by zero, bad literals, syntax errors). Bodies
        // containing `$(`/backticks are skipped — GNU runs the
        // substitution as the expansion walk reaches it (subst.c:7143
        // command_substitute), which a pure probe must not do; the
        // stage-spec latch net in pipeline_exec covers those instead.
        let mut texts: Vec<&str> = cmd.words.iter().map(String::as_str).collect();
        texts.extend(cmd.assignment_values().map(String::as_str));
        for text in texts {
            for body in speculative_arithmetic_bodies(text) {
                // Probe mirrors the arithsub evalexp window: NULL
                // this_command_name (rubash#3295).
                let (value, _writes, _category) = {
                    let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                    crate::executor::arithmetic::eval_conditional_arith_value_categorized_with_writes(
                        &body,
                        &self.shell_state.env_vars,
                    )
                };
                if value.is_none() {
                    return true;
                }
            }
        }
        if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "failglob") {
            for (index, word) in cmd.words.iter().enumerate() {
                let text = cmd
                    .word_metadata
                    .get(index)
                    .map(|metadata| metadata.raw.as_str())
                    .unwrap_or(word.as_str());
                if word_has_unquoted_glob_meta(text) {
                    return true;
                }
            }
        }
        false
    }

    pub(in crate::executor) fn parameter_expansion_error_in_heredoc_body(
        &self,
        body: &str,
    ) -> Option<(String, String, i32)> {
        // rubash#2595/#2762: one scan call, one simulated walk.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        // rubash#2558: same deferred-write isolation as
        // `parameter_expansion_error` — a no-error heredoc pre-scan must
        // not leave its subscript evaluations queued for a second
        // application when the body really expands.
        let mark = Self::scan_pending_writes_mark();
        let verdict = self.parameter_expansion_error_in_heredoc_body_scanned(body);
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    fn parameter_expansion_error_in_heredoc_body_scanned(
        &self,
        body: &str,
    ) -> Option<(String, String, i32)> {
        if body.starts_with(crate::lexer::QUOTED_HEREDOC_MARKER) {
            return None;
        }
        let body = strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(body));
        // Heredoc bodies are raw text: quote characters are literal data
        // (redir.c heredoc expansion has no quote removal), so the scan must
        // keep treating every `${` as an expansion start.
        //
        // But the scan must run on the SAME escape-processed text the real
        // expansion walker sees (rubash#2486). GNU consumes `\x` atomically
        // in expand_word_internal's backslash branch (subst.c:11614-11661):
        // under Q_HERE_DOCUMENT (redir.c:374 heredoc_expand) the escape set is
        // CBSHDOC = `\ ` $ (syntax.h:27 slashify_in_here_document,
        // syntax.h:59; tflag selection subst.c:11628-11629), and the escaped
        // `$`/`` ` `` become CTLESC-protected data (subst.c:11659-11661
        // final else) — parameter expansion, and with it the nounset verdict,
        // is never entered for them. Scanning the RAW body let `\$PREFIX`
        // reach the nounset check as `$PREFIX` and report it unbound.
        // prepare_unquoted_heredoc_expansion is the one owner of that class:
        // `\$`→DATA_DOLLAR, `\``→DATA_BACKTICK, `\\`→DATA_BACKSLASH, so an
        // odd backslash run before `$`/`` ` `` can never open an expansion
        // here, while `\\$name` (collapsed `\` + real `$name`) still does.
        let prepared = super::command_input_scope::prepare_unquoted_heredoc_expansion(body);
        self.parameter_expansion_error_in_word_context(&prepared, false)
    }

    pub(in crate::executor) fn parameter_expansion_error_in_word_with_raw(
        &self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<(String, String, i32)> {
        let raw_ctx = raw.map(|raw_text| ScanRawContext {
            display_raw: raw_text,
            scan_raw: raw_text,
            outer_double_quoted: false,
        });
        self.parameter_expansion_error_in_word_context_with_raw(word, true, raw_ctx)
    }

    /// rubash#4068 defer twin of
    /// `parameter_expansion_error_in_word_with_raw` for the pre-scan's
    /// brace-product path.
    fn parameter_expansion_error_in_word_with_raw_and_defer(
        &self,
        word: &str,
        raw: Option<&str>,
        defer_bad_subst: bool,
    ) -> (Option<(String, String, i32)>, bool) {
        let raw_ctx = raw.map(|raw_text| ScanRawContext {
            display_raw: raw_text,
            scan_raw: raw_text,
            outer_double_quoted: false,
        });
        self.parameter_expansion_error_in_word_context_with_raw_and_defer(
            word,
            true,
            raw_ctx,
            defer_bad_subst,
            true,
            true,
        )
    }

    /// Top-level word-scan entry with the rubash#2558 deferred-write
    /// isolation of `parameter_expansion_error`: for callers that scan
    /// one word outside the simple-command pre-scan (here-strings,
    /// [[ ]] terms, for/select lists, the case subject, speculative
    /// admission probes). Recursive scan calls (nested operator words,
    /// `:?` message words) must keep using
    /// `parameter_expansion_error_in_word` directly — they run inside
    /// an outer scan window whose sequencing they share.
    pub(in crate::executor) fn parameter_expansion_error_in_word_isolated(
        &self,
        word: &str,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_isolated_with_raw(word, None)
    }

    pub(in crate::executor) fn parameter_expansion_error_in_word_isolated_with_raw(
        &self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<(String, String, i32)> {
        // rubash#2595/#2762: one scan call, one simulated walk.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        // Posix mode keeps the scan here: it is what makes a readonly
        // assignment inside `${x:$((..))}` fatal in `case` and `[[`.
        if !self.shell_state.env_vars.shell_option_enabled("nounset")
            && !self.posix_mode_enabled()
            && scan_clean::scan_cannot_report(word)
            && raw.is_none_or(scan_clean::scan_cannot_report)
        {
            return None;
        }
        let mark = Self::scan_pending_writes_mark();
        let verdict = self.parameter_expansion_error_in_word_with_raw(word, raw);
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    /// Redirect-word companion to `parameter_expansion_error_in_word_isolated_with_raw`:
    /// `reject_invalid_redirects` already ran the masked `nounset` check
    /// (with recorded process-substitution and single-quoted spans masked),
    /// so skip the unmasked `nounset` arm here while keeping `:?`, bad
    /// substitution, and bad array subscript checks.
    pub(in crate::executor) fn parameter_expansion_error_in_redirect_word_with_raw(
        &self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<(String, String, i32)> {
        crate::executor::expand_braced_indices::scan_ctx_begin();
        let mark = Self::scan_pending_writes_mark();
        let raw_ctx = raw.map(|raw_text| ScanRawContext {
            display_raw: raw_text,
            scan_raw: raw_text,
            outer_double_quoted: false,
        });
        let verdict = self
            .parameter_expansion_error_in_word_context_with_raw_and_defer(
                word, true, raw_ctx, false, false, true,
            )
            .0;
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }
}

/// The body of the `$((...))` whose first `(` sits at `chars[open]`
/// (`chars[open + 1]` is the second), and the index just past its
/// closing `))`. Parentheses balance across the whole span (nested
/// groups and `$(...)` bodies included, `\x` escapes skipped); a span
/// that does not close with `))` (or never closes) yields None and the
/// caller keeps its plain text walk.
fn arith_expansion_body_at(chars: &[char], open: usize) -> Option<(String, usize)> {
    let mut depth = 0usize;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    if index < open + 3 || chars[index - 1] != ')' {
                        return None;
                    }
                    return Some((chars[open + 2..index - 1].iter().collect(), index + 1));
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// The `:?`/`?` diagnostic names the parameter as the lexer stored it
/// (subst.c:8216 parameter_brace_expand_error prints `name`, the text
/// parameter_brace_expand cut from the word). A `$(...)` inside that text
/// (a subscript) was replaced at read time by its print_comsub
/// serialization (parse.y:4451 parse_comsub -> parse.y:4632
/// print_comsub), so `${a[$(cmd >&2)]:?e}` reports `a[$(cmd 1>&2)]: e`
/// (rubash#3404). `parser_word` is the scan's `quote_aware` context: a
/// here-document body (the `false` context) is expanded at run time
/// without ever passing parse_comsub (redir.c:348 heredoc_expand ->
/// expand_string), so GNU reports its text raw (`q[$(cmd >&2)]: e`).
fn parameter_error_display_name(name: &str, parser_word: bool) -> String {
    if parser_word {
        super::print_comsub::canonicalize_comsub_spans(name)
    } else {
        name.to_string()
    }
}

#[derive(Clone, Copy)]
struct ScanRawContext<'a> {
    display_raw: &'a str,
    scan_raw: &'a str,
    outer_double_quoted: bool,
}

fn advance_scan_double_quote_state(text: &str, mut in_double: bool) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            0x11 => index += 2,
            0x13 | 0x14 | 0x17 | 0x18 | 0x1a | 0x1f => index += 1,
            b'\'' if !in_double => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\'' {
                    index += 1;
                }
                index += 1;
            }
            b'$' if bytes.get(index + 1) == Some(&b'\'') && !in_double => {
                index += 2;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                index += 2;
                let mut depth = 1usize;
                let mut single = false;
                let mut double = false;
                while index < bytes.len() {
                    let current = bytes[index];
                    if current == b'\\' && !single {
                        index += 2;
                        continue;
                    }
                    match current {
                        b'\'' if !double => single = !single,
                        b'"' if !single => double = !double,
                        b'(' if !single && !double => depth += 1,
                        b')' if !single && !double => {
                            depth -= 1;
                            if depth == 0 {
                                index += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
            b'`' => {
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'`' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'"' => {
                in_double = !in_double;
                index += 1;
            }
            _ => index += 1,
        }
    }
    in_double
}
