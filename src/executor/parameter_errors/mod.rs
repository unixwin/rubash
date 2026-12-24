use super::*;
use crate::executor::arrays::array_values;
use crate::executor::assignment_helpers::assoc_entries;
use crate::executor::expand_braced_ops::split_once_outside_subscript_str;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use crate::executor::parameter_core::word_contains_current_shell_command_substitution;

mod nested_prescan;
mod nounset;
mod scan_clean;

/// Recognize `=` / `:=` whose parameter name is a bare special parameter
/// (`!`, `@`, `*`). GNU subst.c parameter_brace_expand treats these like
/// positional parameters for the assignment operators (subst.c:10404 reports
/// "$%s: cannot assign in this way" for them); plain variable names and
/// numeric positionals are handled by parse_parameter_assignment_operator.
fn parse_special_assignment_operator(inner: &str) -> Option<(&str, bool)> {
    if let Some((name, _)) = inner.split_once(":=") {
        if matches!(name, "!" | "@" | "*") {
            return Some((name, true));
        }
    }
    if let Some((name, _)) = inner.split_once('=') {
        if matches!(name, "!" | "@" | "*") {
            return Some((name, false));
        }
    }
    None
}

/// Split a leading `name[subscript]` array-element reference out of a
/// `${...}` parameter body, returning `(base_name, subscript)`; text after
/// the closing `]` (an operator suffix) is ignored because GNU
/// parameter_brace_expand evaluates the subscript before the operator.
/// Nested subscripts are left to the real evaluator.
fn split_leading_array_ref(name: &str) -> Option<(&str, &str)> {
    let open = name.find('[')?;
    let base = &name[..open];
    if !is_shell_name(base) {
        return None;
    }
    // The closing `]` is skipsubscript's (subst.c:2186, flags 0 — the
    // shared scan in arrays/storage.rs): a quoted `]` inside the
    // subscript (`m['x]y']`) is data, not the closer (rubash#2605
    // round 3; the naive first-`]` hunt split the key at `'x`).
    let close = skipsubscript_close(name.as_bytes(), open)?;
    let subscript = &name[open + 1..close];
    if subscript.contains('[') {
        return None;
    }
    Some((base, subscript))
}

/// The subscript text of the leading `name[...]` reference of a
/// `${...}` parameter body, if it has one; text after the closing
/// `]` (an operator suffix) is ignored because GNU
/// parameter_brace_expand evaluates the subscript before the
/// operator. Unlike `split_leading_array_ref`, a subscript that
/// itself contains `[` (a nested subscript) is kept — the closing
/// `]` is skipsubscript's, which nests brackets and treats
/// `${...}` units as indivisible. An optional `!` (indirect) or
/// `#` (length) prefix is skipped: both forms still expand the
/// subscript during the fetch.
fn leading_reference_subscript(inner: &str) -> Option<&str> {
    let body = inner.strip_prefix(['!', '#']).unwrap_or(inner);
    let open = body.find('[')?;
    let head = &body[..open];
    // GNU arrayfunc.c:1297-1313 `tokenize_array_reference` requires
    // the base before `[` to pass `valid_identifier` — a digit base
    // (`${1[...]}`) or a special-parameter base (`${@[0]}`) is a bad
    // substitution, not a reference whose subscript is expanded, so
    // only an identifier base descends (the malformed arm owns the
    // rest and the real expansion reports it).
    if !is_shell_name(head) {
        return None;
    }
    let close = skipsubscript_close(body.as_bytes(), open)?;
    Some(&body[open + 1..close])
}

/// A subscript that is a clean decimal integer literal (`-3`, `0`, `42`,
/// `+7`): evaluating it through evalexp reads no variable, draws no RNG
/// and writes nothing, so its value is decidable without evaluation.
/// Multi-digit forms with a leading zero are excluded — shell arithmetic
/// reads those as octal (`08` is an evalexp error), not as the decimal
/// value written here — as is anything carrying names, expansions or
/// operators (rubash#2527).
fn clean_integer_literal_subscript(key: &str) -> Option<i128> {
    let key = key.trim();
    let (sign, digits) = match key.strip_prefix('-') {
        Some(rest) => (-1i128, rest),
        None => (1i128, key.strip_prefix('+').unwrap_or(key)),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    digits.parse::<i128>().ok().map(|value| sign * value)
}

/// Byte length of the parameter-reference portion of a `${...}` body,
/// mirroring GNU `subst.c:791 string_extract` with `SX_VARNAME` as called
/// from `parameter_brace_expand` (`subst.c:9807`, delimiter set
/// `#%^,:-=?+/@}`): the reference ends at the first unescaped operator
/// character, and a well-formed `[...]` subscript group is skipped as
/// part of the reference (`subst.c:812-818`, `skipsubscript` + the
/// `string[ni] == RBRACK` check). Brackets *after* the operator are
/// pattern/replacement text, never a subscript — `${line#[[:space:]]}`
/// references `line` (rubash#311), and `${a[5]#z}` references the
/// element `a[5]`, not an array named `a[5]#z`.
fn parameter_reference_len(body: &str) -> usize {
    const OPERATOR_SET: &[u8] = b"#%^,:-=?+/@}";
    let bytes = body.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch == b'\\' {
            if index + 1 < bytes.len() {
                index += 1;
            } else {
                break;
            }
        } else if ch == b'[' {
            // skipsubscript (subst.c:816): the shared flags-0 scan
            // (arrays/storage.rs `skipsubscript_close`) — quoted
            // spans, backquote spans and `$(...)` / `${...}`
            // constructs are units, so a quoted `]` (`m['x]y']`) does
            // not close the group early; an unterminated group leaves
            // the `[` as ordinary reference text (string[ni] != ']'
            // in string_extract, subst.c:817-818).
            if let Some(closed) = skipsubscript_close(bytes, index) {
                index = closed;
            }
        } else if OPERATOR_SET.contains(&ch) {
            break;
        }
        index += 1;
    }
    index
}

