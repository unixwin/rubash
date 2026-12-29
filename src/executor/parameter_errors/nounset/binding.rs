//! Variable, array-element, and subscript binding checks for nounset.

use super::super::*;

mod element_and_value;

impl Executor {
    /// niubash#993 §1: does the in-order scan's simulated-binding table
    /// already hold a `:=`/`=` bind for `name`? Exact set-ness and
    /// set-unknown both count as bound — GNU's
    /// parameter_brace_expand_rhs (subst.c:7966) bound them by the time
    /// a later fragment is judged.
    pub(in crate::executor::parameter_errors) fn scan_sim_says_bound(&self, name: &str) -> bool {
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
    pub(in crate::executor::parameter_errors) fn nounset_variable_bound(&self, name: &str) -> bool {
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
    pub(in crate::executor::parameter_errors) fn array_scalar_form_is_bound(
        &self,
        name: &str,
        assoc_marked: bool,
    ) -> bool {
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
    pub(in crate::executor::parameter_errors) fn nounset_transform_target_bound(
        &self,
        name: &str,
    ) -> bool {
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
}
