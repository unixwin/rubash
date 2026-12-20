use super::*;
use crate::executor::arrays::array_values;
use crate::executor::assignment_helpers::assoc_entries;
use crate::executor::expand_braced_ops::split_once_outside_subscript_str;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use crate::executor::parameter_core::word_contains_current_shell_command_substitution;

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
        if !nounset && !has_dollar_brace {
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

    /// `quote_aware` mirrors GNU word expansion (subst.c): quotes in a word
    /// delimit data, so `${` inside `'...'`, a $'...' string, a backtick
    /// body or a $(...) body is not an expansion start of THIS word
    /// (quote.tests:117 `echo \`echo '${'\```). Heredoc bodies keep the raw
    /// scan because quotes are literal there.
    /// The nested-error verdict for the operator word of one `${...}`
    /// span: GNU expands that word exactly when the operator selects it
    /// (`-`/`=` when the parameter is unset, `:-`/`:=` when unset or
    /// null, `+` when set, `:+` when set and non-null —
    /// subst.c parameter_brace_expand / parameter_brace_expand_rhs), so
    /// only then can an error inside the word fire. The `?`/`:?` message
    /// word is NOT handled here: it is expanded by
    /// parameter_brace_expand_error under its own rule, at the `:?`
    /// check above. The operator is identified by the first split whose
    /// left side is a valid parameter reference, which keeps
    /// operator-shaped text inside a message or pattern from being
    /// mistaken for the span's own operator (rubash#2343).
    fn nested_operator_word_error(
        &self,
        inner: &str,
        raw_inner_info: Option<(&str, bool)>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        for op in [":=", ":-", ":+", "=", "-", "+"] {
            let Some((var_name, word)) = split_once_outside_subscript_str(inner, op) else {
                continue;
            };
            if !is_parameter_error_name(var_name) {
                continue;
            }
            // rubash#2527: the verdict must not come from an evaluating
            // fetch — the real expansion fetches the parameter itself,
            // and GNU fetches exactly once (subst.c:9777
            // parameter_brace_expand → one array_value_internal). A
            // subscript the probe cannot settle without evaluating is
            // left to that single real fetch. rubash#2762: the probe is
            // simulation-aware, so a `:=` fragment earlier in the same
            // walk already counts for the word-selection test.
            let Some(value) = self.scan_operator_value(var_name) else {
                continue;
            };
            let word_evaluated = match op {
                ":=" | ":-" => value.as_deref().map(str::is_empty).unwrap_or(true),
                "=" | "-" => value.is_none(),
                ":+" => value.as_deref().is_some_and(|value| !value.is_empty()),
                _ => value.is_some(),
            };
            if !word_evaluated {
                return None;
            }
            // rubash#3543: propagate the enclosing scan's quote context —
            // a here-document body's operator word is runtime text whose
            // `$(` spans GNU cites raw, exactly like the outer body.
            // rubash#4029: when the enclosing word's raw text is known,
            // the nested word's raw tail names the citation instead.
            let raw_tail = raw_inner_info.and_then(|(raw_body, in_double)| {
                split_once_outside_subscript_str(raw_body, op).map(|(_, tail)| (tail, in_double))
            });
            return self.scan_nested_raw_word(word, raw_tail, quote_aware);
        }
        // rubash#2701 — `${var/pat/repl}`: GNU expands the replacement
        // word (parameter_brace_patsub -> expand_string on the repl text,
        // subst.c:9408+ skip_to_delim split) whenever the variable is SET
        // — even when the value is empty or the pattern never matches
        // (WSL 5.3.20 probe: `v=""; ${v/b/${u:?m}}` still reports
        // `u: m`). A nested `:?` inside it is fatal exactly like the
        // `-`/`+`/`=` operator words above.
        if let Some((var_name, tail)) = split_once_outside_subscript_str(inner, "/") {
            if is_parameter_error_name(var_name) {
                let tail = tail.strip_prefix('/').unwrap_or(tail);
                let tail = tail.strip_prefix(['#', '%']).unwrap_or(tail);
                if let Some((_, replacement)) = split_parameter_separator(tail) {
                    if !replacement.is_empty()
                        && self
                            .scan_operator_value(var_name)
                            .is_some_and(|value| value.is_some())
                    {
                        let raw_repl = raw_inner_info.and_then(|(raw_body, in_double)| {
                            let (_, raw_tail) = split_once_outside_subscript_str(raw_body, "/")?;
                            let raw_tail = raw_tail.strip_prefix('/').unwrap_or(raw_tail);
                            let raw_tail = raw_tail.strip_prefix(['#', '%']).unwrap_or(raw_tail);
                            let (_, raw_repl) = split_parameter_separator(raw_tail)?;
                            Some((raw_repl, in_double))
                        });
                        return self.scan_nested_raw_word(replacement, raw_repl, quote_aware);
                    }
                }
            }
        }
        None
    }

    fn scan_nested_raw_word(
        &self,
        word: &str,
        raw_info: Option<(&str, bool)>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        if let Some((raw_tail, in_double)) = raw_info {
            return self.parameter_expansion_error_in_word_context_with_raw(
                word,
                quote_aware,
                Some(ScanRawContext {
                    display_raw: raw_tail,
                    scan_raw: raw_tail,
                    outer_double_quoted: in_double,
                }),
            );
        }
        self.parameter_expansion_error_in_word_context(word, quote_aware)
    }

    /// Adjudicate a nested `${...}` inside the leading reference's
    /// subscript (rubash#2596). GNU `parameter_brace_expand`
    /// (subst.c:9777) fetches the parameter before any operator,
    /// transform, length or indirect adjudication, and the fetch
    /// expands the subscript (expand_array_subscript → expand_string,
    /// subst.c:11063 `expand_subscript_string`), which recurses into
    /// a nested `${...}` under its own name — a `:?` there is fatal
    /// for the inner parameter (`${a[${b:?e}]}` reports `b: e`).
    /// The pre-scan never descended into subscripts: it consumed the
    /// outer span whole, so the nested error was swallowed (and the
    /// real expansion's subscript walk yields empty for it). Scan the
    /// subscript text before the operator arms, so the subscript
    /// error pre-empts them exactly like the fetch does.
    fn nested_subscript_word_error(
        &self,
        inner: &str,
        raw_inner_info: Option<(&str, bool)>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        let subscript = leading_reference_subscript(inner)?;
        if !subscript.contains("${") {
            return None;
        }
        self.scan_subscript_text_for_errors(
            subscript,
            raw_inner_info.and_then(|(raw_body, _)| leading_reference_subscript(raw_body)),
            quote_aware,
        )
    }

    /// Walk subscript text for nested `${...}` errors (rubash#2596).
    /// Quote-transparent — GNU expands a nested expansion inside a
    /// subscript even in single quotes (`${a['${b:?e}']}` reports
    /// `b: e`; the quotes survive into the arithmetic evaluation,
    /// subst.c:11063 expand_subscript_string → expand_string) — but
    /// `$(...)`/backtick spans are opaque: a `:?` inside one belongs
    /// to the inner command, which reports it itself while the outer
    /// command continues. `$((...))` arithmetic units stay opaque
    /// like the top-level scan's P_ARITH rule (rubash#533).
    fn scan_subscript_text_for_errors(
        &self,
        text: &str,
        raw_subscript: Option<&str>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        let bytes = text.as_bytes();
        let mut index = 0usize;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => {
                    index += 2;
                }
                b'$' if bytes.get(index + 1) == Some(&b'\'') => {
                    // ANSI-C string: backslash escapes carry through.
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
                    // $(...) / $((...)) body: a separate expansion
                    // source with its own scan; skip it whole.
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
                b'$' if bytes.get(index + 1) == Some(&b'{') => {
                    let after = &text[index + 2..];
                    let Some(end) = matching_parameter_brace(after) else {
                        return Some((
                            "${".to_string() + after + "}",
                            "unexpected EOF while looking for matching `}'`".to_string(),
                            2,
                        ));
                    };
                    let span = &text[index..index + 2 + end + 1];
                    let raw_span = raw_subscript.unwrap_or(span);
                    if let Some(error) = self.parameter_expansion_error_in_word_context_with_raw(
                        span,
                        quote_aware,
                        Some(ScanRawContext {
                            display_raw: raw_span,
                            scan_raw: raw_span,
                            outer_double_quoted: false,
                        }),
                    ) {
                        return Some(error);
                    }
                    index += 2 + end + 1;
                }
                _ => {
                    index += 1;
                }
            }
        }
        None
    }

    /// rubash#2527: the set/null verdict the error pre-scan needs for an
    /// operator's left-hand side, derived WITHOUT evaluating a subscript.
    /// GNU `parameter_brace_expand` (subst.c:9777) fetches the parameter
    /// exactly once — `array_value_internal` (arrayfunc.c) evaluates the
    /// subscript inside that single fetch and prints `err_badarraysub`
    /// there — so a layered pre-scan that fetches an element reference
    /// runs the subscript (and its diagnostic) a second time when the
    /// real expansion repeats the fetch. Plain names and the `[@]`/`[*]`
    /// joins read storage without evaluating anything and keep the
    /// ordinary fetch. An element reference is answered from the same
    /// sources the fetch's own legs read — the live dynamic view, the
    /// typed assoc cell / storage mirror, `resolve_indexed_array_subscript`
    /// over the storage render, and the scalar leg's element-0 rule —
    /// whose values the fetch is invariant-bound to agree with, and only
    /// for subscript shapes whose evaluation is provably side-effect-free
    /// (a clean integer literal; expansion-free assoc key text). Any
    /// other subscript returns `None` (undecidable): the caller skips
    /// the span and the real expansion's single fetch adjudicates it.
    /// Pure (non-reporting) resolution of the target parameter name named by an
    /// indirect expansion `!body`. Returns:
    /// - `None` when `name` is not an indirect form (or is bare `!`),
    /// - `Some(None)` when `name` is indirect but the source is unset or
    ///   undecidable in scan mode,
    /// - `Some(Some(target))` for the resolved target parameter name `t`.
    ///
    /// Note: callers must check `nameref_target_name(body)` first if they want
    /// GNU's `${!nameref}` target-name form instead of indirection.
    pub(in crate::executor) fn scan_indirect_target_name(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        let body = self.indirect_parameter_body(name)?;
        if body.is_empty() {
            return None;
        }
        if matches!(body, "#" | "?" | "@" | "*") || body.parse::<usize>().is_ok() {
            return Some(self.parameter_error_value(body));
        }
        if parse_array_subscript(body).is_some() {
            return Some(self.pre_scan_operator_value(body).flatten());
        }
        Some(self.indirect_source_scalar_value(body))
    }

    /// Negative-length verdict for one operand name, resolving `!`-indirect
    /// holders first (rubash#4447 follow-up). A `!src` operand whose source is
    /// itself a nameref judges the TARGET NAME's length — GNU expands
    /// `${!r}` on `r->s` to the target name `"s"` (subst.c:7883-7955), so
    /// `${!r:0:-2}` errors against len("s")=1 while `${!p:1:-1}` on the plain
    /// holder `p=s` still slices the target's own value (`bcd`). Plain
    /// holders recurse to the resolved target; direct forms take the
    /// storage-bound legs below.
    fn substring_negative_length_is_invalid(
        &self,
        name: &str,
        offset: isize,
        length: isize,
    ) -> bool {
        if let Some(body) = self.indirect_parameter_body(name) {
            if !body.is_empty() {
                if let Some(target_name) = self.nameref_target_name(body) {
                    return parameter_substring_has_negative_result(
                        crate::executor::expand_braced_indices::parameter_char_length(&target_name),
                        offset,
                        length,
                    );
                }
                let Some(Some(target)) = self.scan_indirect_target_name(name) else {
                    return false;
                };
                if matches!(target.as_str(), "@" | "*") {
                    // GNU parameter_brace_expand_indir: `${!p:off:-len}` with
                    // `p=@`/`p=*` takes the NULL shortcut when `$@` is empty,
                    // and errors when `$@` has elements.
                    return !self.shell_state.positional_window().is_empty();
                }
                return self.substring_negative_length_is_invalid(&target, offset, length);
            }
        }
        let array_form_base = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"));
        if matches!(name, "@" | "*") {
            true
        } else if let Some(base) = array_form_base {
            if self.parameter_is_array_variable(base) {
                // VT_ARRAYVAR: error exactly when the array has elements (its
                // operator value is Some).
                self.parameter_operator_value(name).is_some()
            } else {
                // Scalar (or unset) base under [@]/[*]: VT_VARIABLE rules over
                // the base's own value.
                self.parameter_error_value(base).is_some_and(|value| {
                    parameter_substring_has_negative_result(
                        crate::executor::expand_braced_indices::parameter_char_length(&value),
                        offset,
                        length,
                    )
                })
            }
        } else {
            // rubash#2527: same single-fetch discipline as
            // nested_operator_word_error — a subscripted element name is
            // answered by the pure probe, never by an evaluating fetch the real
            // expansion would repeat. rubash#2762: the probe is
            // simulation-aware.
            self.scan_operator_value(name)
                .and_then(|value| value)
                .is_some_and(|value| {
                    parameter_substring_has_negative_result(
                        crate::executor::expand_braced_indices::parameter_char_length(&value),
                        offset,
                        length,
                    )
                })
        }
    }

    pub(in crate::executor) fn pre_scan_operator_value(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        // A `!`-indirect operand resolves t = the parameter the source's
        // value names (parameter_brace_expand_indir, subst.c:7883-7955)
        // BEFORE any operator test or substring verdict runs on it — the
        // same first step parameter_operator_value takes for the real
        // expansion (rubash#4447: the raw `!src` spelling has no env cell,
        // so the scan's null probe read every `!src` operand as unset and
        // the substring parse short-circuited to the empty (0, Some(0))
        // sentinel before the negative-length verdict ever saw the length).
        // Set-ness goes through parameter_error_value, which natively
        // answers the t kinds find_indir can land on: `@`/`*` positionals,
        // digits, specials, `arr[@]` joins, plain scalars. The bare `!`
        // parameter and the posix-mode `!?`/`!#` spellings
        // (indirect_parameter_body declines them) keep the plain fetch.
        if let Some(body) = self
            .indirect_parameter_body(name)
            .filter(|body| !body.is_empty())
        {
            return match self.indirect_holder_target_name(body) {
                Some(target) if Self::is_valid_indirect_target(&target) => {
                    Some(self.parameter_error_value(&target))
                }
                // An unresolvable or invalid target is no temp: the
                // operator adjudicates an unset parameter.
                _ => Some(None),
            };
        }
        if !name.contains('[') {
            if self.shell_state.env_vars.attr_of(name).nameref {
                return match self.nameref_resolution(name) {
                    NamerefResolution::Target(target) => self.pre_scan_operator_value(&target),
                    NamerefResolution::Circular => Some(self.circular_fallback_value(name)),
                    NamerefResolution::MaxDepth | NamerefResolution::Unresolved => Some(None),
                    NamerefResolution::NotNameref => Some(self.parameter_error_value(name)),
                };
            }
            return Some(self.parameter_error_value(name));
        }
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return Some(self.parameter_operator_value(name));
        }
        let (array_name, key) = parse_array_subscript(name)?;
        // Nameref/storage resolution, mirroring the prologue of
        // array_element_parameter_value_uncached: assoc-ness is judged
        // on the storage (resolved) name.
        let pre_attrs = self.shell_state.env_vars.attr_of(array_name);
        let storage_owned: String;
        let storage_name: &str = if pre_attrs.nameref {
            match self.resolved_variable_name(array_name) {
                Some(resolved) => {
                    storage_owned = resolved;
                    &storage_owned
                }
                // The fetch itself answers None for an unresolvable
                // nameref, so the verdict is decided: unset.
                None => return Some(None),
            }
        } else {
            array_name
        };
        let assoc_marked = if pre_attrs.nameref {
            is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, storage_name)
        } else {
            pre_attrs.assoc
        };
        if assoc_marked {
            if key == "*" {
                return Some(self.parameter_operator_value(name));
            }
            // assoc_subscript_key expands the key text; only
            // expansion-free key text is provably side-effect-free.
            if key.contains('$') || key.contains('`') {
                return None;
            }
            let key = self.assoc_subscript_key(key);
            if key.is_empty() {
                // The fetch answers Some("") here (its diagnostic is
                // printed by the real fetch, once).
                return Some(Some(String::new()));
            }
            if let Some(settled) = self.assoc_element_value_settled(array_name, &key) {
                return Some(settled);
            }
            let storage = self.parameter_array_storage(array_name).unwrap_or_default();
            return Some(assoc_value_at(&storage, &key));
        }
        let index = clean_integer_literal_subscript(key)?;
        if let Some(values) = self.dynamic_stack_array_values(array_name) {
            if storage_name == "PIPESTATUS" {
                return Some(self.pipestatus_element(index));
            }
            return Some(crate::executor::dynamic_arrays::dense_view_element(
                &values, index,
            ));
        }
        let storage = self.parameter_array_storage(array_name);
        let storage_is_none = storage.is_none();
        let storage = storage.unwrap_or_default();
        if !self.parameter_is_array_variable(storage_name) {
            // The fetch's scalar leg: element 0 is the scalar itself
            // (a live dynamic value shadows the stored seed), an unset
            // base has no element 0, and any other index is unset.
            if index == 0 {
                if let Some(dynamic) = self.dynamic_parameter_value(storage_name) {
                    return Some(Some(dynamic));
                }
                if storage_is_none {
                    return Some(None);
                }
                return Some(Some(shell_safe_value(&storage)));
            }
            return Some(None);
        }
        Some(
            resolve_indexed_array_subscript(&storage, index)
                .and_then(|resolved| array_value_at(&storage, resolved)),
        )
    }

    /// The simulated-binding table's verdict for `name`, if it has one
    /// (rubash#2762). Exact-name matches win; a bare name also reads
    /// the simulated element 0 (GNU reads element 0 for a bare array
    /// name, variables.c get_string_value); an element query reads a
    /// simulated scalar base's element 0 — and only that, unless the
    /// live base is an array, whose other elements the simulation did
    /// not touch. `[@]` / `[*]` joins take no simulated verdict (the
    /// pure probe answers them from the live elements).
    fn scan_sim_value(&self, name: &str) -> Option<ScanValue> {
        use crate::executor::expand_braced_indices::ScanSimValue;
        let to_value = |sim: ScanSimValue| match sim {
            ScanSimValue::Exact(value) => ScanValue::Set(value),
            ScanSimValue::SetUnknown => ScanValue::SetUnknown,
        };
        if let Some(sim) = crate::executor::expand_braced_indices::scan_sim_lookup(name) {
            return Some(to_value(sim));
        }
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return None;
        }
        if let Some((base, key)) = parse_array_subscript(name) {
            if let Some(sim) = crate::executor::expand_braced_indices::scan_sim_lookup(base) {
                return match clean_integer_literal_subscript(key) {
                    Some(0) => Some(to_value(sim)),
                    Some(_) => {
                        if self.parameter_is_array_variable(base)
                            || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base)
                        {
                            None
                        } else {
                            Some(ScanValue::Unset)
                        }
                    }
                    None => None,
                };
            }
            return None;
        }
        if is_shell_name(name) {
            let element0 = format!("{name}[0]");
            if let Some(sim) = crate::executor::expand_braced_indices::scan_sim_lookup(&element0) {
                return Some(to_value(sim));
            }
        }
        None
    }

    /// The scan's set/null verdict for `name`: simulated bindings
    /// first (an earlier `:=` / `=` fragment of the same walk), then
    /// the #2527 pure probe. Never evaluates a subscript.
    fn scan_error_value(&self, name: &str) -> ScanValue {
        if let Some(value) = self.scan_sim_value(name) {
            return value;
        }
        match self.pre_scan_operator_value(name) {
            Some(value) => match value {
                Some(value) => ScanValue::Set(value),
                None => ScanValue::Unset,
            },
            None => ScanValue::Undecidable,
        }
    }

    /// The `Option<Option<String>>` shape the operator-word and
    /// substring arms need: `None` means undecidable (skip the span,
    /// as the pure probe does today).
    fn scan_operator_value(&self, name: &str) -> Option<Option<String>> {
        match self.scan_error_value(name) {
            ScanValue::Unset => Some(None),
            ScanValue::Set(value) => Some(Some(value)),
            ScanValue::SetUnknown | ScanValue::Undecidable => None,
        }
    }

    /// The substring negative-length verdict's operand value, with GNU
    /// find_variable's nameref resolution (rubash#4447): a nameref operand
    /// reads its RESOLVED target's value — `declare -n r=x` must see x's
    /// length, not the cell text "x" (the cell text made `${r:1:-1}`
    /// false-error on any offset >= 1 and `${r:1:-6}` false-pass on a
    /// 7-character target name). An unresolvable chain reads NULL
    /// (parameter_brace_substring's early NULL return never reaches
    /// verify_substring_values), and everything else defers to
    /// [`Executor::scan_operator_value`] (simulation + #2527 pure probe).
    fn scan_substring_operand_value(&self, name: &str) -> Option<Option<String>> {
        match self.nameref_resolution(name) {
            NamerefResolution::NotNameref => self.scan_operator_value(name),
            NamerefResolution::Target(target) => self.scan_operator_value(&target),
            NamerefResolution::Unresolved
            | NamerefResolution::Circular
            | NamerefResolution::MaxDepth => Some(None),
        }
    }

    /// The simulation's verdict for `name` by its RESOLVED element
    /// name, after an evaluating fetch populated the subscript carry.
    /// `None` when the fetch resolved nothing the simulation knows.
    fn scan_sim_value_for_resolved(&self, name: &str) -> Option<ScanValue> {
        let (base, key) = parse_array_subscript(name)?;
        let expanded = crate::executor::expand_braced_indices::scan_carry_peek(key)?;
        let resolved = format!("{base}[{expanded}]");
        self.scan_sim_value(&resolved)
    }

    /// Adjudicate one `:?` / `?` span (rubash#2595 / #2762). The
    /// verdict comes from the simulated walk or the pure probe
    /// wherever possible, so a command substitution inside the tested
    /// subscript is not executed by the scan; only an undecidable span
    /// falls through to the evaluating fetch — whose resolution the
    /// real expansion reuses through the subscript carry, so the
    /// substitution still executes exactly once (subst.c:9777 single
    /// fetch). In pure (pipeline-admission) mode no span is ever
    /// evaluated: an undecidable span is provisional.
    fn scan_question_is_error(&self, name: &str, require_non_empty: bool) -> QuestionOutcome {
        // GNU subst.c:10060-10076: a `!`-indirect source is resolved FIRST —
        // parameter_brace_expand_indir -> parameter_brace_find_indir
        // (subst.c:7839-7881) turns `!src` into the VALUE of src (t), and
        // parameter_brace_expand_word(t) (subst.c:7907) then produces the
        // value the operator tests. The `?`/`:?` verdict therefore keys on
        // the resolved target, not on the raw `!src` name: with
        // `u=x; x=hello`, `${!u?v}` is set and expands to `hello`, while an
        // unset x leaves temp NULL and the SAME report still names the
        // original expression (`!u: v`, subst.c:10412
        // parameter_brace_expand_error). `indirect_parameter_operator_value`
        // is that two-step resolution (it already answers the `-`/`+`/`=`
        // family); an unresolvable source yields no temp, i.e. unset.
        if let Some(body) = self.indirect_parameter_body(name) {
            if !body.is_empty() {
                return match self.indirect_parameter_operator_value(name) {
                    Some(Some(value)) => {
                        if require_non_empty && value.is_empty() {
                            QuestionOutcome::Error
                        } else {
                            QuestionOutcome::NoError
                        }
                    }
                    Some(None) | None => QuestionOutcome::Error,
                };
            }
        }
        // A negative-literal subscript can carry the fetch's own `bad
        // array subscript` diagnostic (GNU arrayfunc.c:1582-1583
        // INDEX_ERROR), which the pure probe cannot reproduce — let the
        // evaluating fetch adjudicate (it executes nothing: the
        // subscript is a literal). Pure mode stays evaluation-free.
        let negative_literal = parse_array_subscript(name).is_some_and(|(_, key)| {
            clean_integer_literal_subscript(key).is_some_and(|index| index < 0)
        });
        if negative_literal && crate::executor::expand_braced_indices::scan_pure_mode() {
            return QuestionOutcome::ProvisionalPending;
        }
        if !negative_literal {
            match self.scan_error_value(name) {
                ScanValue::Unset => return QuestionOutcome::Error,
                ScanValue::Set(value) => {
                    return if require_non_empty && value.is_empty() {
                        QuestionOutcome::Error
                    } else {
                        QuestionOutcome::NoError
                    };
                }
                ScanValue::SetUnknown => {
                    // Set-ness is known; only the colon form needs the
                    // value. A bare `?` is decided; `:?` falls through
                    // to the fetch, whose pre-command value is the
                    // fallback today's scan used.
                    if !require_non_empty {
                        return QuestionOutcome::NoError;
                    }
                }
                ScanValue::Undecidable => {}
            }
        }
        if crate::executor::expand_braced_indices::scan_pure_mode() {
            return QuestionOutcome::ProvisionalPending;
        }
        // rubash#3541: GNU's evalerror (arrayfunc.c:1356 array_expand_index
        // -> evalexp -> expr.c error jump) abandons parameter_brace_expand
        // BEFORE subst.c:8216 parameter_brace_expand_error can run, so an
        // arithmetic failure inside the tested subscript is the whole
        // verdict — the `:?` report must not follow it. The fetch below
        // raises the fatal-expansion flags on that path; honor them and
        // defer instead of layering the `:?` report on top.
        let pre_fetch_arith_error = self.shell_state.arithmetic_expansion_error.get()
            || self.shell_state.arithmetic_fatal_error.get();
        let fetched = self.parameter_error_value(name);
        if !pre_fetch_arith_error
            && (self.shell_state.arithmetic_expansion_error.get()
                || self.shell_state.arithmetic_fatal_error.get())
        {
            return QuestionOutcome::NoError;
        }
        // The fetch resolved the subscript (carry map): re-check the
        // simulation by the RESOLVED name — an earlier `:=` may have
        // bound exactly this element, and the fetched (pre-command)
        // value would then be stale.
        if let Some(sim) = self.scan_sim_value_for_resolved(name) {
            return match sim {
                ScanValue::Unset => QuestionOutcome::Error,
                ScanValue::Set(value) => {
                    if require_non_empty && value.is_empty() {
                        QuestionOutcome::Error
                    } else {
                        QuestionOutcome::NoError
                    }
                }
                ScanValue::SetUnknown => {
                    if !require_non_empty {
                        QuestionOutcome::NoError
                    } else if fetched.as_deref().map(str::is_empty).unwrap_or(true) {
                        QuestionOutcome::Error
                    } else {
                        QuestionOutcome::NoError
                    }
                }
                // Unreachable: the simulation never reports Undecidable.
                ScanValue::Undecidable => QuestionOutcome::NoError,
            };
        }
        let is_error = if require_non_empty {
            fetched.as_deref().map(str::is_empty).unwrap_or(true)
        } else {
            fetched.is_none()
        };
        if is_error {
            QuestionOutcome::Error
        } else {
            QuestionOutcome::NoError
        }
    }

    /// Record a `:=` / `=` bind the walk just passed (rubash#2762),
    /// so later fragments are adjudicated against the evolved state
    /// (subst.c:13219 left-to-right walk; subst.c:7966 binds as it
    /// goes). The bind is recorded only when the trigger condition is
    /// decidable without evaluating (pure probe / simulation) and the
    /// target can bind (not positional, readonly, or noassign — the
    /// same predicates as the assignment-error scan); a non-literal
    /// operator word records set-ness only, never its unevaluated
    /// text. Recorded AFTER the span's own arms, so a nested `:?`
    /// inside the operator word still sees the pre-bind value — GNU
    /// expands the right-hand side before binding it.
    fn scan_record_assignment(&self, inner: &str) {
        let Some((name, require_non_empty)) = parse_parameter_assignment_operator(inner) else {
            return;
        };
        if name.parse::<usize>().is_ok_and(|index| index > 0) {
            return;
        }
        // A negative-literal element target may fail to resolve at bind
        // time (GNU arrayfunc.c:1582-1583 INDEX_ERROR on an empty array),
        // so a simulated bind for it would be a promise the real bind
        // may not keep — leave the later `:?` to the fetch, which
        // reports the failure itself.
        if parse_array_subscript(name).is_some_and(|(_, key)| {
            clean_integer_literal_subscript(key).is_some_and(|index| index < 0)
        }) {
            return;
        }
        let target = parse_array_subscript(name)
            .map(|(array_name, _)| array_name.to_string())
            .unwrap_or_else(|| {
                self.nameref_target_name(name)
                    .unwrap_or_else(|| name.to_string())
            });
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &target)
            || is_live_noassign_bash_array(&self.shell_state.env_vars, &target)
        {
            return;
        }
        // The trigger condition, judged without evaluating: the bind
        // happens when the parameter is unset (`=` and `:=`) or null
        // (`:=` only). Undecidable means the condition needs the
        // subscript evaluated — do not record; later fragments keep
        // today's pre-command verdict for this name.
        let triggered = match self.scan_error_value(name) {
            ScanValue::Unset => true,
            ScanValue::Set(value) => require_non_empty && value.is_empty(),
            ScanValue::SetUnknown | ScanValue::Undecidable => return,
        };
        if !triggered {
            return;
        }
        let word = inner
            .split_once(":=")
            .and_then(|(n, w)| (n == name).then_some(w))
            .or_else(|| {
                inner
                    .split_once('=')
                    .and_then(|(n, w)| (n == name).then_some(w))
            });
        let Some(word) = word else {
            return;
        };
        use crate::executor::expand_braced_indices::ScanSimValue;
        let value = if word.contains('$') || word.contains('`') {
            ScanSimValue::SetUnknown
        } else {
            ScanSimValue::Exact(self.expand_parameter_word(word))
        };
        crate::executor::expand_braced_indices::scan_sim_record(name.to_string(), value);
    }

    /// Whether the #3855 bad-substitution gate must defer to the real
    /// expansion for this span instead of emitting the scan's verdict
    /// (rubash#3864). GNU's `bad substitution` default
    /// (subst.c:10276-10288) reports the WORD BEING EXPANDED with the
    /// error class of the context; the scan's whole-word display and
    /// status 1 coincide with that only when none of these hold:
    ///
    /// - the scanned word is (or contains) a compound assignment
    ///   value: GNU expands elements individually (arrayfunc.c:557
    ///   `expand_compound_array_assignment`) and the diagnostic names
    ///   the element word (`\[0\]=${-x}`), which the scan's whole-word
    ///   display cannot name (issue3500);
    /// - the span's name head is a `$'...'` literal the real expansion
    ///   decodes: subst.c:7583 `valid_brace_expansion_word` judges the
    ///   extracted NAME, and the real expansion decodes `$'x1'` to
    ///   `x1` in a quoted context — the gate on the raw literal
    ///   misjudges it (issue2650);
    /// - the verdict is POSIX-fatal: subst.c:10285-10286 makes a bad
    ///   substitution FORCE_EOF when POSIX + non-interactive + compat
    ///   > 43, which the scan's status 1 cannot express (audit
    ///   > B4-F08). The predicate mirrors the fatal arm in
    ///   > command_execute.rs.
    ///
    /// Every deferral restores the pre-#3855 behavior for that slice:
    /// the scan returns nothing here and the real expansion reports
    /// (or stays silent for an unevaluated word), exactly as it did
    /// when the census was green.
    fn scan_bad_substitution_defers_to_expansion(&self, word: &str, inner: &str) -> bool {
        // Compound assignment value: the parser's compound marker at
        // the value start, an unmarked parenthesised value, or a
        // `name=<marker>(...)` declare operand (the marker sits after
        // the `=` there). Prefix checks only — no textual `.contains`
        // on the marker, per the #2885 E7 blind-consumer lint.
        if word.starts_with(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER)
            || word.starts_with('(')
            || word.split_once('=').is_some_and(|(_, rhs)| {
                rhs.starts_with(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER)
                    || rhs.starts_with('(')
            })
        {
            return true;
        }
        // A `$'name'` head the real expansion decodes to a valid name.
        let head = crate::executor::expand_word::brace_name_head(inner.as_bytes());
        if head.starts_with(b"$'")
            && std::str::from_utf8(head).is_ok_and(|head_str| {
                crate::executor::expand_word::resolve_dollar_quoted_parameter_name(head_str)
                    .is_some()
            })
        {
            return true;
        }
        // POSIX-fatal class the scan cannot express.
        self.posix_mode_enabled()
            && !self.invocation_interactive()
            && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43
    }

    fn parameter_expansion_error_in_word_context(
        &self,
        word: &str,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_context_with_raw(word, quote_aware, None)
    }

    fn parameter_expansion_error_in_word_context_with_raw(
        &self,
        word: &str,
        quote_aware: bool,
        raw_ctx: Option<ScanRawContext<'_>>,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_context_with_raw_and_defer(
            word,
            quote_aware,
            raw_ctx,
            false,
            true,
            true,
        )
        .0
    }

    /// Graft synthesis (rubash#4068 onto #4039): the raw-context scan
    /// core plus the defer verdict. When `defer_bad_subst` is set, a
    /// pure bad-substitution verdict is reported as `(None, true)` so
    /// the simple-command pre-scan yields and the real left-to-right
    /// expansion produces the diagnostic itself — after executing the
    /// comsubs that precede the bad fragment. Every other verdict
    /// class keeps the scan's immediate return.
    ///
    /// Graft synthesis (rubash#4001 onto #4068): `check_nounset` is
    /// the redirect-word gate — `reject_invalid_redirects` already
    /// ran the masked `nounset` check, so the redirect-word entry
    /// passes `false` and the unmasked nounset arm below is skipped
    /// while `:?`, bad substitution, and bad array subscript verdicts
    /// keep the scan's immediate return.
    ///
    /// rubash#4323: `record_arith_writes` gates the arithmetic-unit
    /// verdict in the fragment walk below. That verdict fully
    /// evaluates each `$((...))` body against a cloned evolved table
    /// (clone + evaluate + whole-table diff) purely to record the
    /// body's binds in the simulated table, where the only readers
    /// are later judgments of the SAME scan call: `${...}` fragment
    /// verdicts and — under `set -u` — the nounset arm's `$name`
    /// adjudication of later words. The simple-command pre-scan
    /// passes `false` when neither reader can occur for the command
    /// (nounset off and no `${` in any word or assignment value), so
    /// the common `$((...))`-only command skips the duplicate
    /// evaluation entirely; every other entry passes `true` and keeps
    /// the historical behavior byte for byte.
    fn parameter_expansion_error_in_word_context_with_raw_and_defer(
        &self,
        word: &str,
        quote_aware: bool,
        raw_ctx: Option<ScanRawContext<'_>>,
        defer_bad_subst: bool,
        check_nounset: bool,
        record_arith_writes: bool,
    ) -> (Option<(String, String, i32)>, bool) {
        // perf6 admission: same necessary condition as
        // parameter_assignment_error_in_word — every arm (nounset `$ref`,
        // `${` spans, `${|`) needs an ASCII `$`; a `$`-free word cannot
        // produce a diagnostic. Heredoc bodies route here too (quotes are
        // literal data there, but the `$` requirement is unchanged).
        if !word.as_bytes().contains(&b'$') {
            return (None, false);
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // Preserve Rubash's nested current-shell extension; its `${| ... }`
        // marker disambiguates the legacy enclosing form from this Bash error.
        if word.contains("${|") {
            return (None, false);
        }
        // rubash#1597: a triggered `=`/`:=` on the all-elements
        // spelling errors in EVERY word position GNU expands (for-list
        // words, the case subject, [[ ]] operands reach this scan, not
        // the simple-command pre-scan). EX_BADUSAGE, like the readonly
        // assignment class.
        if let Some(name) = self.bad_array_subscript_assignment_in_word(word) {
            return (Some((name, "bad array subscript".to_string(), 2)), false);
        }
        if check_nounset && self.shell_state.env_vars.shell_option_enabled("nounset") {
            // niubash#993 §1: the nounset walk records each `:=`/`=`
            // bind it passes so a later `$name`/`${name}` fragment
            // adjudicates the evolved state. Its records are private
            // to this pass — the `${...}` walk below re-records every
            // fragment in order — so restore the incoming table before
            // that walk starts.
            let sim_snapshot = crate::executor::expand_braced_indices::scan_sim_snapshot();
            let unbound_hit = self.nounset_unbound_parameter(word);
            crate::executor::expand_braced_indices::scan_sim_restore(sim_snapshot);
            if let Some(name) = unbound_hit {
                // expr.c expr_streval raises FORCE_EOF for unbound vars
                // under set -u — fatal like `${x?}` (see command_execute).
                let (name, message) = self.nounset_unbound_diagnostic(name);
                return (
                    Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS)),
                    false,
                );
            }
        }
        let format_bad_sub = |ordinal: usize| -> String {
            if let Some(ctx) = raw_ctx {
                if let Some(dollar_offset) =
                    crate::executor::expand_word::nth_quoted_parameter_expansion_start(
                        ctx.scan_raw,
                        ordinal,
                        ctx.outer_double_quoted,
                    )
                {
                    // Captain graft synthesis (rubash#4029 × rubash#3543):
                    // the raw channel names WHICH word is cited (rebuilt
                    // with its quote delimiters and backslashes); the
                    // display decides how its comsub spans print — a
                    // parser word's spans canonicalize, runtime text
                    // (`!quote_aware`) stays raw.
                    let rendered =
                        crate::executor::expand_word::bad_substitution_diagnostic_word_from_raw(
                            ctx.display_raw,
                            dollar_offset,
                            ctx.outer_double_quoted,
                        );
                    return crate::executor::expand_word::bad_substitution_display(
                        &rendered,
                        !quote_aware,
                    );
                }
            }
            crate::executor::expand_word::bad_substitution_display(word, !quote_aware)
        };
        let mut rest = word;
        let mut frag_ordinal = 0usize;
        let mut scan_in_double = raw_ctx.is_some_and(|ctx| ctx.outer_double_quoted);
        loop {
            // P_ARITH units are opaque to this scan (rubash#533): GNU reads
            // a `$((...))`/`$[...]` body through parse_matched_pair (P_ARITH)
            // where a `$`-`{` is literal text, so a `${` inside belongs to
            // the arithmetic string, never to a parameter expansion of this
            // word. An unterminated unit consumes the rest of the word; the
            // arithmetic expansion family owns that diagnostic.
            if let Some(len) = Self::arithmetic_unit_prefix_span(rest) {
                // rubash#3563 rows 2-3: the nounset section above records
                // a `$((...))` body's assignments, then restores them away
                // so this walk re-records every fragment in order (the
                // `:?` ordering rule — a `:?` earlier in the list must
                // not see a later fragment's bind). The walk re-records
                // `:=` binds as it reaches them; it must re-record
                // arithmetic binds the same way, or a later word's `$k` /
                // `${h[k]}` is judged against a table that never saw the
                // bind (GNU binds as it expands, subst.c:11229). The
                // trap itself was already judged by the nounset section,
                // so only the write set is re-recorded here — against
                // the evolved state (scan_evolved_env_vars), so a unit
                // that READS an earlier unit's bind (`$(( j+=1 ))`
                // after `$(( j=2 ))`) still yields its write set
                // instead of a phantom trap skipping the re-record.
                if record_arith_writes && rest.starts_with("$((") {
                    let chars: Vec<char> = rest.chars().collect();
                    if let Some((body, _end)) = arith_expansion_body_at(&chars, 1) {
                        let overlaid = self.scan_evolved_env_vars();
                        let (trap, writes) =
                            crate::executor::arithmetic::arith_body_nounset_verdict(
                                &body, &overlaid,
                            );
                        if trap.is_none() {
                            for (name, value) in &writes {
                                self.scan_sim_record_arith_write(name, value, &overlaid);
                            }
                        }
                    }
                }
                scan_in_double = advance_scan_double_quote_state(&rest[..len], scan_in_double);
                rest = &rest[len..];
                continue;
            }
            let start = if quote_aware {
                next_quoted_parameter_expansion_start_in_context(rest, scan_in_double)
            } else {
                rest.find("${")
            };
            let Some(start) = start else {
                break;
            };
            let current_ordinal = frag_ordinal;
            frag_ordinal += 1;
            let after_start = &rest[start + 2..];
            // GNU subst.c:10775-10798 param_expand `case LBRACE`:
            // `${` + FUNSUB_CHAR (parser.h:85 — blank/newline/`|`)
            // routes to function_substitute (subst.c:6917) BEFORE
            // parameter_brace_expand ever runs, so the
            // valid_brace_expansion_word gate (subst.c:10053/7583)
            // and every operator arm below see command text, never a
            // parameter name — `${ cmd; }` bodies must not be judged
            // by braced_name_is_bad_substitution (rubash#3502
            // follow-up: the scan read ` case x in x) esac; ` as an
            // illegal name). Mirror the real path's admission —
            // expand_word.rs / embedded_parameters.rs run the same
            // three steps: funsub_introducer, extract_funsub_body,
            // funsub_body_is_terminated. An introducer-led span that
            // fails them is not a funsub and falls through to the
            // parameter checks unchanged.
            let mut funsub_chars = after_start.chars().peekable();
            if funsub_chars
                .peek()
                .copied()
                .and_then(crate::executor::command_substitution::funsub_introducer)
                .is_some()
            {
                if let Some((body, _)) =
                    crate::executor::command_substitution::extract_funsub_body(&mut funsub_chars)
                {
                    if crate::executor::command_substitution::funsub_body_is_terminated(&body) {
                        // The funsub extent is introducer + body + `}`;
                        // the `}` sits body.chars().count() + 1 chars
                        // into after_start (introducer at 0, body
                        // 1..=N, `}` at N+1) — the offset arithmetic
                        // current_shell_command_substitution_span
                        // (parameter_core.rs) already uses.
                        if let Some((close, _)) =
                            after_start.char_indices().nth(body.chars().count() + 1)
                        {
                            scan_in_double =
                                advance_scan_double_quote_state(&rest[..start], scan_in_double);
                            rest = &after_start[close + 1..];
                            continue;
                        }
                    }
                }
            }
            let Some(end) = matching_parameter_brace(after_start) else {
                return (
                    Some((
                        "${".to_string() + after_start + "}",
                        "unexpected EOF while looking for matching `}'".to_string(),
                        2,
                    )),
                    false,
                );
            };
            let inner = &after_start[..end];
            // GNU subst.c:10053 parameter_brace_expand -> valid_brace_expansion_word
            // (subst.c:7583): the reference must be all digits, a special
            // parameter, a valid identifier, or ONE well-formed non-empty
            // array subscript (valid_array_reference, arrayfunc.c:885). An
            // empty subscript (`${x[]}`) or a second subscript
            // (`${a[0][1]}`) is a bad substitution reported with the whole
            // WORD being expanded (subst.c:10278 report_error names the
            // expand_word_internal string — `a2:[${arr[0][0]}]`, not the
            // `${...}` span; the two coincide only when the word IS the
            // fragment, rubash#1483) — the read path used to expand
            // both silently empty (rubash#536). The check runs first
            // because GNU validates the reference before the operator
            // dispatch, and it covers the indirect/length prefixes (`${!x[]}`,
            // `${#x[]}`) whose reference obeys the same rule.
            if Self::malformed_braced_reference(inner) {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU rejects a parameter expansion nested inside another
            // parameter expansion inside an array subscript. Reject it
            // before the mutable whole-word expander can recurse indefinitely;
            // a single nested subscript such as `${A[${i}]}` remains valid.
            if inner.contains("[${${") {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU subst.c:10053 valid_brace_expansion_word: after ${, the
            // parameter name must be a valid name/special-var/subscripted
            // form. `${$(...` parses as special var $ followed by a (`
            // token, which is not a valid operator tail — bad substitution
            // (new-exp.tests `${c//${$(($#-1))}/x/}`).
            if inner.starts_with("$(") || inner.contains("${$(") {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            let raw_inner_info: Option<(&str, bool)> = raw_ctx.and_then(|ctx| {
                let (dollar_offset, in_double) =
                    crate::executor::expand_word::nth_quoted_parameter_expansion_start_and_quote_state(
                        ctx.scan_raw,
                        current_ordinal,
                        ctx.outer_double_quoted,
                    )?;
                let body = crate::executor::expand_word::raw_dollar_brace_body_slice(
                    ctx.display_raw,
                    dollar_offset,
                    in_double,
                )?;
                Some((body, in_double))
            });
            // rubash#2596: the subscript is expanded while the
            // parameter is fetched, before any operator, transform,
            // length or indirect adjudication (subst.c:9777
            // parameter_brace_expand; expand_subscript_string,
            // subst.c:11063) — a nested error inside it pre-empts
            // every arm below.
            if let Some(nested) =
                self.nested_subscript_word_error(inner, raw_inner_info, quote_aware)
            {
                return (Some(nested), false);
            }
            // GNU subst.c:8944-8951 parameter_brace_transform +
            // valid_parameter_transform (subst.c:8898): a `@xform` suffix on
            // a parameter name must be exactly one valid transform
            // character; `${x@C}`/`${x@}` are fatal bad substitutions.
            if let Some(base) = invalid_at_transform_base(inner) {
                // parameter_brace_transform (subst.c:8927) returns NULL for
                // an unset variable BEFORE validating the transform
                // character, so `${unset@C}`/`${unset@}` expand empty
                // without error; only a set variable reaches the fatal
                // valid_parameter_transform check at subst.c:8944.
                // rubash#2762: the set test is simulation-aware, so a
                // `:=` fragment earlier in the same walk already counts.
                let is_set = self.shell_state.env_vars.contains_key(base)
                    || match self.scan_error_value(base) {
                        ScanValue::Unset => false,
                        ScanValue::Set(_) | ScanValue::SetUnknown => true,
                        // Pure (pipeline-admission) mode never evaluates:
                        // an undecidable base counts as unset here, so the
                        // span is skipped and the stage scan adjudicates
                        // it for real.
                        ScanValue::Undecidable
                            if crate::executor::expand_braced_indices::scan_pure_mode() =>
                        {
                            false
                        }
                        ScanValue::Undecidable => self.parameter_error_value(base).is_some(),
                    };
                if is_set {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            Self::FATAL_PARAMETER_EXPANSION_STATUS,
                        )),
                        false,
                    );
                }
            }
            // `${#X}` is the length form. X must be a valid parameter name
            // (special, shell name, numeric positional, or `arr[@]` index form).
            // Other suffixes such as `${#:}`, `${#/}`, `${#1xyz}` are bad
            // substitution in GNU Bash.
            if let Some(length_name) = inner.strip_prefix('#') {
                if !Self::is_valid_length_parameter_name(length_name) {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            1,
                        )),
                        false,
                    );
                }
            }
            // Indirect expansions accept a simple parameter reference, an
            // array subscript form, or the prefix@ variable-name listing
            // form; anything else (e.g. a stray trailing '!' in ${!bad!})
            // is a bad substitution in GNU.
            if let Some(indirect) = self.indirect_parameter_body(inner) {
                if !Self::is_valid_indirect_expression(indirect) {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            1,
                        )),
                        false,
                    );
                }
                // Value-dependent GNU diagnostics for the plain indirect
                // form ${!name} (subst.c parameter_brace_expand_indir): an
                // unset name reports "invalid indirect expansion" and aborts
                // the command; a set name whose value is not a valid
                // indirect target reports "invalid variable name". A set
                // name whose value is a valid identifier expands normally -
                // even when the target itself is unset (GNU probe:
                // x=validname with validname unset expands empty).
                //
                // "Unset" here means NO variable ENTRY: the nameref walk
                // find_variable_last_nameref (variables.c:2051) reports no
                // entry for an absent name and for a nameref chain that
                // stops on an empty cell (or cycles / exceeds depth) — both
                // keep the fatal (subst.c:7913 fires it exactly when the
                // walk found nothing and the body is a plain identifier).
                // A declared-unset non-nameref entry (bare `declare x` /
                // `local x`, the att_invisible port) IS found, so
                // parameter_brace_find_indir yields an unset value and the
                // whole expansion is empty — WSL 5.3.0:
                // `declare x; echo "[${!x}]"` prints `[]` and the script
                // continues (rubash#529).
                if !indirect.is_empty() && is_shell_name(indirect) {
                    let source_found = match self.nameref_resolution(indirect) {
                        NamerefResolution::Target(_) => true,
                        NamerefResolution::NotNameref => {
                            self.shell_state.env_vars.contains_key(indirect)
                                || is_marked_var(
                                    &self.shell_state.env_vars,
                                    DECLARED_UNSET_VARS,
                                    indirect,
                                )
                                || self.pipestatus_cell_exists(indirect)
                        }
                        NamerefResolution::Unresolved
                        | NamerefResolution::Circular
                        | NamerefResolution::MaxDepth => false,
                    };
                    match self.shell_state.env_vars.get(indirect) {
                        None if !source_found => {
                            return (
                                Some((
                                    indirect.to_string(),
                                    "invalid indirect expansion".to_string(),
                                    1,
                                )),
                                false,
                            );
                        }
                        None => {
                            // Declared-unset entry: the expansion is empty,
                            // never a diagnostic (rubash#529).
                        }
                        Some(_) => {
                            // GNU validates t — the scalar-form value from
                            // parameter_brace_find_indir (array element 0
                            // / assoc key "0") — not the raw storage text
                            // (rubash#1147: `${!a}` with a=(p q) validated
                            // the marker-joined storage and leaked it).
                            if let Some(t) = self.indirect_source_scalar_value(indirect) {
                                if !Self::is_valid_indirect_target(&t) {
                                    return (
                                        Some((t, "invalid variable name".to_string(), 1)),
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }
                // GNU subst.c:7907-7910 parameter_brace_expand_indir: a
                // positional source skips the valid_identifier existence
                // check entirely — find_indir resolves it and an invalid
                // t (`${!0}` through $0's script name) reports
                // `<t>: invalid variable name`. An unset positional
                // yields no t and proceeds silently (`${!9}`).
                else if !indirect.is_empty() && indirect.bytes().all(|b| b.is_ascii_digit()) {
                    // GNU parameter_brace_find_indir resolves a positional
                    // source through the parameter itself:
                    // parameter_error_value reads it via get_dollar_var_value
                    // (subst.c:3707), so `${!0}`/`${!00}` read $0 and an
                    // invalid t (the script path) reports `<t>: invalid
                    // variable name` (rubash#3784).
                    if let Some(t) = self.parameter_error_value(indirect) {
                        if !Self::is_valid_indirect_target(&t) {
                            return (Some((t, "invalid variable name".to_string(), 1)), false);
                        }
                    }
                }
                // GNU subst.c:9978-10007 parameter_brace_expand:
                // `${!NAME*}` / `${!NAME@}` with a valid-name prefix is the
                // variable-name-prefix list form — handled before the indir
                // validation, so a trailing `@` or `*` is the list marker,
                // not an operator tail.
                else if indirect
                    .strip_suffix(['@', '*'])
                    .is_none_or(|prefix| prefix.is_empty() || !is_shell_name(prefix))
                {
                    // `${!name-op...}` indirect-with-operator form: GNU
                    // parameter_brace_expand_indir (subst.c:7911-7918) checks
                    // the indirect NAME before the operator tail is applied —
                    // a valid identifier that does not name a variable is an
                    // "invalid indirect expansion" error, aborting the command
                    // without evaluating the operator's rhs (nameref3.sub:29
                    // `recho "${!foo-unset}"` prints nothing).
                    //
                    // The source may also be a positional or special
                    // parameter (subst.c:7907-7910): a leading `#`/`?`/`@`
                    // `*` is a one-character head before the operator tail
                    // (`${!@:-d}`), while digits keep the alnum run
                    // (`${!1:-d}`).
                    let head_end = if matches!(indirect.chars().next(), Some('#' | '?' | '@' | '*'))
                    {
                        1
                    } else {
                        indirect
                            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .unwrap_or(indirect.len())
                    };
                    let (head, tail) = indirect.split_at(head_end);
                    if head_end > 0
                        && is_shell_name(head)
                        && !tail.starts_with('[')
                        && matches!(
                            tail.chars().next(),
                            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                        )
                        && self.shell_state.env_vars.get(head).is_none()
                        && self.shell_state.variables.get(head).is_none()
                        && !self.pipestatus_cell_exists(head)
                    {
                        return (
                            Some((
                                head.to_string(),
                                "invalid indirect expansion".to_string(),
                                1,
                            )),
                            false,
                        );
                    }
                    // GNU subst.c:7924-7934 parameter_brace_expand_indir:
                    // for `${!name[sub]}` an unresolvable BASE variable is
                    // an error — array_variable_part reduces to
                    // find_variable(base), which follows namerefs, so a
                    // nameref whose target is unset reports
                    // `name[sub]: invalid indirect expansion` while a set
                    // scalar/array base expands silently even when the
                    // element itself is unset.
                    if head_end > 0 && is_shell_name(head) && tail.starts_with('[') {
                        // The subscript group may close mid-tail when an
                        // operator follows (`${!m[@]:-x}`): GNU reports
                        // the reference through the closing `]` (subst.c
                        // parameter_brace_expand_indir), so the diagnostic
                        // names `head + tail[..close]`, not the whole body
                        // (rubash#1147: unset m with `[@]:-` was silent).
                        if let Some(close) = Self::skip_indirect_array_subscript(tail) {
                            // The PURE keys form — the `[@]`/`[*]` group
                            // closes the body — never reaches
                            // parameter_brace_expand_indir at all: GNU
                            // parameter_brace_expand (subst.c:10016)
                            // dispatches it to array_keys first, which
                            // reports an absent variable's keys as the
                            // empty list, so there is no base-existence
                            // error to mirror (rubash#1566). An operator
                            // tail after the group (`${!m[@]:-x}`) is
                            // NOT the pure form and keeps the error.
                            let pure_keys_form =
                                close == tail.len() && matches!(&tail[1..close - 1], "@" | "*");
                            let base_exists = match self.nameref_resolution(head) {
                                NamerefResolution::Target(target) => {
                                    let base = target.split('[').next().unwrap_or(target.as_str());
                                    self.shell_state.env_vars.contains_key(base)
                                        || self.shell_state.variables.get(base).is_some()
                                        || self.pipestatus_cell_exists(base)
                                }
                                NamerefResolution::NotNameref => {
                                    self.shell_state.env_vars.contains_key(head)
                                        || self.shell_state.variables.get(head).is_some()
                                        || self.pipestatus_cell_exists(head)
                                }
                                // Unresolved (empty/unresolvable cell), Circular,
                                // and MaxDepth all mean find_variable returned
                                // NULL for the base.
                                _ => false,
                            };
                            if !base_exists && !pure_keys_form {
                                return (
                                    Some((
                                        format!("{}{}", head, &tail[..close]),
                                        "invalid indirect expansion".to_string(),
                                        1,
                                    )),
                                    false,
                                );
                            }
                            // The PLAIN subscripted form (the group closes
                            // the body) validates t too — here t is the
                            // ELEMENT value (subst.c:7955-7961): `${!v[0]}`
                            // with v="1bad" errors, while an unset element
                            // yields no t and proceeds silently. The
                            // trailing [@]/[*] KEYS form never validates
                            // (subst.c:7887 keys shortcut) — rubash#1147.
                            if close == tail.len() {
                                let subscript = &tail[1..close - 1];
                                if subscript != "@" && subscript != "*" {
                                    let reference = format!("{head}{}", &tail[..close]);
                                    if let Some(element) =
                                        self.array_element_parameter_value(&reference)
                                    {
                                        if !Self::is_valid_indirect_target(&element) {
                                            return (
                                                Some((
                                                    element,
                                                    "invalid variable name".to_string(),
                                                    1,
                                                )),
                                                false,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // GNU subst.c:7955-7961 parameter_brace_expand_indir:
                    // with an operator tail the form is indirection
                    // through t, the head's scalar-form value, and an
                    // invalid t reports `<t>: invalid variable name`
                    // BEFORE the operator applies — for scalar sources
                    // too (`${!v:-d}` with v="" or v="1bad"), not only
                    // for the `[@]` form (rubash#1147). A source with no
                    // scalar-form value proceeds silently; a nameref head
                    // names its target's value, adjudicated by the
                    // nameref arms.
                    //
                    // A positional or special source takes the same
                    // validation (subst.c:7907-7910 "an indirect reference
                    // to a positional parameter or a special parameter is
                    // ok"): t comes from parameter_brace_find_indir —
                    // `${!1:-${1}}` with $1=-3 reports
                    // `-3: invalid variable name` (errors6.sub), `${!0-d}`
                    // reports $0's text; an unset positional yields no t
                    // and proceeds silently.
                    let head_is_name = is_shell_name(head);
                    if head_end > 0
                        && (head_is_name
                            || head.bytes().all(|b| b.is_ascii_digit())
                            || matches!(head, "#" | "?" | "@" | "*"))
                        && !tail.starts_with('[')
                        && matches!(
                            tail.chars().next(),
                            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                        )
                        && (!head_is_name || self.nameref_target_name(head).is_none())
                    {
                        let t = if head_is_name {
                            self.indirect_source_scalar_value(head)
                        } else {
                            self.parameter_error_value(head)
                        };
                        if let Some(t) = t {
                            if !Self::is_valid_indirect_target(&t) {
                                return (Some((t, "invalid variable name".to_string(), 1)), false);
                            }
                        }
                    }
                }
                // GNU subst.c:7883-7952 parameter_brace_expand_indir on a
                // SPECIAL source: `${!*}` / `${!@}` indirect through the
                // positional parameters themselves. find_indir expands
                // the source with PF_ASSIGNRHS + no-split dollar star
                // (subst.c:7847-7861): `*` joins with IFS[0], `@` joins
                // with a space. The joined text is then judged exactly
                // like any other t (subst.c:7947): non-empty and not a
                // valid brace-expansion word reports
                // `<t>: invalid variable name`; an empty join (no
                // positionals) proceeds silently (rubash#2649).
                if indirect == "*" || indirect == "@" {
                    let t = if indirect == "*" {
                        self.positional_params_star_joined()
                    } else {
                        self.shell_state.positional_window().join(" ")
                    };
                    if !t.is_empty() && !Self::is_valid_indirect_target(&t) {
                        return (Some((t, "invalid variable name".to_string(), 1)), false);
                    }
                }
                // Same adjudication for a special source WITH an operator
                // tail (subst.c:9844-9860 + parameter_brace_find_indir
                // subst.c:7839-7881): `${!@/a/Q}` resolves t = "a b" and
                // reports `a b: invalid variable name` before the operator
                // ever runs.
                if let Some(head) = indirect
                    .chars()
                    .next()
                    .filter(|c| matches!(c, '#' | '?' | '@' | '*'))
                    .filter(|_| indirect.len() > 1)
                {
                    if let Some(t) = self.parameter_error_value(&head.to_string()) {
                        if !t.is_empty() && !Self::is_valid_indirect_target(&t) {
                            return (Some((t, "invalid variable name".to_string(), 1)), false);
                        }
                    }
                }
                if Self::is_indirect_array_operator_expression(indirect) {
                    // GNU treats `${!name[@]<op>...}` as indirection through
                    // the VALUE of `name` re-expanded as a parameter
                    // (parameter_brace_expand_indir, subst.c:7941-7945), so a
                    // value that is not a valid indirect target reports
                    // "<value>: invalid variable name" (new-exp13.sub:56
                    // ${!VAR4[@]@Q}). The plain `${!name[@]}` form has no
                    // operator tail: it is the KEYS expansion and never
                    // validates the value here.
                    let open = indirect.find('[').unwrap_or(0);
                    let base = &indirect[..open];
                    if !base.is_empty() && is_shell_name(base) {
                        // The join adjudication below is GNU's rule for
                        // the `[@]`/`[*]` subscript ONLY: AV_ALLOWALL
                        // makes t the dollar_at join of every element.
                        // A general subscript names ONE element, and t
                        // is that element's value — the same fetch the
                        // plain form validates with above
                        // (array_element_parameter_value on the full
                        // reference, subst.c:7924-7945 + 7955-7961).
                        // Judging the join for every subscript made
                        // each multi-element array an "invalid variable
                        // name" under any operator tail
                        // (`${!holders[0]@a}` with holders=(arr zz)
                        // reported t="arr zz"; rubash#2608).
                        let close = Self::skip_indirect_array_subscript(&indirect[open..])
                            .unwrap_or(indirect.len() - open);
                        let subscript = &indirect[open + 1..open + close - 1];
                        if subscript != "@" && subscript != "*" {
                            if let Some(t) =
                                self.array_element_parameter_value(&indirect[..open + close])
                            {
                                if !Self::is_valid_indirect_target(&t) {
                                    return (
                                        Some((t, "invalid variable name".to_string(), 1)),
                                        false,
                                    );
                                }
                            }
                        } else {
                            // The PIPESTATUS array object lives in
                            // shell_state, not env_vars (rubash#1566): its
                            // storage render comes from
                            // parameter_array_storage, so the t-join
                            // adjudication below sees the same element
                            // values GNU joins.
                            let pipestatus_storage;
                            let base_value = match self.shell_state.env_vars.get(base) {
                                Some(value) => Some(value),
                                None if self.pipestatus_cell_exists(base) => {
                                    pipestatus_storage = self.parameter_array_storage(base);
                                    pipestatus_storage.as_ref()
                                }
                                None => None,
                            };
                            if let Some(value) = base_value {
                                // GNU's t here is the dollar_at join of the
                                // variable's ELEMENT VALUES (array_value with
                                // AV_ALLOWALL, arrayfunc.c:1563), and validity
                                // is judged on that join — not on the raw
                                // storage text, whose in-band separators made
                                // every multi-element array "invalid" and
                                // every empty assoc "invalid" too (rubash#1147:
                                // `${!assoc[@]:-d}` errored on an empty assoc
                                // whose t is NULL and proceeds silently, and on
                                // a one-element assoc whose value IS valid).
                                // An array with no elements yields no t at all;
                                // a scalar base yields its value as the sole
                                // element.
                                let element_values = if is_marked_var(
                                    &self.shell_state.env_vars,
                                    ASSOC_VARS,
                                    base,
                                ) {
                                    self.parameter_array_storage(base).map(|storage| {
                                        assoc_hash_ordered_values(
                                            &storage,
                                            assoc_nbuckets(&self.shell_state.env_vars, base),
                                        )
                                    })
                                } else if is_array_storage(value) {
                                    Some(array_values(value))
                                } else {
                                    None
                                };
                                let t = match element_values {
                                    Some(values) if !values.is_empty() => Some(values.join(" ")),
                                    Some(_) => None,
                                    None => Some(value.clone()),
                                };
                                if let Some(t) = t {
                                    if !Self::is_valid_indirect_target(&t) {
                                        return (
                                            Some((t, "invalid variable name".to_string(), 1)),
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // `${ command; }` is not Bash command substitution. Rubash also
            // supports the distinct `${| command; }` current-shell form, so
            // reject only the whitespace-led form as a bad substitution.
            if inner.chars().next().is_some_and(char::is_whitespace)
                && !word_contains_current_shell_command_substitution(word)
            {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU subst.c:10053 parameter_brace_expand ->
            // valid_brace_expansion_word (subst.c:7583): the extracted
            // parameter name must be all digits, a single special
            // parameter, a valid array reference, or an identifier —
            // anything else (`${-x}`, `${(M)y}`, `${1a}`) is the
            // subst.c:10276-10288 `bad substitution` default reported
            // with the whole word being expanded. The real expansion
            // applies the same gate (expand_word.rs
            // braced_name_is_bad_substitution); the scan needs it so a
            // bad substitution inside an operator word part surfaces as
            // the INNER error — GNU's expand_string longjmps out of
            // parameter_brace_expand_error (subst.c:8224-8228) before the
            // outer `name: word` report can run (rubash#3502:
            // `${v:?${-x}}` prints only `${-x}: bad substitution`,
            // never `v: `). The scan may only emit that verdict when it
            // coincides with the real expansion's — same name judgment,
            // same display word, same error class (rubash#3864); where
            // it cannot, the check defers and the real expansion reports
            // (see scan_bad_substitution_defers_to_expansion).
            if !self.scan_bad_substitution_defers_to_expansion(word, inner)
                && crate::executor::expand_word::braced_name_is_bad_substitution(inner)
            {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            if let Some((name, message, require_non_empty)) =
                parse_parameter_error_operator(inner, self.posix_mode_enabled())
            {
                // rubash#2595/#2762: the verdict comes from the scan's
                // in-order simulated walk (or the pure probe), not from
                // an evaluating fetch — a command substitution inside
                // the tested subscript must execute exactly once, in
                // the real expansion (subst.c:9777 single fetch).
                match self.scan_question_is_error(name, require_non_empty) {
                    QuestionOutcome::NoError => {}
                    QuestionOutcome::ProvisionalPending => {
                        // Pure (pipeline-admission) mode: count the
                        // span as pending without evaluating anything
                        // — not even its message word.
                        let message = if require_non_empty {
                            "parameter null or not set".to_string()
                        } else {
                            "parameter not set".to_string()
                        };
                        return (
                            Some((
                                parameter_error_display_name(name, quote_aware),
                                message,
                                Self::FATAL_PARAMETER_EXPANSION_STATUS,
                            )),
                            false,
                        );
                    }
                    QuestionOutcome::Error => {
                        // GNU subst.c:8216-8230 parameter_brace_expand_error
                        // expands the message word (expand_string) before it
                        // reports; a `:?` failure inside that word is itself
                        // fatal, pre-empts the outer report, and names the
                        // INNER variable (rubash#2343: `${a:?${b:?inner}}`
                        // reports `b: inner`, never `a: inner`).
                        if !message.is_empty() {
                            let op = if require_non_empty { ":?" } else { "?" };
                            let raw_msg_info = raw_inner_info.and_then(|(raw_body, in_double)| {
                                split_once_outside_subscript_str(raw_body, op)
                                    .map(|(_, raw_msg)| (raw_msg, in_double))
                            });
                            if let Some(nested) =
                                self.scan_nested_raw_word(message, raw_msg_info, quote_aware)
                            {
                                return (Some(nested), false);
                            }
                        }
                        let message = if message.is_empty() {
                            if require_non_empty {
                                "parameter null or not set".to_string()
                            } else {
                                "parameter not set".to_string()
                            }
                        } else {
                            // rubash#3260: the `:?` message is display text,
                            // not a value — GNU subst.c:8216
                            // parameter_brace_expand_error expands the word
                            // (expand_string, quote removal included) and
                            // reports the plain text. `expand_parameter_word`
                            // keeps quoted whitespace behind the IFS_GLUE
                            // carrier for field splitting, so the message
                            // must go through the sanctioned visible-text
                            // decoder before it is reported, or the carrier
                            // leaks into the diagnostic (`e\x1c f`).
                            crate::locale::decode_to_visible_text(
                                &self.expand_parameter_word(message),
                            )
                        };
                        // GNU subst.c:8221 parameter_brace_expand_error →
                        // expand_wdesc_fatal (FORCE_EOF): `${x?}`/`${x:?}` abort
                        // the whole noninteractive script; subshell, pipeline,
                        // and command-substitution boundaries contain it.
                        return (
                            Some((
                                parameter_error_display_name(name, quote_aware),
                                message,
                                Self::FATAL_PARAMETER_EXPANSION_STATUS,
                            )),
                            false,
                        );
                    }
                }
            }
            // GNU subst.c parameter_brace_expand: the word of a `-`/`+`/`=`
            // family operator is expanded (parameter_brace_expand_rhs)
            // exactly when the operator selects it, and a failure inside
            // that word — a nested `${inner:?msg}` above all — is fatal
            // and reported for the inner parameter (rubash#2343:
            // `${a:-${b:?inner}}` with a unset reports `b: inner` and
            // aborts; it never yields the message text as a value).
            if let Some(nested) =
                self.nested_operator_word_error(inner, raw_inner_info, quote_aware)
            {
                return (Some(nested), false);
            }
            // rubash#3225: the scan parse must not probe through the
            // reporting element fetch (parse_parameter_substring's NULL
            // probe printed `bad array subscript` twice here before the
            // real expansion printed it once) — the scan twin derives
            // NULL-ness from the non-evaluating pre-scan probe, exactly
            // like the verdict arm below already does.
            if let Some((name, offset, Some(length))) =
                self.parse_parameter_substring_for_scan(inner)
            {
                // GNU parameter_brace_find_indir (subst.c:7839-7881): a
                // `!src` operand resolves t = the parameter the source's
                // value names, and verify_substring_values runs on THAT
                // parameter's value and type — not on the raw `!src`
                // spelling (rubash#4447: the scan's fetch of `!src` itself
                // is always unset, so a negative length silently clamped
                // in the expansion; `${!y:1:-6}` with y=x must error
                // exactly like `${x:1:-6}`). An unresolvable or invalid
                // target (`a b c: invalid variable name` is that arm's own
                // diagnostic) never reaches the substring verdict.
                let verdict_name = match self.indirect_parameter_body(name) {
                    Some(body) if !body.is_empty() => self
                        .indirect_holder_target_name(body)
                        .filter(|target| Self::is_valid_indirect_target(target)),
                    _ => Some(name.to_string()),
                };
                // The parse's offset bounds check ran on the RAW name, so a
                // `!src` operand reaches the verdict with its offset
                // unnormalized. The offset precondition therefore rides
                // ONLY on the unconditional-error legs below, where the
                // bound comes from storage (positional/array element
                // counts, no evaluating fetch): an out-of-range offset
                // returns -1 BEFORE the length is examined (subst.c:8459;
                // `${!y: -9:-1}` on y="arr[@]" is empty, not an error).
                // Direct forms were already normalized to the
                // (0, Some(0)) sentinel by the parse, and the scalar legs
                // need no gate at all — parameter_substring_start's None
                // answer already keeps has_negative_result false out of
                // range. No fetch happens outside `length < 0`: a probe
                // that evaluates (and reports) for every parsed substring
                // would multiply the real expansion's single diagnostic
                // (rubash#3225).
                if let Some(verdict_name) = verdict_name {
                    if length < 0 {
                        // GNU subst.c:8395 verify_substring_values, reached from
                        // parameter_brace_substring (subst.c:9050) only when the
                        // parameter's value is non-NULL: a negative length is an
                        // unconditional error for VT_POSPARMS (@/*) and for
                        // VT_ARRAYVAR. The [@]/[*] spelling alone does NOT make
                        // the operand an array — get_var_and_type resolves a
                        // scalar base to VT_VARIABLE, so the length is adjusted
                        // by the string length and errors only when the adjusted
                        // end still precedes the start (rubash#1600). An unset
                        // base (either spelling) and an array with no elements
                        // take parameter_brace_substring's early NULL return and
                        // never error.
                        let is_invalid = if self.indirect_parameter_body(name).is_some() {
                            // rubash#4447 follow-up: a `!src` operand is
                            // adjudicated through the indirect scan — the
                            // source's nameref arm judges the TARGET NAME's
                            // length (GNU `${!r:0:-2}` on r->s errors against
                            // len("s")=1 because `${!r}` expands to the name
                            // `s`, subst.c:7883-7955), while plain holders
                            // recurse to the target's own value/type rules.
                            self.substring_negative_length_is_invalid(name, offset, length)
                        } else {
                            let array_form_base = verdict_name
                                .strip_suffix("[@]")
                                .or_else(|| verdict_name.strip_suffix("[*]"));
                            if matches!(verdict_name.as_str(), "@" | "*") {
                                !self.substring_offset_out_of_range(&verdict_name, offset)
                            } else if let Some(base) = array_form_base {
                                // GNU find_variable follows namerefs
                                // (rubash#4447): `declare -n r=x` judges the
                                // RESOLVED base's value/type, never the cell
                                // text — the cell text made `${r[@]:1:-1}`
                                // false-error against a scalar target.
                                let resolved_base = match self.nameref_resolution(base) {
                                    NamerefResolution::Target(target) => Some(target),
                                    NamerefResolution::NotNameref => Some(base.to_string()),
                                    // An unresolvable chain reads NULL:
                                    // parameter_brace_substring's early NULL
                                    // return never reaches the verdict.
                                    NamerefResolution::Unresolved
                                    | NamerefResolution::Circular
                                    | NamerefResolution::MaxDepth => None,
                                };
                                match resolved_base {
                                    None => false,
                                    Some(resolved_base) => {
                                        let resolved_name = format!(
                                            "{resolved_base}{}",
                                            &verdict_name[base.len()..]
                                        );
                                        if self.parameter_is_array_variable(&resolved_base) {
                                            // VT_ARRAYVAR: the offset must first
                                            // resolve in range (storage-count
                                            // bound, no evaluating fetch), then
                                            // the error fires exactly when the
                                            // array has elements (its operator
                                            // value is Some).
                                            !self.substring_offset_out_of_range(
                                                &resolved_name,
                                                offset,
                                            ) && self
                                                .parameter_operator_value(&resolved_name)
                                                .is_some()
                                        } else {
                                            // Scalar (or unset) base under [@]/[*]:
                                            // VT_VARIABLE rules over the base's own value.
                                            self.scan_substring_operand_value(&resolved_base)
                                                .and_then(|value| value)
                                                .is_some_and(|value| {
                                                    parameter_substring_has_negative_result(
                                                        value.chars().count(),
                                                        offset,
                                                        length,
                                                    )
                                                })
                                        }
                                    }
                                }
                            } else {
                                // rubash#2527: same single-fetch discipline as
                                // nested_operator_word_error — a subscripted
                                // element name is answered by the pure probe,
                                // never by an evaluating fetch the real
                                // expansion would repeat. rubash#2762: the
                                // probe is simulation-aware. rubash#4447: a
                                // nameref operand resolves through
                                // find_variable, so the verdict sees the
                                // target's value length, not the cell text.
                                self.scan_substring_operand_value(&verdict_name)
                                    .and_then(|value| value)
                                    .is_some_and(|value| {
                                        parameter_substring_has_negative_result(
                                            crate::executor::expand_braced_indices::parameter_char_length(
                                                &value,
                                            ),
                                            offset,
                                            length,
                                        )
                                    })
                            }
                        };
                        if is_invalid {
                            // GNU subst.c:8487/8502 reports the RAW length
                            // slice (text after the separator colon, verbatim)
                            // in this diagnostic, not the evaluated number:
                            // `${arr[@]: 1: -1}` reads ` -1: substring
                            // expression < 0` with the leading blank kept
                            // (rubash#2713). The evaluated value remains the
                            // fallback for any shape the raw split cannot see.
                            let display = Self::parameter_substring_raw_length_text(inner)
                                .map(str::to_string)
                                .unwrap_or_else(|| length.to_string());
                            return (
                                Some((display, "substring expression < 0".to_string(), 1)),
                                false,
                            );
                        }
                    }
                }
            }
            // rubash#2762: record a `:=` / `=` bind this fragment
            // applied, after its own arms (a nested `:?` inside the
            // operator word still sees the pre-bind value) — later
            // fragments of the same walk are adjudicated against the
            // evolved state.
            self.scan_record_assignment(inner);
            scan_in_double = advance_scan_double_quote_state(&rest[..start], scan_in_double);
            rest = &after_start[end + 1..];
        }
        (None, false)
    }

    /// Byte length of the balanced `open`/`close` group whose opener sits at
    /// `text[0]` (quote-aware), opener excluded from the count; `None` when
    /// the group never closes.
    fn balanced_group_span(text: &str, open: char, close: char) -> Option<usize> {
        let mut depth = 1usize;
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        for (offset, ch) in text.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if single {
                if ch == '\'' {
                    single = false;
                }
                continue;
            }
            if double {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    double = false;
                }
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '\'' => single = true,
                '"' => double = true,
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(offset + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Leading P_ARITH unit span (`$((...))` / `$[...]`), quote-aware with
    /// balanced delimiters. `None` when the word does not start with an
    /// arithmetic unit; `Some(len)` covers the whole unit, and an
    /// unterminated unit covers the rest of the word.
    fn arithmetic_unit_prefix_span(word: &str) -> Option<usize> {
        let (open, close, body) = if word.starts_with("$((") {
            ('(', ')', 3)
        } else if word.starts_with("$[") {
            ('[', ']', 2)
        } else {
            let stripped = word.strip_prefix("((")?;
            // A command-position `((` word is parse_dparen's arithmetic
            // command when the inner group closes directly before `)` (GNU
            // accepts the arithmetic reading only then) or when the group
            // never closes at all (the arith reading is still pending at
            // EOF); the nested-subshell reinterpretation keeps `${` live.
            if let Some(span) = Self::balanced_group_span(stripped, '(', ')') {
                if word[2 + span..].starts_with(')') {
                    return Some(2 + span + 1);
                }
                return None;
            }
            return Some(word.len());
        };
        let mut depth = 1usize;
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        for (offset, ch) in word[body..].char_indices() {
            let index = body + offset;
            if escaped {
                escaped = false;
                continue;
            }
            if single {
                if ch == '\'' {
                    single = false;
                }
                continue;
            }
            if double {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    double = false;
                }
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '\'' => single = true,
                '"' => double = true,
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index + ch.len_utf8());
                    }
                }
                _ => {}
            }
        }
        Some(word.len())
    }

    /// rubash#319 companion to `nounset_unbound_parameter`: the same
    /// left-to-right walk, but the command-substitution bodies passed on
    /// the way (and backtick bodies) are returned alongside the unbound
    /// hit, so the caller can execute them before reporting the fatal —
    /// GNU's expand_word_internal (subst.c:11229) forks each comsub as the
    /// walk reaches it, so a child's stderr output precedes a later
    /// `unbound variable` diagnostic.
    pub(in crate::executor) fn nounset_unbound_parameter_with_comsubs(
        &self,
        word: &str,
    ) -> (Option<String>, Vec<String>) {
        let chars: Vec<char> = word.chars().collect();
        let mut comsubs = Vec::new();
        let mut index = 0usize;
        while index < chars.len() {
            let ch = chars[index];
            index += 1;
            if ch == DATA_DOLLAR {
                continue;
            }
            if ch == '`' {
                // Backtick command substitution: same forked-child nounset
                // boundary as `$( ... )` (GNU subst.c:7143 handles both
                // spellings). Collect the body for ordered execution and
                // never look inside (rubash#307).
                let mut body = String::new();
                while index < chars.len() {
                    let body_ch = chars[index];
                    index += 1;
                    if body_ch == '\\' {
                        if index < chars.len() {
                            body.push(chars[index]);
                            index += 1;
                        }
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                    body.push(body_ch);
                }
                comsubs.push(body);
                continue;
            }
            if ch != '$' {
                continue;
            }

            match chars.get(index).copied() {
                Some('{') => {
                    index += 1;
                    let mut name = String::new();
                    while index < chars.len() {
                        let name_ch = chars[index];
                        index += 1;
                        if name_ch == '}' {
                            break;
                        }
                        // rubash#3540: a comsub inside the braced text (an
                        // array subscript, an operator word) is still
                        // forked by expand_word_internal's walk before the
                        // nounset fatal reports — collect its body in
                        // order so the caller runs it for side effects.
                        if name_ch == '`' {
                            name.push(name_ch);
                            let mut body = String::new();
                            while index < chars.len() {
                                let body_ch = chars[index];
                                index += 1;
                                name.push(body_ch);
                                if body_ch == '\\' {
                                    if index < chars.len() {
                                        name.push(chars[index]);
                                        index += 1;
                                    }
                                    continue;
                                }
                                if body_ch == '`' {
                                    break;
                                }
                                body.push(body_ch);
                            }
                            comsubs.push(body);
                            continue;
                        }
                        if name_ch == '$' && chars.get(index).copied() == Some('(') {
                            name.push(name_ch);
                            name.push('(');
                            index += 1;
                            let mut depth = 1usize;
                            let mut body = String::new();
                            while index < chars.len() {
                                let body_ch = chars[index];
                                index += 1;
                                name.push(body_ch);
                                if body_ch == '\\' {
                                    if index < chars.len() {
                                        name.push(chars[index]);
                                        index += 1;
                                    }
                                    continue;
                                }
                                if body_ch == '(' {
                                    depth += 1;
                                } else if body_ch == ')' {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                body.push(body_ch);
                            }
                            comsubs.push(body);
                            continue;
                        }
                        name.push(name_ch);
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return (Some(reported), comsubs);
                    }
                    // niubash#993 §1: a `:=`/`=` fragment the walk just
                    // passed binds before the walk reaches the next
                    // fragment (subst.c:7966 parameter_brace_expand_rhs)
                    // — record it like the `${...}` error walk does at
                    // `scan_record_assignment`, so a later `$name` is
                    // adjudicated against the evolved state.
                    self.scan_record_assignment(&name);
                }
                Some(first) if first.is_ascii_digit() => {
                    index += 1;
                    let digit = first.to_digit(10).unwrap_or(0) as usize;
                    if digit > 0
                        && self
                            .shell_state
                            .positional_window()
                            .get(digit - 1)
                            .is_none()
                    {
                        return (Some(format!("${first}")), comsubs);
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while index < chars.len() && is_shell_name_char(chars[index]) {
                        name.push(chars[index]);
                        index += 1;
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return (Some(reported), comsubs);
                    }
                }
                Some('?') | Some('$') | Some('@') | Some('*') | Some('#') | Some('-') => {
                    index += 1;
                }
                Some('!') => {
                    index += 1;
                    if self.shell_state.last_background_pid.is_none() {
                        return (Some(String::from("$!")), comsubs);
                    }
                }
                Some('(') => {
                    index += 1;
                    if chars.get(index).copied() == Some('(') {
                        // `$(( ... ))` arithmetic is evaluated in the PARENT
                        // (no fork), at this walk position: its expansion
                        // phase's `$` reads, then its evalexp reads
                        // (rubash#3498, see nounset_arith_expansion_verdict).
                        if let Some((body, end)) = arith_expansion_body_at(&chars, index - 1) {
                            let (unbound, bodies) = self.nounset_arith_expansion_verdict(&body);
                            comsubs.extend(bodies);
                            if unbound.is_some() {
                                return (unbound, comsubs);
                            }
                            index = end;
                        }
                        continue;
                    }
                    // `$( ... )` command substitution: collect the balanced
                    // body for ordered execution; the child's own nounset
                    // check never leaks to this word (rubash#307).
                    let mut depth = 1usize;
                    let mut single = false;
                    let mut double = false;
                    let mut body = String::new();
                    while index < chars.len() {
                        let body_ch = chars[index];
                        index += 1;
                        if !single && body_ch == '\\' {
                            if index < chars.len() {
                                body.push(chars[index]);
                                index += 1;
                            }
                            continue;
                        }
                        if !double && body_ch == '\'' {
                            single = !single;
                        } else if !single && body_ch == '"' {
                            double = !double;
                        } else if !single && !double && body_ch == '(' {
                            depth += 1;
                        } else if !single && !double && body_ch == ')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        body.push(body_ch);
                    }
                    comsubs.push(body);
                }
                _ => {}
            }
        }
        (None, comsubs)
    }

    /// The variable state an arithmetic verdict must judge against at
    /// this point of the scan walk: the live table, the scan's
    /// deferred subscript writes, and the simulated bindings the walk
    /// has recorded so far, applied in that order. GNU performs ONE
    /// left-to-right walk (subst.c:13219 expand_word_list_internal ->
    /// subst.c:11229 expand_word_internal), and each `$((...))` is
    /// expanded and evaluated as the walk reaches it (subst.c:10868
    /// expand_arith_string, subst.c:10877 evalexp) against every bind
    /// the walk has already made — a verdict taken against the
    /// pre-command table alone traps a name an earlier unit of the
    /// same command legitimately bound (rubash#3563 rows 2-3, the
    /// arith-to-arith face: `echo $(( j=2 )) $(( j+1 ))` prints
    /// `2 3`). Simulated element records land on the storage of their
    /// base (assoc entries by key, indexed entries by literal index —
    /// a scalar base converts, as an element assignment converts it
    /// in GNU); a record whose subscript text this pass cannot
    /// resolve (`${a[$k]:=}`) is not materialized — no verdict body
    /// can reference it either, since a body holding `$` gets no
    /// verdict — and stays answered by the simulated table alone.
    fn scan_evolved_env_vars(&self) -> crate::shell::var_table::VarTable {
        let mut env =
            crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
                &self.shell_state.env_vars,
            )
            .into_owned();
        let records = crate::executor::expand_braced_indices::scan_sim_snapshot();
        if records.is_empty() {
            return env;
        }
        use crate::executor::expand_braced_indices::ScanSimValue;
        // Bare-name records first, element records second: an element
        // record is the more specific statement about its cell (the
        // precedence scan_sim_value applies), so it lands on top of
        // any whole-name record for its base.
        let mut elements: Vec<(&String, &ScanSimValue)> = Vec::new();
        for (name, value) in &records {
            if parse_array_subscript(name).is_some() {
                elements.push((name, value));
                continue;
            }
            match value {
                ScanSimValue::Exact(bound) => {
                    env.insert(name.clone(), bound.clone());
                }
                ScanSimValue::SetUnknown => {
                    // Bound, value unknown to the scan: the entry must
                    // exist so a read does not trap; the empty value
                    // stands in for the unknowable one.
                    if env.get(name).is_none() {
                        env.insert(name.clone(), String::new());
                    }
                }
            }
        }
        for (name, value) in elements {
            let Some((base, key)) = parse_array_subscript(name) else {
                continue;
            };
            if key == "@" || key == "*" {
                continue;
            }
            let bound = match value {
                ScanSimValue::Exact(bound) => bound.clone(),
                ScanSimValue::SetUnknown => String::new(),
            };
            if is_marked_var(&env, ASSOC_VARS, base) {
                let mut entries = crate::executor::assignment_helpers::assoc_entries(
                    env.get(base).map(String::as_str).unwrap_or(""),
                );
                if let Some(slot) = entries.iter_mut().find(|(prior, _)| prior.as_str() == key) {
                    slot.1 = bound;
                } else {
                    entries.push((key.to_string(), bound));
                }
                env.insert(
                    base.to_string(),
                    crate::executor::assignment_helpers::format_assoc_storage(entries),
                );
            } else if let Some(index) =
                clean_integer_literal_subscript(key).and_then(|raw| usize::try_from(raw).ok())
            {
                let mut entries = crate::executor::arrays::indexed_array_entries(
                    env.get(base).map(String::as_str).unwrap_or(""),
                );
                entries.insert(index, bound);
                env.insert(
                    base.to_string(),
                    crate::executor::arrays::format_indexed_array_storage(entries),
                );
            }
        }
        env
    }

    /// rubash#3498: the nounset verdict of one `$((body))` the word
    /// pre-scan reaches. GNU expands the arithmetic text first
    /// (subst.c:3981 expand_arith_string — its `$` reads trap at
    /// param_expand's `unbound_variable:` label, with indexed subscripts
    /// expanded in an unquoted context, subst.c:11147) and then
    /// evaluates it (expr.c:1190-1216 expr_streval traps a bare unset
    /// name), both before the walk moves on to the next word. Returns
    /// the trapped name (if any) plus the comsub bodies met on the way.
    fn nounset_arith_expansion_verdict(&self, body: &str) -> (Option<String>, Vec<String>) {
        let body = self
            .first_unbound_array_len_offset(body)
            .map_or(body, |cutoff| &body[..cutoff]);
        let reads = crate::executor::arithmetic::arith_body_expansion_reads(body);
        let (unbound, bodies) = self.nounset_unbound_parameter_with_comsubs(&reads);
        if unbound.is_some() {
            return (unbound, bodies);
        }
        // Judge against the walk's evolved state, not the pre-command
        // table: an earlier `$((...))` of this same command may have
        // bound the very name this body reads (scan_evolved_env_vars).
        let overlaid = self.scan_evolved_env_vars();
        let (trap, writes) =
            crate::executor::arithmetic::arith_body_nounset_verdict(body, &overlaid);
        if trap.is_none() {
            // GNU's walk binds as it expands (subst.c:11229), so the
            // body's assignments are bound for every later word of this
            // command — record them in the simulated bindings the same
            // way `scan_record_assignment` records a `${...:=}` bind
            // (rubash#3563 rows 2-3: `echo $(( k=1 )) $k` prints `1 1`,
            // `echo $(( h[k]=4 )) ${h[k]}` prints `4 4`).
            for (name, value) in &writes {
                self.scan_sim_record_arith_write(name, value, &overlaid);
            }
        }
        (trap, bodies)
    }

    /// Record one arithmetic-body write in the scan's simulated
    /// bindings. Array writes are recorded per changed ELEMENT under
    /// the full `name[key]` spelling — the shape `scan_sim_value`
    /// answers element reads from (and the shape `scan_record_assignment`
    /// records for `${name[key]:=}`) — never under the bare array name:
    /// a base entry would answer element 0 of an indexed array from the
    /// whole-array serialization. Scalar writes record under the name.
    fn scan_sim_record_arith_write(
        &self,
        name: &str,
        after: &str,
        env_vars: &crate::shell::var_table::VarTable,
    ) {
        use crate::executor::expand_braced_indices::ScanSimValue;
        let before = env_vars.get(name).map(String::as_str).unwrap_or("");
        if is_marked_var(env_vars, ASSOC_VARS, name) {
            let before_entries = crate::executor::assignment_helpers::assoc_entries(before);
            for (key, value) in crate::executor::assignment_helpers::assoc_entries(after) {
                let prior = before_entries
                    .iter()
                    .find(|(prior_key, _)| *prior_key == key)
                    .map(|(_, prior_value)| prior_value);
                if prior != Some(&value) {
                    crate::executor::expand_braced_indices::scan_sim_record(
                        format!("{name}[{key}]"),
                        ScanSimValue::Exact(value),
                    );
                }
            }
        } else if self.parameter_is_array_variable(name) {
            let before_entries = crate::executor::arrays::indexed_array_entries(before);
            for (index, value) in crate::executor::arrays::indexed_array_entries(after) {
                if before_entries.get(&index) != Some(&value) {
                    crate::executor::expand_braced_indices::scan_sim_record(
                        format!("{name}[{index}]"),
                        ScanSimValue::Exact(value),
                    );
                }
            }
        } else {
            crate::executor::expand_braced_indices::scan_sim_record(
                name.to_string(),
                ScanSimValue::Exact(after.to_string()),
            );
        }
    }

    /// Boundness of the parameter an indirect source names (GNU
    /// subst.c:10164 check_unbound_variable over the find_indir target).
    /// A numeric target names a POSITIONAL parameter, whose boundness is
    /// the positional window (index 0 is `$0`, which always exists), not
    /// the variable table — `${!i}` with i holding a positional index
    /// (bats' bats_all_in loop over "$@", lib/bats-core/common.bash) must
    /// not report `!i` for an in-window index, and must still report it
    /// past the window (rubash#2212).
    fn indirect_target_parameter_is_bound(&self, target: &str) -> bool {
        if let Some((tbase, tsub)) = parse_array_subscript(target) {
            if tsub == "@" || tsub == "*" {
                true
            } else if self.is_assoc_parameter_array(tbase) {
                let key = self.assoc_subscript_key(tsub);
                self.parameter_array_storage(tbase)
                    .and_then(|storage| assoc_value_at(&storage, &key))
                    .is_some()
            } else {
                !self.nounset_indexed_element_absent(tbase, tsub)
            }
        } else if let Ok(index) = target.parse::<usize>() {
            index == 0
                || self
                    .shell_state
                    .positional_window()
                    .get(index - 1)
                    .is_some()
        } else {
            self.nounset_variable_bound(target)
        }
    }

    pub(in crate::executor) fn nounset_unbound_parameter(&self, word: &str) -> Option<String> {
        let mut chars = word.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == DATA_DOLLAR {
                continue;
            }
            if ch == '`' {
                // Backtick command substitution: same forked-child nounset
                // boundary as `$( ... )` (GNU subst.c:7143 command_substitute
                // handles both spellings; probe p5: `echo `echo $U`` prints
                // an empty substitution and the script continues). Skip the
                // whole body — backslash-escaped backticks included — so the
                // parent scan never fires on the child's variables
                // (rubash#307).
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch != '$' {
                continue;
            }

            match chars.peek().copied() {
                Some('{') => {
                    chars.next();
                    let mut name = String::new();
                    for name_ch in chars.by_ref() {
                        if name_ch == '}' {
                            break;
                        }
                        name.push(name_ch);
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return Some(reported);
                    }
                    // niubash#993 §1: a `:=`/`=` fragment the walk just
                    // passed binds before the walk reaches the next
                    // fragment (subst.c:7966 parameter_brace_expand_rhs)
                    // — record it like the `${...}` error walk does at
                    // `scan_record_assignment`, so a later `$name` is
                    // adjudicated against the evolved state.
                    self.scan_record_assignment(&name);
                }
                Some(first) if first.is_ascii_digit() => {
                    chars.next();
                    let index = first.to_digit(10).unwrap_or(0) as usize;
                    if index > 0
                        && self
                            .shell_state
                            .positional_window()
                            .get(index - 1)
                            .is_none()
                    {
                        return Some(format!("${first}"));
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while let Some(name_ch) = chars.peek().copied() {
                        if !is_shell_name_char(name_ch) {
                            break;
                        }
                        chars.next();
                        name.push(name_ch);
                    }
                    // Route through the braced check so the nounset test
                    // follows nameref chains to their final target
                    // (nameref25.sub: $r0 with r0->b unset is unbound).
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return Some(reported);
                    }
                }
                Some('?') | Some('$') | Some('@') | Some('*') | Some('#') | Some('-') => {
                    chars.next();
                }
                Some('!') => {
                    // GNU subst.c param_expand case '!' (10533-10550): a
                    // BARE `$!` with no asynchronous pid reports uerror =
                    // "$" + '!' — the diagnostic name carries the sigil
                    // (`$!: unbound variable`, rubash#290), exactly like
                    // the bare `$1`..`$9` arm above (uerror at 10489).
                    // The BRACED `${!}` form is different: it goes through
                    // parameter_brace_expand (10163-10170), whose
                    // err_unboundvar(name) has no `$` — that path is
                    // nounset_braced_parameter_is_unbound and stays "!"
                    // (posixexp1).
                    chars.next();
                    if self.shell_state.last_background_pid.is_none() {
                        return Some(String::from("$!"));
                    }
                }
                Some('(') => {
                    chars.next();
                    if chars.peek().copied() == Some('(') {
                        // `$(( ... ))` is arithmetic expansion, evaluated in
                        // the PARENT (no fork): an unbound name inside is a
                        // parent-side fatal error (GNU expr.c expr_streval;
                        // probe p3: `x=$(($U))' under set -u exits the
                        // script with 1), judged at this walk position
                        // (rubash#3498, see nounset_arith_expansion_verdict).
                        let mut span = vec!['('];
                        span.extend(chars.clone());
                        if let Some((body, end)) = arith_expansion_body_at(&span, 0) {
                            let (unbound, _bodies) = self.nounset_arith_expansion_verdict(&body);
                            if unbound.is_some() {
                                return unbound;
                            }
                            for _ in 1..end {
                                chars.next();
                            }
                        }
                        continue;
                    }
                    // `$( ... )` command substitution: GNU forks
                    // (subst.c:7143 command_substitute -> the child's
                    // parse_and_execute does the nounset check), so an
                    // unbound variable in the body ends only the forked
                    // substitution — the parent word keeps expanding
                    // (rubash#307: `x=$(echo $U)' continues, assignment
                    // takes the comsub status). The parent scan must treat
                    // the whole span as a unit and never look inside — skip
                    // it balanced and quote-aware, like the byte-index
                    // comsub skipper in next_quoted_parameter_expansion_start.
                    let mut depth = 1usize;
                    let mut single = false;
                    let mut double = false;
                    while let Some(body_ch) = chars.next() {
                        match body_ch {
                            '\\' if !single => {
                                chars.next();
                            }
                            '\'' if !double => single = !single,
                            '"' if !single => double = !double,
                            '(' if !single && !double => depth += 1,
                            ')' if !single && !double => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some(_) | None => {}
            }
        }
        None
    }

    /// GNU subst.c check_unbound_variable / parameter_brace_expand: under
    /// nounset, decide whether the parameter inside `${...}` (or a bare
    /// `$name`) is unbound and, if so, which name GNU reports in the
    /// `unbound variable` diagnostic. An array-element reference evaluates
    /// its subscript arithmetically before the element check, so an unset
    /// name inside the subscript reports that name even when the array
    /// itself is unset (nameref25.sub ok 4 reports `k`, not `r` or `a[k]`).
    /// rubash#1168: for a `${subject<op>word}` fragment whose operator is
    /// `-`/`=`/`+` (either `:`-prefixed or bare), decide whether GNU
    /// would expand `word` at all, and if so scan it for unbound
    /// references with the ordinary word scanner. Branch conditions follow
    /// subst.c parameter_brace_expand check_nullness: the `:` forms test
    /// unset-or-null, the bare forms test unset only; `-`/`=` expand the
    /// word when the test FAILS the subject, `+` when it passes.
    fn nounset_operator_word_unbound(
        &self,
        brace_core: &str,
        operator_tail: &str,
    ) -> Option<String> {
        let (colon, op, word) = if let Some(rest) = operator_tail.strip_prefix(':') {
            (true, rest.as_bytes().first().copied()?, &rest[1..])
        } else {
            (
                false,
                operator_tail.as_bytes().first().copied()?,
                &operator_tail[1..],
            )
        };
        if !matches!(op, b'-' | b'=' | b'+') || word.is_empty() {
            return None;
        }
        let subject = &brace_core[..parameter_reference_len(brace_core)];
        // niubash#993 §1: the subject's set/null verdict is judged
        // against the simulated walk first — an earlier `:=`/`=`
        // fragment already bound it by the time this fragment is
        // reached (subst.c:7966 parameter_brace_expand_rhs). A
        // set-unknown simulation settles the `:`-less tests outright
        // (bound is bound); the colon forms need the null-ness the
        // simulation cannot promise, so they scan nothing — a false
        // skip heals at the real expansion while a false scan is a
        // fatal GNU never raises. An undecidable probe keeps the
        // pre-command fetch, the verdict today's scan used.
        let value = match self.scan_error_value(subject) {
            ScanValue::Set(value) => Some(value),
            ScanValue::Unset => None,
            ScanValue::SetUnknown => {
                if colon {
                    return None;
                }
                if op == b'+' {
                    return self.nounset_unbound_parameter(word);
                }
                return None;
            }
            ScanValue::Undecidable => self.parameter_operator_value(subject),
        };
        let word_expanded = match op {
            b'-' | b'=' => {
                if colon {
                    value.as_deref().is_none_or(|v| v.is_empty())
                } else {
                    value.is_none()
                }
            }
            _ => {
                if colon {
                    value.as_deref().is_some_and(|v| !v.is_empty())
                } else {
                    value.is_some()
                }
            }
        };
        if !word_expanded {
            return None;
        }
        self.nounset_unbound_parameter(word)
    }

    pub(in crate::executor) fn nounset_braced_parameter_is_unbound(
        &self,
        name: &str,
    ) -> Option<String> {
        if let Some(reported) = self.nounset_braced_head_is_unbound(name) {
            return Some(reported);
        }
        self.nounset_braced_operator_word_unbound(name)
    }

    /// GNU subst.c parameter_brace_expand: once the head reference's own
    /// unbound check (subst.c:10170-10180) passes, the words the expansion
    /// ALWAYS evaluates are expanded under the same nounset rule — the
    /// substring offset/length (subst.c:8395 verify_substring_values via
    /// expand_arith_string + param_expand), the patsub pattern and
    /// replacement (subst.c:9387 parameter_brace_patsub), the
    /// prefix/suffix removal patterns, and the casemod pattern. An unset
    /// `$name` inside one reports `name: unbound variable` exactly like a
    /// top-level reference (rubash#1149). The lazy default / assign /
    /// alternate / error words are NOT scanned here: GNU expands them
    /// only when the operator fires on the head's state, which the head
    /// check already adjudicated.
    fn nounset_braced_operator_word_unbound(&self, name: &str) -> Option<String> {
        // The `#` length form owns its tail elsewhere (its remainders are
        // the `$#` parameter's own operators or bad substitutions), and
        // the `!` indirect form's tails are adjudicated by the indir arms
        // of parameter_expansion_error_in_word_context.
        if name.starts_with(['#', '!']) {
            return None;
        }
        if let Some((_, pattern, replacement, _)) = parse_parameter_replacement(name) {
            if let Some(unbound) = self.nounset_unbound_parameter(pattern) {
                return Some(unbound);
            }
            if let Some(unbound) = self.nounset_unbound_parameter(replacement) {
                return Some(unbound);
            }
            return None;
        }
        if let Some((_, _, pattern)) = parse_parameter_case_mod(name) {
            return self.nounset_unbound_parameter(pattern);
        }
        // Single-char special parameters (`@`, `*`) are in OPERATOR_SET,
        // so parameter_reference_len stops at 0 for them; they are their
        // own one-char reference.
        let ref_len = parameter_reference_len(name);
        let ref_len = if ref_len == 0 {
            name.chars().next().map_or(0, |c| c.len_utf8())
        } else {
            ref_len
        };
        let tail = &name[ref_len..];
        if let Some(rest) = tail.strip_prefix(':') {
            if matches!(rest.chars().next(), Some('-' | '=' | '+' | '?')) {
                return None;
            }
            let (offset, length, has_length) =
                crate::executor::parameter_core::split_top_level_colon(rest);
            if let Some(unbound) = self.nounset_unbound_parameter(offset) {
                return Some(unbound);
            }
            if has_length {
                if let Some(unbound) = self.nounset_unbound_parameter(length) {
                    return Some(unbound);
                }
            }
            return None;
        }
        if let Some(pattern) = tail
            .strip_prefix("##")
            .or_else(|| tail.strip_prefix('#'))
            .or_else(|| tail.strip_prefix("%%"))
            .or_else(|| tail.strip_prefix('%'))
        {
            return self.nounset_unbound_parameter(pattern);
        }
        None
    }

    fn nounset_braced_head_is_unbound(&self, name: &str) -> Option<String> {
        if name == "!" {
            // GNU subst.c: the last-background-pid parameter is unset until a
            // background job runs; under nounset it reports an unbound
            // variable (posixexp1).
            return self
                .shell_state
                .last_background_pid
                .is_none()
                .then(|| String::from("!"));
        }

        // GNU subst.c parameter_brace_expand: an indexed-array element
        // reference `a[sub]` evaluates `sub` arithmetically before any
        // operator or element test, so under nounset an unset name inside
        // the subscript reports that name (nameref25.sub: `${a[k]}` and
        // `r->a[k]` with k unset both report `k: unbound variable`, even
        // behind a `:-` operator). Associative subscripts are literal keys
        // and are not evaluated.
        if let Some((abase, sub)) = split_leading_array_ref(name.strip_prefix('#').unwrap_or(name))
        {
            if !self.is_assoc_parameter_array(abase) {
                if let Some(unset) = self.nounset_subscript_unset_name(sub) {
                    return Some(unset);
                }
            }
        }

        // GNU subst.c parameter_brace_expand_indir under nounset:
        // `${!name}` / `${!name@T}` report `!name` when the indirection
        // TARGET is unbound — including a target array whose cell has no
        // elements (check_unbound_variable treats array_cell(v)==0 as
        // unbound for scalar forms; new-exp15 `-uc` runs). An unset
        // indirection source is "invalid indirect expansion" elsewhere,
        // not an unbound diagnostic, and `[@]`/`[*]` list forms (either on
        // the source or produced by the target) are never unbound.
        if let Some(indirect) = name.strip_prefix('!') {
            // rubash#2666: a `@a`/`@A` suffix on the indirection moves the
            // TARGET judgment onto the display-transform rule (any element
            // keeps it bound) — GNU subst.c:8927 parameter_brace_transform
            // admits a NULL value for xc 'a'/'A', and new-exp15.sub line 29
            // `-uc` keeps `${!bar@a}` bound for a sparse `A=([1]=one)`.
            let transform_suffix = indirect
                .strip_suffix("@a")
                .or_else(|| indirect.strip_suffix("@A"));
            let base = transform_suffix.unwrap_or(indirect);
            if base.ends_with("[@]") || base.ends_with("[*]") {
                return None;
            }
            let resolved = self
                .resolved_variable_name(base)
                .unwrap_or_else(|| base.to_string());
            // A positional/special SOURCE (all digits, `#`, `?`, `@`, `*`)
            // has no variable cell of its own: find_indir resolves t from
            // $0 / $# / $? / the positional list (subst.c:7839-7881), and
            // the caller's unbound check (subst.c:10164-10175) still tests
            // the parameter t names and reports the whole `!base`
            // (rubash#3784; GNU 5.3.20: `set -u; BASH_ARGV0=target;
            // echo ${!0}` -> `!0: unbound variable`, status 127).
            if !base.is_empty() && base.chars().all(|c| c.is_ascii_digit())
                || base.len() == 1 && matches!(base, "#" | "?" | "@" | "*")
            {
                let target = self.indirect_holder_target_name(base)?;
                if target.ends_with("[@]") || target.ends_with("[*]") {
                    return None;
                }
                if !Self::is_valid_indirect_target(&target) {
                    return None;
                }
                let bound = if transform_suffix.is_some() {
                    self.nounset_transform_target_bound(&target)
                } else {
                    self.indirect_target_parameter_is_bound(&target)
                };
                return (!bound).then(|| format!("!{base}"));
            }
            // GNU subst.c:7883-7920 parameter_brace_expand_indir + the
            // caller's unbound check at subst.c:10164-10175 — three ordered
            // outcomes for the indirection SOURCE:
            // 1. entry absent (find_variable_last_nameref == 0):
            //    "invalid indirect expansion" fires BEFORE any nounset
            //    check — defer to that scan (return None here);
            // 2. entry exists but declared-unset (bare declare/local):
            //    no indir error, the NULL value leaves the whole expansion
            //    unset, and the caller's err_unboundvar(name) reports the
            //    full `!base` under nounset (WSL 5.3.0: `set -u; declare x;
            //    echo ${!x}` -> `!x: unbound variable`, rubash#529);
            // 3. entry has a value: an invalid target value raises
            //    "invalid variable name" INSIDE parameter_brace_expand_indir
            //    (subst.c:7955-7961) before the caller's unbound check —
            //    defer to that scan too (WSL 5.3.0: `set -u; x=; ${!x}` and
            //    `set -u; x=1bad; ${!x}` both report the VALUE, not `!x`).
            match self.shell_state.env_vars.get(&resolved).cloned() {
                None => {
                    // Outcome 2 only for a declared-unset NON-nameref entry:
                    // a never-set name or an empty-cell / circular nameref
                    // keeps outcome 1 ("invalid indirect expansion" before
                    // any nounset check — variables.c:2070 returns NULL for
                    // an empty-cell nameref even though the entry exists).
                    let plain_entry = matches!(
                        self.nameref_resolution(&resolved),
                        NamerefResolution::NotNameref
                    ) && is_marked_var(
                        &self.shell_state.env_vars,
                        DECLARED_UNSET_VARS,
                        &resolved,
                    );
                    return plain_entry.then(|| format!("!{base}"));
                }
                Some(target) => {
                    if target.ends_with("[@]") || target.ends_with("[*]") {
                        return None;
                    }
                    if !Self::is_valid_indirect_target(&target) {
                        return None;
                    }
                    let bound = if transform_suffix.is_some() {
                        self.nounset_transform_target_bound(&target)
                    } else {
                        self.indirect_target_parameter_is_bound(&target)
                    };
                    return (!bound).then(|| format!("!{base}"));
                }
            }
        }

        // GNU subst.c:9807 parameter_brace_expand: the parameter reference
        // ends at the first `#%^,:-=?+/@}` operator character (string_extract
        // with SX_VARNAME, subst.c:791, skipping well-formed `[...]`
        // subscripts at subst.c:812-818). The unbound check at
        // subst.c:10170-10180 applies only to the substring / patsub /
        // casemod / attribute / `#` / `%` / bare forms — the default,
        // assign and alternate operators (`-`, `=`, `+`, the `:`-prefixed
        // versions) never report unbound, so bail only when the OPERATOR is
        // one of those. A `-`/`=`/`+` inside a pattern after `#`/`%`/`/` is
        // pattern text, not an operator (`${x#[a-]}` still reports x,
        // rubash#311).
        let brace_core = name.strip_prefix('#').unwrap_or(name);
        let operator_tail = &brace_core[parameter_reference_len(brace_core)..];
        let operator_head = operator_tail.as_bytes().first().copied();
        let default_value_operator = matches!(operator_head, Some(b'-') | Some(b'=') | Some(b'+'))
            || (operator_head == Some(b':')
                && matches!(
                    operator_tail.as_bytes().get(1),
                    Some(b'-') | Some(b'=') | Some(b'+') | Some(b'?')
                ));

        // GNU subst.c parameter_brace_expand: the default/assign/
        // alternate operators shield the SUBJECT from the unbound check,
        // but the operator's WORD is a fresh expansion context: when the
        // branch that expands the word is taken, an unbound reference
        // inside it (a bare `$u2` in `${u1:-$u2}`) reports exactly like a
        // top-level one (rubash#1168). A nested `${u2:-deep}` stays
        // shielded by its own operator — the recursive scan applies the
        // same rule per fragment. `:?` is excluded: its word is only
        // expanded on the error path itself.
        if default_value_operator {
            return self.nounset_operator_word_unbound(brace_core, operator_tail);
        }

        if name.is_empty()
            || matches!(name, "#" | "@" | "*" | "?" | "$" | "-" | "0")
            || name.starts_with('!')
            || parse_parameter_error_operator(name, self.posix_mode_enabled()).is_some()
        {
            return None;
        }

        // GNU subst.c parameter_brace_expand: under nounset the attribute
        // transforms ${name@a}/${name@A} report the target as unbound when it
        // has no value, even though the transforms themselves would expand
        // (new-exp15 `-uc` cases; check_unbound_variable precedes
        // string_transform). Run this before the generic `@` bail-out.
        if let Some(stripped) = name.strip_suffix("@a").or_else(|| name.strip_suffix("@A")) {
            // `${arr[@]@a}`/`${arr[*]@a}` expand the element list — like
            // `arr[@]` itself they are never unbound, even when the array
            // has no elements (GNU subst.c:8856 array_transform handles the
            // empty cell without a value check).
            if stripped.ends_with("[@]") || stripped.ends_with("[*]") {
                return None;
            }
            let target = stripped.strip_prefix('!').unwrap_or(stripped);
            let resolved = self
                .resolved_variable_name(target)
                .unwrap_or_else(|| target.to_string());
            // GNU judges the display transforms by the CELL (any element,
            // variables.c:1912 var_isset), not by element 0 — a sparse
            // `A=([1]=one)` stays bound (rubash#2666).
            return (!self.nounset_transform_target_bound(&resolved)).then(|| stripped.to_string());
        }

        // GNU subst.c:10170-10180: `c == '@'` (attribute/transform
        // operator) IS in the unbound-check list, so `${UNSET@Q}` and
        // `${UNSET@[Q]}` report `UNSET`. Only `@` inside the parameter
        // REFERENCE — `[@]`/`[*]` subscripts or @-bearing subscript
        // text — keeps the never-unbound bail (all-element forms are
        // excluded by the `(name[0] == '@' || name[0] == '*') &&
        // name[1] == 0` / all_element_arrayref guard at subst.c:10177).
        let reference_portion = &brace_core[..brace_core.len() - operator_tail.len()];
        if reference_portion.contains('@') {
            return None;
        }

        // GNU subst.c parameter_brace_expand / parameter_brace_expand_length:
        // value-consuming operators (pattern removal, case modification,
        // substitution, and the substring form) require the base parameter's
        // value, so under nounset an unset base reports an unbound variable
        // (posixexp1: the length form printed 0 and the pattern-removal forms
        // printed empty). Default/assign/alternate operators stay excluded
        // above; arrays keep their own semantics.
        let core = name.strip_prefix('#').unwrap_or(name);
        let base_len = core
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .unwrap_or(core.len());
        let base = &core[..base_len];
        if base.len() < core.len() || core.len() != name.len() {
            // GNU subst.c:9935-9951 parameter_brace_expand: every unbound
            // diagnostic for the `${#...}` length form reports `name+1` —
            // the direct route calls err_unboundvar (name+1) (subst.c:9948)
            // and the scalar route rewrites `#name` to `$name` before
            // expanding (subst.c:8353-8357, reported by expand_word_internal
            // subst.c:11023-11027) — so the `#` never appears in the
            // message (`#UNSET` reports `UNSET`, `#1` reports `1`,
            // `#a[0]` reports `a[0]`; issue #200). `core` is `name`
            // unchanged when there is no leading `#`.
            if let Ok(index) = base.parse::<usize>() {
                // GNU err_unboundvar(name) carries the bare reference
                // (`1`, not `1#pat`).
                let reference = &core[..parameter_reference_len(core)];
                return (index > 0
                    && self
                        .shell_state
                        .positional_window()
                        .get(index - 1)
                        .is_none())
                .then(|| reference.to_string());
            }
            if is_shell_name(base) {
                // GNU subst.c:9807: the parameter reference ends at the
                // first `#%^,:-=?+/@}` operator. With an operator tail,
                // the unbound check at subst.c:10170-10180 runs on the
                // PRE-OPERATOR reference only: `${a[5]#z}` checks element
                // 5 and reports `a[5]`, and err_unboundvar(name) reports
                // the bare reference — `${UNSET#pat}` reports `UNSET`,
                // never the pattern text (rubash#311). Without a tail
                // the value/length forms below keep their routes.
                let reference_end = parameter_reference_len(core);
                if reference_end < core.len() {
                    let reference = &core[..reference_end];
                    if let Some((abase, sub)) = parse_array_subscript(reference) {
                        return self.nounset_array_element_unbound(abase, sub, reference);
                    }
                    // GNU subst.c:10170-10180: the attribute-transform
                    // operator (`c == '@'`) IS in the unbound-check list.
                    // The check judges var_is_set == (temp != 0) where the
                    // fetch ran before the transform, so the value-consuming
                    // transforms (`@Q`, `@K`, `@P`, `@E`, `@U` — parameter_
                    // brace_transform subst.c:8927 returns NULL for a NULL
                    // value) keep the element-0 scalar rule: an empty or
                    // sparse array reports unbound for `${A@Q}` exactly like
                    // the scalar form `${A}` (GNU 5.3.20 matrix,
                    // rubash#2666). The display transforms `@a`/`@A` were
                    // routed above by their own branch.
                    let operator_tail = &core[reference_end..];
                    if operator_tail.len() == 2
                        && operator_tail.as_bytes()[0] == b'@'
                        && matches!(
                            operator_tail.as_bytes()[1],
                            b'a' | b'A' | b'K' | b'Q' | b'P' | b'E' | b'U'
                        )
                    {
                        return (!self.nounset_variable_bound(base)).then(|| reference.to_string());
                    }
                    return (!self.scan_sim_says_bound(base)
                        && !self.dynamic_parameter_is_set(base)
                        && !self.shell_state.env_vars.contains_key(base)
                        && self.session_env_var(base).is_none())
                    .then(|| reference.to_string());
                }
                // GNU subst.c: the VALUE form `${a[k]}` is unbound when the
                // element itself does not exist, reporting the full `a[k]`
                // reference (nameref25.sub ok 1 reports `a[k]: unbound
                // variable` for an empty array). The LENGTH form `${#a[k]}`
                // is owned by array_length_reference (subst.c:7488-7519)
                // instead: a real array never reports unbound there — unset
                // elements have length 0 (subst.c:7538-7539 and 7571-7574;
                // `${#a[5]}` with a=(x) and `${#h[missing]}` with a set
                // assoc both print `0` under nounset, probes 2026-09-27) —
                // while an absent, declared-unset, or scalar base IS unbound
                // (subst.c:7502-7508) via the fatal INTMAX_MIN route
                // (subst.c:9945-9951, e.g. `b[0]: unbound variable` for a
                // set scalar under nounset).
                if let Some((abase, sub)) = parse_array_subscript(core) {
                    if core.len() == name.len() {
                        return self.nounset_array_element_unbound(abase, sub, core);
                    }
                    if sub == "@" || sub == "*" {
                        // The `@`/`*` subscript takes array_length_reference's
                        // non-fatal ksh93 branch (subst.c:7510-7516), which
                        // expand_braced_indexed_parameter reports with the
                        // expansion-error rails; never fatal from here.
                        return None;
                    }
                    return self.nounset_length_reference_unbound(abase, core);
                }
                return (!self.scan_sim_says_bound(base)
                    && !self.dynamic_parameter_is_set(base)
                    && !self.shell_state.env_vars.contains_key(base)
                    && self.session_env_var(base).is_none())
                .then(|| core.to_string());
            }
            return None;
        }

        if let Ok(index) = name.parse::<usize>() {
            return (index > 0
                && self
                    .shell_state
                    .positional_window()
                    .get(index - 1)
                    .is_none())
            .then(|| name.to_string());
        }

        if is_shell_name(name) {
            // GNU subst.c check_unbound_variable: under nounset a nameref
            // is tested through to its final target, so a reference to an
            // unset variable (or to an absent array element) is unbound
            // (nameref25.sub ok 2-4); @/* cells and invalid cells are not.
            if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
                let cell = self
                    .shell_state
                    .env_vars
                    .get(name)
                    .cloned()
                    .unwrap_or_default();
                if cell.ends_with("[@]") || cell.ends_with("[*]") {
                    return None;
                }
                if let Some((base, key)) = parse_array_subscript(&cell) {
                    if self.is_assoc_parameter_array(base) {
                        let assoc_key = self.assoc_subscript_key(key);
                        return self
                            .parameter_array_storage(base)
                            .and_then(|storage| assoc_value_at(&storage, &assoc_key))
                            .is_none()
                            .then(|| name.to_string());
                    }
                    // GNU evaluates the cell's subscript first; an unset
                    // subscript name reports itself rather than the nameref
                    // (nameref25.sub ok 4 reports `k: unbound variable`).
                    if let Some(unset) = self.nounset_subscript_unset_name(key) {
                        return Some(unset);
                    }
                    return self
                        .nounset_indexed_element_absent(base, key)
                        .then(|| name.to_string());
                }
                if is_shell_name(&cell) {
                    let target = self
                        .resolved_variable_name(&cell)
                        .unwrap_or_else(|| cell.clone());
                    return (!self.scan_sim_says_bound(&target)
                        && !self.dynamic_parameter_is_set(&target)
                        && !self.shell_state.env_vars.contains_key(&target)
                        && self.session_env_var(&target).is_none())
                    .then(|| name.to_string());
                }
                return None;
            }
            return (!self.nounset_variable_bound(name)).then(|| name.to_string());
        }

        None
    }

    /// niubash#993 §1: does the in-order scan's simulated-binding table
    /// already hold a `:=`/`=` bind for `name`? Exact set-ness and
    /// set-unknown both count as bound — GNU's
    /// parameter_brace_expand_rhs (subst.c:7966) bound them by the time
    /// a later fragment is judged.
    fn scan_sim_says_bound(&self, name: &str) -> bool {
        matches!(
            self.scan_sim_value(name),
            Some(ScanValue::Set(_)) | Some(ScanValue::SetUnknown)
        )
    }

    /// GNU subst.c check_unbound_variable: a variable is unbound under
    /// nounset when it has no value — and an array/assoc cell with zero
    /// elements counts as unset for scalar-form expansions (new-exp15
    /// `-uc`: `${foo}` / `${foo@a}` on `declare -a foo=()` report
    /// `foo: unbound variable`, while `${foo[@]}` stays bound).
    fn nounset_variable_bound(&self, name: &str) -> bool {
        // niubash#993 §1: a `:=`/`=` fragment earlier in the same
        // left-to-right expansion walk already bound this name when the
        // reference is judged — the simulated table holds that evolved
        // state (subst.c:7966 parameter_brace_expand_rhs binds as it
        // goes inside expand_word_internal's single walk).
        if self.scan_sim_says_bound(name) {
            return true;
        }
        if self.dynamic_parameter_is_set(name) {
            return true;
        }
        // GNU variables.c: the dynamic stack arrays (BASH_SOURCE,
        // BASH_LINENO, FUNCNAME, BASH_ARGV, BASH_ARGC, PIPESTATUS) are
        // dynamic-var cells whose value is composed live from the
        // call/source stacks, so the scalar form is bound exactly when
        // element 0 of that composed view exists. The env mirror is only
        // refreshed where source frames are pushed, so mirror-based
        // adjudication can report a live array as unbound on paths the
        // push never took (bats#385 under rubash#2212: ${BASH_SOURCE[0]}
        // in a command substitution at a fresh main script's top level).
        // An explicit `unset` of the name (UNSET_DYNAMIC_VARS) keeps the
        // unbound verdict.
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            if let Some(view) = self.dynamic_stack_array_values(name) {
                return !view.is_empty();
            }
        }
        // GNU variables.c bind: att_invisible (rubash DECLARED_UNSET_VARS)
        // means the cell carries no value — the name is unbound even when a
        // stale typed-mirror cell or an inherited process-env residue
        // exists (the same invariant the scalar value read applies at
        // variable_state.rs — rubash#409; a `local NAME` declared-unset
        // must report `NAME: unbound variable`, rubash#970). The
        // contains_key conjunct keeps a leftover mark from masking a real
        // binding the way a re-assignment leaves it.
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name)
            && !self.shell_state.env_vars.contains_key(name)
        {
            return false;
        }
        // GNU variables.c find_variable returns the CELL, and the scalar
        // form reads element/key "0" of it:
        //   subst.c:7787-7790 parameter_brace_expand_word()
        //     assoc_p (var) -> assoc_reference (assoc_cell (var), "0")
        //     array_p (var) -> array_reference (array_cell (var), 0)
        //   array.c:657 array_reference() / assoc.c:120 assoc_reference()
        //     return NULL when that element is absent
        //   subst.c:10162-10169 parameter_brace_expand()
        //     var_is_set == 0 -> err_unboundvar (error.c:448)
        // So the scalar form is bound EXACTLY when element 0 exists: a
        // non-empty array holding no element 0 (`a=([3]=x)`, or `(x y)` after
        // `unset "a[0]"`) is unbound for `${a}`, while `${a[@]}` stays bound
        // because all_element_arrayref exempts the `@`/`*` forms from that
        // check. The previous rule ("the cell holds any element") was wrong
        // in both directions. A scalar whose text merely looks like an array
        // (x='()', rubash #311: liquidprompt tools/config-from-doc.sh) is
        // still bound — it is a scalar cell, not an array one.
        //
        // For arrays and assoc arrays the MIRROR decides, through the same
        // helpers the value read uses (variable_state.rs:462-470
        // scalar_parameter_value -> assoc_value_at(storage, "0") /
        // array_value_at(storage, 0)), so boundness and the value it guards
        // agree by construction. The typed cell is consulted for scalars and
        // for unmarked arrays only: the ASSOC cell has no writer-side sync
        // at all — only declare/printf create it, and every later mirror
        // write (`m[k]=v`, `unset "m[k]"`, `m=(...)`, `printf -v m[k]`, …)
        // leaves it stale (rubash#618) — so trusting it let a stale cell
        // print a value while calling the name bound, or abort a working
        // script as unbound. Both parses are content-addressed memos
        // (arrays/storage.rs:64, assignment_helpers.rs:491) and the value
        // read performs the same one, so this costs a cache hit.
        let assoc_marked = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name);
        let array_marked = is_marked_array_var(&self.shell_state.env_vars, name);
        if assoc_marked || array_marked {
            return self.array_scalar_form_is_bound(name, assoc_marked);
        }
        if let Some(variable) = self.shell_state.variables.get(name) {
            return match &variable.value {
                crate::shell::ShellValue::Scalar(_) => true,
                crate::shell::ShellValue::IndexedArray(entries) => entries.contains_key(&0),
                crate::shell::ShellValue::AssociativeArray(entries) => entries.contains_key("0"),
            };
        }
        match self.shell_state.env_vars.get(name) {
            Some(value) => {
                if value.starts_with(STORAGE_WORD_PREFIX) {
                    let resolved = self
                        .resolved_variable_name(name)
                        .unwrap_or_else(|| name.to_string());
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|storage| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                assoc_value_at(&storage, "0").is_some()
                            } else {
                                array_value_at(&storage, 0).is_some()
                            }
                        })
                        .unwrap_or(false);
                }
                true
            }
            None => !array_marked && self.session_env_var_exact(name).is_some(),
        }
    }

    /// Boundness of the scalar form for an array/assoc-marked name: element
    /// 0 (array.c:657) or key "0" (assoc.c:120), read from the mirror — the
    /// same representation the value read consults, so the two cannot
    /// disagree (see nounset_variable_bound).
    fn array_scalar_form_is_bound(&self, name: &str, assoc_marked: bool) -> bool {
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        let assoc =
            assoc_marked || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved);
        self.parameter_array_storage(&resolved)
            .map(|storage| {
                if assoc {
                    assoc_value_at(&storage, "0").is_some()
                } else {
                    array_value_at(&storage, 0).is_some()
                }
            })
            .unwrap_or(false)
    }

    /// Boundness of an attribute-transform TARGET (`${name@a}` /
    /// `${name@A}` / the `!indirect@a` forms) under nounset: the
    /// attribute-display transforms never consume the scalar value, so GNU
    /// judges them by the CELL, not by element 0 — variables.c:1912
    /// `var_isset` (`var->value != 0`; for an array cell the pointer is
    /// non-NULL the moment ANY element exists) and subst.c:8927
    /// parameter_brace_transform's `if (value == 0 && xc != 'A' && xc !=
    /// 'a') return NULL`, which lets the display transforms run on a NULL
    /// value. Empirical GNU 5.3.20 matrix (probes 2026-12-16,
    /// new-exp15.sub -uc block): `declare -a A=([1]=one)` keeps `${A@a}`
    /// bound (prints `a`) while the scalar form `${A}` — array.c:657
    /// `array_reference(cell, 0)` — reports `A: unbound variable`; an
    /// empty `declare -a A=()` is unbound for BOTH forms.
    ///
    /// The prologue mirrors `nounset_variable_bound` (simulated `:=`/`=`
    /// binds, dynamic parameters, dynamic stack arrays, declared-unset
    /// invisibility); only the array/assoc verdict differs — ANY element
    /// instead of element 0.
    fn nounset_transform_target_bound(&self, name: &str) -> bool {
        if self.scan_sim_says_bound(name) {
            return true;
        }
        if self.dynamic_parameter_is_set(name) {
            return true;
        }
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            if let Some(view) = self.dynamic_stack_array_values(name) {
                return !view.is_empty();
            }
        }
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name)
            && !self.shell_state.env_vars.contains_key(name)
        {
            return false;
        }
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        let assoc_marked = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved);
        let array_marked = is_marked_array_var(&self.shell_state.env_vars, &resolved);
        if assoc_marked || array_marked {
            return self
                .parameter_array_storage(&resolved)
                .map(|storage| {
                    if assoc_marked {
                        !assoc_entries(&storage).is_empty()
                    } else {
                        !array_values(&storage).is_empty()
                    }
                })
                .unwrap_or(false);
        }
        if let Some(variable) = self.shell_state.variables.get(name) {
            return match &variable.value {
                crate::shell::ShellValue::Scalar(_) => true,
                crate::shell::ShellValue::IndexedArray(entries) => !entries.is_empty(),
                crate::shell::ShellValue::AssociativeArray(entries) => !entries.is_empty(),
            };
        }
        match self.shell_state.env_vars.get(name) {
            Some(value) => {
                if value.starts_with(STORAGE_WORD_PREFIX) {
                    let resolved = self
                        .resolved_variable_name(name)
                        .unwrap_or_else(|| name.to_string());
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|storage| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                !assoc_entries(&storage).is_empty()
                            } else {
                                !array_values(&storage).is_empty()
                            }
                        })
                        .unwrap_or(false);
                }
                true
            }
            None => !array_marked && self.session_env_var_exact(name).is_some(),
        }
    }

    /// GNU subst.c check_unbound_variable: whether an `a[sub]` element
    /// reference is unbound -- `[@]`/`[*]` are never unbound, an absent
    /// element reports the whole `a[k]` reference text.
    /// GNU subst.c:7502-7508 array_length_reference: in the `${#base[sub]}`
    /// length form, an absent (var == 0), declared-unset (att_invisible ->
    /// DECLARED_UNSET_VARS), or non-array (assoc_p == 0 && array_p == 0,
    /// i.e. a plain scalar) base under nounset returns INTMAX_MIN, which the
    /// caller (subst.c:9945-9951 parameter_brace_expand) turns into a fatal
    /// `base[sub]: unbound variable`. A real array/assoc base never reaches
    /// that branch: unset elements report length 0 (subst.c:7538-7539).
    fn nounset_length_reference_unbound(&self, base: &str, reported: &str) -> Option<String> {
        let storage = self.parameter_array_storage(base);
        let resolved = self
            .resolved_variable_name(base)
            .unwrap_or_else(|| base.to_string());
        let is_array = storage.as_deref().is_some_and(is_array_storage)
            || is_marked_array_var(&self.shell_state.env_vars, &resolved);
        // FUNCNAME is att_invisible outside functions (variables.c:1812),
        // so it is in the unbound class at function_depth == 0 here too.
        let unbound = storage.is_none()
            || (base == "FUNCNAME" && self.shell_state.function_depth == 0)
            || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, &resolved)
            || !is_array;
        unbound.then(|| reported.to_string())
    }

    /// Build the printed (name, message) pair for a nounset fatal.
    /// GNU parameter_brace_expand evaluates the subscript before
    /// check_unbound_variable, so an indexed reference whose negative
    /// subscript lands before the array start first draws
    /// `base: bad array subscript` and only then the fatal
    /// `base[sub]: unbound variable` (rubash#1170). The nounset scan is
    /// side-effect-free (it can run speculatively), so the earlier line
    /// rides inside the message of the single diagnostic the caller
    /// prints: every print site formats `{prefix}{name}: {message}`,
    /// which reproduces the two GNU lines byte-for-byte. Positive-index
    /// and associative references are valid references and keep the
    /// plain single-line form.
    fn nounset_unbound_diagnostic(&self, reported: String) -> (String, String) {
        if let Some((base, sub)) = parse_array_subscript(&reported) {
            if !self.is_assoc_parameter_array(base) {
                let index = self.eval_integer_assignment_value(sub);
                // A scalar/unset base has only element 0, so every
                // negative subscript is an invalid reference; an array
                // base is invalid only when the element is absent (the
                // subscript lands before the array start).
                let invalid = index < 0
                    && (!self.parameter_is_array_variable(base)
                        || self.nounset_indexed_element_absent(base, sub));
                if invalid {
                    return (
                        base.to_string(),
                        format!(
                            "bad array subscript\n{}{reported}: unbound variable",
                            self.diagnostic_prefix()
                        ),
                    );
                }
            }
        }
        (reported, "unbound variable".to_string())
    }

    fn nounset_array_element_unbound(
        &self,
        base: &str,
        sub: &str,
        reported: &str,
    ) -> Option<String> {
        if sub == "@" || sub == "*" {
            return None;
        }
        // niubash#993 §1: an `:=`/`=` fragment earlier in this walk may
        // have bound exactly this element — `${a[0]:=el}` makes
        // `${a[0]}` (and the bare `$a` scalar read of element 0)
        // bound for everything the walk judges after it.
        if self.scan_sim_says_bound(&format!("{base}[{sub}]")) {
            return None;
        }
        // Dynamic stack arrays: adjudicate the element against the live
        // composed view, as in nounset_variable_bound — the env mirror
        // below is not refreshed on every path the stack itself takes
        // (bats#385 under rubash#2212).
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, base) {
            if let Some(view) = self.dynamic_stack_array_values(base) {
                let index = self.eval_integer_assignment_value(sub);
                let len = view.len() as i128;
                let effective = if index < 0 { len + index } else { index };
                return (effective < 0 || effective >= len).then(|| reported.to_string());
            }
        }
        if self.is_assoc_parameter_array(base) {
            let key = self.assoc_subscript_key(sub);
            return self
                .parameter_array_storage(base)
                .and_then(|storage| assoc_value_at(&storage, &key))
                .is_none()
                .then(|| reported.to_string());
        }
        // Scalar (or unset) base: only element 0 exists, and only when the
        // variable itself is set. Array storage consults the element table.
        // rubash#4689: check the declared array type (`parameter_is_array_variable`),
        // never a bare leading `'('` on a scalar value such as `COMP_WORDS="()"`
        // from prefix assignment `COMP_WORDS=() _get_cword`.
        match self.shell_state.env_vars.get(base) {
            Some(_) if self.parameter_is_array_variable(base) => self
                .nounset_indexed_element_absent(base, sub)
                .then(|| reported.to_string()),
            Some(_) => (self.eval_integer_assignment_value(sub) != 0).then(|| reported.to_string()),
            None => (!self.dynamic_parameter_is_set(base) && self.session_env_var(base).is_none()
                || self.eval_integer_assignment_value(sub) != 0)
                .then(|| reported.to_string()),
        }
    }

    /// GNU arrayfunc.c valid_array_reference + variables.c array_value:
    /// element existence for an indexed-array `a[sub]` reference. `sub` has
    /// already been screened for unset names by the caller.
    fn nounset_indexed_element_absent(&self, base: &str, sub: &str) -> bool {
        // niubash#993 §1: a simulated `:=`/`=` bind for this element
        // counts as present.
        if self.scan_sim_says_bound(&format!("{base}[{sub}]")) {
            return false;
        }
        let index = self.eval_integer_assignment_value(sub);
        self.shell_state
            .env_vars
            .get(base)
            .and_then(|storage| {
                resolve_indexed_array_subscript(storage, index)
                    .and_then(|i| array_value_at(storage, i))
            })
            .is_none()
    }

    /// GNU arith.c: while evaluating an indexed-array subscript under
    /// nounset, the first unset variable name in the expression is the one
    /// reported as unbound (nameref25.sub ok 4).
    fn nounset_subscript_unset_name(&self, subscript: &str) -> Option<String> {
        if subscript.contains('"') || subscript.contains('\'') {
            return None;
        }
        let mut chars = subscript.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '`' {
                // A command substitution inside the subscript is evaluated
                // by expand_arith_string (subst.c:3981) in a forked child
                // (subst.c:7143) — its variables are the child's business
                // and never leak to this scan (rubash#3540).
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch == '$' && chars.peek().copied() == Some('(') {
                chars.next();
                let mut depth = 1usize;
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '(' {
                        depth += 1;
                    } else if body_ch == ')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                continue;
            }
            if !is_shell_name_start(ch) {
                continue;
            }
            let mut token = String::from(ch);
            while let Some(&next) = chars.peek() {
                if !is_shell_name_char(next) {
                    break;
                }
                token.push(next);
                chars.next();
            }
            if !self.dynamic_parameter_is_set(&token)
                && !self.shell_state.env_vars.contains_key(&token)
                && self.session_env_var(&token).is_none()
            {
                return Some(token);
            }
        }
        None
    }

    /// GNU subst.c:3707 get_dollar_var_value: numeric parameter 0 is the
    /// special `$0` cell (dollar_vars[0], the shell/script name), while
    /// 1.. index the positional window. This is the lookup
    /// parameter_brace_expand_word (subst.c:7684 valid_number) performs
    /// for an all-digit NAME, so `${!0}`/`${!00}` indirect through $0's
    /// VALUE, never through $1 (rubash#3784).
    pub(in crate::executor) fn numeric_parameter_value(&self, index: usize) -> Option<String> {
        if index == 0 {
            return Some(self.script_name_value());
        }
        self.shell_state.positional_window().get(index - 1).cloned()
    }

    pub(in crate::executor) fn parameter_error_value(&self, name: &str) -> Option<String> {
        // GNU subst.c:7786 (parameter_brace_expand_word, PF_ALLINDS) +
        // subst.c:10142 (var_is_set/var_is_null): for `${arr[@]}` /
        // `${arr[*]}` the value an operator tests is the whole-array join
        // — NULL only when the array has NO elements, never merely
        // because an all-element subscript is not an element reference.
        // parameter_operator_value implements exactly that rule for
        // `:-`/`:=`; route the error-operator scan through it too, or
        // `${a[@]:?}` on a non-empty array misreads as unset
        // (array_element_parameter_value returns None for `[@]`/`[*]`)
        // and aborts the script (rubash#1174).
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return self.parameter_operator_value(name);
        }
        match name {
            "#" => Some(self.shell_state.positional_window().len().to_string()),
            // GNU chk_atstar (subst.c): `$@`/`$*` are UNSET with zero
            // positional parameters, so `-` substitutes the default word
            // (more-exp.tests `${*-x}` with no args prints x) instead of
            // keeping a null value.
            "@" | "*" if self.shell_state.positional_window().is_empty() => None,
            // GNU string_list_dollar_star: `*` joins with IFS[0]; `@` space.
            "@" => Some(self.shell_state.positional_window().join(" ")),
            "*" => Some(self.positional_params_star_joined()),
            "?" => Some(self.dollar_question_status().to_string()),
            "$" => Some(self.shell_pid_value().to_string()),
            // `$!` is unset until the first background job (variables.c), so
            // `${!-ok 27}` substitutes `ok 27` and `${@-x}`/`${*-x}` with no
            // positionals substitute their default word.
            "!" if self.shell_state.last_background_pid.is_none() => None,
            "!" => Some(self.last_background_pid_value()),
            "-" => Some(self.shell_option_flags()),
            "0" => Some(self.script_name_value()),
            _ => {
                // GNU subst.c:10131: the five dynamic stack arrays
                // fetch element 0 of the live ARRAY object for the
                // operator tests — NULL when it has no element 0
                // (rubash#2334; see dynamic_stack_array_scalar).
                if let Some(fetch) = self.dynamic_stack_array_scalar(name) {
                    return fetch;
                }
                if let Some(value) = self.dynamic_parameter_value(name) {
                    return Some(value);
                }
                if let Ok(index) = name.parse::<usize>() {
                    return self.numeric_parameter_value(index);
                }
                if let Some(value) = self.array_element_parameter_value(name) {
                    return Some(value);
                }
                // GNU var_is_set/var_is_null on a BARE array name read
                // element 0 (variables.c get_string_value; assoc: key
                // "0"): an assoc without key "0", or a sparse indexed
                // array with no element 0, is NULL for the error
                // operators even though other elements exist. The raw
                // storage string is non-empty for any non-empty array,
                // so reading it directly made `${m:?}`/`${a:?}` on such
                // arrays silently pass (rubash#1597).
                if self.shell_state.env_vars.attr_of(name).nameref {
                    return match self.nameref_resolution(name) {
                        NamerefResolution::Target(target) => self.parameter_error_value(&target),
                        NamerefResolution::Circular => self.circular_fallback_value(name),
                        NamerefResolution::MaxDepth | NamerefResolution::Unresolved => None,
                        NamerefResolution::NotNameref => {
                            match self.shell_state.env_vars.get(name) {
                                Some(value) if self.parameter_is_array_variable(name) => {
                                    self.scalar_parameter_value(name, value)
                                }
                                value => value.cloned(),
                            }
                        }
                    };
                }
                match self.shell_state.env_vars.get(name) {
                    Some(value) if self.parameter_is_array_variable(name) => {
                        self.scalar_parameter_value(name, value)
                    }
                    value => value.cloned(),
                }
            }
        }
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
