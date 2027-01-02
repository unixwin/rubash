use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

use crate::executor::mark_env_name;

mod mutate;
use mutate::shell_option_key;
pub(crate) use mutate::{
    rebind_shellopts, set_shell_option, set_shell_option_deferred, sync_posix_mode_from_variable,
    sync_shell_option_flag,
};

#[derive(Clone, Copy)]
struct ShellOption {
    name: &'static str,
}

const SHELL_OPTIONS: &[ShellOption] = &[
    ShellOption { name: "allexport" },
    ShellOption {
        name: "braceexpand",
    },
    ShellOption {
        name: "emacs",
        // Non-interactive Bash starts with both readline editing modes off.
        // The executor uses this same state for `bash -c`/script execution.
    },
    ShellOption { name: "errexit" },
    ShellOption { name: "errtrace" },
    ShellOption { name: "functrace" },
    ShellOption { name: "hashall" },
    ShellOption { name: "histexpand" },
    ShellOption {
        name: "history",
        // History is an interactive-shell feature and is off for scripts.
    },
    // GNU builtins/set.def:194-237 (o_options): `igncr` is a Cygwin-only
    // option and does not exist upstream.
    ShellOption { name: "ignoreeof" },
    ShellOption {
        name: "interactive-comments",
    },
    ShellOption { name: "keyword" },
    ShellOption { name: "monitor" },
    ShellOption { name: "noclobber" },
    ShellOption { name: "noexec" },
    ShellOption { name: "noglob" },
    ShellOption { name: "nolog" },
    ShellOption { name: "notify" },
    ShellOption { name: "nounset" },
    ShellOption { name: "onecmd" },
    ShellOption { name: "physical" },
    ShellOption { name: "pipefail" },
    ShellOption { name: "posix" },
    ShellOption { name: "privileged" },
    // GNU builtins/set.def:194-237 (o_options): `restricted` is not a
    // `set -o` option upstream — restriction is a separate shell flag set
    // by `set -r`/`bash -r` (flags.c change_flag) and never appears in the
    // o_options enumeration or SHELLOPTS.
    ShellOption { name: "verbose" },
    ShellOption { name: "vi" },
    ShellOption { name: "xtrace" },
];

// GNU prints `set -o` listings with MINUS_O_FORMAT "%-15s\t%s\n"
// (builtins/set.def:281) and `shopt -o` listings with OPTFMT "%-20s\t%s\n"
// (builtins/shopt.def:73) — the caller supplies the column width.
pub(crate) const SET_O_PRINT_WIDTH: usize = 15;
pub(crate) const SHOPT_O_PRINT_WIDTH: usize = 20;

pub(crate) fn print_shell_options<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    recreate: bool,
    width: usize,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    for option in SHELL_OPTIONS.iter().map(|option| option.name) {
        let enabled = shell_option_enabled(env_vars, option);
        if recreate {
            writeln!(
                stdout,
                "set {}o {}",
                if enabled { "-" } else { "+" },
                option
            )?;
        } else {
            writeln!(
                stdout,
                "{:<width$}\t{}",
                option,
                if enabled { "on" } else { "off" },
                width = width
            )?;
        }
    }

    Ok(())
}

pub(crate) fn print_shell_options_by_state<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    enabled_state: bool,
    recreate: bool,
    width: usize,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    for option in SHELL_OPTIONS.iter().map(|option| option.name) {
        if shell_option_enabled(env_vars, option) != enabled_state {
            continue;
        }
        if recreate {
            writeln!(
                stdout,
                "set {}o {}",
                if enabled_state { "-" } else { "+" },
                option
            )?;
        } else {
            writeln!(
                stdout,
                "{:<width$}\t{}",
                option,
                if enabled_state { "on" } else { "off" },
                width = width
            )?;
        }
    }
    Ok(())
}

pub(crate) fn print_shell_option<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
    recreate: bool,
    width: usize,
    stdout: &mut W,
) -> io::Result<Option<()>>
where
    W: Write,
{
    if !is_shell_option(name) {
        return Ok(None);
    }
    let enabled = shell_option_enabled(env_vars, name);
    if recreate {
        writeln!(stdout, "set {}o {}", if enabled { "-" } else { "+" }, name)?;
    } else {
        writeln!(
            stdout,
            "{:<width$}\t{}",
            name,
            if enabled { "on" } else { "off" },
            width = width
        )?;
    }
    Ok(Some(()))
}

