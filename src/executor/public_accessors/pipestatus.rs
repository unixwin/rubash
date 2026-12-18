use super::super::*;

/// array.c:516 array_insert over the sparse PIPESTATUS entry list:
/// an element already living at `index` is replaced in place (the
/// element count does not change); otherwise the entry is inserted
/// keeping the list sorted by index (rubash#1364 R3).
fn pipestatus_insert_or_replace(entries: &mut Vec<(i64, i32)>, index: i64, status: i32) {
    match entries.binary_search_by_key(&index, |(entry_index, _)| *entry_index) {
        Ok(position) => entries[position].1 = status,
        Err(position) => entries.insert(position, (index, status)),
    }
}

impl Executor {
    pub(in crate::executor) fn set_pipestatus<I>(&mut self, statuses: I)
    where
        I: IntoIterator<Item = i32>,
    {
        let statuses: Vec<i32> = statuses.into_iter().collect();
        self.set_pipestatus_slice(&statuses);
    }

    /// `set_pipestatus` over a status slice already in hand: the plan path
    /// writes one status per command and must not pay a `Vec` per call
    /// (rubash#3232 R2). `set_pipestatus` is this body behind a collect.
    pub(in crate::executor) fn set_pipestatus_slice(&mut self, statuses: &[i32]) {
        // GNU variables.c:6291 set_pipestatus_array stores into the
        // PIPESTATUS ARRAY object directly and never consults
        // att_readonly: the update lands iff the cell currently holds
        // an array object. A scalar cell (`PIPESTATUS=99`) or a
        // valueless att_invisible cell (`readonly PIPESTATUS` /
        // `declare -a PIPESTATUS` before materialization — array_cell
        // is NULL and array_insert fails silently) freezes the vector;
        // an absent cell is recreated as a fresh array
        // (make_new_array_variable), which is also how an `unset
        // PIPESTATUS` is undone by the very next command (rubash#1363,
        // rubash#1364).
        match self.shell_state.pipestatus_shape {
            crate::shell::state::PipestatusShape::Absent => {
                self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::LiveArray;
                unmark_env_name(
                    &mut self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "PIPESTATUS",
                );
                // make_new_array_variable creates an EMPTY array
                // object; entries left over from the unbound cell are
                // gone with it.
                self.shell_state.pipestatus.clear();
            }
            crate::shell::state::PipestatusShape::LiveArray => {}
            crate::shell::state::PipestatusShape::Scalar
            | crate::shell::state::PipestatusShape::Valueless
            | crate::shell::state::PipestatusShape::ValuelessArray => return,
        }
        // The write itself is variables.c:6291 set_pipestatus_array
        // over the sparse ARRAY object (rubash#1364 R3): an empty
        // array takes the statuses at indices 0..n; otherwise the
        // existing elements are replaced IN INDEX ORDER (which also
        // covers the count==1 fast case) and any remaining statuses
        // are written AT THEIR INDEX via array_insert (array.c:516)
        // — an insert landing on an occupied index replaces it, so a
        // sparse cell keeps its indices and its element count can
        // stay below the status count. Only when the cell holds MORE
        // elements than statuses does GNU delete: array_flush plus a
        // dense rebuild at 0..n, indices NOT preserved.
        let statuses: &[i32] = if statuses.is_empty() { &[0] } else { statuses };
        let entries = &mut self.shell_state.pipestatus;
        let count = entries.len();
        if count == 0 || count > statuses.len() {
            entries.clear();
            entries.extend(
                statuses
                    .iter()
                    .enumerate()
                    .map(|(index, status)| (index as i64, *status)),
            );
        } else {
            for (position, entry) in entries.iter_mut().enumerate() {
                entry.1 = statuses[position];
            }
            for (index, status) in statuses.iter().enumerate().skip(count) {
                pipestatus_insert_or_replace(entries, index as i64, *status);
            }
        }
        // GNU variables.c:6291 set_pipestatus_array writes the ONE
        // array object; rubash splits that object across the status
        // vector, the typed cell and the env mirror, so this writer
        // must move every representation together. The assignment
        // paths do (they rebuild the vector from the stored form);
        // this completion writer historically moved only the vector,
        // so a typed cell a user element assignment materialized
        // (`PIPESTATUS[2]=5`) kept the assigned value while the
        // mirror later rebuilt from the vector
        // (reconcile_pipestatus_mirror) — and the typed-cell
        // coherence verifier panicked on the disagreement
        // (rubash#2524). Sync cell and mirror from the vector
        // whenever they exist; absent representations stay absent
        // (the dynamic views own those faces).
        // rubash#3232 R2: a store whose mutators never named PIPESTATUS
        // cannot hold its array cell, so the ordered-map probe is skipped.
        let has_cell = !self.shell_state.variables.pipestatus_cell_untouched()
            && matches!(
                self.shell_state
                    .variables
                    .get("PIPESTATUS")
                    .map(|variable| &variable.value),
                Some(crate::shell::ShellValue::IndexedArray(_))
            );
        let has_mirror = self.shell_state.env_vars.get("PIPESTATUS").is_some();
        if has_cell || has_mirror {
            let entries_map: std::collections::BTreeMap<usize, String> = self
                .shell_state
                .pipestatus
                .iter()
                .map(|(index, status)| (*index as usize, status.to_string()))
                .collect();
            if has_cell {
                let cell: std::collections::BTreeMap<i64, String> = entries_map
                    .iter()
                    .map(|(index, value)| (*index as i64, value.clone()))
                    .collect();
                if let Some(variable) = self.shell_state.variables.get_mut("PIPESTATUS") {
                    variable.value = crate::shell::ShellValue::IndexedArray(cell);
                }
            }
            if has_mirror {
                let render = crate::executor::arrays::format_indexed_array_storage(entries_map);
                if self.shell_state.env_vars.get("PIPESTATUS") != Some(&render) {
                    self.shell_state
                        .env_vars
                        .insert("PIPESTATUS".to_string(), render);
                }
            }
            if has_cell {
                self.note_typed_cell_synced("PIPESTATUS");
            }
        }
    }

