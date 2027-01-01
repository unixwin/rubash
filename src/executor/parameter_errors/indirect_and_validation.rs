use super::*;

impl Executor {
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

    pub(super) fn indirect_parameter_operator_value(&self, name: &str) -> Option<Option<String>> {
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

    pub(super) fn is_valid_length_parameter_name(name: &str) -> bool {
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
    pub(super) fn is_valid_indirect_expression(expr: &str) -> bool {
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
    pub(super) fn is_indirect_array_operator_expression(indirect: &str) -> bool {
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
    pub(super) fn skip_indirect_array_subscript(expr: &str) -> Option<usize> {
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
    pub(super) fn malformed_braced_reference(inner: &str) -> bool {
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
    pub(super) fn is_length_operator_expression(name: &str) -> bool {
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
}