pub(crate) fn is_shell_option(name: &str) -> bool {
    SHELL_OPTIONS.iter().any(|option| option.name == name)
}

/// Flag-only shell options: owned by the single-letter `shell_flags[]`
/// table (GNU flags.c:168-204; the sole current instance is `restricted`
/// at flags.c:182 `{ 'r', &restricted }`) and armed through change_flag's
/// letter branch (`set -r`, the set builtin's `r` arm), but absent from
/// the `set -o` enumeration (GNU set.def:194-237 o_options[]) and from
/// SHELLOPTS — so [`is_shell_option`] rejects them by design. The state
/// view consults this predicate so a legal flag-only name resolves to
/// the same `set_shell_option` machinery instead of falling through both
/// families as unknown (rubash#2040).
pub(crate) fn is_flag_only_shell_option(name: &str) -> bool {
    matches!(name, "restricted")
}

// The `set -o` rows in table order; a row's index is its option-bitmap
// bit (`local -` serializes the bitmap through it, function_locals.rs).
pub(crate) fn shell_option_names() -> impl Iterator<Item = &'static str> {
    SHELL_OPTIONS.iter().map(|option| option.name)
}

/// The `__RUBASH_SETOPT_<name>` storage key of every bitmap-universe
/// option, in bit order ([`shell_option_bit`]): the `SHELL_OPTIONS` rows
/// (with `-` folded to `_`) followed by the flag-only `restricted` slot.
/// Precomputed so the per-probe path never builds a key (the stack-buffer
/// build plus its `str::from_utf8` re-validation was ~40% of each
/// uncached probe) and so writers can overwrite the stored value in place
/// instead of allocating a fresh key String per flip.
const SETOPT_KEYS: [&str; SHELL_OPTION_SLOTS] = [
    "__RUBASH_SETOPT_allexport",
    "__RUBASH_SETOPT_braceexpand",
    "__RUBASH_SETOPT_emacs",
    "__RUBASH_SETOPT_errexit",
    "__RUBASH_SETOPT_errtrace",
    "__RUBASH_SETOPT_functrace",
    "__RUBASH_SETOPT_hashall",
    "__RUBASH_SETOPT_histexpand",
    "__RUBASH_SETOPT_history",
    "__RUBASH_SETOPT_ignoreeof",
    "__RUBASH_SETOPT_interactive_comments",
    "__RUBASH_SETOPT_keyword",
    "__RUBASH_SETOPT_monitor",
    "__RUBASH_SETOPT_noclobber",
    "__RUBASH_SETOPT_noexec",
    "__RUBASH_SETOPT_noglob",
    "__RUBASH_SETOPT_nolog",
    "__RUBASH_SETOPT_notify",
    "__RUBASH_SETOPT_nounset",
    "__RUBASH_SETOPT_onecmd",
    "__RUBASH_SETOPT_physical",
    "__RUBASH_SETOPT_pipefail",
    "__RUBASH_SETOPT_posix",
    "__RUBASH_SETOPT_privileged",
    "__RUBASH_SETOPT_verbose",
    "__RUBASH_SETOPT_vi",
    "__RUBASH_SETOPT_xtrace",
    "__RUBASH_SETOPT_restricted",
];

/// `SHELL_OPTIONS` rows plus the flag-only `restricted` slot.
const SHELL_OPTION_SLOTS: usize = 28;

/// Default-on options as a bitmap (bit layout: [`shell_option_bit`]):
/// braceexpand (1), hashall (6), interactive-comments (10). Same truth as
/// [`shell_option_default`]; `default_bits_agree_with_shell_option_default`
/// pins the two together.
const DEFAULT_ON_BITS: u64 = (1 << 1) | (1 << 6) | (1 << 10);

