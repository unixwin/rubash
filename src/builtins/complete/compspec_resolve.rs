//! Compspec resolution and progcomp_alias rebuild helpers for `complete`.

use std::collections::HashMap;

use crate::builtins::alias::Alias;

use super::word_split::tokenize_completion_region;
use super::{CompletionRegistry, Compspec};

/// Which compspec governs a completion, if any (bashline.c
/// attempt_shell_completion): the command's own registration first; the
/// `-D` default compspec when the command has none; the `-E` compspec only
/// for completion attempted on an empty line, where `-D` serves as its
/// fallback and `-I` as the last resort (bashline.c:1785-1792 — the
/// post-chain INITIALWORD arm runs when the EMPTYCMD call found
/// nothing). Completing the first word itself is command-name completion —
/// no compspec applies, except `-I` (bashline.c:1682 loads it
/// unconditionally; `-D` never governs the command word). (Probed
/// against GNU bash 5.3.20: a `-D` hook fires for argument words of an
/// unregistered command and for the empty line, an `-E` hook fires only
/// for the empty line, and neither fires for a non-empty first word or
/// for argument words outside its class.)
pub(crate) fn resolve_compspec<'a>(
    specs: &'a CompletionRegistry,
    words: &[String],
    cur_idx: usize,
    aliases: &HashMap<String, Alias>,
    progcomp_alias: bool,
) -> Option<&'a Compspec> {
    if words.is_empty() {
        // rubash#2856 (B5-11, W3): the empty-line arm is -E, then -D
        // (pcomplete.c's DEFAULTCMD fallback inside
        // programmable_completions), then -I (the bashline.c
        // post-chain arm, which runs when the EMPTYCMD call found
        // nothing and the position is a command position).
        return specs
            .get("-E")
            .or_else(|| specs.get("-D"))
            .or_else(|| specs.get("-I"));
    }
    if cur_idx == 0 {
        // The -I (initial word) compspec GOVERNS command-word
        // completion: bashline.c:1682 loads iw_compspec =
        // progcomp_search(INITIALWORD) unconditionally at the start of
        // attempt_completion, and bashline.c:1785-1792 runs it for the
        // command word when no command-specific spec matched (there
        // is no command name to match yet). Returning None here made
        // -I dead configuration (rubash#2571); without an -I spec the
        // host's built-in command completion still applies.
        return specs.get("-I");
    }
    resolve_command_compspec(specs, &words[0], aliases, progcomp_alias)
}

/// Verbatim-then-basename lookup (pcomplete.c programmable_completions
/// steps 1-2): the command as typed, then — when it contains a `/` —
/// its basename.
fn lookup_command_compspec<'a>(specs: &'a CompletionRegistry, cmd: &str) -> Option<&'a Compspec> {
    if let Some(cs) = specs.get(cmd) {
        return Some(cs);
    }
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    if base != cmd && !base.is_empty() {
        return specs.get(base);
    }
    None
}

/// GNU's retry chain for the command word (pcomplete.c:1567+
/// programmable_completions), when the verbatim lookup misses:
/// basename retry, then the -D default, then — only with
/// `shopt -s progcomp_alias` — the alias retry: the line is rebuilt
/// with the alias value and the whole lookup restarts from the alias
/// value's first word (delimiters per bashline.c's skip_to_delim set
/// `"()<>&;| \t\n"`), with the lastcs guard becoming a visited set so
/// an alias cycle cannot spin. This chain was missing entirely, so a
/// spec registered for `git` never governed `/usr/bin/git …` or an
/// alias of git (rubash#2574).
fn resolve_command_compspec<'a>(
    specs: &'a CompletionRegistry,
    ocmd: &str,
    aliases: &HashMap<String, Alias>,
    progcomp_alias: bool,
) -> Option<&'a Compspec> {
    if let Some(cs) = lookup_command_compspec(specs, ocmd) {
        return Some(cs);
    }
    if let Some(cs) = specs.get("-D") {
        return Some(cs);
    }
    if !progcomp_alias {
        return None;
    }
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    visited.insert(ocmd.to_string());
    let mut current = ocmd;
    loop {
        let alias = aliases.get(current)?;
        let hop = alias_value_first_word(&alias.value);
        if hop.is_empty() || !visited.insert(hop.to_string()) {
            return None;
        }
        if let Some(cs) = lookup_command_compspec(specs, hop) {
            return Some(cs);
        }
        current = hop;
    }
}

