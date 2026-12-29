use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::shell::var_table::{AssocView, VarTable};
use std::collections::BTreeMap;
use std::sync::Arc;

const ARRAY_VARS: &str = "__RUBASH_ARRAY_VARS";
const ASSOC_VARS: &str = "__RUBASH_ASSOC_VARS";
const NAMEREF_VARS: &str = "__RUBASH_NAMEREF_VARS";
const UNSET_DYNAMIC_VARS: &str = "__RUBASH_UNSET_DYNAMIC_VARS";

/// GNU test.c:650 (unary `-v`): the operand goes through find_variable,
/// which follows nameref chains (variables.c:2011-2047
/// find_variable_nameref), so the verdict is the resolved TARGET's
/// set-ness, never the nameref cell's own existence (rubash#1707).
/// Returns Some(verdict) when the operand's base name is a nameref;
/// None when it is not (the caller's ordinary logic then applies —
/// including to the resolved name, which this helper substitutes by
/// recursing on the rewritten operand). Chain accounting mirrors the
/// executor's nameref_resolution: an empty/invalid/missing cell is
/// Unresolved, a chain that returns to its start or repeats a hop is
/// Circular, more than 8 hops is MaxDepth — all three read as unset.
/// A resolved target whose cell text itself carries a subscript
/// (`declare -n r='a[1]'`) is always unset here: -v tests the variable
/// find_variable returns for the target NAME and never decomposes the
/// target text into an element reference (oracle: `a=(x y);
/// declare -n r='a[1]'; [[ -v r ]]` is false even though a[1] is set),
/// while an operand subscript re-attaches to the resolved plain name
/// (`[[ -v r[1] ]]` with r->a tests a[1]).
fn dash_v_nameref_verdict(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
    positional_count: usize,
) -> Option<bool> {
    let (base, suffix) = match operand.find('[') {
        Some(index) => (&operand[..index], &operand[index..]),
        None => (operand, ""),
    };
    if !env_vars.is_marked(NAMEREF_VARS, base) {
        return None;
    }
    let mut current = base.to_string();
    for level in 1..=9 {
        if !env_vars.is_marked(NAMEREF_VARS, &current) {
            if current.contains('[') {
                return Some(false);
            }
            return Some(variable_is_set(
                &format!("{current}{suffix}"),
                env_vars,
                positional_count,
            ));
        }
        if level > 8 {
            return Some(false);
        }
        let Some(cell) = env_vars.get(&current) else {
            return Some(false);
        };
        if cell.is_empty()
            || (!is_valid_variable_name(cell) && parse_array_subscript(cell).is_none())
        {
            return Some(false);
        }
        if cell == base || cell == &current {
            return Some(false);
        }
        current = cell.clone();
    }
    Some(false)
}

