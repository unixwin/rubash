use super::*;
use crate::executor::assignment_expansion::{classify_fast_plain_scalar_rhs, FastPlainRhs};
use crate::executor::markers::STORAGE_WORD_PREFIX;

/// Returns true if `name` is a dynamic/special shell variable whose arithmetic
/// evaluation may depend on live shell state or have side effects (e.g. `RANDOM`),
/// so it must not bypass the full `evalexp` pipeline.
#[inline]
fn is_dynamic_assign_subscript_var(name: &str) -> bool {
    matches!(
        name,
        "RANDOM"
            | "SRANDOM"
            | "SECONDS"
            | "LINENO"
            | "EPOCHSECONDS"
            | "EPOCHREALTIME"
            | "BASHPID"
            | "PPID"
            | "UID"
            | "EUID"
            | "SHLVL"
            | "BASH_SUBSHELL"
            | "OPTIND"
            | "PIPESTATUS"
            | "FUNCNAME"
            | "BASH_LINENO"
            | "BASH_ARGC"
            | "BASH_ARGV"
            | "BASH_SOURCE"
            | "DIRSTACK"
            | "GROUPS"
            | "COMP_WORDS"
            | "BASH_REMATCH"
            | "HISTCMD"
            | "PWD"
            | "OLDPWD"
    )
}

/// Strict decimal integer parser (`0`, `[1-9][0-9]*`, or `-[1-9][0-9]*`, up to
/// 18 digits) with no octal leading-zero ambiguity, whitespace, or overflow risk.
#[inline]
fn parse_clean_assign_decimal_i64(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = if bytes[0] == b'-' {
        (true, &bytes[1..])
    } else {
        (false, bytes)
    };
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    if neg && digits == b"0" {
        return None;
    }
    let mut acc: i64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + (b - b'0') as i64;
    }
    Some(if neg { -acc } else { acc })
}

/// Parse a quote-free, expansion-free simple variable or `<var> <op> <uint>`
/// subscript (`i`, `i+1`, `i-1`, `i*2`, `i/2`, `i%10`).
#[inline]
fn parse_simple_assign_var_arith_subscript(key: &str) -> Option<(&str, Option<(u8, i64)>)> {
    let trimmed = key.trim_matches([' ', '\t']);
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    let mut name_end = 1usize;
    while name_end < bytes.len()
        && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_')
    {
        name_end += 1;
    }
    let var_name = &trimmed[..name_end];
    let after_name = trimmed[name_end..].trim_start_matches([' ', '\t']);
    if after_name.is_empty() {
        return Some((var_name, None));
    }
    let op = after_name.as_bytes()[0];
    if !matches!(op, b'+' | b'-' | b'*' | b'/' | b'%') {
        return None;
    }
    let rhs_str = after_name[1..].trim_start_matches([' ', '\t']);
    if rhs_str.starts_with('-') {
        return None;
    }
    let rhs = parse_clean_assign_decimal_i64(rhs_str)?;
    if matches!(op, b'/' | b'%') && rhs == 0 {
        return None;
    }
    Some((var_name, Some((op, rhs))))
}

impl Executor {
    /// GNU never expands `name[subscript]=value` as one word:
    /// `general.c:480 assignment()` splits the SYNTACTIC word into name,
    /// subscript and value, then `subst.c expand_subscript_string` expands
    /// the subscript and the W_ASSIGNMENT pass expands the value. Splitting
    /// the EXPANDED word instead loses the real `=` whenever the subscript
    /// expands to a `]` or an `=` (`x='a=b'; A[$x]=1` became `A[a` +
    /// `b]=2`).
    ///
    /// Returns the word the array-element executor should see when the
    /// expanded key would be unparseable: the key is the expanded subscript
    /// (marker-encoded when it carries a delimiter) and the value the
    /// assignment-RHS expansion of the raw value. `None` keeps the ordinary
    /// whole-word expansion, whose split is reliable for every other key.
    pub(in crate::executor) fn prepare_array_element_assignment_word(
        &mut self,
        assignment: &crate::parser::ArrayElementAssignment,
    ) -> Option<String> {
        if let Some(word) = self.plain_array_element_word(assignment) {
            return Some(word);
        }
        let name = assignment.name.as_str();
        let raw_subscript = assignment.subscript_metadata.raw.as_str();
        let associative = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
            || self.is_assoc_parameter_array(name);
        if !associative {
            return None;
        }
        // A subscript with no expansion syntax and no `[`/`]`/`=` — no `$`,
        // backtick, tilde, quote, or backslash — is literal data, so
        // expand_subscript_string (subst.c:11063) returns it unchanged and the
        // equality check below (`key == raw_subscript &&
        // !key.contains(['[', ']', '='])`) is provably true: the ordinary word
        // expansion already carries it verbatim. Skip the side-effect-free pass
        // (rubash#618 fast lane). Whitelist: any of those bytes falls through to
        // the full path.
        if !raw_subscript.contains(['$', '`', '~', '\'', '"', '\\', '[', ']', '=']) {
            // Wholly-literal key ([whitelist]: the key IS the raw text (the
            // literal fast lane proves it — same closed set, same identity).
            // When the value splices too (fast_assignment_plain_splice, same
            // proof as the word funnel it replaces here), emit the synthetic
            // word directly and skip the whole-word roundtrip entirely.
            // Otherwise fall through (None) to the ordinary path unchanged.
            // Dynamic arrays keep the readable subscript (see below).
            if is_plain_literal_subscript(raw_subscript)
                && !matches!(name, "BASH_ALIASES" | "BASH_CMDS" | "DIRSTACK")
            {
                if let Some(spliced) = self.fast_assignment_plain_splice(&assignment.value) {
                    return Some(format!(
                        "{name}[{}]{}{spliced}",
                        super::arithmetic::encode_arithmetic_assoc_key(raw_subscript),
                        assignment.operator
                    ));
                }
            }
            return None;
        }
        // Expand only for the associative branch: expand_subscript_string
        // runs command substitutions, and an indexed subscript must see its
        // single expansion inside eval_indexed_subscript below — expanding
        // here too would execute `a[$(echo INJ)]=v` twice. The assignment
        // variant: GNU's lexer decoded `$'...'` spans at parse time with
        // CTLESC protection, so decoded backslashes survive (`A[$'a\\b']=v`
        // stores `a\b`, arrayfunc.c:392-398; issue #734 item 3).
        let key = self.expand_assignment_subscript_string(raw_subscript);
        // expand_subscript_string is the subscript's ONE expansion pass
        // (GNU subst.c:11063 — W_NOTILDE is deliberately absent, so a leading
        // unquoted `~` inside the subscript tilde-expands). When its result
        // differs from the raw text — expanded `~`, quotes, `$x` — the whole
        // word expansion will NOT reproduce it (mid-word `~` never tilde-
        // expands), so the resolved key must ride the synthetic word.
        if key == raw_subscript && !key.contains(['[', ']', '=']) {
            return None;
        }
        // Dynamic arrays are consumed by name before the associative branch,
        // so their subscript must stay readable text.
        if matches!(name, "BASH_ALIASES" | "BASH_CMDS" | "DIRSTACK") {
            return None;
        }
        // GNU assign_array_element (arrayfunc.c:815-865): the value part of
        // `name[sub]=word` is expanded once as an assignment string; the
        // parser's cooked `value` already carries the lexer's quote/data
        // marking, while `raw_value` (source text) would feed live quote
        // syntax into an expansion pass that treats `'` as compound-element
        // data — `a[k]='n1'` stored the quotes verbatim.
        let synthetic = format!("{name}={}", assignment.value);
        let saved = self.inside_assignment_rhs.replace(true);
        let expanded =
            self.expand_word_mut_with_context(&synthetic, SubstitutionQuoteContext::Unquoted);
        self.inside_assignment_rhs.set(saved);
        let prefix = format!("{name}=");
        let value = expanded.strip_prefix(prefix.as_str()).unwrap_or(&expanded);
        Some(format!(
            "{name}[{}]{}{value}",
            super::arithmetic::encode_arithmetic_assoc_key(&key),
            assignment.operator
        ))
    }

