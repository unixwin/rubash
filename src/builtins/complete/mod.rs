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
mod options_parse;
#[cfg(test)]
mod quoted_word_tests;
mod registry;
#[cfg(test)]
mod tests;
mod word_split;

use candidates::*;
pub(crate) use candidates::{auto_this_sh_spelling, compgen_varname};
use options_parse::*;
pub(crate) use options_parse::{
    parse_completion_options, parse_compopt_options, print_compopts_line, print_compspec_line,
    write_usage, ParsedCompletionOptions,
};
pub use registry::JobCandidate;
pub(crate) use registry::{completion_policy, CompletionRegistry, Compspec};
use word_split::tokenize_completion_region;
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

const READLINE_BINDINGS: &[&str] = &[
    "abort",
    "accept-line",
    "arrow-key-prefix",
    "backward-byte",
    "backward-char",
    "backward-delete-char",
    "backward-kill-line",
    "backward-kill-word",
    "backward-word",
    "beginning-of-history",
    "beginning-of-line",
    "bracketed-paste-begin",
    "call-last-kbd-macro",
    "capitalize-word",
    "character-search",
    "character-search-backward",
    "clear-display",
    "clear-screen",
    "complete",
    "copy-backward-word",
    "copy-forward-word",
    "copy-region-as-kill",
    "delete-char",
    "delete-char-or-list",
    "delete-horizontal-space",
    "digit-argument",
    "do-lowercase-version",
    "downcase-word",
    "dump-functions",
    "dump-macros",
    "dump-variables",
    "emacs-editing-mode",
    "end-kbd-macro",
    "end-of-history",
    "end-of-line",
    "exchange-point-and-mark",
    "execute-named-command",
    "export-completions",
    "fetch-history",
    "forward-backward-delete-char",
    "forward-byte",
    "forward-char",
    "forward-search-history",
    "forward-word",
    "history-search-backward",
    "history-search-forward",
    "history-substring-search-backward",
    "history-substring-search-forward",
    "insert-comment",
    "insert-completions",
    "kill-line",
    "kill-region",
    "kill-whole-line",
    "kill-word",
    "menu-complete",
    "menu-complete-backward",
    "next-history",
    "next-screen-line",
    "non-incremental-forward-search-history",
    "non-incremental-forward-search-history-again",
    "non-incremental-reverse-search-history",
    "non-incremental-reverse-search-history-again",
    "old-menu-complete",
    "operate-and-get-next",
    "overwrite-mode",
    "possible-completions",
    "previous-history",
    "previous-screen-line",
    "print-last-kbd-macro",
    "quoted-insert",
    "re-read-init-file",
    "redraw-current-line",
    "reverse-search-history",
    "revert-line",
    "self-insert",
    "set-mark",
    "skip-csi-sequence",
    "start-kbd-macro",
    "tab-insert",
    "tilde-expand",
    "transpose-chars",
    "transpose-words",
    "tty-status",
    "undo",
    "universal-argument",
    "unix-filename-rubout",
    "unix-line-discard",
    "unix-word-rubout",
    "upcase-word",
    "vi-append-eol",
    "vi-append-mode",
    "vi-arg-digit",
    "vi-bWord",
    "vi-back-to-indent",
    "vi-backward-bigword",
    "vi-backward-word",
    "vi-bword",
    "vi-change-case",
    "vi-change-char",
    "vi-change-to",
    "vi-char-search",
    "vi-column",
    "vi-complete",
    "vi-delete",
    "vi-delete-to",
    "vi-eWord",
    "vi-editing-mode",
    "vi-end-bigword",
    "vi-end-word",
    "vi-eof-maybe",
    "vi-eword",
    "vi-fWord",
    "vi-fetch-history",
    "vi-first-print",
    "vi-forward-bigword",
    "vi-forward-word",
    "vi-fword",
    "vi-goto-mark",
    "vi-insert-beg",
    "vi-insertion-mode",
    "vi-match",
    "vi-movement-mode",
    "vi-next-word",
    "vi-overstrike",
    "vi-overstrike-delete",
    "vi-prev-word",
    "vi-put",
    "vi-redo",
    "vi-replace",
    "vi-rubout",
    "vi-search",
    "vi-search-again",
    "vi-set-mark",
    "vi-subst",
    "vi-tilde-expand",
    "vi-undo",
    "vi-unix-word-rubout",
    "vi-yank-arg",
    "vi-yank-pop",
    "vi-yank-to",
    "yank",
    "yank-last-arg",
    "yank-nth-arg",
    "yank-pop",
];

// ---------------------------------------------------------------------------
// Completion actions/options model (complete.def compacts[] / compopts[]).
// ---------------------------------------------------------------------------

const CA_ALIAS: u64 = 1 << 0;
const CA_ARRAYVAR: u64 = 1 << 1;
const CA_BINDING: u64 = 1 << 2;
const CA_BUILTIN: u64 = 1 << 3;
const CA_COMMAND: u64 = 1 << 4;
const CA_DIRECTORY: u64 = 1 << 5;
const CA_DISABLED: u64 = 1 << 6;
const CA_ENABLED: u64 = 1 << 7;
const CA_EXPORT: u64 = 1 << 8;
const CA_FILE: u64 = 1 << 9;
const CA_FUNCTION: u64 = 1 << 10;
const CA_HELPTOPIC: u64 = 1 << 11;
const CA_HOSTNAME: u64 = 1 << 12;
const CA_GROUP: u64 = 1 << 13;
const CA_JOB: u64 = 1 << 14;
const CA_KEYWORD: u64 = 1 << 15;
const CA_RUNNING: u64 = 1 << 16;
const CA_SERVICE: u64 = 1 << 17;
const CA_SETOPT: u64 = 1 << 18;
const CA_SHOPT: u64 = 1 << 19;
const CA_SIGNAL: u64 = 1 << 20;
const CA_STOPPED: u64 = 1 << 21;
const CA_USER: u64 = 1 << 22;
const CA_VARIABLE: u64 = 1 << 23;

