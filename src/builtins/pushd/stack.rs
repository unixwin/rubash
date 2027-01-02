use super::DIR_STACK;
use crate::builtins::cd::paths::validated_logical_pwd;
use crate::executor::path::{shell_path_to_windows, shell_pwd_display_path};
use crate::shell::var_table::VarTable;
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::Path;

pub(super) const SEP: char = crate::executor::markers::DIR_STACK_FIELD_SEP;

pub(crate) fn load_stack<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> Vec<String> {
    let carrier = load_stack_carrier(env_vars);
    if !carrier.is_empty() {
        // GNU pushd.def:301 pushes the RAW -n operand word (savestring),
        // so a blank element is a real stack member (`HOME=; pushd -n ~`
        // yields `<cwd> ""`) and must survive the round trip. Only the
        // fully-emptied representation (`dirs -c` saving []) falls back
        // to the live cwd: GNU get_directory_stack
        // (builtins/pushd.def:669) always appends the working directory
        // after the pushed entries, so `dirs -c; declare -p DIRSTACK`
        // prints ([0]="<cwd>") and ${#DIRSTACK[@]} stays 1.
        return carrier;
    }

    vec![validated_stack_top(env_vars, cwd)]
}

/// Element 0 when no stack carrier exists. GNU never stores the current
/// directory: get_directory_stack (builtins/pushd.def:669) appends
/// get_working_directory ("dirstack") — the cd.def:610-validated logical
/// cwd, which honors $PWD only while it still names the working
/// directory and otherwise reports the physical cwd (the validation
/// surface `pwd -L` uses, rubash#2143). Reading the raw $PWD variable
/// here let a forged `PWD=/elsewhere` leak into dirs / ${DIRSTACK[0]} /
/// ${#DIRSTACK[@]} even though no directory change ever happened
/// (rubash#2408).
pub(super) fn validated_stack_top<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> String {
    let validated = validated_logical_pwd(env_vars, cwd);
    shell_pwd_display_path(&validated.to_string_lossy())
}

/// The stored carrier alone, without the synthesized element 0. GNU's
/// tilde dirstack lookup (builtins/pushd.def get_dirstack_from_string)
/// consults pushd_directory_list and $PWD, never the working directory,
/// so the tilde layer composes from this plus $PWD rather than from
/// load_stack's validated element 0 (rubash#2408).
pub(crate) fn load_stack_carrier<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    match env_vars.get(DIR_STACK) {
        Some(value) if !value.is_empty() => value.split(SEP).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn encoded_stack_len(stack: &[String]) -> usize {
    if stack.is_empty() {
        return 0;
    }
    let sep_len = SEP.len_utf8();
    stack.iter().map(String::len).sum::<usize>() + (stack.len() - 1) * sep_len
}

fn write_encoded_stack(out: &mut String, stack: &[String]) {
    out.clear();
    if stack.is_empty() {
        return;
    }
    let needed = encoded_stack_len(stack);
    if out.capacity() < needed {
        out.reserve(needed);
    }
    for (i, item) in stack.iter().enumerate() {
        if i > 0 {
            out.push(SEP);
        }
        out.push_str(item);
    }
}

pub(crate) fn save_stack(env_vars: &mut VarTable, stack: &[String]) {
    if let Some(existing) = env_vars.get_mut(DIR_STACK) {
        write_encoded_stack(existing, stack);
    } else {
        let mut encoded = String::with_capacity(encoded_stack_len(stack));
        write_encoded_stack(&mut encoded, stack);
        env_vars.insert(DIR_STACK.to_string(), encoded);
    }
    // The carrier is the stack's truth; a materialized DIRSTACK typed
    // cell is only a cache of it (GNU keeps ONE array object the
    // stack builtins themselves maintain). Every carrier write —
    // pushd/popd/cd and the assignment doors all funnel through here —
    // must invalidate that cache, or cell-trusting reads keep serving
    // the pre-write stack (rubash#2424: `declare -p DIRSTACK; pushd
    // /x; echo ${DIRSTACK[0]}` read the old top). The mirror text is
    // deliberately left stale: GNU materializes it only on the next
    // named access, and the cell/mirror pair stays mutually coherent.
    env_vars.note_mirror_write("DIRSTACK");
}

pub(crate) fn stack_value<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
    index: usize,
) -> Option<String> {
    match env_vars.get(DIR_STACK) {
        Some(value) if !value.is_empty() => value.split(SEP).nth(index).map(str::to_string),
        _ if index == 0 => Some(validated_stack_top(env_vars, cwd)),
        _ => None,
    }
}

pub(crate) fn stack_words<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> String {
    match env_vars.get(DIR_STACK) {
        Some(value) if !value.is_empty() => {
            if !value.contains(SEP) {
                return value.clone();
            }
            let mut out = String::with_capacity(value.len());
            for (i, part) in value.split(SEP).enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push_str(part);
            }
            out
        }
        _ => validated_stack_top(env_vars, cwd),
    }
}

