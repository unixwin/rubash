//! complete module.
//!
//! GNU Bash source ownership:
// - builtins/complete.def (complete/compgen/compopt, build_actions, print_*)
// - pcomplib.c (COMPSPEC, progcomp_* registry, COMPLETE_HASH_BUCKETS=512)
// - hashlib.c (FNV-1a hash_string, prepend-on-insert chains, hash_walk)

use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::sync::{Mutex, OnceLock};

use crate::executor::path::{
    anchor_at_session_cwd, command_lookup_fingerprint, completion_executable_qualifies,
    shell_directory_entries, shell_directory_entries_in, shell_path_entries, shell_path_to_windows,
};

use crate::api::capabilities::{Candidate, CandidateKind};
use crate::builtins::alias::Alias;

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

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
const EXPORTED_VARS: &str = "__RUBASH_EXPORTED_VARS";
const ARRAY_VARS: &str = "__RUBASH_ARRAY_VARS";
const ASSOC_VARS: &str = "__RUBASH_ASSOC_VARS";
const DECLARED_UNSET_VARS: &str = crate::executor::DECLARED_UNSET_VARS;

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

/// Parsed completion specification (pcomplib.c COMPSPEC; complete.def
/// complete_builtin builds it at lines 468-478).
#[derive(Clone, Debug, Default)]
pub(crate) struct Compspec {
    pub(crate) actions: u64,
    pub(crate) options: u64,
    pub(crate) globpat: Option<String>,
    pub(crate) words: Option<String>,
    pub(crate) prefix: Option<String>,
    pub(crate) suffix: Option<String>,
    pub(crate) filterpat: Option<String>,
    pub(crate) command: Option<String>,
    pub(crate) funcname: Option<String>,
}

impl Compspec {
    pub(crate) fn from_parsed(p: &ParsedCompletionOptions) -> Self {
        Compspec {
            actions: p.actions,
            options: p.options,
            globpat: p.globpat.clone(),
            words: p.words.clone(),
            prefix: p.prefix.clone(),
            suffix: p.suffix.clone(),
            filterpat: p.filterpat.clone(),
            command: p.command.clone(),
            funcname: p.funcname.clone(),
        }
    }
}

/// One job-table entry as the completion actions see it: the candidate
/// name (the job command's first word) plus the job's process state.
/// GNU's `job` / `running` / `stopped` actions filter ONE job list by
/// status (pcomplete.c:570-585 it_init_jobs / it_init_running /
/// it_init_stopped, all over it_init_joblist with filter -1 = all,
/// 0 = running only, 1 = stopped only), so the state has to travel
/// with the name — a bare name list cannot answer the running/stopped
/// arms (rubash#2584).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobCandidate {
    pub name: String,
    pub state: crate::jobs::ProcessState,
}

/// pcomplete.c:1458-1477 pcomp_set_readline_variables over a set of
/// COPT_* option bits: the five insert/display faces the host editor
/// consumes (rubash#2573). Callers pass the EFFECTIVE bits — the
/// governing spec's options with any compopt mutations folded in
/// (rubash#2572) — exactly as bashline.c passes the used compspec's
/// options including the pcomp_curcs mutations.
pub(crate) fn completion_policy(options: u64) -> crate::api::capabilities::CompletionPolicy {
    crate::api::capabilities::CompletionPolicy {
        filename_completion_desired: options & COPT_FILENAMES != 0,
        full_quoting_desired: options & COPT_FULLQUOTE != 0,
        suppress_append: options & COPT_NOSPACE != 0,
        filename_quoting_desired: options & COPT_NOQUOTE == 0,
        sort_matches: options & COPT_NOSORT == 0,
        // The filenames-intent bit needs more than the option
        // bits (the attempt's generation, not just its options),
        // so the detailed pipeline sets it after this call;
        // the option-only construction defaults it off.
        filenames_intent: false,
    }
}

// ---------------------------------------------------------------------------
// Completion registry (pcomplib.c prog_completes over hashlib.c).
// ---------------------------------------------------------------------------

/// pcomplib.c: COMPLETE_HASH_BUCKETS 512 (must be power of two).
const COMPLETE_HASH_BUCKETS: usize = 512;
/// hashlib.c HASH_REHASH_MULTIPLIER / HASH_REHASH_FACTOR.
const HASH_REHASH_MULTIPLIER: usize = 4;
const HASH_REHASH_FACTOR: usize = 2;

/// Registration table reproducing bash's hash table so iteration order
/// (complete -p / bare complete) matches GNU exactly: buckets ascend
/// 0..nbuckets, each chain runs head (most recently inserted) to tail, and
/// re-registering an existing name replaces the value in place without moving
/// it (hashlib.c hash_insert). The created flag models progcomp_remove
/// succeeding while prog_completes is still NULL (before the first insertion,
/// surviving progcomp_flush).
#[derive(Debug, Clone)]
pub(crate) struct CompletionRegistry {
    buckets: Vec<Vec<(String, Compspec)>>,
    nentries: usize,
    created: bool,
}

impl CompletionRegistry {
    pub(crate) fn new() -> Self {
        CompletionRegistry {
            buckets: vec![Vec::new(); COMPLETE_HASH_BUCKETS],
            nentries: 0,
            created: false,
        }
    }

    /// hashlib.c hash_string: FNV-1a over the bytes; char is signed on the
    /// reference platform so bytes >= 0x80 sign-extend.
    fn hash_string(s: &str) -> u32 {
        const FNV_OFFSET: u32 = 2166136261;
        let mut i: u32 = FNV_OFFSET;
        for b in s.bytes() {
            i = i
                .wrapping_add(i << 1)
                .wrapping_add(i << 4)
                .wrapping_add(i << 7)
                .wrapping_add(i << 8)
                .wrapping_add(i << 24);
            i ^= (b as i8) as i32 as u32;
        }
        i
    }

    fn bucket_of(name: &str, nbuckets: usize) -> usize {
        (Self::hash_string(name) as usize) & (nbuckets - 1)
    }

    /// hashlib.c hash_rehash: walk old buckets ascending, chain head to tail,
    /// prepending each item into its new bucket.
    fn grow(&mut self) {
        let new_len = self.buckets.len() * HASH_REHASH_MULTIPLIER;
        let old = std::mem::replace(&mut self.buckets, vec![Vec::new(); new_len]);
        for chain in old {
            for (name, spec) in chain {
                let b = Self::bucket_of(&name, self.buckets.len());
                self.buckets[b].insert(0, (name, spec));
            }
        }
    }

    pub(crate) fn insert(&mut self, name: &str, spec: Compspec) {
        self.created = true;
        if self.nentries >= self.buckets.len() * HASH_REHASH_FACTOR {
            self.grow();
        }
        let b = Self::bucket_of(name, self.buckets.len());
        let bucket = &mut self.buckets[b];
        if let Some(slot) = bucket.iter_mut().find(|(k, _)| k == name) {
            slot.1 = spec;
            return;
        }
        bucket.insert(0, (name.to_string(), spec));
        self.nentries += 1;
    }

    /// True when the name was removed (or the table was never created);
    /// false means "no completion specification" for this name.
    pub(crate) fn remove(&mut self, name: &str) -> bool {
        if !self.created {
            return true;
        }
        let b = Self::bucket_of(name, self.buckets.len());
        let before = self.buckets[b].len();
        self.buckets[b].retain(|(k, _)| k != name);
        if self.buckets[b].len() != before {
            self.nentries -= 1;
            true
        } else {
            false
        }
    }

