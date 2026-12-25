use super::super::*;
use std::hash::BuildHasher;

#[derive(Default)]
pub(in crate::executor::external_inner) struct EnvCommandConfig {
    pub(in crate::executor::external_inner) ignore_environment: bool,
    pub(in crate::executor::external_inner) null_terminated: bool,
    pub(in crate::executor::external_inner) debug: bool,
    pub(in crate::executor::external_inner) unset_names: Vec<String>,
    // Kept in argument order: coreutils env applies its NAME=value
    // operands in order (later operands supersede in place), and the
    // composed environment's print order exposes it (rubash#1806).
    pub(in crate::executor::external_inner) assignments: Vec<(String, String)>,
    pub(in crate::executor::external_inner) file: Option<String>,
    pub(in crate::executor::external_inner) chdir: Option<String>,
    pub(in crate::executor::external_inner) argv0: Option<String>,
    pub(in crate::executor::external_inner) command: Vec<String>,
}

pub(in crate::executor::external_inner) fn parse_env_assignment_arg(
    arg: &str,
) -> Option<(String, String)> {
    let (name, value) = arg.split_once('=')?;
    (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
}

pub(in crate::executor::external_inner) fn long_option_value(
    arg: &str,
    long_prefix: &str,
) -> Option<String> {
    if let Some(value) = arg.strip_prefix(long_prefix) {
        return Some(value.to_string());
    }
    None
}

/// Insert into an ordered environment composition with GNU
/// add_or_supercede semantics (variables.c): an existing name is
/// replaced in place, a new name is appended (rubash#1806).
pub(in crate::executor::external_inner) fn ordered_env_insert(
    entries: &mut Vec<(String, String)>,
    name: String,
    value: String,
) {
    if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing == name) {
        slot.1 = value;
    } else {
        entries.push((name, value));
    }
}

pub(in crate::executor::external_inner) fn ordered_env_contains(
    entries: &[(String, String)],
    name: &str,
) -> bool {
    entries.iter().any(|(existing, _)| existing == name)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor::external_inner) fn ordered_env_get<'a>(
    entries: &'a [(String, String)],
    name: &str,
) -> Option<&'a String> {
    entries
        .iter()
        .find(|(existing, _)| existing == name)
        .map(|(_, value)| value)
}

pub(in crate::executor::external_inner) fn ordered_env_remove(
    entries: &mut Vec<(String, String)>,
    name: &str,
) {
    entries.retain(|(existing, _)| existing != name);
}

pub(in crate::executor::external_inner) fn apply_env_command_environment(
    process: &mut Command,
    program: &std::path::Path,
    env_vars: &[(String, String)],
    shell_env_vars: &crate::shell::var_table::VarTable,
    inherit_required_windows: bool,
) {
    process.env_clear();
    let env_map: HashMap<String, String> = env_vars.iter().cloned().collect();
    #[cfg(windows)]
    let convert_native = crate::executor::path::external_child_uses_native_env(program, &env_map);
    #[cfg(not(windows))]
    let _ = program;
    for (name, value) in env_vars {
        if is_valid_process_env(name, value) {
            let value: std::ffi::OsString = if cfg!(windows) && name.eq_ignore_ascii_case("PATH") {
                shell_path_to_process(value, &env_map).into()
            } else if cfg!(windows) && name == "TMPDIR" {
                // Same child-boundary contract as child_env_value
                // (unixwin/niubash#162): exported TMPDIR crosses in
                // Windows-native forward-slash form, never the slash-drive
                // `/c/...` display form that foreign children (Bun-compiled
                // executables) resolve drive-relative and fail on.
                shell_path_to_windows(value, &env_map)
                    .to_string_lossy()
                    .replace('\\', "/")
                    .into()
            } else {
                // Never leak the U+E000 pair into the child's environment
                // block (rubash#141 contract, same as child_env_value /
                // the argv boundary). Windows decodes marker pairs to
                // byte chars and then takes the #4064 native-child path
                // conversion when the child is a native program; Unix
                // decodes pairs directly to raw OS bytes instead of
                // widening `0xFF` to `U+00FF` (`0xC3 0xBF`, rubash#3965).
                #[cfg(windows)]
                {
                    let decoded =
                        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(
                            value,
                        );
                    if convert_native {
                        crate::executor::path::external_env_value(name, &decoded, &env_map).into()
                    } else {
                        decoded.into()
                    }
                }
                #[cfg(not(windows))]
                crate::executor::substitution_metadata::env_value_to_os_string(value)
            };
            process.env(name, value);
        }
    }
    if inherit_required_windows {
        apply_required_windows_child_environment(process, &env_map);
    } else {
        // rubash#5189: under `env -i`, native Windows children still need
        // SYSTEMROOT and WINDIR unless explicitly supplied on the command line.
        // No-op on Unix and for POSIX-aware children.
        crate::executor::path::apply_clean_env_native_windows_child_environment(
            process,
            program,
            &env_map,
            shell_env_vars,
        );
    }
    #[cfg(windows)]
    if !inherit_required_windows && convert_native {
        crate::executor::path::clean_windows_env::add_system_directories(
            process,
            crate::executor::session_env::active_session_env_var,
        );
    }
}

