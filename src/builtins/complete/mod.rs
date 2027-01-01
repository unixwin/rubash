//! complete module.
//!
//! GNU Bash source ownership:
// - builtins/complete.def (complete/compgen/compopt, build_actions, print_*)
// - pcomplib.c (COMPSPEC, progcomp_* registry, COMPLETE_HASH_BUCKETS=512)
// - hashlib.c (FNV-1a hash_string, prepend-on-insert chains, hash_walk)

use std::collections::HashMap;
use std::io::{self, Write};

use crate::api::capabilities::Candidate;
use crate::builtins::alias::Alias;

mod candidates;
mod compspec_resolve;
mod line_complete;
mod options_parse;
pub(crate) use line_complete::complete_line_candidates_with_dynamic_detailed;
#[allow(unused_imports)]
use line_complete::*;
#[cfg(test)]
pub(crate) use line_complete::{complete_line_candidates, complete_line_candidates_with_dynamic};
#[cfg(test)]
mod quoted_word_tests;
mod registry;
mod tables;
#[cfg(test)]
mod tests;
mod word_split;

use self::tables::*;

use candidates::*;
pub(crate) use candidates::{auto_this_sh_spelling, compgen_varname};
pub(crate) use compspec_resolve::{resolve_compspec, resolve_compspec_with_rebuild};
use options_parse::*;
pub(crate) use options_parse::{
    parse_completion_options, parse_compopt_options, print_compopts_line, print_compspec_line,
    write_usage, ParsedCompletionOptions,
};
pub use registry::JobCandidate;
pub(crate) use registry::{completion_policy, CompletionRegistry, Compspec};
#[cfg(test)]
pub(crate) use word_split::DEFAULT_COMP_WORDBREAKS;
pub(crate) use word_split::{
    comp_wordbreaks, completion_generators_word, completion_open_quote, completion_quote_context,
    completion_word_span, dequote_filename, split_for_completion, CompletionQuoteContext,
};

pub(super) const EXECUTION_SUCCESS: i32 = 0;
pub(super) const EXECUTION_FAILURE: i32 = 1;
pub(super) const EX_USAGE: i32 = 2;

/// The builtin name list for the `builtin` compgen action and the
/// completion candidate faces: a projection of the single command
/// registry (rubash#2036 S2; this file's hand-maintained SHELL_BUILTINS
/// copy drifted from the executor table by exactly `env` — KD-1).
/// Registry order is the order the copies all agreed on.
pub(crate) fn shell_builtin_names() -> Vec<&'static str> {
    crate::executor::command_registry::introspection_builtin_names()
}

/// The builtin group for `-A command` candidates: the introspection
/// projection itself. There is no longer a filtered set to subtract:
/// rubash#3951 removed the one non-GNU builtin (`env`, formerly
/// filtered out here per rubash#2538) from the builtin registration
/// entirely, so the projection is GNU's 61 names exactly and the
/// `-A command` builtin group follows GNU's table (bashline.c
/// command_word_completion_function case 3) with no carve-out.
pub(crate) fn compgen_command_builtin_names() -> Vec<&'static str> {
    shell_builtin_names()
}

