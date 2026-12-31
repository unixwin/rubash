use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::io::{self, Write};

pub(crate) const SHOPT_OPTIONS: &[&str] = &[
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
    // GNU builtins/shopt.def:178-270 (shopt_vars): `completion_strip_exe`
    // is a Cygwin-only entry; upstream GNU 5.3 has no such shopt option, so
    // it must not be enumerated or accepted.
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

// C92: accept this 5.4 option by name and store it in the normal shopt
// bitmap. Keep the enumerated options (including BASHOPTS) at 5.3.20.
const KVPAIR_SPLIT: &str = "kvpair_split";

pub(super) fn state_options() -> impl Iterator<Item = &'static str> {
    SHOPT_OPTIONS.iter().copied().chain([KVPAIR_SPLIT])
}

pub(super) fn default_state() -> HashSet<String> {
    state_options()
        .filter(|name| default_enabled(name))
        .map(str::to_string)
        .collect()
}

/// Allocation-free membership test against the default state
/// (`default_state().contains(name)` without building the set): a name is
/// default-on exactly when it is a known option AND on the fixed default-on
/// list. shopt.rs state_contains hits this on EVERY option_enabled call
/// while `$__RUBASH_SHOPT_STATE` is unset (a plain script that never runs
/// `shopt`), and the per-call HashSet rebuild (63 String allocations +
/// hashing) was ~40% of the ifs-posix profile (rubash#237 perf wall).
pub(super) fn default_state_contains(name: &str) -> bool {
    default_enabled(name) && shopt_bit(name).is_some()
}

pub(super) fn print_all_shopts<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    reusable: bool,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    for name in SHOPT_OPTIONS {
        print_shopt(env_vars, name, reusable, stdout)?;
    }
    Ok(())
}

pub(super) fn print_shopts_by_state<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    enabled: bool,
    reusable: bool,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    for name in SHOPT_OPTIONS {
        if super::option_enabled(env_vars, name) == enabled {
            print_shopt(env_vars, name, reusable, stdout)?;
        }
    }
    Ok(())
}

pub(super) fn print_shopt<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
    reusable: bool,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    let enabled = super::option_enabled(env_vars, name);
    if reusable {
        writeln!(stdout, "shopt -{} {name}", if enabled { "s" } else { "u" })
    } else {
        writeln!(stdout, "{name:<20}\t{}", if enabled { "on" } else { "off" })
    }
}

pub(crate) fn is_supported_option(name: &str) -> bool {
    shopt_bit(name).is_some()
}

/// Position of `name` in [`state_options`] — its bit in a shopt state
/// bitmap. The listed options are byte-sorted (GNU builtins/shopt.def:178-270
/// shopt_vars[] is alphabetical as well), so this is a binary search
/// (~6 compares) rather than a linear scan of 63 names; the invariant is
/// pinned by `shopt_table_is_sorted_and_fits_a_u64`.
pub(crate) fn shopt_bit(name: &str) -> Option<u32> {
    if name == KVPAIR_SPLIT {
        return Some(SHOPT_OPTIONS.len() as u32);
    }
    SHOPT_OPTIONS
        .binary_search(&name)
        .ok()
        .map(|index| index as u32)
}

/// The default shopt state ([`default_state`]) as a bitmap over
/// [`shopt_bit`] positions. Computed once.
pub(super) fn default_state_bits() -> u64 {
    static BITS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *BITS.get_or_init(|| {
        state_options()
            .enumerate()
            .filter(|(_, name)| default_enabled(name))
            .fold(0u64, |bits, (index, _)| bits | (1u64 << index))
    })
}

/// Number of default-on options (the size of [`default_state`]).
pub(super) fn default_state_len() -> usize {
    default_state_bits().count_ones() as usize
}

fn default_enabled(name: &str) -> bool {
    matches!(
        name,
        "cmdhist"
            | "checkwinsize"
            | "complete_fullquote"
            | "extquote"
            | "force_fignore"
            | "globasciiranges"
            | "globskipdots"
            | "hostcomplete"
            | "interactive_comments"
            | KVPAIR_SPLIT
            | "patsub_replacement"
            | "progcomp"
            | "promptvars"
            | "sourcepath"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shopt_table_is_sorted_and_fits_a_u64() {
        assert!(state_options().count() <= 64, "shopt bitmaps are u64");
        for pair in SHOPT_OPTIONS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "{} must sort before {}",
                pair[0],
                pair[1]
            );
        }
        for (index, name) in SHOPT_OPTIONS.iter().enumerate() {
            assert_eq!(shopt_bit(name), Some(index as u32), "{name}");
        }
        assert_eq!(shopt_bit("bogus"), None);
        assert_eq!(shopt_bit("errexit"), None);
    }

    #[test]
    fn default_bits_match_default_state() {
        let state = default_state();
        assert_eq!(default_state_len(), state.len());
        for (index, name) in SHOPT_OPTIONS.iter().enumerate() {
            assert_eq!(
                default_state_bits() & (1u64 << index) != 0,
                state.contains(*name),
                "{name}"
            );
        }
    }
}