    /// pcomplib.c progcomp_flush (complete -r with no names): the entries go
    /// away, the table itself stays allocated.
    pub(crate) fn flush(&mut self) {
        for chain in &mut self.buckets {
            chain.clear();
        }
        self.nentries = 0;
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Compspec> {
        if !self.created {
            return None;
        }
        let b = Self::bucket_of(name, self.buckets.len());
        self.buckets[b]
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    /// Mutable progcomp_search (pcomplib.c:266) for compopt's in-place
    /// option updates (complete.def:901-909 pcomp_set_compspec_options).
    pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut Compspec> {
        if !self.created {
            return None;
        }
        let b = Self::bucket_of(name, self.buckets.len());
        self.buckets[b]
            .iter_mut()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }

    /// hashlib.c hash_walk order: bucket index ascending, chain head first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Compspec)> {
        self.buckets.iter().flatten().map(|(k, v)| (k, v))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionBuiltin {
    Complete,
    Compgen,
    Compopt,
}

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
            "command" => candidates.extend(command_completion_candidates(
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
                crate::builtins::help::help_topic_names()
                    .iter()
                    .map(|s| s.to_string())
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

/// The GNU default `COMP_WORDBREAKS` (bashline.c:313
/// `bash_completer_word_break_characters`), bound at startup from
/// rl_basic_word_break_characters (init.rs). Used when the variable is
/// somehow unset.
pub(crate) const DEFAULT_COMP_WORDBREAKS: &str = " \t\n\"'@><=;|&(:";

/// The live `COMP_WORDBREAKS` value: the variable the shell bound at
/// startup (or the user rebound), falling back to the GNU default.
pub(crate) fn comp_wordbreaks<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    match env_vars.get("COMP_WORDBREAKS") {
        Some(value) if !value.is_empty() => value.clone(),
        _ => DEFAULT_COMP_WORDBREAKS.to_string(),
    }
}

/// The outcome of splitting a line for completion: the word list of
/// the command segment containing the cursor (the COMP_WORDS shape a
/// governing spec's hook is bound with), the index of the word being
/// completed, that word's text up to the cursor, and the segment text
/// with the cursor's byte offset inside it — the COMP_LINE /
/// COMP_POINT pair of pcomplete.c bind_compfunc_variables (pcomplete.c
/// :931, fed the substring of pcomplete.c:1323).
pub(crate) struct CompletionSplit {
    pub words: Vec<String>,
    pub cur_idx: usize,
    pub cur_word: String,
    pub segment_line: String,
    pub segment_point: usize,
}

/// One open substitution frame while scanning a line for command
/// separators, mirroring the delimiter handling of GNU's skip_to_delim
/// (subst.c:2199): separators inside a frame do not split commands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionFrame {
    DollarParen,
    Paren,
    DollarBrace,
    Backquote,
}

/// bashline.c:1465 find_cmd_start / find_cmd_end over
/// COMMAND_SEPARATORS (bashline.c:1420 `;|&{(` and quote): the byte
/// range of the command segment containing `cursor`. Quoted spans and
/// closed command/parameter substitutions are skipped as units
/// (skip_to_delim with SD_COMPLETE, subst.c:2199) — an unterminated
/// `$(` therefore does NOT open a new segment (probed on GNU bash
/// 5.3.20: `echo $(mycmd …` completes under `echo`; no inner compspec
/// governs), while a bare `(` is a separator character of its own and
/// does. `{` splits only in reserved-word position (command position,
/// followed by a shell break character) — find_cmd_start's special
/// case. A `|` immediately after `>` is not a separator
/// (find_cmd_start's `>|` guard). Newlines separate: the engine's
/// completion surface takes whole buffers, where GNU's parser would
/// terminate the command at the newline the same way.
fn completion_segment_bounds(line: &str, cursor: usize) -> (usize, usize) {
    let mut seg_start = 0usize;
    let mut seg_end = line.len();
    let mut stack: Vec<CompletionFrame> = Vec::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut only_ws_since_boundary = true;
    let mut prev_char = '\0';
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        let (i, c) = chars[idx];
        idx += 1;
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            prev_char = c;
            continue;
        }
        if escaped {
            escaped = false;
            prev_char = c;
            continue;
        }
        if stack.last() == Some(&CompletionFrame::Backquote) {
            match c {
                '\\' => escaped = true,
                '`' => {
                    stack.pop();
                }
                _ => {}
            }
            prev_char = c;
            continue;
        }
        let top_level = stack.is_empty() && !in_double;
        match c {
            '\\' => {
                escaped = true;
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '\'' if !in_double => {
                in_single = true;
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '"' => {
                in_double = !in_double;
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '`' => {
                stack.push(CompletionFrame::Backquote);
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '$' => {
                match chars.get(idx) {
                    Some(&(_, '(')) => {
                        stack.push(CompletionFrame::DollarParen);
                        idx += 1;
                    }
                    Some(&(_, '{')) => {
                        stack.push(CompletionFrame::DollarBrace);
                        idx += 1;
                    }
                    _ => {}
                }
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '(' if !in_double => {
                if stack.is_empty() {
                    // A bare `(` is a COMMAND_SEPARATORS character: the
                    // segment ends here and the next begins after it.
                    if i < cursor {
                        seg_start = i + 1;
                        only_ws_since_boundary = true;
                    } else {
                        seg_end = i;
                        break;
                    }
                } else {
                    stack.push(CompletionFrame::Paren);
                }
            }
            ')' if !in_double => {
                if matches!(
                    stack.last(),
                    Some(&CompletionFrame::DollarParen) | Some(&CompletionFrame::Paren)
                ) {
                    stack.pop();
                }
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '}' if !in_double => {
                if stack.last() == Some(&CompletionFrame::DollarBrace) {
                    stack.pop();
                }
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            ';' | '|' | '&' | '\n' if top_level => {
                if c == '|' && prev_char == '>' {
                    // find_cmd_start: `>|` is a redirection, not a pipe.
                    only_ws_since_boundary = false;
                } else if i < cursor {
                    seg_start = i + 1;
                    only_ws_since_boundary = true;
                } else {
                    seg_end = i;
                    break;
                }
            }
            '{' if top_level && only_ws_since_boundary => {
                let next = chars.get(idx).map(|&(_, c)| c);
                if matches!(next, None | Some(' ' | '\t' | ';' | '\n')) {
                    if i < cursor {
                        seg_start = i + 1;
                        only_ws_since_boundary = true;
                    } else {
                        seg_end = i;
                        break;
                    }
                } else {
                    only_ws_since_boundary = false;
                }
            }
            _ => {
                if top_level && !c.is_whitespace() {
                    only_ws_since_boundary = false;
                }
            }
        }
        prev_char = c;
    }
    (seg_start, seg_end)
}

/// bashline.c:1522 find_cmd_name plus the assignment-skipping loop of
/// attempt_shell_completion (bashline.c:1718-1726): the byte offset
/// where the segment's command name begins. Leading whitespace and
/// assignment words ending at or before the cursor are skipped — the
/// word list GNU hands a hook starts at the name (pcomplete.c:1323's
/// substring starts at the name index s1; probed on GNU bash 5.3.20:
/// `X=1 mycmd sp` binds COMP_WORDS [mycmd sp]).
fn completion_name_start(line: &str, seg_start: usize, seg_end: usize, cursor: usize) -> usize {
    let seg = &line[seg_start..seg_end];
    let bytes = seg.as_bytes();
    let mut pos = 0usize;
    loop {
        while pos < seg.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= seg.len() {
            return seg_end;
        }
        let tok_end = completion_word_end(seg, pos);
        if seg_start + tok_end <= cursor && is_assignment_word(&seg[pos..tok_end]) {
            pos = tok_end;
            continue;
        }
        return seg_start + pos;
    }
}

/// Scan one word the way find_cmd_name does — until a shell break
/// character (shellbreak(): `()<>;&|` plus whitespace), with quotes
/// grouping (a quoted blank does not end the word).
fn completion_word_end(seg: &str, start: usize) -> usize {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (off, c) in seg[start..].char_indices() {
        let i = start + off;
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' if !in_double => in_single = true,
            '"' => in_double = !in_double,
            _ if !in_double && (c.is_whitespace() || "()<>;&|".contains(c)) => return i,
            _ => {}
        }
    }
    seg.len()
}

/// variables.c assignment(): a word is an assignment statement when a
/// valid name, optionally carrying a [subscript], is followed by `=`.
/// Only the word's head is examined; the value may contain anything.
fn is_assignment_word(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'[' {
        let mut j = i + 1;
        while j < bytes.len() && bytes[j] != b']' {
            j += 1;
        }
        if j >= bytes.len() {
            return false;
        }
        i = j + 1;
    }
    i < bytes.len() && bytes[i] == b'='
}

/// Tokenize one command segment for completion, keeping each token's
/// byte span within the segment. rubash#2578: word boundaries are the
/// COMP_WORDBREAKS characters (bashline.c:313 — readline splits the
/// completion word at rl_completer_word_break_characters, and
/// pcomplete.c bind_compfunc_variables exposes exactly this split as
/// COMP_WORDS / COMP_CWORD to -F functions). Whitespace only
/// separates; a maximal run of non-whitespace break characters is a
/// word of its own.
fn tokenize_completion_region(region: &str, wordbreaks: &str) -> Vec<(usize, usize, String)> {
    let is_break = |c: char| wordbreaks.contains(c);
    let mut tokens: Vec<(usize, usize, String)> = Vec::new();
    let mut current = String::new();
    let mut current_start = 0usize;
    let mut current_is_break_run = false;
    let mut in_token = false;
    // rubash#2905: the split must honor escaping and quoting the
    // way subst.c's split_at_delims does when building the word
    // list: an escaped character is word content whatever it is
    // (an escaped space does not separate), and a quoted span is
    // part of the word around it, quote characters included in the
    // token text (dequote owns their interpretation). The pre-fix
    // scanner treated the space in `a\ b/` as a separator, so
    // COMP_WORDS came out [f, a\, b/] with COMP_CWORD past the
    // escaped word, and every completion over an escaped or quoted
    // word computed the wrong current word.
    let mut in_single = false;
    let mut in_double = false;
    let mut escape_next = false;
    for (off, c) in region.char_indices() {
        if escape_next || in_single || in_double || c == '\\' || c == '\'' || c == '"' {
            // Word content: flush any break run, start the word if
            // needed, and take the character literally. Inside
            // single quotes a backslash is literal and never sets
            // escape_next (the in_single arm runs first).
            if in_token && current_is_break_run {
                tokens.push((current_start, off, std::mem::take(&mut current)));
                in_token = false;
            }
            if !in_token {
                current_start = off;
                in_token = true;
            }
            current.push(c);
            current_is_break_run = false;
            if in_single {
                if c == '\'' {
                    in_single = false;
                }
            } else if escape_next {
                escape_next = false;
            } else if in_double {
                if c == '\\' {
                    escape_next = true;
                } else if c == '"' {
                    in_double = false;
                }
            } else if c == '\\' {
                escape_next = true;
            } else if c == '\'' {
                in_single = true;
            } else {
                in_double = true;
            }
            continue;
        }
        if c.is_whitespace() {
            if in_token {
                tokens.push((current_start, off, std::mem::take(&mut current)));
                in_token = false;
            }
            current_is_break_run = false;
        } else if is_break(c) {
            // rubash#2846: a leading Windows drive prefix is not a
            // word break. When the token so far is exactly one ASCII
            // letter, a `:` from the break set belongs to the word:
            // `C:/...` completes as one word, the way the host's
            // token view already sees it. Splitting there completed
            // only the post-colon fragment and discarded the drive,
            // so a drive path could never complete. GNU has no drive
            // letters (bashline.c:313 puts `:` in the default break
            // set), so this is the engine's platform-semantics
            // carve-out, not a GNU behavior: it fires only at a
            // word's first two bytes, and a colon anywhere else —
            // after a longer head, after the drive colon itself —
            // breaks exactly as before.
            if c == ':'
                && in_token
                && !current_is_break_run
                && current.len() == 1
                && current.as_bytes()[0].is_ascii_alphabetic()
            {
                current.push(c);
                continue;
            }
            if in_token && !current_is_break_run {
                tokens.push((current_start, off, std::mem::take(&mut current)));
                in_token = false;
            }
            if !in_token {
                current_start = off;
                in_token = true;
            }
            current.push(c);
            current_is_break_run = true;
        } else {
            if in_token && current_is_break_run {
                tokens.push((current_start, off, std::mem::take(&mut current)));
                in_token = false;
            }
            if !in_token {
                current_start = off;
                in_token = true;
            }
            current.push(c);
            current_is_break_run = false;
        }
    }
    if in_token {
        tokens.push((current_start, region.len(), current));
    }
    tokens
}

/// Split the command segment containing the cursor into words for
/// completion purposes.
///
/// rubash#2724 (deep-audit B5-10): resolution used to anchor on the
/// line's FIRST word — the split ran over the whole line prefix, so a
/// compspec never governed a command after `;`, `|`, `&&`, a newline,
/// `(` or an assignment prefix, and the first command's spec governed
/// later segments. GNU finds the command containing the point
/// (bashline.c find_cmd_start, assignment statements skipped per
/// bashline.c:1718-1726) and builds the hook's word list from that
/// command alone.
///
/// rubash#2726 (deep-audit B5-12): the word list is built from the
/// FULL segment (pcomplete.c command_line_to_word_list over the
/// substring to the command's end, subst.c:2616 split_at_delims), not
/// truncated at the cursor: words after the cursor are present, the
/// empty word after trailing whitespace is present, and a cursor in a
/// whitespace gap completes an empty word inserted at the gap.
/// rubash#2578's token shapes are preserved (`foo a=b` -> [foo a = b]
/// cur `b`, `foo a==b` -> [foo a == b], `foo a=` -> [foo a =] cur `=`,
/// `foo a ` -> [foo a ""] cur `` — all still holding, now computed
/// over the segment).
pub(crate) fn split_for_completion(line: &str, cursor: usize, wordbreaks: &str) -> CompletionSplit {
    // The cursor is a host-supplied byte offset (the rl_point equivalent);
    // a host may legitimately hand over an offset that falls inside a
    // multi-byte character (boundary-transient editor states), and GNU
    // readline only ever slices the line at character boundaries. Clamp
    // down to the nearest boundary instead of panicking on the slice
    // (rubash#2583).
    let cursor = line.floor_char_boundary(cursor.min(line.len()));
    let (seg_start, seg_end) = completion_segment_bounds(line, cursor);
    let name_start = completion_name_start(line, seg_start, seg_end, cursor);
    // The word list starts at the command name (pcomplete.c:1323);
    // when the cursor sits before the name — inside the assignment
    // prefix — the list keeps the segment start, so the attempt
    // degrades to a segment-anchored lookup instead of inventing a
    // name the cursor is not inside.
    let list_start = if cursor >= name_start {
        name_start
    } else {
        seg_start
    };
    let region = &line[list_start..seg_end];
    let sentinel = cursor - list_start;
    let segment_line = region.to_string();
    let tokens = tokenize_completion_region(region, wordbreaks);
    // rubash#2856 (B5-11, W1/W2): GNU bashline.c arms 3-4 give the
    // EMPTYCMD (-E) arm only when the cursor is at column 0 with the
    // command name after it (arm 3: start == 0, start < s1) or the
    // line is empty (arm 4: e == 0). Any other empty-word shape — a
    // whitespace-only line with the cursor past column 0 (arm 9,
    // -I via the post-chain), a separator-followed command position
    // (arm 8) — is an empty command word, the -I arm, not -E. The
    // old `line.trim().is_empty()` test could not tell `"   "`@0
    // (-E) from `"   "`@3 (-I), and the gap-insertion arm below
    // turned `"   ls"`@0 into `["", "ls"]` (-I) where GNU takes -E.
    let empty_line_arm = cursor == 0 && (line.is_empty() || name_start > cursor);
    if tokens.is_empty() {
        // No word in the segment's name region. A blank line at
        // column 0 is the empty-line completion (-E/-D/-I arm of
        // resolve_compspec); any other empty shape is one empty word
        // (command completion / the -I arm).
        let words = if empty_line_arm {
            Vec::new()
        } else {
            vec![String::new()]
        };
        return CompletionSplit {
            words,
            cur_idx: 0,
            cur_word: String::new(),
            segment_line,
            segment_point: sentinel,
        };
    }
    // The token containing the sentinel (subst.c:2616: a token whose
    // [start, end] span holds the sentinel is the current word; on an
    // abutting boundary the earlier token wins, matching the
    // prefix-split behavior this replaces).
    if let Some((idx, (ts, _, text))) = tokens
        .iter()
        .enumerate()
        .find(|(_, (ts, te, _))| *ts <= sentinel && sentinel <= *te)
    {
        let cur_word = text[..sentinel - ts].to_string();
        let words = tokens.into_iter().map(|(_, _, text)| text).collect();
        return CompletionSplit {
            words,
            cur_idx: idx,
            cur_word,
            segment_line,
            segment_point: sentinel,
        };
    }
    // The sentinel sits in a whitespace gap or past the last token:
    // split_at_delims inserts an empty word there and completes it
    // (subst.c:2616 — the gap rule and the end-of-string special case).
    // Except at column 0 ahead of the command name: the empty-line
    // arm (see above) governs there, and the word list is empty.
    // (No token ends at or before the sentinel in that shape —
    // insert_at is necessarily 0 — because the sentinel sits
    // before the first token.)
    if empty_line_arm {
        return CompletionSplit {
            words: Vec::new(),
            cur_idx: 0,
            cur_word: String::new(),
            segment_line,
            segment_point: sentinel,
        };
    }
    let insert_at = tokens
        .iter()
        .take_while(|(_, te, _)| *te <= sentinel)
        .count();
    let mut words: Vec<String> = tokens.into_iter().map(|(_, _, text)| text).collect();
    words.insert(insert_at, String::new());
    CompletionSplit {
        words,
        cur_idx: insert_at,
        cur_word: String::new(),
        segment_line,
        segment_point: sentinel,
    }
}

/// The byte span, in `line` coordinates, of the word a completion
/// attempt at `cursor` edits: the token [`split_for_completion`]
/// selects as the current word, as a `[start, end)` pair. An editor
/// applying the attempt's candidates replaces `[start, cursor)` and
/// preserves the rest of the line (including any token tail past the
/// cursor). When the cursor sits in a whitespace gap or on an empty
/// segment — the shapes where the split completes an inserted empty
/// word — the span is the empty range at the cursor.
pub(crate) fn completion_word_span(line: &str, cursor: usize, wordbreaks: &str) -> (usize, usize) {
    let cursor = line.floor_char_boundary(cursor.min(line.len()));
    let (seg_start, seg_end) = completion_segment_bounds(line, cursor);
    let name_start = completion_name_start(line, seg_start, seg_end, cursor);
    let list_start = if cursor >= name_start {
        name_start
    } else {
        seg_start
    };
    let region = &line[list_start..seg_end];
    let sentinel = cursor - list_start;
    for (ts, te, _) in tokenize_completion_region(region, wordbreaks) {
        if ts <= sentinel && sentinel <= te {
            return (list_start + ts, list_start + te);
        }
    }
    (cursor, cursor)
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
    let split = split_for_completion(line, cursor, &comp_wordbreaks(env_vars));
    let (words, cur_idx, cur_word) = (split.words, split.cur_idx, split.cur_word);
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
                &cur_word,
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
        command_completion_candidates(env_vars, aliases, function_names)
    } else {
        path_completion_candidates(&cur_word, PathCompletionKind::File, env_vars, settings)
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
                        .rsplit('/')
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
    // case- and map-aware when the bind variables say so.
    candidates.retain(|c| completion_candidate_matches_word(&c.text, &cur_word, settings));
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
            candidates = directory_candidates_matching(&cur_word, env_vars, settings);
            filename_sourced = true;
        } else if effective_options & COPT_PLUSDIRS != 0 {
            candidates.extend(directory_candidates_matching(&cur_word, env_vars, settings));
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
                    &cur_word,
                    cur_idx,
                    env_vars,
                    aliases,
                    function_names,
                    dynamic.as_ref().map(|d| d.pipestatus).unwrap_or_default(),
                ));
            }
            if effective_options & COPT_DEFAULT != 0 {
                candidates.extend(filename_candidates_matching(&cur_word, env_vars, settings));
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
        return command_completion_candidates(env_vars, aliases, function_names)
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
fn dequote_completion_word(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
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
                        Some(next) => out.push(next),
                        None => out.push('\\'),
                    }
                } else {
                    out.push(ch);
                }
            }
            _ => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => match chars.next() {
                    Some(next) => out.push(next),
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
    let mut chars = word.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next) => out.push(next),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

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
    let dequoted = dequote_completion_word(parsed.word());
    let dequoted_word = if parsed.actions & CA_FILE != 0 {
        glob_unescape_word(&dequoted)
    } else {
        dequoted
    };
    let mut candidates = apply_completion_actions(
        parsed.actions,
        &dequoted_word,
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
    let word = dequoted_word.as_str();
    let mut selected = candidates
        .into_iter()
        .filter(|candidate| candidate.text.starts_with(word))
        .collect::<Vec<_>>();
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

/// pcomplete.c:1431-1450: gen_action_completions(CA_DIRECTORY, word) —
/// directory entries under the word's directory prefix, filtered by the
/// word prefix the way the file/directory actions filter.
fn directory_candidates_matching<S: BuildHasher>(
    word: &str,
    env_vars: &HashMap<String, String, S>,
    settings: &ReadlineCompletionSettings,
) -> Vec<Candidate> {
    path_completion_candidates(word, PathCompletionKind::Directory, env_vars, settings)
        .into_iter()
        .filter(|candidate| candidate.text.starts_with(word))
        .collect()
}

/// The `-o default` fallback (bashline.c:1808-1810: COPT_DEFAULT leaves
/// readline's default filename completion open) — filename candidates
/// under the word's directory prefix, word-filtered like the
/// CA_FILE action.
fn filename_candidates_matching<S: BuildHasher>(
    word: &str,
    env_vars: &HashMap<String, String, S>,
    settings: &ReadlineCompletionSettings,
) -> Vec<Candidate> {
    path_completion_candidates(word, PathCompletionKind::File, env_vars, settings)
        .into_iter()
        .filter(|candidate| candidate.text.starts_with(word))
        .collect()
}

/// The -X filter decision for one candidate, delegating to
/// completion_filter_excludes (pcomplete.c filter_matches).
fn completion_filter_matches_out(
    parsed: &ParsedCompletionOptions,
    candidate: &str,
    extglob: bool,
) -> bool {
    let Some(filter_pattern) = parsed.filterpat.as_deref() else {
        return false;
    };
    completion_filter_excludes(filter_pattern, candidate, extglob)
}

/// The -V varname of a compgen invocation, derived with the same option scan
/// as parse_completion_options (the identifier itself is validated there).
pub(crate) fn compgen_varname(args: &[String]) -> Option<String> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            return None;
        }
        if !arg.starts_with('-') || arg == "-" {
            return None;
        }
        let mut chars = arg[1..].chars().peekable();
        while let Some(option) = chars.next() {
            if CompletionBuiltin::Compgen.flag_options().contains(option) {
                continue;
            }
            if CompletionBuiltin::Compgen.arg_options().contains(option) {
                let inline = chars.peek().is_some();
                let value = if inline {
                    chars.collect::<String>()
                } else {
                    index += 1;
                    args.get(index)?.clone()
                };
                if option == 'V' {
                    return Some(value);
                }
                break;
            }
            return None;
        }
        index += 1;
    }
    None
}

#[derive(Clone, Copy)]
enum PathCompletionKind {
    Directory,
    File,
}

fn path_completion_candidates<S: BuildHasher>(
    word: &str,
    kind: PathCompletionKind,
    env_vars: &HashMap<String, String, S>,
    settings: &ReadlineCompletionSettings,
) -> Vec<Candidate> {
    // Programmable-completion words reach the builtin with their quotes
    // already removed, so a quoted tilde-slash arrives as the literal `~/`
    // — and GNU still completes it: pcomplete.c tilde-expands the
    // completion word for the directory lookup while the returned names
    // keep the user's `~/` spelling (`compgen -d -- "~/"` lists
    // `~/.cache`-style entries, issue #523). Resolve the listing against
    // $HOME and rewrite the physical prefix back to `~`.
    if word.starts_with("~/") {
        if let Some(home) = env_vars.get("HOME").filter(|home| !home.is_empty()) {
            let expanded = format!("{home}{}", &word[1..]);
            let rewritten = path_completion_candidates(&expanded, kind, env_vars, settings)
                .into_iter()
                .map(|mut candidate| {
                    candidate.text = candidate
                        .text
                        .strip_prefix(home.as_str())
                        .map(|rest| format!("~{rest}"))
                        .unwrap_or(candidate.text);
                    candidate
                })
                .collect::<Vec<_>>();
            if !rewritten.is_empty() {
                return rewritten;
            }
        }
    }
    let (search_dir, display_prefix) = path_completion_base(word);
    // The directory part is a shell-namespace relative path whenever it
    // does not lead with `/`: GNU's generator hands it verbatim to
    // opendir (lib/readline/complete.c:2587, in
    // rl_filename_completion_function), which resolves it against the
    // shell's one cwd. The session cwd is a state field, not the
    // process cwd, so the mapped directory must be anchored at it
    // explicitly — the G-02 discipline the lookup walks already
    // follow (executor/path.rs anchor_at_session_cwd). Unanchored, a
    // relative directory part (a plain `sub/dir`, a bare word's `.`,
    // or a drive-shaped first component like `C:` — an ordinary
    // relative component on this platform: complete.c:2523-2531
    // gates the drive reading to MS-DOS/Win32) enumerated whatever
    // directory the host process happened to sit in, so after a
    // session `cd` the listing missed and produced no candidates
    // (rubash#2846, second face).
    let physical_dir = anchor_at_session_cwd(shell_path_to_windows(search_dir, env_vars), env_vars);
    let Ok(entries) = shell_directory_entries_in(&physical_dir) else {
        return Vec::new();
    };

    // rubash#2575: lib/readline/complete.c:2630-2640 — with
    // match-hidden-files OFF, hidden entries are skipped only when the
    // typed filename part (after the last `/`) is empty; a typed prefix
    // (including a typed `.`) still reaches dotfiles through the
    // prefix filter, exactly like complete_fncmp.
    let typed_part = word.rsplit('/').next().unwrap_or(word);
    let skip_hidden = !settings.match_hidden_files && typed_part.is_empty();
    let mut candidates = Vec::new();
    for entry in entries {
        // `is_dir` comes from the dirent and is false for a symlink, so
        // follow links when only directories are wanted.
        if matches!(kind, PathCompletionKind::Directory) && !entry.is_dir && !entry.path.is_dir() {
            continue;
        }
        if skip_hidden && entry.name.starts_with('.') {
            continue;
        }
        // niubash#863 GAP-11: mark from the dirent alone — no new
        // stat per candidate (the #747 budget). A directory
        // action's entries are all directories by construction
        // (the follow above already admitted symlink-to-dir as
        // one); a file listing marks the entry's own class — a
        // real directory stays Directory, a symlink (to a file,
        // a directory, or nothing) stays Symlink, a regular file
        // is File. Executable is NOT marked here: exec-ness needs
        // mode bits the dirent does not carry, so a regular file
        // that happens to be executable reads File and the host
        // refines it from its memoized verdict. Anything else
        // (fifo, socket, device) has no class in the taxonomy
        // and stays unmarked.
        let kind = match kind {
            PathCompletionKind::Directory => Some(CandidateKind::Directory),
            PathCompletionKind::File => {
                if entry.is_dir {
                    Some(CandidateKind::Directory)
                } else if entry.is_file {
                    Some(CandidateKind::File)
                } else if entry.is_symlink {
                    Some(CandidateKind::Symlink)
                } else {
                    None
                }
            }
        };
        candidates.push(Candidate {
            text: format!("{display_prefix}{}", entry.name),
            description: None,
            kind,
        });
    }
    // Directory order, not sorted: GNU's filename generators walk
    // readdir() order (`compgen -A file` in a directory lists entries in
    // directory order) (rubash#1089). Interactive callers sort the merged
    // candidate list themselves.
    candidates
}

fn path_completion_base(word: &str) -> (&str, &str) {
    let Some(separator_index) = word.rfind(['/', '\\']) else {
        return (".", "");
    };
    if separator_index == 0 {
        return (&word[..1], &word[..1]);
    }
    if separator_index == 2
        && word.as_bytes()[0].is_ascii_alphabetic()
        && word.as_bytes()[1] == b':'
    {
        return (&word[..=separator_index], &word[..=separator_index]);
    }
    (&word[..separator_index], &word[..=separator_index])
}

fn enabled_builtin_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    let disabled = disabled_builtin_completion_candidates(env_vars);
    shell_builtin_names()
        .iter()
        .copied()
        .filter(|name| !disabled.iter().any(|disabled_name| disabled_name == name))
        .map(str::to_string)
        .collect()
}

fn disabled_builtin_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    // Read through the carrier's owner (rubash#2942): the parse used to
    // be duplicated here with the old colon split.
    let mut candidates = crate::builtins::enable::disabled_builtins(env_vars);
    candidates.sort();
    candidates.dedup();
    candidates
}

