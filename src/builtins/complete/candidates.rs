use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::sync::{Mutex, OnceLock};

use crate::api::capabilities::{Candidate, CandidateKind};
use crate::builtins::alias::Alias;
use crate::executor::path::{
    anchor_at_session_cwd, command_lookup_fingerprint, completion_executable_qualifies,
    shell_directory_entries, shell_directory_entries_in, shell_path_entries, shell_path_to_windows,
};

use crate::executor::types::{ARRAY_VARS, ASSOC_VARS, DECLARED_UNSET_VARS, EXPORTED_VARS};

use super::{
    compgen_command_builtin_names, completion_filter_excludes, shell_builtin_names,
    shell_keyword_names, valid_identifier, CompletionBuiltin, JobCandidate,
    ParsedCompletionOptions, ReadlineCompletionSettings, EXECUTION_FAILURE, EXECUTION_SUCCESS,
};

/// pcomplete.c:1431-1450: gen_action_completions(CA_DIRECTORY, word) —
/// directory entries under the word's directory prefix, filtered by the
/// word prefix the way the file/directory actions filter.
pub(super) fn directory_candidates_matching<S: BuildHasher>(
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
pub(super) fn filename_candidates_matching<S: BuildHasher>(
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
pub(super) fn completion_filter_matches_out(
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
pub(super) enum PathCompletionKind {
    Directory,
    File,
}

pub(super) fn path_completion_candidates<S: BuildHasher>(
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
    let entries = match shell_directory_entries_in(&physical_dir) {
        Ok(entries) => entries,
        Err(_) if !cfg!(windows) && search_dir.contains('\\') => {
            let slash_dir = search_dir.replace('\\', "/");
            let fallback_dir =
                anchor_at_session_cwd(shell_path_to_windows(&slash_dir, env_vars), env_vars);
            let Ok(entries) = shell_directory_entries_in(&fallback_dir) else {
                return Vec::new();
            };
            entries
        }
        Err(_) => return Vec::new(),
    };

    // rubash#2575: lib/readline/complete.c:2630-2640 — with
    // match-hidden-files OFF, hidden entries are skipped only when the
    // typed filename part (after the last `/`) is empty; a typed prefix
    // (including a typed `.`) still reaches dotfiles through the
    // prefix filter, exactly like complete_fncmp.
    let typed_part = word.rsplit(['/', '\\']).next().unwrap_or(word);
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

pub(super) fn enabled_builtin_completion_candidates<S: BuildHasher>(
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

pub(super) fn disabled_builtin_completion_candidates<S: BuildHasher>(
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
pub(super) fn signal_completion_candidates() -> Vec<String> {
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

pub(super) fn hostname_completion_candidates<S: BuildHasher>(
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

pub(super) fn user_completion_candidates<S: BuildHasher>(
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
pub(super) fn user_completion_candidates_for_word<S: BuildHasher>(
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

pub(super) fn group_completion_candidates<S: BuildHasher>(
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

pub(super) fn service_completion_candidates(word: &str) -> Vec<String> {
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

pub(super) fn variable_completion_candidates(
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

pub(super) fn array_variable_completion_candidates(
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

pub(super) fn exported_variable_completion_candidates(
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

pub(super) fn alias_completion_candidates(aliases: &HashMap<String, Alias>) -> Vec<String> {
    let mut candidates: Vec<String> = aliases.keys().cloned().collect();
    candidates.sort();
    candidates
}

pub(super) fn function_completion_candidates(function_names: &[String]) -> Vec<String> {
    let mut candidates = function_names.to_vec();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Job candidates for one state filter (pcomplete.c it_init_joblist):
/// `None` yields every job (`-A job`), `Some(state)` only the jobs in
/// that state (`-A running` / `-A stopped`).
pub(super) fn job_completion_candidates(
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

pub(super) fn command_completion_candidates<S: BuildHasher>(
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

pub(super) fn write_compgen_matches<'a, I, E>(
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
