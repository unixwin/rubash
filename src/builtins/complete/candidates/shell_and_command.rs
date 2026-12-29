use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::sync::{Mutex, OnceLock};

use crate::api::capabilities::{Candidate, CandidateKind};
use crate::builtins::alias::Alias;
use crate::executor::path::{
    anchor_at_session_cwd, command_lookup_fingerprint, completion_executable_qualifies,
    shell_directory_entries, shell_path_entries, shell_path_to_windows,
};
use crate::executor::types::{ARRAY_VARS, ASSOC_VARS, DECLARED_UNSET_VARS, EXPORTED_VARS};

use super::super::{
    compgen_command_builtin_names, shell_keyword_names, valid_identifier, JobCandidate,
    ParsedCompletionOptions, EXECUTION_FAILURE, EXECUTION_SUCCESS,
};

pub(in crate::builtins::complete) fn variable_completion_candidates(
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

pub(in crate::builtins::complete) fn array_variable_completion_candidates(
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

pub(in crate::builtins::complete) fn exported_variable_completion_candidates(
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

pub(in crate::builtins::complete) fn alias_completion_candidates(
    aliases: &HashMap<String, Alias>,
) -> Vec<String> {
    let mut candidates: Vec<String> = aliases.keys().cloned().collect();
    candidates.sort();
    candidates
}

pub(in crate::builtins::complete) fn function_completion_candidates(
    function_names: &[String],
) -> Vec<String> {
    let mut candidates = function_names.to_vec();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Job candidates for one state filter (pcomplete.c it_init_joblist):
/// `None` yields every job (`-A job`), `Some(state)` only the jobs in
/// that state (`-A running` / `-A stopped`).
pub(in crate::builtins::complete) fn job_completion_candidates(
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

pub(in crate::builtins::complete) fn command_completion_candidates<S: BuildHasher>(
    hint: Option<&str>,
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
    // bashline.c:1886 CMD_IS_DIR, :2281 command_word_completion_function:
    // an exact bare directory is a separate source before PATH. It must
    // follow the session cwd even when PATH candidates are cached.
    if let Some(name) = hint {
        if !matches!(name, "" | "." | "..")
            && !name.starts_with('~')
            && !name.contains('/')
            && anchor_at_session_cwd(shell_path_to_windows(name, env_vars), env_vars).is_dir()
        {
            candidates.push(Candidate::kinded(name, CandidateKind::Directory));
        }
    }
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

pub(in crate::builtins::complete) fn write_compgen_matches<'a, I, E>(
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