fn is_valid_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first == '_' || first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// Set-ness for `test -v` / `[[ -v ]]`, over the shell variable table
/// ONLY. GNU test.c:650-677 (unary `-v`) is `find_variable(arg)`; an
/// environment entry the shell never imported is unset even while the
/// raw process environment still carries it — GNU's importer
/// (variables.c:368 initialize_shell_variables) binds such entries into
/// the separate `invalid_env` table (variables.c:126, :3307
/// bind_invalid_envvar) that find_variable never consults. The process
/// environment is therefore never a fallback here (rubash#2073): this
/// engine's ingest drops undecodable entries the same way (rubash#2064),
/// so consulting `env::var_os` reported entries the shell does not hold,
/// including entries a host adds after the session was built.
pub(crate) fn variable_is_set(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
    positional_count: usize,
) -> bool {
    if let Some(verdict) = dash_v_nameref_verdict(operand, env_vars, positional_count) {
        return verdict;
    }
    // GNU test.c:670-671 (unary `-v`): after the array-reference check,
    // `valid_number(arg, &r)` (general.c:248-281, strtoimax base 10:
    // optional sign, surrounding whitespace, errno on overflow) makes
    // `-v n` a positional-parameter probe — `r >= 0 && r <=
    // number_of_args()` (builtins/common.c:429-446, posparam_count, the
    // count of $1..$N), so `0` is always set and `00`/`01` parse
    // numerically (rubash#3783). Ordering note: a digit-only operand
    // carries no `[`, so no array-reference branch below can match it,
    // and it is not a valid identifier, so the nameref verdict above
    // cannot match it either — this check sits exactly where GNU's
    // valid_number check sits for this operand shape.
    // `positional_count` is the live window length
    // (ShellState::positional_len), frame-aware: inside a function it
    // counts that frame's positionals, and an empty-but-present
    // positional (`set -- ""`) still counts as set.
    if let Some(n) = super::valid_number(operand) {
        return n >= 0 && i128::from(n) <= positional_count as i128;
    }
    if let Some(name) = operand
        .strip_suffix("[@]")
        .or_else(|| operand.strip_suffix("[*]"))
    {
        if env_vars.is_marked(ASSOC_VARS, name) {
            // GNU test.c:664-681 unary_operator `-v` (test.def -v): the
            // operand already went through word expansion once, so
            // `a[@]`/`a[*]` arrive with AV_ALLOWALL. Under the default
            // level (`shell_compatibility_level > 51`) AV_ATSTARKEYS is
            // added and the subscript is a LITERAL key — `test -v 'm[@]'`
            // checks key `@`. Under compat (`<= 51`,
            // `arrayfunc.c:1511-1545 array_value_internal`) the whole-array
            // branch runs instead: any-element (non-empty) semantics.
            // Verified oracle matrix: default non-empty-no-@-key is false,
            // compat is true; empty is false in both; literal `@` key is
            // true in both. `[[ -v ]]` shares this function
            // (conditional.rs) and GNU agrees there too.
            let key = if operand.ends_with("[@]") { "@" } else { "*" };
            if crate::builtins::shopt::compatibility_level(env_vars) > 51 {
                return env_vars
                    .get(name)
                    .is_some_and(|value| assoc_has_key(env_vars, name, value, key));
            }
            return env_vars
                .get(name)
                .is_some_and(|value| assoc_has_any(env_vars, name, value));
        }
        if env_vars.is_marked(ARRAY_VARS, name) {
            return env_vars
                .get(name)
                .map(|value| indexed_has_any(env_vars, name, value))
                .unwrap_or(false);
        }
        return env_vars.contains_key(name);
    }

    // GNU test.c:650-668: a `[`-shaped operand that fails
    // valid_array_reference is NOT an array reference at all and falls
    // through to find_variable(arg), the literal-name lookup below. The
    // flag set reaching valid_array_reference is flag-0 for BOTH callers:
    // `test -v` passes AV_NOEXPAND (0x020), which sets none of the VA_*
    // bits the function consumes (arrayfunc.h:62 vs :69-70), and `[[ -v ]]`
    // forces array_expand_once off via set_expand_once(0,0)
    // (execute_cmd.c:4027). `a[80's]` (unterminated quote) and `F[]]`
    // (empty subscript) therefore report unset in every option state.
    let valid_arrayref = !operand.contains('[')
        || crate::executor::subscript_expansion::valid_array_reference_env(
            operand, false, false, env_vars,
        );
    if !valid_arrayref {
        return env_vars.contains_key(operand);
    }

    if let Some((name, subscript)) = parse_array_subscript(operand) {
        let Some(value) = env_vars.get(name) else {
            return subscript == "0" && dynamic_parameter_is_set(name, env_vars);
        };

        if env_vars.is_marked(ASSOC_VARS, name) {
            // The executor's -v pre-pass (rewrite_operand_array_subscript)
            // hex-encodes the resolved key behind the \x1e carrier so `]`,
            // `=` or quoting inside a key cannot corrupt the re-parse.
            let key = crate::executor::arithmetic::decode_arithmetic_assoc_key(subscript)
                .unwrap_or_else(|| subscript.to_string());
            return assoc_has_key(env_vars, name, value, &key);
        }

        if env_vars.is_marked(ARRAY_VARS, name) || is_array_storage(value) {
            // GNU arrayfunc.c:1373-1377 array_expand_index clears
            // this_command_name around evalexp (rubash#3295).
            let index = {
                let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                crate::executor::arithmetic::eval_conditional_arith_value(subscript, env_vars)
            };
            // Only a marked array is read through its name's parsed view; a
            // scalar that merely looks like storage keeps the string walk.
            let marked = env_vars.is_marked(ARRAY_VARS, name);
            return index
                .and_then(|index| match indexed_view(env_vars, name, value, marked) {
                    Some(view) => {
                        resolve_view_index(&view, index).map(|index| view.contains_key(&index))
                    }
                    None => resolve_array_index(value, index)
                        .map(|index| array_index_is_set(value, index)),
                })
                .unwrap_or(false);
        }

        return subscript == "0" && (!value.is_empty() || env_vars.contains_key(name));
    }

    if env_vars.is_marked(ASSOC_VARS, operand) {
        return env_vars
            .get(operand)
            .map(|value| assoc_has_key(env_vars, operand, value, "0"))
            .unwrap_or(false);
    }
    if env_vars.is_marked(ARRAY_VARS, operand) {
        return env_vars
            .get(operand)
            .map(|value| indexed_has(env_vars, operand, value, 0))
            .unwrap_or(false);
    }

    env_vars.contains_key(operand) || dynamic_parameter_is_set(operand, env_vars)
}