/// The keyword name list for the `keyword` compgen action and the
/// command-completion candidates: likewise a registry projection
/// (the hand SHELL_KEYWORDS copy is gone).
pub(crate) fn shell_keyword_names() -> Vec<&'static str> {
    crate::executor::command_registry::introspection_keyword_names()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionBuiltin {
    Complete,
    Compgen,
    Compopt,
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub fn execute_with_io<E>(
    builtin: CompletionBuiltin,
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    diagnostic_prefix: &str,
    stdout: &mut E,
    stderr: &mut E,
) -> io::Result<i32>
where
    E: Write,
{
    match builtin {
        // complete is handled at the executor level (registration registry,
        // -p print and -r remove need Executor state); this entry point only
        // serves compgen/compopt.
        CompletionBuiltin::Complete => Ok(EXECUTION_SUCCESS),
        CompletionBuiltin::Compgen => execute_compgen(
            args,
            env_vars,
            aliases,
            function_names,
            job_names,
            diagnostic_prefix,
            None,
            &crate::shell::var_table::TempenvListingUnderlay::new(),
            stdout,
            stderr,
        ),
        CompletionBuiltin::Compopt => execute_compopt(args, diagnostic_prefix, stderr),
    }
}

/// Executor-driven compgen entry: identical to execute_with_io's Compgen arm
/// but carries the pre-resolved dynamic candidates (-F function COMPREPLY,
/// -C command output, -W expanded wordlist) that only the shell engine can
/// produce (pcomplete.c:1251 gen_compspec_completions).
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_compgen_with_dynamic<E>(
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    diagnostic_prefix: &str,
    dynamic: Option<CompgenDynamic>,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    stdout: &mut E,
    stderr: &mut E,
) -> io::Result<i32>
where
    E: Write,
{
    execute_compgen(
        args,
        env_vars,
        aliases,
        function_names,
        job_names,
        diagnostic_prefix,
        dynamic,
        underlay,
        stdout,
        stderr,
    )
}

/// Dynamic compgen inputs the executor pre-resolves because they need the
/// shell engine: the -F completion function's COMPREPLY (pcomplete.c:1046
/// gen_shell_function_matches), the -C command's output (pcomplete.c:1140
/// gen_command_matches), and the -W wordlist after the full shell word
/// expansion (pcomplete.c:863 gen_wordlist_matches → split_at_delims +
/// expand_words_shellexp).
#[derive(Default)]
pub(crate) struct CompgenDynamic {
    /// COMPREPLY elements captured after the -F function ran.
    pub(crate) function_candidates: Vec<String>,
    /// Command-substitution output words after the -C command ran.
    pub(crate) command_candidates: Vec<String>,
    /// The expanded -W wordlist, when -W was given.
    pub(crate) expanded_wordlist: Option<Vec<String>>,
    /// The session's live fd numbers, for the globpat face: the
    /// shell's own `/proc/<pid>/fd` directory enumerates exactly these
    /// (niubash#1147 — the generator holds no fd table, so the
    /// executor feeds the numbers like the other dynamic inputs).
    pub(crate) open_fds: Vec<u32>,
    /// The PIPESTATUS cell facts the variable listings need
    /// (rubash#1799): GNU registers no PIPESTATUS cell at startup —
    /// set_pipestatus_array (variables.c:6291) materializes it when
    /// the first pipeline completes, and a bind creates a visible cell
    /// too — so the listings offer the name only while such a cell
    /// lives. The executor reads the cell shape from its shell state;
    /// the builtin-side listings cannot see it.
    pub(crate) pipestatus: PipestatusListing,
    /// The governing spec's option bits AFTER any `compopt` mutations
    /// the -F/-C generator performed during this resolution
    /// (rubash#2572). GNU's gen_progcomp_completions copies the spec,
    /// runs the generator against the copy (compopt mutates the copy),
    /// and folds the copy's options back into the caller
    /// (`*foundp |= cs->options`), which is what the caller's fallback
    /// block and pcomp_set_readline_variables then consume. `None`
    /// means no live resolution ran, so consumers use the registered
    /// spec's options.
    pub(crate) options_override: Option<u64>,
    /// The readline quoting facts of the word the enclosing live
    /// completion attempt is completing (see [`CompletionQuoteContext`]) —
    /// the state `compgen -f` runs in when a completion function calls it
    /// (pcomplete.c:715-716: `iscompgen` and `RL_STATE_COMPLETING`).
    /// `None` for a command-line compgen, which has no such state.
    pub(crate) completion_quote: Option<CompletionQuoteContext>,
}

/// PIPESTATUS cell shapes as the -A variable / -A arrayvar listings
/// see them (rubash#1799): `cell_visible` (a live array cell or a
/// scalar cell — both are visible variables in GNU's table) drives
/// -A variable; `live_array` (only the materialized array cell)
/// drives -A arrayvar.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PipestatusListing {
    pub(crate) cell_visible: bool,
    pub(crate) live_array: bool,
}

/// pcomplete.c:285-297 filter_matches: with extglob disabled a leading `!`
/// inverts the filter (only matches survive); with extglob enabled a `!(`
/// opens an extglob group instead, so the `!` is pattern text. The pattern
/// itself is matched with the extglob-capable strmatch (FNMATCH_EXTFLAG).
pub(crate) fn completion_filter_excludes(pattern: &str, candidate: &str, extglob: bool) -> bool {
    let not = pattern.starts_with('!') && (!extglob || !pattern[1..].starts_with('('));
    let effective = if pattern.starts_with('!') && not {
        &pattern[1..]
    } else {
        pattern
    };
    let matched = if extglob && pattern_uses_extglob(effective) {
        crate::executor::conditional::extglob_case_pattern_matches(effective, candidate)
    } else {
        crate::executor::conditional::shell_pattern_matches(effective, candidate)
    };
    // The caller keeps candidates for which this predicate is false
    // (retain(|c| !keep(c))): a `!` filter drops non-matches, a plain filter
    // drops matches.
    if not {
        !matched
    } else {
        matched
    }
}