/// pcomplete.c:606 it_init_signals builds the CA_SIGNAL list from GNU's
/// signal_names[] (support/mksignames.c): index 0 is the pseudo-signal
/// EXIT, unnamed slots render as `SIGJUNK(n)`, and DEBUG/ERR/RETURN close
/// the list (rubash#1043). The trap table's empty slots are exactly the
/// unnamed numbers, so map them through the SIGJUNK form instead of
/// emitting blank candidates.
fn signal_completion_candidates() -> Vec<String> {
    let table = crate::platform::Platform::host().signal_table();
    let mut candidates = Vec::with_capacity(table.len() + 4);
    candidates.push("EXIT".to_string());
    for entry in table {
        if entry.sig_name.is_empty() {
            candidates.push(format!("SIGJUNK({})", entry.number));
        } else {
            candidates.push(entry.sig_name.to_string());
        }
    }
    candidates.push("DEBUG".to_string());
    candidates.push("ERR".to_string());
    candidates.push("RETURN".to_string());
    candidates
}

fn hostname_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    // GNU bashline.c:795 snarf_hosts_from_file (reached through
    // get_hostname_list for CA_HOSTNAME): parse $HOSTFILE (default
    // /etc/hosts) line by line — skip blank/comment lines, follow
    // `$include <file>`, skip the leading address token only when it
    // starts with a digit, then take every whitespace-separated name up
    // to a `#` comment. Order and duplicates are preserved (the kept
    // list is append-only). rubash#1052.
    #[cfg(unix)]
    {
        let hosts_file = env_vars
            .get("HOSTFILE")
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_else(|| "/etc/hosts".to_string());
        let mut candidates = Vec::new();
        if snarf_hosts_from_file(&hosts_file, &mut candidates, 0) {
            return candidates;
        }
    }
    let mut candidates = ["HOSTNAME", "COMPUTERNAME"]
        .iter()
        .filter_map(|name| env_vars.get(*name))
        .filter(|value| !value.is_empty())
        .cloned()
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// bashline.c:795 snarf_hosts_from_file, recursive for `$include` lines
/// (depth-capped so a self-including file cannot loop forever).
#[cfg(unix)]
fn snarf_hosts_from_file(path: &str, out: &mut Vec<String>, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    let Ok(contents) = std::fs::read_to_string(path) else {
        return false;
    };
    for line in contents.lines() {
        let line = line.trim_end_matches('\r');
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'#' {
            continue;
        }
        if line[i..].starts_with("$include ") {
            let rest = line[i + 9..].trim_start();
            let incfile: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != '\r' && *c != '\n')
                .collect();
            if !incfile.is_empty() {
                snarf_hosts_from_file(&incfile, out, depth + 1);
            }
            continue;
        }
        // Skip the internet address only when it starts with a digit —
        // an IPv6 address (leading `:`/hex letter) is kept as a name,
        // exactly as GNU's DIGIT check behaves.
        if bytes[i].is_ascii_digit() {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() || bytes[i] == b'#' {
                break;
            }
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i > start {
                out.push(line[start..i].to_string());
            }
        }
    }
    true
}