// The verdicts below come from the parsed view the variable table keeps per
// array name, so they cost a hash or tree lookup instead of a walk of the
// whole storage string. A value that is not `( ... )` storage takes the walk.

fn is_paren_storage(value: &str) -> bool {
    value.starts_with('(') && value.ends_with(')')
}

fn assoc_view(env_vars: &VarTable, name: &str, value: &str) -> Option<AssocView> {
    is_paren_storage(value)
        .then(|| env_vars.assoc_view(name))
        .flatten()
}

fn assoc_has_key(env_vars: &VarTable, name: &str, value: &str, key: &str) -> bool {
    // Under assoc_expand_once GNU's `test -v` finds no key that holds a
    // bracket. The walk loses its place at one, which is that answer.
    if key.contains(['[', ']'])
        && crate::builtins::shopt::option_enabled(env_vars, "assoc_expand_once")
    {
        return assoc_key_is_set(value, key);
    }
    match assoc_view(env_vars, name, value) {
        Some(view) => view.contains_key(key),
        None => assoc_key_is_set(value, key),
    }
}

fn assoc_has_any(env_vars: &VarTable, name: &str, value: &str) -> bool {
    match assoc_view(env_vars, name, value) {
        Some(view) => !view.is_empty(),
        None => assoc_is_nonempty(value),
    }
}

fn indexed_view(
    env_vars: &VarTable,
    name: &str,
    value: &str,
    marked: bool,
) -> Option<Arc<BTreeMap<usize, String>>> {
    let body = value.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(value);
    (marked && is_paren_storage(body))
        .then(|| env_vars.indexed_view(name))
        .flatten()
}

fn indexed_has(env_vars: &VarTable, name: &str, value: &str, index: usize) -> bool {
    match indexed_view(env_vars, name, value, true) {
        Some(view) => view.contains_key(&index),
        None => array_index_is_set(value, index),
    }
}

fn indexed_has_any(env_vars: &VarTable, name: &str, value: &str) -> bool {
    match indexed_view(env_vars, name, value, true) {
        Some(view) => !view.is_empty(),
        None => StorageIndexScan::new(value).next_index().is_some(),
    }
}

fn resolve_view_index(view: &BTreeMap<usize, String>, index: i128) -> Option<usize> {
    if index >= 0 {
        return usize::try_from(index).ok();
    }
    let max = i128::try_from(*view.keys().next_back()?).ok()?;
    usize::try_from(max.checked_add(1)?.checked_add(index)?).ok()
}

