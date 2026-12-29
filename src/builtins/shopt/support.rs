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

pub(super) fn default_state() -> HashSet<String> {
    SHOPT_OPTIONS
        .iter()
        .copied()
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

const SPACES_20: &str = "                    ";

#[inline]
fn append_shopt_line(buf: &mut String, name: &str, enabled: bool, reusable: bool) {
    if reusable {
        buf.push_str(if enabled { "shopt -s " } else { "shopt -u " });
        buf.push_str(name);
        buf.push('\n');
    } else {
        buf.push_str(name);
        if name.len() < 20 {
            buf.push_str(&SPACES_20[..20 - name.len()]);
        }
        buf.push_str(if enabled { "\ton\n" } else { "\toff\n" });
    }
}

/// Effective shopt bitmask matching [`super::option_enabled`] for every entry
/// in [`SHOPT_OPTIONS`], computed with a single `SHOPT_STATE` scan and a single
/// read of the atomic / restricted-shell views.
fn effective_shopt_bits<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> u64 {
    let (mut bits, _) = super::state_bits(env_vars);
    let mut set_bit = |name: &str, on: bool| {
        if let Some(bit) = shopt_bit(name) {
            if on {
                bits |= 1u64 << bit;
            } else {
                bits &= !(1u64 << bit);
            }
        }
    };
    set_bit("xpg_echo", super::xpg_echo_enabled());
    set_bit("checkhash", super::checkhash_enabled());
    set_bit("sourcepath", super::sourcepath_enabled());
    set_bit(
        "restricted_shell",
        crate::builtins::set::shell_option_enabled(env_vars, "restricted"),
    );
    if let (Some(canon), Some(alias)) = (
        shopt_bit("array_expand_once"),
        shopt_bit("assoc_expand_once"),
    ) {
        if bits & (1u64 << canon) != 0 {
            bits |= 1u64 << alias;
        } else {
            bits &= !(1u64 << alias);
        }
    }
    bits
}

pub(super) fn print_all_shopts<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    reusable: bool,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    let bits = effective_shopt_bits(env_vars);
    let mut buf = String::with_capacity(SHOPT_OPTIONS.len() * 28);
    for (index, &name) in SHOPT_OPTIONS.iter().enumerate() {
        let enabled = bits & (1u64 << index) != 0;
        append_shopt_line(&mut buf, name, enabled, reusable);
    }
    stdout.write_all(buf.as_bytes())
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
    let bits = effective_shopt_bits(env_vars);
    let mut buf = String::with_capacity(SHOPT_OPTIONS.len() * 16);
    for (index, &name) in SHOPT_OPTIONS.iter().enumerate() {
        let is_on = bits & (1u64 << index) != 0;
        if is_on == enabled {
            append_shopt_line(&mut buf, name, is_on, reusable);
        }
    }
    stdout.write_all(buf.as_bytes())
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
    let mut buf = String::with_capacity(name.len() + 24);
    append_shopt_line(&mut buf, name, enabled, reusable);
    stdout.write_all(buf.as_bytes())
}

pub(crate) fn is_supported_option(name: &str) -> bool {
    shopt_bit(name).is_some()
}

/// Position of `name` in [`SHOPT_OPTIONS`] — its bit in a shopt state
/// bitmap. The table is byte-sorted (GNU builtins/shopt.def:178-270
/// shopt_vars[] is alphabetical as well), so this is a binary search
/// (~6 compares) rather than a linear scan of 63 names; the invariant is
/// pinned by `shopt_table_is_sorted_and_fits_a_u64`.
pub(crate) fn shopt_bit(name: &str) -> Option<u32> {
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
        SHOPT_OPTIONS
            .iter()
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
        assert!(SHOPT_OPTIONS.len() <= 64, "shopt bitmaps are u64");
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