#[cfg(windows)]
pub(in crate::executor::external_inner) fn materialize_required_windows_env<S: BuildHasher>(
    env_vars: &mut Vec<(String, String)>,
    shell_env_vars: &HashMap<String, String, S>,
    ignore_environment: bool,
) {
    if ignore_environment {
        return;
    }

    for name in ["SystemRoot", "WINDIR", "ComSpec"] {
        if ordered_env_contains(env_vars, name) {
            continue;
        }
        if let Some(value) = shell_env_vars
            .get(name)
            .cloned()
            .or_else(|| crate::executor::session_env::active_session_env_var(name))
        {
            ordered_env_insert(env_vars, name.to_string(), value);
        }
    }

    let home = ordered_env_get(env_vars, "USERPROFILE")
        .cloned()
        .or_else(|| shell_env_vars.get("USERPROFILE").cloned())
        .or_else(|| crate::executor::session_env::active_session_env_var("USERPROFILE"))
        .or_else(|| {
            ordered_env_get(env_vars, "HOME")
                .or_else(|| shell_env_vars.get("HOME"))
                .map(|value| {
                    shell_path_to_windows(value, shell_env_vars)
                        .to_string_lossy()
                        .into_owned()
                })
        });
    let Some(home) = home.filter(|value| !value.trim().is_empty() && !value.contains('\0')) else {
        return;
    };

    let native_home = home.replace('/', "\\");
    if !ordered_env_contains(env_vars, "USERPROFILE") {
        ordered_env_insert(env_vars, "USERPROFILE".to_string(), native_home.clone());
    }
    if !ordered_env_contains(env_vars, "HOME") {
        ordered_env_insert(env_vars, "HOME".to_string(), native_home.clone());
    }
    if let Some((drive, path)) = windows_drive_and_home_path(&native_home) {
        if !ordered_env_contains(env_vars, "HOMEDRIVE") {
            ordered_env_insert(env_vars, "HOMEDRIVE".to_string(), drive);
        }
        if !ordered_env_contains(env_vars, "HOMEPATH") {
            ordered_env_insert(env_vars, "HOMEPATH".to_string(), path);
        }
    }
    let base = native_home.trim_end_matches('\\');
    if !ordered_env_contains(env_vars, "APPDATA") {
        ordered_env_insert(
            env_vars,
            "APPDATA".to_string(),
            format!("{base}\\AppData\\Roaming"),
        );
    }
    if !ordered_env_contains(env_vars, "LOCALAPPDATA") {
        ordered_env_insert(
            env_vars,
            "LOCALAPPDATA".to_string(),
            format!("{base}\\AppData\\Local"),
        );
    }
}

#[cfg(not(windows))]
pub(in crate::executor::external_inner) fn materialize_required_windows_env<S: BuildHasher>(
    _env_vars: &mut Vec<(String, String)>,
    _shell_env_vars: &HashMap<String, String, S>,
    _ignore_environment: bool,
) {
}

#[cfg(windows)]
pub(in crate::executor::external_inner) fn windows_drive_and_home_path(
    path: &str,
) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}