fn user_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    // GNU lib/readline/complete.c:2377 rl_username_completion_function
    // walks getpwent() entries in database order; the files-backed
    // database is /etc/passwd (name = first colon field). The
    // environment is never consulted: a login name that exists only in
    // $USER is not a completion candidate (rubash#1794). Windows has no
    // passwd database (GNU's _WIN32 branch returns NULL); keep the
    // environment names the Windows shell itself maintains there.
    #[cfg(unix)]
    {
        let _ = env_vars;
        account_db_names(&passwd_db_path())
    }
    #[cfg(windows)]
    {
        env_account_candidates(env_vars, &["USER", "LOGNAME", "USERNAME"])
    }
}

/// The CA_USER generator for a concrete word (rubash#2737):
/// rl_username_completion_function (lib/readline/complete.c:2377)
/// treats a leading `~` as a prefix sigil — it is stripped for the
/// database match and re-applied to every generated candidate, so
/// the word `~ro` generates `~root`. Callers prefix-filter the
/// generated texts against the full word, so the sigil has to ride
/// the candidates themselves; a plain word generates bare names.
/// (bash_groupname_completion_function has no such sigil rule.)
fn user_completion_candidates_for_word<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    word: &str,
) -> Vec<String> {
    let names = user_completion_candidates(env_vars);
    if word.starts_with('~') {
        names.into_iter().map(|name| format!("~{name}")).collect()
    } else {
        names
    }
}

