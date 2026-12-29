use super::storage::quote_assoc_display_key;
use super::*;
use crate::executor::markers::{PARAM_NAME_END_MARKER, STORAGE_WORD_PREFIX};
use crate::executor::NamerefResolution;
use crate::executor::{
    assoc_hash_ordered_entries, assoc_hash_ordered_values, assoc_keys, assoc_nbuckets,
    dense_view_element, eval_conditional_arith_value_categorized_with_writes_and_state,
    IndexedSubscript, SubscriptSource, DECLARED_UNSET_VARS, NAMEREF_VARS,
};

/// Returns true if `name` is a dynamic/special shell variable whose arithmetic
/// evaluation may depend on live shell state or have side effects (e.g. `RANDOM`),
/// so it must not bypass the full `evalexp` pipeline.
#[inline]
fn is_dynamic_subscript_var(name: &str) -> bool {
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
/// Any other form returns `None` and falls back to full `evalexp`.
#[inline]
fn parse_clean_decimal_i64(s: &str) -> Option<i64> {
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

/// Parse a simple variable or `<var> <op> <uint>` subscript expression (with
/// optional `$` prefix on `<var>` and optional ASCII spaces around `<op>`).
/// Returns `(var_name, Option<(op_byte, rhs_nonneg_i64)>)`.
#[inline]
fn parse_simple_var_arith_subscript(key: &str) -> Option<(&str, Option<(u8, i64)>)> {
    let trimmed = key.trim_matches(|c: char| c == ' ' || c == '\t');
    let rest = trimmed.strip_prefix('$').unwrap_or(trimmed);
    let bytes = rest.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    let mut name_end = 1usize;
    while name_end < bytes.len()
        && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_')
    {
        name_end += 1;
    }
    let var_name = &rest[..name_end];
    let after_name = rest[name_end..].trim_start_matches([' ', '\t']);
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
    let rhs = parse_clean_decimal_i64(rhs_str)?;
    if matches!(op, b'/' | b'%') && rhs == 0 {
        return None;
    }
    Some((var_name, Some((op, rhs))))
}

impl Executor {
    pub(in crate::executor) fn indexed_array_stack(&self, name: &str) -> Vec<String> {
        match name {
            "PIPESTATUS" => return self.pipestatus_values(),
            "FUNCNAME" => {
                // GNU variables.c:1812-1824 make_funcname_visible: `unset
                // FUNCNAME` unbinds the cell and function entry never
                // re-creates it (find_variable fails), so ${FUNCNAME[0]}
                // stays empty for the rest of the shell (rubash#541).
                if is_marked_var(
                    &self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "FUNCNAME",
                ) {
                    // rubash#3534: the same mark is also the import
                    // severance record - a FUNCNAME imported as a scalar
                    // keeps its cell (GNU init_dynamic_array_var returns
                    // the imported cell as-is), and element reads see
                    // that scalar. A genuine `unset FUNCNAME` unbinds
                    // the cell entirely, so the #541 empty result is
                    // preserved whenever no scalar cell exists.
                    if let Some(variable) = self.shell_state.variables.get("FUNCNAME") {
                        if let crate::shell::ShellValue::Scalar(value) = &variable.value {
                            return vec![value.clone()];
                        }
                    }
                    return Vec::new();
                }
                // GNU pushes the synthetic bottom "main" frame ONLY when the
                // shell reads a script FILE (shell.c:1636-1648
                // open_shell_script: array_push (funcname_a, "main"));
                // `bash -s`/`bash -c` never enter open_shell_script, so the
                // frame does not exist and caller's FUNCNAME[expr+1] lookup
                // fails with EXECUTION_FAILURE (caller.def:108-121) —
                // `caller 1` at g->f depth is empty with status 1, not a
                // fabricated `main` line (issue #519). Same gating as the
                // dynamic_stack_array_values view.
                let mut stack = self.shell_state.function_name_stack.clone();
                // rubash#2058: fork-inherited frames beneath this
                // shell's own, with the main-frame rule applied to the
                // composed stack (same composition as the
                // dynamic_stack_array_values view).
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                if let Some(inherited) = inherited {
                    stack.extend(inherited.function_names.iter().cloned());
                }
                let has_main = self.has_script_main_frame()
                    || inherited.is_some_and(|frames| frames.has_main_frame);
                if has_main && !stack.is_empty() && stack.last().map(String::as_str) != Some("main")
                {
                    stack.push("main".to_string());
                }
                return stack;
            }
            "BASH_ARGC"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "BASH_ARGC",
                ) =>
            {
                return self.bash_argc_view()
            }
            "BASH_ARGV"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "BASH_ARGV",
                ) =>
            {
                return self.bash_argv_view()
            }
            "BASH_LINENO"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "BASH_LINENO",
                ) =>
            {
                return self.bash_lineno_view()
            }
            "BASH_SOURCE"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "BASH_SOURCE",
                ) =>
            {
                // Same gating as the dynamic_stack_array_values view:
                // without a script main frame (`bash -c`, stdin
                // scripts) the script-name bottom entry installed
                // with $0 is not a BASH_SOURCE frame (shell.c:1635-
                // 1650 pushes the synthetic bottom frames only for a
                // script FILE), so the raw stack's bottom entry is
                // dropped. Reading the raw stack here made the
                // no-argument `caller` print that entry — the shell's
                // own name/path — where GNU has no element at all and
                // caller.def:89-105 renders a literal NULL
                // (rubash#2142).
                let mut stack = self.shell_state.bash_source_stack.clone();
                // rubash#2058: same composition as the
                // dynamic_stack_array_values view — the pop drops the
                // $0 bottom entry, which a script parent's respawn
                // child never has in its raw stack; the inherited view
                // goes beneath.
                // rubash#3125: pop the bottom entry only when it
                // really is the recorded seed (same rule as the
                // dynamic_stack_array_values view).
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                let inherited_main = inherited.is_some_and(|frames| frames.has_main_frame);
                if !self.has_script_main_frame()
                    && !inherited_main
                    && self.bash_source_bottom_is_seed(&stack)
                {
                    stack.pop();
                }
                if let Some(inherited) = inherited {
                    stack.extend(inherited.sources.iter().cloned());
                }
                return stack;
            }
            _ => {}
        }
        self.shell_state
            .env_vars
            .get(name)
            .map(|value| array_values(value))
            .unwrap_or_default()
    }

    pub(in crate::executor) fn array_assignment_transform(&self, name: &str) -> String {
        if name == "PIPESTATUS" {
            // Real indices (rubash#1364 R3): the @A render of a sparse
            // cell keeps ([2]="0"), never a renumbered dense list.
            let rendered = self
                .pipestatus_entries()
                .into_iter()
                .map(|(index, value)| format!("[{index}]={}", quote_array_value(&value)))
                .collect::<Vec<_>>()
                .join(" ");
            return format!("declare -a {name}=({rendered})");
        }

        let Some(value) = self.shell_state.env_vars.get(name) else {
            // GNU array_var_assignment (subst.c:8680): a declared-unset array
            // (invisible cell or no value) renders `declare -<flags> name`
            // with no `=()` body, keeping the full attribute string.
            let flags = self.variable_assignment_flags(name, true);
            return format!("declare -{flags} {name}");
        };

        let flags = self.variable_assignment_flags(name, true);
        // GNU array_var_assignment (subst.c:8690-8691): a declared-unset
        // (invisible) array that still has a value cell drops the `=()` body
        // just like a missing cell. Rubash stores declared-unset arrays in
        // env_vars with a marker, so check the marker here.
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name) {
            return format!("declare -{flags} {name}");
        }
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
            let entries =
                assoc_hash_ordered_entries(value, assoc_nbuckets(&self.shell_state.env_vars, name));
            if entries.is_empty() {
                // GNU array_var_assignment (subst.c:8693-8697): a set-but-empty
                // array gets `=()` (val == 0 but var_isset); only invisible/unset
                // arrays drop the body.
                return format!("declare -{flags} {name}=()");
            }
            let rendered = entries
                .into_iter()
                .map(|(key, value)| {
                    format!(
                        "[{}]={}",
                        quote_assoc_display_key(&key),
                        quote_array_value(&value)
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            return format!("declare -{flags} {name}=({rendered} )");
        }

        if is_marked_array_var(&self.shell_state.env_vars, name) || is_array_storage(value) {
            let rendered = indexed_array_entries(value)
                .into_iter()
                .map(|(index, value)| format!("[{index}]={}", quote_array_value(&value)))
                .collect::<Vec<_>>()
                .join(" ");
            if rendered.is_empty() {
                // GNU array_var_assignment (subst.c:8693-8697): a set-but-empty
                // array gets `=()` (val == 0 but var_isset); only invisible/unset
                // arrays drop the body (new-exp15 uses the scalar ${foo@A} form
                // which goes through string_var_assignment, not this path).
                return format!("declare -{flags} {name}=()");
            }
            return format!("declare -{flags} {name}=({rendered})");
        }

        String::new()
    }

    pub(in crate::executor) fn array_element_parameter_value(
        &self,
        expression: &str,
    ) -> Option<String> {
        // A name with no `[` is not an array-element reference:
        // `parse_array_subscript` (arrays/storage.rs:182) splits on `[`, so
        // the uncached body below returns None for it. Bail BEFORE touching
        // the memo — every scalar parameter read (`${s}`, `${s#p}`, `$s`)
        // reaches here through shell_variable_value, and memoizing a scalar
        // miss allocated a `String` key + hash bucket per read for a result
        // that is never a subscript side-effect. Array-element expressions
        // (`name[sub]`) keep the exact memo path below.
        if !expression.contains('[') {
            return None;
        }
        // GNU param_expand resolves the subscript once per `${}` expansion;
        // the memo frame pushed by the embedded-parameter walkers dedups the
        // repeated identical fetches the `&self` helper layers make, so
        // `$((i++))` side effects run exactly once (AEPV_MEMO docs).
        if let Some(hit) = crate::executor::expand_braced_indices::aepv_memo_lookup(expression) {
            return hit;
        }
        let result = self.array_element_parameter_value_uncached(expression);
        crate::executor::expand_braced_indices::aepv_memo_store(expression, result.clone());
        result
    }

    /// Whether an assoc element read of `expression` (`name[key]`) was
    /// already settled by the typed cell in
    /// `array_element_parameter_value_uncached`: its assoc branch answers
    /// a hit itself, and when the freshness gate is open for the storage
    /// name and a structured assoc cell exists, its miss is authoritative
    /// (the cell is a complete mirror of the render, rubash#616 Phase 1a
    /// invariant) — the serialized storage cannot hold a value the cell
    /// lacks. Callers that would otherwise re-derive the element from the
    /// storage after the fetch returned None (the operator/array braced
    /// handler) consult this to skip the whole-storage clone + linear
    /// scan that can only agree with the cell, and to avoid evaluating a
    /// side-effecting subscript a second time (GNU evaluates it once per
    /// expansion). The check re-derives the fetch's own admission on the
    /// same names, so every state the fetch declines — nameref that does
    /// not resolve, assoc mark absent, gate closed, no assoc cell, the
    /// all-elements `*` form (which the fetch answers as a join, not an
    /// element) — reports false and the storage leg runs unchanged.
    pub(in crate::executor) fn assoc_element_fetch_settled(&self, expression: &str) -> bool {
        let Some((array_name, key)) = parse_array_subscript(expression) else {
            return false;
        };
        if key == "*" {
            return false;
        }
        let pre_attrs = self.shell_state.env_vars.attr_of(array_name);
        let storage_owned: String;
        let storage_name: &str = if pre_attrs.nameref {
            match self.resolved_variable_name(array_name) {
                Some(resolved) => {
                    storage_owned = resolved;
                    &storage_owned
                }
                None => return false,
            }
        } else {
            array_name
        };
        let assoc_marked = if pre_attrs.nameref {
            is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, storage_name)
        } else {
            pre_attrs.assoc
        };
        if !assoc_marked {
            return false;
        }
        if self.shell_state.env_vars.array_cells_dirty()
            && !self.shell_state.env_vars.cell_is_fresh(storage_name)
        {
            return false;
        }
        matches!(
            self.shell_state
                .variables
                .get(storage_name)
                .map(|variable| &variable.value),
            Some(crate::shell::ShellValue::AssociativeArray(_))
        )
    }

    /// rubash#2004: the settled assoc answer for a caller that already
    /// holds the EVALUATED key — the `${#name[key]}` length legs, which
    /// expand the subscript exactly once themselves (re-deriving it from
    /// the expression text here would double-evaluate a side-effecting
    /// subscript, the bug the F3 fix removed from the plain path).
    /// Admission and authority mirror the typed assoc fetch in
    /// `array_element_parameter_value_uncached` exactly: nameref resolved
    /// to its storage name, assoc mark judged on the storage name, the
    /// rubash#1510 freshness gate, and a structured assoc cell present —
    /// then the cell (a complete mirror of the render, rubash#616
    /// Phase 1a invariant) answers hit AND miss authoritatively:
    /// `Some(Some(value))` / `Some(None)`. `None` = not settled; the
    /// caller runs its storage leg unchanged. GNU anchor: assoc.c
    /// assoc_reference is a single hash lookup, hit or miss — the storage
    /// leg this bypasses cloned the whole render and re-hashed +
    /// linear-scanned it on EVERY `${#m[k]}` call (measured on master
    /// 16a42d78, Linux same-machine: length of a hit or missed key at
    /// n=10000 cost 479-1115us per call vs GNU 4-16us, growing ~x5-11
    /// per 10x of table size).
    pub(in crate::executor) fn assoc_element_value_settled(
        &self,
        array_name: &str,
        key: &str,
    ) -> Option<Option<String>> {
        let pre_attrs = self.shell_state.env_vars.attr_of(array_name);
        let storage_owned: String;
        let storage_name: &str = if pre_attrs.nameref {
            {
                let resolved = self.resolved_variable_name(array_name)?;
                storage_owned = resolved;
                &storage_owned
            }
        } else {
            array_name
        };
        let assoc_marked = if pre_attrs.nameref {
            is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, storage_name)
        } else {
            pre_attrs.assoc
        };
        if !assoc_marked {
            return None;
        }
        if self.shell_state.env_vars.array_cells_dirty()
            && !self.shell_state.env_vars.cell_is_fresh(storage_name)
        {
            return None;
        }
        if !matches!(
            self.shell_state
                .variables
                .get(storage_name)
                .map(|variable| &variable.value),
            Some(crate::shell::ShellValue::AssociativeArray(_))
        ) {
            return None;
        }
        Some(
            self.shell_state
                .variables
                .associative_element(storage_name, key)
                .map(str::to_string),
        )
    }

    fn array_element_parameter_value_uncached(&self, expression: &str) -> Option<String> {
        let (array_name, key) = parse_array_subscript(expression)?;

        // Fuse the per-read attribute probes (same discipline
        // as the element-write path): one attr_of answers nameref/assoc
        // together instead of two SipHash probes, and an unmarked base
        // skips resolved_variable_name's NotNameref String alloc via the
        // borrow below. assoc-ness is always judged on the STORAGE
        // (resolved) name, exactly as before: without a nameref the two
        // names are identical, with one the mark is re-checked below.
        let pre_attrs = self.shell_state.env_vars.attr_of(array_name);
        let storage_cow: std::borrow::Cow<'_, str> = if pre_attrs.nameref {
            std::borrow::Cow::Owned(self.resolved_variable_name(array_name)?)
        } else {
            std::borrow::Cow::Borrowed(array_name)
        };
        let storage_name = storage_cow.as_ref();
        let assoc_marked = if pre_attrs.nameref {
            is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, storage_name)
        } else {
            pre_attrs.assoc
        };
        // rubash#375: the six dynamic stack arrays divert to the live view
        // before any storage string is rendered — GNU keeps them as real
        // ARRAY objects (variables.c INIT_DYNAMIC_VAR), so an element read
        // is an O(1) array_reference, never a whole-array render+reparse
        // (bats' `bats_capture_stack_trace` reads three of them per stack
        // frame per DEBUG firing). Assoc-marked names keep the storage
        // path (`declare -A` over a name owns the assoc arm). The shared
        // key-expansion machinery below still runs for the dynamic names,
        // so subscript semantics (arithmetic side effects, `$(())`
        // memoization, quoting rules) are identical; only the element
        // fetch and the storage render are skipped.
        let dynamic_values = if assoc_marked {
            None
        } else {
            self.dynamic_stack_array_values(array_name)
        };
        if assoc_marked {
            // GNU parameters.c assoc_reference: a literal * subscript means
            // all elements, not the key "*"; a quoted * joins with IFS[0]
            // (string_list_pos_params). Expanded subscripts such as
            // assoc[$key] still look up the literal key (assoc13).
            if key == "*" {
                return Some(
                    assoc_hash_ordered_values(
                        &self.parameter_array_storage(array_name).unwrap_or_default(),
                        assoc_nbuckets(&self.shell_state.env_vars, storage_name),
                    )
                    .join(&self.ifs_first_char_separator()),
                );
            }
            let key = self.assoc_subscript_key(key);
            // GNU arrayfunc.c:1610-1618 array_value_internal (assoc arm):
            // akey = expand_subscript_string (t, 0); an EMPTY expanded key
            // is INDEX_ERROR — err_badarraysub (name) with the bare variable
            // name — and the expansion is empty. Unlike the length form's
            // expand_wdesc_error (subst.c:7550), the plain value form does
            // not fail the command: `echo ${m[$u]}` with $u unset prints the
            // diagnostic, expands empty, and the command's status is
            // unaffected (rubash#1148).
            if key.is_empty() {
                self.write_diagnostic_fd2(
                    format!(
                        "{}{}: bad array subscript\n",
                        self.diagnostic_prefix(),
                        array_name
                    )
                    .as_bytes(),
                );
                return Some(String::new());
            }
            // Typed-cell fast path, mirroring the indexed leg below: GNU
            // assoc.c:120 assoc_reference is a single hash_search over the
            // assoc table — O(1), never a walk of the whole table. The
            // mirror fetch clones the whole storage string and
            // assoc_value_at linear-scans it, so take the structured-cell
            // hit first under the same dirty gate (executor writes keep
            // the cell in sync with the mirror, while builtin-side writes
            // only set the dirty flag). Miss or dirty falls through to the
            // mirror path; assoc/dynamic/scalar bases never reach a typed
            // cell. The key expansion above already ran its subscript pass
            // with side effects (`$(...)`, RNG), and the mirror fetch below
            // is a pure read, so probing the cell first preserves GNU's
            // observable order while skipping the per-read O(n) clone+scan
            // on a typed hit.
            // Admission (rubash#1510): the global dirty bit OR a per-name
            // freshness proof — the bit is set by ANY unsynced mirror
            // write, but a name whose cell was proven/synced since its
            // last choked mirror write stays trustworthy (every mirror
            // write marks a tracked name stale at the VarTable choke
            // points), so one array's dirty write no longer forces every
            // other array's reads back onto the mirror path.
            if !self.shell_state.env_vars.array_cells_dirty()
                || self.shell_state.env_vars.cell_is_fresh(storage_name)
            {
                if let Some(cell_value) = self
                    .shell_state
                    .variables
                    .associative_element(storage_name, &key)
                {
                    let typed = cell_value.to_string();
                    // Safety net (debug builds = the test suite): the cell
                    // must agree with the mirror. A mismatch means a mirror
                    // write path missed its sync-or-dirty handling. The
                    // mirror is re-fetched on demand here so release builds
                    // (where debug_assert_eq! compiles out) skip the O(n)
                    // clone entirely on this fast path. A per-name-fresh
                    // hit skips the re-check (rubash#1510): the pair was
                    // already proven at the sync/boundary that made it
                    // fresh, so re-deriving the element from the mirror
                    // on every read was a duplicate Θ(n) proof.
                    #[cfg(debug_assertions)]
                    if !self.shell_state.env_vars.cell_is_fresh(storage_name) {
                        debug_assert_eq!(
                            Some(typed.clone()),
                            {
                                let mirror =
                                    self.parameter_array_storage(array_name).unwrap_or_default();
                                assoc_value_at(&mirror, &key)
                            },
                            "typed assoc cell disagrees with mirror for {storage_name}[{key}]"
                        );
                    }
                    return Some(typed);
                }
                // Gate trusted and a structured assoc cell exists: the
                // cell is a COMPLETE mirror of the render or absent
                // (rubash#616 Phase 1a invariant), so a lookup miss is
                // authoritative — the key is unset and the mirror scan
                // below could only agree. Answer directly instead of
                // cloning the whole mirror and linearly scanning it
                // (the assoc_get_miss shape: Θ(n) per missed read).
                // Names with no assoc cell (mirror-only or dynamic
                // views) keep the mirror path untouched.
                if matches!(
                    self.shell_state
                        .variables
                        .get(storage_name)
                        .map(|variable| &variable.value),
                    Some(crate::shell::ShellValue::AssociativeArray(_))
                ) {
                    return None;
                }
            }
            let storage_assoc = self.parameter_array_storage(array_name).unwrap_or_default();
            return assoc_value_at(&storage_assoc, &key);
        }
        // rubash#2424: while the dynamic face owns DIRSTACK, its typed
        // cell is only a print materialization of the
        // __RUBASH_DIR_STACK carrier — the stack builtins mutate the
        // carrier without touching the cell, so no freshness verdict
        // can admit the cell as a read source. The typed lanes below
        // are closed to it; the storage path answers from the carrier
        // render (parameter_array_storage's DIRSTACK arm). A plain
        // local/tempenv shadow owns a real cell and keeps the lanes.
        let dirstack_dynamic = storage_name == "DIRSTACK" && !self.dirstack_shadowed();
        // Negative-literal fast lane: a clean `-N` subscript normalizes to
        // `max_index + 1 - N` (GNU arrayfunc.c:1581 array_value_internal ->
        // `ind = array_max_index (array_cell (var)) + 1 + ind`, INDEX_ERROR
        // at :1582-1583 when still negative) without running evalexp, and
        // the element comes straight from the structured cell — no mirror
        // clone + full re-parse. Admission is a whitelist: `-` followed by
        // `[1-9][0-9]*` only (a leading zero would be octal in shell
        // arithmetic, so `-08` is an evalexp error, not -8). A clean
        // literal has no names, expansions, RNG draws or writes, so
        // skipping the expand+eval pipeline is observably identical when
        // it HITS. Every other shape — assoc bases (where `-1` is a literal
        // KEY, arrayfunc.c:1604-1625 assoc arm, never evalexp'd), dynamic
        // views, dirty cells, empty arrays, still-negative results, holes —
        // falls through to the slow path below, which owns all diagnostics
        // byte-for-byte.
        if dynamic_values.is_none()
            && !dirstack_dynamic
            && (!self.shell_state.env_vars.array_cells_dirty()
                || self.shell_state.env_vars.cell_is_fresh(storage_name))
        {
            if let Some(negative) = clean_negative_literal_subscript(key) {
                if let Some((_, Some(max_index))) =
                    self.shell_state.variables.indexed_array_shape(storage_name)
                {
                    let normalized = max_index
                        .checked_add(1)
                        .and_then(|base| base.checked_add(negative));
                    if let Some(normalized) = normalized {
                        if normalized >= 0 {
                            if let Some(cell_value) = self
                                .shell_state
                                .variables
                                .indexed_element(storage_name, normalized)
                            {
                                let typed = crate::executor::arrays::normalize_array_expanded_value(
                                    cell_value.to_string(),
                                );
                                // Same safety net as the non-negative typed probe below: the
                                // cell must agree with the mirror; release builds compile this
                                // re-fetch out and skip the O(n) clone entirely. Skipped for a
                                // per-name-fresh hit (rubash#1510, duplicate proof).
                                #[cfg(debug_assertions)]
                                if !self.shell_state.env_vars.cell_is_fresh(storage_name) {
                                    debug_assert_eq!(
                                        Some(typed.clone()),
                                        {
                                            let mirror = self
                                                .parameter_array_storage(array_name)
                                                .unwrap_or_default();
                                            resolve_indexed_array_subscript(
                                                &mirror,
                                                normalized as i128,
                                            )
                                            .and_then(|resolved| {
                                                array_value_at(&mirror, resolved)
                                            })
                                        },
                                        "typed cell disagrees with mirror for {storage_name}[{normalized}]"
                                    );
                                }
                                return Some(typed);
                            }
                        }
                    }
                }
            }
            // Non-negative twin of the lane above (rubash#4334): a clean
            // decimal literal subscript (literal_decimal_subscript's
            // whitelist — no leading zero, no whitespace beyond the trim
            // the evaluator itself applies) evaluates to itself, and its
            // expansion is the identity (digits carry no expansion site),
            // so the element comes straight from the structured cell
            // without the expand + scan-carry + evalexp pipeline below.
            // Admission mirrors the negative lane exactly: dynamic views,
            // the dynamic DIRSTACK and dirty cells fall through, and
            // every non-literal shape keeps the full pipeline with its
            // diagnostics byte-for-byte.
            if let Some(index) = crate::executor::arithmetic::literal_decimal_subscript(key) {
                if let Ok(typed_index) = i64::try_from(index) {
                    if let Some(cell_value) = self
                        .shell_state
                        .variables
                        .indexed_element(storage_name, typed_index)
                    {
                        let typed = crate::executor::arrays::normalize_array_expanded_value(
                            cell_value.to_string(),
                        );
                        // Same safety net as the negative lane above.
                        #[cfg(debug_assertions)]
                        if !self.shell_state.env_vars.cell_is_fresh(storage_name) {
                            debug_assert_eq!(
                                Some(typed.clone()),
                                {
                                    let mirror = self
                                        .parameter_array_storage(array_name)
                                        .unwrap_or_default();
                                    resolve_indexed_array_subscript(&mirror, index)
                                        .and_then(|resolved| array_value_at(&mirror, resolved))
                                },
                                "typed cell disagrees with mirror for {storage_name}[{index}]"
                            );
                        }
                        return Some(typed);
                    }
                    // Same completeness invariant as the post-eval
                    // shortcut below: under this gate an existing indexed
                    // cell that lacks the index proves the element unset.
                    if self
                        .shell_state
                        .variables
                        .indexed_array_cell(storage_name)
                        .is_some()
                    {
                        return None;
                    }
                }
            }
            // Simple variable / `<var> <op> <uint>` subscript fast lane
            // (`${a[i]}`, `${a[$i]}`, `${a[i%10]}`, `${a[i+1]}`, etc.):
            // when no pending subscript writes exist, the variable is a plain
            // non-dynamic scalar holding a clean decimal integer, and the
            // computed index is in-range (non-negative or resolves against
            // `max_index`), read straight from the structured cell without
            // allocating `key`, building an arith context, or invoking evalexp.
            if let Some((var_name, op_rhs)) = parse_simple_var_arith_subscript(key) {
                if !is_dynamic_subscript_var(var_name)
                    && crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                        .with(|w| w.borrow().is_empty())
                {
                    let var_attrs = self.shell_state.env_vars.attr_of(var_name);
                    if !var_attrs.nameref && !var_attrs.array && !var_attrs.assoc {
                        if let Some(raw_val) = self.shell_state.env_vars.get(var_name) {
                            if let Some(lhs) = parse_clean_decimal_i64(raw_val) {
                                let computed = match op_rhs {
                                    None => Some(lhs),
                                    Some((b'+', rhs)) => lhs.checked_add(rhs),
                                    Some((b'-', rhs)) => lhs.checked_sub(rhs),
                                    Some((b'*', rhs)) => lhs.checked_mul(rhs),
                                    Some((b'/', rhs)) => lhs.checked_div(rhs),
                                    Some((b'%', rhs)) => lhs.checked_rem(rhs),
                                    Some(_) => None,
                                };
                                if let Some(raw_index) = computed {
                                    let resolved_index = if raw_index >= 0 {
                                        Some(raw_index)
                                    } else {
                                        self.shell_state
                                            .variables
                                            .indexed_array_shape(storage_name)
                                            .and_then(|(_, max_opt)| max_opt)
                                            .and_then(|max_idx| {
                                                max_idx
                                                    .checked_add(1)
                                                    .and_then(|base| base.checked_add(raw_index))
                                            })
                                            .filter(|&n| n >= 0)
                                    };
                                    if let Some(typed_index) = resolved_index {
                                        if let Some(cell_value) = self
                                            .shell_state
                                            .variables
                                            .indexed_element(storage_name, typed_index)
                                        {
                                            return Some(
                                                crate::executor::arrays::normalize_array_expanded_value(
                                                    cell_value.to_string(),
                                                ),
                                            );
                                        }
                                        if self
                                            .shell_state
                                            .variables
                                            .indexed_array_cell(storage_name)
                                            .is_some()
                                        {
                                            return None;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Use expand_arithmetic_special_parameters for array subscripts so that
        // $- expands to 0 (not shell flags) in arithmetic contexts. See array.tests line 60.
        // For $((...)) subscripts, expand_arithmetic_special_parameters would
        // evaluate the arithmetic in a cloned env (losing side effects like
        // count++). Instead, detect $((...)) and evaluate directly with
        // eval_conditional_arith_value_with_writes which captures side effects.
        let key: std::borrow::Cow<'_, str> = if let Some(raw_expr) =
            crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(key)
        {
            // The resolved subscript text dedups across the layered `${}`
            // passes (SUB_RES_XPASS): the `:=` pre-scan, the assignment
            // apply, and the real expansion all resolve this same raw key.
            let memo_key = crate::executor::expand_braced_indices::sub_site_key(key);
            if let Some(hit) = memo_key
                .as_ref()
                .and_then(crate::executor::expand_braced_indices::sub_res_lookup)
            {
                std::borrow::Cow::Owned(hit)
            } else {
                // rubash#4768: GNU expand_arith_string expands nested
                // parameter/command/arithmetic substitutions (`${#words[@]}`,
                // `${i}`, `$(...)`, `$((...))`) as well as `$#`/`$-` inside
                // `$((...))` before evalexp.
                let expr = self.expand_arithmetic_special_parameters(raw_expr.trim());
                let expr = self.expand_embedded_parameters(&expr);
                let overlaid =
                    crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
                        &self.shell_state.env_vars,
                    );
                // GNU arrayfunc.c:1353 array_expand_index -> evalexp ->
                // expr.c:1183 expr_streval: dynamic variables resolve like
                // `$name` expansion — `${a[$((RANDOM%3))]}` advances the
                // same RNG state as `$((RANDOM%3))` (rubash#299).
                let dynamic_values = self.arith_dynamic_context();
                // GNU arrayfunc.c:1373-1377 array_expand_index clears
                // this_command_name around evalexp (rubash#3295).
                let (result, writes, actual_category) = {
                    let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                    eval_conditional_arith_value_categorized_with_writes_and_state(
                        &expr,
                        &overlaid,
                        Some(&self.shell_state.random_state),
                        Some(&dynamic_values),
                        if matches!(&overlaid, std::borrow::Cow::Borrowed(_)) {
                            Some(&self.shell_state.variables)
                        } else {
                            None
                        },
                    )
                };
                if !writes.is_empty() {
                    crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES.with(|w| {
                        w.borrow_mut().extend(writes);
                    });
                }
                match result {
                    Some(v) => {
                        let resolved = v.to_string();
                        if let Some(key) = memo_key {
                            crate::executor::expand_braced_indices::sub_res_store(
                                key,
                                resolved.clone(),
                            );
                        }
                        std::borrow::Cow::Owned(resolved)
                    }
                    // GNU evalexp raises the arithmetic expansion error for a
                    // failing subscript expression (`${a[$((1/0))]}` reports
                    // `1/0: division by 0 (error token is "0")` and abandons
                    // the command, subst.c array_variable_part -> expr.c
                    // evalerror); the read used to return empty silently
                    // (rubash#536). Mirror the embedded-walker rails: latch
                    // the category and let command_execute's
                    // abort_on_expansion_errors discard the command.
                    None => {
                        self.shell_state
                            .arithmetic_last_error_category
                            .set(actual_category);
                        let actual_fatal = self
                            .shell_state
                            .arithmetic_last_error_category
                            .take()
                            .is_some();
                        if !actual_fatal
                            && !crate::executor::arithmetic::arithmetic_expansion_is_fatal(&expr)
                        {
                            self.shell_state.arithmetic_nonfatal_error.set(true);
                        } else {
                            self.shell_state.arithmetic_fatal_error.set(true);
                        }
                        if !self.shell_state.arithmetic_expansion_error.replace(true) {
                            let message =
                                crate::executor::arithmetic::arithmetic_error_message(
                                    &expr,
                                    true,
                                    &self.shell_state.env_vars,
                                )
                                .unwrap_or_else(|| {
                                    format!(
                                        "{expr}: arithmetic syntax error in expression (error token is \"{expr}\")"
                                    )
                                });
                            eprintln!("{}{message}", self.error_prefix());
                        }
                        return None;
                    }
                }
            }
        } else if !key
            .bytes()
            .any(|b| matches!(b, b'$' | b'`' | b'\'' | b'"' | b'\\'))
        {
            // rubash#4334: no expansion site, quote or escape in the raw
            // subscript — expand_arithmetic_special_parameters is the
            // identity on such text (its `$#`/`$-` replaces need `$`, its
            // protection walk rewrites only quote/backslash bytes, and
            // the embedded walker expands only `$`/backquote spans and
            // strips quotes), the quote-strip below is a no-op without
            // quote bytes, and the scan carry can only hold this same
            // identity resolution (an expansion-free text queues no
            // subscript writes, and its pre-scan resolution is the text
            // itself in every environment). Hand the text to the
            // evaluator unchanged.
            std::borrow::Cow::Borrowed(key)
        } else {
            // GNU subst.c array_variable_part expands the subscript in a
            // double-quoted context: `"x"` loses its quotes before evalexp,
            // while `'x'` survives as literal text (sq is data in dq context)
            // and evalexp then rejects it as a string operand — `a[' ']`
            // fails "' ': operand expected" where `a[" "]` resolves to 0.
            // rubash#3085: a `$'...'` span in the raw subscript is ANSI-C
            // decoded to BARE content before the arith-context pass — GNU
            // expand_subscript_string -> expand_word_internal's `$'` arm
            // (ansicstr) — so `${a[$'1+2']}` evaluates `1+2` and
            // `${a[$'x y']}` errors on the trailing `y`, exactly like the
            // decoded text was written bare. Without this the span reached
            // the pass raw and its `$` plus the lexer's \x17 carrier
            // leaked into the error token. The decoded bytes ride the
            // span-data carriers (transform_arith_ansi_c_spans, Decode)
            // so the arith pass cannot re-read them as syntax; runs
            // before the `$"` decode below, the same order
            // expand_subscript_string_inner uses (a `$"` produced inside
            // a `$'...'` span is single-quoted data, and the locale
            // decoder's sq tracking leaves it alone).
            let decoded_ansi;
            let key = if key.contains("$'") {
                decoded_ansi = crate::executor::subscript_expansion::transform_arith_ansi_c_spans(
                    key,
                    crate::executor::subscript_expansion::ArithAnsiSpanMode::Decode,
                );
                decoded_ansi.as_str()
            } else {
                key
            };
            // rubash#3023: a `$"..."` span in the raw subscript is a
            // double-quoted span with quote-syntax markup (the lexer cooks
            // it that way, but raw subscript text bypasses the lexer).
            // Drop the dollar before the arith-context pass — otherwise
            // the `$` glues onto the content and `${a[$"1+2"]}` fails
            // "operand expected" on the token `$"1+2`.
            let decoded_locale;
            let key = if key.contains("$\"") {
                decoded_locale = crate::executor::arithmetic::decode_locale_quote_spans(key);
                decoded_locale.as_str()
            } else {
                key
            };
            // rubash#2595: the error pre-scan already resolved this
            // subscript (its evaluating fetch) — reuse the resolved text
            // instead of re-executing it; the real expansion reads the
            // element live. Out of scope (pre-scan) a resolution is
            // PEEKED, not consumed: identical fragments share the
            // scan's single evaluation, and the entry stays for the
            // real expansion. In scope (real expansion) it is
            // CONSUMED: each fragment's fetch takes exactly one entry,
            // so a later identical fragment re-expands — GNU evaluates
            // the substitution once per fragment.
            let in_word_scope = crate::executor::expand_braced_indices::word_ctx_active();
            let carried = if in_word_scope {
                crate::executor::expand_braced_indices::scan_carry_take(key)
            } else {
                crate::executor::expand_braced_indices::scan_carry_peek(key)
            };
            match carried {
                Some(expanded) => std::borrow::Cow::Owned(expanded),
                None => {
                    let writes_before =
                        crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                            .with(|w| w.borrow().len());
                    let expanded = self.expand_arithmetic_special_parameters(key);
                    let expanded = if expanded.len() >= 2
                        && expanded.starts_with('"')
                        && expanded.ends_with('"')
                    {
                        expanded[1..expanded.len() - 1].to_string()
                    } else {
                        expanded
                    };
                    // Only carry a pre-scan resolution the real expansion
                    // may replay: no deferred writes were queued during
                    // the resolution (a `$((i++))` inside the subscript
                    // must be re-evaluated, not replayed from stale
                    // text), and the raw text is carryable (no `$?`, no
                    // reference to a simulated bind). A real-expansion
                    // fetch never stores: its re-expansion belongs to
                    // this fragment alone.
                    if !in_word_scope
                        && crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                            .with(|w| w.borrow().len())
                            == writes_before
                        && crate::executor::expand_braced_indices::scan_carry_may_store(key)
                    {
                        crate::executor::expand_braced_indices::scan_carry_store(
                            key,
                            expanded.clone(),
                        );
                    }
                    std::borrow::Cow::Owned(expanded)
                }
            }
        };
        if key.trim() == "*" || key.trim() == "@" {
            return None;
        }
        // GNU subst.c array_variable_part -> array_expand_index -> evalexp:
        // the expanded subscript text is evaluated under no-expand rules, so
        // a surviving `$name`/`$(...)` fails "operand expected" (expr.c
        // evalerror aborts the command list) rather than being stored or
        // silently treated as index 0. The `key` above already received the
        // single expand_subscript_string pass, so it is Protected data here.
        let index = match self.eval_indexed_subscript_deferred(SubscriptSource::Protected(&key)) {
            IndexedSubscript::Index(index) => index,
            // `${a[]}`: GNU subst.c reports "bad substitution" for the
            // expansion, which parameter_errors turns into the dropped word;
            // keep the existing silent-failure shape here.
            IndexedSubscript::Empty => return None,
            IndexedSubscript::Error => return None,
        };
        // GNU arrayfunc.c:1582-1583 INDEX_ERROR(): a negative subscript that
        // still resolves negative (empty/unset array) prints err_badarraysub
        // and returns NULL — the expansion is empty but the command still
        // runs. This is the VALUE expansion path (not ${#arr[bad]} length
        // expansion which returns &expand_wdesc_error at subst.c:9955 and
        // abandons the command), so we must NOT set arithmetic_nonfatal_error.
        //
        // rubash#375: the six dynamic stack arrays read their element
        // straight from the live view (GNU keeps them as real ARRAY
        // objects, variables.c INIT_DYNAMIC_VAR — an element read is an
        // O(1) array_reference, never a whole-array rebuild); keep the
        // "bad array subscript" diagnostic for the unresolvable-negative
        // leg so the posture matches the storage path below.
        if let Some(values) = dynamic_values {
            // PIPESTATUS keeps sparse indices (rubash#1364 R3): the
            // element fetch resolves against the sparse cell, and the
            // diagnostic fires only when a negative subscript cannot
            // resolve against the maximum index — a hole at a
            // resolvable index reads as unset in silence, where the
            // dense view would have misreported values and errors.
            if self.resolved_variable_name(array_name).as_deref() == Some("PIPESTATUS") {
                return match self.pipestatus_element(index) {
                    Some(element) => Some(element),
                    None => {
                        if index < 0 && !self.pipestatus_subscript_resolves(index) {
                            eprintln!("{}{}: bad array subscript", self.error_prefix(), array_name);
                        }
                        None
                    }
                };
            }
            match dense_view_element(&values, index) {
                Some(element) => return Some(element),
                None => {
                    if index < 0 {
                        eprintln!("{}{}: bad array subscript", self.error_prefix(), array_name);
                    }
                    return None;
                }
            }
        }
        // Typed-cell fast path, hoisted BEFORE the mirror clone (#916
        // follow-up): executor writes keep the structured cell in sync
        // with the mirror, while builtin-side writes only set the dirty
        // flag (VarTable has no access to the structured store). Trust
        // the cell only when clean; otherwise fall through to the mirror
        // parse below. assoc/dynamic/scalar bases returned above or miss
        // the cell lookup and never return from here.
        //
        // GNU arrayfunc.c:1492 array_value_internal orders the read as
        // array_variable_part (variable lookup) -> array_expand_index
        // (arrayfunc.c:1356 expand_arith_string + evalexp, expr.c:1183
        // expr_streval) -> array_reference (element fetch): the subscript
        // above already ran its expand+evalexp pass with side effects
        // (`$((i++))`, RNG, PENDING_SUBSCRIPT_WRITES), and the mirror
        // fetch below is a pure read, so deferring it until after the
        // index is resolved preserves GNU's observable order while
        // skipping the per-read O(n) mirror clone on a typed hit.
        // Admission (rubash#1510): global dirty bit clear OR per-name
        // fresh, same discipline as the assoc leg above. The dynamic
        // DIRSTACK is never admitted (rubash#2424, see above).
        let gate_trusted = !dirstack_dynamic
            && (!self.shell_state.env_vars.array_cells_dirty()
                || self.shell_state.env_vars.cell_is_fresh(storage_name));
        if gate_trusted {
            if let Ok(typed_index) = i64::try_from(index) {
                if let Some(cell_value) = self
                    .shell_state
                    .variables
                    .indexed_element(storage_name, typed_index)
                {
                    let typed = crate::executor::arrays::normalize_array_expanded_value(
                        cell_value.to_string(),
                    );
                    // Safety net (debug builds = the test suite): the cell
                    // must agree with the mirror. A mismatch means a mirror
                    // write path missed its sync-or-dirty handling. The
                    // mirror is re-fetched on demand here so release builds
                    // (where debug_assert_eq! compiles out) skip the O(n)
                    // clone entirely on this fast path. A per-name-fresh
                    // hit skips the re-check (rubash#1510, duplicate proof).
                    #[cfg(debug_assertions)]
                    if !self.shell_state.env_vars.cell_is_fresh(storage_name) {
                        debug_assert_eq!(
                            Some(typed.clone()),
                            {
                                let mirror =
                                    self.parameter_array_storage(array_name).unwrap_or_default();
                                resolve_indexed_array_subscript(&mirror, index)
                                    .and_then(|resolved| array_value_at(&mirror, resolved))
                            },
                            "typed cell disagrees with mirror for {storage_name}[{index}]"
                        );
                    }
                    return Some(typed);
                }
            }
        }
        // Same completeness invariant as the assoc leg: under a trusted
        // gate, an existing indexed cell that lacks this index proves
        // the element unset — skip the mirror clone + re-parse the
        // fallthrough below would pay per hole read. Negative indices
        // stay with the mirror leg (it owns the rebase and the
        // bad-subscript diagnostic), as do dynamic views and names
        // without a complete cell (scalar bases, mirror-only arrays).
        if gate_trusted
            && index >= 0
            && dynamic_values.is_none()
            && self
                .shell_state
                .variables
                .indexed_array_cell(storage_name)
                .is_some()
        {
            return None;
        }
        // Mirror fetch for the remaining scalar/mirror legs only. The
        // assoc leg fetched its own mirror above (before subscript eval);
        // the dynamic leg never consumes a mirror (divert returned).
        let storage_opt = if dynamic_values.is_some() {
            None
        } else {
            self.parameter_array_storage(array_name)
        };
        let storage_is_none = storage_opt.is_none();
        let storage = storage_opt.unwrap_or_default();
        if !assoc_marked
            && dynamic_values.is_none()
            && !self.parameter_is_array_variable(storage_name)
        {
            // GNU subst.c get_var_and_type: a scalar base is VT_VARIABLE, so
            // element 0 is the whole string and no other element exists.
            // A negative subscript yields empty with the `bad array
            // subscript` diagnostic: array_value_internal
            // (arrayfunc.c:1580-1586) rebases a negative subscript ONLY
            // for array_p(var), so on a scalar (or unset/valueless) base
            // every negative subscript is INDEX_ERROR — err_badarraysub
            // fires inside the fetch itself, which is why the operator,
            // pattern, replacement and substring arms all report it in
            // GNU. This fetcher therefore owns the report, exactly like
            // its dynamic and mirror sibling legs below; the
            // braced-operator integer arm (expand_braced_ops) defers to
            // it (rubash#1555 — previously only the plain form reported,
            // via that arm, and the operator/pattern/substring fetches
            // stayed silent).
            // The scalar text must never be re-parsed as a list
            // (rubash#755). A dynamic scalar (RANDOM/SECONDS/...) reads
            // live: element 0 is the current dynamic value, shadowing
            // any stored seed text — the same dynamic-first precedence
            // plain `$name` expansion uses. An UNSET base has no
            // element 0 at all: report the reference as unset (None)
            // so `-`/`=`/`+`/`?` see an unset parameter, exactly like
            // any other missing element. A set-but-empty scalar keeps
            // its empty element 0.
            if index == 0 {
                if let Some(dynamic) = self.dynamic_parameter_value(storage_name) {
                    return Some(dynamic);
                }
                if storage_is_none {
                    return None;
                }
                return Some(crate::executor::shell_safe_value(&storage));
            }
            if index < 0 {
                eprintln!("{}{}: bad array subscript", self.error_prefix(), array_name);
            }
            return None;
        }
        let Some(index) = resolve_indexed_array_subscript(&storage, index) else {
            eprintln!("{}{}: bad array subscript", self.error_prefix(), array_name);
            return None;
        };

        array_value_at(&storage, index)
    }

    pub(in crate::executor) fn array_length(&self, name: &str) -> usize {
        if name == "GROUPS" && !self.groups_shadowed() {
            return self.groups_words().len();
        }
        // rubash#375: `${#BASH_LINENO[@]}` and friends count the live view
        // (GNU: array_num_elements over the maintained ARRAY object) —
        // no storage render + reparse for a length.
        if let Some(values) = self.dynamic_stack_array_values(name) {
            return values.len();
        }
        // rubash#616 (plan Phase 1a): the structured cell is the O(1) length
        // truth — GNU reads the `num_elements` count field directly
        // (subst.c:7533 `array_num_elements`, array.h:121) instead of
        // walking the storage render this fallback parses. A nameref name
        // skips the fast path: its mirror resolves through
        // resolved_variable_name inside parameter_array_storage, and the
        // structured cell is keyed by the raw name. RUBASH_ARRAY_STORE=0
        // bypasses the read entirely (Q4 escape hatch). Like the element
        // read path, the cell is only trusted when no unsynced builtin
        // write happened since the last executor sync.
        // rubash#914 (F3): the per-name freshness protocol also admits
        // the cell, as at the element read gates above.
        // rubash#2424: the dynamic DIRSTACK's cell is a print
        // materialization of the carrier, never a length source — the
        // storage fallback below renders the live stack.
        if array_store_enabled(&self.shell_state.env_vars)
            && !(name == "DIRSTACK" && !self.dirstack_shadowed())
            && (!self.shell_state.env_vars.array_cells_dirty()
                || self.shell_state.env_vars.cell_is_fresh(name))
        {
            if let Some(crate::shell::ShellValue::IndexedArray(entries)) = self
                .shell_state
                .variables
                .get(name)
                .map(|variable| &variable.value)
            {
                if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
                    return entries.len();
                }
            }
        }
        // Count through the per-name parsed view: no storage clone, no rehash.
        // The typed cell above stays limited to what it already answered:
        // some writers (`wait -p 'm[k]'`) leave an assoc cell behind the
        // string, so the string's parse is the only truth for the rest.
        if let Some(storage_name) = self.plain_array_storage_name(name) {
            let env = &self.shell_state.env_vars;
            return if self.is_assoc_parameter_array(&storage_name) {
                env.assoc_view(&storage_name).map_or(0, |view| view.len())
            } else {
                env.indexed_view(&storage_name).map_or(0, |view| view.len())
            };
        }
        // Left over: synthesized storage (a dynamic array, directly or through
        // a nameref) and unresolvable namerefs.
        // rubash#618: the storage string can carry a transient duplicated
        // `[k]=v` segment while an element-write burst runs ahead of its next
        // canonical render, and `array_values` counts segments. A GNU assoc
        // cell holds one binding per key (assoc.c assoc_insert overwrites in
        // place), so its length is the number of distinct keys the parse
        // folds out, not the number of segments in flight.
        if self.is_assoc_parameter_array(name) {
            if let Some(crate::shell::ShellValue::AssociativeArray(entries)) =
                self.plain_array_cell(name)
            {
                return entries.len();
            }
            return self
                .parameter_array_storage(name)
                .map(|value| {
                    crate::executor::assignment_helpers::assoc_entries_cached(&value).len()
                })
                .unwrap_or(0);
        }
        self.parameter_array_storage(name)
            .map(|value| array_values(&value).len())
            .unwrap_or(0)
    }

    /// The `env_vars` key whose string IS `parameter_array_storage(name)`:
    /// the nameref is followed once here, and the dynamic arrays (whose
    /// storage is synthesized per read) are not admitted. Length reads use it
    /// to work on the table's own value instead of a clone of it.
    pub(in crate::executor) fn plain_array_storage_name<'a>(
        &self,
        name: &'a str,
    ) -> Option<std::borrow::Cow<'a, str>> {
        let storage_name = if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
            std::borrow::Cow::Owned(self.resolved_variable_name(name)?)
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        (!crate::executor::dynamic_arrays::is_dynamic_array_name(&storage_name))
            .then_some(storage_name)
    }

    /// GNU subst.c get_var_and_type / arrayfunc.c valid_array_reference:
    /// whether `name` resolves to an ARRAY/ASSOC cell (VT_ARRAYVAR /
    /// VT_ASSOCVAR) rather than a scalar (VT_VARIABLE). The verdict comes
    /// from the cell's DECLARED type — the ARRAY/ASSOC mark tables, the
    /// structured cell in `shell_state.variables`, or the dynamic-array
    /// registry — never from the value's text. A scalar whose value merely
    /// LOOKS like array storage (`x='(a b c)'`) is still a scalar, so
    /// `"${x[@]}"` is one element and `${#x[@]}` is 1 (rubash#755); the old
    /// textual `is_array_storage` test re-parsed the scalar as a list.
    pub(in crate::executor) fn parameter_is_array_variable(&self, name: &str) -> bool {
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        if is_marked_array_var(&self.shell_state.env_vars, &resolved) {
            return true;
        }
        // Genuine indexed storage always carries the STORAGE_WORD_PREFIX
        // (`format_indexed_array_values`/`_storage`), and a scalar value
        // never does — so the prefix is an UNAMBIGUOUS array marker even
        // when the ARRAY/ASSOC table lags (e.g. `local v=("${foo[@]}")`
        // renders the prefixed storage before the mark lands). The BARE
        // `(a b c)` form is deliberately NOT accepted here: that is the
        // rubash#755 scalar shape. Assoc storage is bare `([k]=v)` but
        // always ASSOC-marked, so it is covered above.
        if self
            .shell_state
            .env_vars
            .get(&resolved)
            .is_some_and(|value| value.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX))
        {
            return true;
        }
        if matches!(
            self.shell_state
                .variables
                .get(&resolved)
                .map(|variable| &variable.value),
            Some(crate::shell::ShellValue::IndexedArray(_))
                | Some(crate::shell::ShellValue::AssociativeArray(_))
        ) {
            return true;
        }
        // rubash#2424: the dynamic registry answers for the dynamic
        // variable only while it is the visible binding. A plain
        // local/tempenv shadow of DIRSTACK has already given its
        // verdict through the marks and the typed cell above (a scalar
        // shadow is not an array, whatever the name's dynamic face is).
        if (resolved == "DIRSTACK" && self.dirstack_shadowed())
            || (resolved == "GROUPS" && self.groups_shadowed())
            || is_marked_var(
                &self.shell_state.env_vars,
                crate::executor::UNSET_DYNAMIC_VARS,
                &resolved,
            )
        {
            return false;
        }
        crate::executor::dynamic_arrays::is_dynamic_array_name(&resolved)
    }

    /// GNU assoc_subrange (assoc.c:244): on an associative array the
    /// substring offset is a 1-based position into the hash-ordered word
    /// list — `${a[*]:0}` and `${a[*]:1}` both start at the first element,
    /// `:2:1` returns the second element — and verify_substring_values
    /// (subst.c:8437) resolves a negative offset against n+1. Indexed
    /// arrays keep array_subrange's index-based semantics.
    pub(in crate::executor) fn array_subscript_range_values(
        &self,
        array_name: &str,
        offset: isize,
        length: Option<isize>,
    ) -> Option<Vec<String>> {
        let storage = self.parameter_array_storage(array_name)?;
        let resolved = self
            .resolved_variable_name(array_name)
            .unwrap_or_else(|| array_name.to_string());
        // The signed length reaches this function unchanged (rubash#1600):
        // the scalar branch below consumes it directly, while the array
        // branches keep treating a negative length as "no length" — for a
        // real array that case is the verify_substring_values error, which
        // the parameter error scan reports before expansion runs.
        let unsigned_length = length.and_then(|length| usize::try_from(length).ok());
        if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
            // GNU subst.c:9064 get_var_and_type resolves / on
            // a scalar to VT_VARIABLE, so parameter_brace_substring
            // (subst.c:9083-9099) applies the offset/length to the string
            // value itself rather than slicing an element list. The
            // array/scalar verdict is the CELL TYPE, not the value's text:
            // a scalar `x='(a b c)'` must not be sliced as a list
            // (rubash#755).
            let is_array = self.parameter_is_array_variable(&resolved);
            if !is_array {
                return Some(vec![crate::executor::parameter_substring(
                    &storage, offset, length,
                )]);
            }
            return Some(array_parameter_slice(&storage, offset, unsigned_length));
        }
        let values = assoc_hash_ordered_values(
            &storage,
            assoc_nbuckets(&self.shell_state.env_vars, &resolved),
        );
        let count = values.len() as i128;
        let start = if offset < 0 {
            offset as i128 + count + 1
        } else {
            offset as i128
        };
        if start < 0 || start > count {
            return Some(Vec::new());
        }
        let skip = (start - 1).max(0) as usize;
        Some(
            values
                .into_iter()
                .skip(skip)
                .take(unsigned_length.unwrap_or(usize::MAX))
                .collect(),
        )
    }

    /// The word-list values for a resolved nameref target text, when
    /// it is a valid `arr[@]' reference; the claim step of the
    /// unbraced-nameref-at word expansion, split out so a caller that
    /// already resolved the chain (expand_command_word_inner,
    /// rubash#4324 C1) can share the one resolution.
    pub(in crate::executor) fn unbraced_nameref_at_values_for_target(
        &self,
        target: &str,
    ) -> Option<Vec<String>> {
        let base = target.strip_suffix("[@]")?;
        // GNU valid_array_reference: base must be a plain identifier (the
        // subscript is exactly `[@]' here), so the reference re-expands as
        // an array element list.
        if !is_shell_name(base) {
            return None;
        }
        Some(self.indirect_target_values(target))
    }

    pub(in crate::executor) fn array_at_word_values(&self, word: &str) -> Option<Vec<String>> {
        self.array_at_word_values_with_raw_quote(word, false)
    }

    pub(in crate::executor) fn array_at_word_values_with_raw_quote(
        &self,
        word: &str,
        raw_quoted: bool,
    ) -> Option<Vec<String>> {
        let quoted_array_word = raw_quoted
            || (word.starts_with('"') && word.ends_with('"'))
            || word.starts_with(STORAGE_WORD_PREFIX);
        let word = word
            .strip_prefix('"')
            .and_then(|word| word.strip_suffix('"'))
            .unwrap_or(word);
        let word = word.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(word);
        if let Some(values) = self.array_transform_word_values(word, quoted_array_word, true) {
            return Some(values);
        }
        if let Some(values) = self.array_pattern_word_values(word, quoted_array_word, true) {
            return Some(values);
        }
        if let Some(body) = crate::executor::parameter_ops::whole_word_braced_parameter_body(word) {
            // A probe that does not claim the word must not leave
            // its offset/length diagnostics behind (rubash#3296):
            // the parse evaluates the operands and records events,
            // but only a claim owns them.
            let mark = crate::executor::arithmetic::arith_eval_events_len();
            if let Some(((name, offset, length), writes)) =
                self.parse_parameter_substring_with_writes(body)
            {
                if let Some(indirect_name) = self
                    .indirect_parameter_body(name)
                    .filter(|body| !body.is_empty())
                {
                    // rubash#4633: resolve every indirect holder (`y`,
                    // `y[@]`, `y[*]`, `y[0]`, specials) uniformly through
                    // `indirect_holder_target_name` instead of raw
                    // `env_vars.get(indirect_name)`, and never fall through
                    // to `name.strip_suffix("[@]")` with `!y` as an array.
                    let is_bare_nameref = is_shell_name(indirect_name)
                        && self.nameref_target_name(indirect_name).is_some();
                    if !is_bare_nameref {
                        if let Some(target_expr) = self
                            .indirect_holder_target_name(indirect_name)
                            .filter(|target| Self::is_valid_indirect_target(target))
                        {
                            if target_expr == "@" {
                                self.queue_pending_subscript_writes(writes);
                                return Some(
                                    crate::executor::positional_parameter_substring_with_zero(
                                        self.shell_state.positional_window(),
                                        &self.script_name_value(),
                                        offset,
                                        length,
                                    ),
                                );
                            }
                            let target_array_base = if quoted_array_word {
                                target_expr.strip_suffix("[@]")
                            } else {
                                target_expr
                                    .strip_suffix("[@]")
                                    .or_else(|| target_expr.strip_suffix("[*]"))
                            };
                            if let Some(base) = target_array_base {
                                self.queue_pending_subscript_writes(writes);
                                if base == "GROUPS" && !self.groups_shadowed() {
                                    return Some(slice_array_values(
                                        self.groups_words(),
                                        offset,
                                        length.and_then(|length| usize::try_from(length).ok()),
                                    ));
                                }
                                return self.array_subscript_range_values(base, offset, length);
                            }
                        }
                    }
                    crate::executor::arithmetic::truncate_arith_eval_events(mark);
                    return None;
                }
                let direct_array_base = if quoted_array_word {
                    name.strip_suffix("[@]")
                } else {
                    name.strip_suffix("[@]")
                        .or_else(|| name.strip_suffix("[*]"))
                };
                if let Some(array_name) = direct_array_base {
                    if quoted_array_word && array_name == "GROUPS" && !self.groups_shadowed() {
                        self.queue_pending_subscript_writes(writes);
                        return Some(slice_array_values(
                            self.groups_words(),
                            offset,
                            length.and_then(|length| usize::try_from(length).ok()),
                        ));
                    }
                    // rubash#3649: this parse's result is the expansion,
                    // so commit its offset/length arithmetic writes.
                    self.queue_pending_subscript_writes(writes);
                    return self.array_subscript_range_values(array_name, offset, length);
                }
            }
            crate::executor::arithmetic::truncate_arith_eval_events(mark);
        }
        if quoted_array_word {
            if let Some(values) = self.indirect_array_reference_word_values(word, true) {
                return Some(values);
            }
        }
        // subst.c:9988 parameter_brace_expand marks the @ list W_DOLLARAT.
        // With null IFS a scalar join would lose all field boundaries.
        if quoted_array_word
            || self
                .shell_state
                .env_vars
                .get("IFS")
                .is_some_and(|ifs| ifs.is_empty())
        {
            if let Some(prefix) = word
                .strip_prefix("${!")
                .and_then(|word| word.strip_suffix("@}"))
                // GNU subst.c:9974-9975 gates the `${!prefix@}` list form
                // on `legal_variable_starter(name[1])`; the name scanner
                // also stops at an operator byte, so `${!#%@}` is the `%`
                // removal on `${!#}`, never a name list (rubash#3784).
                .filter(|prefix| !prefix.is_empty() && is_shell_name(prefix))
            {
                let mut names = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    // GNU param_expand lists shell_variables only; invalid-name
                    // environment entries live in the invisible invalid_env
                    // table (variables.c:3307) and never match (issue #102).
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix))
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                names.sort_unstable();
                return Some(names);
            }
        }
        if quoted_array_word {
            if let Some(prefix) = word
                .strip_prefix("${!")
                .and_then(|word| word.strip_suffix("*}"))
                // Same GNU gate as the @ form above: `${!#%*}` ends in `*`
                // but its name head is the `%` operator, so the word is a
                // suffix removal, not `${!prefix*}` (rubash#3784).
                .filter(|prefix| !prefix.is_empty() && is_shell_name(prefix))
            {
                let mut names = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    // Same invalid_env exclusion as the @ form above (issue #102).
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix))
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                names.sort_unstable();
                return Some(vec![names.join(&self.ifs_first_char_separator())]);
            }
            if let Some(name) = word
                .strip_prefix("${!")
                .and_then(|word| word.strip_suffix("[@]}"))
            {
                let storage_name = self.resolved_variable_name(name)?;
                let storage = self.parameter_array_storage(name)?;
                if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &storage_name) {
                    return Some(assoc_keys(
                        &storage,
                        assoc_nbuckets(&self.shell_state.env_vars, &storage_name),
                    ));
                }
                // A scalar base has exactly one index, 0 (rubash#755).
                if !self.parameter_is_array_variable(&storage_name) {
                    return Some(vec!["0".to_string()]);
                }
                return Some(array_indices(&storage));
            }
            if let Some(name) = word
                .strip_prefix("${!")
                .and_then(|word| word.strip_suffix("[*]}"))
            {
                let storage_name = self.resolved_variable_name(name)?;
                let storage = self.parameter_array_storage(name)?;
                let keys = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &storage_name) {
                    assoc_keys(
                        &storage,
                        assoc_nbuckets(&self.shell_state.env_vars, &storage_name),
                    )
                } else if self.parameter_is_array_variable(&storage_name) {
                    array_indices(&storage)
                } else {
                    // Scalar base: the single index 0 (rubash#755).
                    vec!["0".to_string()]
                };
                return Some(vec![keys.join(&self.ifs_first_char_separator())]);
            }
        }
        if let Some(values) = self.indirect_array_reference_word_values(word, quoted_array_word) {
            return Some(values);
        }
        if quoted_array_word && word == "${GROUPS[*]}" && !self.groups_shadowed() {
            return Some(vec![self
                .groups_words()
                .join(&self.ifs_first_char_separator())]);
        }
        // GNU variables.c find_variable_nameref: an unbraced `$ref` word
        // whose nameref cell is an array-at reference (`arr[@]`) expands the
        // referenced array's elements -- quoted `[@]` yields one word per
        // element and `[*]` a single joined word (nameref18.sub
        // `recho "$ref"` yields argv[1..3] = <1> <2> <3>). A BRACED
        // `"${ref}"` stays scalar (parameter_brace_expand reads it through
        // the scalar name path), so only the unbraced form qualifies. A
        // trailing PARAM_NAME_END_MARKER is the quote-boundary marker the
        // lexer leaves on a quoted unbraced `$name` (`"$ref"` arrives as
        // `$ref\x13`), and it counts as quoting for the [*] join.
        let quoted_array_word = quoted_array_word || word.ends_with(PARAM_NAME_END_MARKER);
        let bare_name = word
            .strip_prefix('$')
            .filter(|name| !name.starts_with('{'))
            .map(|name| name.trim_end_matches(PARAM_NAME_END_MARKER))
            .filter(|name| is_shell_name(name));
        if let Some(name) = bare_name {
            if let NamerefResolution::Target(target) = self.nameref_resolution(name) {
                if let Some(array_name) = target.strip_suffix("[@]") {
                    if let Some(storage) = self.parameter_array_storage(array_name) {
                        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
                            return Some(assoc_hash_ordered_values(
                                &storage,
                                assoc_nbuckets(&self.shell_state.env_vars, array_name),
                            ));
                        }
                        return Some(array_values(&storage));
                    }
                } else if let Some(array_name) = target.strip_suffix("[*]") {
                    if let Some(storage) = self.parameter_array_storage(array_name) {
                        let values =
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
                                assoc_hash_ordered_values(
                                    &storage,
                                    assoc_nbuckets(&self.shell_state.env_vars, array_name),
                                )
                            } else {
                                array_values(&storage)
                            };
                        if quoted_array_word {
                            return Some(vec![values.join(&self.ifs_first_char_separator())]);
                        }
                        return Some(values);
                    }
                }
            }
        }
        // The [@]/[*] element list requires the word to be ONE `${}` span;
        // a trailing `[@]}` on a glued multi-expansion word (`${x}${a[@]}`)
        // must not admit it (whole_word_braced_parameter_body — see
        // iquote.sub `"${del:0:1}${a#d}"`).
        if !crate::executor::parameter_ops::braced_parameter_spans_whole_word(word) {
            return None;
        }
        let name = word.strip_prefix("${").and_then(|word| {
            if quoted_array_word {
                word.strip_suffix("[@]}")
            } else {
                word.strip_suffix("[@]}")
                    .or_else(|| word.strip_suffix("[*]}"))
            }
        })?;
        if name == "GROUPS" && !self.groups_shadowed() {
            return Some(self.groups_words());
        }
        let storage = self.parameter_array_storage(name)?;
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
            return Some(assoc_hash_ordered_values(
                &storage,
                assoc_nbuckets(&self.shell_state.env_vars, name),
            ));
        }
        if !self.parameter_is_array_variable(name) {
            // Scalar base: the list is the single whole-string element
            // (rubash#755). The caller field-splits an unquoted form.
            return Some(vec![crate::executor::shell_safe_value(&storage)]);
        }
        // GNU subst.c:12154 expand_word_internal passes literal bytes to
        // list_string (3119). For a marker-zone IFS, decode the serialized
        // elements into the same escaped units as IFS before splitting.
        // The writer's cached values may contain bare literal glyphs.
        if !quoted_array_word
            && self.shell_state.env_vars.get("IFS").is_some_and(|ifs| {
                ifs.chars()
                    .any(crate::executor::markers::is_marker_zone_char)
            })
        {
            if let Some(rendered) = storage.strip_prefix(STORAGE_WORD_PREFIX) {
                return Some(storage::rendered_array_values(rendered));
            }
        }
        Some(array_values(&storage))
    }

    pub(in crate::executor) fn array_transform_word_values(
        &self,
        word: &str,
        quoted_array_word: bool,
        split_indirect: bool,
    ) -> Option<Vec<String>> {
        let (raw_var_name, transform) =
            crate::executor::parameter_ops::whole_word_braced_parameter_body(word)
                .and_then(parse_parameter_transform)?;
        let resolved_owned = self.resolve_array_pattern_target(raw_var_name)?;
        let var_name = resolved_owned.as_str();
        if matches!(var_name, "@" | "*") {
            let effective_transform = match transform {
                ParameterTransform::KeyValueQuoted | ParameterTransform::KeyValueSplit => {
                    ParameterTransform::Quote
                }
                other if array_value_transform_splits_words(other) => other,
                _ => return None,
            };
            let starred = var_name == "*";
            let values = self
                .shell_state
                .positional_window()
                .iter()
                .map(|value| {
                    if effective_transform == ParameterTransform::Attributes {
                        String::new()
                    } else {
                        self.apply_parameter_transform_value(value, effective_transform)
                    }
                })
                .collect::<Vec<_>>();
            if quoted_array_word {
                if starred {
                    // GNU parameter_brace_transform serializes indirect `*`
                    // positional transforms with a literal space separator
                    // regardless of IFS.
                    return Some(vec![values.join(" ")]);
                }
                // GNU parameter_brace_transform serializes indirect `@`
                // positional transforms with space and re-splits on IFS;
                // when IFS does not contain `' '`, the space-joined result
                // remains a single word.
                let ifs_contains_space = self
                    .shell_state
                    .env_vars
                    .get("IFS")
                    .map(|ifs| ifs.contains(' '))
                    .unwrap_or(true);
                if !ifs_contains_space {
                    return if values.is_empty() {
                        Some(Vec::new())
                    } else {
                        Some(vec![values.join(" ")])
                    };
                }
                return Some(values);
            }
            if raw_var_name.starts_with('!') {
                return Some(field_split_array_values_with_ifs(
                    values,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                ));
            }
            return Some(values);
        }
        let (array_name, starred) = var_name
            .strip_suffix("[@]")
            .map(|name| (name, false))
            .or_else(|| var_name.strip_suffix("[*]").map(|name| (name, true)))?;
        if transform == ParameterTransform::Assignment {
            let value = self.parameter_assignment_transform(var_name);
            if quoted_array_word {
                if starred {
                    // GNU chk_atstar (subst.c:7642-7649): a QUOTED [*]
                    // subscript never sets contains_dollar_at, so
                    // expand_word_internal's final list_string split
                    // (subst.c:12134) does not run — the whole transform
                    // result is ONE word, `declare -A a=([k]="v" )`
                    // included (rubash#371).
                    return Some(vec![value]);
                }
                // QUOTED [@]: chk_atstar (subst.c:7630-7641) marks the word
                // like "$@", and the final list_string (istring, ifs, 1)
                // (subst.c:12134) splits the plain `declare -<flags> name`
                // prefix on IFS characters while the value body —
                // CTLESC-carried char-by-char by quote_string inside
                // array_var_assignment (subst.c:8703) — survives as one
                // field glued to the last prefix word.
                let ifs_separator = assignment_transform_split_separator_from_ifs(
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
                return Some(split_assignment_transform_words_on_ifs(
                    &value,
                    &ifs_separator,
                ));
            }
            return Some(vec![value]);
        }
        if transform == ParameterTransform::KeyValueQuoted {
            // The unquoted result goes through the caller's
            // field_split_array_values_with_ifs — matching GNU, where
            // quote_escapes (subst.c:8705) leaves whitespace bare so the
            // kvpair string splits while its quotes stay literal data.
            return Some(vec![self.parameter_key_value_transform(var_name, true)]);
        }
        if transform == ParameterTransform::KeyValueSplit {
            let values = self.array_key_value_split_transform_values(array_name)?;
            if quoted_array_word && starred {
                // GNU array_transform (subst.c:8869): @k hands the kv word
                // list to string_list_pos_params(itype, list, qflags), so a
                // quoted `*` joins every key/value word with IFS[0] into a
                // single word (dollar_star) while `@` stays per-word.
                return Some(vec![values.join(&self.ifs_first_char_separator())]);
            }
            if raw_var_name.starts_with('!') && !quoted_array_word {
                return Some(field_split_array_values_with_ifs(
                    values,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                ));
            }
            return Some(values);
        }
        if !array_value_transform_splits_words(transform) {
            return None;
        }
        let storage = self.parameter_array_storage(array_name);
        let values = if transform == ParameterTransform::Attributes {
            // GNU array_transform (subst.c:8856-8862): `arr[@]@a` on a
            // DECLARED-but-never-assigned array (array_cell == NULL)
            // returns var_attribute_string once — the attribute list
            // describes the variable itself. An assigned-but-empty array
            // (`foo=()`) has a real cell, so the 'a' transform maps over
            // its (empty) element list and yields nothing.
            let resolved = self.resolved_variable_name(array_name).unwrap_or_default();
            // DECLARED_UNSET marks the never-assigned cell (`declare -a x`),
            // matching GNU's array_cell(v) == NULL; `x=()` allocates a real
            // (empty) cell and clears the marker.
            let null_cell = storage.is_none()
                || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, &resolved);
            if null_cell {
                let attrs = self.parameter_attribute_transform(array_name);
                if attrs.is_empty() {
                    Vec::new()
                } else {
                    vec![attrs]
                }
            } else {
                let count = match storage.as_ref() {
                    Some(storage)
                        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) =>
                    {
                        assoc_hash_ordered_values(
                            storage,
                            assoc_nbuckets(&self.shell_state.env_vars, &resolved),
                        )
                        .len()
                    }
                    Some(storage) => self.array_base_element_values(array_name, storage).len(),
                    None => 0,
                };
                (0..count)
                    .map(|_| self.parameter_attribute_transform(array_name))
                    .collect()
            }
        } else {
            let storage = storage?;
            self.array_base_element_values(array_name, &storage)
                .into_iter()
                .map(|value| self.apply_parameter_transform_value(&value, transform))
                .collect::<Vec<_>>()
        };
        if quoted_array_word && starred {
            // GNU string_list_pos_params (subst.c:3030): a quoted `*` joins
            // with dollar_star (IFS[0]); an unquoted `*` stays a per-element
            // word list that the caller field-splits (W_SPLITSPACE).
            return Some(vec![values.join(&self.ifs_first_char_separator())]);
        }
        if split_indirect && raw_var_name.starts_with('!') && !quoted_array_word {
            return Some(field_split_array_values_with_ifs(
                values,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            ));
        }
        Some(values)
    }

    pub(in crate::executor) fn array_pattern_word_values(
        &self,
        word: &str,
        quoted_array_word: bool,
        split_indirect: bool,
    ) -> Option<Vec<String>> {
        let inner = crate::executor::parameter_ops::whole_word_braced_parameter_body(word)?;

        let finish_indirect = |values: Vec<String>, var_name: &str| -> Vec<String> {
            if split_indirect && var_name.starts_with('!') && !quoted_array_word {
                field_split_array_values_with_ifs(
                    values,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                )
            } else {
                values
            }
        };

        if let Some((var_name, pattern, operation)) = parse_indirect_pattern_removal(inner) {
            let target = self.resolve_array_pattern_target(var_name)?;
            // GNU subst.c:10320-10327 (`case '#': case '%':`): removal
            // skips the pattern expansion entirely when the parameter
            // word is absent or empty (rubash#3501). The gate reads the
            // JOINED word, so a one-element list holding "" is silent
            // only when the word is unquoted — a quoted one-"" list
            // carries the QUOTED_NULL marker and GNU diagnoses
            // (follow-up #3581). The scalar entry point already gates
            // this way; the list entry point expanded unconditionally.
            if self.pattern_word_is_silent(var_name, true, quoted_array_word) {
                return Some(vec![]);
            }
            let pattern = self.expand_parameter_pattern_word(pattern);
            return self
                .array_modified_word_values(&target, quoted_array_word, |value| {
                    remove_parameter_pattern(value, &pattern, operation, self.extglob_enabled())
                })
                .map(|values| finish_indirect(values, var_name));
        }

        if let Some((var_name, pattern, replacement, global)) = parse_parameter_replacement(inner) {
            let target = self.resolve_array_pattern_target(var_name)?;
            // GNU subst.c:9362-9367 parameter_brace_patsub returns NULL
            // before getpattern when the value is absent (rubash#3501):
            // an empty list is absent, but a one-"" list is present.
            if self.pattern_word_is_silent(var_name, false, false) {
                return Some(vec![]);
            }
            let pattern = self.expand_parameter_pattern_word(pattern);
            let replacement = self.expand_patsub_replacement_text(replacement);
            return self
                .array_modified_word_values(&target, quoted_array_word, |value| {
                    self.replace_patsub_pattern(value, &pattern, &replacement, global)
                })
                .map(|values| finish_indirect(values, var_name));
        }

        if let Some((var_name, operation, pattern)) = parse_parameter_case_mod(inner) {
            let target = self.resolve_array_pattern_target(var_name)?;
            // GNU subst.c:9604-9608 parameter_brace_casemod: same
            // absent-value gate as patsub (rubash#3501).
            if self.pattern_word_is_silent(var_name, false, false) {
                return Some(vec![]);
            }
            let pattern = self.expand_parameter_pattern_word(pattern);
            return self
                .array_modified_word_values(&target, quoted_array_word, |value| {
                    apply_parameter_case_mod(value, operation, &pattern)
                })
                .map(|values| finish_indirect(values, var_name));
        }

        None
    }

    /// rubash#4833: resolve a direct `name[@]`/`name[*]` subject or an
    /// indirect `!holder` (positional or named) whose target is `name[@]`,
    /// `name[*]`, `@`, or `*` so per-element operators preserve word
    /// boundaries instead of collapsing into the scalar path.
    fn resolve_array_pattern_target(&self, var_name: &str) -> Option<String> {
        if var_name.ends_with("[@]") || var_name.ends_with("[*]") {
            return Some(var_name.to_string());
        }
        let indirect_name = var_name.strip_prefix('!')?;
        if is_shell_name(indirect_name) && self.nameref_target_name(indirect_name).is_some() {
            return None;
        }
        let target = self.indirect_holder_target_name(indirect_name)?;
        if !Self::is_valid_indirect_target(&target) {
            return None;
        }
        if matches!(target.as_str(), "@" | "*")
            || target.ends_with("[@]")
            || target.ends_with("[*]")
        {
            Some(target)
        } else {
            None
        }
    }

    fn array_modified_word_values<F>(
        &self,
        var_name: &str,
        quoted_array_word: bool,
        modify: F,
    ) -> Option<Vec<String>>
    where
        F: Fn(&str) -> String,
    {
        if matches!(var_name, "@" | "*") {
            let values = self
                .shell_state
                .positional_window()
                .iter()
                .map(|value| modify(value))
                .collect::<Vec<_>>();
            if quoted_array_word && var_name == "*" {
                return Some(vec![values.join(&self.ifs_first_char_separator())]);
            }
            return Some(values);
        }
        let (array_name, starred) = var_name
            .strip_suffix("[@]")
            .map(|name| (name, false))
            .or_else(|| var_name.strip_suffix("[*]").map(|name| (name, true)))?;
        let storage = self.parameter_array_storage(array_name)?;
        let values = self
            .array_base_element_values(array_name, &storage)
            .into_iter()
            .map(|value| modify(&value))
            .collect::<Vec<_>>();
        if quoted_array_word && starred {
            return Some(vec![values.join(&self.ifs_first_char_separator())]);
        }
        Some(values)
    }

    /// The element list a `name[@]`/`name[*]` word expands to, honouring the
    /// cell type: an array/assoc base reads its storage entries, a scalar
    /// base is a one-element list holding the whole string (GNU subst.c
    /// get_var_and_type VT_VARIABLE), so a value that merely LOOKS like list
    /// storage is never re-parsed (rubash#755).
    fn array_base_element_values(&self, array_name: &str, storage: &str) -> Vec<String> {
        let resolved = self
            .resolved_variable_name(array_name)
            .unwrap_or_else(|| array_name.to_string());
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
            assoc_hash_ordered_values(
                storage,
                assoc_nbuckets(&self.shell_state.env_vars, &resolved),
            )
        } else if self.parameter_is_array_variable(array_name) {
            array_values(storage)
        } else {
            vec![storage.to_string()]
        }
    }

    fn array_key_value_split_transform_values(&self, array_name: &str) -> Option<Vec<String>> {
        let storage_name = self.resolved_variable_name(array_name)?;
        let storage = self.parameter_array_storage(array_name)?;
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &storage_name) {
            return Some(
                assoc_hash_ordered_entries(
                    &storage,
                    assoc_nbuckets(&self.shell_state.env_vars, &storage_name),
                )
                .into_iter()
                .flat_map(|(key, value)| [key, value])
                .collect(),
            );
        }
        Some(
            indexed_array_entries(&storage)
                .into_iter()
                .flat_map(|(index, value)| [index.to_string(), value])
                .collect(),
        )
    }

    fn indirect_array_reference_word_values(
        &self,
        word: &str,
        quoted_array_word: bool,
    ) -> Option<Vec<String>> {
        let indirect_name = crate::executor::parameter_ops::whole_word_braced_parameter_body(word)
            .and_then(|body| body.strip_prefix('!'))?;
        // A nameref indirection yields the referenced NAME itself, not the
        // target's value (GNU parameter_brace_expand_indir subst.c:7896
        // returns the nameref cell verbatim); leave those to the scalar
        // path.
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, indirect_name) {
            return None;
        }
        let target_expr = self.resolve_indirect_target_expr(indirect_name)?;
        self.indirect_target_word_values(&target_expr, quoted_array_word)
    }

    /// GNU parameter_brace_find_indir (subst.c:7839): the word after `!`
    /// is expanded first -- a positional number reads that parameter (so
    /// ${!1} sees the function's own arguments) and a shell name reads its
    /// value. The result is the parameter expression the indirection
    /// points at.
    pub(in crate::executor) fn resolve_indirect_target_expr(
        &self,
        indirect_name: &str,
    ) -> Option<String> {
        if let Ok(index) = indirect_name.parse::<usize>() {
            return self
                .shell_state
                .positional_window()
                .get(index.saturating_sub(1))
                .cloned();
        }
        if !is_shell_name(indirect_name) {
            return None;
        }
        self.shell_state.env_vars.get(indirect_name).cloned()
    }

    /// GNU chk_atstar (subst.c:7922) plus the array-indirection branch of
    /// parameter_brace_expand_indir (subst.c:7945-7958): the target value
    /// is re-expanded as a parameter. An `@`-target keeps $@ word
    /// semantics, a `*`-target keeps $* semantics, and a value ending in
    /// `[@]`/`[*]` expands the array's values as elements (new-exp9.sub).
    /// Quoted `[@]` yields one word per element; unquoted results are
    /// field split like the corresponding $@/$* word. Quoted `[*]` joins
    /// with IFS[0] into a single word (string_list_dollar_star).
    fn indirect_target_word_values(
        &self,
        target_expr: &str,
        quoted_array_word: bool,
    ) -> Option<Vec<String>> {
        match target_expr {
            "@" => {
                // Unquoted $@ is field split like any unquoted expansion
                // (new-exp.tests:196 `recho ${!foo}` with foo=@ splits the
                // `b c` parameter under the default IFS); quoted "$@" keeps
                // one word per parameter verbatim.
                return Some(if quoted_array_word {
                    self.shell_state.positional_window_cloned()
                } else {
                    field_split_positional_values_with_ifs(
                        self.shell_state.positional_window_cloned(),
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    )
                });
            }
            "*" => {
                return Some(if quoted_array_word {
                    vec![self
                        .shell_state
                        .positional_window()
                        .join(&self.ifs_first_char_separator())]
                } else {
                    field_split_positional_values_with_ifs(
                        self.shell_state.positional_window_cloned(),
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    )
                });
            }
            _ => {}
        }
        let starred = target_expr.ends_with("[*]");
        if !starred && !target_expr.ends_with("[@]") {
            return None;
        }
        let values = self.indirect_target_values(target_expr);
        if starred {
            if quoted_array_word {
                return Some(vec![values.join(&self.ifs_first_char_separator())]);
            }
        } else if quoted_array_word {
            return Some(values);
        }
        Some(field_split_array_values_with_ifs(
            values,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
        ))
    }

    pub(in crate::executor) fn ifs_first_char_separator(&self) -> String {
        match self.shell_state.env_vars.get("IFS") {
            Some(ifs) => ifs
                .chars()
                .next()
                .map(|separator| separator.to_string())
                .unwrap_or_default(),
            None => " ".to_string(),
        }
    }
}