/// True when the pattern contains an extglob group introducer (`@(`, `*(`,
/// `+(`, `!(`, `?(`) — smatch.c strmatch parses these whenever
/// extended_glob is on.
fn pattern_uses_extglob(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    for index in 0..bytes.len().saturating_sub(1) {
        if bytes[index + 1] == b'('
            && matches!(bytes[index], b'@' | b'*' | b'+' | b'!' | b'?')
            && (index == 0 || bytes[index - 1] != b'\\')
        {
            return true;
        }
    }
    false
}

/// compgen_builtin (complete.def:669): with no arguments, success and no
/// Generate candidates for the action bitmask `actions` (the compgen
/// `-a`/`-b`/`-c`/`-d`/`-f`/... flags packed into a `u64`). Shared by
/// `execute_compgen` and the host `complete_line` hook so both behave
/// identically for the static action set. The candidates carry the
/// engine-side kind their generator knew (niubash#863 GAP-11);
/// text-only consumers (compgen's printed output) project to
/// `.text` and stay byte-identical.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_completion_actions(
    actions: u64,
    word: &str,
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    pipestatus: PipestatusListing,
) -> Vec<Candidate> {
    apply_completion_actions_with_settings(
        actions,
        word,
        env_vars,
        aliases,
        function_names,
        job_names,
        underlay,
        pipestatus,
        &ReadlineCompletionSettings::default(),
    )
}

/// [`apply_completion_actions`] with the live readline-variable
/// settings (rubash#2575); the compgen builtin keeps the default
/// settings because pcomplete.c's static generators compare with
/// STREQN, not readline's complete_fncmp.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_completion_actions_with_settings(
    actions: u64,
    word: &str,
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    pipestatus: PipestatusListing,
    settings: &ReadlineCompletionSettings,
) -> Vec<Candidate> {
    // Non-filesystem arms produce names the engine does not
    // classify (the GAP-11 taxonomy is filesystem-only), so
    // their candidates ride unmarked; the filesystem arms
    // (command's PATH walk, directory, file) mark from the
    // evidence their generators already hold.
    let plain = |texts: Vec<String>| texts.into_iter().map(Candidate::new).collect::<Vec<_>>();
    let mut candidates: Vec<Candidate> = Vec::new();
    for &(actname, actbit, _) in COMPACTS {
        if actions & actbit == 0 {
            continue;
        }
        match actname {
            "alias" => candidates.extend(plain(alias_completion_candidates(aliases))),
            "arrayvar" => candidates.extend(plain(array_variable_completion_candidates(
                env_vars,
                underlay,
                pipestatus.live_array,
            ))),
            "binding" => candidates.extend(plain(
                READLINE_BINDINGS.iter().map(|s| s.to_string()).collect(),
            )),
            "builtin" => candidates.extend(plain(
                shell_builtin_names()
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            )),
            // GNU bashline.c:2065 command_word_completion_function and
            // general.c:864 absolute_program bypass PATH for explicit paths.
            "command" if word.contains('/') => candidates.extend(path_completion_candidates(
                word,
                PathCompletionKind::Command,
                env_vars,
                settings,
            )),
            "command" => candidates.extend(command_completion_candidates(
                Some(word),
                env_vars,
                aliases,
                function_names,
            )),
            "directory" => {
                candidates.extend(path_completion_candidates(
                    word,
                    PathCompletionKind::Directory,
                    env_vars,
                    settings,
                ));
            }
            "file" => {
                candidates.extend(path_completion_candidates(
                    word,
                    PathCompletionKind::File,
                    env_vars,
                    settings,
                ));
            }
            "disabled" => {
                candidates.extend(plain(disabled_builtin_completion_candidates(env_vars)))
            }
            "enabled" => candidates.extend(plain(enabled_builtin_completion_candidates(env_vars))),
            "export" => candidates.extend(plain(exported_variable_completion_candidates(
                env_vars, underlay,
            ))),
            "helptopic" => candidates.extend(plain(
                // GNU pcomplete.c:500 it_init_helptopics enumerates
                // shell_builtins, including reserved-word documentation.
                // Local help for emulated externals (#3951) is separate.
                crate::builtins::help::help_topic_names()
                    .into_iter()
                    .filter(|name| {
                        use crate::executor::command_registry::{registry_row, ClaimClass};
                        !matches!(
                            registry_row(name).map(|row| row.class),
                            Some(ClaimClass::EmulatedExternal)
                        )
                    })
                    .map(str::to_owned)
                    .collect(),
            )),
            "hostname" => candidates.extend(plain(hostname_completion_candidates(env_vars))),
            "function" => candidates.extend(plain(function_completion_candidates(function_names))),
            "group" => candidates.extend(plain(group_completion_candidates(env_vars))),
            // pcomplete.c it_init_joblist filters: `job` takes every
            // entry, `running` only JRUNNING jobs, `stopped` only
            // JSTOPPED ones (rubash#2584).
            "job" => candidates.extend(plain(job_completion_candidates(job_names, None))),
            "running" => candidates.extend(plain(job_completion_candidates(
                job_names,
                Some(crate::jobs::ProcessState::Running),
            ))),
            "stopped" => candidates.extend(plain(job_completion_candidates(
                job_names,
                Some(crate::jobs::ProcessState::Stopped),
            ))),
            "keyword" => candidates.extend(plain(
                shell_keyword_names()
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            )),
            "service" => candidates.extend(plain(service_completion_candidates(word))),
            "setopt" => candidates.extend(plain(
                SETOPT_COMPLETIONS.iter().map(|s| s.to_string()).collect(),
            )),
            "shopt" => candidates.extend(plain(
                SHOPT_COMPLETIONS.iter().map(|s| s.to_string()).collect(),
            )),
            "signal" => candidates.extend(plain(signal_completion_candidates())),
            "user" => candidates.extend(plain(user_completion_candidates_for_word(env_vars, word))),
            "variable" => candidates.extend(plain(variable_completion_candidates(
                env_vars,
                underlay,
                pipestatus.cell_visible,
            ))),
            _ => {}
        }
    }
    candidates
}