fn group_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    // GNU bashline.c:2723 bash_groupname_completion_function walks
    // getgrent() entries in database order over /etc/group (name =
    // first colon field); see user_completion_candidates (rubash#1794).
    #[cfg(unix)]
    {
        let _ = env_vars;
        account_db_names(&group_db_path())
    }
    #[cfg(windows)]
    {
        env_account_candidates(env_vars, &["GROUP", "GROUPNAME", "USERDOMAIN"])
    }
}

/// The Windows fallback for -A user/-A group: the account names the
/// environment itself carries, sorted and deduplicated.
#[cfg(windows)]
fn env_account_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    keys: &[&str],
) -> Vec<String> {
    let mut candidates = keys
        .iter()
        .filter_map(|name| env_vars.get(*name))
        .filter(|value| !value.is_empty())
        .cloned()
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// First colon field of every record in a getpwent()/getgrent()-style
/// database file, in database order with no sort and no dedup — the
/// order GNU's completion generators yield entries in. Comment and
/// blank lines carry no record; a record with an empty name field is
/// malformed and skipped. With no readable database the generators
/// yield nothing (mirrors the #1044 services walk).
#[cfg(unix)]
fn account_db_names(path: &std::path::Path) -> Vec<String> {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for line in contents.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = line.split(':').next().unwrap_or("");
        if !name.is_empty() {
            names.push(name.to_string());
        }
    }
    names
}

/// The system passwd database `getpwent()` walks on unix.
#[cfg(unix)]
fn passwd_db_path() -> std::path::PathBuf {
    std::path::PathBuf::from("/etc/passwd")
}

/// The system group database `getgrent()` walks on unix.
#[cfg(unix)]
fn group_db_path() -> std::path::PathBuf {
    std::path::PathBuf::from("/etc/group")
}

fn service_completion_candidates(word: &str) -> Vec<String> {
    // GNU bashline.c:2668 bash_servicename_completion_function walks
    // getservent() entries in database order: an entry contributes its
    // primary s_name when the name matches the word prefix; only when
    // the name does NOT match may the entry contribute a matching
    // alias instead — never both, and duplicates (tcp/udp pairs) are
    // kept. The files-backed database is /etc/services on unix and
    // %SystemRoot%\System32\drivers\etc\services on Windows (the file
    // the OS resolver itself consults); the IANA layout is identical:
    // name = first field, port/proto second, aliases after, `#`
    // comments. With no readable database getservent yields nothing
    // (rubash#1044).
    let Ok(contents) = std::fs::read_to_string(services_db_path()) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for raw_line in contents.lines() {
        let line = raw_line.split('#').next().unwrap_or("");
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        // field 2 is port/proto; the rest are aliases.
        let _ = fields.next();
        if name.starts_with(word) {
            candidates.push(name.to_string());
        } else if let Some(alias) = fields.find(|alias| alias.starts_with(word)) {
            candidates.push(alias.to_string());
        }
    }
    candidates
}

/// The system services database `getservent()` walks: /etc/services on
/// unix; the resolver file the Windows TCP/IP stack reads on Windows.
#[cfg(unix)]
fn services_db_path() -> std::path::PathBuf {
    std::path::PathBuf::from("/etc/services")
}

#[cfg(windows)]
fn services_db_path() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    root.join(r"System32\drivers\etc\services")
}

fn variable_completion_candidates(
    env_vars: &crate::shell::var_table::VarTable,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    pipestatus_cell_visible: bool,
) -> Vec<String> {
    // GNU variables.c:511-526 (initialize_shell_variables): invalid-name
    // environment entries live in the invisible invalid_env table and are
    // never shell variables, so they are not completion candidates either.
    // pcomplete.c:620 it_init_variables lists all_visible_variables():
    // rubash's `__RUBASH_*` env entries are engine transport, not shell
    // variables, so they never list (rubash#1045); the dynamic variables
    // GNU registers as hash-table cells (variables.c initialize_dynamic_
    // variables) list even though rubash computes them at read time
    // instead of storing them in the env map. FUNCNAME carries
    // att_invisible outside a function (variables.c:1812), so it is not
    // added here. HISTCMD is such a registered dynamic cell
    // (variables.c:1873 INIT_DYNAMIC_VAR) and lists unconditionally
    // (rubash#1799). PIPESTATUS has no cell until set_pipestatus_array
    // (variables.c:6291) materializes one — see the CompgenDynamic field
    // of the same name. THIS_SH is not a GNU variable at all: the engine
    // injects it into the env map at startup (executor init), so the
    // injected spelling (the running executable's own path) is hidden;
    // a value the caller supplied that survived init (an sh/bash-named
    // wrapper) is a real environment variable and lists, exactly as an
    // imported THIS_SH lists under GNU (rubash#1799).
    let this_sh_injected = auto_this_sh_spelling();
    let mut candidates: Vec<String> = env_vars
        .keys()
        .filter(|name| valid_identifier(name))
        .filter(|name| !name.starts_with("__RUBASH_"))
        .filter(|name| name.as_str() != "FUNCNAME")
        .filter(|name| {
            name.as_str() != "THIS_SH"
                || env_vars.get("THIS_SH").map(String::as_str) != Some(this_sh_injected.as_str())
        })
        // rubash#1569: a name created by the current command's own
        // tempenv frame is not a context variable, so it is not a
        // candidate; a shadowed name stays (its underlying binding is
        // one). The dynamic names appended below are context variables
        // by construction and stay unconditional.
        // rubash#3950: GNU all_visible_variables (variables.c:4319) filters
        // by visible_var (invisible_p(var) == 0), so declared-but-never-
        // assigned variables (att_invisible / DECLARED_UNSET_VARS) are
        // excluded from -A variable.
        .filter(|name| match underlay.get(name.as_str()) {
            None => !env_vars.is_marked(DECLARED_UNSET_VARS, name),
            Some(None) => false,
            Some(Some((_, attrs))) => !attrs.declared_unset,
        })
        .cloned()
        .collect();
    candidates.extend(
        [
            "BASHPID",
            "BASH_COMMAND",
            "BASH_MONOSECONDS",
            "BASH_SUBSHELL",
            "EPOCHREALTIME",
            "EPOCHSECONDS",
            "GROUPS",
            "HISTCMD",
            "LINENO",
            "RANDOM",
            "SECONDS",
            "SRANDOM",
        ]
        .iter()
        .map(|name| name.to_string()),
    );
    if pipestatus_cell_visible {
        candidates.push("PIPESTATUS".to_string());
    }
    candidates.sort();
    candidates.dedup();
    candidates
}

/// The THIS_SH spelling the engine injects at startup (executor init):
/// the running executable's path with backslashes normalized to `/`.
/// A THIS_SH in the env map with any other value was supplied by the
/// caller and kept by init (the sh/bash wrapper exception), so it is a
/// genuine environment variable for listing purposes (rubash#1799).
/// Shared with the declare listing (builtins/declare/print.rs), which
/// hides the same injected spelling under the same rule (rubash#2702).
pub(crate) fn auto_this_sh_spelling() -> String {
    std::env::current_exe()
        .map(|path| path.to_string_lossy().replace('\\', "/").to_string())
        .unwrap_or_else(|_| "rubash".to_string())
}

fn array_variable_completion_candidates(
    env_vars: &crate::shell::var_table::VarTable,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
    pipestatus_live_array: bool,
) -> Vec<String> {
    // GNU pcomplete.c it_init_arrayvariables lists visible array/assoc
    // variables. GROUPS is a dynamic array cell (variables.c get_
    // groupset) that rubash computes at read time, so it is never in
    // the ARRAY_VARS marks — add it explicitly (rubash#1046). FUNCNAME
    // is att_invisible at the top level, so drop it. PIPESTATUS's cell
    // is only materialized by a completed pipeline (or a bind); the
    // marks carry it from engine init, so drop it exactly while no
    // visible cell lives (rubash#1799).
    let mut candidates = BTreeSet::new();
    candidates.extend(env_vars.marked_names(ARRAY_VARS));
    candidates.extend(env_vars.marked_names(ASSOC_VARS));
    candidates.remove("FUNCNAME");
    if !pipestatus_live_array {
        candidates.remove("PIPESTATUS");
    }
    candidates.insert("GROUPS".to_string());
    // rubash#1569: same own-frame adjudication as the other listings.
    // rubash#3950: GNU all_array_variables (variables.c:4416) filters by
    // visible_array_vars (invisible_p(var) == 0), so declared-but-never-
    // assigned arrays (att_invisible / DECLARED_UNSET_VARS) are excluded.
    candidates.retain(|name| match underlay.get(name) {
        None => !env_vars.is_marked(DECLARED_UNSET_VARS, name),
        Some(None) => false,
        Some(Some((_, attrs))) => !attrs.declared_unset && (attrs.array || attrs.assoc),
    });
    candidates.into_iter().collect()
}