fn next_quoted_parameter_expansion_start_in_context(
    text: &str,
    mut in_double: bool,
) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        match ch {
            b'\\' => {
                // Escaped pair: \$ / \` / \} never opens a span here.
                index += 2;
            }
            0x11 => {
                // Protected glob marker plus the guarded character.
                index += 2;
            }
            0x13 | 0x14 | 0x17 | 0x18 | 0x1a | 0x1f => {
                // Legacy data markers: literal data, never delimiters.
                index += 1;
            }
            b'\'' if !in_double => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\'' {
                    index += 1;
                }
                index += 1;
            }
            b'$' if bytes.get(index + 1) == Some(&b'\'') && !in_double => {
                // ANSI-C string: backslash escapes carry through the span.
                index += 2;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'{') => return Some(index),
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                // $(...) body: a separate command source with its own scan.
                index += 2;
                let mut depth = 1usize;
                let mut single = false;
                let mut double = false;
                while index < bytes.len() {
                    let current = bytes[index];
                    if current == b'\\' && !single {
                        index += 2;
                        continue;
                    }
                    match current {
                        b'\'' if !double => single = !single,
                        b'"' if !single => double = !double,
                        b'(' if !single && !double => depth += 1,
                        b')' if !single && !double => {
                            depth -= 1;
                            if depth == 0 {
                                index += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
            b'`' => {
                // Backtick body: the dequoter copies it verbatim, so its
                // `${` belongs to the inner command (quote.tests:117).
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'`' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'"' => {
                in_double = !in_double;
                index += 1;
            }
            _ => {
                index += 1;
            }
        }
    }
    None
}
/// Bodies of the `$((...))` arithmetic expansions in `word` that a
/// pure probe may evaluate: parens are balance-matched the way
/// parse.y:3877 parse_matched_pair matches an arithmetic span, and
/// bodies containing a command substitution are excluded (evaluating
/// them would run the substitution — a side effect a probe must not
/// have; subst.c:7143 command_substitute runs as the walk reaches it).
fn speculative_arithmetic_bodies(word: &str) -> Vec<String> {
    let bytes = word.as_bytes();
    let mut bodies = Vec::new();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'$' && bytes[i + 1] == b'(' && bytes[i + 2] == b'(' {
            let mut depth = 0i32;
            let mut j = i + 1;
            let mut end = None;
            while j < bytes.len() {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(j);
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let Some(end) = end else { break };
            if end >= i + 4 {
                let body = &word[i + 3..end - 1];
                if !body.contains("$(") && !body.contains('`') {
                    bodies.push(body.to_string());
                }
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    bodies
}

/// True when `word` (raw source text when available) carries a glob
/// metacharacter outside any quoting — the failglob risk shape. A
/// quoted metachar is a false hit, which only costs the concurrent
/// fast path its admission.
pub(in crate::executor) fn word_has_unquoted_glob_meta(word: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in word.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '*' | '?' | '[' if !in_single && !in_double => return true,
            _ => {}
        }
    }
    false
}

/// Blank out (position-preserving) the spans of `word` whose `${...}`
/// fragments are NOT expansions of the current shell: `$( )` command
/// substitutions and backtick substitutions (their fragments belong to
/// the substitution child, subst.c:7143 command_substitute) and
/// single-quoted regions (no expansion at all). `$(( ))` arithmetic is
/// NOT masked — its fragments expand in the current shell. Used by the
/// parameter-assignment pre-scan (rubash#1542).
fn mask_nonlocal_expansion_spans(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out: Vec<char> = chars.clone();
    let mut index = 0usize;
    let mut in_double = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '"' => {
                in_double = !in_double;
                index += 1;
            }
            '\'' if !in_double => {
                // Single-quoted region: blank through the closing quote.
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                let end = (index + 1).min(chars.len());
                for slot in &mut out[start..end] {
                    *slot = ' ';
                }
                index = end;
            }
            '`' => {
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                let end = (index + 1).min(chars.len());
                for slot in &mut out[start..end] {
                    *slot = ' ';
                }
                index = end;
            }
            '$' if chars.get(index + 1) == Some(&'(') && chars.get(index + 2) != Some(&'(') => {
                if let Some(end) =
                    crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                {
                    for slot in &mut out[index..end] {
                        *slot = ' ';
                    }
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => {
                index += 1;
            }
        }
    }
    out.into_iter().collect()
}

/// The error pre-scan's verdict for one parameter name (rubash#2595 /
/// #2762): the simulated-binding table first, then the #2527 pure
/// probe. `Undecidable` means the verdict needs an evaluating fetch —
/// a subscript the pure probe cannot settle without executing it.
enum ScanValue {
    /// Unset (no value at all).
    Unset,
    /// Set to the given value (empty counts as null for `:?`).
    Set(String),
    /// Set, but the value is unknown (bound by a non-literal `:=` /
    /// `=` word the scan must not evaluate). Decides set-ness only.
    SetUnknown,
    /// No verdict without evaluating.
    Undecidable,
}

/// The outcome of adjudicating one `:?` / `?` span in the scan.
enum QuestionOutcome {
    /// The span does not error.
    NoError,
    /// The span errors (report it).
    Error,
    /// Pure (pipeline-admission) mode and the span is undecidable:
    /// count it as pending without evaluating anything.
    ProvisionalPending,
}

impl Executor {
    pub(in crate::executor) fn parameter_assignment_error(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, &'static str)> {
        for word in &cmd.words {
            if let Some(error) = self.parameter_assignment_error_in_word(word) {
                return Some(error);
            }
        }
        for value in cmd.assignment_values() {
            if let Some(error) = self.parameter_assignment_error_in_word(value) {
                return Some(error);
            }
        }
        None
    }

    pub(in crate::executor) fn parameter_assignment_error_in_word(
        &self,
        word: &str,
    ) -> Option<(String, &'static str)> {
        // This pass diagnoses assignment operators only (subst.c:10346,
        // 10404). A plain read can still fail nounset in its own pass.
        if !word.contains('=') || !word.contains('$') {
            return None;
        }
        // rubash#1597: the bad-array-subscript class is adjudicated by
        // the shared helper below (also consulted by the word scan
        // behind for-list / case / [[ ]] positions); the
        // readonly/positional arms keep their own loop further down.
        if let Some(name) = self.bad_array_subscript_assignment_in_word(word) {
            return Some((name, "bad array subscript"));
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // rubash#1542: fragments inside a command-substitution span
        // belong to the substitution's child (subst.c:7143
        // command_substitute) — the child's own commands are scanned
        // when they run. This textual pre-scan of the ENCLOSING word
        // must not claim them: `x=$(echo ${v:=x})` reported the child's
        // failure against the parent command and discarded it at the
        // top level. Mask substitution/backtick/single-quoted spans
        // before scanning (positions preserved).
        let masked;
        let word = if word.contains("$(") || word.contains('`') || word.contains('\'') {
            masked = mask_nonlocal_expansion_spans(word);
            &masked
        } else {
            word
        };
        let mut rest = word;
        while let Some(start) = rest.find("${") {
            let after_start = &rest[start + 2..];
            let end = matching_parameter_brace(after_start)?;
            let inner = &after_start[..end];
            if let Some((name, require_non_empty)) = parse_parameter_assignment_operator(inner) {
                // GNU only reports when the assignment is actually
                // attempted against an unassignable target — check the
                // (subscript-free) target first so `${a[$((i++))]:=x}` on
                // a normal array does not evaluate the subscript here at
                // all; param_expand's single array_expand_index does it
                // once during the real expansion.
                let is_positional = name.parse::<usize>().is_ok_and(|index| index > 0);
                let target = parse_array_subscript(name)
                    .map(|(array_name, _)| array_name.to_string())
                    .unwrap_or_else(|| {
                        self.nameref_target_name(name)
                            .unwrap_or_else(|| name.to_string())
                    });
                let readonly = is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &target);
                // GNU subst.c:8153 (parameter_brace_expand_rhs): the
                // `=`/`:=` bind tests ASSIGN_DISALLOWED — an att_noassign
                // target (variables.h:243) fails exactly like a readonly
                // one (EX_BADUSAGE pre-set, expand_wdesc_error DISCARD)
                // except that bind_variable_internal prints nothing for
                // noassign (variables.c:3130/3152 diagnose only
                // readonly). The empty message encodes that silent
                // class: consumers skip the diagnostic line and keep
                // the class-2 status (rubash#2369). Readonly is tested
                // first — a user-marked readonly carrier reports
                // err_readonly in GNU too.
                let noassign =
                    !readonly && is_live_noassign_bash_array(&self.shell_state.env_vars, &target);
                if (is_positional || readonly || noassign)
                    && self.parameter_assignment_required(name, require_non_empty)
                {
                    if is_positional {
                        return Some((format!("${name}"), "cannot assign in this way"));
                    }
                    if readonly {
                        return Some((target, "readonly variable"));
                    }
                    return Some((target, ""));
                }
            } else if let Some((name, require_non_empty)) = parse_special_assignment_operator(inner)
            {
                // GNU subst.c:10404-10410: `=` / `:=` on a special parameter
                // (`!`, `@`, `*`) with the parameter unset (or null for `:=`)
                // reports "$X: cannot assign in this way" and returns
                // &expand_wdesc_error (non-fatal DISCARD, subst.c:4296).
                // #, $, ?, -, 0 are always set, so only !/@/* reach the error
                // path. parse_parameter_assignment_operator rejects these
                // names, and without this branch `${!=x}` fell into the
                // indirect-expansion scanner and misreported "bad
                // substitution" while `${@=x}` expanded silently empty.
                if self.special_assignment_required(name, require_non_empty) {
                    return Some((format!("${name}"), "cannot assign in this way"));
                }
            }
            rest = &after_start[end + 1..];
        }
        None
    }

    /// rubash#1597: the name (as written) of a triggered `=` / `:=`
    /// whose left-hand side is the all-elements spelling (`name[@]` /
    /// `name[*]`) on a base that is NOT an associative array. GNU
    /// parameter_brace_expand's `case '='` (subst.c:10346) hands the
    /// RHS to parameter_brace_expand_rhs (subst.c:8096) with the
    /// subscript text still attached, and the bind fails with
    /// `name[@]: bad array subscript` (EX_BADUSAGE). The one legal
    /// base is an associative array, where the literal "@" / "*" text
    /// is just a key. The trigger test is the operator's own set/null
    /// test over the joined elements (parameter_assignment_required),
    /// so a set array whose elements are non-null never reaches the
    /// bind. Shared by the simple-command pre-scan and the word scan
    /// behind for-list / case / [[ ]] positions
    /// (parameter_expansion_error_in_word_context).
    pub(in crate::executor) fn bad_array_subscript_assignment_in_word(
        &self,
        word: &str,
    ) -> Option<String> {
        if !word.as_bytes().contains(&b'$') || !word.contains('=') {
            return None;
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // Same #1542 masking discipline as the sibling scan: fragments
        // inside a command-substitution span belong to the child.
        let masked;
        let word = if word.contains("$(") || word.contains('`') || word.contains('\'') {
            masked = mask_nonlocal_expansion_spans(word);
            &masked
        } else {
            word
        };
        let mut rest = word;
        while let Some(start) = rest.find("${") {
            let after_start = &rest[start + 2..];
            let end = matching_parameter_brace(after_start)?;
            let inner = &after_start[..end];
            if let Some((name, require_non_empty)) = parse_parameter_assignment_operator(inner) {
                if let Some(base) = name
                    .strip_suffix("[@]")
                    .or_else(|| name.strip_suffix("[*]"))
                {
                    let resolved_base = self
                        .nameref_target_name(base)
                        .unwrap_or_else(|| base.to_string());
                    let base_is_assoc =
                        is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved_base);
                    if !base_is_assoc && self.parameter_assignment_required(name, require_non_empty)
                    {
                        return Some(name.to_string());
                    }
                }
            }
            rest = &after_start[end + 1..];
        }
        None
    }

    pub(in crate::executor) fn parameter_assignment_required(
        &self,
        name: &str,
        require_non_empty: bool,
    ) -> bool {
        match self.parameter_operator_value(name) {
            Some(value) => require_non_empty && value.is_empty(),
            None => true,
        }
    }

    /// GNU fatality condition for `=` / `:=` on a special parameter
    /// (subst.c:10404 path): the error fires only when the parameter is
    /// UNSET (`=`) or unset-or-null (`:=`). `!` is unset until the first
    /// background job; `@` / `*` are unset with zero positional parameters.
    fn special_assignment_required(&self, name: &str, require_non_empty: bool) -> bool {
        let is_set = match name {
            "!" => self.shell_state.last_background_pid.is_some(),
            "@" | "*" => !self.shell_state.positional_window().is_empty(),
            _ => true,
        };
        if require_non_empty {
            !is_set
                || self
                    .parameter_error_value(name)
                    .is_none_or(|value| value.is_empty())
        } else {
            !is_set
        }
    }

    pub(in crate::executor) fn parameter_operator_value(&self, name: &str) -> Option<String> {
        if let Some(value) = self.indirect_parameter_operator_value(name) {
            return value;
        }
        // `${arr[*]:-word}` / `${arr[@]:-word}`: operator tests and values
        // apply to the whole array joined with spaces (Bash semantics).
        if let Some(array_name) = name
            .strip_suffix("[*]")
            .or_else(|| name.strip_suffix("[@]"))
        {
            // rubash#375: the six dynamic stack arrays answer set-ness and
            // the joined value from the live view — the storage render
            // existed only to be parsed back for is_empty()/join (GNU
            // tests array elements on the maintained ARRAY object,
            // variables.c INIT_DYNAMIC_VAR). bats' per-firing
            // `${BASH_LINENO[@]+"${BASH_LINENO[@]}"}` paid the round trip
            // twice per DEBUG trap. Same contract as the storage path
            // below: space join for BOTH `[@]` and `[*]`, elements
            // normalized like array_values does.
            if let Some(values) = self.dynamic_stack_array_values(array_name) {
                let values = values
                    .into_iter()
                    .map(normalize_array_expanded_value)
                    .collect::<Vec<_>>();
                if values.is_empty() {
                    return None;
                }
                return Some(values.join(" "));
            }
            let values = self
                .parameter_array_storage(array_name)
                .map(|storage| {
                    if self.parameter_is_array_variable(array_name) {
                        array_values(&storage)
                    } else {
                        // Scalar base (`x[@]`/`x[*]` on VT_VARIABLE): one
                        // element, the whole string — never re-parsed as
                        // list storage (rubash#755).
                        vec![shell_safe_value(&storage)]
                    }
                })
                .unwrap_or_default();
            if values.is_empty() {
                return None;
            }
            return Some(values.join(" "));
        }
        // GNU subst.c:10131: for the five dynamic stack arrays the
        // operator fetch is element 0 of the live ARRAY object — NULL
        // when the array has no element 0 (all five under `bash -c`
        // before any function call), never a stored mirror's
        // fabricated empty scalar (rubash#2334).
        if let Some(fetch) = self.dynamic_stack_array_scalar(name) {
            return fetch;
        }
        if is_shell_name(name) {
            return self
                .dynamic_parameter_value(name)
                .or_else(|| self.shell_variable_value(name));
        }
        if let Some(value) = self.array_element_parameter_value(name) {
            return Some(value);
        }
        self.parameter_error_value(name)
    }

    /// GNU subst.c:9917 want_indir + subst.c:122 VALID_INDIR_PARAM: a `!`
    /// prefix introduces indirect expansion only when the next character is
    /// a valid indirect parameter; `#` and `?` qualify only outside posix
    /// mode, so `${!?}` under `sh` is the `!` parameter under the `?`
    /// operator (posixexp2.sub test 6), not indirection through `$?`.
    pub(in crate::executor) fn indirect_parameter_body<'a>(
        &self,
        name: &'a str,
    ) -> Option<&'a str> {
        let body = name.strip_prefix('!')?;
        if self.posix_mode_enabled() && matches!(body.chars().next(), Some('#' | '?')) {
            return None;
        }
        Some(body)
    }

    /// GNU subst.c:7839-7885 parameter_brace_find_indir resolves the
    /// indirect SOURCE in scalar form: t is the source variable's value
    /// with an array name yielding element 0 (assoc: key "0") and an
    /// array with no such element yielding NULL. Every validity and
    /// value decision for `${!...}` uses THIS text, never the raw
    /// storage encoding of the variable (whose element separators are
    /// in-band markers) — rubash#1147 validated/joined the storage text
    /// instead, inverting `${!assoc[@]:-d}` outcomes and leaking marker
    /// bytes into the `invalid variable name` diagnostic.
    pub(in crate::executor) fn indirect_source_scalar_value(&self, name: &str) -> Option<String> {
        if let Some(value) = self.shell_state.env_vars.get(name) {
            return self.scalar_parameter_value(name, value);
        }
        // The PIPESTATUS cell lives in shell_state in its array form —
        // env_vars carries it only for a user-assigned scalar shape —
        // so the scalar-form value (array element 0, what
        // parameter_brace_find_indir reads for an array source) comes
        // from the state cell (rubash#1566).
        if name == "PIPESTATUS" {
            return self.pipestatus_element(0);
        }
        None
    }

    /// Whether `name` names the materialized PIPESTATUS cell. GNU
    /// set_pipestatus_array (variables.c:6291) writes the PIPESTATUS
    /// ARRAY object directly, so find_variable finds the variable
    /// whenever the cell exists — every completed command materializes
    /// it — even though rubash keeps that form in shell_state rather
    /// than env_vars. An Absent shape (no command has completed yet,
    /// or an `unset` the next completion has not yet undone) is
    /// genuinely unset, matching GNU's lazy creation (rubash#1566).
    pub(in crate::executor) fn pipestatus_cell_exists(&self, name: &str) -> bool {
        name == "PIPESTATUS"
            && self.shell_state.pipestatus_shape != crate::shell::state::PipestatusShape::Absent
    }

    fn indirect_parameter_operator_value(&self, name: &str) -> Option<Option<String>> {
        let indirect_name = self.indirect_parameter_body(name)?;
        if let Some(target_name) = self.nameref_target_name(indirect_name) {
            return Some(Some(target_name));
        }
        // GNU param_expand (subst.c:10058-10068) resolves an indirect
        // POSITIONAL reference to the parameter NAME held by that positional,
        // then applies the operator to *that* parameter's set-state and
        // value. With $1=a and a="" (set but null), ${!1-$z} must yield ""
        // (`-` does not substitute for a set parameter) while ${!1:-$z}
        // substitutes $z; with $9 unset the operator sees an unset
        // parameter either way. The previous code fell through to
        // parameter_error_value, which returned $1's raw value ("a") as the
        // operator result.
        //
        // The same two-step holds for a SPECIAL-parameter source
        // (`#`, `?`, `@`, `*`, `0`): parameter_brace_find_indir
        // (subst.c:7839-7881) resolves every parameter kind to t —
        // the positional window count for `#`, the status text for
        // `?`, the joined positionals for `@`/`*`, the script name for
        // `0` — and the operator then applies to the parameter t
        // names (`${!#:-d}` with $#=2 expands $2; `${!#x}` stays a
        // bad substitution because `#x` is no parameter). Routing
        // through parameter_error_value also fixes `0` indexing into
        // the positional window at element 0 ($1) instead of $0.
        if matches!(indirect_name, "#" | "?" | "@" | "*") || indirect_name.parse::<usize>().is_ok()
        {
            // parameter_error_value reads an all-digit name through
            // get_dollar_var_value (subst.c:3707): 0 names `$0`, 1.. the
            // positional window, leading zeros included (`${!010}` is $10,
            // rubash#3784).
            return match self.parameter_error_value(indirect_name) {
                Some(t) => Some(self.parameter_operator_value(&t)),
                None => Some(None),
            };
        }
        // GNU subst.c:7924-7945 parameter_brace_expand_indir: a
        // subscripted source (`${!name[sub]<op>...}`) resolves t through
        // the subscripted reference itself — the element value, or the
        // all-elements value for `[@]`/`[*]` — then the operator applies
        // to the parameter t names (rubash#1147).
        if parse_array_subscript(indirect_name).is_some() {
            return match self.parameter_operator_value(indirect_name) {
                Some(t) => Some(self.indirect_target_values(&t).into_iter().next()),
                None => Some(None),
            };
        }
        let Some(raw_value) = self.shell_state.env_vars.get(indirect_name) else {
            // No value entry: a declared-unset source still yields an
            // (unset) t, so the operator adjudicates an unset parameter;
            // a wholly absent source is not this form.
            if is_marked_var(
                &self.shell_state.env_vars,
                DECLARED_UNSET_VARS,
                indirect_name,
            ) {
                return Some(None);
            }
            // The PIPESTATUS state cell is a materialized source too
            // (rubash#1566): adjudicate the operator through its
            // scalar-form value, exactly like the env-backed path
            // below the gate.
            if self.pipestatus_cell_exists(indirect_name) {
                return match self.indirect_source_scalar_value(indirect_name) {
                    Some(t) => Some(self.indirect_target_values(&t).into_iter().next()),
                    None => Some(None),
                };
            }
            return None;
        };
        if raw_value.ends_with("[@]") || raw_value.ends_with("[*]") {
            let values = self.indirect_target_values(raw_value);
            if values.is_empty() {
                return Some(None);
            }
            return Some(Some(self.join_expanded_array_values(values, raw_value)));
        }

        match self.indirect_source_scalar_value(indirect_name) {
            Some(t) => Some(self.indirect_target_values(&t).into_iter().next()),
            None => Some(None),
        }
    }

    fn is_valid_length_parameter_name(name: &str) -> bool {
        if name.is_empty() {
            return true;
        }
        // rubash#1287: `${#$'...'}` — a complete ANSI-C quoted literal is
        // a valid length operand (GNU subst.c parameter_brace_expand
        // accepts it and expands the length of the unset parameter, 0).
        // The k5 fix admitted the form in the expansion gate and the
        // length dispatcher but missed this pre-scan, so the shell still
        // rejected it end to end; admitted here at integration.
        let name_bytes = name.as_bytes();
        if crate::executor::expand_word::ansi_c_literal_end(name_bytes)
            == Some(name_bytes.len().saturating_sub(1))
            && name_bytes.len() >= 3
        {
            return true;
        }
        // `${##}` is the length of `$#` (exp.tests:376 -> 1 with $#=5) and
        // `${#!}` the length of `$!` (more-exp.tests -> 0 while unset), so
        // both special names are valid length parameters in GNU.
        if matches!(name, "@" | "*" | "?" | "$" | "-" | "0" | "#" | "!") {
            return true;
        }
        if name.parse::<usize>().is_ok() {
            return true;
        }
        if name.ends_with("[@]") || name.ends_with("[*]") {
            let base = &name[..name.len() - 3];
            return !base.is_empty() && is_shell_name(base);
        }
        // GNU subst.c valid_length_expression: `${#arr[index]}` is valid —
        // it returns the length of element `index` of array `arr`.  Both
        // integer-indexed (`${#a[5]}`) and associative (`${#aa[key]}`) forms
        // are accepted.  array.tests:89 `${#a[5]}` -> 11 ("hello world").
        if let Some((array_name, _key)) = parse_array_subscript(name) {
            if is_shell_name(array_name) {
                return true;
            }
        }
        // GNU subst.c valid_length_expression: after `#`, a leading name
        // character continues as a name; ANY other first character means the
        // `#` itself is the special parameter `$#` and the remainder must be
        // a parameter operator expression with a non-empty word. GNU probe
        // 2026-09-02 (WSL bash 5.2.21): `${#-posparams}` and `${#?:-xyz}`
        // are VALID (`0`), `${#:x}`/`${#:foo}` are valid, while the
        // empty-word operator forms `${#:}`, `${#/}`, `${#%}`, `${#=}`,
        // `${#+}` and the non-name suffixes `${#1xyz}`, `${#x@}`,
        // `${#x:y}` are bad substitution.
        is_shell_name(name) || Self::is_length_operator_expression(name)
    }

    /// Valid indirect target values: shell names, all-digit positionals,
    /// the special parameters, and valid array references. Anything else
    /// triggers GNU's "invalid variable name" when indirected through
    /// (probe: x=123bad).
    pub(in crate::executor) fn is_valid_indirect_target(value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        if is_shell_name(value) || value.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
        if matches!(value, "@" | "*" | "#" | "?" | "$" | "-" | "!") {
            return true;
        }
        // GNU valid_brace_expansion_word (subst.c:7590) accepts a value
        // that is a valid array reference: ${!ref} with ref="a[@]"
        // performs array indirection (new-exp9.sub) instead of reporting
        // "invalid variable name".
        Self::is_valid_indirect_array_reference(value)
    }

    /// GNU valid_array_reference (arrayfunc.c): a `{name[...]}` form
    /// whose base is a shell identifier and whose bracketed subscript is
    /// non-empty and simple (no nested brackets).
    pub(in crate::executor) fn is_valid_indirect_array_reference(value: &str) -> bool {
        let Some(open) = value.find('[') else {
            return false;
        };
        if !value.ends_with(']') {
            return false;
        }
        let base = &value[..open];
        let subscript = &value[open + 1..value.len() - 1];
        !subscript.is_empty()
            && !subscript.contains('[')
            && !subscript.contains(']')
            && is_shell_name(base)
    }

    /// Validates the body of a `${!...}` expansion: a simple parameter
    /// reference (name, numeric positional, or special), optionally with a
    /// trailing array subscript (`${!arr[@]}` keys form) or a `${!prefix@}`
    /// variable-name listing suffix. `${!}` itself is the $! parameter.
    fn is_valid_indirect_expression(expr: &str) -> bool {
        if expr.is_empty() {
            return true;
        }
        // GNU param_expand (subst.c): a `!` whose next character is an
        // operator (`-` `=` `+` `:`) is the `$!` parameter WITH that
        // operator (`${!-ok 27}` substitutes `ok 27` while `$!` is unset;
        // `${!:-posparams}`), not an indirect expansion through a variable
        // named by the body. The body is valid and the operator family
        // expands it; only `?` `$` `#` etc. stay indirect (special params).
        if matches!(expr.chars().next(), Some('-' | '=' | '+' | ':')) {
            return true;
        }
        let base = match expr.rfind('[') {
            Some(start) if expr.ends_with(']') => &expr[..start],
            _ => expr,
        };
        if base.is_empty() {
            return false;
        }
        // The body may BE a special parameter (`${!*}`, `${!@}`,
        // `${!#}`...): subst.c:122 VALID_INDIR_PARAM takes `*`/`@` as
        // the indirect SOURCE itself. This check must run before the
        // prefix-list arm below — a body of exactly `*` or `@` also
        // "strips" to an empty prefix, which shadowed the special and
        // misreported the form as a bad substitution (rubash#2649).
        if matches!(base, "@" | "*" | "#" | "?" | "$" | "-" | "!" | "0")
            || base.parse::<usize>().is_ok()
            || is_shell_name(base)
        {
            return true;
        }
        // A special-parameter SOURCE with an operator tail — `${!#:-d}`,
        // `${!?-d}`, `${!@:-d}` — is a legal indirection too: GNU
        // parameter_brace_expand_indir (subst.c:7907-7918) resolves the
        // source through parameter_brace_find_indir for every parameter
        // kind, then applies the operator to the word t names. `#`/`?`
        // heads reach here only outside posix mode
        // (indirect_parameter_body); `$`/`-`/`!` heads stay a bad
        // substitution — VALID_INDIR_PARAM (subst.c:122) does not admit
        // them as sources.
        //
        // The tail class is exactly the string_extract stop set at
        // subst.c:9844-9860 (`#%:-=?+/@`): `^` and `,` are NOT scanned
        // after a special indir source, so `${!#^}`/`${!#,}` stay bad
        // substitutions (named and positional heads keep them — casemod
        // binds post-expansion there, `${!x^}` -> Zzz).
        if matches!(base.chars().next(), Some('@' | '*' | '#' | '?')) {
            return matches!(
                base[1..].chars().next(),
                Some('#' | '%' | ':' | '-' | '=' | '?' | '+' | '/' | '@')
            );
        }
        if let Some(prefix) = base.strip_suffix(['@', '*']) {
            return !prefix.is_empty() && is_shell_name(prefix);
        }
        // GNU also accepts a valid leading name followed by an operator
        // expression applied to the indirect value (${!x//c/x}, ${!x:-y},
        // ${!x#pat}, ...; subst.c param_expand). A name followed by a
        // non-operator character (${!bad!}) stays a bad substitution.
        // A nested `${...}` parameter inside the indirect name (eval
        // re-expansion: ${!${1}[@]}) expands first in GNU, so the tail
        // after the balanced group decides validity.
        if let Some(stripped) = expr.strip_prefix("${") {
            if let Some(end) = matching_parameter_brace(stripped) {
                let tail = &expr[end + 3..];
                if tail.is_empty() {
                    return true;
                }
                if tail.starts_with('[') {
                    return match Self::skip_indirect_array_subscript(tail) {
                        Some(after) => tail[after..].is_empty(),
                        None => false,
                    };
                }
                return matches!(
                    tail.chars().next(),
                    Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                );
            }
            return false;
        }
        let name_end = base
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(base.len());
        if name_end > 0 {
            let head = &base[..name_end];
            // GNU param_expand also applies operators to an indirect
            // POSITIONAL reference: ${!9:-$z} / ${!1-$z} look up $9 / $1 and
            // then apply the default operator to the indirect result
            // (probe: ${!9:-$z} with $9 unset expands to $z's value). The
            // previous is_shell_name-only check rejected these as bad
            // substitution.
            if head.bytes().all(|b| b.is_ascii_digit()) {
                let rest = &base[name_end..];
                return matches!(
                    rest.chars().next(),
                    Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                );
            }
            if is_shell_name(head) {
                let mut rest = &base[name_end..];
                // GNU string_extract with SX_VARNAME (subst.c:812-819)
                // skips `[...]` subscripts while scanning the parameter
                // name, so the name ends at the first operator character
                // AFTER a balanced subscript: ${!varname[@]@Q} and
                // ${!varname[@]%b} name the array reference varname[@]
                // with a transform / pattern operator applied to the
                // indirect result. A bracket that never closes stays a
                // bad substitution.
                if rest.starts_with('[') {
                    match Self::skip_indirect_array_subscript(rest) {
                        Some(end) => rest = &rest[end..],
                        None => return false,
                    }
                }
                return matches!(
                    rest.chars().next(),
                    Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                );
            }
        }
        false
    }

    /// True for a `${!name[sub]<op>...}` body: a subscript followed by an
    /// operator tail means GNU re-expands the base variable's value as the
    /// indirect target (indirection), unlike the bare `${!name[sub]}` keys
    /// form.
    fn is_indirect_array_operator_expression(indirect: &str) -> bool {
        let Some(open) = indirect.find('[') else {
            return false;
        };
        if !is_shell_name(&indirect[..open]) {
            return false;
        }
        let rest = &indirect[open..];
        let Some(end) = Self::skip_indirect_array_subscript(rest) else {
            return false;
        };
        matches!(
            rest[end..].chars().next(),
            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '~' | '@' | '*')
        )
    }

    /// Offsets just past the `]` closing the `[...]` subscript at the head
    /// of `expr`, mirroring GNU skipsubscript bracket nesting (subst.c).
    fn skip_indirect_array_subscript(expr: &str) -> Option<usize> {
        let mut depth = 0usize;
        for (index, ch) in expr.char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }
    /// True when the `${...}` body is a malformed subscripted reference:
    /// an empty subscript (`x[]`) or a subscript immediately followed by
    /// another (`a[0][1]`). Only bodies whose pre-bracket head is a shell
    /// name (or the all-digit positional spelling, which GNU
    /// valid_array_reference rejects as a base) participate; other `[`
    /// occurrences belong to operator tails and patterns and keep their own
    /// rules. See the call site for the GNU anchor.
    fn malformed_braced_reference(inner: &str) -> bool {
        let body = inner.strip_prefix('!').unwrap_or(inner);
        let body = body.strip_prefix('#').unwrap_or(body);
        let Some(open) = body.find('[') else {
            return false;
        };
        let head = &body[..open];
        if head.is_empty() {
            return false;
        }
        let head_is_name = is_shell_name(head);
        let head_is_digits = head.bytes().all(|b| b.is_ascii_digit());
        if !head_is_name && !head_is_digits {
            return false;
        }
        // Find the bracket matching the opening one (subscripts nest via
        // `$((x[0]))`-style arithmetic), then inspect the shape.
        let bytes = body.as_bytes();
        let mut depth = 0usize;
        let mut close = None;
        for (index, &byte) in bytes.iter().enumerate().skip(open) {
            if byte == b'[' {
                depth += 1;
            } else if byte == b']' {
                depth -= 1;
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
        }
        let Some(close) = close else {
            // An UNCLOSED subscript bracket (`${x[}`): the body parses
            // (the `${`...`}` pair is what the word level matches,
            // parse.y:3877) and GNU defers the malformed reference to the
            // expansion — `${x[}: bad substitution`, status 1, the command
            // dies and the script continues (rubash#532; WSL 5.3.0 probe:
            // `echo BEFORE; echo ${x[}; echo AFTER` runs BEFORE only, rc 1).
            return true;
        };
        if body[open + 1..close].is_empty() {
            return true;
        }
        body[close + 1..].starts_with('[')
    }

    /// Validates the remainder of a `${#...}` expansion when it does not
    /// start with a shell name: `#` is then the `$#` parameter itself and
    /// the text must be an operator applied to it. Operators with an empty
    /// word (`${#+}`, `${#:}`, `${#/}`) are bad substitution in GNU.
    fn is_length_operator_expression(name: &str) -> bool {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if first == ':' {
            // GNU 5.3 parameter_brace_expand: a `:`-led operator accepts an
            // empty word — `${#:-}`/`${#:+}`/`${#:=}`/`${#:?}` are `$#` under
            // the colon operator (more-exp `recho ${#:-}` -> `0`), unlike
            // the colon-less `${#=}`/`${#+}` which stay bad substitution.
            return !name[1..].is_empty();
        }
        if first == '@' {
            // rubash#2711 — GNU subst.c:8898-8922
            // valid_parameter_transform: the `@` xform operator admits
            // EXACTLY one transform char from the fixed set, so `${#@Q}`
            // is `$#` under the Q transform (probe: `set -- ab cd;
            // echo ${#@Q}` -> `'2'`) while `${#@:}`, `${#@%b}` and
            // `${#@:-2}` all hit bad_substitution — `${#@...}` is NOT
            // the `${#@}` positional-count form followed by an operator,
            // because the `#`-led name scan (subst.c:9931-9941) requires
            // the name to consume the whole body up to `}`.
            return name.len() == 2
                && matches!(
                    name.as_bytes()[1],
                    b'a' | b'A' | b'K' | b'k' | b'E' | b'P' | b'Q' | b'U' | b'u' | b'L'
                );
        }
        matches!(first, '-' | '+' | '=' | '?' | '^' | ',' | '/' | '%' | '#') && name.len() > 1
    }

    /// GNU subst.c:8949 parameter_brace_transform returns
    /// &expand_param_fatal for an invalid `@xform` operator; subst.c:4296
    /// maps that to FORCE_EOF, so a noninteractive shell exits with status
    /// 1 instead of merely abandoning the command list like
    /// &expand_param_error (DISCARD) does. The scan reports this as a
    /// sentinel status that command_prepare translates to ExitCode(1).
    pub(in crate::executor) const FATAL_PARAMETER_EXPANSION_STATUS: i32 = i32::MIN;

    /// rubash#1915: mask a command's recorded process-substitution
    /// spans out of a text the parent-side expansion-error scans are
    /// about to judge. GNU never expands a procsub body in the parent:
    /// the word walk extracts it verbatim (subst.c:1311
    /// extract_process_subst) and process_substitute (subst.c:6362)
    /// hands it to the child shell, whose own parse owns every `$`
    /// inside; the parent only ever sees the resulting /dev/fd word
    /// (subst.c:11366-11385 expand_word_internal). The parser records
    /// each real span with its verbatim target text (on the command
    /// node, and on a redirect target's word metadata), so replacing
    /// exactly those recorded spans — in recorded
    /// order, one occurrence each — removes precisely the child text
    /// and nothing else: look-alike text that is NOT a recorded span
    /// (e.g. a `<(...)`-shaped string inside double quotes, where the
    /// `$` stays a live parent reference) remains fully scanned.
    pub(in crate::executor) fn mask_recorded_process_substitutions<'a>(
        text: &'a str,
        spans: &[crate::parser::ProcessSubstitution],
    ) -> std::borrow::Cow<'a, str> {
        Self::mask_recorded_span_targets(
            text,
            spans
                .iter()
                .map(|substitution| substitution.target.as_str()),
        )
    }

    /// The masking core behind `mask_recorded_process_substitutions`,
    /// over bare span target texts: replace each recorded span — in
    /// recorded order, one occurrence each — with a single space, so
    /// the text a scan judges no longer contains the child body. The
    /// `[[ ]]` nounset scans hold only the recorded targets (paired
    /// with their word in `Executor::conditional_procsub_span_targets`)
    /// and enter here directly.
    pub(in crate::executor) fn mask_recorded_span_targets<'a, 't>(
        text: &'a str,
        targets: impl Iterator<Item = &'t str>,
    ) -> std::borrow::Cow<'a, str> {
        let mut masked: Option<String> = None;
        for target in targets {
            if target.is_empty() {
                continue;
            }
            let current: &str = masked.as_deref().unwrap_or(text);
            if current.contains(target) {
                masked = Some(current.replacen(target, " ", 1));
            }
        }
        masked.map_or(std::borrow::Cow::Borrowed(text), std::borrow::Cow::Owned)
    }

    pub(in crate::executor) fn mask_recorded_process_substitutions_preserving_len<'a>(
        text: &'a str,
        spans: &[crate::parser::ProcessSubstitution],
    ) -> std::borrow::Cow<'a, str> {
        Self::mask_recorded_span_targets_preserving_len(
            text,
            spans
                .iter()
                .map(|substitution| substitution.target.as_str()),
        )
    }

    pub(in crate::executor) fn mask_recorded_span_targets_preserving_len<'a, 't>(
        text: &'a str,
        targets: impl Iterator<Item = &'t str>,
    ) -> std::borrow::Cow<'a, str> {
        let mut masked: Option<String> = None;
        for target in targets {
            if target.is_empty() {
                continue;
            }
            let current: &str = masked.as_deref().unwrap_or(text);
            if let Some(pos) = current.find(target) {
                let mut buf = String::with_capacity(current.len());
                buf.push_str(&current[..pos]);
                for _ in 0..target.len() {
                    buf.push(' ');
                }
                buf.push_str(&current[pos + target.len()..]);
                masked = Some(buf);
            }
        }
        masked.map_or(std::borrow::Cow::Borrowed(text), std::borrow::Cow::Owned)
    }

    pub(in crate::executor) fn parameter_expansion_error(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, String, i32)> {
        // rubash#2595/#2762: one scan call, one simulated walk — fresh
        // simulated bindings and an empty subscript carry.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        // rubash#2558: this pre-scan is a verdict-only pass layered over
        // the real expansion (GNU's single fetch is subst.c:9777
        // parameter_brace_expand). Isolate the deferred subscript writes
        // it queues: roll them back when the scan finds no error, so the
        // real expansion evaluates each subscript exactly once; keep
        // them when it reports one, because the command then aborts and
        // the scan's evaluation is the only one that will ever run.
        let mark = Self::scan_pending_writes_mark();
        let verdict = self.parameter_expansion_error_scanned(cmd);
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    fn parameter_expansion_error_scanned(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, String, i32)> {
        // GNU execute_arith_command owns the whole expansion verdict for an
        // arithmetic command: expand_arith_string (param_expand) reports
        // `<body>: bad substitution` for an unterminated `${` in the body
        // (rubash#533) and expr.c raises nounset itself, so the generic
        // word pre-scan — which models read_token_word's `${` pairing —
        // must not re-judge arithmetic body text where a `$`-`{` is
        // literal (parse.y parse_matched_pair P_ARITH).
        if cmd.arithmetic_command.is_some() {
            return None;
        }
        // rubash#319: GNU expands a command's words left-to-right
        // (subst.c:11229 expand_word_internal drives each word through
        // expand_word_list_internal order), and inside a word every
        // command substitution is forked as the walk reaches it
        // (subst.c:7143 command_substitute). By the time a later unbound
        // parameter raises the nounset fatal, every comsub to its left —
        // across the whole word list — already produced its side effects
        // (child stderr, files, ...): `w=$(echo hi >&2)${nope}` under
        // set -u prints the child's `hi` BEFORE `nope: unbound variable`.
        // The pre-scan cannot interleave, but it honors the order: walk
        // words and assignments left-to-right collecting comsub bodies,
        // and when the unbound hit comes, execute the collected prefix
        // bodies before reporting the fatal.
        let nounset = self.shell_state.env_vars.shell_option_enabled("nounset");
        if nounset {
            let mut prefix_comsubs: Vec<String> = Vec::new();
            let scan = |text: &str, prefix: &mut Vec<String>| {
                let (unbound, bodies) = self.nounset_unbound_parameter_with_comsubs(text);
                prefix.extend(bodies);
                unbound
            };
            for word in &cmd.words {
                let masked =
                    Self::mask_recorded_process_substitutions(word, &cmd.process_substitutions);
                if let Some(name) = scan(&masked, &mut prefix_comsubs) {
                    for body in &prefix_comsubs {
                        self.expand_command_substitution(body);
                    }
                    let (name, message) = self.nounset_unbound_diagnostic(name);
                    return Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS));
                }
            }
            for value in cmd.assignment_values() {
                let masked =
                    Self::mask_recorded_process_substitutions(value, &cmd.process_substitutions);
                if let Some(name) = scan(&masked, &mut prefix_comsubs) {
                    for body in &prefix_comsubs {
                        self.expand_command_substitution(body);
                    }
                    let (name, message) = self.nounset_unbound_diagnostic(name);
                    return Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS));
                }
            }
        }
        // niubash#993 §1: the nounset pass just recorded every `:=`/`=`
        // bind it passed so a later `$name` fragment adjudicated the
        // evolved state; the per-word `${...}` walk below re-records
        // each fragment as it reaches it, so the table must restart
        // empty — otherwise a `:?` earlier in the list would see a
        // later fragment's bind.
        crate::executor::expand_braced_indices::scan_sim_clear();
        // Fast exit: when `set -u` is off and no word or assignment carries
        // both `$` and `{` (necessary for any `${...}` span, even after
        // brace expansion), no word or assignment in this command can trigger
        // a parameter expansion error in this scan.
        let has_dollar_brace = cmd.words.iter().chain(cmd.assignment_values()).any(|text| {
            let bytes = text.as_bytes();
            bytes.contains(&b'$') && bytes.contains(&b'{')
        }) || cmd
            .word_metadata
            .iter()
            .map(|m| m.raw.as_str())
            .chain(cmd.assignment_raws.iter().map(String::as_str))
            .any(|raw| {
                let bytes = raw.as_bytes();
                bytes.contains(&b'$') && bytes.contains(&b'{')
            });
        if !nounset && (!has_dollar_brace || self.command_braces_cannot_fail(cmd)) {
            return None;
        }
        // Checked for the command as a whole: a bind recorded by one word
        // can change the verdict of a later one.
        if !nounset
            && cmd.process_substitutions.is_empty()
            && cmd
                .words
                .iter()
                .chain(cmd.assignment_values())
                .chain(cmd.word_metadata.iter().map(|m| &m.raw))
                .chain(cmd.assignment_raws.iter())
                .all(|text| scan_clean::scan_cannot_report(text))
        {
            return None;
        }
        // rubash#4323: the fragment walk's per-body arithmetic
        // verdict exists only to record simulated binds for later
        // judgments of this same scan — `${...}` fragment verdicts,
        // or (under `set -u`) later words' nounset adjudication.
        // When neither can occur, the verdict's clone + evaluate +
        // diff is discarded work on every command that merely
        // contains a `$((...))`; skip it for the whole command.
        let walk_records_arith_writes = self.shell_state.env_vars.shell_option_enabled("nounset")
            || cmd
                .words
                .iter()
                .chain(cmd.assignment_values())
                .any(|text| text.contains("${"));
        let mut seen_comsub = false;
        for (index, word) in cmd.words.iter().enumerate() {
            let raw = cmd
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str())
                .filter(|raw| !raw.is_empty());
            let masked =
                Self::mask_recorded_process_substitutions(word, &cmd.process_substitutions);
            // rubash#4068: a comsub to the left of — or inside — this
            // word means the scan must not adjudicate a pure bad
            // substitution here: GNU's left-to-right expansion runs the
            // comsub first and reports the bad fragment itself, so the
            // verdict defers to the real expansion.
            let has_comsub = masked.contains("$(")
                || masked.contains('`')
                || word_contains_current_shell_command_substitution(&masked);
            if cmd.process_substitutions.is_empty()
                && !word.starts_with(STORAGE_WORD_PREFIX)
                && raw.is_some_and(|raw_text| raw_text.contains('{'))
                && self.is_brace_expand_enabled()
            {
                if let Some(raw_text) = raw {
                    let braced = crate::expand::braces::expand_braces_tagged(raw_text);
                    if braced.len() > 1 {
                        for product in &braced {
                            let cooked = crate::lexer::quotes::remove_shell_quotes_with_posix(
                                &product.text,
                                self.posix_mode_enabled(),
                            );
                            let (error, deferred) = self
                                .parameter_expansion_error_in_word_with_raw_and_defer(
                                    &cooked,
                                    Some(&product.text),
                                    seen_comsub || has_comsub,
                                );
                            if deferred {
                                return None;
                            }
                            if let Some(error) = error {
                                return Some(error);
                            }
                        }
                        if has_comsub {
                            seen_comsub = true;
                        }
                        continue;
                    }
                }
            }
            let masked_raw = raw.map(|raw_text| {
                Self::mask_recorded_process_substitutions_preserving_len(
                    raw_text,
                    &cmd.process_substitutions,
                )
            });
            let raw_ctx = match (raw, masked_raw.as_deref()) {
                (Some(display_raw), Some(scan_raw)) => Some(ScanRawContext {
                    display_raw,
                    scan_raw,
                    outer_double_quoted: false,
                }),
                _ => None,
            };
            // rubash#4519: check the quote-preserving raw text when available
            // and avoid materializing the full Cartesian product just to test
            // whether any brace group expands.
            let brace_scan = masked_raw.as_deref().unwrap_or(&masked);
            let has_braces = self.is_brace_expand_enabled()
                && brace_scan.contains('{')
                && crate::expand::braces::has_brace_expansion(brace_scan);
            let (error, deferred) = self
                .parameter_expansion_error_in_word_context_with_raw_and_defer(
                    &masked,
                    true,
                    raw_ctx,
                    seen_comsub || has_comsub || has_braces,
                    true,
                    walk_records_arith_writes,
                );
            if deferred {
                return None;
            }
            if let Some(error) = error {
                return Some(error);
            }
            if has_comsub {
                seen_comsub = true;
            }
        }
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        for (index, value) in cmd.assignment_values().enumerate() {
            let raw = raws_aligned
                .then(|| cmd.assignment_raws[index].as_str())
                .filter(|raw| !raw.is_empty());
            let masked =
                Self::mask_recorded_process_substitutions(value, &cmd.process_substitutions);
            let has_comsub = masked.contains("$(")
                || masked.contains('`')
                || word_contains_current_shell_command_substitution(&masked);
            let masked_raw = raw.map(|raw_text| {
                Self::mask_recorded_process_substitutions_preserving_len(
                    raw_text,
                    &cmd.process_substitutions,
                )
            });
            let raw_ctx = match (raw, masked_raw.as_deref()) {
                (Some(display_raw), Some(scan_raw)) => Some(ScanRawContext {
                    display_raw,
                    scan_raw,
                    outer_double_quoted: false,
                }),
                _ => None,
            };
            let (error, deferred) = self
                .parameter_expansion_error_in_word_context_with_raw_and_defer(
                    &masked,
                    true,
                    raw_ctx,
                    seen_comsub || has_comsub,
                    true,
                    walk_records_arith_writes,
                );
            if deferred {
                return None;
            }
            if let Some(error) = error {
                return Some(error);
            }
            if has_comsub {
                seen_comsub = true;
            }
        }

        None
    }

    /// Side-effect-free detection twin of `parameter_expansion_error` plus
    /// the heredoc/here-string gate (`parameter_heredoc_expansion_error`):
    /// true when executing this command through the full simple-command
    /// path would report a word-expansion error. The reporting entry point
    /// cannot be probed speculatively — its nounset arm executes the
    /// collected comsub prefix bodies for their side effects — so the
    /// concurrent-pipeline admission (pipeline_exec.rs) asks this pure
    /// question instead and declines to the sequential stage executor,
    /// whose own gates then report the error exactly once (rubash#1130:
    /// a pipeline element's here-string skipped the nounset check on both
    /// the concurrent path and, for the heredoc family, the stage path).
    pub(in crate::executor) fn parameter_expansion_error_pending(&self, cmd: &CommandNode) -> bool {
        // rubash#2595: the admission predicate is side-effect-free, so
        // its scan runs in pure mode — an undecidable `:?` span counts
        // as pending (decline the fast path) instead of being evaluated.
        let _pure = crate::executor::expand_braced_indices::ScanPureGuard::new();
        // niubash#993 §1: the nounset walks below now record `:=`/`=`
        // binds as they pass them — start from a fresh table so a
        // previous scan's records never adjudicate this command.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        if cmd.arithmetic_command.is_some() {
            return false;
        }
        if self.parameter_heredoc_expansion_error(cmd).is_some() {
            return true;
        }
        if self.shell_state.env_vars.shell_option_enabled("nounset") {
            for text in cmd.words.iter().chain(cmd.assignment_values()) {
                let masked =
                    Self::mask_recorded_process_substitutions(text, &cmd.process_substitutions);
                let (unbound, _bodies) = self.nounset_unbound_parameter_with_comsubs(&masked);
                if unbound.is_some() {
                    return true;
                }
            }
        }
        cmd.words.iter().chain(cmd.assignment_values()).any(|word| {
            let masked =
                Self::mask_recorded_process_substitutions(word, &cmd.process_substitutions);
            self.parameter_expansion_error_in_word_isolated(&masked)
                .is_some()
        })
    }

    /// rubash#1540: side-effect-free prediction of the two DISCARD
    /// classes the textual pre-scan above cannot see — an arithmetic
    /// expansion error (the scan never evaluates `$(( ))`) and a
    /// failglob failure (pathname expansion depends on the live
    /// directory). Used only as concurrent-pipeline admission, beside
    /// `parameter_expansion_error_pending`: GNU forks every pipeline
    /// element and expands its words exactly once inside the child
    /// (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
    /// -> subst.c:11229 expand_word_internal), so a member predicted
    /// to fail must decline the fast path BEFORE any speculative
    /// expansion prints — the sequential stage executor then reports
    /// the error exactly once, with the element's own status. A false
    /// hit only costs the fast path; the sequential path is always
    /// semantically complete.
    pub(in crate::executor) fn pipeline_member_arith_failglob_risk(
        &self,
        cmd: &CommandNode,
    ) -> bool {
        if cmd.arithmetic_command.is_some() {
            return false;
        }
        // Evaluate each command-substitution-free `$((...))` body
        // against the current environment on the evaluator's scratch
        // clone (its writes are dropped): the same verdict the real
        // expansion would reach for state-independent bodies
        // (division by zero, bad literals, syntax errors). Bodies
        // containing `$(`/backticks are skipped — GNU runs the
        // substitution as the expansion walk reaches it (subst.c:7143
        // command_substitute), which a pure probe must not do; the
        // stage-spec latch net in pipeline_exec covers those instead.
        let mut texts: Vec<&str> = cmd.words.iter().map(String::as_str).collect();
        texts.extend(cmd.assignment_values().map(String::as_str));
        for text in texts {
            for body in speculative_arithmetic_bodies(text) {
                // Probe mirrors the arithsub evalexp window: NULL
                // this_command_name (rubash#3295).
                let (value, _writes, _category) = {
                    let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                    crate::executor::arithmetic::eval_conditional_arith_value_categorized_with_writes(
                        &body,
                        &self.shell_state.env_vars,
                    )
                };
                if value.is_none() {
                    return true;
                }
            }
        }
        if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "failglob") {
            for (index, word) in cmd.words.iter().enumerate() {
                let text = cmd
                    .word_metadata
                    .get(index)
                    .map(|metadata| metadata.raw.as_str())
                    .unwrap_or(word.as_str());
                if word_has_unquoted_glob_meta(text) {
                    return true;
                }
            }
        }
        false
    }

    pub(in crate::executor) fn parameter_expansion_error_in_heredoc_body(
        &self,
        body: &str,
    ) -> Option<(String, String, i32)> {
        // rubash#2595/#2762: one scan call, one simulated walk.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        // rubash#2558: same deferred-write isolation as
        // `parameter_expansion_error` — a no-error heredoc pre-scan must
        // not leave its subscript evaluations queued for a second
        // application when the body really expands.
        let mark = Self::scan_pending_writes_mark();
        let verdict = self.parameter_expansion_error_in_heredoc_body_scanned(body);
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    fn parameter_expansion_error_in_heredoc_body_scanned(
        &self,
        body: &str,
    ) -> Option<(String, String, i32)> {
        if body.starts_with(crate::lexer::QUOTED_HEREDOC_MARKER) {
            return None;
        }
        let body = strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(body));
        // Heredoc bodies are raw text: quote characters are literal data
        // (redir.c heredoc expansion has no quote removal), so the scan must
        // keep treating every `${` as an expansion start.
        //
        // But the scan must run on the SAME escape-processed text the real
        // expansion walker sees (rubash#2486). GNU consumes `\x` atomically
        // in expand_word_internal's backslash branch (subst.c:11614-11661):
        // under Q_HERE_DOCUMENT (redir.c:374 heredoc_expand) the escape set is
        // CBSHDOC = `\ ` $ (syntax.h:27 slashify_in_here_document,
        // syntax.h:59; tflag selection subst.c:11628-11629), and the escaped
        // `$`/`` ` `` become CTLESC-protected data (subst.c:11659-11661
        // final else) — parameter expansion, and with it the nounset verdict,
        // is never entered for them. Scanning the RAW body let `\$PREFIX`
        // reach the nounset check as `$PREFIX` and report it unbound.
        // prepare_unquoted_heredoc_expansion is the one owner of that class:
        // `\$`→DATA_DOLLAR, `\``→DATA_BACKTICK, `\\`→DATA_BACKSLASH, so an
        // odd backslash run before `$`/`` ` `` can never open an expansion
        // here, while `\\$name` (collapsed `\` + real `$name`) still does.
        let prepared = super::command_input_scope::prepare_unquoted_heredoc_expansion(body);
        self.parameter_expansion_error_in_word_context(&prepared, false)
    }

    pub(in crate::executor) fn parameter_expansion_error_in_word_with_raw(
        &self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<(String, String, i32)> {
        let raw_ctx = raw.map(|raw_text| ScanRawContext {
            display_raw: raw_text,
            scan_raw: raw_text,
            outer_double_quoted: false,
        });
        self.parameter_expansion_error_in_word_context_with_raw(word, true, raw_ctx)
    }

    /// rubash#4068 defer twin of
    /// `parameter_expansion_error_in_word_with_raw` for the pre-scan's
    /// brace-product path.
    fn parameter_expansion_error_in_word_with_raw_and_defer(
        &self,
        word: &str,
        raw: Option<&str>,
        defer_bad_subst: bool,
    ) -> (Option<(String, String, i32)>, bool) {
        let raw_ctx = raw.map(|raw_text| ScanRawContext {
            display_raw: raw_text,
            scan_raw: raw_text,
            outer_double_quoted: false,
        });
        self.parameter_expansion_error_in_word_context_with_raw_and_defer(
            word,
            true,
            raw_ctx,
            defer_bad_subst,
            true,
            true,
        )
    }

    /// Top-level word-scan entry with the rubash#2558 deferred-write
    /// isolation of `parameter_expansion_error`: for callers that scan
    /// one word outside the simple-command pre-scan (here-strings,
    /// [[ ]] terms, for/select lists, the case subject, speculative
    /// admission probes). Recursive scan calls (nested operator words,
    /// `:?` message words) must keep using
    /// `parameter_expansion_error_in_word` directly — they run inside
    /// an outer scan window whose sequencing they share.
    pub(in crate::executor) fn parameter_expansion_error_in_word_isolated(
        &self,
        word: &str,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_isolated_with_raw(word, None)
    }

    pub(in crate::executor) fn parameter_expansion_error_in_word_isolated_with_raw(
        &self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<(String, String, i32)> {
        // rubash#2595/#2762: one scan call, one simulated walk.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        // Posix mode keeps the scan here: it is what makes a readonly
        // assignment inside `${x:$((..))}` fatal in `case` and `[[`.
        if !self.shell_state.env_vars.shell_option_enabled("nounset")
            && !self.posix_mode_enabled()
            && scan_clean::scan_cannot_report(word)
            && raw.is_none_or(scan_clean::scan_cannot_report)
        {
            return None;
        }
        let mark = Self::scan_pending_writes_mark();
        let verdict = self.parameter_expansion_error_in_word_with_raw(word, raw);
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    /// Redirect-word companion to `parameter_expansion_error_in_word_isolated_with_raw`:
    /// `reject_invalid_redirects` already ran the masked `nounset` check
    /// (with recorded process-substitution and single-quoted spans masked),
    /// so skip the unmasked `nounset` arm here while keeping `:?`, bad
    /// substitution, and bad array subscript checks.
    pub(in crate::executor) fn parameter_expansion_error_in_redirect_word_with_raw(
        &self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<(String, String, i32)> {
        crate::executor::expand_braced_indices::scan_ctx_begin();
        let mark = Self::scan_pending_writes_mark();
        let raw_ctx = raw.map(|raw_text| ScanRawContext {
            display_raw: raw_text,
            scan_raw: raw_text,
            outer_double_quoted: false,
        });
        let verdict = self
            .parameter_expansion_error_in_word_context_with_raw_and_defer(
                word, true, raw_ctx, false, false, true,
            )
            .0;
        if verdict.is_none() {
            Self::scan_pending_writes_rollback(mark);
        }
        verdict
    }

    /// Report a word-expansion error found outside the simple-command
    /// pre-scan (for-list words, the case subject, [[ ]] operands —
    /// rubash#1130) and raise its GNU consequence, mirroring the
    /// simple-command handling in command_prepare: the diagnostic goes
    /// to fd 2 as currently bound; the FATAL class (nounset unbound,
    /// `${x?}`, bad @xform) is FORCE_EOF — ExitCode(expansion_fatal_status)
    /// noninteractively, a status-1 DISCARD in an interactive reader;
    /// lesser classes abandon the current command list with their status.
    pub(in crate::executor) fn raise_word_expansion_error(
        &mut self,
        (name, message, status): (String, String, i32),
    ) -> Result<(), ExecuteError> {
        let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
        self.write_diagnostic_fd2(line.as_bytes());
        if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
            if self.expansion_error_is_interactive_discard() {
                self.note_unit_expansion_error_discard();
                self.exit_code = 1;
                // rubash#439: expansion error, not a failed command.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            let code = self.expansion_fatal_status();
            self.exit_code = code;
            return Err(ExecuteError::ExitCode(code));
        }
        self.exit_code = status;
        self.command_expansion_failed.set(true);
        // Every lesser class abandons the current command list with its
        // status (the ExpansionFailure vehicle) — status 1 (substring /
        // bad substitution) and status 2 (the rubash#1597 bad array
        // subscript, EX_BADUSAGE) alike. ExitCode is reserved for the
        // FATAL class above; routing a lesser class through it aborted
        // the whole script from compound positions (for / case).
        Err(ExecuteError::ExpansionFailure(status))
    }

    /// The single owner of the fatal-expansion exit status (FORCE_EOF
    /// class: `${var?msg}` / nounset word errors, nounset and posix-fatal
    /// arithmetic). GNU chain: subst.c:10168/11027 (nounset),
    /// subst.c:8158 (`:?`), expr.c:1190 (`(( ))` nounset), subst.c:4295-4296
    /// and subst.c:8221 all `set_exit_status(EXECUTION_FAILURE)` = 1 and
    /// `jump_to_top_level(FORCE_EOF)`. The 127 remap exists ONLY at the
    /// `-c` top-level catch, shell.c:1471 run_one_command
    /// (`case FORCE_EOF: return last_command_exit_value = 127`); in script
    /// mode eval.c:98-107 reader_loop ends input and exits with
    /// last_command_exit_value (1). With errexit on the fatal never reaches
    /// that catch: error.c:169-187 report_error's `exit_immediately_on_error`
    /// branch EXITPROG-jumps with 1 — see the arm below.
    ///
    /// Every forked child that re-arms `top_level` contains the jump and
    /// exits with last_command_exit_value — 1 — instead: the `( ... )`
    /// subshell child (execute_cmd.c:1811 execute_in_subshell: any jump
    /// → `return_code = last_command_exit_value ?: EXECUTION_FAILURE`,
    /// niubash#163: `bash -c '( set -u; echo $U )'` exits 1) and the
    /// `$( )`/backtick comsub child (subst.c:7393-7404, rubash#154:
    /// `bash -c 'v=$(echo ${x:?})'` exits 1). In rubash those boundaries
    /// are `subshell_depth > 0` (compound_exec.rs/ast_exec.rs/
    /// external_finish.rs/comsub fork copies) plus the
    /// `__RUBASH_COMSUB_BODY` fast-path comsub marker. The nofork funsub
    /// `${ ...; }` runs in the parent and keeps the 127 mapping (GNU
    /// subst.c:7057 exp_jump_to_top_level out of the in-parent body).
    pub(in crate::executor) fn expansion_fatal_status(&self) -> i32 {
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_COMSUB_BODY")
            || self.shell_state.subshell_depth.get() > 0
        {
            1
        } else if self.shell_state.env_vars.contains_key("__RUBASH_IS_C") {
            // GNU error.c:169-187 report_error: when `set -e' is in effect
            // (exit_immediately_on_error / flags.c:263) the error report
            // itself calls exit_shell(last_command_exit_value), which
            // EXITPROG-jumps out with EXECUTION_FAILURE (1) and never
            // reaches shell.c:1471 run_one_command's FORCE_EOF remap to 127.
            // So `bash -eu -c 'echo $UNDEF'` exits 1 while `bash -u -c` (no
            // -e) still exits 127; the `-c` 127 mapping holds only with
            // errexit off. The option value at the error site is what GNU
            // reads — an `if`/`||` context does not clear it (empirical GNU
            // 5.3.0: `bash -eu -c 'false || echo $UNDEF'` exits 1).
            if self.errexit_enabled() {
                1
            } else {
                127
            }
        } else {
            1
        }
    }

    /// True when this executor's top frame is a command-substitution body
    /// reader — GNU runs the body through parse_and_execute inside the
    /// forked child (subst.c:7413 command_substitute), whose DISCARD catch
    /// (builtins/evalstring.c:423-426) forces
    /// `last_result = last_command_exit_value = EXECUTION_FAILURE` and, in
    /// a subshell environment, stops the body outright. A DISCARD-class
    /// abandonment raised anywhere in the child's clone tree (eval/source
    /// frames, function bodies, `( )` regions, pipeline elements) therefore
    /// surfaces as status 1 at the substitution boundary, never as the
    /// pre-set EX_BADUSAGE 2 a script-level reader_loop catch preserves
    /// (eval.c:111-118) — rubash#1541/#1542. The marker lives only in the
    /// comsub child's cloned env (command_substitution.rs inserts
    /// `__RUBASH_COMSUB_BODY`), so the main executor and `( )`-only
    /// subshells (execute_in_subshell keeps the pre-set status,
    /// execute_cmd.c:1821-1825) never fold.
    pub(in crate::executor) fn discard_fold_frame(&self) -> bool {
        self.shell_state
            .env_vars
            .contains_key("__RUBASH_COMSUB_BODY")
    }

    /// rubash#1563: GNU's dynamic `exit_immediately_on_error`
    /// (execute_cmd.c:5011-5016 sets it 0 for a framed eval/source body,
    /// :5110 restores it at builtin completion) — the errexit option as
    /// gated by an active CMD_IGNORE_RETURN frame. Distinct from
    /// errexit_enabled(), the raw option: exempt positions do not clear
    /// the dynamic flag, but the eval/source frame does, and a `set -e`
    /// executed inside the frame updates the option without re-arming
    /// the print-time exit (flags.c:262 change_flag consults
    /// builtin_ignoring_errexit). Diagnostic print sites that GNU routes
    /// through error.c report_error's exit check must read this, not the
    /// option.
    pub(in crate::executor) fn exit_immediately_on_error(&self) -> bool {
        self.errexit_enabled() && self.errexit_ignore_frame == 0
    }

    /// rubash#1563: true when a DISCARD raised now would land on a
    /// parse_and_execute catch — an eval/source body whose frame was
    /// entered at the CURRENT subshell_depth. A `( )` region entered
    /// since the frame bumps subshell_depth and installs
    /// execute_in_subshell's preserving catch, so the depths differ and
    /// the fold must not fire (execute_cmd.c:1821-1825).
    pub(in crate::executor) fn in_parse_and_execute_frame(&self) -> bool {
        self.parse_and_execute_frames.last() == Some(&self.shell_state.subshell_depth.get())
    }

    /// rubash#2960: GNU eval.c:206-207 — reader_loop takes EOF right
    /// after a command completes when `just_one_command` stands
    /// (flags.c:184, the `onecmd` option: `set -t`, `set -o onecmd`,
    /// or the `-t` invocation flag). The check belongs to the
    /// PRINCIPAL reader only (script file, stdin, host submissions):
    /// a parse_and_execute body — the `-c` string (shell.c
    /// run_one_command), an eval string, a sourced file — never
    /// takes it, and neither does a command-string run. Drivers
    /// consult this after each completed read unit; the unit that
    /// set the flag has already completed by then, and a flag a
    /// sourced/evaluated unit set is live state, so the caller's
    /// next consultation stops the caller — both halves measured
    /// against GNU bash 5.3.20.
    pub fn onecmd_reader_stop(&self) -> bool {
        !self.command_string_mode()
            && !self.in_parse_and_execute_frame()
            && self.shell_state.env_vars.shell_option_enabled("onecmd")
    }

    /// rubash#1563: true when this executor is executing a subshell
    /// environment's body — a `( )` region or command-substitution body
    /// on this executor, or a fork copy (pipeline stage, process
    /// substitution, substitution child), whose constructor bumps
    /// subshell_depth. GNU's parse_and_execute DISCARD arm checks the
    /// same condition (`subshell_environment`, evalstring.c:427-450):
    /// there the folded DISCARD re-jumps to the enclosing catch instead
    /// of returning from parse_and_execute.
    pub(in crate::executor) fn in_subshell_environment(&self) -> bool {
        self.shell_state.subshell_depth.get() > 0
            || self.shell_state.in_command_substitution.get()
            || self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_COMSUB_BODY")
    }

    /// rubash#1563: enter a parse_and_execute body (an eval string, a
    /// sourced file, or the -c string — shell.c run_one_command runs
    /// it through parse_and_execute too). Pushes the frame — GNU
    /// evalstring.c parse_and_execute, reached from eval_builtin and
    /// from evalfile.c source_file — and, when the invoking builtin was
    /// itself dispatched under CMD_IGNORE_RETURN (rubash's
    /// suppress_errexit raised at entry) outside a subshell environment,
    /// raises the errexit ignore frame for the body's duration
    /// (execute_cmd.c:5004-5016: the frame applies only when
    /// `subshell == 0` and the builtin is eval/source under
    /// CMD_IGNORE_RETURN / CMD_COMMAND_BUILTIN). Returns the saved
    /// counters for exit_parse_and_execute_frame; every exit path of the
    /// body must restore them.
    pub fn enter_parse_and_execute_frame(&mut self) -> (usize, usize) {
        let saved = (
            self.parse_and_execute_frames.len(),
            self.errexit_ignore_frame,
        );
        self.parse_and_execute_frames
            .push(self.shell_state.subshell_depth.get());
        if self.suppress_errexit > 0 && !self.in_subshell_environment() {
            self.errexit_ignore_frame += 1;
        }
        saved
    }

    pub fn exit_parse_and_execute_frame(&mut self, saved: (usize, usize)) {
        self.parse_and_execute_frames.truncate(saved.0);
        self.errexit_ignore_frame = saved.1;
    }

    /// rubash#1542: the FINAL status a failed `${var:=word}`/`${var=word}`
    /// assignment produces in the current frame, given the class's
    /// pre-set status (`class_status`: EX_BADUSAGE 2 for a readonly
    /// bind, subst.c parameter_brace_expand_rhs; EXECUTION_FAILURE 1
    /// for a special/positional target, subst.c:10402-10404) and `$?`
    /// from before the expansion (`prev_status`). GNU prints the
    /// diagnostic through error.c report_error — from inside
    /// bind_variable for the readonly class (variables.c err_readonly),
    /// immediately after set_exit_status(1) for the special class — and
    /// report_error exit_shells on the spot when
    /// exit_immediately_on_error is live, with the status current at
    /// print time: the pre-bind `$?` (0 remapped to EXECUTION_FAILURE)
    /// for readonly, 1 for special. The flag is the DYNAMIC
    /// exit_immediately_on_error: errexit-exempt positions do not clear
    /// it, so they die too, but the eval/source CMD_IGNORE_RETURN frame
    /// does (execute_cmd.c:5004-5016, rubash#1563). Without the
    /// print-time exit the DISCARD proceeds with the pre-set status,
    /// folded to EXECUTION_FAILURE at a parse_and_execute catch — a
    /// command-substitution body (discard_fold_frame) or an eval/source
    /// body (in_parse_and_execute_frame).
    pub(in crate::executor) fn param_assign_discard_status(
        &self,
        class_status: i32,
        prev_status: i32,
    ) -> i32 {
        if self.exit_immediately_on_error() {
            if class_status == 1 || prev_status == 0 {
                1
            } else {
                prev_status
            }
        } else if self.discard_fold_frame() || self.in_parse_and_execute_frame() {
            1
        } else {
            class_status
        }
    }

    /// GNU's `interactive_shell` at the word-expansion error sites — the
    /// branch that decides expand_*_error (DISCARD) vs expand_*_fatal
    /// (FORCE_EOF):
    /// - subst.c:10416-10418 parameter_brace_expand `?` arm:
    ///   `return (interactive_shell ? &expand_wdesc_error :
    ///   &expand_wdesc_fatal)`;
    /// - subst.c:11032-11034 unbound_variable label (set -u nounset):
    ///   `return ((unbound_vars_is_error && interactive_shell == 0) ?
    ///   &expand_wdesc_fatal : &expand_wdesc_error)`;
    /// - subst.c:8949 parameter_brace_transform (`@xform`):
    ///   `return (interactive_shell ? &expand_param_error :
    ///   &expand_param_fatal)`;
    /// - expr.c:1208-1216 expr_streval (arithmetic unbound under set -u):
    ///   `if (interactive_shell) { ...; jump_to_top_level (DISCARD); } else
    ///   jump_to_top_level (FORCE_EOF)`.
    ///
    /// DISCARD keeps the interactive session alive: the current command is
    /// abandoned with status 1 and reader_loop reads the next line
    /// (eval.c:111-128). Every non-reader context counts as
    /// non-interactive at these sites: `-c` runs with interactive_shell 0
    /// even under `-i` (shell.c init_noninteractive; WSL 5.3.0 probe:
    /// `bash -i -c 'echo ${X?}'` exits 127 without running the tail), and
    /// a `( )`/`$( )` child has interactive_shell 0, so the fatal stays
    /// contained (expansion_fatal_status). `bash -i script` is
    /// init_interactive_script (shell.c:1870, interactive_shell = 1), so
    /// the DISCARD applies there (WSL probe: `bash -i xq.sh` prints the
    /// error and still runs the next line).
    pub(in crate::executor) fn expansion_error_is_interactive_discard(&self) -> bool {
        self.invocation_interactive()
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_IS_C")
                .map(String::as_str)
                != Some("1")
            && !self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_COMSUB_BODY")
            && self.shell_state.subshell_depth.get() == 0
    }

    /// The session half of the interactive-discard rule, WITHOUT the
    /// frame conditions: this executor is serving a reader (an
    /// interactive shell or a `bash -i` script — a `-c` unit is not a
    /// reader session even under `-i`). Foreground-wait SIGINT
    /// protection and the rubash#1639 line discard key on this alone:
    /// GNU protects every wait_for of the session and throws from the
    /// wait that owned the process's foreground job, and in the flat
    /// model a subshell frame's wait IS that wait (the frame is the
    /// job), so no depth/comsub condition applies there the way it
    /// does to expansion-error fatality.
    pub(in crate::executor) fn interactive_reader_session(&self) -> bool {
        self.invocation_interactive()
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_IS_C")
                .map(String::as_str)
                != Some("1")
    }
}

/// The body of the `$((...))` whose first `(` sits at `chars[open]`
/// (`chars[open + 1]` is the second), and the index just past its
/// closing `))`. Parentheses balance across the whole span (nested
/// groups and `$(...)` bodies included, `\x` escapes skipped); a span
/// that does not close with `))` (or never closes) yields None and the
/// caller keeps its plain text walk.
fn arith_expansion_body_at(chars: &[char], open: usize) -> Option<(String, usize)> {
    let mut depth = 0usize;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    if index < open + 3 || chars[index - 1] != ')' {
                        return None;
                    }
                    return Some((chars[open + 2..index - 1].iter().collect(), index + 1));
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// The `:?`/`?` diagnostic names the parameter as the lexer stored it
/// (subst.c:8216 parameter_brace_expand_error prints `name`, the text
/// parameter_brace_expand cut from the word). A `$(...)` inside that text
/// (a subscript) was replaced at read time by its print_comsub
/// serialization (parse.y:4451 parse_comsub -> parse.y:4632
/// print_comsub), so `${a[$(cmd >&2)]:?e}` reports `a[$(cmd 1>&2)]: e`
/// (rubash#3404). `parser_word` is the scan's `quote_aware` context: a
/// here-document body (the `false` context) is expanded at run time
/// without ever passing parse_comsub (redir.c:348 heredoc_expand ->
/// expand_string), so GNU reports its text raw (`q[$(cmd >&2)]: e`).
fn parameter_error_display_name(name: &str, parser_word: bool) -> String {
    if parser_word {
        super::print_comsub::canonicalize_comsub_spans(name)
    } else {
        name.to_string()
    }
}

#[derive(Clone, Copy)]
struct ScanRawContext<'a> {
    display_raw: &'a str,
    scan_raw: &'a str,
    outer_double_quoted: bool,
}

fn advance_scan_double_quote_state(text: &str, mut in_double: bool) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            0x11 => index += 2,
            0x13 | 0x14 | 0x17 | 0x18 | 0x1a | 0x1f => index += 1,
            b'\'' if !in_double => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\'' {
                    index += 1;
                }
                index += 1;
            }
            b'$' if bytes.get(index + 1) == Some(&b'\'') && !in_double => {
                index += 2;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                index += 2;
                let mut depth = 1usize;
                let mut single = false;
                let mut double = false;
                while index < bytes.len() {
                    let current = bytes[index];
                    if current == b'\\' && !single {
                        index += 2;
                        continue;
                    }
                    match current {
                        b'\'' if !double => single = !single,
                        b'"' if !single => double = !double,
                        b'(' if !single && !double => depth += 1,
                        b')' if !single && !double => {
                            depth -= 1;
                            if depth == 0 {
                                index += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
            b'`' => {
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'`' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'"' => {
                in_double = !in_double;
                index += 1;
            }
            _ => index += 1,
        }
    }
    in_double
}