/// (action name, action flag, short option letter) in complete.def compacts[]
/// order. print_compactions prints the short forms first, then -A names, each
/// pass in this order.
const COMPACTS: &[(&str, u64, Option<char>)] = &[
    ("alias", CA_ALIAS, Some('a')),
    ("arrayvar", CA_ARRAYVAR, None),
    ("binding", CA_BINDING, None),
    ("builtin", CA_BUILTIN, Some('b')),
    ("command", CA_COMMAND, Some('c')),
    ("directory", CA_DIRECTORY, Some('d')),
    ("disabled", CA_DISABLED, None),
    ("enabled", CA_ENABLED, None),
    ("export", CA_EXPORT, Some('e')),
    ("file", CA_FILE, Some('f')),
    ("function", CA_FUNCTION, None),
    ("helptopic", CA_HELPTOPIC, None),
    ("hostname", CA_HOSTNAME, None),
    ("group", CA_GROUP, Some('g')),
    ("job", CA_JOB, Some('j')),
    ("keyword", CA_KEYWORD, Some('k')),
    ("running", CA_RUNNING, None),
    ("service", CA_SERVICE, Some('s')),
    ("setopt", CA_SETOPT, None),
    ("shopt", CA_SHOPT, None),
    ("signal", CA_SIGNAL, None),
    ("stopped", CA_STOPPED, None),
    ("user", CA_USER, Some('u')),
    ("variable", CA_VARIABLE, Some('v')),
];

const COPT_BASHDEFAULT: u64 = 1 << 0;
const COPT_DEFAULT: u64 = 1 << 1;
const COPT_DIRNAMES: u64 = 1 << 2;
const COPT_FILENAMES: u64 = 1 << 3;
const COPT_FULLQUOTE: u64 = 1 << 4;
const COPT_NOQUOTE: u64 = 1 << 5;
const COPT_NOSORT: u64 = 1 << 6;
const COPT_NOSPACE: u64 = 1 << 7;
const COPT_PLUSDIRS: u64 = 1 << 8;

/// (option name, flag) in complete.def compopts[] order.
const COMPOPTS: &[(&str, u64)] = &[
    ("bashdefault", COPT_BASHDEFAULT),
    ("default", COPT_DEFAULT),
    ("dirnames", COPT_DIRNAMES),
    ("filenames", COPT_FILENAMES),
    ("fullquote", COPT_FULLQUOTE),
    ("noquote", COPT_NOQUOTE),
    ("nosort", COPT_NOSORT),
    ("nospace", COPT_NOSPACE),
    ("plusdirs", COPT_PLUSDIRS),
];

// Candidate lists for the actions whose GNU sources are fixed tables.
// Helptopics are the live 5.3.0 help-topic table (includes the pseudo topics
// %, (( ... )), [[ ... ]], for ((, { ... }) and "variables"; excludes the bare
// reserved words do/done/elif/else/esac/fi/in/then). Setopt is the flags.c
// set -o table; shopt is the 5.3.0 shopt_vars table.

const SETOPT_COMPLETIONS: &[&str] = &[
    "allexport",
    "braceexpand",
    "emacs",
    "errexit",
    "errtrace",
    "functrace",
    "hashall",
    "histexpand",
    "history",
    "ignoreeof",
    "interactive-comments",
    "keyword",
    "monitor",
    "noclobber",
    "noexec",
    "noglob",
    "nolog",
    "notify",
    "nounset",
    "onecmd",
    "physical",
    "pipefail",
    "posix",
    "privileged",
    "verbose",
    "vi",
    "xtrace",
];

const SHOPT_COMPLETIONS: &[&str] = &[
    "array_expand_once",
    "assoc_expand_once",
    "autocd",
    "bash_source_fullpath",
    "cdable_vars",
    "cdspell",
    "checkhash",
    "checkjobs",
    "checkwinsize",
    "cmdhist",
    "compat31",
    "compat32",
    "compat40",
    "compat41",
    "compat42",
    "compat43",
    "compat44",
    "complete_fullquote",
    "direxpand",
    "dirspell",
    "dotglob",
    "execfail",
    "expand_aliases",
    "extdebug",
    "extglob",
    "extquote",
    "failglob",
    "force_fignore",
    "globasciiranges",
    "globskipdots",
    "globstar",
    "gnu_errfmt",
    "histappend",
    "histreedit",
    "histverify",
    "hostcomplete",
    "huponexit",
    "inherit_errexit",
    "interactive_comments",
    "lastpipe",
    "lithist",
    "localvar_inherit",
    "localvar_unset",
    "login_shell",
    "mailwarn",
    "no_empty_cmd_completion",
    "nocaseglob",
    "nocasematch",
    "noexpand_translation",
    "nullglob",
    "patsub_replacement",
    "progcomp",
    "progcomp_alias",
    "promptvars",
    "restricted_shell",
    "shift_verbose",
    "sourcepath",
    "varredir_close",
    "xpg_echo",
];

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
fn bash_default_candidates(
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
fn is_windows_path_segment_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_')
}

#[inline]
fn is_assignment_prefix(s: &str) -> bool {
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

fn dequote_completion_word(word: &str) -> String {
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
fn glob_unescape_word(word: &str) -> String {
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
fn standalone_quoted_path_candidates(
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
fn pcomp_filename_word(word: &str, context: &CompletionQuoteContext) -> String {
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
