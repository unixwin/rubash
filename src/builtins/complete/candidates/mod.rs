use std::collections::HashMap;
use std::hash::BuildHasher;

use crate::api::capabilities::{Candidate, CandidateKind};
use crate::executor::path::{
    anchor_at_session_cwd, completion_executable_qualifies, shell_directory_entries_in,
    shell_path_to_windows,
};

use super::{
    completion_filter_excludes, shell_builtin_names, CompletionBuiltin, ParsedCompletionOptions,
    ReadlineCompletionSettings,
};

mod shell_and_command;
pub(crate) use shell_and_command::auto_this_sh_spelling;
pub(super) use shell_and_command::{
    alias_completion_candidates, array_variable_completion_candidates,
    command_completion_candidates, exported_variable_completion_candidates,
    function_completion_candidates, job_completion_candidates, variable_completion_candidates,
    write_compgen_matches,
};

/// bashline.c:2236-2275 command_word_completion_function uses the sorted
/// shell glob results for command patterns. Only TAB restricts this to a
/// single match; compgen keeps each executable or directory.
pub(super) fn command_glob_candidates<S: BuildHasher>(
    word: &str,
    env_vars: &HashMap<String, String, S>,
    open_fds: &[u32],
) -> Vec<Candidate> {
    use crate::executor::glob::{compgen_globpat_expand_word, env_cwd_path, PathnameExpansion};
    let PathnameExpansion::Matches(paths) =
        compgen_globpat_expand_word(word, env_vars, &env_cwd_path(env_vars), open_fds)
    else {
        return Vec::new();
    };
    paths
        .into_iter()
        .filter_map(|name| {
            let path = anchor_at_session_cwd(shell_path_to_windows(&name, env_vars), env_vars);
            let kind = if path.is_dir() {
                CandidateKind::Directory
            } else if completion_executable_qualifies(&path, env_vars) {
                CandidateKind::Executable
            } else {
                return None;
            };
            Some(Candidate::kinded(name, kind))
        })
        .collect()
}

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
    Command,
    Directory,
    File,
}

/// lib/readline/complete.c:2619-2647 rl_filename_completion_function filters
/// readdir in its original order. read_dir removes "." and "..", whose
/// positions among the other matches cannot be reconstructed afterwards.
#[cfg(target_os = "linux")]
fn explicit_dot_entries(
    dir: &std::path::Path,
) -> std::io::Result<Vec<crate::executor::path::ShellDirectoryEntry>> {
    use crate::executor::path::ShellDirectoryEntry;
    use std::ffi::{CStr, CString, OsStr};
    use std::os::unix::ffi::OsStrExt;

    struct Stream(*mut libc::DIR);
    impl Drop for Stream {
        fn drop(&mut self) {
            // SAFETY: this guard owns the single successful opendir below.
            unsafe { libc::closedir(self.0) };
        }
    }

    let path = CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: path is a live NUL-terminated string.
    let raw = unsafe { libc::opendir(path.as_ptr()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let stream = Stream(raw);
    let mut entries = Vec::new();
    loop {
        // SAFETY: errno is thread-local. The stream is private and alive.
        // A null result with unchanged errno denotes end of directory.
        let entry = unsafe {
            *libc::__errno_location() = 0;
            libc::readdir64(stream.0)
        };
        if entry.is_null() {
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(0) {
                Ok(entries)
            } else {
                Err(error)
            };
        }

        // SAFETY: the record contains d_type and a NUL-terminated name,
        // both consumed before the next readdir64. Do not borrow a full
        // dirent64 as the returned record may be shorter.
        let (kind, bytes) = unsafe {
            let name = std::ptr::addr_of!((*entry).d_name).cast();
            ((*entry).d_type, CStr::from_ptr(name).to_bytes())
        };
        let name = OsStr::from_bytes(bytes);
        let path = dir.join(name);
        let (is_dir, is_file, is_symlink) = if kind == libc::DT_UNKNOWN {
            let ty = path.symlink_metadata()?.file_type();
            (ty.is_dir(), ty.is_file(), ty.is_symlink())
        } else {
            (
                kind == libc::DT_DIR,
                kind == libc::DT_REG,
                kind == libc::DT_LNK,
            )
        };
        entries.push(ShellDirectoryEntry {
            name: name.to_string_lossy().into_owned(),
            path,
            is_dir,
            is_file,
            is_symlink,
        });
    }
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
            // bashline.c:2073 expands the command hint before Readline
            // expands the directory once (lib/readline/complete.c:2547).
            let command_home;
            let home = if matches!(kind, PathCompletionKind::Command) && home.starts_with("~/") {
                command_home = format!("{home}{}", &home[1..]);
                command_home.as_str()
            } else {
                home.as_str()
            };
            let expanded = format!("{home}{}", &word[1..]);
            return list_path_candidates(&expanded, kind, env_vars, settings)
                .into_iter()
                .map(|mut candidate| {
                    candidate.text = candidate
                        .text
                        .strip_prefix(home)
                        .map(|rest| format!("~{rest}"))
                        .unwrap_or(candidate.text);
                    candidate
                })
                .collect();
        }
    }
    list_path_candidates(word, kind, env_vars, settings)
}

fn list_path_candidates<S: BuildHasher>(
    word: &str,
    kind: PathCompletionKind,
    env_vars: &HashMap<String, String, S>,
    settings: &ReadlineCompletionSettings,
) -> Vec<Candidate> {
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
    let typed_part = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let read_entries = |dir: &std::path::Path| {
        // Readline matches a nonempty filename component against all
        // entries, including . and .., even without a directory prefix.
        // Other completions, the PATH walker and glob keep their usual reader.
        #[cfg(target_os = "linux")]
        if matches!(typed_part, "." | "..") {
            return explicit_dot_entries(dir);
        }
        shell_directory_entries_in(dir)
    };
    let entries = match read_entries(&physical_dir) {
        Ok(entries) => entries,
        Err(_) if !cfg!(windows) && search_dir.contains('\\') => {
            let slash_dir = search_dir.replace('\\', "/");
            let fallback_dir =
                anchor_at_session_cwd(shell_path_to_windows(&slash_dir, env_vars), env_vars);
            let Ok(entries) = read_entries(&fallback_dir) else {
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
        // is File. A file listing does not mark Executable: that needs
        // mode bits the dirent does not carry, so a regular file
        // that happens to be executable reads File and the host
        // refines it from its memoized verdict. Anything else
        // (fifo, socket, device) has no class in the taxonomy
        // and stays unmarked.
        let kind = match kind {
            PathCompletionKind::Command => {
                // bashline.c:1995 executable_completion accepts directories
                // as well as runnable files outside PATH. Check the prefix
                // first so we only inspect relevant entries.
                if !super::completion_candidate_matches_word(&entry.name, typed_part, settings) {
                    continue;
                }
                if entry.is_dir || (entry.is_symlink && entry.path.is_dir()) {
                    Some(CandidateKind::Directory)
                } else if completion_executable_qualifies(&entry.path, env_vars) {
                    Some(CandidateKind::Executable)
                } else {
                    continue;
                }
            }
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