/// The first word of an alias value, the way GNU's
/// programmable_completions rebuilds the command word after an alias
/// expansion (bashline.c: skip leading blanks with skip_to_delim over
/// `" \t"`, then take characters until the first shell delimiter in
/// `"()<>&;| \t\n"`).
fn alias_value_first_word(value: &str) -> &str {
    let trimmed = value.trim_start_matches([' ', '\t']);
    let end = trimmed
        .find(['(', ')', '<', '>', '&', ';', '|', ' ', '\t', '\n'])
        .unwrap_or(trimmed.len());
    &trimmed[..end]
}

/// The rebuilt command context after an alias hop governed the
/// resolution (rubash#2610): GNU's programmable_completions splices
/// the alias value into pcomp_line in place of the command word and
/// restarts the whole lookup, so the governing spec's generators run
/// against the REBUILT line — build_arg_list (pcomplete.c:1004)
/// hands the rebuilt first word as $1, and bind_compfunc_variables
/// binds COMP_WORDS / COMP_CWORD / COMP_LINE from the rebuilt text.
/// `words` is the rebuilt segment word list, `line` the rebuilt
/// segment text, and `point` the segment point shifted by the total
/// length difference (pcomp_ind += lendiff per hop).
#[derive(Debug, Clone)]
pub(crate) struct RebuiltCommandLine {
    pub(crate) words: Vec<String>,
    pub(crate) line: String,
    pub(crate) point: usize,
}

/// [`resolve_compspec`] plus the alias-hop rebuild context: when the
/// governing spec was reached through the progcomp_alias retry chain,
/// the second element carries the rebuilt command line the spec's
/// -F/-C generators must be bound with. All other arms (verbatim /
/// basename / -D / -E / -I) bind the line as typed and yield None.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_compspec_with_rebuild<'a>(
    specs: &'a CompletionRegistry,
    words: &[String],
    cur_idx: usize,
    aliases: &HashMap<String, Alias>,
    progcomp_alias: bool,
    segment_line: &str,
    segment_point: usize,
    wordbreaks: &str,
) -> Option<(&'a Compspec, Option<RebuiltCommandLine>)> {
    if words.is_empty() || cur_idx == 0 {
        return resolve_compspec(specs, words, cur_idx, aliases, progcomp_alias)
            .map(|cs| (cs, None));
    }
    let ocmd = words[0].as_str();
    if let Some(cs) = lookup_command_compspec(specs, ocmd) {
        return Some((cs, None));
    }
    if let Some(cs) = specs.get("-D") {
        return Some((cs, None));
    }
    if !progcomp_alias {
        return None;
    }
    // The alias retry chain, tracked over the word list and the
    // segment text so a governing hop can hand the rebuilt line to
    // the caller (the spec-only chain in resolve_command_compspec
    // walks the same visited set over first words alone).
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    visited.insert(ocmd.to_string());
    let mut cur_words: Vec<String> = words.to_vec();
    let mut cur_line = segment_line.to_string();
    let mut cur_point = segment_point as isize;
    loop {
        let alias = aliases.get(cur_words[0].as_str())?;
        let value = alias.value.clone();
        // Splice the alias value into the line in place of the
        // current first word's token span (pcomp_line rebuild).
        let tokens = tokenize_completion_region(&cur_line, wordbreaks);
        let (span_start, span_end, _) = tokens.first()?;
        let (span_start, span_end) = (*span_start, *span_end);
        let value_words: Vec<String> = tokenize_completion_region(&value, wordbreaks)
            .into_iter()
            .map(|(_, _, text)| text)
            .collect();
        if value_words.is_empty() {
            return None;
        }
        let mut new_words = value_words;
        new_words.extend_from_slice(&cur_words[1..]);
        let hop = new_words[0].clone();
        if !visited.insert(hop.clone()) {
            return None;
        }
        cur_point += value.len() as isize - (span_end - span_start) as isize;
        cur_line = format!(
            "{}{}{}",
            &cur_line[..span_start],
            value,
            &cur_line[span_end..]
        );
        cur_words = new_words;
        if let Some(cs) = lookup_command_compspec(specs, &hop) {
            return Some((
                cs,
                Some(RebuiltCommandLine {
                    words: cur_words,
                    line: cur_line,
                    point: cur_point.max(0) as usize,
                }),
            ));
        }
    }
}
