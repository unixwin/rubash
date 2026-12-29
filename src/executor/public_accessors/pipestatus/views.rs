use super::super::super::*;

impl Executor {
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
