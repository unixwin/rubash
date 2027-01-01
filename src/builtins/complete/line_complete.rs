use super::*;

/// Host completion hook. Given the in-progress command `line` and the `cursor`
/// position, return completion candidates for the word under the cursor,
/// honoring the compspec registered for the command (if any) and falling back
/// to command completion (first word) or file completion (later words).
///
/// This is the entry point niubash's interactive completer delegates to, so the
/// GNU programmable-completion engine (compspec + compgen) lives in rubash
/// while the UI stays in the host (mirroring how `HistoryProvider` keeps the
/// storage contract on the host).
///
/// Dynamic compspec actions `-C` (external command) and `-F` (shell function
/// filling `COMPREPLY`) are resolved by the executor; see
/// `Executor::complete_line`, which calls
/// `complete_line_candidates_with_dynamic` with the registry and the
/// pre-resolved dynamic candidates.
#[cfg(test)]
pub(crate) fn complete_line_candidates(
    line: &str,
    cursor: usize,
    specs: &CompletionRegistry,
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
) -> Vec<String> {
    complete_line_candidates_with_dynamic(
        line,
        cursor,
        specs,
        env_vars,
        aliases,
        function_names,
        job_names,
        None,
        &ReadlineCompletionSettings::default(),
    )
}

/// `complete_line_candidates` with the executor's pre-resolved dynamic
/// candidates merged the way pcomplete.c gen_compspec_completions merges
/// them: the static generators' output is prefix-filtered against the word
/// being completed, the -F function's COMPREPLY and the -C command's
/// output are appended UNfiltered (pcomplete.c:1129-1132), and the -X
/// filter then runs over the whole list (pcomplete.c:1402-1407).
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn complete_line_candidates_with_dynamic(
    line: &str,
    cursor: usize,
    specs: &CompletionRegistry,
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    dynamic: Option<CompgenDynamic>,
    settings: &ReadlineCompletionSettings,
) -> Vec<String> {
    // Text projection of the detailed pipeline: compgen and the
    // other text-only callers see exactly the pre-GAP-11 words
    // (kind never leaks into text).
    complete_line_candidates_with_dynamic_detailed(
        line,
        cursor,
        specs,
        env_vars,
        aliases,
        function_names,
        job_names,
        dynamic,
        settings,
    )
    .0
    .into_iter()
    .map(|candidate| candidate.text)
    .collect()
}