    /// The word the pipeline would produce for `name[sub]=value` when both
    /// sides are a literal or one plain variable read, without running the
    /// expanders. Anything else returns `None` and takes the ordinary path.
    fn plain_array_element_word(
        &self,
        assignment: &crate::parser::ArrayElementAssignment,
    ) -> Option<String> {
        let name = assignment.name.as_str();
        if matches!(name, "BASH_ALIASES" | "BASH_CMDS" | "DIRSTACK") {
            return None;
        }
        // The subscript's shape first: a word this cannot take costs no lookups.
        let raw = assignment.subscript_metadata.raw.as_str();
        let source = if is_plain_literal_subscript(raw) {
            None
        } else {
            let quoted = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"'));
            let dollar = quoted.unwrap_or(raw).strip_prefix('$')?;
            let source = dollar
                .strip_prefix('{')
                .and_then(|r| r.strip_suffix('}'))
                .unwrap_or(dollar);
            Some(is_shell_name(source).then_some(source)?)
        };
        let raw_value = assignment.raw_value.as_str();
        let value = match classify_fast_plain_scalar_rhs(&assignment.value, Some(raw_value))? {
            FastPlainRhs::Literal(literal) => literal,
            FastPlainRhs::Var(source) => self.plain_element_variable(source)?,
            FastPlainRhs::Array(_)
            | FastPlainRhs::Indirect(_)
            | FastPlainRhs::IndirectIndexed(_, _) => return None,
        };
        let associative = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
            || self.is_assoc_parameter_array(name);
        let operator = assignment.operator.as_str();
        let Some(source) = source else {
            // A literal key is its own expansion. A resolved value rides the
            // encoded key, as the splice below does.
            if associative && raw_value.contains('$') {
                let key = super::arithmetic::encode_arithmetic_assoc_key(raw);
                return Some(format!("{name}[{key}]{operator}{value}"));
            }
            return Some(format!("{name}[{raw}]{operator}{value}"));
        };
        let key = self.plain_element_variable(source)?;
        if associative {
            // An empty key is an error worded from the raw spelling.
            if key.is_empty() {
                return None;
            }
            let key = super::arithmetic::encode_arithmetic_assoc_key(key);
            return Some(format!("{name}[{key}]{operator}{value}"));
        }
        // Indexed: only a clean decimal, which the store reads without
        // evaluating the subscript again.
        super::arithmetic::literal_decimal_subscript(key)?;
        Some(format!("{name}[{key}]{operator}{value}"))
    }

    /// `$name` of an ordinary scalar. Dynamic names are left to
    /// `plain_scalar_value_ref` to refuse: asking their getter here would draw
    /// `$RANDOM` once more than the fallback does.
    fn plain_element_variable(&self, name: &str) -> Option<&str> {
        if !is_shell_name(name) || self.shell_state.env_vars.shell_option_enabled("nounset") {
            return None;
        }
        let value = self.plain_scalar_value_ref(name)?.unwrap_or_default();
        (!crate::executor::markers::contains_word_marker_bytes(value)).then_some(value)
    }

    /// The compaction step of the append form: fold the string, then upsert
    /// the one element into the typed cell instead of rebuilding it.
    fn fold_and_store_assoc_element(&mut self, name: &str, key: &str, value: &str) -> bool {
        let state = &mut self.shell_state;
        let Some(storage) = state.env_vars.get_mut(name) else {
            return false;
        };
        if !super::assignment_helpers::assoc_storage_append_element(storage, key, value) {
            return false;
        }
        let (folded, len) = super::assignment_helpers::fold_assoc_storage(storage);
        state.env_vars.insert(name.to_string(), folded);
        if upsert_typed_assoc_element(&mut state.variables, name, key, value)
            == AssocElementUpsert::NoCell
        {
            state.array_compact_budget.remove(name);
            return false;
        }
        state
            .array_compact_budget
            .insert(name.to_string(), len.max(32) as u32);
        self.note_typed_cell_synced(name);
        unmark_env_name(&mut self.shell_state.env_vars, DECLARED_UNSET_VARS, name);
        self.note_locale_assignment(name);
        self.exit_code = 0;
        true
    }

