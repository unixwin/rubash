use super::super::*;

impl Executor {
    /// Direct element-list view of the six dynamic stack arrays, mirroring
    /// exactly what the matching `parameter_array_storage` arms render —
    /// WITHOUT the storage-string round trip. GNU maintains BASH_LINENO,
    /// BASH_SOURCE, FUNCNAME, BASH_ARGV and BASH_ARGC as real ARRAY objects
    /// (variables.c INIT_DYNAMIC_VAR / push_call_frame), so an element read
    /// `${BASH_LINENO[$i]}` is an O(1) `array_reference` (array.c) — GNU
    /// never re-renders the whole array per subscript. rubash's scalar
    /// table stores these arrays only as rendered storage strings, so every
    /// indexed read, length read or set-ness test rebuilt and re-parsed the
    /// full `[0]=v [1]=v ...` text — measured at ~50µs per read under a
    /// DEBUG trap (bats' `bats_capture_stack_trace` reads three of these
    /// arrays per stack frame per firing; rubash#375). This view feeds the
    /// read-only fast paths; every writer still goes through the storage
    /// form, so the two representations cannot diverge (the view is rebuilt
    /// from the same live stacks on every call — content parity is by
    /// construction, not by cache).
    ///
    /// Returns None for names that are NOT one of the six dynamic stack
    /// arrays (or when nameref resolution fails, mirroring
    /// `parameter_array_storage`'s `resolved_variable_name` gate).
    pub(in crate::executor) fn dynamic_stack_array_values(
        &self,
        name: &str,
    ) -> Option<Vec<String>> {
        let name = self.resolved_variable_name(name)?;
        // rubash#3534: a stack name severed by UNSET_DYNAMIC_VARS -
        // a lifetime `unset` (variables.c:3839), or an imported cell
        // preserved as an ordinary scalar at init (variables.c:
        // 1255-1277) - is no longer a dynamic stack array: every
        // consumer of this view must fall through to the plain cell
        // (or its absence), exactly as for any ordinary name. The
        // FUNCNAME joins the gate as well: its in-view arm renders
        // the marked state as an empty array for frame composition,
        // but a severed name with a surviving scalar cell (the
        // imported case) must read as that scalar here too - and for
        // a genuinely unbound name None and an empty view are
        // indistinguishable to every caller audited for this gate.
        if matches!(
            name.as_str(),
            "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "BASH_SOURCE" | "FUNCNAME"
        ) && is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &name)
        {
            return None;
        }
        let values = match name.as_str() {
            "PIPESTATUS" => self.pipestatus_values(),
            "FUNCNAME" => {
                // Same att_invisibility as the storage arm
                // (variables.c:1812 make_funcname_visible): outside any
                // function the whole array reads as unset. `unset FUNCNAME`
                // unbinds the cell and function entry never re-creates it
                // (rubash#541).
                // rubash#2058: a respawn child born inside the parent's
                // function context reads as inside those frames too —
                // the fork preserved them even though this child's own
                // depth is 0.
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                let inherited_names: &[String] = inherited
                    .map(|frames| frames.function_names.as_slice())
                    .unwrap_or(&[]);
                // rubash#2482: a fatal ExitCode unwind leaks its frames
                // onto the stack (see shell/state.rs) — GNU's
                // make_funcname_visible clear (execute_cmd.c:5167)
                // sits on the epilogue path the longjmp skips, so the
                // array stays visible at depth 0 while leaked frames
                // remain (the EXIT trap reads them).
                if (self.shell_state.function_depth == 0
                    && inherited_names.is_empty()
                    && self.shell_state.exit_unwind_leaked_frames.get() == 0)
                    || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                {
                    Vec::new()
                } else {
                    let mut stack = self.shell_state.function_name_stack.clone();
                    stack.extend(inherited_names.iter().cloned());
                    let has_main = self.has_script_main_frame()
                        || inherited.is_some_and(|frames| frames.has_main_frame);
                    if has_main
                        && !stack.is_empty()
                        && stack.last().map(String::as_str) != Some("main")
                    {
                        stack.push("main".to_string());
                    }
                    stack
                }
            }
            // rubash#1110 item 4 + rubash#1051: execute_cmd.c's
            // push_args runs only in debugging_mode, so without
            // extdebug no call frame is ever pushed; the view still
            // shows the bottom frame once the arrays materialize
            // (a compat <= 44 call materializes it — see function
            // entry), which is why BASH_ARGV reads empty in an
            // arg-less shell at compat <= 44 without extdebug while
            // BASH_ARGC reads (0).
            "BASH_ARGV" => self.bash_argv_view(),
            "BASH_ARGC" => self.bash_argc_view(),
            "BASH_LINENO" => self.bash_lineno_view(),
            "BASH_SOURCE" => {
                let mut stack = self.shell_state.bash_source_stack.clone();
                // Without a main frame (`bash -c`, stdin scripts) the
                // script-name bottom entry installed with $0 is not a
                // BASH_SOURCE frame (see the storage arm's probe note).
                // rubash#2058: a respawn child of a script parent holds
                // only real frames in its raw stack (no $0 entry is
                // installed on the respawn birth path), so the pop must
                // not eat one; the inherited view — already rendered
                // by the parent — goes beneath the child's own frames.
                // rubash#3125: pop the bottom entry only when it
                // really is the recorded seed — an interactive session
                // never seeds, so its bottom entry is a real
                // sourced-file frame and must survive.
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
                stack
            }
            _ => return None,
        };
        Some(values)
    }

    /// Element 0 of the composed BASH_SOURCE view - the only element
    /// the per-command error-file stamp (current_error_file_name)
    /// reads. The general view (dynamic_stack_array_values) clones
    /// the whole source stack plus the fork-inherited sources on
    /// every call, and the stamp runs on EVERY command dispatch
    /// (rubash#4324 C2). Real frames only ever enter at index 0 and
    /// the seed pop only ever removes the LAST entry, so element 0
    /// is decided by the first one or two slots alone:
    /// - two or more own frames: element 0 is the innermost frame;
    /// - exactly one own frame: it is element 0 unless the seed pop
    ///   removes it, in which case the innermost inherited source is;
    /// - no own frames: the innermost inherited source, if any.
    ///   The nameref and UNSET_DYNAMIC_VARS gates are the same ones
    ///   the general view applies; a name that resolves AWAY from
    ///   BASH_SOURCE keeps the general path, which stays the single
    ///   implementation for every other shape.
    pub(in crate::executor) fn bash_source_first_value(&self) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        match self.nameref_resolution("BASH_SOURCE") {
            NamerefResolution::Target(target) => {
                if target != "BASH_SOURCE" {
                    return self
                        .dynamic_stack_array_values("BASH_SOURCE")
                        .and_then(|view| view.into_iter().next())
                        .map(Cow::Owned);
                }
            }
            NamerefResolution::Circular | NamerefResolution::MaxDepth => return None,
            NamerefResolution::Unresolved | NamerefResolution::NotNameref => {}
        }
        if is_marked_var(
            &self.shell_state.env_vars,
            UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        ) {
            return None;
        }
        let stack = &self.shell_state.bash_source_stack;
        let inherited = self.shell_state.inherited_fork_frames.as_ref();
        match stack.len() {
            2.. => stack.first().map(|name| Cow::Borrowed(name.as_str())),
            1 => {
                let inherited_main = inherited.is_some_and(|frames| frames.has_main_frame);
                if !self.has_script_main_frame()
                    && !inherited_main
                    && self.bash_source_bottom_is_seed(stack)
                {
                    inherited.and_then(|frames| {
                        frames
                            .sources
                            .first()
                            .map(|name| Cow::Borrowed(name.as_str()))
                    })
                } else {
                    stack.first().map(|name| Cow::Borrowed(name.as_str()))
                }
            }
            _ => inherited.and_then(|frames| {
                frames
                    .sources
                    .first()
                    .map(|name| Cow::Borrowed(name.as_str()))
            }),
        }
    }

    /// The scalar an operator test fetches for a bare dynamic stack
    /// array name: element 0 of the composed view, or None when the
    /// view has no element 0. GNU subst.c:10131 (parameter_brace_expand)
    /// sets var_is_set = (temp != NULL) where temp is the
    /// get_string_value fetch — element 0 of the ARRAY object
    /// (variables.c:1892 init_dynamic_array_var) — so an empty array
    /// (all five stack arrays under `bash -c` before any function call)
    /// is UNSET for `-`/`+`/`?`, never set-but-empty (rubash#2334).
    /// This is the same bound-ness `nounset_variable_bound` already
    /// applies for the nounset scan. PIPESTATUS is excluded: its sparse
    /// cell keeps its own element-0-by-index fetch (rubash#1364).
    /// A name severed by UNSET_DYNAMIC_VARS (either a lifetime `unset`
    /// per variables.c:3839 unbind_variable, or an imported scalar cell
    /// preserved at init per variables.c:1255-1277) is no longer a
    /// dynamic stack array and returns None so the caller falls through
    /// to the plain cell or its absence (rubash#4062). The outer Option
    /// is the applicability verdict: None means the name is not one of
    /// the live five stack arrays (the caller falls through to the
    /// generic fetches); Some(fetch) means the stack-array fetch DECIDES
    /// the value — fetch itself is None when element 0 is absent.
    pub(in crate::executor) fn dynamic_stack_array_scalar(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        let resolved = self.resolved_variable_name(name)?;
        if !matches!(
            resolved.as_str(),
            "BASH_SOURCE" | "BASH_LINENO" | "FUNCNAME" | "BASH_ARGV" | "BASH_ARGC"
        ) {
            return None;
        }
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &resolved) {
            return None;
        }
        Some(
            self.dynamic_stack_array_values(&resolved)
                .and_then(|values| values.into_iter().next()),
        )
    }

    /// `${name[@]}` / `${name[*]}` joined read of a dynamic stack array —
    /// the fast twin of `parameter_array_storage` + `join_array_parameter_
    /// values` for the six dynamic names: normalize each element (the
    /// storage round trip's unquote/normalize pass is identity on the raw
    /// view values) and join with the same `[@]`-space / `[*]`-IFS[0]
    /// rule (`join_expanded_array_values`). `expression` carries the
    /// `[@]`/`[*]` suffix, like every existing join call site. Returns
    /// None when the base name is not one of the six dynamic arrays.
    pub(in crate::executor) fn dynamic_array_joined(&self, expression: &str) -> Option<String> {
        let array_name = expression
            .strip_suffix("[@]")
            .or_else(|| expression.strip_suffix("[*]"))?;
        let values = self.dynamic_stack_array_values(array_name)?;
        let values = values
            .into_iter()
            .map(normalize_array_expanded_value)
            .collect::<Vec<_>>();
        Some(self.join_expanded_array_values(values, expression))
    }

    /// Whether `name` is one of the frame-stack array carriers whose
    /// storage dynamic_stack_array_values composes live (rubash#2710).
    pub(in crate::executor) fn is_frame_array_carrier(name: &str) -> bool {
        matches!(
            name,
            "FUNCNAME" | "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV"
        )
    }

    /// An env map overlaid with the composed frame-array storage for
    /// the given `-v` operand bases, for consumers whose lookup
    /// contract is env-only (builtins::test::variable_is_set): GNU
    /// test.c:650-677 `-v` runs find_variable over the LIVE array
    /// cells, but the carriers' env cells are refreshed only at frame
    /// push/pop (and FUNCNAME's is not materialized at all), so the
    /// bare map answers stale or blind (rubash#2710). The overlay
    /// inserts the composed storage in the same serialized form the
    /// cells themselves carry, so every branch of the env-only lookup
    /// (whole-name, [n], [@]) adjudicates it identically. None when no
    /// base is a carrier — the caller keeps borrowing the live map, so
    /// ordinary `-v` operands pay nothing.
    pub(in crate::executor) fn env_with_frame_arrays(
        &self,
        bases: &[&str],
    ) -> Option<crate::shell::var_table::VarTable> {
        let mut overlaid: Option<crate::shell::var_table::VarTable> = None;
        for base in bases {
            // GNU test.c:668 unary_operator sees the live array updated by
            // variables.c:6291 set_pipestatus_array. Preserve sparse indices
            // and leave scalar or valueless shadows to the ordinary lookup.
            if *base == "PIPESTATUS"
                && self.shell_state.pipestatus_shape
                    == crate::shell::state::PipestatusShape::LiveArray
            {
                if let Some(storage) = self.parameter_array_storage(base) {
                    let map = overlaid.get_or_insert_with(|| self.shell_state.env_vars.clone());
                    map.insert((*base).to_string(), storage);
                    map.mark_name(ARRAY_VARS, base);
                }
                continue;
            }
            if !Self::is_frame_array_carrier(base) {
                continue;
            }
            let Some(values) = self.dynamic_stack_array_values(base) else {
                continue;
            };
            let map = overlaid.get_or_insert_with(|| self.shell_state.env_vars.clone());
            map.insert((*base).to_string(), format_indexed_array_values(values));
        }
        overlaid
    }
}