fn exported_variable_completion_candidates(
    env_vars: &crate::shell::var_table::VarTable,
    underlay: &crate::shell::var_table::TempenvListingUnderlay,
) -> Vec<String> {
    let mut candidates = env_vars.marked_names(EXPORTED_VARS);
    // rubash#1569: compgen -e lists the exported CONTEXT variables;
    // a name bound by the current command's own tempenv frame counts
    // only through its pre-frame binding.
    // rubash#3950: GNU all_exported_variables (variables.c:4350) filters
    // by visible_and_exported (invisible_p(var) == 0 && exported_p(var)).
    candidates.retain(|name| match underlay.get(name) {
        None => !env_vars.is_marked(DECLARED_UNSET_VARS, name),
        Some(None) => false,
        Some(Some((_, attrs))) => !attrs.declared_unset && attrs.exported,
    });
    candidates.sort();
    candidates.dedup();
    candidates
}

fn alias_completion_candidates(aliases: &HashMap<String, Alias>) -> Vec<String> {
    let mut candidates: Vec<String> = aliases.keys().cloned().collect();
    candidates.sort();
    candidates
}

fn function_completion_candidates(function_names: &[String]) -> Vec<String> {
    let mut candidates = function_names.to_vec();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Job candidates for one state filter (pcomplete.c it_init_joblist):
/// `None` yields every job (`-A job`), `Some(state)` only the jobs in
/// that state (`-A running` / `-A stopped`).
fn job_completion_candidates(
    job_names: &[JobCandidate],
    state: Option<crate::jobs::ProcessState>,
) -> Vec<String> {
    let mut candidates: Vec<String> = job_names
        .iter()
        .filter(|job| state.is_none_or(|wanted| job.state == wanted))
        .map(|job| job.name.clone())
        .collect();
    candidates.sort();
    candidates.dedup();
    candidates
}

fn command_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    aliases: &HashMap<String, Alias>,
    function_names: &[String],
) -> Vec<Candidate> {
    // GNU gen_command_matches does not deduplicate across sources: a name
    // that is both a builtin and a PATH file is reported once per source
    // (`compgen -A command echo` prints echo for the builtin and again
    // for each PATH hit) (rubash#1089). Interactive callers sort/dedup
    // the merged candidate list themselves.
    // The source order is bashline.c:2005 command_word_completion_
    // function's mapping: case 0 aliases, case 1 shell reserved words
    // (word_token_alist order), case 2 function names, case 3 shell
    // builtins (shell_builtins table order), then the PATH walk
    // (rubash#1795).
    let mut candidates = Vec::new();
    candidates.extend(aliases.keys().map(Candidate::new));
    candidates.extend(
        shell_keyword_names()
            .iter()
            .map(|name| Candidate::new(*name)),
    );
    candidates.extend(function_names.iter().map(Candidate::new));
    candidates.extend(
        compgen_command_builtin_names()
            .iter()
            .map(|name| Candidate::new(*name)),
    );
    candidates.extend(path_command_completion_candidates(env_vars));
    candidates
}

/// rubash#1994: the PATH completion walk, memoized under the
/// command-lookup fingerprint (the same key the executor's command
/// lookup cache uses: PATH, PWD, PATHEXT and every env key the path
/// translation consults). A `compgen -c` / compspec evaluation used to
/// re-walk every PATH directory and stat every entry on EVERY call —
/// on a fat PATH (~2900 executables) that was ~95ms per call in-shell
/// (Linux same-machine), so 200 evaluations paid the walk 200 times.
/// The cached list is the RAW walk (duplicates across directories
/// preserved, rubash#1089); callers merge/sort/dedup as before.
/// Accepted staleness, identical to the niubash host-side cache this
/// mirrors: filesystem-only changes under an unchanged fingerprint
/// are observed when a fingerprint input changes (a PATH bind, a cd),
/// not before.
struct PathCandidatesCache {
    fingerprint: String,
    candidates: Vec<Candidate>,
}

static PATH_CANDIDATES_CACHE: OnceLock<Mutex<PathCandidatesCache>> = OnceLock::new();

fn path_candidates_cache() -> &'static Mutex<PathCandidatesCache> {
    PATH_CANDIDATES_CACHE.get_or_init(|| {
        Mutex::new(PathCandidatesCache {
            fingerprint: String::new(),
            candidates: Vec::new(),
        })
    })
}

fn path_command_completion_candidates<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<Candidate> {
    let Some(path_value) = env_vars.get("PATH") else {
        return Vec::new();
    };

    let fingerprint = command_lookup_fingerprint(env_vars);
    if let Ok(cache) = path_candidates_cache().lock() {
        if cache.fingerprint == fingerprint {
            return cache.candidates.clone();
        }
    }

    let mut candidates = Vec::new();
    for dir in shell_path_entries(path_value) {
        let Ok(entries) = shell_directory_entries(&dir, env_vars) else {
            continue;
        };
        for entry in entries {
            // GNU compgen -c walks PATH with findcmd's file_status: a
            // member qualifies when it is executable — symlinks are
            // followed (access(2) semantics), while plain non-executable
            // files and directories are excluded (rubash#1265). The old
            // `entry.is_file` test inverted both halves: it dropped
            // symlink commands and listed non-executables. On Windows
            // the executability face of that rule is
            // completion_executable_qualifies (PATHEXT-or-extensionless);
            // is_executable_file's `is_file()` there admits every data
            // file, which flooded `compgen -c` with the whole
            // C:\Windows\System32 listing (niubash #803).
            // niubash#863 GAP-11: every entry kept here already
            // passed `completion_executable_qualifies` — the
            // executability verdict is evidence the generator paid
            // for — so the walk's candidates carry Executable.
            if completion_executable_qualifies(&entry.path, env_vars) {
                candidates.push(Candidate::kinded(entry.name, CandidateKind::Executable));
            }
        }
    }
    if let Ok(mut cache) = path_candidates_cache().lock() {
        cache.fingerprint = fingerprint;
        cache.candidates = candidates.clone();
    }
    candidates
}

fn write_compgen_matches<'a, I, E>(
    candidates: I,
    parsed: &ParsedCompletionOptions,
    stdout: &mut E,
) -> io::Result<i32>
where
    I: IntoIterator<Item = &'a str>,
    E: Write,
{
    // Selection (word prefix, -X filter, dirnames/plusdirs) already ran in
    // execute_compgen following gen_compspec_completions' order; this is the
    // print stage: strlist_prefix_suffix wrapping plus one line per match.
    let mut kept = 0usize;
    for candidate in candidates {
        kept += 1;
        writeln!(
            stdout,
            "{}{}{}",
            parsed.prefix.as_deref().unwrap_or_default(),
            candidate,
            parsed.suffix.as_deref().unwrap_or_default()
        )?;
    }
    // compgen_builtin: rval is EXECUTION_SUCCESS only when the final list is
    // non-empty (complete.def:762-777).
    Ok(if kept > 0 {
        EXECUTION_SUCCESS
    } else {
        EXECUTION_FAILURE
    })
}

fn execute_compopt<E>(args: &[String], diagnostic_prefix: &str, stderr: &mut E) -> io::Result<i32>
where
    E: Write,
{
    if let Err(status) = parse_compopt_options(args, diagnostic_prefix, stderr)? {
        return Ok(status);
    }
    // Only the bare form reaches this builtin-level entry (no loptend words,
    // no -D/-E/-I): complete.def:862-869 reports the completion-state error.
    // The NAME forms need the completion registry and run in the executor
    // arm (job_builtins execute_completion_builtin).
    writeln!(
        stderr,
        "{diagnostic_prefix}compopt: not currently executing completion function"
    )?;
    Ok(EXECUTION_FAILURE)
}