/// `complete_line_candidates_with_dynamic` plus the attempt's
/// insertion/display policy (rubash#2573): the policy derives from
/// the EFFECTIVE option bits — the governing spec's options, or the
/// compopt-mutated copy's when a live resolution ran (rubash#2572) —
/// mirroring bashline.c calling pcomp_set_readline_variables with
/// the used compspec after generation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn complete_line_candidates_with_dynamic_detailed(
    line: &str,
    cursor: usize,
    specs: &CompletionRegistry,
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    dynamic: Option<CompgenDynamic>,
    settings: &ReadlineCompletionSettings,
) -> (Vec<Candidate>, crate::api::capabilities::CompletionPolicy) {
    // rubash#2575: disable-completion on — readline refuses the
    // completion attempt outright (rl_complete_internal with completion
    // disabled produces no matches).
    if settings.disable_completion {
        return (Vec::new(), completion_policy(0));
    }
    let wordbreaks = comp_wordbreaks(env_vars);
    let split = split_for_completion(line, cursor, &wordbreaks);
    let (words, cur_idx, cur_word) = (split.words, split.cur_idx, split.cur_word);
    // rubash#4934: lib/readline/complete.c:1137 `_rl_find_completion_word`
    // advances past an unquoted word-break character (`mycmd --opt=` ->
    // empty `text` at cursor), while `COMP_WORDS` keeps the break token
    // (`=`). Derive readline's word slice from `completion_word_span` so
    // static generators (including `complete -W`) filter against `""`
    // after a trailing unquoted word-break rather than against `"="`.
    let clamped_cursor = line.floor_char_boundary(cursor.min(line.len()));
    let (span_start, _span_end) = completion_word_span(line, clamped_cursor, &wordbreaks);
    let rl_word = &line[span_start..clamped_cursor];
    // lib/readline/complete.c:2103: the generators receive readline's own
    // view of the word — the text after an unclosed opening quote, which
    // they match dequoted when the line holds any quoting (rubash#4686).
    let quote = completion_quote_context(line, cursor, rl_word);
    let generators_word = completion_generators_word(&quote);
    // rubash#2576: GNU bashline.c:1681 — programmable completion is
    // attempted only when prog_completion_enabled (the progcomp
    // shopt); `shopt -u progcomp` leaves plain command/file completion.
    let progcomp_on = crate::builtins::shopt::option_enabled(env_vars, "progcomp");
    let resolved = if progcomp_on {
        resolve_compspec(
            specs,
            &words,
            cur_idx,
            aliases,
            crate::builtins::shopt::option_enabled(env_vars, "progcomp_alias"),
        )
    } else {
        None
    };
    // rubash#2576: GNU bashline.c:1879-1884 — with
    // no_empty_cmd_completion on, completing an EMPTY command word
    // (no compspec governing) yields no matches at all.
    if resolved.is_none()
        && cur_idx == 0
        && cur_word.is_empty()
        && crate::builtins::shopt::option_enabled(env_vars, "no_empty_cmd_completion")
    {
        return (Vec::new(), completion_policy(0));
    }
    // The effective option bits for this attempt: the live
    // resolution's read-back when one ran, else the governing spec's
    // registered options, else none (policy defaults).
    let effective_options = dynamic
        .as_ref()
        .and_then(|d| d.options_override)
        .or_else(|| resolved.map(|cs| cs.options));

    let mut candidates: Vec<Candidate> = if let Some(cs) = resolved {
        let mut c = Vec::new();
        if cs.actions != 0 {
            c.extend(apply_completion_actions_with_settings(
                cs.actions,
                &generators_word,
                env_vars,
                aliases,
                function_names,
                job_names,
                &crate::shell::var_table::TempenvListingUnderlay::new(),
                dynamic
                    .as_ref()
                    .map(|dynamic| dynamic.pipestatus)
                    .unwrap_or_default(),
                settings,
            ));
        }
        if let Some(globpat) = cs.globpat.as_deref() {
            if let crate::executor::glob::PathnameExpansion::Matches(matches) =
                crate::executor::glob::compgen_globpat_expand_word(
                    globpat,
                    env_vars,
                    &crate::executor::glob::env_cwd_path(env_vars),
                    dynamic
                        .as_ref()
                        .map(|dynamic| dynamic.open_fds.as_slice())
                        .unwrap_or(&[]),
                )
            {
                // Glob matches are filesystem entries, but the
                // expansion returns bare text — no dirent
                // survives to classify them — so they ride
                // unmarked rather than stat-ed into a kind.
                c.extend(matches.into_iter().map(Candidate::new));
            }
        }
        if let Some(wordlist) = cs.words.as_deref() {
            // With the executor attached, the -W wordlist arrives
            // pre-expanded (compgen expands it the same way); standalone,
            // split it literally.
            if let Some(expanded) = dynamic.as_ref().and_then(|d| d.expanded_wordlist.as_ref()) {
                c.extend(expanded.iter().map(Candidate::new));
            } else {
                c.extend(wordlist.split_whitespace().map(Candidate::new));
            }
        }
        c
    } else if cur_idx == 0 {
        command_completion_candidates(None, env_vars, aliases, function_names)
    } else {
        path_completion_candidates(
            &generators_word,
            PathCompletionKind::File,
            env_vars,
            settings,
        )
    };

    // Keep only static candidates that extend the partial word, then merge
    // the dynamic candidates unfiltered (pcomplete.c:1129-1132: COMPREPLY
    // and -C output are NOT prefix-filtered), then apply the compspec's -X
    // filter over the merged list (pcomplete.c:1402-1407) and its -P/-S
    // wrapping.
    // rubash#2576: GNU bashline.c:3065-3091 filename_completion_ignore
    // (rl_ignore_some_completions_function, installed for filename
    // completion attempts): candidates whose name ends with a $FIGNORE
    // suffix are excluded. If excluding would empty a non-empty list,
    // the list survives UNLESS force_fignore is on (allow_empty =
    // force_fignore for filename completions; default on). This is a
    // readline-attempt behavior only — GNU's compgen does NOT apply
    // FIGNORE (oracle: `FIGNORE=.o compgen -A file` lists the .o
    // files), so it lives here, not in the shared generators.
    if let Some(fignore) = env_vars.get("FIGNORE") {
        let suffixes: Vec<&str> = fignore.split(':').filter(|s| !s.is_empty()).collect();
        if !suffixes.is_empty() {
            let kept: Vec<Candidate> = candidates
                .iter()
                .filter(|candidate| {
                    let name = candidate
                        .text
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(candidate.text.as_str());
                    !suffixes.iter().any(|suffix| name.ends_with(suffix))
                })
                .cloned()
                .collect();
            if !kept.is_empty() || crate::builtins::shopt::option_enabled(env_vars, "force_fignore")
            {
                candidates = kept;
            }
        }
    }
    // rubash#2575: the prefix filter is readline's complete_fncmp —
    // case- and map-aware when the bind variables say so. It runs over the
    // generators' dequoted word (complete.c:2043 `compare_match`, :2113-2119
    // compare the dequoted text with the dequoted matches).
    candidates.retain(|c| completion_candidate_matches_word(&c.text, &generators_word, settings));
    if let Some(dynamic) = dynamic.as_ref() {
        // Dynamic candidates are user text the engine did not
        // classify: they ride unmarked (niubash#863 GAP-11 Q-D).
        candidates.extend(dynamic.function_candidates.iter().map(Candidate::new));
        candidates.extend(dynamic.command_candidates.iter().map(Candidate::new));
    }
    let (prefix, suffix, filterpat) = if let Some(cs) = resolved {
        (cs.prefix.clone(), cs.suffix.clone(), cs.filterpat.clone())
    } else {
        (None, None, None)
    };
    if let Some(filter) = filterpat.as_deref() {
        // pcomplete.c:285-297 filter_matches (extglob-aware, `!` prefix
        // inversion) — see completion_filter_excludes.
        let extglob = crate::builtins::shopt::option_enabled(env_vars, "extglob");
        let keep_out =
            |candidate: &str| -> bool { completion_filter_excludes(filter, candidate, extglob) };
        candidates.retain(|c| !keep_out(&c.text));
    }
    if let (Some(p), Some(s)) = (prefix, suffix) {
        // -P/-S wrap the TEXT; the kind rides the candidate
        // unchanged through the wrapping.
        candidates = candidates
            .into_iter()
            .map(|mut c| {
                c.text = format!("{p}{}{s}", c.text);
                c
            })
            .collect();
    }
    // Whether a filename fallback sourced candidates in this
    // attempt (niubash#863 GAP-11: feeds the filenames-intent
    // policy bit below, alongside the spec's own file/directory
    // actions and the no-spec filename fallback).
    let mut filename_sourced = false;
    if let Some(cs) = resolved {
        // The fallback decisions consume the attempt's effective
        // option bits (computed at the head of this function —
        // rubash#2572's override when a live resolution ran).
        let effective_options = effective_options.unwrap_or(cs.options);
        // The compspec -o fallback options (rubash#2570), in GNU's own
        // layering order. pcomplete.c:1435-1457 gen_compspec_completions:
        // dirnames REPLACES an empty result (the check runs on the
        // post-filter list above), and plusdirs APPENDS directory
        // candidates whenever the dirnames branch did not fire — on
        // non-empty results and on empty ones alike. The compgen write
        // path below mirrors the same block; the fallback candidates
        // are never -X filtered and never -P/-S wrapped, so this block
        // sits after both.
        if candidates.is_empty() && effective_options & COPT_DIRNAMES != 0 {
            candidates = directory_candidates_matching(&generators_word, env_vars, settings);
            filename_sourced = true;
        } else if effective_options & COPT_PLUSDIRS != 0 {
            candidates.extend(directory_candidates_matching(
                &generators_word,
                env_vars,
                settings,
            ));
            filename_sourced = true;
        }
        // bashline.c:1801-1822 attempt_shell_completion: with the
        // compspec's generators (and the dirnames/plusdirs step) still
        // empty, -o default leaves readline's own filename completion
        // open and -o bashdefault drops into bash_default_completion
        // (bashline.c:1830). The engine's candidate list is final for
        // the host, so both sets are materialized here. Probed against
        // GNU bash 5.3.20: -o default alone on an empty function result
        // yields filename candidates; -o bashdefault alone on a plain
        // word yields NOTHING (only its $-variable, ~-username and
        // @-hostname shapes fire); both together (the fzf registration)
        // yield filenames for plain words through the -o default half.
        if candidates.is_empty() && effective_options & (COPT_DEFAULT | COPT_BASHDEFAULT) != 0 {
            if effective_options & COPT_BASHDEFAULT != 0 {
                candidates.extend(bash_default_candidates(
                    &quote.text,
                    cur_idx,
                    env_vars,
                    aliases,
                    function_names,
                    dynamic.as_ref().map(|d| d.pipestatus).unwrap_or_default(),
                ));
            }
            if effective_options & COPT_DEFAULT != 0 {
                candidates.extend(filename_candidates_matching(
                    &generators_word,
                    env_vars,
                    settings,
                ));
                filename_sourced = true;
            }
        }
        // GNU rl_filename_completion_desired (pcomplete.c:1461-1462 for
        // -o filenames; bashline.c:1801+ for the filename fallback):
        // filename-semantics candidates mark directories with a trailing
        // `/` so the host's insert layer keeps the path open instead of
        // appending a space. The compgen write path stays bare — the mark
        // is an insert-layer semantic, not part of the name.
        if effective_options & COPT_FILENAMES != 0 || filename_sourced {
            let cwd = crate::executor::glob::env_cwd_path(env_vars);
            for candidate in &mut candidates {
                // The trailing `/` is a TEXT mark (the insert
                // layer's directory signal), not a classification:
                // a dynamic candidate that gains one here keeps
                // kind None (GAP-11 Q-D).
                if !candidate.text.ends_with('/')
                    && !candidate.text.starts_with('-')
                    && cwd.join(candidate.text.as_str()).is_dir()
                {
                    candidate.text.push('/');
                }
            }
        }
    }
    // niubash#863 GAP-11 (Q-D rider): the filenames-intent bit is
    // a spec-intent fact about the attempt's generation — the
    // governing spec's file/directory actions, a filename
    // fallback that sourced candidates, the no-spec filename
    // fallback at argument position, or `-o filenames` — never a
    // claim about any one candidate's class.
    let mut policy = completion_policy(effective_options.unwrap_or(0));
    policy.filenames_intent = effective_options
        .map(|options| options & COPT_FILENAMES != 0)
        .unwrap_or(false)
        || resolved
            .map(|cs| cs.actions & (CA_DIRECTORY | CA_FILE) != 0)
            .unwrap_or(false)
        || filename_sourced
        || (resolved.is_none() && cur_idx != 0);
    if policy.sort_matches {
        // Sort/dedup by TEXT: the first producer of a duplicated
        // text keeps its kind (static generation precedes the
        // dynamic merge, so a marked static candidate wins over
        // an unmarked dynamic same-text one).
        candidates.sort_by(|a, b| a.text.cmp(&b.text));
        candidates.dedup_by(|a, b| a.text == b.text);
    } else {
        // -o nosort: rl_sort_completion_matches = 0 — generation order
        // IS the result; only exact duplicates collapse (readline
        // never shows the same match twice from one attempt).
        let mut seen = std::collections::HashSet::new();
        candidates.retain(|candidate| seen.insert(candidate.text.clone()));
    }
    (candidates, policy)
}