    /// Shape bookkeeping after a successful PIPESTATUS bind through
    /// the ordinary assignment path (variables.c bind_variable /
    /// arrayfunc.c assign_array_var_from_string). The stored result
    /// decides: an array-storage result means a compound bind (or a
    /// scalar bind onto an array cell, which GNU routes to element 0
    /// keeping the array) — the cell is a live array and the status
    /// vector syncs from the stored entries until the next command
    /// completion rewrites it. A scalar result creates a scalar cell
    /// out of an absent or valueless one (which set_pipestatus then
    /// leaves frozen, rubash#1364); on a live array the shape stays
    /// LiveArray. Either way the bind revives an `unset` dynamic cell
    /// as an ordinary variable, so the UNSET_DYNAMIC mark clears
    /// (variables.c:3839's unbind is undone by the new cell).
    pub(in crate::executor) fn note_pipestatus_assignment(&mut self) {
        let stored = self
            .shell_state
            .env_vars
            .get("PIPESTATUS")
            .cloned()
            .unwrap_or_default();
        // The shape derives from the STORED FORM plus the prior shape
        // only: the static ARRAY_VARS mark init applies to PIPESTATUS
        // names its nominal type, not this cell's shape — consulting
        // it here forced every scalar bind (`PIPESTATUS=99` as the
        // first command) into a live array GNU keeps scalar/frozen.
        if is_array_storage(&stored) {
            self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::LiveArray;
            unmark_env_name(
                &mut self.shell_state.env_vars,
                crate::executor::UNSET_DYNAMIC_VARS,
                "PIPESTATUS",
            );
            // The stored form IS the array object here (bind_variable
            // wrote it), so sync index-for-index: a sparse bind stays
            // sparse in the status state (rubash#1364 R3) instead of
            // collapsing into a dense vector with zero-filled holes.
            self.shell_state.pipestatus = indexed_array_entries(&stored)
                .into_iter()
                .map(|(index, element)| (index as i64, element.trim().parse::<i32>().unwrap_or(0)))
                .collect();
        } else if self.shell_state.pipestatus_shape
            != crate::shell::state::PipestatusShape::LiveArray
        {
            self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::Scalar;
            unmark_env_name(
                &mut self.shell_state.env_vars,
                crate::executor::UNSET_DYNAMIC_VARS,
                "PIPESTATUS",
            );
        }
    }