/// rubash#2575: the readline completion variables the ENGINE pipeline
/// consults, snapshotted from the bind registry (`bind 'set NAME on'` /
/// inputrc). Before this, `bind.rs` stored them and `bind -v` reported
/// them, but no consumer could see the registry: candidate filtering was
/// unconditionally case-sensitive and dotfiles were listed
/// unconditionally.
///
/// GNU ownership (lib/readline/complete.c): _rl_completion_case_fold
/// (complete_fncmp, :2428-2457), _rl_completion_case_map ('-' == '_'
/// when set, same function), _rl_match_hidden_files (:2630-2640 — with
/// it off, hidden files are skipped only when the typed filename part
/// is empty), _rl_expand_tilde, and rl_completion_enabled == 0 for
/// disable-completion (rl_complete_internal returns no matches).
/// Host-tier variables (mark-directories, visible-stats, ...) shape
/// the host's display, not the candidate set, and stay host-owned.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReadlineCompletionSettings {
    pub ignore_case: bool,
    pub map_case: bool,
    pub match_hidden_files: bool,
    pub disable_completion: bool,
}

impl Default for ReadlineCompletionSettings {
    /// The READLINE_VARIABLE_DEFAULTS row values (bind.rs): only
    /// match-hidden-files defaults on.
    fn default() -> Self {
        ReadlineCompletionSettings {
            ignore_case: false,
            map_case: false,
            match_hidden_files: true,
            disable_completion: false,
        }
    }
}

impl ReadlineCompletionSettings {
    pub(crate) fn from_bind_registry(registry: &crate::shell::bind_registry::BindRegistry) -> Self {
        let on = |name: &str| registry.variable_value(name) == Some("on");
        ReadlineCompletionSettings {
            ignore_case: on("completion-ignore-case"),
            map_case: on("completion-map-case"),
            match_hidden_files: on("match-hidden-files"),
            disable_completion: on("disable-completion"),
        }
    }
}

