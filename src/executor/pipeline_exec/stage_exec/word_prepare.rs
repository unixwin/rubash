//! Pipeline exit status and stage command/argument word preparation.

use super::*;

impl Executor {
    pub(in crate::executor) fn pipeline_exit_status(&self, statuses: &[i32]) -> i32 {
        if self.shell_state.env_vars.shell_option_enabled("pipefail") {
            return statuses
                .iter()
                .rev()
                .copied()
                .find(|status| *status != 0)
                .unwrap_or(0);
        }

        statuses.last().copied().unwrap_or(0)
    }

    /// GNU execute_simple_command: an unquoted expansion in the command word
    /// undergoes field splitting; the first resulting field is the command
    /// name and the remaining fields become arguments (`v="echo hi there";
    /// $v | cat` must run `echo hi there`, not look up a command named
    /// "echo hi there"; issue #68). The stage fast paths below dispatch on
    /// the raw first word, so materialize the split before dispatching.
    pub(super) fn split_pipeline_stage_command_word(
        &mut self,
        command: &CommandNode,
    ) -> CommandNode {
        if command.words.is_empty() {
            return command.clone();
        }
        let mut lead_idx = None;
        let mut fields = Vec::new();
        for (idx, word) in command.words.iter().enumerate() {
            if self.shell_state.parameter_bad_substitution.get()
                || self.parameter_assignment_failure.get()
                || self.shell_state.arithmetic_fatal_error.get()
                || self.shell_state.arithmetic_nonfatal_error.get()
                || self.shell_state.arithmetic_nounset_error.get()
                || self.no_closing_brace_failure.get()
            {
                return command.clone();
            }
            let raw = command
                .word_metadata
                .get(idx)
                .map(|metadata| metadata.raw.as_str());
            let word = if idx == 0 {
                crate::executor::command_prepare::strip_unquoted_command_word_escape(word, raw)
            } else {
                word
            };
            let expanded = self.expand_command_word(command, idx, word, raw);
            if !expanded.is_empty() {
                lead_idx = Some(idx);
                fields = expanded;
                break;
            }
        }
        let Some(lead_idx) = lead_idx else {
            return command.clone();
        };
        if lead_idx == 0 && fields.len() <= 1 {
            return command.clone();
        }
        let mut rebuilt = command.clone();
        let mut words = fields.clone();
        words.extend(command.words[lead_idx + 1..].iter().cloned());
        rebuilt.words = words;
        let mut metadata = Vec::with_capacity(rebuilt.words.len());
        for (index, field) in fields.iter().enumerate() {
            // The fields are already fully expanded; literal metadata with
            // the field text as its raw keeps downstream per-word expansion
            // idempotent for plain results, and seeding the stage word memo
            // prevents re-expanding any `$` or backtick inside the field.
            metadata.push(crate::parser::WordMetadata::literal(
                index,
                field.clone(),
                field.clone(),
            ));
            if let Some(map) = self.pipeline_stage_word_memo.borrow_mut().as_mut() {
                map.insert(
                    (index, field.clone(), Some(field.clone())),
                    vec![field.clone()],
                );
            }
        }
        for (tail_offset, metadata_entry) in
            command.word_metadata.iter().skip(lead_idx + 1).enumerate()
        {
            let mut entry = metadata_entry.clone();
            entry.word_index = fields.len() + tail_offset;
            metadata.push(entry);
        }
        rebuilt.word_metadata = metadata;
        rebuilt.word_kinds = std::iter::repeat_n(crate::lexer::TokenKind::Word, fields.len())
            .chain(command.word_kinds.iter().skip(lead_idx + 1).cloned())
            .collect();
        if command.word_start_lines.len() == command.words.len() {
            let head_line = command.word_start_lines[lead_idx];
            rebuilt.word_start_lines = std::iter::repeat_n(head_line, fields.len())
                .chain(command.word_start_lines[lead_idx + 1..].iter().copied())
                .collect();
        }
        rebuilt
    }