/// The `-o bashdefault` fallback set (bashline.c:1830-1967
/// bash_default_completion), restricted to the generators this engine
/// owns: `$`-prefixed words complete variable names (rendered with the
/// `$`, as readline lists them), a slash-less `~` word completes
/// usernames (rendered `~name`), an `@` word completes hostnames, and
/// a first-word position (reachable when a `-D`/`-E` compspec governs
/// the empty line) completes command names. A plain argument word
/// completes NOTHING here — GNU returns no matches for it under
/// -o bashdefault alone (the filename set comes from -o default).
/// Command-substitution (`$(`/`${`) and glob-pattern words are not
/// materialized; see the #2570 report's residuals.
pub(super) fn bash_default_candidates(
    word: &str,
    cur_idx: usize,
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    pipestatus: PipestatusListing,
) -> Vec<Candidate> {
    if let Some(rest) = word.strip_prefix('$') {
        if rest.starts_with('(') || rest.starts_with('{') {
            return Vec::new();
        }
        return variable_completion_candidates(
            env_vars,
            &crate::shell::var_table::TempenvListingUnderlay::new(),
            pipestatus.cell_visible,
        )
        .into_iter()
        .map(|name| Candidate::new(format!("${name}")))
        .filter(|candidate| candidate.text.starts_with(word))
        .collect();
    }
    if word.starts_with('~') && !word.contains('/') {
        return user_completion_candidates(env_vars)
            .into_iter()
            .map(|name| Candidate::new(format!("~{name}")))
            .filter(|candidate| candidate.text.starts_with(word))
            .collect();
    }
    if word.starts_with('@') {
        return hostname_completion_candidates(env_vars)
            .into_iter()
            .map(Candidate::new)
            .filter(|candidate| candidate.text.starts_with(word))
            .collect();
    }
    if cur_idx == 0 {
        return command_completion_candidates(None, env_vars, aliases, function_names)
            .into_iter()
            .filter(|candidate| candidate.text.starts_with(word))
            .collect();
    }
    Vec::new()
}