/// complete_fncmp (lib/readline/complete.c:2433-2457) as a prefix test:
/// does `candidate` begin with `word`, honoring completion-ignore-case
/// (case-folding compare) and completion-map-case ('-' and '_' are
/// equivalent)? Length is measured in chars, like the C in bytes over
/// the typed word.
pub(crate) fn completion_candidate_matches_word(
    candidate: &str,
    word: &str,
    settings: &ReadlineCompletionSettings,
) -> bool {
    let mut candidate_chars = candidate.chars();
    for word_char in word.chars() {
        let Some(candidate_char) = candidate_chars.next() else {
            return false;
        };
        if candidate_char == word_char {
            continue;
        }
        if settings.map_case && matches!((candidate_char, word_char), ('-', '_') | ('_', '-')) {
            continue;
        }
        if settings.ignore_case && candidate_char.to_lowercase().eq(word_char.to_lowercase()) {
            continue;
        }
        return false;
    }
    true
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn execute_compgen<E>(
    args: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
    job_names: &[JobCandidate],
    diagnostic_prefix: &str,
    dynamic: Option<CompgenDynamic>,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    stdout: &mut E,
    stderr: &mut E,
) -> io::Result<i32>
where
    E: Write,
{
    if args.is_empty() {
        return Ok(EXECUTION_SUCCESS);
    }

    let parsed = match parse_completion_options(
        CompletionBuiltin::Compgen,
        args,
        diagnostic_prefix,
        stderr,
    )? {
        Err(status) => return Ok(status),
        Ok(parsed) => parsed,
    };

    // pcomplete.c:287: FNMATCH_EXTFLAG is only compiled into the pattern
    // matcher when the extglob shell option is on.
    let extglob = crate::builtins::shopt::option_enabled(env_vars, "extglob");

    // The unescape pass belongs to the filename generator
    // alone: every other generator (notably -W) matches the
    // dequoted word literally, as GNU does — unescaping there
    // rewrites `a\b` to `ab` and wordlist candidates
    // false-match (rubash#2905 rework).
    let mut quoted_paths = None;
    let dequoted_word = if parsed.actions & (CA_FILE | CA_DIRECTORY) != 0 {
        // Inside a live completion attempt both the filename and directory
        // generators work on GNU's own dequoting of the word (pcomplete.c:693
        // `pcomp_filename_completion_function`, which knows the quote the
        // completed word sits in); a command-line compgen preserves literal
        // quote characters in filenames while keeping the #2905
        // backslash-unescape pass below (rubash#4686).
        match dynamic
            .as_ref()
            .and_then(|dynamic| dynamic.completion_quote.as_ref())
        {
            Some(context) => pcomp_filename_word(parsed.word(), context),
            None => {
                quoted_paths =
                    standalone_quoted_path_candidates(parsed.word(), parsed.actions, env_vars);
                glob_unescape_word(parsed.word())
            }
        }
    } else {
        dequote_completion_word(parsed.word())
    };
    let mut actions = if quoted_paths.is_some() {
        parsed.actions & !(CA_FILE | CA_DIRECTORY)
    } else {
        parsed.actions
    };
    // bashline.c:3996 completion_glob_pattern. An explicit command
    // pattern selects its own matches, not a literal prefix. Keep the
    // prefix filter for any other actions, -W and -G in this invocation.
    let word = dequoted_word.as_str();
    let mut selected = Vec::new();
    if actions & CA_COMMAND != 0
        && word.contains('/')
        && crate::executor::glob::glob_pattern_p_component(word)
    {
        actions &= !CA_COMMAND;
        selected = command_glob_candidates(
            word,
            env_vars,
            dynamic
                .as_ref()
                .map(|d| d.open_fds.as_slice())
                .unwrap_or(&[]),
        );
    }
    let mut candidates = apply_completion_actions(
        actions,
        word,
        env_vars,
        aliases,
        function_names,
        job_names,
        underlay,
        dynamic
            .as_ref()
            .map(|dynamic| dynamic.pipestatus)
            .unwrap_or_default(),
    );

    if let Some(paths) = quoted_paths {
        candidates.extend(paths);
    }

    if let Some(glob_pattern) = parsed.globpat.as_deref() {
        if let crate::executor::glob::PathnameExpansion::Matches(matches) =
            crate::executor::glob::compgen_globpat_expand_word(
                glob_pattern,
                env_vars,
                &crate::executor::glob::env_cwd_path(env_vars),
                dynamic
                    .as_ref()
                    .map(|dynamic| dynamic.open_fds.as_slice())
                    .unwrap_or(&[]),
            )
        {
            // compgen prints bare words (GNU): kind never leaks
            // into the printed output — project to text here.
            candidates.extend(matches.into_iter().map(Candidate::new));
        }
    }

    // pcomplete.c:1300 gen_wordlist_matches: the -W wordlist goes through
    // split_at_delims + expand_words_shellexp — the full shell word
    // expander — before candidates are produced. The executor supplies the
    // expansion (CompgenDynamic::expanded_wordlist); the whitespace split
    // below is the no-engine fallback for direct execute_with_io callers.
    if let Some(wordlist) = dynamic
        .as_ref()
        .and_then(|dynamic| dynamic.expanded_wordlist.as_ref())
    {
        candidates.extend(wordlist.iter().map(Candidate::new));
    } else if let Some(wordlist) = parsed.words.as_deref() {
        candidates.extend(wordlist.split_whitespace().map(Candidate::new));
    }

    // gen_compspec_completions: the word-prefix filter lives INSIDE each
    // static generator (gen_action_completions, gen_wordlist_matches and
    // gen_globpat_matches all STREQN against the dequoted word), while
    // gen_shell_function_matches (pcomplete.c:1129-1132 "XXX - should we
    // filter...? Right now, we do not") and gen_command_matches return the
    // function's COMPREPLY / command's output unfiltered. Prefix-filter the
    // static set only, append the dynamic candidates, then run the -X
    // filter over the whole list (pcomplete.c:1402-1407).
    selected.extend(
        candidates
            .into_iter()
            .filter(|candidate| candidate.text.starts_with(word)),
    );
    if let Some(dynamic) = dynamic.as_ref() {
        selected.extend(dynamic.function_candidates.iter().map(Candidate::new));
        selected.extend(dynamic.command_candidates.iter().map(Candidate::new));
    }
    selected.retain(|candidate| !completion_filter_matches_out(&parsed, &candidate.text, extglob));
    // pcomplete.c:1431-1450: dirnames replaces an empty result and plusdirs
    // appends directory completions (word-filtered like the CA_DIRECTORY
    // action, never -X filtered, never -P/-S wrapped).
    if selected.is_empty() && parsed.options & COPT_DIRNAMES != 0 {
        selected =
            directory_candidates_matching(word, env_vars, &ReadlineCompletionSettings::default());
    } else if parsed.options & COPT_PLUSDIRS != 0 {
        selected.extend(directory_candidates_matching(
            word,
            env_vars,
            &ReadlineCompletionSettings::default(),
        ));
    }

    // builtins/complete.def compgen_builtin (rubash#2727; deep-audit
    // B5-13): with the generators — and the dirnames/plusdirs step —
    // still empty, COPT_BASHDEFAULT runs bash_default_completion and
    // then, if that produced nothing, COPT_DEFAULT runs readline's
    // filename completion. Bashdefault first: a non-empty bashdefault
    // set suppresses the filename set (probed on GNU bash 5.3.20:
    // `compgen -o bashdefault -W zzz -- '$HO'` prints variables and
    // never reaches filenames; `compgen -o default -W zzz -- fi`
    // prints the filename matches). The compgen word is an argument
    // word, never command position, so bash_default_candidates runs
    // with a non-zero word index — GNU's compgen context completes no
    // command names there (`compgen -o bashdefault -- gi` is empty).
    // The fallback sets print bare: GNU writes them without the
    // -P/-S wrapping write_compgen_matches applies to the generated
    // set (probed: `-o default -P PRE:` prints the bare names).
    if selected.is_empty() && parsed.options & (COPT_BASHDEFAULT | COPT_DEFAULT) != 0 {
        let mut fallback: Vec<Candidate> = Vec::new();
        if parsed.options & COPT_BASHDEFAULT != 0 {
            fallback.extend(bash_default_candidates(
                word,
                1,
                env_vars,
                aliases,
                function_names,
                dynamic
                    .as_ref()
                    .map(|dynamic| dynamic.pipestatus)
                    .unwrap_or_default(),
            ));
        }
        if fallback.is_empty() && parsed.options & COPT_DEFAULT != 0 {
            fallback = filename_candidates_matching(
                word,
                env_vars,
                &ReadlineCompletionSettings::default(),
            );
        }
        if !fallback.is_empty() {
            for candidate in &fallback {
                writeln!(stdout, "{}", candidate.text)?;
            }
            return Ok(EXECUTION_SUCCESS);
        }
    }

    write_compgen_matches(selected.iter().map(|c| c.text.as_str()), &parsed, stdout)
}
