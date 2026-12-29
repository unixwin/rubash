//! `GLOBIGNORE` specification parsing and pathname-expansion filtering.

use super::*;

/// Returns the GLOBIGNORE pattern list when the variable is set to a
/// non-null value. A null GLOBIGNORE still enables the dotfile side effect
/// (see globignore_assigned) but contributes no filter patterns.
pub(in super::super) fn globignore_patterns<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> Option<Vec<String>> {
    let value = env_vars.get("GLOBIGNORE")?;
    if value.is_empty() {
        return None;
    }
    let extglob = crate::builtins::shopt::option_enabled(env_vars, "extglob");
    Some(split_ignore_specs(value, extglob))
}

/// pathexp.c split_ignorespec (pathexp.c:604-624): split on `:` with
/// skip_to_delim's SD_EXTGLOB|SD_GLOB semantics — a colon inside a bracket
/// expression or an extglob group does not delimit
/// (`@([-.,:; _]):[![:alnum:]]`).
fn split_ignore_specs(value: &str, extglob: bool) -> Vec<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut specs: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' | CTLESC => {
                i += 2;
                continue;
            }
            '[' => {
                i += 1;
                // `]` as the first member (after `!`/`^`) is a literal.
                if i < chars.len() && matches!(chars[i], '!' | '^') {
                    i += 1;
                }
                if i < chars.len() && chars[i] == ']' {
                    i += 1;
                }
                while i < chars.len() && chars[i] != ']' {
                    // `[:class:]` inside the bracket: skip to `:]`.
                    if chars[i] == '[' && chars.get(i + 1) == Some(&':') {
                        let mut j = i + 2;
                        while j + 1 < chars.len() && !(chars[j] == ':' && chars[j + 1] == ']') {
                            j += 1;
                        }
                        i = if j + 1 < chars.len() {
                            j + 2
                        } else {
                            chars.len()
                        };
                        continue;
                    }
                    i += 1;
                }
                if i < chars.len() {
                    i += 1; // closing `]`
                }
                continue;
            }
            '(' if paren_depth > 0
                || (extglob && i > 0 && matches!(chars[i - 1], '+' | '*' | '?' | '@' | '!')) =>
            {
                paren_depth += 1;
            }
            ')' if paren_depth > 0 => {
                paren_depth -= 1;
            }
            ':' if paren_depth == 0 => {
                specs.push(chars[start..i].iter().collect());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < chars.len() {
        specs.push(chars[start..].iter().collect());
    }
    specs.into_iter().filter(|s| !s.is_empty()).collect()
}

/// True when GLOBIGNORE has been assigned at all (set, even to the null
/// string). WSL GNU 5.2.21 probe: after `GLOBIGNORE=` dotfiles still match
/// (the assignment enables the dotglob side effect) while only unsetting
/// restores the default; pattern filtering itself requires a non-null
/// value.
pub(in super::super) fn globignore_assigned<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> bool {
    // pathexp.c:507-515 setup_glob_ignore: the GLOBIGNORE side effect and
    // the dotglob shopt share ONE cell (glob_dot_filenames). Assigning a
    // NON-NULL value parses >=1 ignore spec and turns the cell ON
    // (materialized at bind time into the shopt storage, see
    // apply_shell_assignment); a set-but-NULL assignment leaves the cell
    // untouched (neither branch fires) — it does NOT turn dotglob on by
    // itself (rubash#313: bash-completion's `local GLOBIGNORE=""` made `*`
    // match `.gitignore`). Only a NON-NULL value still enables matching
    // here, covering imports that bypassed the bind hook.
    env_vars
        .get("GLOBIGNORE")
        .is_some_and(|value| !value.is_empty())
}

/// Filters a collected pathname-expansion match list by GLOBIGNORE (bash
/// glob.c ignorable()): when GLOBIGNORE is set non-null, a match whose
/// basename matches any ignore pattern is removed, and `.` / `..` are
/// always removed. Assigning GLOBIGNORE also enables dotfile matching (the
/// dotglob side effect), which the callers handle at collection time.
pub(in super::super) fn apply_globignore<S: BuildHasher>(
    matches: Vec<String>,
    env_vars: &std::collections::HashMap<String, String, S>,
) -> Vec<String> {
    let Some(patterns) = globignore_patterns(env_vars) else {
        return matches;
    };
    // pathexp.c:545: GLOBIGNORE patterns match with FNM_EXTFLAG (extglob)
    // and FNM_NOCASEGLOB (nocaseglob).
    let extglob = crate::builtins::shopt::option_enabled(env_vars, "extglob");
    let nocase = crate::builtins::shopt::option_enabled(env_vars, "nocaseglob");
    matches
        .into_iter()
        .filter(|name| {
            // pathexp.c glob_name_is_acceptable: `.`/`..` as the
            // TERMINAL component are never acceptable (always removed
            // when GLOBIGNORE is active in GNU; rubash has historically
            // kept them — the terminal-component computation is kept
            // here only for that check, the match itself is against
            // the full collected name, trailing `/` included).
            let trimmed = name.strip_suffix('/').unwrap_or(name);
            let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
            base != "."
                && base != ".."
                && !patterns.iter().any(|pattern| {
                    // GNU pathexp.c:546 glob_name_is_acceptable():
                    // strmatch(pattern, name, FNM_PATHNAME|EXTFLAG|
                    // NOCASEGLOB) on the FULL pathname — there is no
                    // basename fallback, and patterns containing `/`
                    // are not special-cased. Matching slash patterns
                    // against the basename made `sub1/*` unmatchable
                    // (rubash#1321), and matching dir results without
                    // their trailing `/` hid the trailing-wildcard
                    // behavior that hides `sub1/` under `sub*`
                    // (rubash#1322).
                    ignore_pattern_matches(pattern, name, extglob, nocase)
                })
        })
        .collect()
}

fn ignore_pattern_matches(pattern: &str, word: &str, extglob: bool, nocase: bool) -> bool {
    // pathexp.c:543-546 glob_name_is_acceptable(): GNU runs EVERY
    // GLOBIGNORE spec through `strmatch(pattern, name, FNM_PATHNAME |
    // FNMATCH_EXTFLAG | FNMATCH_NOCASEGLOB)` — one matcher, not a
    // separate engine for extglob patterns. Routing extglob specs through
    // the conditional case-pattern engine let `*`/`@(...)` reach across
    // `/` positions strmatch never tries (e.g. `*@(/)cd/efg` vs
    // `ab/cd/efg`); the unified strmatch port keeps the PATHNAME
    // `n < endp` bound (sm_loop.c:284-290).
    let mut flags = super::super::strmatch::FNM_PATHNAME;
    if extglob {
        flags |= super::super::strmatch::FNM_EXTMATCH;
    }
    if nocase {
        flags |= super::super::strmatch::FNM_CASEFOLD;
    }
    // smatch.c:585-603 xstrmatch(): the one dispatch point for every
    // matcher call. GNU's GLOBIGNORE path is `strmatch()` (pathexp.c:546),
    // which calls xstrmatch, which stays on internal_strmatch unless the
    // locale is multibyte and the data is not (a both-single-byte pattern
    // with only POSIX classes). `xstrmatch` carries that decision, so the
    // call site no longer re-derives it.
    super::super::strmatch::xstrmatch(pattern.as_bytes(), word.as_bytes(), flags)
}

pub(in super::super) fn synthetic_dot_names(pattern: &str, globskipdots: bool) -> Vec<String> {
    if globskipdots || !pattern.starts_with('.') {
        Vec::new()
    } else {
        vec![".".to_string(), "..".to_string()]
    }
}