pub(crate) fn shell_option_enabled<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> bool {
    // Fast path: a bitmap-universe name reads its precomputed key — one
    // hash probe, no key construction, no UTF-8 re-validation.
    if let Some(bit) = shell_option_bit(name) {
        return match env_vars.get(SETOPT_KEYS[bit as usize]) {
            Some(value) => value == "1",
            None => DEFAULT_ON_BITS & (1u64 << bit) != 0,
        };
    }
    // A name outside the universe (a forged `__RUBASH_SETOPT_<unknown>`
    // key, or `extdebug`'s historical write through set_shell_option)
    // keeps the exact old semantics: built key, value "1" means on.
    let key = shell_option_key(name);
    env_vars
        .get(&key)
        .map(|value| value == "1")
        .unwrap_or_else(|| shell_option_default(name))
}

/// Bit position of `name` in the cached option bitmap (rubash#3232):
/// `SHELL_OPTIONS` in declaration order, with the flag-only
/// `restricted` in the slot right after them. `None` for a name outside
/// the bitmap universe.
///
/// Match directly on names in SHELL_OPTIONS order. The table-position
/// tests pin the mapping when the option list changes.
#[inline]
pub(crate) fn shell_option_bit(name: &str) -> Option<u32> {
    if name == "restricted" {
        return Some(SHELL_OPTIONS.len() as u32);
    }
    // A `match` on the name switches on length first, so a hit is a
    // couple of memcmps instead of a compare per table entry (the linear
    // scan was ~10% of a `for` loop, rubash#3232). The arms are the
    // SHELL_OPTIONS order; `shell_option_bit_matches_table_order` pins it.
    match name {
        "allexport" => Some(0),
        "braceexpand" => Some(1),
        "emacs" => Some(2),
        "errexit" => Some(3),
        "errtrace" => Some(4),
        "functrace" => Some(5),
        "hashall" => Some(6),
        "histexpand" => Some(7),
        "history" => Some(8),
        "ignoreeof" => Some(9),
        "interactive-comments" => Some(10),
        "keyword" => Some(11),
        "monitor" => Some(12),
        "noclobber" => Some(13),
        "noexec" => Some(14),
        "noglob" => Some(15),
        "nolog" => Some(16),
        "notify" => Some(17),
        "nounset" => Some(18),
        "onecmd" => Some(19),
        "physical" => Some(20),
        "pipefail" => Some(21),
        "posix" => Some(22),
        "privileged" => Some(23),
        "verbose" => Some(24),
        "vi" => Some(25),
        "xtrace" => Some(26),
        _ => None,
    }
}

/// The [`shell_option_bitmap`] bits of `names`; fails to compile for a name
/// outside the bitmap universe.
pub(crate) const fn shell_option_mask(names: &[&str]) -> u64 {
    const fn same(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut i = 0;
        while i < a.len() {
            if a[i] != b[i] {
                return false;
            }
            i += 1;
        }
        true
    }
    let mut mask = 0u64;
    let mut n = 0;
    while n < names.len() {
        let name = names[n].as_bytes();
        let mut bit = 0;
        while bit < SHELL_OPTIONS.len() && !same(SHELL_OPTIONS[bit].name.as_bytes(), name) {
            bit += 1;
        }
        assert!(bit < SHELL_OPTIONS.len() || same(name, b"restricted"));
        mask |= 1u64 << bit;
        n += 1;
    }
    mask
}

/// The whole `set -o` option state as one bitmap (bit layout:
/// [`shell_option_bit`]): one hash probe per slot through the
/// precomputed keys. `VarTable` caches this against the SETOPT write
/// generation so the per-command option probes become one integer read
/// (rubash#3232 plan item 4).
pub(crate) fn shell_option_bitmap<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> u64 {
    let mut bitmap = 0u64;
    for (bit, key) in SETOPT_KEYS.iter().enumerate() {
        let on = match env_vars.get(*key) {
            Some(value) => value == "1",
            None => DEFAULT_ON_BITS & (1u64 << bit) != 0,
        };
        if on {
            bitmap |= 1u64 << bit;
        }
    }
    bitmap
}