/// Parse complete/compgen arguments the way complete.def build_actions does
/// (internal_getopt over "abcdefgjko:prsuvA:G:W:P:S:X:F:C:V:DEI" with the
/// builtin-specific validity rules). Ok(parsed) on success; Err(status) with
/// diagnostics already written to stderr on the EX_USAGE paths.
pub(crate) fn parse_completion_options<E>(
    builtin: CompletionBuiltin,
    args: &[String],
    diagnostic_prefix: &str,
    stderr: &mut E,
) -> io::Result<Result<ParsedCompletionOptions, i32>>
where
    E: Write,
{
    let name = builtin.name();
    let flag_options = builtin.flag_options();
    let arg_options = builtin.arg_options();
    let mut index = 0;
    let mut parsed = ParsedCompletionOptions::default();
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }

        let mut chars = arg[1..].chars().peekable();
        while let Some(option) = chars.next() {
            if flag_options.contains(option) {
                parsed.opt_given = true;
                match option {
                    'p' => parsed.pflag = true,
                    'r' => parsed.rflag = true,
                    'D' => parsed.dflag = true,
                    'E' => parsed.eflag = true,
                    'I' => parsed.iflag = true,
                    // Short action letter: OR the action bit in (build_actions
                    // cases a/b/c/d/e/f/g/j/k/s/u/v).
                    _ => {
                        if let Some(bit) =
                            COMPACTS.iter().find(|c| c.2 == Some(option)).map(|c| c.1)
                        {
                            parsed.actions |= bit;
                        }
                    }
                }
                continue;
            }
            if arg_options.contains(option) {
                parsed.opt_given = true;
                let inline_arg = chars.peek().is_some();
                let value = if inline_arg {
                    chars.collect::<String>()
                } else {
                    index += 1;
                    let Some(value) = args.get(index) else {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}{name}: -{option}: option requires an argument"
                        )?;
                        write_usage(builtin, stderr)?;
                        return Ok(Err(EX_USAGE));
                    };
                    value.clone()
                };
                match option {
                    'o' => match find_compopt(&value) {
                        Some(bit) => parsed.options |= bit,
                        // complete.def:276-278: sh_invalidoptname, no usage.
                        None => {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: {value}: invalid option name"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                    },
                    'A' => match find_compact(&value) {
                        Some(bit) => parsed.actions |= bit,
                        // complete.def:285: builtin_error, no usage line.
                        None => {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: {value}: invalid action name"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                    },
                    'G' => parsed.globpat = Some(value),
                    'W' => parsed.words = Some(value),
                    'P' => parsed.prefix = Some(value),
                    'S' => parsed.suffix = Some(value),
                    'X' => parsed.filterpat = Some(value),
                    'C' => parsed.command = Some(value),
                    // complete.def:329-337: -F argument must be a FUNCTION
                    // name. GNU accepts dashed/dotted names (bash function
                    // definitions are not restricted to valid_identifier;
                    // e.g. `complete -F _dirs-complete dirs` from oh-my-bash),
                    // so this uses the relaxed function-name rule, not the
                    // variable-identifier rule.
                    'F' => {
                        if !valid_function_name(&value) {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: `{value}': not a valid identifier"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                        parsed.funcname = Some(value);
                    }
                    // complete.def:347-365: -V only when a varname out-param
                    // exists (compgen); the argument must be an identifier.
                    'V' => {
                        if !valid_identifier(&value) {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}{name}: `{value}': not a valid identifier"
                            )?;
                            return Ok(Err(EX_USAGE));
                        }
                        parsed.varname = Some(value);
                    }
                    _ => {}
                }
                break;
            }

            writeln!(
                stderr,
                "{diagnostic_prefix}{name}: -{option}: invalid option"
            )?;
            write_usage(builtin, stderr)?;
            return Ok(Err(EX_USAGE));
        }
        index += 1;
    }

    parsed.operands = args[index..].to_vec();
    Ok(Ok(parsed))
}

fn find_compact(name: &str) -> Option<u64> {
    COMPACTS.iter().find(|c| c.0 == name).map(|c| c.1)
}

fn find_compopt(name: &str) -> Option<u64> {
    COMPOPTS.iter().find(|c| c.0 == name).map(|c| c.1)
}

/// bash valid_identifier: [A-Za-z_][A-Za-z0-9_]*.
fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// bash function-name rule for `complete -F`/`compgen -F`: any non-empty name
/// made of [A-Za-z0-9_.-]. Bash function definitions are words, not
/// identifiers (parse.y accepts `_dirs-complete { ...; }` verbatim, and the
/// oh-my-bash completion assets rely on dashed helper names), so the -F
/// argument admits the superset that valid_identifier rejects.
fn valid_function_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Result of parsing complete/compgen words (complete.def build_actions).
#[derive(Default)]
pub(crate) struct ParsedCompletionOptions {
    pub(crate) actions: u64,
    pub(crate) options: u64,
    pub(crate) globpat: Option<String>,
    pub(crate) words: Option<String>,
    pub(crate) prefix: Option<String>,
    pub(crate) suffix: Option<String>,
    pub(crate) filterpat: Option<String>,
    pub(crate) command: Option<String>,
    pub(crate) funcname: Option<String>,
    pub(crate) varname: Option<String>,
    pub(crate) pflag: bool,
    pub(crate) rflag: bool,
    pub(crate) dflag: bool,
    pub(crate) eflag: bool,
    pub(crate) iflag: bool,
    pub(crate) opt_given: bool,
    pub(crate) operands: Vec<String>,
}

impl ParsedCompletionOptions {
    pub(crate) fn word(&self) -> &str {
        self.operands
            .first()
            .map(String::as_str)
            .unwrap_or_default()
    }
}

/// compopt_builtin's parsed state (complete.def:817-861): the -o/+o option
/// bits, the -D/-E/-I pseudo-target flags, and loptend (the trailing words).
#[derive(Default)]
pub(crate) struct ParsedCompopt {
    /// compopts[] bits requested with `-o name` (list_opttype '-').
    pub(crate) on_options: u64,
    /// compopts[] bits requested with `+o name` (list_opttype '+').
    pub(crate) off_options: u64,
    pub(crate) dflag: bool,
    pub(crate) eflag: bool,
    pub(crate) iflag: bool,
    /// loptend: operand words after the options.
    pub(crate) operands: Vec<String>,
}

/// compopt option parser: internal_getopt("+o:DEI") over complete.def:826-857.
/// Ok(parsed) on success; Err(status) with diagnostics already written on the
/// EX_USAGE paths (invalid option letter / unknown -o name / missing value).
pub(crate) fn parse_compopt_options<E>(
    args: &[String],
    diagnostic_prefix: &str,
    stderr: &mut E,
) -> io::Result<Result<ParsedCompopt, i32>>
where
    E: Write,
{
    let mut parsed = ParsedCompopt::default();
    let mut index = 0usize;
    while let Some(arg) = args.get(index) {
        // `--` ends option processing (and is skipped); a bare `-` or any
        // word without a leading -/+ is the first loptend operand — bash's
        // internal_getopt does not permute, so parsing stops there.
        if arg == "--" {
            index += 1;
            break;
        } else if arg == "-" || !(arg.starts_with('-') || arg.starts_with('+')) {
            break;
        } else {
            let sign = &arg[..1];
            let on = sign == "-";
            let mut chars = arg[1..].chars().peekable();
            while let Some(option) = chars.next() {
                match option {
                    'D' => parsed.dflag = true,
                    'E' => parsed.eflag = true,
                    'I' => parsed.iflag = true,
                    'o' => {
                        let option_name = if chars.peek().is_some() {
                            chars.by_ref().collect::<String>()
                        } else {
                            index += 1;
                            let Some(option_name) = args.get(index) else {
                                writeln!(
                                    stderr,
                                    "{diagnostic_prefix}compopt: {sign}o: option requires an argument"
                                )?;
                                write_usage(CompletionBuiltin::Compopt, stderr)?;
                                return Ok(Err(EX_USAGE));
                            };
                            option_name.clone()
                        };
                        // find_compopt (complete.def:833-839): the name must
                        // be one of compopts[].
                        let Some(&(_, bit)) =
                            COMPOPTS.iter().find(|(name, _)| *name == option_name)
                        else {
                            // sh_invalidoptname: "compopt: name: invalid option name"
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}compopt: {option_name}: invalid option name"
                            )?;
                            return Ok(Err(EX_USAGE));
                        };
                        if on {
                            parsed.on_options |= bit;
                        } else {
                            parsed.off_options |= bit;
                        }
                    }
                    other => {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}compopt: {sign}{other}: invalid option"
                        )?;
                        write_usage(CompletionBuiltin::Compopt, stderr)?;
                        return Ok(Err(EX_USAGE));
                    }
                }
            }
        }
        index += 1;
    }
    parsed.operands = args[index..].to_vec();
    Ok(Ok(parsed))
}