    /// PIPESTATUS cell-shape transitions for the attribute builtins
    /// (declare/typeset/local/export/readonly), applied after the
    /// builtin ran on the env table (rubash#1363/#1364). GNU creates
    /// the dynamic variable's cell at shell start with att_invisible
    /// and NO array object; naming it in an attribute builtin before
    /// it materializes leaves exactly that valueless cell behind —
    /// set_pipestatus_array's array_insert then fails silently
    /// forever (variables.c:6291 via array.c:516), which rubash models
    /// as the Valueless shape. An assignment operand instead binds a
    /// value, so it defers to note_pipestatus_assignment's post-state
    /// rule. `declare -a PIPESTATUS` on a scalar cell converts it to
    /// an array holding the scalar at [0] (variables.c
    /// convert_var_to_array), reviving the writer. Print mode creates
    /// nothing, so callers pass print_requested to stand down.
    pub(in crate::executor) fn note_pipestatus_attribute_operands(
        &mut self,
        args: &[String],
        print_requested: bool,
    ) {
        if print_requested {
            return;
        }
        // Function mode (`readonly -f`, `export -f`, `declare -f`):
        // the operands name functions, never the variable cell — GNU's
        // internal_getopt permutes options ahead of operands, so an
        // -f bundle anywhere before `--` decides the mode for all of
        // them. Stand down entirely.
        for arg in args {
            if arg == "--" {
                break;
            }
            if arg.len() > 1
                && (arg.starts_with('-') || arg.starts_with('+'))
                && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
                && arg[1..].contains('f')
            {
                return;
            }
        }
        let mut array_flag = false;
        for arg in args {
            if arg.len() > 1
                && (arg.starts_with('-') || arg.starts_with('+'))
                && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
            {
                if arg[1..].contains('a') {
                    array_flag = arg.starts_with('-');
                }
                continue;
            }
            if arg == "--" {
                continue;
            }
            let (raw_name, has_value) = match arg.split_once('=') {
                Some((name, _)) => (name, true),
                None => (arg.as_str(), false),
            };
            let base = raw_name.strip_suffix('+').unwrap_or(raw_name);
            let base = base.split('[').next().unwrap_or(base);
            if base != "PIPESTATUS" {
                continue;
            }
            if has_value {
                self.note_pipestatus_assignment();
                // rubash#1525: inside a function, an attribute
                // builtin's value operand binds a NEW frame cell
                // (make_local_variable) — a scalar result is a
                // scalar local shadowing any outer array whole, not
                // the permanent bind's element-0 write into the
                // array. note_pipestatus_assignment's post-state
                // rule keeps LiveArray for a scalar store, which is
                // only reachable here through such a fresh cell
                // (an existing array cell stores array form under
                // every other path), so note the scalar shape.
                if self.shell_state.function_depth > 0 {
                    if let Some(stored) = self.shell_state.env_vars.get("PIPESTATUS") {
                        if !is_array_storage(stored) {
                            self.shell_state.pipestatus_shape =
                                crate::shell::state::PipestatusShape::Scalar;
                        }
                    }
                }
                continue;
            }
            // rubash#1525: a bare operand inside a function creates
            // a valueless frame local (att_invisible) even over a
            // materialized outer array — the frame saved the name
            // (the snapshot key rode along) and no value is bound.
            // At top level the same operand is a no-op on an
            // existing cell, so the shape stands.
            if self.shell_state.function_depth > 0
                && !self.shell_state.env_vars.contains_key("PIPESTATUS")
                && self
                    .shell_state
                    .local_var_scopes
                    .last()
                    .is_some_and(|scope| {
                        scope.contains_key(crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY)
                    })
            {
                self.shell_state.pipestatus_shape = if array_flag {
                    crate::shell::state::PipestatusShape::ValuelessArray
                } else {
                    crate::shell::state::PipestatusShape::Valueless
                };
                unmark_env_name(
                    &mut self.shell_state.env_vars,
                    crate::executor::UNSET_DYNAMIC_VARS,
                    "PIPESTATUS",
                );
                continue;
            }
            match self.shell_state.pipestatus_shape {
                crate::shell::state::PipestatusShape::Scalar if array_flag => {
                    let scalar = self
                        .shell_state
                        .env_vars
                        .get("PIPESTATUS")
                        .cloned()
                        .unwrap_or_default();
                    self.shell_state.pipestatus =
                        vec![(0, scalar.trim().parse::<i32>().unwrap_or(0))];
                    self.shell_state.pipestatus_shape =
                        crate::shell::state::PipestatusShape::LiveArray;
                }
                crate::shell::state::PipestatusShape::Absent => {
                    // A bare operand before materialization leaves the
                    // att_invisible cell; `-a` on the operand gives that
                    // cell att_array, which `declare -p` renders even
                    // though the writer still cannot fill it.
                    self.shell_state.pipestatus_shape = if array_flag {
                        crate::shell::state::PipestatusShape::ValuelessArray
                    } else {
                        crate::shell::state::PipestatusShape::Valueless
                    };
                    unmark_env_name(
                        &mut self.shell_state.env_vars,
                        crate::executor::UNSET_DYNAMIC_VARS,
                        "PIPESTATUS",
                    );
                }
                crate::shell::state::PipestatusShape::Valueless if array_flag => {
                    self.shell_state.pipestatus_shape =
                        crate::shell::state::PipestatusShape::ValuelessArray;
                }
                _ => {}
            }
        }
    }