// GNU builtins/set.def:928: `unset -v` unbinds a dynamic variable like an
// ordinary one; the UNSET_DYNAMIC_VARS mark records that unbind so `-v`
// reports the name as unset.
fn dynamic_parameter_is_set(name: &str, env_vars: &crate::shell::var_table::VarTable) -> bool {
    matches!(
        name,
        "EPOCHSECONDS"
            | "EPOCHREALTIME"
            | "BASH_MONOSECONDS"
            | "SECONDS"
            | "RANDOM"
            | "SRANDOM"
            | "BASHPID"
            | "BASH_SUBSHELL"
            | "BASH_ARGV0"
            | "FUNCNAME"
            | "GROUPS"
            | "LINENO"
            | "BASH_COMMAND"
            | "SHELLOPTS"
            | "BASHOPTS"
            | "PIPESTATUS"
    ) && !env_vars.is_marked(UNSET_DYNAMIC_VARS, name)
}

fn parse_array_subscript(value: &str) -> Option<(&str, &str)> {
    let (name, subscript) = value.split_once('[')?;
    Some((name, subscript.strip_suffix(']')?))
}

fn is_array_storage(value: &str) -> bool {
    value.starts_with('(') && value.ends_with(')') || value.starts_with(STORAGE_WORD_PREFIX)
}

/// The index one storage part yields under the entry-parse rules
/// below, without materializing the entry: a `[n]=` part yields `n`
/// (a part whose bracket does not parse yields nothing), and a part
/// without `=` yields its position in the render.
fn storage_part_index(part: &str, default_index: usize) -> Option<usize> {
    match part.split_once('=') {
        Some((left, _)) => {
            let bracket = left.strip_prefix('[')?.strip_suffix(']')?;
            // Exactly the language of `bracket.parse::<usize>()`
            // (optional `+`, then ASCII digits, range-checked),
            // accumulated by hand: the generic radix parser cost
            // ~0.1 us per part in the scan profile.
            let digits = bracket.strip_prefix('+').unwrap_or(bracket);
            let mut index: usize = 0;
            let mut any_digit = false;
            for byte in digits.bytes() {
                if !byte.is_ascii_digit() {
                    return None;
                }
                any_digit = true;
                index = index
                    .checked_mul(10)?
                    .checked_add(usize::from(byte - b'0'))?;
            }
            if !any_digit {
                return None;
            }
            Some(index)
        }
        None => Some(default_index),
    }
}

/// The indices a serialized array storage yields, in render order —
/// the streaming twin of the old full-parse entry list for the
/// membership / emptiness / max queries `-v` makes: no Vec and no
/// per-element String clone, and consumers stop at the first match.
/// The yielded set is exactly the old list's index set (same part
/// split, same bracket parse, same positional fallback), so every
/// verdict is unchanged; only the cost moves from O(array size)
/// allocations per test to a byte scan that exits at the hit
/// (rubash#4334: `[[ -v arr[1] ]]` on a 10,000-element array cost
/// ~4.2 ms per call in debug probes, linear in the array size).
/// Cursor over the indices a serialized array storage yields, in
/// render order. A plain struct with a direct loop, not an iterator
/// chain: the boxed-adapter form cost ~0.2 us per part in debug
/// profiles (virtual dispatch + combinator layers per element),
/// which kept a missed verdict at ~2 ms over 10,000 parts.
struct StorageIndexScan<'a> {
    text: &'a str,
    pos: usize,
    next_default: usize,
    fallback: Option<std::str::SplitWhitespace<'a>>,
}

impl<'a> StorageIndexScan<'a> {
    fn new(value: &'a str) -> Self {
        let value = value.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(value);
        let inner = value
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
            .unwrap_or("");
        // For pure-ASCII text the byte set in `next_index` is exactly
        // char::is_whitespace, so the byte scan yields the identical
        // part stream as split_whitespace at a fraction of the cost
        // (the Unicode searcher machinery cost ~0.35 us per part in
        // debug probes). Non-ASCII text can carry Unicode whitespace
        // separators the byte scan would miss, so it keeps the exact
        // original splitter.
        let fallback = if inner.is_ascii() {
            None
        } else {
            Some(inner.split_whitespace())
        };
        StorageIndexScan {
            text: inner,
            pos: 0,
            next_default: 0,
            fallback,
        }
    }