fn stack_field_byte_range(raw: &str, index: usize) -> Option<(usize, usize)> {
    let sep_len = SEP.len_utf8();
    let mut current = 0usize;
    let mut start = 0usize;
    for (pos, _) in raw.match_indices(SEP) {
        if current == index {
            return Some((start, pos));
        }
        current += 1;
        start = pos + sep_len;
    }
    if current == index {
        Some((start, raw.len()))
    } else {
        None
    }
}

pub(crate) fn set_stack_value(env_vars: &mut VarTable, _cwd: &Path, index: usize, value: String) {
    // GNU builtins/pushd.def:657-665 set_dirstack_element: `if (ind
    // == 0 || ...) return;` — slot 0 is not stored state, it is the
    // working directory itself, produced at every read face
    // (pushd.def:669-682 get_directory_stack appends
    // get_working_directory). rubash serializes slot 0 inside the
    // carrier, so the element-assignment door must refuse to rewrite
    // it: `DIRSTACK[0]=x` is a no-op, or every read face (dirs,
    // ${DIRSTACK[@]}, ~+0) desyncs from $PWD until the next cd/pushd
    // refresh re-binds slot 0 (rubash#2407). Every DIRSTACK assignment
    // door (plain, declare, subscript) inherits the skip from here,
    // its one shared write path (rubash#2408, rubash#2424).
    if index == 0 {
        return;
    }
    // When DIR_STACK is absent or empty, load_stack has length 1 (slot 0 only),
    // so any index >= 1 is out of range and a no-op without touching the cwd.
    let range = match env_vars.get(DIR_STACK) {
        Some(raw) if !raw.is_empty() => stack_field_byte_range(raw, index),
        _ => None,
    };
    if let Some((start, end)) = range {
        if let Some(existing) = env_vars.get_mut(DIR_STACK) {
            existing.replace_range(start..end, &value);
        }
        env_vars.note_mirror_write("DIRSTACK");
    }
}

pub(super) fn logical_dir_exists<S: BuildHasher>(
    dir: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    // The shell keeps POSIX-looking paths in PWD even on Windows.  Resolve
    // those paths before checking them, while allowing relative operands such
    // as `pushd .` and `pushd ..` against the process working directory.
    // rubash#3788: the gate is the chdir verdict, not a bare existence
    // probe — a directory without the search bit fails GNU's
    // cd_builtin with EACCES, so it must not pass the gate.
    let root_configured = crate::executor::path::shell_root_configured(env_vars);
    if !root_configured && matches!(dir, "/" | "/bin" | "/etc" | "/tmp" | "/usr") {
        return true;
    }
    let mapped: Cow<'_, Path> = if !cfg!(windows) && !root_configured {
        Cow::Borrowed(Path::new(dir))
    } else {
        Cow::Owned(shell_path_to_windows(dir, env_vars))
    };
    mapped.is_dir() && crate::executor::path::directory_has_search_permission(&mapped)
}

/// The failure text for a directory operand `logical_dir_exists` rejected:
/// GNU pushd.def routes the operand through cd_builtin, whose
/// change_to_directory (cd.def) reports the chdir errno — a path that
/// exists but is not a directory fails ENOTDIR ("Not a directory"), a
/// missing path fails ENOENT ("No such file or directory"), and a
/// directory without the search bit fails EACCES ("Permission denied",
/// rubash#3788). Reporting ENOENT for both mislabels the regular-file case (rubash#1350).
pub(super) fn dir_operand_error_text<S: BuildHasher>(
    dir: &str,
    env_vars: &HashMap<String, String, S>,
) -> &'static str {
    let mapped: Cow<'_, Path> =
        if !cfg!(windows) && !crate::executor::path::shell_root_configured(env_vars) {
            Cow::Borrowed(Path::new(dir))
        } else {
            Cow::Owned(shell_path_to_windows(dir, env_vars))
        };
    if mapped.is_dir() && !crate::executor::path::directory_has_search_permission(&mapped) {
        "Permission denied"
    } else if mapped.exists() {
        "Not a directory"
    } else {
        "No such file or directory"
    }
}

fn is_clean_relative_path(dir: &str) -> bool {
    !dir.is_empty()
        && !dir.ends_with('/')
        && !dir.contains("//")
        && !dir.contains("/.")
        && dir != "."
        && dir != ".."
        && !dir.starts_with("./")
        && !dir.starts_with("../")
}

fn is_clean_abs_posix_base(base: &str) -> bool {
    base == "/"
        || (base.starts_with('/')
            && !base.ends_with('/')
            && !base.contains("/.")
            && (!base.contains("//")
                || (base.starts_with("//")
                    && !base.starts_with("///")
                    && !base[2..].contains("//"))))
}

