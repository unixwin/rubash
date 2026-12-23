//! `GLOBIGNORE` filtering and GNU `lib/glob` pathname pattern matching.

use super::*;

/// Returns the GLOBIGNORE pattern list when the variable is set to a
/// non-null value. A null GLOBIGNORE still enables the dotfile side effect
/// (see globignore_assigned) but contributes no filter patterns.
pub(super) fn globignore_patterns<S: BuildHasher>(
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
pub(super) fn globignore_assigned<S: BuildHasher>(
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
pub(super) fn apply_globignore<S: BuildHasher>(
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
    let mut flags = super::strmatch::FNM_PATHNAME;
    if extglob {
        flags |= super::strmatch::FNM_EXTMATCH;
    }
    if nocase {
        flags |= super::strmatch::FNM_CASEFOLD;
    }
    // smatch.c:585-603 xstrmatch(): the one dispatch point for every
    // matcher call. GNU's GLOBIGNORE path is `strmatch()` (pathexp.c:546),
    // which calls xstrmatch, which stays on internal_strmatch unless the
    // locale is multibyte and the data is not (a both-single-byte pattern
    // with only POSIX classes). `xstrmatch` carries that decision, so the
    // call site no longer re-derives it.
    super::strmatch::xstrmatch(pattern.as_bytes(), word.as_bytes(), flags)
}

pub(super) fn synthetic_dot_names(pattern: &str, globskipdots: bool) -> Vec<String> {
    if globskipdots || !pattern.starts_with('.') {
        Vec::new()
    } else {
        vec![".".to_string(), "..".to_string()]
    }
}

// ===== GNU pathname-expansion match engine (lib/glob) ======================

/// Rubash's in-word quote marker (bash CTLESC): the next character is quoted
/// data, not a pattern character.
const CTLESC: char = crate::executor::markers::CTLESC;

/// Port of pathexp.c unquoted_glob_pattern_p (pathexp.c:66-134): the shell-side
/// decision of whether a word is a pathname pattern. Implements POSIX 2.13.3:
/// an unquoted `/` cannot appear in a bracket expression, so `[qwe/qwe]` and
/// `[qwe/` are literal words, not patterns (glob7.tests). Quoted characters
/// (CTLESC-marked) are never special.
pub(super) fn unquoted_glob_pattern_p(string: &str, extended_glob: bool) -> bool {
    let chars: Vec<char> = string.chars().collect();
    let mut i = 0usize;
    let mut open = 0usize;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '?' | '*' => return true,
            '[' => open += 1,
            ']' => {
                if open > 0 {
                    return true;
                }
            }
            '/' => {
                if open > 0 {
                    open = 0;
                }
            }
            '+' | '@' | '!' => {
                if extended_glob && chars.get(i) == Some(&'(') {
                    return true;
                }
            }
            '\\' => {
                if chars.get(i) == Some(&CTLESC) {
                    i += 1;
                    if chars.get(i) == Some(&CTLESC) {
                        i += 1;
                    }
                } else {
                    // An unquoted backslash quotes (hides) the next character.
                    if i >= chars.len() {
                        return false;
                    }
                    i += 1;
                }
            }
            CTLESC => {
                if i >= chars.len() {
                    return false;
                }
                i += 1;
            }
            _ => {}
        }
    }
    false
}

/// Which leading-dot rule is in force while matching a pathname component
/// (glob.c:774: FNM_PERIOD when dotglob is off, FNM_DOTDOT when on).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DotMode {
    /// The leading-dot flags have been dropped (sm_loop.c xflags): no guard.
    Off,
    /// dotglob off: a leading `.` in the name must be matched by a literal
    /// pattern dot; `*` and `?` can never match it (sm_loop.c:104,150).
    Period,
    /// dotglob on: `*`/`?` match dotfiles but never exactly `.` or `..`
    /// (sm_loop.c:114,160).
    DotDot,
}

fn is_dot_or_dotdot(name: &str) -> bool {
    name == "." || name == ".."
}