    pub(super) fn expand_stage_inline_word(
        &mut self,
        command: &CommandNode,
        index: usize,
        word: &str,
    ) -> String {
        if !word.contains('$') && !word.contains('`') {
            return self.expand_word(word);
        }
        let raw = command
            .word_metadata
            .get(index)
            .map(|metadata| metadata.raw.as_str());
        let memo_key = (
            index,
            word.to_string(),
            raw.map(std::string::ToString::to_string),
        );
        if let Some(cached) = self
            .pipeline_stage_word_memo
            .borrow()
            .as_ref()
            .and_then(|map| map.get(&memo_key).cloned())
        {
            return cached
                .iter()
                .map(|field| crate::executor::markers::decode_word_position_carriers(field))
                .collect::<Vec<_>>()
                .join(" ");
        }
        self.expand_word(word)
    }

    /// Expand a pipeline stage's argument words and apply pathname
    /// expansion.
    ///
    /// GNU execute_simple_command (execute_cmd.c) runs the full word
    /// expansion sequence on every pipeline element: parameter expansion,
    /// word splitting, then pathname expansion. This stage fast path
    /// expanded the words but never reached the pathname-expansion step,
    /// so `echo * | cat` handed echo the literal pattern `*` instead of
    /// the directory listing (probe 2026-09-09: top-level `echo *` is
    /// correct, every pipeline element is not).
    pub(super) fn expand_pipeline_stage_arg_words(
        &mut self,
        command: &CommandNode,
        first_index: usize,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for (offset, word) in command.words[first_index..].iter().enumerate() {
            // rubash#3499: GNU abandons the word list at the first
            // expansion failure (subst.c:4288-4296) — later words are
            // never expanded, so their command substitutions never run
            // and their diagnostics never print (same guard as #3019
            // in expand_command_words).
            if self.shell_state.parameter_bad_substitution.get() {
                break;
            }
            let index = offset + first_index;
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            for expanded in self.expand_command_word(command, index, word, raw) {
                // Argv materialization for a pipeline stage: GNU runs
                // dequote_word on every word leaving
                // expand_word_list_internal (subst.c:13219 -> 4865), so the
                // quote-data carriers (\x17 et al., the CTLESC port of
                // parse.y:5694-5706) become literal characters before the
                // word reaches argv or the glob expander. Without this a
                // pipeline word mixing an escaped quote with a live
                // backtick leaked \x17 (rubash#153 n26/n27).
                let expanded = crate::executor::markers::decode_word_position_carriers(&expanded);
                //  marks a fully quoted word and  a quoted tilde;
                // both stay literal, exactly as command_prepare does.
                if expanded.starts_with(STORAGE_WORD_PREFIX)
                    || expanded.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                {
                    out.push(unguard_pipeline_operand(&expanded));
                    continue;
                }
                // Quoted words (e.g. "*.txt") must not be glob-expanded.
                let metadata = command.word_metadata.get(index);
                if crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                    raw, metadata,
                ) {
                    out.push(unguard_pipeline_operand(&expanded));
                    continue;
                }
                let glob_pattern = raw
                    .and_then(glob::source_literal_glob_pattern)
                    .unwrap_or_else(|| expanded.clone());
                match glob::pathname_expand_word(
                    &glob_pattern,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    glob::PathnameExpansion::Matches(matches) => out.extend(matches),
                    glob::PathnameExpansion::NoMatch => {
                        out.push(unguard_pipeline_operand(&expanded))
                    }
                    // rubash#1540: failglob in a pipeline element was
                    // silently degraded to the literal word (no
                    // diagnostic, element ran, status 0). GNU's
                    // failglob_error (subst.c -> expand_word_error)
                    // reports and DISCARDs the element. Report through
                    // the same funnel the simple-command path uses and
                    // latch the pending; the stage wrapper converts it
                    // to the element's (empty, 1) result. The replace
                    // guard keeps a second failing word in the same
                    // stage from printing again — GNU abandons the
                    // word list at the first failure.
                    glob::PathnameExpansion::Fail(pattern) => {
                        if !self.evalerror_failglob_pending.replace(true) {
                            self.report_failglob(&pattern);
                        }
                        out.push(unguard_pipeline_operand(&expanded))
                    }
                }
            }
            // rubash#3499: this word's expansion raised the
            // bad-substitution verdict — the element is discarded, so
            // drop every argument gathered so far: a pre-failure
            // `file` in `rm file ${-x}` must not reach the command
            // (its side effect survives no harvest). The loop-top
            // guard above guarantees the verdict was clear when this
            // word started, so a set value here is this word's own.
            if self.shell_state.parameter_bad_substitution.get() {
                return Vec::new();
            }
        }
        out
    }
}