fn shell_option_default(name: &str) -> bool {
    // Outside the bitmap universe every name defaults off; inside it the
    // DEFAULT_ON_BITS mask is the single truth (braceexpand, hashall,
    // interactive-comments).
    match shell_option_bit(name) {
        Some(bit) => DEFAULT_ON_BITS & (1u64 << bit) != 0,
        None => false,
    }
}

/// `$SHELLOPTS` rendered from an option bitmap: every enabled
/// `SHELL_OPTIONS` row in table order, colon-joined. GNU
/// builtins/set.def:531-575 set_shellopts walks ALL of o_options[] —
/// including the readline/history binary options `emacs`, `vi` and
/// `history` (oracle, bash 5.3.20: `set -o vi; echo $SHELLOPTS` ends in
/// `:vi`; an interactive shell's SHELLOPTS carries `emacs` and
/// `history`). The flag-only `restricted` slot is never listed (it is
/// not an o_options row).
pub(crate) fn shellopts_from_bitmap(bitmap: u64) -> String {
    let mut value = String::with_capacity(96);
    for (bit, option) in SHELL_OPTIONS.iter().enumerate() {
        if bitmap & (1u64 << bit) != 0 {
            if !value.is_empty() {
                value.push(':');
            }
            value.push_str(option.name);
        }
    }
    value
}

pub(crate) fn shellopts_value<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    shellopts_from_bitmap(shell_option_bitmap(env_vars))
}