/// smatch.c SDOT_OR_DOTDOT: the name starting at `n` is exactly `.` or `..`.
fn sdot_or_dotdot_at(name: &[char], n: usize) -> bool {
    name.get(n) == Some(&'.')
        && (name.len() == n + 1 || (name.get(n + 1) == Some(&'.') && name.len() == n + 2))
}

/// True when the pattern begins with a literal dot as glob.c skipname counts
/// it (glob.c:271-272,287-288): a raw `.` or an escaped `\.`. GNU sees the
/// escaped form as `\` + `.` because shell_glob_filename re-quotes the word
/// with quote_string_for_globbing (pathexp.c:447-453), translating the
/// lexer's CTLESC back to a backslash — so the CTLESC-quoted dot counts too.
fn pattern_leading_dot(pattern: &[char]) -> bool {
    match pattern.first() {
        Some('.') => true,
        Some(&c) if c == '\\' || c == CTLESC => pattern.get(1) == Some(&'.'),
        _ => false,
    }
}

/// Find the `)` closing the extglob group whose `(` is at `open_idx`, with
/// PATSCAN semantics (sm_loop.c): backslash/CTLESC escapes, bracket nesting
/// (including a leading `!`/`^` and POSIX `[:...:]`/`[. .]`/`[= =]` spans) and
/// paren nesting are respected. Returns the index of the closing `)`.
fn patscan_group_end(pattern: &[char], open_idx: usize) -> Option<usize> {
    let mut pnest = 0i32;
    let mut bnest = 0i32;
    let mut bfirst: Option<usize> = None;
    let mut i = open_idx + 1;
    while i < pattern.len() {
        let c = pattern[i];
        if matches!(c, '\\' | CTLESC) {
            i += 2;
            continue;
        }
        match c {
            '[' => {
                if bnest == 0 {
                    let mut first = i + 1;
                    if matches!(pattern.get(first), Some('!') | Some('^')) {
                        first += 1;
                    }
                    bfirst = Some(first);
                    bnest += 1;
                } else if matches!(pattern.get(i + 1), Some(':') | Some('.') | Some('=')) {
                    // POSIX sub-bracket span: skip to its terminator.
                    let open = pattern[i + 1];
                    let mut j = i + 2;
                    while j + 1 < pattern.len() {
                        if pattern[j] == open && pattern[j + 1] == ']' {
                            i = j + 1;
                            break;
                        }
                        j += 1;
                    }
                }
            }
            ']' => {
                if bnest > 0 && bfirst != Some(i) {
                    bnest -= 1;
                    bfirst = None;
                }
            }
            '(' => {
                if bnest == 0 {
                    pnest += 1;
                }
            }
            ')' if bnest == 0 => {
                if pnest <= 0 {
                    return Some(i);
                }
                pnest -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Split an extglob group body on top-level `|` (PATSCAN with delim '|'):
/// escapes, brackets and nested parens are respected. Empty alternatives are
/// kept (`@(|foo)` has a first alternative that matches the empty string).
fn split_top_alternatives(body: &[char]) -> Vec<Vec<char>> {
    let mut result = Vec::new();
    let mut current = Vec::new();
    let mut pnest = 0i32;
    let mut bnest = 0i32;
    let mut bfirst: Option<usize> = None;
    let mut i = 0usize;
    while i < body.len() {
        let c = body[i];
        if matches!(c, '\\' | CTLESC) {
            current.push(c);
            if i + 1 < body.len() {
                current.push(body[i + 1]);
            }
            i += 2;
            continue;
        }
        match c {
            '[' => {
                if bnest == 0 {
                    let mut first = i + 1;
                    if matches!(body.get(first), Some('!') | Some('^')) {
                        first += 1;
                    }
                    bfirst = Some(first);
                    bnest += 1;
                }
                current.push(c);
            }
            ']' => {
                if bnest > 0 && bfirst != Some(i) {
                    bnest -= 1;
                    bfirst = None;
                }
                current.push(c);
            }
            '(' => {
                if bnest == 0 {
                    pnest += 1;
                }
                current.push(c);
            }
            ')' => {
                if bnest == 0 && pnest > 0 {
                    pnest -= 1;
                }
                current.push(c);
            }
            '|' if bnest == 0 && pnest == 0 => {
                result.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
        i += 1;
    }
    result.push(current);
    result
}

/// True when the pattern starts with an extglob operator followed by `(`.
fn extglob_at(pattern: &[char], p: usize) -> bool {
    matches!(pattern.get(p), Some('+' | '*' | '?' | '@' | '!')) && pattern.get(p + 1) == Some(&'(')
}

/// Port of glob.c skipname (glob.c:256-292) plus extglob_skipname
/// (glob.c:190-253): the directory-scan pre-filter deciding whether a dirent
/// is even considered. Returns true when the name must be skipped.
pub(super) fn skipname(
    pattern: &[char],
    name: &str,
    dot_mode: DotMode,
    globskipdots: bool,
) -> bool {
    if extglob_at(pattern, 0) {
        return extglob_skipname(pattern, name, dot_mode, globskipdots);
    }
    if globskipdots && is_dot_or_dotdot(name) {
        return true;
    }
    if pattern_leading_dot(pattern) {
        return false;
    }
    let first = match name.chars().next() {
        Some(c) => c,
        None => return false,
    };
    if first != '.' {
        return false;
    }
    match dot_mode {
        // glob.c:271-274: with dotglob on only `.`/`..` require a literal dot.
        DotMode::DotDot => is_dot_or_dotdot(name),
        // glob.c:287-289: with dotglob off every dotfile requires one.
        DotMode::Period | DotMode::Off => true,
    }
}

/// Port of glob.c extglob_skipname (glob.c:190-253).
fn extglob_skipname(pattern: &[char], name: &str, dot_mode: DotMode, globskipdots: bool) -> bool {
    let op = pattern[0];
    let wild = op == '*' || op == '?';
    let Some(close) = patscan_group_end(pattern, 1) else {
        // Invalid extglob pattern: glob.c returns 0 (do not skip).
        return false;
    };
    let inner = &pattern[2..close];
    let after = &pattern[close + 1..];
    let alternatives = split_top_alternatives(inner);

    // glob.c:209-218: a whole-pattern group with a single alternative
    // recurses on that alternative (the GX_NEGATE flag is ignored by
    // skipname, so negation does not change dot visibility here).
    if after.is_empty() && alternatives.len() == 1 {
        return skipname(&alternatives[0], name, dot_mode, globskipdots);
    }

    // glob.c:225-242: if any alternative says "do not skip", we do not skip.
    for alt in &alternatives {
        if !skipname(alt, name, dot_mode, globskipdots) {
            return false;
        }
    }

    // glob.c:249-250: `*()`/`?()` can match zero occurrences, so a pattern
    // with trailing characters checks the trailing part with the original
    // flags. `!(bar).foo` (wild == false) falls through and skips dotfiles,
    // while `*(bar).foo` / `?(bar).foo` make them visible again.
    if wild && !after.is_empty() {
        return skipname(after, name, dot_mode, globskipdots);
    }
    true
}

/// Port of sm_loop.c GMATCH (strmatch) for one pathname component: pattern and
/// name are char slices; `guard` carries the leading-dot rule, which only
/// bites at the very start of the name (sm_loop.c conditions on `n == string`)
/// except for the `!` negation guard, which the C code applies at the current
/// match start whenever the flags are still in effect.
pub(super) fn gmatch(
    pattern: &[char],
    p: usize,
    name: &[char],
    n: usize,
    extglob: bool,
    guard: DotMode,
    nocase: bool,
) -> bool {
    let mut p = p;
    let mut n = n;
    while p < pattern.len() {
        let c = pattern[p];
        // EXTMATCH dispatch (sm_loop.c:85-93): the leading-dot flags survive
        // only while matching at the very start of the name.
        if extglob && extglob_at(pattern, p) {
            let local_guard = if n == 0 { guard } else { DotMode::Off };
            return extmatch(c, pattern, p + 1, name, n, local_guard, extglob, nocase);
        }
        match c {
            '?' => {
                let Some(sc) = name.get(n) else { return false };
                if guard == DotMode::Period && n == 0 && *sc == '.' {
                    return false;
                }
                if guard == DotMode::DotDot && n == 0 && sdot_or_dotdot_at(name, 0) {
                    return false;
                }
                p += 1;
                n += 1;
            }
            '*' => {
                if guard == DotMode::Period && n == 0 && name.first() == Some(&'.') {
                    return false;
                }
                if guard == DotMode::DotDot && n == 0 && sdot_or_dotdot_at(name, 0) {
                    return false;
                }
                let star_start = p;
                while p < pattern.len() && pattern[p] == '*' {
                    p += 1;
                }
                if p == pattern.len() {
                    return true;
                }
                // sm_loop.c:206-224: a run of stars directly followed by `(`
                // forms the `*(...)` extglob operator (zero or more
                // occurrences of the group). With several stars the earlier
                // ones stay wildcards: sm_loop.c:277-312 backtracks the first
                // star while the last star acts as the operator
                // (`ab**(e|f)` matches abcdef: `*` eats `cd`, `*(e|f)` `ef`).
                if pattern[p] == '(' {
                    if p - 1 == star_start {
                        let local_guard = if n == 0 { guard } else { DotMode::Off };
                        return extmatch(
                            '*',
                            pattern,
                            p + 1,
                            name,
                            n,
                            local_guard,
                            extglob,
                            nocase,
                        );
                    }
                    for split in n..=name.len() {
                        if extmatch(
                            '*',
                            pattern,
                            p + 1,
                            name,
                            split,
                            DotMode::Off,
                            extglob,
                            nocase,
                        ) {
                            return true;
                        }
                    }
                    return false;
                }
                // sm_loop.c:306: the backtracking recursion drops the leading
                // dot flags; the guards were already applied above.
                for split in n..=name.len() {
                    if gmatch(pattern, p, name, split, extglob, DotMode::Off, nocase) {
                        return true;
                    }
                }
                return false;
            }
            '\\' | CTLESC => {
                // Backslash escape / quoted character: the next pattern
                // character is a literal (sm_loop.c:121-138).
                let Some(lit) = pattern.get(p + 1) else {
                    return false;
                };
                let Some(sc) = name.get(n) else {
                    return false;
                };
                if !chars_match(*lit, *sc, nocase) {
                    return false;
                }
                p += 2;
                n += 1;
            }
            '[' => {
                let Some(sc) = name.get(n).copied() else {
                    return false;
                };
                match super::conditional::case_bracket_expression_matches_with_case(
                    pattern,
                    p,
                    Some(sc),
                    nocase,
                ) {
                    Some((matched, next)) => {
                        if !matched {
                            return false;
                        }
                        p = next;
                        n += 1;
                    }
                    None => {
                        // Unterminated bracket: `[` is a literal character
                        // (glob.tests ok 32).
                        if !chars_match('[', sc, nocase) {
                            return false;
                        }
                        p += 1;
                        n += 1;
                    }
                }
            }
            lit => {
                let Some(sc) = name.get(n) else {
                    return false;
                };
                if !chars_match(lit, *sc, nocase) {
                    return false;
                }
                p += 1;
                n += 1;
            }
        }
    }
    n == name.len()
}

/// Port of sm_loop.c EXTMATCH for one extglob group. `paren` is the index of
/// the group's `(`; the operator is at `paren - 1`.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn extmatch(
    op: char,
    pattern: &[char],
    paren: usize,
    name: &[char],
    s: usize,
    guard: DotMode,
    extglob: bool,
    nocase: bool,
) -> bool {
    let Some(close) = patscan_group_end(pattern, paren) else {
        return false;
    };
    let body = &pattern[paren + 1..close];
    let rest = close + 1;
    let alternatives = split_top_alternatives(body);

    // sm_loop.c:876: when nothing follows the group, the group must match the
    // whole remainder, so the split loop starts at the end.
    let rest_empty = rest >= pattern.len();

    let rest_matches =
        |srest: usize, xg: DotMode| gmatch(pattern, rest, name, srest, extglob, xg, nocase);
    let group_repeat_matches = |srest: usize, xg: DotMode| {
        // sm_loop.c:852 / 881: re-apply the whole group (operator included).
        gmatch(pattern, paren - 1, name, srest, extglob, xg, nocase)
    };
    let alt_matches =
        |alt: &[char], srest: usize| alt_matches_slice(alt, name, s, srest, extglob, guard, nocase);
    // sm_loop.c xflags: the leading-dot flags are dropped once the match
    // position has moved past the string start.
    let xflags = |srest: usize| if srest > s { DotMode::Off } else { guard };

    match op {
        '+' | '*' => {
            // sm_loop.c:830: `*()` first tries zero occurrences.
            if op == '*' && rest_matches(s, guard) {
                return true;
            }
            for srest in s..=name.len() {
                if alternatives.iter().any(|alt| alt_matches(alt, srest))
                    && (rest_matches(srest, xflags(srest))
                        || (srest != s && group_repeat_matches(srest, xflags(srest))))
                {
                    return true;
                }
            }
            false
        }
        '?' | '@' => {
            // sm_loop.c:867: `?()` first tries zero occurrences.
            if op == '?' && rest_matches(s, guard) {
                return true;
            }
            let start = if rest_empty { name.len() } else { s };
            for srest in start..=name.len() {
                for alt in &alternatives {
                    if alt_matches(alt, srest) && rest_matches(srest, xflags(srest)) {
                        return true;
                    }
                }
            }
            false
        }
        '!' => {
            for srest in s..=name.len() {
                let m1 = alternatives.iter().any(|alt| alt_matches(alt, srest));
                if !m1 {
                    // sm_loop.c:904-911: when nothing matched and the string
                    // starts with a dot (or is `.`/`..` under FNM_DOTDOT), the
                    // negation must not produce a match.
                    if guard == DotMode::Period && name.get(s) == Some(&'.') {
                        return false;
                    }
                    if guard == DotMode::DotDot && sdot_or_dotdot_at(name, s) {
                        return false;
                    }
                    if rest_matches(srest, xflags(srest)) {
                        return true;
                    }
                }
            }
            false
        }
        _ => false,
    }
}

/// Match the alternative `alt` against name[s..srest] (sm_loop.c:843/881: the
/// sub-pattern is matched against a prefix of the remaining string, with the
/// current flags — the leading-dot guard included). The guard's position
/// conditions refer to the sub-match start, which is position 0 of the slice.
fn alt_matches_slice(
    alt: &[char],
    name: &[char],
    s: usize,
    srest: usize,
    extglob: bool,
    guard: DotMode,
    nocase: bool,
) -> bool {
    // Match the sub-slice in place: gmatch only reads name[0..len], so
    // passing &name[s..srest] at offset 0 is identical to matching a copied
    // prefix buffer (sm_loop.c:843/881) with no per-split allocation.
    gmatch(alt, 0, &name[s..srest], 0, extglob, guard, nocase)
}

fn chars_match(pattern: char, candidate: char, nocase: bool) -> bool {
    // Byte-chars (U+E100+byte, a carried raw byte) compare as their byte
    // value (rubash#729 — glob.c matches raw bytes; sm_loop.c GLOBCHAR is
    // compared byte-wise). PUA marker codepoints exceed 0xFF and can never
    // equal a carried byte, so #735 E400-escaped user data stays data.
    let base = crate::executor::markers::BYTE_CHAR_BASE;
    let pattern_byte = (pattern as u32)
        .checked_sub(base)
        .filter(|offset| *offset < 0x100);
    let candidate_byte = (candidate as u32)
        .checked_sub(base)
        .filter(|offset| *offset < 0x100);
    if let (Some(p), Some(c)) = (pattern_byte, candidate_byte) {
        return p == c;
    }
    if let Some(p) = pattern_byte {
        return p == candidate as u32;
    }
    if let Some(c) = candidate_byte {
        // Only an ASCII literal can name the same byte (GNU compares
        // bytes; a multibyte literal like U+00E9 is bytes C3 A9 in GNU and
        // never equals a lone carried 0xE9).
        return pattern.is_ascii() && pattern as u32 == c;
    }
    if nocase {
        if pattern.is_ascii() && candidate.is_ascii() {
            pattern.eq_ignore_ascii_case(&candidate)
        } else {
            crate::locale::simple_case_lower(pattern) == crate::locale::simple_case_lower(candidate)
        }
    } else {
        pattern == candidate
    }
}