    pub(in crate::executor) fn execute_array_element_assignment(
        &mut self,
        cmd: &CommandNode,
    ) -> bool {
        // TODO(variables.c/array.c/assoc.c): Bash array element assignment
        // carries typed SHELL_VAR attributes. This stores the element count
        // shape needed by upstream builtins5.sub.
        if cmd.words.len() != 1 {
            if !(0..cmd.words.len())
                .all(|index| command_word_is_array_element_assignment(cmd, index))
            {
                return false;
            }
            for word in &cmd.words {
                let mut single = cmd.clone();
                single.words = vec![word.clone()];
                single.array_element_assignments = cmd
                    .array_element_assignments
                    .iter()
                    .filter(|assignment| {
                        assignment
                            .word_index
                            .and_then(|word_index| cmd.words.get(word_index))
                            .is_some_and(|assignment_word| assignment_word == word)
                    })
                    .cloned()
                    .map(|mut assignment| {
                        assignment.word_index = Some(0);
                        assignment
                    })
                    .collect();
                if !self.execute_array_element_assignment(&single) {
                    return false;
                }
                if self.exit_code != 0 {
                    return true;
                }
            }
            self.exit_code = 0;
            return true;
        }
        if !command_word_is_array_element_assignment(cmd, 0) {
            return false;
        }
        // The fallback serves an expanded subscript that no longer balances
        // (`a[\"]=v`): the parser already classified the word on its source.
        let Some((left, append, value)) = split_element_assignment(&cmd.words[0]).or_else(|| {
            let (left, value) = cmd.words[0].split_once('=')?;
            Some(match left.strip_suffix('+') {
                Some(left) => (left, true, value),
                None => (left, false, value),
            })
        }) else {
            return false;
        };
        let Some((name, index)) = left.split_once('[') else {
            return false;
        };
        if !index.ends_with(']') || !is_shell_name(name) {
            return false;
        }
        let element_assignment = cmd.array_element_assignments.iter().find(|assignment| {
            assignment
                .word_index
                .and_then(|word_index| cmd.words.get(word_index))
                .is_some_and(|word| word == &cmd.words[0])
                && assignment.name == name
        });
        let raw_subscript =
            element_assignment.map(|assignment| assignment.subscript_metadata.raw.as_str());
        // GNU reports the LHS the way it was WRITTEN -- `h[]`, `A[""]`,
        // `A[$EMPTY]` -- not the whole assignment word and not the expanded
        // index (arrays.c `err_badarraysub`).
        // Lazy: only the error branches print the LHS as written, so a
        // successful element write must not pay a `format!` allocation.
        let lhs_as_written = || format!("{name}[{}]", raw_subscript.unwrap_or(index));
        let value_is_syntactic_compound_list = element_assignment.is_some_and(|assignment| {
            let raw_value = assignment.value.trim();
            raw_value.starts_with('(')
                && raw_value.ends_with(')')
                // Only real quote delimiters disqualify the compound list;
                // a `\x` escape inside it is still data (GNU parses `(x\*)`
                // as a list whose element contains a literal *).
                && !assignment
                    .word_quotes
                    .iter()
                    .any(|quote| quote.kind != crate::parser::QuoteKind::Backslash)
        });
        // Fuse the per-write attribute probes ([whitelist]: GNU reads one
        // SHELL_VAR flag word (variables.c); rubash keeps one VarAttrs per
        // name, so a single attr_of answers nameref/readonly/assoc/integer
        // together instead of four SipHash probes. An unmarked base skips
        // nameref resolution AND its NotNameref String alloc via the borrow
        // below; a marked base takes the unchanged resolution path and
        // re-fetches flags for the resolved target. attr_of().flag(key)
        // is exactly what is_marked_var consults for these keys, so the
        // verdicts are identical.
        let pre_attrs = self.shell_state.env_vars.attr_of(name);
        let name_owned: String;
        let name: &str = if pre_attrs.nameref {
            match self.nameref_resolution(name) {
                NamerefResolution::Target(target) => {
                    // GNU assign_array_element -> find_variable_nameref_for_create
                    // (variables.c:2199-2203) requires a bare identifier:
                    // `ref[k]=v` where ref -> `XXX[0]` fails sh_invalidid, while
                    // a scalar `ref=v` forwards to the element. The caller raises
                    // evalerror on nonzero exit_code, discarding the list.
                    if parse_array_subscript(&target).is_some() {
                        eprintln!(
                            "{}`{target}': not a valid identifier",
                            self.diagnostic_prefix()
                        );
                        self.exit_code = 1;
                        return true;
                    }
                    name_owned = target;
                    &name_owned
                }
                NamerefResolution::Circular => {
                    eprintln!(
                        "{}warning: {}: circular name reference",
                        self.diagnostic_prefix(),
                        name
                    );
                    self.exit_code = 1;
                    return true;
                }
                NamerefResolution::MaxDepth => {
                    eprintln!(
                        "{}warning: {}: maximum nameref depth (8) exceeded",
                        self.diagnostic_prefix(),
                        name
                    );
                    self.exit_code = 1;
                    return true;
                }
                // GNU arrayfunc.c:270-275 bind_array_variable ->
                // variables.c:2182 find_variable_nameref_for_create: an element
                // assignment whose operand base resolves to an uncreated nameref
                // target fails sh_invalidid on the last nameref's cell text and
                // leaves the nameref untouched (`typeset -n ref; ref[0]=foo`
                // reports `': not a valid identifier`, ref stays `declare -n ref`
                // rather than becoming an array).
                NamerefResolution::Unresolved => {
                    let cell = self.last_nameref_cell(name).unwrap_or_default();
                    eprintln!(
                        "{}`{cell}': not a valid identifier",
                        self.diagnostic_prefix()
                    );
                    self.exit_code = 1;
                    return true;
                }
                NamerefResolution::NotNameref => name,
            }
        } else {
            name
        };
        // Flags for the resolved name: the pre-fetch is valid only when no
        // resolution ran (same name, no intervening mutation — resolution
        // itself only reads).
        let attrs = if pre_attrs.nameref {
            self.shell_state.env_vars.attr_of(name)
        } else {
            pre_attrs
        };
        // rubash#3573: an unbound dynamic variable stays unbound
        // (variables.c:3839) — the element bind lands on the plain
        // variable GNU's generic path builds (indexed, arithmetic
        // subscript), never in the alias table.
        if name == "BASH_ALIASES"
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
        {
            // TODO(variables.c/alias.c): BASH_ALIASES is a dynamic
            // associative array backed by the alias table. Keep this narrow
            // bridge here so array assignment does not swallow alias.tests'
            // invalid-name diagnostic. A severed name (explicit `unset`,
            // or a whole-name bind — variables.c:3839 makes it an ordinary
            // variable for the rest of the shell's lifetime, rubash#3573)
            // falls through to the normal element bind instead.
            let alias_name = index
                .trim_end_matches(']')
                .trim_matches('\'')
                .trim_matches('"');
            if !valid_alias_assignment_name(alias_name) {
                eprintln!(
                    "{}`{alias_name}': invalid alias name",
                    self.diagnostic_prefix()
                );
                self.exit_code = 1;
                return true;
            }
            self.shell_state
                .aliases
                .insert(alias_name.to_string(), Alias::new(value));
            self.shell_state.bump_alias_generation();
            self.sync_dynamic_assoc_vars();
            self.exit_code = 0;
            return true;
        }
        if name == "DIRSTACK" && !self.dirstack_shadowed() {
            // TODO(builtins/pushd.def/variables.c): Bash exposes the
            // directory stack as a dynamic array variable. Keep assignments
            // wired to the pushd module's stack storage until SHELL_VAR array
            // attributes are ported. A plain local/tempenv shadow owns the
            // name instead (rubash#2424): the element store below writes
            // the shadowing cell like any ordinary array.
            // GNU bind_variable checks att_readonly before the assign
            // function runs (variables.c): a readonly DIRSTACK refuses
            // the element bind with the plain assignment diagnostic —
            // the setter itself stays writable because pushd/popd/cd
            // maintain the stack internally (rubash#2424).
            if self.shell_state.env_vars.attr_of(name).readonly {
                self.emit_assignment_diag(format!(
                    "{}{name}: readonly variable\n",
                    self.error_prefix()
                ));
                self.exit_code = 1;
                return true;
            }
            // GNU arrayfunc.c:420-434 assign_array_element_internal: the
            // subscript feeds array_expand_index (arithmetic evaluation),
            // a negative result counts back from the materialized array's
            // max index, and only a still-negative index is the
            // err_badarraysub failure. For DIRSTACK the materialized
            // array is get_dirstack's rebuild of the live stack
            // (variables.c:1619-1630, run by find_variable before the
            // resolution), so negatives resolve against the live stack
            // length. The old door parsed the subscript as a bare usize,
            // so every negative or arithmetic subscript failed silently
            // with status 1 and no element ever resolved (rubash#2432).
            let index = index.strip_suffix(']').unwrap_or(index);
            // Only a truly EMPTY subscript is bad outright (the generic
            // arm's pre-check below): whitespace still evaluates to 0.
            if index.trim().is_empty() && raw_subscript.is_none_or(str::is_empty) {
                self.report_bad_array_subscript(&lhs_as_written());
                self.evalerror_subscript_pending.set(true);
                self.exit_code = 1;
                return true;
            }
            // The subscript evaluation mirrors the generic indexed arm
            // below verbatim in miniature: the cooked `index` is the one
            // expand_arith_string pass's product, a clean decimal literal
            // takes the fast lane, everything else re-enters
            // eval_indexed_subscript over the raw-derived arith text.
            let literal_index = match raw_subscript {
                Some(raw) if raw.contains('\'') => None,
                _ => super::arithmetic::literal_decimal_subscript(index),
            };
            let computed_index = if let Some(index) = literal_index {
                index
            } else {
                let eval_text;
                let decoded_locale;
                let mut eval_input = match raw_subscript {
                    Some(raw) if raw.contains('\'') => {
                        // rubash#3023: a `$"..."` span in the raw subscript
                        // is a double-quoted span with quote-syntax markup;
                        // drop the dollar before the arith-context pass, or
                        // the `$` glues onto the content (`a[$"x"'y']`
                        // reached evalexp as `$"x'y'` instead of `x'y'`).
                        let raw = if raw.contains("$\"") {
                            decoded_locale = super::arithmetic::decode_locale_quote_spans(raw);
                            decoded_locale.as_str()
                        } else {
                            raw
                        };
                        // rubash#3085: a `$'...'` span is decoded and
                        // sh_single_quote'd before the arith pass (the
                        // generic arm below documents the GNU anchors), so
                        // evalexp receives `'x y'`, never the raw spelling.
                        let requoted;
                        let raw = if raw.contains("$'") {
                            requoted = super::arithmetic::requote_arith_span_token_text(raw);
                            requoted.as_str()
                        } else {
                            raw
                        };
                        eval_text = self.expand_arithmetic_special_parameters(raw);
                        eval_text.as_str()
                    }
                    Some(raw) if crate::lexer::remove_shell_quotes(raw) == index => {
                        eval_text = super::arithmetic::arith_subscript_text(raw);
                        eval_text.as_str()
                    }
                    Some(raw) => {
                        eval_text = super::arithmetic::arith_subscript_text(raw);
                        eval_text.as_str()
                    }
                    _ => index,
                };
                if eval_input.trim().is_empty() {
                    eval_input = "0";
                }
                // arrayfunc.c:355-360: ALL_ELEMENT_SUB is rejected
                // before the arith eval, exactly as in the generic arm.
                if matches!(eval_input.trim(), "*" | "@") {
                    self.report_bad_array_subscript(&lhs_as_written());
                    self.evalerror_subscript_pending.set(true);
                    self.exit_code = 1;
                    return true;
                }
                match self.eval_indexed_subscript(SubscriptSource::Protected(eval_input)) {
                    IndexedSubscript::Index(index) => index,
                    IndexedSubscript::Empty => {
                        self.report_bad_array_subscript(&lhs_as_written());
                        self.evalerror_subscript_pending.set(true);
                        self.exit_code = 1;
                        return true;
                    }
                    IndexedSubscript::Error => {
                        if self.raise_nounset_subscript_abort() {
                            return true;
                        }
                        self.exit_code = 1;
                        return true;
                    }
                }
            };
            let index = if computed_index < 0 {
                let len = crate::builtins::pushd::load_stack(
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                )
                .len();
                // ind = (len - 1) + 1 + ind == len + ind; a still-negative
                // result is err_badarraysub (arrayfunc.c:431-435).
                let resolved = i128::try_from(len).unwrap_or(i128::MAX) + computed_index;
                if resolved < 0 {
                    self.report_bad_array_subscript(&lhs_as_written());
                    self.evalerror_subscript_pending.set(true);
                    self.exit_code = 1;
                    return true;
                }
                usize::try_from(resolved).unwrap_or(usize::MAX)
            } else {
                usize::try_from(computed_index).unwrap_or(usize::MAX)
            };
            // GNU make_variable_value with ASS_APPEND reads the current
            // element and concatenates before the bind; the setter then
            // applies its own slot rules (0 and out-of-range dropped).
            let new_value = if append {
                let old = crate::builtins::pushd::stack_value(
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    index,
                )
                .unwrap_or_default();
                format!("{old}{value}")
            } else {
                value.to_string()
            };
            crate::builtins::pushd::set_stack_value(
                &mut self.shell_state.env_vars,
                &self.shell_state.cwd,
                index,
                new_value,
            );
            self.exit_code = 0;
            return true;
        }
        if name == "GROUPS" && !self.groups_shadowed() {
            self.exit_code = 0;
            return true;
        }
        // GNU arrayfunc.c:518 (assign_array_element): an element bind
        // to an att_noassign array returns the variable untouched —
        // silent, status 0 at statement level. PIPESTATUS is not a
        // carrier (variables.c:6299-6301), so its element assignment
        // is an ordinary array bind that reaches the readonly check
        // and the store below, whose tail syncs the shape state
        // (rubash#1364, rubash#2369). The carriers stay swallowed
        // (the dedicated GROUPS arm above is subsumed by this check).
        if is_live_noassign_bash_array(&self.shell_state.env_vars, name) {
            self.exit_code = 0;
            return true;
        }
        // rubash#3573: same unbind stand-down as the BASH_ALIASES arm
        // above — the element bind lands on the plain variable
        // (variables.c:3839), never in the hashed-command table.
        if name == "BASH_CMDS"
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
        {
            let command_name = index
                .trim_end_matches(']')
                .trim_matches('\'')
                .trim_matches('"');
            crate::builtins::hash::set_hashed_path(
                &mut self.shell_state.env_vars,
                command_name,
                value,
            );
            self.sync_dynamic_assoc_vars();
            self.exit_code = 0;
            return true;
        }

        // Only the LAST `]` is the delimiter — `m[]]=v` keys on `]`, and
        // `m[a]]=v` keys on `a]`: trimming every trailing bracket would
        // erase a key that is itself made of `]` characters
        // (GNU assign_array_element uses the subscript text verbatim).
        let index = index.strip_suffix(']').unwrap_or(index);
        if value_is_syntactic_compound_list {
            // GNU subst.c:3603 reports the LHS name[subscript] only, not the
            // whole assignment word.
            eprintln!(
                "{}{name}[{index}]: cannot assign list to array member",
                self.diagnostic_prefix()
            );
            self.exit_code = 1;
            return true;
        }
        if attrs.assoc || self.is_assoc_parameter_array(name) {
            // GNU arrayfunc.c:392-408 assign_array_element_internal: the
            // subscript gets exactly one expand_subscript_string pass and
            // the result is the literal key — a `$(...)` produced by that
            // expansion is data, never re-scanned (audit C11). Rubash's one
            // pass already ran inside expand_command_words, so the expanded
            // subscript text in `index` is consumed verbatim; the synthetic
            // word from prepare_array_element_assignment_word carries the
            // resolved key hex-encoded behind ARITH_ASSOC_KEY_MARKER.
            let key = super::arithmetic::decode_arithmetic_assoc_key(index)
                .unwrap_or_else(|| self.resolve_array_subscript(SubscriptSource::Protected(index)));
            if key.is_empty() {
                // An associative key is data, so nothing can fill in an empty
                // one: GNU rejects `A[]`, `A[""]` and `A[$unset]` with the
                // subscript as written (assoc.c assign_array_element). The
                // written subscript carries `$'...'` spans the way the SOURCE
                // spelled them; GNU's word was cooked at parse time
                // (read_token_word ansiexpand + sh_single_quote requote), so
                // `A[$'']=1` reports `A['']: bad array subscript`
                // (rubash#860 empty-span row).
                let lhs = if raw_subscript.is_some_and(|raw| raw.contains("$'")) {
                    format!(
                        "{name}[{}]",
                        super::arithmetic::requote_arith_span_token_text(
                            raw_subscript.unwrap_or_default()
                        )
                    )
                } else {
                    lhs_as_written()
                };
                eprintln!("{}{lhs}: bad array subscript", self.error_prefix());
                self.exit_code = 1;
                return true;
            }
            if attrs.readonly {
                eprintln!("{}{}: readonly variable", self.error_prefix(), name);
                self.exit_code = 1;
                return true;
            }
            // Single-entry assoc in-place `=` / `+=` fast lane: when the live
            // cell has only this key and no value-transform attributes apply,
            // update the cell and single-segment mirror in place without
            // growing shadowed duplicates or re-parsing on budget expiry.
            if !attrs.integer
                && !attrs.uppercase
                && !attrs.lowercase
                && !is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name)
                && !(self.shell_state.env_vars.array_cells_dirty()
                    && !self.shell_state.env_vars.cell_is_fresh(name))
                && self.shell_state.env_vars.get(name).is_some_and(|mirror| {
                    mirror.len() >= 2 && mirror.starts_with('(') && mirror.ends_with(')')
                })
                && self
                    .shell_state
                    .variables
                    .is_writable_single_assoc_key(name, &key)
            {
                let updated = if append {
                    let state = &mut self.shell_state;
                    if let Some(new_val) = state
                        .variables
                        .append_single_assoc_element_in_place(name, &key, value)
                    {
                        replace_single_assoc_element_segment(
                            &mut state.env_vars,
                            name,
                            &key,
                            new_val,
                        )
                    } else {
                        false
                    }
                } else {
                    replace_single_assoc_element_segment(
                        &mut self.shell_state.env_vars,
                        name,
                        &key,
                        value,
                    ) && upsert_typed_assoc_element(
                        &mut self.shell_state.variables,
                        name,
                        &key,
                        value,
                    ) != AssocElementUpsert::NoCell
                };
                if updated {
                    if attrs.declared_unset {
                        unmark_env_name(&mut self.shell_state.env_vars, DECLARED_UNSET_VARS, name);
                    }
                    self.note_typed_cell_synced(name);
                    self.note_locale_assignment(name);
                    self.exit_code = 0;
                    return true;
                }
            }
            // rubash#618: a plain element assignment never needs the array's
            // current contents — GNU assoc_insert just overwrites the binding
            // (assoc.c assoc_insert) — so it can append one `[k]=v` segment in
            // O(1) instead of parsing the whole storage string and re-rendering
            // every key. `+=` and a non-`(...)` storage still take the canonical
            // path below, which reads the current binding or rebuilds the cell.
            // `+=` on a non-integer array needs only the one binding, which
            // the structured cell answers without parsing the string.
            let spliced: Option<std::borrow::Cow<'_, str>> = if !append {
                Some(std::borrow::Cow::Borrowed(value))
            } else if attrs.integer {
                None
            } else {
                self.assoc_element_after_append(name, &key, value)
                    .map(std::borrow::Cow::Owned)
            };
            if let Some(text) = spliced {
                let stored: std::borrow::Cow<'_, str> = if attrs.integer {
                    std::borrow::Cow::Owned(self.eval_integer_assignment_value(&text).to_string())
                } else {
                    text
                };
                // rubash#1400: the case attribute applies on an assoc
                // element store too (GNU variables.c bind_assoc_variable
                // runs the value through the att_uppercase/att_lowercase
                // conversion, exactly like the indexed branch's #1401
                // handling below) — `declare -uA h; h[k]=abc` stores ABC.
                let stored: std::borrow::Cow<'_, str> = if attrs.uppercase {
                    std::borrow::Cow::Owned(crate::locale::simple_uppercase(&stored))
                } else if attrs.lowercase {
                    std::borrow::Cow::Owned(crate::locale::simple_lowercase(&stored))
                } else if is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name) {
                    // rubash#1619: capcase has no typed-cell bit (it lives
                    // only in the marker list), so the #1400 chain missed
                    // it — `declare -cA h; h[k]=abc` stored abc, not Abc.
                    std::borrow::Cow::Owned(super::variable_state::capitalize_value(&stored))
                } else {
                    stored
                };
                // rubash#618 budget: a fast append is scheduled by the
                // per-variable budget, but the budget is spent only by an
                // OVERWRITE. A new key adds a segment the mirror did not
                // already carry, so the mirror stays canonical and needs no
                // compaction — a pure fill therefore never pays a canonical
                // re-render, while an overwrite burst still folds through one
                // every `budget` writes. A cell the append could not sync
                // (absent / wrong shape / readonly) drops the budget so the
                // very next write rebuilds it on the canonical path.
                let fast = self
                    .shell_state
                    .array_compact_budget
                    .get(name)
                    .is_some_and(|budget| *budget > 0);
                if fast {
                    let replaced = self
                        .shell_state
                        .variables
                        .associative_element(name, &key)
                        .is_some();
                    let appended = append_assoc_element_segment(
                        &mut self.shell_state.env_vars,
                        name,
                        &key,
                        &stored,
                        replaced,
                    );
                    if appended {
                        // Same bookkeeping as the canonical path: an element
                        // assignment binds the variable (rubash#371).
                        // Typed-cell sync (assoc read fast path): the mirror
                        // grew by one segment without a re-parse, so upsert
                        // the binding in place — GNU assoc.c `assoc_insert`
                        // is itself an O(1) hash op.
                        let cell_synced = match upsert_typed_assoc_element(
                            &mut self.shell_state.variables,
                            name,
                            &key,
                            &stored,
                        ) {
                            AssocElementUpsert::NewKey => true,
                            AssocElementUpsert::Overwrote => {
                                if let Some(budget) =
                                    self.shell_state.array_compact_budget.get_mut(name)
                                {
                                    *budget = budget.saturating_sub(1);
                                }
                                true
                            }
                            AssocElementUpsert::NoCell => {
                                // Mirror grew without a synced cell: force the
                                // canonical path next time so it re-syncs.
                                self.shell_state.array_compact_budget.remove(name);
                                false
                            }
                        };
                        // rubash#914 (F1): mirror segment and cell upsert
                        // landed together, so the cell agrees with the
                        // mirror by construction.
                        if attrs.declared_unset {
                            unmark_env_name(
                                &mut self.shell_state.env_vars,
                                DECLARED_UNSET_VARS,
                                name,
                            );
                        }
                        if cell_synced {
                            self.note_typed_cell_synced(name);
                        }
                        // rubash#3097: the element bind completed here.
                        // A bare element statement dispatches to THIS
                        // executor, never through apply_shell_assignment,
                        // so the locale funnel note lives at this store:
                        // GNU's assignment driver runs
                        // stupidly_hack_special_variables after
                        // assign_array_element (subst.c:8169) and
                        // sv_locale (variables.c:6272) reads the NEW
                        // scalar projection (get_string_value,
                        // variables.c:2495: element 0 / the "0" key).
                        // One bind, one note, recorded nowhere else.
                        self.note_locale_assignment(name);
                        self.exit_code = 0;
                        return true;
                    }
                    // Not an appendable assoc cell yet — drop the budget so the
                    // canonical path below rebuilds it and re-seeds.
                    self.shell_state.array_compact_budget.remove(name);
                }
            }
            // A spent budget means this write only has to fold the shadowed
            // segments; a plain `=` can do that and keep appending.
            if !append
                && !attrs.integer
                && !attrs.uppercase
                && !attrs.lowercase
                && !is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name)
                && self.shell_state.array_compact_budget.get(name) == Some(&0)
                && self.fold_and_store_assoc_element(name, &key, value)
            {
                return true;
            }
            let current = self
                .shell_state
                .env_vars
                .get(name)
                .cloned()
                .unwrap_or_default();
            let mut entries = assoc_entries(&current);
            let value = if append {
                let current = entries
                    .iter()
                    .rev()
                    .find_map(|(entry_key, entry_value)| {
                        (entry_key == &key).then_some(entry_value.as_str())
                    })
                    .unwrap_or_default();
                if attrs.integer {
                    // GNU bind_array_variable att_integer append adds the two
                    // expressions arithmetically (wheat[foo bar]+=7 with
                    // wheat[foo bar]=9 stores 16, not the concat-eval 97).
                    (self.eval_integer_assignment_value(current)
                        + self.eval_integer_assignment_value(value))
                    .to_string()
                } else {
                    append_scalar_value(current, value)
                }
            } else {
                value.to_string()
            };
            // GNU arrayfunc.c bind_array_variable (att_integer branch): when the
            // array carries the integer attribute, the value is evaluated as an
            // arithmetic expression before being stored (assoc.tests:
            // declare -Ai chaff; chaff[one]=3+7 stores 10, not 3+7).
            let value = if attrs.integer {
                self.eval_integer_assignment_value(&value).to_string()
            } else {
                value
            };
            // rubash#1400: case attribute on the canonical path as well —
            // this `value` is the final stored text for both `=` and the
            // `+=` combined result (GNU converts the post-append value).
            let value = if attrs.uppercase {
                crate::locale::simple_uppercase(&value)
            } else if attrs.lowercase {
                crate::locale::simple_lowercase(&value)
            } else if is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name) {
                // rubash#1619: capcase on the canonical assoc path too.
                super::variable_state::capitalize_value(&value)
            } else {
                value
            };
            if let Some((_, entry_value)) = entries
                .iter_mut()
                .rev()
                .find(|(entry_key, _)| entry_key == &key)
            {
                *entry_value = value;
            } else {
                entries.push((key, value));
            }
            // format_assoc_storage folds duplicated segments back to one binding
            // per key, which makes this render the compaction step for the
            // append-updated form, and feeds the content-addressed parse cache
            // with the folded entries so a run of element assignments over this
            // array re-parses nothing (perf: OMB spectrum-style fills,
            // rubash#618).
            let entries = super::assignment_helpers::dedupe_assoc_entries(entries);
            // Re-seed the budget from the canonical entry count: that buys the
            // next O(entries) appends for free and keeps the storage string
            // within twice its canonical length, so reads stay O(entries).
            let compact_budget = entries.len().max(32) as u32;
            // Typed-cell sync (assoc read fast path): the entries above are
            // the post-write unique-key list the mirror render folds from,
            // so sync the structured cell from the same list — GNU keeps one
            // assoc table (assoc.c `assoc_insert`), and the "complete or
            // absent" invariant is what lets `${A[k]}` trust the cell.
            sync_typed_assoc_array(&mut self.shell_state.variables, name, &entries);
            let new_value = super::assignment_helpers::format_assoc_storage(entries);
            self.shell_state
                .env_vars
                .insert(name.to_string(), new_value);
            self.shell_state
                .array_compact_budget
                .insert(name.to_string(), compact_budget);
            if attrs.declared_unset {
                unmark_env_name(&mut self.shell_state.env_vars, DECLARED_UNSET_VARS, name);
            }
            // rubash#914 / rubash#1510: the cell was just synced from the same
            // entry list the mirror render folds from.
            self.note_typed_cell_synced(name);
            // rubash#3097: same funnel note as the fast-append arm
            // above — the element bind completed at this store
            // (subst.c:8169 -> variables.c:6272).
            self.note_locale_assignment(name);
            self.exit_code = 0;
            return true;
        }

        // GNU evaluates the subscript arithmetically even when it is all
        // whitespace (probe vs GNU 5.3: `h[ ]=10` stores h[0]=10 with
        // status 0, array25.sub), so only a truly EMPTY subscript is a bad
        // array subscript (`h[]=10`).
        if index.trim().is_empty() && raw_subscript.is_none_or(str::is_empty) {
            self.report_bad_array_subscript(&lhs_as_written());
            // Bad-subscript class for the eval boundary (rubash#637).
            self.evalerror_subscript_pending.set(true);
            self.exit_code = 1;
            return true;
        }
        // GNU arrayfunc.c:420-434 assign_array_element_internal ->
        // array_expand_index (arrayfunc.c:1353-1391): the subscript's single
        // expand_arith_string pass already ran inside expand_command_words
        // (the word expansion IS that pass — re-expanding the syntactic raw
        // here executed `a[$(echo INJ)]=v` twice), and the result feeds
        // evalexp verbatim — a `$(...)` produced by the expansion is not
        // valid arithmetic and fails "operand expected" instead of
        // executing (audit C11).
        // The cooked `index` is that pass's output — except it lost the
        // raw spelling's single quotes at parse time, and GNU's arith pass
        // keeps sq literal for evalexp (`a[' ']` errors, `a[" "]` -> 0).
        // When the raw spelling de-quotes to `index` (no substitution ran),
        // rebuild the arith-context text from raw so sq/dq/backslash get
        // their GNU treatment; when they differ `index` IS the expansion
        // product and feeds evalexp verbatim.
        // Write-side subscript fast lane (perf: the `a[$i]=$i` fill loop).
        // The word expansion already ran the subscript's ONE
        // expand_arith_string pass, so the cooked `index` is its product.
        // For a clean decimal literal that product IS what GNU
        // arrayfunc.c:1368 array_expand_index feeds to evalexp, so
        // re-entering the arithmetic pipeline only (a) runs a `$(...)` /
        // `$((...))` side effect a SECOND time (verified: rubash runs
        // `a[$(echo SIDE)]=v`'s command twice, GNU once) and (b) pays a full
        // evalexp parse per element write. Whitelist admission, real
        // pipeline as fallback: a single-quoted raw span keeps the full
        // path (GNU's arith pass leaves `'...'` literal while the cooked
        // text dropped the wrapper, so `a['7']` must keep erroring), and
        // every non-decimal cooked index is untouched.
        let literal_index = match raw_subscript {
            Some(raw) if raw.contains('\'') => None,
            _ => super::arithmetic::literal_decimal_subscript(index),
        };
        // Fast lane for simple variable / `<var> <op> <uint>` subscripts
        // (`a[i]=v`, `a[i%10]=v`, `a[i+1]=v`) when the raw subscript has no
        // quotes, escapes, or expansion characters and `<var>` is a plain
        // non-dynamic scalar holding a clean decimal integer.
        let fast_var_index = if literal_index.is_some() {
            None
        } else {
            let candidate = raw_subscript.unwrap_or(index);
            if !candidate
                .bytes()
                .any(|b| matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`'))
            {
                parse_simple_assign_var_arith_subscript(candidate).and_then(|(var_name, op_rhs)| {
                    if is_dynamic_assign_subscript_var(var_name) {
                        return None;
                    }
                    let var_attrs = self.shell_state.env_vars.attr_of(var_name);
                    if var_attrs.nameref || var_attrs.array || var_attrs.assoc {
                        return None;
                    }
                    let raw_val = self.shell_state.env_vars.get(var_name)?;
                    let lhs = parse_clean_assign_decimal_i64(raw_val)?;
                    let val = match op_rhs {
                        None => Some(lhs),
                        Some((b'+', rhs)) => lhs.checked_add(rhs),
                        Some((b'-', rhs)) => lhs.checked_sub(rhs),
                        Some((b'*', rhs)) => lhs.checked_mul(rhs),
                        Some((b'/', rhs)) => lhs.checked_div(rhs),
                        Some((b'%', rhs)) => lhs.checked_rem(rhs),
                        Some(_) => None,
                    }?;
                    Some(i128::from(val))
                })
            } else {
                None
            }
        };
        let computed_index = if let Some(index) = literal_index.or(fast_var_index) {
            index
        } else {
            let eval_text;
            let decoded_locale;
            let mut eval_input = match raw_subscript {
                // A single-quoted span survives GNU's arith-context expansion
                // as literal text but does NOT protect the `$x` inside it —
                // `a['$v']` expands to `'2'` and evalexp reports operand
                // expected. The cooked `index` dropped the sq wrapper at parse
                // time, so rebuild via the same expand_arithmetic_special_
                // parameters pass the `${a[...]}` read path uses (sq -> \x17
                // data, `$x`/`$((...))`/`$(...)` expand, dq removed).
                // rubash#3023: a `$"..."` span in the raw subscript is a
                // double-quoted span with quote-syntax markup; drop the
                // dollar before the arith-context pass, or the `$` glues
                // onto the content (`a[$"x"'y']` reached evalexp as
                // `$"x'y'` instead of `x'y'`).
                Some(raw) if raw.contains('\'') => {
                    let raw = if raw.contains("$\"") {
                        decoded_locale = super::arithmetic::decode_locale_quote_spans(raw);
                        decoded_locale.as_str()
                    } else {
                        raw
                    };
                    // rubash#3085: a `$'...'` span in the raw subscript is
                    // ANSI-C decoded and sh_single_quote'd before the arith
                    // pass — GNU's assignment word is cooked at parse time
                    // (read_token_word's `$'` arm: ansiexpand, then
                    // sh_single_quote re-quote; the runtime arith form is
                    // expand_string_dollar_quote, subst.c:4133), so evalexp
                    // receives `'x y'` and even `'1'` fails as a quoted
                    // literal, while expansions inside the span still run
                    // under the arith pass below (`$'$(echo 1+2)'` tokens
                    // `'1+2'`). Without this the raw `$'...'` spelling
                    // reached evalexp and its `$` leaked into the token.
                    let requoted;
                    let raw = if raw.contains("$'") {
                        requoted = super::arithmetic::requote_arith_span_token_text(raw);
                        requoted.as_str()
                    } else {
                        raw
                    };
                    eval_text = self.expand_arithmetic_special_parameters(raw);
                    eval_text.as_str()
                }
                // GNU never word-expands the LHS subscript of `name[sub]=v`:
                // array_expand_index (arrayfunc.c:1356) receives the RAW text
                // and expand_arith_string is its ONE expansion pass — a `$(...)`
                // produced by that pass is data to evalexp, never re-scanned
                // (a[$key] with key=`x],b[$(echo uname >&2)` errors with the
                // literal token, verified GNU 5.3). When `raw` has no quote or
                // escape bytes, `arith_subscript_text` is the identity.
                Some(raw)
                    if !raw
                        .bytes()
                        .any(|b| matches!(b, b'"' | b'\'' | b'\\' | b'$' | b'`')) =>
                {
                    raw
                }
                Some(raw) => {
                    eval_text = super::arithmetic::arith_subscript_text(raw);
                    eval_text.as_str()
                }
                _ => index,
            };
            // GNU evaluates the subscript arithmetically even when it is all
            // whitespace — `h[ ]=10` stores h[0]=10 (array25.sub): whitespace
            // only coerces to 0 AFTER the sq check above kept `' '` literal.
            if eval_input.trim().is_empty() {
                eval_input = "0";
            }
            // GNU arrayfunc.c:355-360 assign_array_element: ALL_ELEMENT_SUB
            // rejects both `@` and `*` subscripts on an indexed element
            // assignment before the arith eval (err_badarraysub prints w —
            // the whole `name[sub]` word).
            if matches!(eval_input.trim(), "*" | "@") {
                self.report_bad_array_subscript(&lhs_as_written());
                // Bad-subscript class for the eval boundary (rubash#637).
                self.evalerror_subscript_pending.set(true);
                self.exit_code = 1;
                return true;
            }
            // arrayfunc.c:425-426 assign_array_element_internal passes
            // raw assignment indices to array_expand_index. Unlike builtin
            // operands, these still need their first expansion even when
            // array_expand_once suppresses the evaluator's second pass.
            let expanded_once;
            if raw_subscript.is_some_and(|raw| !raw.contains('\''))
                && crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "array_expand_once",
                )
            {
                expanded_once = self.expand_arithmetic_subscript_mut(eval_input);
                eval_input = &expanded_once;
            }
            match self.eval_indexed_subscript(SubscriptSource::Protected(eval_input)) {
                IndexedSubscript::Index(index) => index,
                IndexedSubscript::Empty => {
                    self.report_bad_array_subscript(&lhs_as_written());
                    // Bad-subscript class for the eval boundary (rubash#637).
                    self.evalerror_subscript_pending.set(true);
                    self.exit_code = 1;
                    return true;
                }
                IndexedSubscript::Error => {
                    // GNU expr.c:1190-1216: a nounset trap in the subscript
                    // is FORCE_EOF, not a plain bad-subscript error
                    // (rubash#639) — abandon with the context-owned fatal
                    // status (127 at the `-c` top level, 1 in script mode),
                    // the same rails the read path's nounset handling uses.
                    // Any other evaluation failure keeps the existing
                    // operand-expected behavior.
                    if self.raise_nounset_subscript_abort() {
                        return true;
                    }
                    self.exit_code = 1;
                    return true;
                }
            }
        };
        // GNU arrayfunc.c:425-434 + 262-290: subscript resolution and
        // the element store both run against the variable as it stands
        // BEFORE bind_array_variable converts a scalar target with
        // convert_var_to_array (arrayfunc.c:74-100) — the conversion
        // preserves the old scalar value VERBATIM as element 0, so a
        // not-yet-array target resolves negative subscripts against
        // its single implicit element (array_p == 0 -> max index 0; an
        // absent entry resolves nothing) and seeds the store from that
        // one element. Parsing the scalar's text as array storage
        // instead word-split it (rubash#2433: `x="(a b)"; x[1]=z`
        // stored element 0 `a`, and `x[-2]=z` resolved against the
        // phantom second element instead of failing).
        let structured = self.shell_state.variables.indexed_array_shape(name);
        let target_is_indexed_array = attrs.array || structured.is_some();
        let scalar_text: Option<String> = if target_is_indexed_array {
            None
        } else {
            self.shell_state.env_vars.get(name).cloned().or_else(|| {
                match self.shell_state.variables.get(name) {
                    Some(variable) => match &variable.value {
                        crate::shell::ShellValue::Scalar(value) => Some(value.clone()),
                        _ => None,
                    },
                    None => None,
                }
            })
        };
        let resolve_negative = |computed: i128| -> Option<usize> {
            if scalar_text.is_some() {
                // Max index 0: resolved = 0 + 1 + computed.
                let resolved = computed + 1;
                (resolved >= 0).then(|| usize::try_from(resolved).unwrap_or(usize::MAX))
            } else {
                // Through the parsed view: no storage clone, no re-parse.
                match self.shell_state.env_vars.indexed_view(name) {
                    Some(entries) => resolve_indexed_subscript_in(&entries, computed),
                    None => resolve_indexed_array_subscript("", computed),
                }
            }
        };
        if computed_index < 0 && resolve_negative(computed_index).is_none() {
            eprintln!(
                "{}{}: bad array subscript",
                self.error_prefix(),
                lhs_as_written()
            );
            // Bad-subscript class for the eval boundary (rubash#637).
            self.evalerror_subscript_pending.set(true);
            self.exit_code = 1;
            return true;
        }

        let index = if computed_index < 0 {
            let Some(index) = resolve_negative(computed_index) else {
                eprintln!(
                    "{}{}: bad array subscript",
                    self.error_prefix(),
                    lhs_as_written()
                );
                // Bad-subscript class for the eval boundary (rubash#637).
                self.evalerror_subscript_pending.set(true);
                self.exit_code = 1;
                return true;
            };
            index
        } else {
            let Ok(index) = usize::try_from(computed_index) else {
                return false;
            };
            index
        };
        // arrayfunc.c:425-434 resolves the index before bind_array_variable
        // checks readonly. An invalid negative index never reaches the bind.
        if attrs.readonly {
            eprintln!("{}{}: readonly variable", self.error_prefix(), name);
            self.exit_code = 1;
            return true;
        }
        let typed_index = i64::try_from(index).unwrap_or(i64::MAX);
        // Single-element in-place `+=` fast lane (e.g. `a[0]+=x` in a loop):
        // append directly onto the live cell's String allocation and rewrite
        // the single-element canonical mirror in place without cloning the
        // element three times or triggering budget-driven full reparses.
        let mut appended = false;
        if append
            && structured == Some((1, Some(typed_index)))
            && !(self.shell_state.env_vars.array_cells_dirty()
                && !self.shell_state.env_vars.cell_is_fresh(name))
            && !attrs.integer
            && !attrs.uppercase
            && !attrs.lowercase
            && !is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name)
            && self.shell_state.env_vars.get(name).is_some_and(|mirror| {
                let prefix_len = crate::executor::markers::STORAGE_WORD_PREFIX_STR.len();
                mirror.starts_with(STORAGE_WORD_PREFIX)
                    && mirror.ends_with(')')
                    && mirror.as_bytes().get(prefix_len) == Some(&b'(')
            })
        {
            let state = &mut self.shell_state;
            if let Some(updated) =
                state
                    .variables
                    .append_indexed_element_in_place(name, typed_index, value)
            {
                appended = replace_single_indexed_element_segment(
                    &mut state.env_vars,
                    name,
                    index,
                    updated,
                );
            }
        }
        // The old element is only read for `+=`; a plain `=` overwrites and
        // must not pay the cell lookup (structured) or a full mirror parse
        // (non-structured) at all.
        let element: std::borrow::Cow<'_, str> = if appended {
            std::borrow::Cow::Borrowed("")
        } else if append {
            let current_element = if structured.is_some() {
                self.shell_state
                    .variables
                    .get(name)
                    .and_then(|variable| match &variable.value {
                        crate::shell::ShellValue::IndexedArray(values) => {
                            values.get(&typed_index).cloned()
                        }
                        _ => None,
                    })
                    .unwrap_or_default()
            } else if let Some(scalar) = &scalar_text {
                // Conversion pending (rubash#2433): the pre-conversion
                // array has exactly one element — the verbatim scalar
                // at index 0 (arrayfunc.c:74-100 convert_var_to_array).
                if index == 0 {
                    scalar.clone()
                } else {
                    String::new()
                }
            } else {
                let current = self
                    .shell_state
                    .env_vars
                    .get(name)
                    .cloned()
                    .unwrap_or_default();
                indexed_array_entries(&current)
                    .get(&index)
                    .cloned()
                    .unwrap_or_default()
            };
            if attrs.integer {
                // GNU make_array_variable_value (arrayfunc.c:166) ->
                // make_variable_value (variables.c:2905): an integer
                // element append runs BOTH sides through the full evalexp
                // (expr.c), exactly like the assoc branch below — the old
                // split('+') evaluator stored 0 for `a[0]+='2*3'`
                // (rubash#1617).
                std::borrow::Cow::Owned(
                    (self.eval_integer_assignment_value(&current_element)
                        + self.eval_integer_assignment_value(value))
                    .to_string(),
                )
            } else {
                std::borrow::Cow::Owned(append_scalar_value(&current_element, value))
            }
        } else {
            std::borrow::Cow::Borrowed(value)
        };
        let element: std::borrow::Cow<'_, str> = if attrs.integer {
            std::borrow::Cow::Owned(self.eval_integer_assignment_value(&element).to_string())
        } else {
            element
        };
        // GNU arrayfunc.c:234 bind_array_var_internal inserts into the live
        // array after variables.c:2937 evalexp. Integer RHS evaluation can
        // add elements to this very array, invalidating the earlier shape.
        let structured = if attrs.integer {
            self.shell_state.variables.indexed_array_shape(name)
        } else {
            structured
        };
        // rubash#1401: `declare -u a; a[0]=abc` must uppercase the element
        // (GNU applies the case attribute on element store, not just
        // compound init and scalar assignment).
        let element: std::borrow::Cow<'_, str> = if attrs.uppercase {
            std::borrow::Cow::Owned(crate::locale::simple_uppercase(&element))
        } else if attrs.lowercase {
            std::borrow::Cow::Owned(crate::locale::simple_lowercase(&element))
        } else if is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name) {
            // rubash#1619: `declare -c a; a[0]=hello` stores Hello — the
            // capcase attribute lives only in the marker list (no typed
            // bit), so the attrs chain above cannot see it.
            std::borrow::Cow::Owned(super::variable_state::capitalize_value(&element))
        } else {
            element
        };
        // rubash#616 (plan Phase 1b): an append (index == max_index + 1) onto a
        // canonical mirror is applied in place — one structured insert plus the
        // exact segment the renderer would have appended — instead of a full
        // re-parse and re-render. Every other shape (overwrite, sparse insert,
        // readonly, no structured cell, non-canonical mirror) falls through to
        // the unchanged full path below, so this is a whitelist whose fallback
        // is the real path.
        if !appended {
            appended = match structured {
                Some((1, Some(max)))
                    if typed_index == max
                        && self
                            .shell_state
                            .variables
                            .get(name)
                            .is_none_or(|variable| !variable.readonly)
                        && self.shell_state.env_vars.get(name).is_some_and(|mirror| {
                            mirror.starts_with(STORAGE_WORD_PREFIX) && mirror.ends_with(')')
                        }) =>
                {
                    replace_single_indexed_element_segment(
                        &mut self.shell_state.env_vars,
                        name,
                        index,
                        element.as_ref(),
                    ) && self.shell_state.variables.extend_indexed_element(
                        name,
                        typed_index,
                        &element,
                        1,
                    )
                }
                Some((len, max))
                    if self
                        .shell_state
                        .variables
                        .get(name)
                        .is_none_or(|variable| !variable.readonly)
                        && match max {
                            Some(max) => typed_index == max + 1,
                            None => typed_index == 0,
                        }
                        && self.shell_state.env_vars.get(name).is_some_and(|mirror| {
                            mirror.starts_with(STORAGE_WORD_PREFIX) && mirror.ends_with(')')
                        }) =>
                {
                    // Mirror first, cell second: the caller's fallback re-parses
                    // the (already extended) mirror and re-inserts the same
                    // element, so a failed cell write still lands on the correct
                    // value instead of a stale mirror.
                    append_indexed_element_segment(
                        &mut self.shell_state.env_vars,
                        name,
                        index,
                        element.as_ref(),
                        false,
                    ) && self.shell_state.variables.extend_indexed_element(
                        name,
                        typed_index,
                        &element,
                        len + 1,
                    )
                }
                _ => false,
            };
        }
        // rubash#616 (overwrite/sparse-jump arm): 1b above handles only
        // index == max_index + 1. Any other shaped write with a complete
        // cell and a canonical mirror appends one duplicate segment in
        // O(segment) instead of re-parsing and re-rendering every element:
        // GNU array.c:516 array_insert overwrites in place and never
        // re-serialises. Every indexed reader folds duplicates through its
        // BTreeMap (last wins for value, distinct for keys/count, sorted
        // for order — verified), and the budget-seeded canonical render
        // below compacts. Falls through to the full path on any shape
        // mismatch, so this is a whitelist with the real path as fallback.
        if !appended {
            if let Some((len, _)) = structured {
                let mut budgeted = false;
                if let Some(budget) = self.shell_state.array_compact_budget.get_mut(name) {
                    if *budget > 0 {
                        *budget -= 1;
                        budgeted = true;
                    }
                }
                if budgeted
                    && self
                        .shell_state
                        .variables
                        .get(name)
                        .is_none_or(|variable| !variable.readonly)
                    && self.shell_state.env_vars.get(name).is_some_and(|mirror| {
                        mirror.starts_with(STORAGE_WORD_PREFIX) && mirror.ends_with(')')
                    })
                {
                    // An overwrite keeps the length; a new index grows it by
                    // one. The cell answers which (O(log n)); a wrong answer
                    // only costs a fallback, because extend verifies the size.
                    let expected_len = if self
                        .shell_state
                        .variables
                        .indexed_element(name, typed_index)
                        .is_some()
                    {
                        len
                    } else {
                        len.saturating_add(1)
                    };
                    let mirror_ok = append_indexed_element_segment(
                        &mut self.shell_state.env_vars,
                        name,
                        index,
                        element.as_ref(),
                        expected_len == len,
                    );
                    // Mirror first, cell second (same rationale as 1b): the
                    // canonical fallback re-parses the extended mirror and
                    // re-syncs the cell from it, so a failed cell write still
                    // lands on the correct value instead of a stale mirror.
                    if mirror_ok
                        && self.shell_state.variables.extend_indexed_element(
                            name,
                            typed_index,
                            &element,
                            expected_len,
                        )
                    {
                        appended = true;
                    } else {
                        // Not an appendable cell (or cell/mirror disagree) —
                        // drop the budget so the canonical path below rebuilds
                        // both and re-seeds.
                        self.shell_state.array_compact_budget.remove(name);
                    }
                }
            }
        }
        if !appended {
            let current = self
                .shell_state
                .env_vars
                .get(name)
                .cloned()
                .unwrap_or_default();
            // Scalar -> array conversion (rubash#2433): the seed is
            // the verbatim old value at element 0 (arrayfunc.c:74-100
            // convert_var_to_array, reached from bind_array_variable),
            // never a re-parse of the scalar's text as array storage.
            let mut entries = if let Some(scalar) = &scalar_text {
                BTreeMap::from([(0usize, scalar.clone())])
            } else {
                indexed_array_entries(&current)
            };
            entries.insert(index, element.into_owned());
            // rubash#616 (plan Phase 1a): the structured cell follows the
            // mirror in lockstep so `${#a[@]}` reads the count in O(1) (GNU
            // array.h:121 num_elements) instead of reparsing the render. The
            // in-place extension keeps the element-write loop off the O(n)
            // map rebuild.
            sync_typed_indexed_element(
                &mut self.shell_state.variables,
                name,
                typed_index,
                entries.get(&index).map(String::as_str).unwrap_or_default(),
                &entries,
            );
            // Re-seed the budget from the distinct entry count (BTreeMap is
            // already folded): that buys the next O(entries) appends for free
            // and keeps the storage string within twice its canonical length,
            // so reads stay O(entries). rubash#616 overwrite arm.
            let compact_budget = entries.len().max(32) as u32;
            self.shell_state
                .env_vars
                .insert(name.to_string(), format_indexed_array_storage(entries));
            self.shell_state
                .array_compact_budget
                .insert(name.to_string(), compact_budget);
        }
        if !attrs.array {
            mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, name);
        }
        // Same GNU owner as the assoc branch above: bind_array_variable
        // (arrayfunc.c:815 assign_array_element) allocates a real array
        // cell, so a declared-but-unset array becomes set the moment an
        // element is assigned. Clear the rubash declared-unset marker so
        // `${idx[*]@A}` renders the `=(...)` body (rubash#371).
        if attrs.declared_unset {
            unmark_env_name(&mut self.shell_state.env_vars, DECLARED_UNSET_VARS, name);
        }
        // Every arm above leaves the structured cell and the mirror in
        // lockstep (in-place segment append + cell extension, or the
        // canonical re-parse + sync): register the pair as synced for
        // the boundary verifier (rubash#1510).
        self.note_typed_cell_synced(name);
        if name == "PIPESTATUS" {
            // GNU arrayfunc.c assign_array_element converts whatever
            // PIPESTATUS cell exists (absent, scalar, valueless) into a
            // live ARRAY cell (variables.c:2798 make_new_array_variable);
            // mirror that into the shape state and rebuild the status
            // vector from the stored entries so the dynamic views agree
            // with the cell until the next command completion rewrites
            // it wholesale (rubash#1364).
            self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::LiveArray;
            unmark_env_name(&mut self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name);
            // Index-for-index sync (rubash#1364 R3): the stored form
            // is the array object the element assignment just wrote,
            // so a sparse element assignment (`PIPESTATUS[2]=5`)
            // stays sparse instead of collapsing to a dense vector
            // with zero-filled holes.
            self.shell_state.pipestatus = indexed_array_entries(
                &self
                    .shell_state
                    .env_vars
                    .get("PIPESTATUS")
                    .cloned()
                    .unwrap_or_default(),
            )
            .into_iter()
            .map(|(index, element)| (index as i64, element.trim().parse::<i32>().unwrap_or(0)))
            .collect();
        }
        // rubash#3097: every indexed store arm above (in-place append,
        // budgeted overwrite, canonical rebuild) converges here with
        // the element bind complete — the funnel note lives at this
        // single convergence, one bind, one note (subst.c:8169 ->
        // variables.c:6272), reading the NEW projection.
        self.note_locale_assignment(name);
        self.exit_code = 0;
        true
    }
}