    fn next_index(&mut self) -> Option<usize> {
        if let Some(parts) = &mut self.fallback {
            loop {
                let part = parts.next()?;
                let index = self.next_default;
                self.next_default += 1;
                if let Some(found) = storage_part_index(part, index) {
                    return Some(found);
                }
            }
        }
        let bytes = self.text.as_bytes();
        loop {
            while self.pos < bytes.len()
                && matches!(bytes[self.pos], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
            {
                self.pos += 1;
            }
            if self.pos >= bytes.len() {
                return None;
            }
            let start = self.pos;
            while self.pos < bytes.len()
                && !matches!(bytes[self.pos], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
            {
                self.pos += 1;
            }
            let part = &self.text[start..self.pos];
            let index = self.next_default;
            self.next_default += 1;
            if let Some(found) = storage_part_index(part, index) {
                return Some(found);
            }
        }
    }
}

fn array_index_is_set(value: &str, index: usize) -> bool {
    let mut scan = StorageIndexScan::new(value);
    while let Some(entry_index) = scan.next_index() {
        if entry_index == index {
            return true;
        }
    }
    false
}

fn resolve_array_index(value: &str, index: i128) -> Option<usize> {
    if index >= 0 {
        return usize::try_from(index).ok();
    }

    let mut scan = StorageIndexScan::new(value);
    let mut max_index: Option<usize> = None;
    while let Some(entry_index) = scan.next_index() {
        max_index = Some(max_index.map_or(entry_index, |m: usize| m.max(entry_index)));
    }
    let max_index = max_index?;
    let resolved = i128::try_from(max_index)
        .ok()?
        .checked_add(1)?
        .checked_add(index)?;
    usize::try_from(resolved).ok()
}

/// GNU `arrayfunc.c:1536-1545 array_value_internal()` compat branch
/// (`test -v 'm[@]'` with `shell_compatibility_level <= 51`): the
/// whole-assoc word list is non-empty iff the assoc has any entry.
fn assoc_is_nonempty(value: &str) -> bool {
    let value = value.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(value);
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return false;
    };

    split_storage_words(inner).any(|part| part.contains('='))
}

fn assoc_key_is_set(value: &str, key: &str) -> bool {
    let value = value.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(value);
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return false;
    };

    split_storage_words(inner).any(|part| {
        let Some((left, _)) = part.split_once('=') else {
            return false;
        };
        left.strip_prefix('[')
            .and_then(|left| left.strip_suffix(']'))
            .map(unquote_storage_value)
            .as_deref()
            == Some(key)
    })
}

fn split_storage_words(value: &str) -> impl Iterator<Item = String> + '_ {
    StorageWordIter {
        input: value,
        offset: 0,
    }
}

struct StorageWordIter<'a> {
    input: &'a str,
    offset: usize,
}

impl Iterator for StorageWordIter<'_> {
    type Item = String;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(ch) = self.input.get(self.offset..)?.chars().next() {
            if !ch.is_ascii_whitespace() {
                break;
            }
            self.offset += ch.len_utf8();
        }

        let mut word = String::new();
        let mut in_double = false;
        let mut escaped = false;
        let mut span_end = 0;
        for (relative, ch) in self.input[self.offset..].char_indices() {
            if relative < span_end {
                continue;
            }
            if escaped {
                word.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' && in_double {
                word.push(ch);
                escaped = true;
                continue;
            }
            if ch == '$' && !in_double {
                let rest = &self.input[self.offset + relative..];
                if let Some(len) =
                    crate::executor::assignment_helpers::storage_ansi_c_span_len(&word, rest)
                {
                    word.push_str(&rest[..len]);
                    span_end = relative + len;
                    continue;
                }
            }
            if ch == '"' {
                in_double = !in_double;
                word.push(ch);
                continue;
            }
            if ch.is_ascii_whitespace() && !in_double {
                self.offset += relative + ch.len_utf8();
                return Some(word);
            }
            word.push(ch);
        }
        self.offset = self.input.len();
        (!word.is_empty()).then_some(word)
    }
}

fn unquote_storage_value(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        return value.to_string();
    };

    let mut unquoted = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            unquoted.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else {
            unquoted.push(ch);
        }
    }
    if escaped {
        unquoted.push('\\');
    }
    unquoted
}