/// Resolve a directory operand to the logical name stored in the stack.
///
/// Relative operands are resolved against the VALIDATED logical cwd:
/// $PWD only while it still names the working directory, the physical
/// session cwd otherwise (cd/paths.rs validated_logical_pwd, rubash#2143).
/// That is the G-02 analogue of GNU's getcwd base: pushd.def:296-302
/// delegates the Dir operand to cd_builtin, whose change_to_directory
/// (cd.def:522ff) chdirs the operand as-is, so the kernel resolves a
/// relative operand against the real cwd, never $PWD (builtins/common.c:592
/// get_working_directory is getcwd). Joining onto the raw $PWD made
/// `unset PWD; pushd a` look up `/a` and `PWD=/wrong; pushd a` look up
/// `/wrong/a` (rubash#3396). This lexical step stays separate from
/// Windows filesystem mapping so POSIX paths remain visible as POSIX paths.
pub(super) fn normalize_stack_dir<S: BuildHasher>(
    dir: &str,
    env_vars: &HashMap<String, String, S>,
    cwd: &Path,
) -> String {
    let dir: Cow<'_, str> = if dir.contains('\\') {
        Cow::Owned(dir.replace('\\', "/"))
    } else {
        Cow::Borrowed(dir)
    };
    let absolute = dir.starts_with('/') || is_drive_absolute(&dir);
    // Fast path for already-normalized absolute POSIX paths (e.g. `/tmp`,
    // `/usr/local/bin`, `/`): skips validated_logical_pwd syscalls and
    // component-walk allocations.
    if dir == "/"
        || (dir.starts_with('/')
            && !dir.ends_with('/')
            && !dir.contains("//")
            && !dir.contains("/."))
    {
        return dir.into_owned();
    }
    let base = if absolute {
        String::new()
    } else {
        validated_stack_top(env_vars, cwd)
    };
    // Fast path for clean relative paths (e.g. `sub`, `a/b`) over a clean
    // absolute POSIX base: avoids combined string, component Vec, and join.
    if !absolute && is_clean_relative_path(&dir) && is_clean_abs_posix_base(&base) {
        let mut out = String::with_capacity(base.len() + 1 + dir.len());
        if base == "/" {
            out.push('/');
            out.push_str(&dir);
        } else {
            out.push_str(&base);
            out.push('/');
            out.push_str(&dir);
        }
        return out;
    }
    let combined: Cow<'_, str> = if absolute {
        Cow::Borrowed(dir.as_ref())
    } else {
        let mut joined = String::with_capacity(base.len() + 1 + dir.len());
        joined.push_str(&base);
        joined.push('/');
        joined.push_str(&dir);
        Cow::Owned(joined)
    };
    // The exactly-two-slashes evidence is the spelling the path was
    // built FROM — the operand itself for an absolute operand, the
    // base $PWD for a relative one — never the joined text, which
    // manufactures a double slash at the seam (the rule
    // cd/paths.rs logical_destination_display follows, rubash#2211).
    let slash_evidence = if absolute {
        dir.as_ref()
    } else {
        base.as_str()
    };

    let (prefix, rest) = if combined.starts_with('/') {
        ("/", combined.as_ref())
    } else if is_drive_absolute(&combined) {
        (&combined[..2], &combined[2..])
    } else {
        ("", combined.as_ref())
    };
    let mut parts = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }

    let joined_len = if parts.is_empty() {
        0
    } else {
        parts.iter().map(|p| p.len()).sum::<usize>() + parts.len() - 1
    };
    let result = if prefix == "/" {
        if parts.is_empty() {
            "/".to_string()
        } else {
            let mut out = String::with_capacity(1 + joined_len);
            for part in &parts {
                out.push('/');
                out.push_str(part);
            }
            out
        }
    } else if prefix.is_empty() {
        let mut out = String::with_capacity(joined_len);
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                out.push('/');
            }
            out.push_str(part);
        }
        out
    } else if parts.is_empty() {
        let mut out = String::with_capacity(prefix.len() + 1);
        out.push_str(prefix);
        out.push('/');
        out
    } else {
        let mut out = String::with_capacity(prefix.len() + 1 + joined_len);
        out.push_str(prefix);
        for part in &parts {
            out.push('/');
            out.push_str(part);
        }
        out
    };
    // POSIX leaves exactly two leading slashes implementation-defined
    // and GNU preserves them through canonicalization (change_to_
    // directory -> sh_canonpath); three or more collapse to one
    // (rubash#3197). The component walk above cannot represent the
    // prefix, so re-apply it through cd's own preservation helper.
    crate::builtins::cd::paths::preserve_leading_double_slash(slash_evidence, &result)
}

fn is_drive_absolute(path: &str) -> bool {
    path.len() >= 3
        && path.as_bytes()[1] == b':'
        && path.as_bytes()[0].is_ascii_alphabetic()
        && path.as_bytes()[2] == b'/'
}