    /// `export -p` / `readonly -p` render from the env table alone, so
    /// a live PIPESTATUS array — its value lives in the shape/vector
    /// state, not the table — shows as a valueless `declare -x
    /// PIPESTATUS` line. GNU's print_var_list reads the same cell
    /// print_var does and emits the array form with its attributes
    /// (`declare -ax PIPESTATUS=([0]="0")`), so swap any valueless
    /// PIPESTATUS line in the buffered output for the dynamic view
    /// (rubash#1363). Only print modes emit such a line, so callers
    /// may invoke this unconditionally.
    pub(in crate::executor) fn substitute_pipestatus_print_line(&self, stdout: &mut Vec<u8>) {
        let Some(view) = self.dynamic_declaration_view("PIPESTATUS") else {
            return;
        };
        let Ok(text) = std::str::from_utf8(stdout) else {
            return;
        };
        // A live array's table line is only ever the valueless form.
        // Any other shape (scalar / valueless) renders through the
        // table with the static array mark baked in — `declare -ax
        // PIPESTATUS=([0]="99")` for a scalar cell — so every
        // PIPESTATUS line is the dynamic view's to replace.
        let live =
            self.shell_state.pipestatus_shape == crate::shell::state::PipestatusShape::LiveArray;
        let valueless_pipestatus_line = |line: &str| {
            if !line.starts_with("declare -") {
                return false;
            }
            if live {
                line.ends_with(" PIPESTATUS") && !line.contains('=')
            } else {
                line.ends_with(" PIPESTATUS") || line.contains(" PIPESTATUS=")
            }
        };
        if !text.lines().any(valueless_pipestatus_line) {
            return;
        }
        let mut replaced = text
            .lines()
            .map(|line| {
                if valueless_pipestatus_line(line) {
                    view.as_str()
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        if text.ends_with('\n') {
            replaced.push('\n');
        }
        *stdout = replaced.into_bytes();
    }

    pub(in crate::executor) fn pipestatus_values(&self) -> Vec<String> {
        // Shape-aware view of the PIPESTATUS cell (variables.c:6291):
        // a scalar cell reads as its single value, a valueless or
        // absent cell as an empty array, a live array as the vector.
        match self.shell_state.pipestatus_shape {
            crate::shell::state::PipestatusShape::Scalar => vec![self
                .shell_state
                .env_vars
                .get("PIPESTATUS")
                .cloned()
                .unwrap_or_default()],
            crate::shell::state::PipestatusShape::Valueless
            | crate::shell::state::PipestatusShape::ValuelessArray
            | crate::shell::state::PipestatusShape::Absent => Vec::new(),
            crate::shell::state::PipestatusShape::LiveArray => self
                .shell_state
                .pipestatus
                .iter()
                .map(|(_, status)| status.to_string())
                .collect(),
        }
    }

    /// Index-preserving sibling of `pipestatus_values`: the cell's
    /// elements as (index, value) pairs in ascending index order. A
    /// scalar cell is its value at index 0; valueless/absent cells
    /// have no elements (rubash#1364 R3).
    pub(in crate::executor) fn pipestatus_entries(&self) -> Vec<(i64, String)> {
        match self.shell_state.pipestatus_shape {
            crate::shell::state::PipestatusShape::Scalar => vec![(
                0,
                self.shell_state
                    .env_vars
                    .get("PIPESTATUS")
                    .cloned()
                    .unwrap_or_default(),
            )],
            crate::shell::state::PipestatusShape::Valueless
            | crate::shell::state::PipestatusShape::ValuelessArray
            | crate::shell::state::PipestatusShape::Absent => Vec::new(),
            crate::shell::state::PipestatusShape::LiveArray => self
                .shell_state
                .pipestatus
                .iter()
                .map(|(index, status)| (*index, status.to_string()))
                .collect(),
        }
    }

    /// GNU arrayfunc.c array_reference over the PIPESTATUS cell: a
    /// non-negative subscript names an INDEX (a sparse hole reads as
    /// unset, silently); a negative subscript resolves against the
    /// MAXIMUM index (max_index + 1 + subscript) and also reads as
    /// unset when the resolution lands on a hole or below zero — the
    /// caller decides whether an unresolvable negative subscript is
    /// the diagnostic-bearing case (see pipestatus_subscript_resolves).
    /// Non-array shapes follow the VT_VARIABLE arm of
    /// array_value_internal (arrayfunc.c:1571-1586, 1627-1628): the
    /// rebase is gated on array_p(var), so a scalar cell never rebases
    /// a negative subscript — element 0 is the value, every other
    /// subscript reads as unset, and a negative subscript is the
    /// INDEX_ERROR case (rubash#1555; the dense single-value view the
    /// generic paths used before the sparse rework wrongly rebased
    /// -1 onto the scalar value).
    pub(in crate::executor) fn pipestatus_element(&self, index: i128) -> Option<String> {
        if self.shell_state.pipestatus_shape != crate::shell::state::PipestatusShape::LiveArray {
            if self.shell_state.pipestatus_shape == crate::shell::state::PipestatusShape::Scalar
                && index == 0
            {
                return self.shell_state.env_vars.get("PIPESTATUS").cloned();
            }
            return None;
        }
        let entries = &self.shell_state.pipestatus;
        let resolved: i128 = if index < 0 {
            let max_index = entries.last().map(|(index, _)| *index as i128)?;
            max_index + 1 + index
        } else {
            index
        };
        if resolved < 0 {
            return None;
        }
        entries
            .iter()
            .find(|(entry_index, _)| *entry_index as i128 == resolved)
            .map(|(_, status)| status.to_string())
    }

    /// Whether a subscript on the PIPESTATUS cell resolves at all:
    /// only a negative subscript whose max-index resolution falls
    /// below zero is unresolvable — GNU's INDEX_ERROR posture in
    /// array_value_internal (arrayfunc.c:1580-1586), which the
    /// subscript-fetch sites render as `bad array subscript`. Missing
    /// elements at a resolvable index read as unset with no
    /// diagnostic. The rebase exists only for the array shape: a
    /// scalar/valueless/absent cell is VT_VARIABLE, where ANY
    /// negative subscript is unresolvable (rubash#1555 — the old
    /// dense-length formula let -1 "resolve" onto a scalar cell).
    pub(in crate::executor) fn pipestatus_subscript_resolves(&self, index: i128) -> bool {
        if index >= 0 {
            return true;
        }
        if self.shell_state.pipestatus_shape == crate::shell::state::PipestatusShape::LiveArray {
            return self
                .shell_state
                .pipestatus
                .last()
                .is_some_and(|(max_index, _)| *max_index as i128 + 1 + index >= 0);
        }
        false
    }
}