/// output; otherwise generate candidates from every set action (plus the -G
/// globpat and -W wordlist), filter by the word prefix and the -X filter
/// pattern, then print them (or store them into the -V array at the executor
/// level, which reads them from the stdout buffer).
/// Quote removal for the compgen word being completed: GNU's generators
/// compare candidates against the DEQUOTED word (pcomplete.c
/// gen_compspec_completions — the word arrives with shell quotes stripped,
/// an unterminated quote simply quotes the rest), so `compgen -W ... --
/// '"al'` matches `alpha` (rubash#1087).
#[inline]
pub(super) fn is_windows_path_segment_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_')
}

#[inline]
pub(super) fn is_assignment_prefix(s: &str) -> bool {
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
    !name.is_empty()
        && (name[0] == b'_' || name[0].is_ascii_alphabetic())
        && name.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(super) fn dequote_completion_word(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.char_indices();
    let mut quote: Option<char> = None;
    while let Some((idx, ch)) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    out.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    match chars.next() {
                        Some((_, next)) => out.push(next),
                        None => out.push('\\'),
                    }
                } else {
                    out.push(ch);
                }
            }
            _ => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => match chars.next() {
                    // rubash#4763 / rubash#2919: preserve unquoted Windows path
                    // separators and leading UNC `\\` so path_completion_base
                    // receives intact backslash paths while shell-special escapes
                    // (`\ `, `\'`, `\&`, etc.) keep GNU semantics.
                    Some((_, '\\')) => {
                        let unc_leading = (idx == 0 || is_assignment_prefix(&word[..idx]))
                            && chars
                                .clone()
                                .next()
                                .is_some_and(|(_, after)| is_windows_path_segment_char(after));
                        out.push('\\');
                        if unc_leading {
                            out.push('\\');
                        }
                    }
                    Some((_, next)) if is_windows_path_segment_char(next) => {
                        out.push('\\');
                        out.push(next);
                    }
                    Some((_, next)) => out.push(next),
                    None => out.push('\\'),
                },
                _ => out.push(ch),
            },
        }
    }
    out
}