fn array_value_transform_splits_words(transform: ParameterTransform) -> bool {
    matches!(
        transform,
        ParameterTransform::Quote
            | ParameterTransform::Escape
            | ParameterTransform::Prompt
            | ParameterTransform::Upper
            | ParameterTransform::UpperFirst
            | ParameterTransform::Lower
            // GNU list_transform (subst.c:8906) applies @a per element, so
            // `${arr[@]@a}` yields one attribute string per element.
            | ParameterTransform::Attributes
    )
}

/// The separator set for a quoted `[@]` assignment-transform result, per GNU
/// expand_word_internal (subst.c:12099-12135): `ifs_chars = ifs_value`, so
/// list_string splits on the current IFS characters; setifs (subst.c:12322)
/// substitutes `" \t\n"` when IFS is unset, and a set-but-null IFS hits the
/// `*ifs_chars ? ifs_chars : " "` fallback at subst.c:12134 — a literal
/// space, not "no split".
fn assignment_transform_split_separator_from_ifs(ifs: Option<&str>) -> String {
    match ifs {
        None => " \t\n".to_string(),
        Some("") => " ".to_string(),
        Some(value) => value.to_string(),
    }
}

/// Split a quoted `[@]` `@A` transform result the way GNU's final
/// list_string does: only the plain `declare -<flags> name` prefix is
/// breakable, because array_var_assignment (subst.c:8703) CTLESC-carries the
/// whole `=(...)` body. Attribute letters and shell names cannot contain
/// `=`, so the first `=` is the body boundary; the body stays attached to
/// the last prefix field (list_string drops empty fields like the IFS
/// splitter does).
fn split_assignment_transform_words_on_ifs(value: &str, ifs_separator: &str) -> Vec<String> {
    let (prefix, body) = match value.split_once('=') {
        Some((prefix, body)) => (prefix, Some(body)),
        None => (value, None),
    };
    let mut fields: Vec<String> = prefix
        .split(|ch: char| ifs_separator.contains(ch))
        .filter(|field| !field.is_empty())
        .map(str::to_string)
        .collect();
    match (body, fields.last_mut()) {
        (Some(body), Some(last)) => {
            last.push('=');
            last.push_str(body);
        }
        (Some(body), None) => fields.push(format!("={body}")),
        (None, _) => {}
    }
    fields
}