/// GNU builtins/set.def:531 set_shellopts: rebind `$SHELLOPTS` from the
#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::var_table::VarTable;

    #[test]
    fn shell_options_table_is_sorted() {
        // shell_option_bit binary-searches SHELL_OPTIONS; a row inserted
        // out of byte order would silently lose its bit.
        for pair in SHELL_OPTIONS.windows(2) {
            assert!(
                pair[0].name < pair[1].name,
                "{} must sort before {}",
                pair[0].name,
                pair[1].name
            );
        }
    }

    #[test]
    fn shell_option_bit_matches_table_position() {
        for (index, option) in SHELL_OPTIONS.iter().enumerate() {
            assert_eq!(
                shell_option_bit(option.name),
                Some(index as u32),
                "{}",
                option.name
            );
        }
        assert_eq!(
            shell_option_bit("restricted"),
            Some(SHELL_OPTIONS.len() as u32)
        );
        assert_eq!(shell_option_bit("not_an_option"), None);
        assert_eq!(shell_option_bit("extdebug"), None);
        assert_eq!(shell_option_bit(""), None);
    }

    #[test]
    fn setopt_keys_match_the_historical_key_format() {
        assert_eq!(SHELL_OPTION_SLOTS, SHELL_OPTIONS.len() + 1);
        for (index, option) in SHELL_OPTIONS.iter().enumerate() {
            assert_eq!(
                SETOPT_KEYS[index],
                format!("__RUBASH_SETOPT_{}", option.name.replace('-', "_"))
            );
        }
        assert_eq!(
            SETOPT_KEYS[SHELL_OPTIONS.len()],
            "__RUBASH_SETOPT_restricted"
        );
        assert_eq!(
            shell_option_key("interactive-comments"),
            "__RUBASH_SETOPT_interactive_comments"
        );
        assert_eq!(shell_option_key("extdebug"), "__RUBASH_SETOPT_extdebug");
    }

    #[test]
    fn default_bits_agree_with_shell_option_default() {
        let fresh = VarTable::default();
        for option in SHELL_OPTIONS {
            let expected = matches!(
                option.name,
                "braceexpand" | "hashall" | "interactive-comments"
            );
            assert_eq!(
                shell_option_default(option.name),
                expected,
                "{}",
                option.name
            );
            assert_eq!(
                shell_option_enabled(&fresh, option.name),
                expected,
                "{}",
                option.name
            );
        }
        assert!(!shell_option_enabled(&fresh, "restricted"));
        assert_eq!(shell_option_bitmap(&fresh), DEFAULT_ON_BITS);
    }

    #[test]
    fn shellopts_lists_emacs_vi_and_history_like_gnu() {
        // GNU set.def:531-575 set_shellopts walks every o_options row;
        // bash 5.3.20 prints `braceexpand:hashall:interactive-comments:vi`
        // after `set -o vi`. The old filter dropped emacs/vi/history.
        let mut env = VarTable::default();
        set_shell_option(&mut env, "vi", true);
        assert_eq!(
            env.get("SHELLOPTS").map(String::as_str),
            Some("braceexpand:hashall:interactive-comments:vi")
        );
        set_shell_option(&mut env, "emacs", true);
        assert_eq!(
            env.get("SHELLOPTS").map(String::as_str),
            Some("braceexpand:emacs:hashall:interactive-comments")
        );
        set_shell_option(&mut env, "history", true);
        assert_eq!(
            env.get("SHELLOPTS").map(String::as_str),
            Some("braceexpand:emacs:hashall:history:interactive-comments")
        );
    }

    #[test]
    fn shellopts_never_lists_flag_only_restricted() {
        let mut env = VarTable::default();
        set_shell_option(&mut env, "restricted", true);
        assert!(shell_option_enabled(&env, "restricted"));
        assert!(!env.get("SHELLOPTS").unwrap().contains("restricted"));
    }

    #[test]
    fn flips_overwrite_in_place_and_invalidate_the_cached_bitmap() {
        let mut env = VarTable::default();
        assert!(!env.shell_option_enabled("errexit"));
        for round in 0..3 {
            set_shell_option(&mut env, "errexit", true);
            assert!(env.shell_option_enabled("errexit"), "round {round}");
            assert_eq!(
                env.get("__RUBASH_SETOPT_errexit").map(String::as_str),
                Some("1")
            );
            set_shell_option(&mut env, "errexit", false);
            assert!(!env.shell_option_enabled("errexit"), "round {round}");
            assert_eq!(
                env.get("__RUBASH_SETOPT_errexit").map(String::as_str),
                Some("0")
            );
        }
    }

    #[test]
    fn deferred_flips_rebind_shellopts_once() {
        let mut env = VarTable::default();
        rebind_shellopts(&mut env);
        let before = env.get("SHELLOPTS").cloned().unwrap();
        set_shell_option_deferred(&mut env, "errexit", true);
        set_shell_option_deferred(&mut env, "nounset", true);
        // Nothing reads SHELLOPTS between the flips of one `set` word list.
        assert_eq!(env.get("SHELLOPTS"), Some(&before));
        assert!(env.shell_option_enabled("errexit") && env.shell_option_enabled("nounset"));
        rebind_shellopts(&mut env);
        assert_eq!(
            env.get("SHELLOPTS").map(String::as_str),
            Some("braceexpand:errexit:hashall:interactive-comments:nounset")
        );
    }

    #[test]
    fn forged_unknown_keys_keep_their_old_semantics() {
        let mut env = VarTable::default();
        env.insert("__RUBASH_SETOPT_not_an_option".to_string(), "1".to_string());
        assert!(shell_option_enabled(&env, "not_an_option"));
        assert!(env.shell_option_enabled("not_an_option"));
        // ...and never leak into SHELLOPTS.
        assert_eq!(
            shellopts_value(&env),
            "braceexpand:hashall:interactive-comments"
        );
    }

    #[test]
    fn extdebug_writes_functrace_and_errtrace_under_one_rebind() {
        let mut env = VarTable::default();
        set_shell_option(&mut env, "extdebug", true);
        assert!(env.shell_option_enabled("functrace"));
        assert!(env.shell_option_enabled("errtrace"));
        let shellopts = env.get("SHELLOPTS").unwrap();
        assert!(shellopts.contains("errtrace") && shellopts.contains("functrace"));
        set_shell_option(&mut env, "extdebug", false);
        assert!(!env.get("SHELLOPTS").unwrap().contains("trace"));
    }
}

#[cfg(test)]
mod shell_option_bit_tests {
    use super::*;

    #[test]
    fn shell_option_bit_matches_table_order() {
        for (index, option) in SHELL_OPTIONS.iter().enumerate() {
            assert_eq!(shell_option_bit(option.name), Some(index as u32));
        }
        assert_eq!(
            shell_option_bit("restricted"),
            Some(SHELL_OPTIONS.len() as u32)
        );
        assert_eq!(shell_option_bit("not-an-option"), None);
    }
}