/// Resolve the backslash escapes in a compgen word the way the
/// filename generator does (glob.c / complete.c match directory
/// entries with a backslash quoting the next character — the
/// escape is quoting, not name text). This is the contract
/// bash-completion's _comp_quote_compgen quotes FOR: it hands
/// compgen a word whose specials are backslash-quoted (a literal
/// backslash itself doubled), and dequote_completion_word's
/// pair pass leaves those escapes in the word
/// (a\\\ b/ -> a\ b/). Matching that word literally against
/// readdir names looked for a directory named `a\ b` and found
/// nothing, so every filedir completion over a name needing
/// quoting came back empty (rubash#2905). A trailing lone
/// backslash has nothing to quote and stays.
pub(super) fn glob_unescape_word(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                // rubash#4763 / rubash#2919: keep Windows path separators and
                // leading UNC `\\` intact while unescaping shell specials
                // (`\ `, `\&`, `\$`, etc.) for bash-completion filedir.
                Some((_, '\\')) => {
                    let unc_leading = (idx == 0 || is_assignment_prefix(&word[..idx]))
                        && chars
                            .clone()
                            .next()
                            .is_some_and(|(_, after)| is_windows_path_segment_char(after));
                    out.push('\\');
                    if unc_leading {
                        out.push('\\');
                    }
                }
                Some((_, next)) if is_windows_path_segment_char(next) => {
                    out.push('\\');
                    out.push(next);
                }
                Some((_, next)) => out.push(next),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Readline splits off the basename before bash_directory_completion_hook
/// dequotes the lookup directory. The matches still carry users_dirname
/// verbatim (lib/readline/complete.c:2516,2697; bashline.c:3638).
/// Return None when the ordinary generators already have the right spelling.
pub(super) fn standalone_quoted_path_candidates(
    raw: &str,
    actions: u64,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<Vec<Candidate>> {
    let slash = raw.rfind('/')?;
    let (prefix, basename) = raw.split_at(slash + 1);
    let display = glob_unescape_word(prefix);
    let lookup = dequote_completion_word(prefix);
    if lookup == display {
        return None;
    }
    let word = format!("{lookup}{}", glob_unescape_word(basename));
    let settings = ReadlineCompletionSettings::default();
    let mut files = filename_candidates_matching(&word, env_vars, &settings);
    for file in &mut files {
        file.text.replace_range(..lookup.len(), &display);
    }
    let mut matches = Vec::new();
    if actions & CA_DIRECTORY != 0 {
        // bashline.c:4930 bash_directory_completion_matches checks the
        // returned spelling for directory status, not the lookup path.
        let typed = glob_unescape_word(raw);
        let dirs = directory_candidates_matching(&typed, env_vars, &settings);
        let names: std::collections::HashSet<_> =
            dirs.iter().map(|dir| dir.text.as_str()).collect();
        matches.extend(
            files
                .iter()
                .filter(|file| names.contains(file.text.as_str()))
                .cloned(),
        );
    }
    if actions & CA_FILE != 0 {
        matches.extend(files);
    }
    Some(matches)
}

/// The filename the `-f` action of a compgen running INSIDE a completion
/// attempt completes: pcomplete.c:693 `pcomp_filename_completion_function`
/// over `rl_filename_completion_function` (complete.c:2476), state 0.
///
/// The completion function hands compgen its own spelling of the word —
/// bash-completion's `_comp_quote_compgen` passes `printf %q "$cur"`,
/// `\"ab/` for a word typed `"ab/` — so pcomplete.c:746-751 dequotes an
/// argument that differs from readline's text and contains quotes or
/// backslashes ("guess"), with the completed word's quote character as
/// the starting quote state (pcomplete.c:730-734 do the same for the
/// `''`/`""` an empty word is sometimes wrapped in). Then, because a
/// quote was found in the word, complete.c:2539 and :2585 dequote the
/// directory part and the non-empty filename part once more, and that
/// dequoted form is what the directory listing and the prefix filter
/// see (the candidates themselves carry no quotes; readline quotes them
/// on insertion). With no quote found the text reaches `opendir` as is.
///
/// The result is spelled the way this engine's path generator expects a
/// word: dequoted directory part (through its `/`) + dequoted filename
/// part, or just the filename part when the word names no directory.
pub(super) fn pcomp_filename_word(word: &str, context: &CompletionQuoteContext) -> String {
    let dfn = if (context.text.is_empty() && matches!(word, "''" | "\"\""))
        || (word != context.text && word.contains(['\'', '"', '\\']))
    {
        dequote_filename(word, context.quote_char)
    } else {
        word.to_string()
    };
    if !context.found_quote {
        return dfn;
    }
    // complete.c:2516-2533: FILENAME is the part after the last slash,
    // DIRNAME everything through it (`.` when there is none).
    match dfn.rfind('/') {
        Some(slash) => format!(
            "{}{}",
            dequote_filename(&dfn[..=slash], context.quote_char),
            dequote_filename(&dfn[slash + 1..], context.quote_char)
        ),
        None => dequote_filename(&dfn, context.quote_char),
    }
}
