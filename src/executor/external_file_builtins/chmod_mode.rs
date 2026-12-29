use super::*;
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use crate::shell::var_table::VarTable;
use std::hash::BuildHasher;

/// The shell's current umask for applet mode computations: the tracked
/// `__RUBASH_UMASK` when the builtin set one, else the live process mask
/// (the builtin keeps the two in sync on unix).
pub(super) fn current_umask<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> u32 {
    if let Some(mask) = env_vars
        .get("__RUBASH_UMASK")
        .and_then(|value| u32::from_str_radix(value, 8).ok())
    {
        return mask & 0o777;
    }
    #[cfg(unix)]
    {
        let mask = unsafe { libc::umask(0) };
        unsafe { libc::umask(mask) };
        (mask as u32) & 0o777
    }
    #[cfg(not(unix))]
    {
        0o022
    }
}

/// rubash#1636/#1726: whether a chmod invocation uses a shape the
/// emulation does not implement — see external_chmod's header. The
/// scan mirrors the handler's own classification (options and the
/// mode come before file operands; `--` makes the next word the mode
/// whatever it looks like) and judges only shape classes, never
/// individual cases.
pub(super) fn chmod_declines(words: &[String]) -> bool {
    let mut mode: Option<&str> = None;
    let mut files = 0usize;
    let mut after_terminator = false;
    for word in words {
        let arg = word.as_str();
        if mode.is_some() {
            // The first `--` is the option terminator even after the
            // mode (getopt_long, rubash#3106): it is not a file, so
            // `chmod 600 --` keeps files == 0 and declines to the real
            // binary's missing-operand diagnostic. A second `--` is
            // an ordinary file operand.
            if arg == "--" && !after_terminator {
                after_terminator = true;
                continue;
            }
            files += 1;
            continue;
        }
        if after_terminator {
            mode = Some(arg);
            if chmod_mode_declines(arg) {
                return true;
            }
            continue;
        }
        if arg == "--" {
            after_terminator = true;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            // Every option declines: the short letters the handler
            // parses (-f/-R/-v/-c) are accepted but never applied,
            // and every long option is swallowed the same way.
            return true;
        }
        mode = Some(arg);
        if chmod_mode_declines(arg) {
            return true;
        }
    }
    mode.is_none() || files == 0
}

/// rubash#1726: whether one chmod MODE operand needs semantics the
/// emulation's evaluator does not have — an octal value carrying
/// special bits (setuid/setgid/sticky) the emulation silently masks
/// off with `& 0o777`, or a symbolic clause using the `s`/`t`
/// permission letters, a copy class (`u`/`g`/`o` in the permission
/// slot), or more than one operator. GNU coreutils chmod evaluates
/// all of these (modechange.c), so the invocation declines instead
/// of answering wrongly or failing a legal mode.
fn chmod_mode_declines(mode: &str) -> bool {
    if !mode.is_empty() && mode.chars().all(|ch| ch.is_ascii_digit()) {
        // Octal form (a digit string with 8/9 is invalid in both
        // implementations and stays on the emulation's error path).
        return u32::from_str_radix(mode, 8)
            .map(|value| value > 0o777)
            .unwrap_or(false);
    }
    for clause in mode.split(',') {
        let chars: Vec<char> = clause.chars().collect();
        let mut index = 0;
        while index < chars.len() && matches!(chars[index], 'u' | 'g' | 'o' | 'a') {
            index += 1;
        }
        let mut operators = 0;
        while index < chars.len() {
            if !matches!(chars[index], '+' | '-' | '=') {
                break;
            }
            operators += 1;
            if operators > 1 {
                return true;
            }
            index += 1;
            // A copy class is a lone u/g/o in the permission slot.
            if index < chars.len()
                && matches!(chars[index], 'u' | 'g' | 'o')
                && (index + 1 == chars.len() || matches!(chars[index + 1], '+' | '-' | '='))
            {
                return true;
            }
            while index < chars.len() && matches!(chars[index], 'r' | 'w' | 'x' | 'X') {
                index += 1;
            }
            if index < chars.len() && matches!(chars[index], 's' | 't') {
                return true;
            }
            if index < chars.len() && !matches!(chars[index], '+' | '-' | '=') {
                break;
            }
        }
    }
    false
}

/// Apply one chmod MODE operand (octal or symbolic clauses) to BASE.
pub(super) fn apply_chmod_mode(base: u32, mode: &str, umask: u32, is_dir: bool) -> Option<u32> {
    let trimmed = mode.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_ascii_digit()) && trimmed.len() <= 4 {
        return u32::from_str_radix(trimmed, 8)
            .ok()
            .map(|value| value & 0o777);
    }
    let mut current = base;
    for clause in trimmed.split(',') {
        let mut chars = clause.chars().peekable();
        let mut who = 0u32;
        let mut who_seen = false;
        while let Some(&ch) = chars.peek() {
            let bit = match ch {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                'a' => 0o777,
                _ => break,
            };
            who |= bit;
            who_seen = true;
            chars.next();
        }
        if !who_seen {
            who = 0o777;
        }
        let op = chars.next()?;
        if !matches!(op, '+' | '-' | '=') {
            return None;
        }
        let mut perms = 0u32;
        while let Some(&ch) = chars.peek() {
            match ch {
                'r' => perms |= 0o444,
                'w' => perms |= 0o222,
                'x' => perms |= 0o111,
                'X' => {
                    // coreutils modechange.c mode_adjust: X grants
                    // execute only for a directory, or when the
                    // file's ORIGINAL mode (BASE, before this
                    // invocation's clauses) already has some execute
                    // bit — never for modes an earlier clause of the
                    // same string just created (rubash#1943).
                    if is_dir || (base & 0o111) != 0 {
                        perms |= 0o111;
                    }
                }
                _ => return None,
            }
            chars.next();
        }
        if chars.next().is_some() {
            return None;
        }
        // coreutils modechange.c (the omitted-who rule, POSIX chmod):
        // a clause that names no who is masked by the umask — its
        // permission bits are ANDed with ~umask before the operator
        // applies, for '+', '-' and '=' alike (rubash#1478: umask 007
        // `chmod +x` on 0660 must yield 0770, not 0771; measured
        // coreutils: `-w` on 0777 yields 0557, `=r` yields 0440).
        let effective = if who_seen { perms } else { perms & !umask };
        match op {
            '+' => {
                current |= who & effective;
            }
            '-' => {
                current &= !(who & effective);
            }
            '=' => {
                current = (current & !who) | (who & effective);
            }
            _ => return None,
        }
    }
    Some(current & 0o777)
}

/// Windows-port-only emulated mode store: unix chmod writes the real inode
/// mode instead (PermissionsExt::set_mode above).
#[cfg_attr(unix, allow(dead_code))]
pub(super) fn store_emulated_file_mode(env_vars: &mut VarTable, windows: &str, mode: u32) {
    let key = crate::builtins::test::EMULATED_FILE_MODES;
    let entries = env_vars.get(key).cloned().unwrap_or_default();
    let mut kept: Vec<String> = entries
        .split(DATA_DOLLAR)
        .filter(|entry| {
            !entry.is_empty()
                && entry
                    .rsplit_once('=')
                    .map(|(path, _)| path != windows)
                    .unwrap_or(true)
        })
        .map(str::to_string)
        .collect();
    kept.push(format!("{}={:o}", windows, mode));
    env_vars.insert(key.to_string(), kept.join(DATA_DOLLAR_STR));
}