impl CompletionBuiltin {
    fn name(self) -> &'static str {
        match self {
            CompletionBuiltin::Complete => "complete",
            CompletionBuiltin::Compgen => "compgen",
            CompletionBuiltin::Compopt => "compopt",
        }
    }

    /// build_actions internal_getopt option letters. -p/-r/-D/-E/-I exist
    /// for complete only (complete.def:205 "abcdefgjko:prsuvA:G:W:P:S:X:F:C:
    /// V:DEI" with p/r/D/E/I rejected when no optflags out-param exists, i.e.
    /// for compgen); -V takes an argument and is only valid for compgen.
    fn flag_options(self) -> &'static str {
        match self {
            CompletionBuiltin::Complete => "abcdefgjksuvprDEI",
            CompletionBuiltin::Compgen => "abcdefgjksuv",
            CompletionBuiltin::Compopt => "",
        }
    }

    fn arg_options(self) -> &'static str {
        match self {
            CompletionBuiltin::Complete => "oAGWFCXPS",
            CompletionBuiltin::Compgen => "oAGWFCXPSV",
            CompletionBuiltin::Compopt => "",
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical spec printing (complete.def print_one_completion:537-599).
// ---------------------------------------------------------------------------

/// print_compoptions: -o names in compopts[] order. print_compactions: short
/// flags first, then -A names, in compacts[] order. Then the quoted args
/// -G -W -P -S -X, -C, -F (quoted only when it contains shell metas), then
/// the command name.
pub(crate) fn print_compspec_line<E>(name: &str, cs: &Compspec, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    write!(out, "complete ")?;
    for &(optname, bit) in COMPOPTS {
        if cs.options & bit != 0 {
            write!(out, "-o {optname} ")?;
        }
    }
    for &(_, bit, short) in COMPACTS {
        if let Some(c) = short {
            if cs.actions & bit != 0 {
                write!(out, "-{c} ")?;
            }
        }
    }
    for &(actname, bit, short) in COMPACTS {
        if short.is_none() && cs.actions & bit != 0 {
            write!(out, "-A {actname} ")?;
        }
    }
    print_arg(cs.globpat.as_deref(), "-G", true, out)?;
    print_arg(cs.words.as_deref(), "-W", true, out)?;
    print_arg(cs.prefix.as_deref(), "-P", true, out)?;
    print_arg(cs.suffix.as_deref(), "-S", true, out)?;
    print_arg(cs.filterpat.as_deref(), "-X", true, out)?;
    print_arg(cs.command.as_deref(), "-C", true, out)?;
    if let Some(funcname) = cs.funcname.as_deref() {
        print_arg(Some(funcname), "-F", sh_contains_shell_metas(funcname), out)?;
    }
    write!(out, "{}", print_cmd_name(name))?;
    writeln!(out)
}

/// print_compopts (complete.def:602-610) with print_compoptions full=1
/// (:554-565): "compopt " then every compopts[] entry as `-o name ` when its
/// bit is set or `+o name ` when clear, then the command name.
pub(crate) fn print_compopts_line<E>(name: &str, cs: &Compspec, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    write!(out, "compopt ")?;
    for &(optname, bit) in COMPOPTS {
        if cs.options & bit != 0 {
            write!(out, "-o {optname} ")?;
        } else {
            write!(out, "+o {optname} ")?;
        }
    }
    write!(out, "{}", print_cmd_name(name))?;
    writeln!(out)
}

/// complete.def print_arg: print "FLAG ARG " with sh_single_quote when quote.
fn print_arg<E>(arg: Option<&str>, flag: &str, quote: bool, out: &mut E) -> io::Result<()>
where
    E: Write,
{
    if let Some(arg) = arg {
        let rendered = if quote {
            sh_single_quote(arg)
        } else {
            arg.to_string()
        };
        write!(out, "{flag} {rendered} ")?;
    }
    Ok(())
}

/// complete.def print_cmd_name: -D/-E/-I pseudo names pass through, the empty
/// name prints as '', other names single-quote when they contain metas.
fn print_cmd_name(cmd: &str) -> String {
    match cmd {
        "-D" | "-E" | "-I" => cmd.to_string(),
        "" => "''".to_string(),
        _ => {
            if sh_contains_shell_metas(cmd) {
                sh_single_quote(cmd)
            } else {
                cmd.to_string()
            }
        }
    }
}

/// lib/sh/shquote.c sh_single_quote: wrap in single quotes, rendering each
/// embedded quote as '\''.
fn sh_single_quote(s: &str) -> String {
    let mut result = String::with_capacity(s.len() + 2);
    result.push('\'');
    for c in s.chars() {
        if c == '\'' {
            result.push_str("'\\''");
        } else {
            result.push(c);
        }
    }
    result.push('\'');
    result
}

/// lib/sh/shquote.c sh_contains_shell_metas.
fn sh_contains_shell_metas(s: &str) -> bool {
    const METAS: &str = " \t\n'\"\\|&;()<>!{}*[]?]^$`";
    for (index, c) in s.char_indices() {
        if METAS.contains(c) {
            return true;
        }
        if c == '~' {
            if index == 0 {
                return true;
            }
            let prev = s[..index].chars().last();
            if prev == Some('=') || prev == Some(':') {
                return true;
            }
        }
        if c == '#' && index == 0 {
            return true;
        }
    }
    false
}

pub(crate) fn write_usage<E>(builtin: CompletionBuiltin, stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    let usage = match builtin {
        CompletionBuiltin::Complete => {
            "complete: usage: complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]"
        }
        CompletionBuiltin::Compgen => {
            "compgen: usage: compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]"
        }
        CompletionBuiltin::Compopt => {
            "compopt: usage: compopt [-o|+o option] [-DEI] [name ...]"
        }
    };
    writeln!(stderr, "{usage}")
}

#[cfg(test)]
mod completion_hook_tests {
    use super::*;
    use std::collections::HashMap;

    fn empty_context() -> (
        crate::shell::var_table::VarTable,
        HashMap<String, crate::builtins::alias::Alias>,
        Vec<String>,
        Vec<JobCandidate>,
    ) {
        (
            crate::shell::var_table::VarTable::default(),
            HashMap::new(),
            Vec::new(),
            Vec::new(),
        )
    }

    #[test]
    fn default_command_completion_finds_echo() {
        let (env, aliases, fns, jobs) = empty_context();
        let specs = CompletionRegistry::new();
        let out = complete_line_candidates("ec", 2, &specs, &env, &aliases, &fns, &jobs);
        assert!(out.iter().any(|c| c == "echo"), "expected echo in {out:?}");
    }

    #[test]
    fn compspec_wordlist_filters_by_prefix() {
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert(
            "y",
            Compspec {
                actions: 0,
                options: 0,
                globpat: None,
                words: Some("alpha beta gamma".to_string()),
                prefix: None,
                suffix: None,
                filterpat: None,
                command: None,
                funcname: None,
            },
        );
        let out = complete_line_candidates("y g", 4, &specs, &env, &aliases, &fns, &jobs);
        assert!(
            out.iter().any(|c| c == "gamma"),
            "expected gamma in {out:?}"
        );
        assert!(
            !out.iter().any(|c| c == "alpha"),
            "alpha should be filtered out by prefix g: {out:?}"
        );
    }

    fn wordlist_compspec(words: &str) -> Compspec {
        Compspec {
            actions: 0,
            options: 0,
            globpat: None,
            words: Some(words.to_string()),
            prefix: None,
            suffix: None,
            filterpat: None,
            command: None,
            funcname: None,
        }
    }

    /// rubash#154 ordering guarantee (owner decision in the issue thread):
    /// the engine registration table owns completion once a compspec is
    /// registered; the host's native completion layers (builtin-name table,
    /// PATH scan, `native:<name>` CommandDef fallback) must never
    /// reverse-override it. `cd` is a real builtin — exactly the name a
    /// host-native builtin-completion layer would offer — so a registered
    /// compspec on it proves the layering: registry first, native fallback
    /// only for commands with no registration.
    #[test]
    fn registered_compspec_wins_over_native_builtin_name_fallback() {
        let (env, aliases, fns, jobs) = empty_context();

        // Before registration: `cd c` completes nothing from a registry, so
        // the generic fallback (file completion) applies — the host native
        // layer would own this word.
        let unregistered = CompletionRegistry::new();
        let before =
            complete_line_candidates("cd c", 4, &unregistered, &env, &aliases, &fns, &jobs);
        assert!(
            !before.iter().any(|c| c == "cdfoo" || c == "cdbar"),
            "no compspec registered yet, wordlist must not appear: {before:?}"
        );

        // After registration the engine registry owns `cd`'s second word:
        // candidates come from the compspec wordlist, not from builtin
        // names or files.
        let mut specs = CompletionRegistry::new();
        specs.insert("cd", wordlist_compspec("cdfoo cdbar"));
        assert!(specs.get("cd").is_some(), "registration must be visible");
        let after = complete_line_candidates("cd c", 4, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(
            after,
            vec!["cdbar".to_string(), "cdfoo".to_string()],
            "registered compspec must win over native fallbacks: {after:?}"
        );
    }

    /// Same guarantee across re-registration order (bash-completion loads
    /// late, after any host warm-up): the LAST registration is what the
    /// engine serves, and it still beats the fallback layers.
    #[test]
    fn reregistration_order_last_write_wins_and_still_beats_fallback() {
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("git", wordlist_compspec("staged stash"));
        specs.insert("git", wordlist_compspec("checkout cherry-pick"));
        let out = complete_line_candidates("git ch", 5, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(
            out,
            vec!["checkout".to_string(), "cherry-pick".to_string()],
            "last registration must be served: {out:?}"
        );
    }

    #[test]
    fn compspec_file_action_lists_root() {
        // Some supported hosts deny directory enumeration at `/`.
        if std::fs::read_dir("/").is_err() {
            return;
        }
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        let file_bit = COMPACTS
            .iter()
            .find(|(n, _, _)| *n == "file")
            .map(|(_, b, _)| *b)
            .expect("file action bit");
        specs.insert(
            "z",
            Compspec {
                actions: file_bit,
                options: 0,
                globpat: None,
                words: None,
                prefix: None,
                suffix: None,
                filterpat: None,
                command: None,
                funcname: None,
            },
        );
        let out = complete_line_candidates("z /", 3, &specs, &env, &aliases, &fns, &jobs);
        assert!(!out.is_empty(), "expected directory entries under /");
        assert!(
            out.iter().all(|c| c.starts_with('/')),
            "entries should be absolute paths: {out:?}"
        );
    }

    #[test]
    fn default_compspec_governs_unregistered_command() {
        // niubash#520: with only a -D compspec registered, an unregistered
        // command's argument words complete from it (bashline.c
        // attempt_shell_completion falls back to the default compspec).
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("-D", wordlist_compspec("dalpha dbeta"));
        let out = complete_line_candidates("ls da", 5, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(out, vec!["dalpha".to_string()]);
    }

    #[test]
    fn emptycm_compspec_resolves_on_empty_line_only() {
        // niubash#520: -E governs completion attempted on an empty line
        // and never governs argument words.
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("-E", wordlist_compspec("eone etwo"));
        let out = complete_line_candidates("", 0, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(out, vec!["eone".to_string(), "etwo".to_string()]);
        let out = complete_line_candidates("ls e", 4, &specs, &env, &aliases, &fns, &jobs);
        assert!(
            !out.iter().any(|c| c == "eone"),
            "-E wordlist must not govern argument words: {out:?}"
        );
    }

    #[test]
    fn dynamic_candidates_merge_unfiltered() {
        // niubash#520 / pcomplete.c:1129-1132: -F COMPREPLY output is NOT
        // prefix-filtered — an entry that does not extend the partial word
        // still reaches the host — while the static generators' output is.
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("dyncmd", wordlist_compspec("alpha alpine"));
        let dynamic = CompgenDynamic {
            options_override: None,
            function_candidates: vec!["zzz".to_string(), "alps".to_string()],
            command_candidates: Vec::new(),
            expanded_wordlist: None,
            open_fds: Vec::new(),
            pipestatus: PipestatusListing::default(),
        };
        let out = complete_line_candidates_with_dynamic(
            "dyncmd al",
            9,
            &specs,
            &env,
            &aliases,
            &fns,
            &jobs,
            Some(dynamic),
            &ReadlineCompletionSettings::default(),
        );
        assert_eq!(
            out,
            vec![
                "alpha".to_string(),
                "alpine".to_string(),
                "alps".to_string(),
                "zzz".to_string()
            ]
        );
    }
}
