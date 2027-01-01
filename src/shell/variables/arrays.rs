//! Indexed and associative array element/bulk operations for `VariableStore`.

use super::*;

impl VariableStore {
    pub fn indexed_element(&self, name: &str, index: i64) -> Option<&str> {
        match &self.get(name)?.value {
            ShellValue::IndexedArray(values) => values.get(&index).map(String::as_str),
            _ => None,
        }
    }

    pub fn associative_element(&self, name: &str, key: &str) -> Option<&str> {
        match &self.get(name)?.value {
            ShellValue::AssociativeArray(values) => values.get(key).map(String::as_str),
            _ => None,
        }
    }

    pub fn set_indexed_element(
        &mut self,
        name: &str,
        index: i64,
        value: impl Into<String>,
    ) -> Result<(), &'static str> {
        self.note_cell_candidate(name);
        let variable = self
            .map_mut(name)
            .entry(name.to_string())
            .or_insert_with(|| {
                Rc::new(Variable {
                    value: ShellValue::IndexedArray(BTreeMap::new()),
                    ..Variable::scalar("")
                })
            });
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return Err("readonly variable");
        }
        if matches!(variable.value, ShellValue::Scalar(_)) {
            variable.value = ShellValue::IndexedArray(BTreeMap::new());
        }
        match &mut variable.value {
            ShellValue::IndexedArray(values) => {
                values.insert(index, value.into());
                Ok(())
            }
            ShellValue::AssociativeArray(_) => {
                Err("cannot assign indexed element to associative array")
            }
            ShellValue::Scalar(_) => unreachable!(),
        }
    }

    pub fn replace_indexed_array<I, V>(&mut self, name: &str, values: I) -> Result<(), &'static str>
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        self.note_cell_candidate(name);
        let variable = self
            .map_mut(name)
            .entry(name.to_string())
            .or_insert_with(|| {
                Rc::new(Variable {
                    value: ShellValue::IndexedArray(BTreeMap::new()),
                    ..Variable::scalar("")
                })
            });
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return Err("readonly variable");
        }
        if !matches!(variable.value, ShellValue::IndexedArray(_)) {
            variable.value = ShellValue::IndexedArray(BTreeMap::new());
        }
        let ShellValue::IndexedArray(entries) = &mut variable.value else {
            unreachable!();
        };
        entries.clear();
        for (index, value) in values.into_iter().enumerate() {
            entries.insert(index as i64, value.into());
        }
        Ok(())
    }

    /// rubash#616 (plan Phase 1a): replace the structured indexed cell while
    /// PRESERVING the caller's keys. `replace_indexed_array` is dense by
    /// position (it enumerates the values), which cannot carry a sparse
    /// array across — `a=([5]=x [2]=y)` must stay `{2,5}`, not `{0,1}`
    /// (GNU array.c array_insert keeps the real index). Same readonly
    /// refusal as the dense form.
    pub fn replace_indexed_array_entries<I, V>(
        &mut self,
        name: &str,
        entries: I,
    ) -> Result<(), &'static str>
    where
        I: IntoIterator<Item = (i64, V)>,
        V: Into<String>,
    {
        self.note_cell_candidate(name);
        let variable = self
            .map_mut(name)
            .entry(name.to_string())
            .or_insert_with(|| {
                Rc::new(Variable {
                    value: ShellValue::IndexedArray(BTreeMap::new()),
                    ..Variable::scalar("")
                })
            });
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return Err("readonly variable");
        }
        if !matches!(variable.value, ShellValue::IndexedArray(_)) {
            variable.value = ShellValue::IndexedArray(BTreeMap::new());
        }
        let ShellValue::IndexedArray(values) = &mut variable.value else {
            unreachable!();
        };
        values.clear();
        for (index, value) in entries {
            values.insert(index, value.into());
        }
        Ok(())
    }

    /// rubash#616 (plan Phase 1a): extend an ALREADY-structured indexed cell
    /// by one element without rebuilding the map. Returns `false` when the
    /// cell is absent, of another shape, readonly, or when the resulting
    /// size disagrees with `expected_len` (the caller's own parse of the
    /// mirror it is about to render); the caller then performs the full
    /// structured sync, which drops a refused cell. The size check keeps the
    /// "complete or absent" invariant self-healing instead of trusting the
    /// cell blindly: the element-write loop is the array battery's hot path
    /// and a full `BTreeMap` rebuild per element made it measurably slower
    /// than the pre-#616 baseline (GNU array.c:516 `array_insert` appends to
    /// the ARRAY object in O(1)).
    pub fn extend_indexed_element(
        &mut self,
        name: &str,
        index: i64,
        value: &str,
        expected_len: usize,
    ) -> bool {
        self.note_cell_candidate(name);
        if !self.unshare_if_bound(name) {
            return false;
        }
        let Some(variable) = self.map_mut(name).get_mut(name) else {
            return false;
        };
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return false;
        }
        let ShellValue::IndexedArray(entries) = &mut variable.value else {
            return false;
        };
        entries.insert(index, value.to_string());
        entries.len() == expected_len
    }

    /// Assoc analogue of `extend_indexed_element` for the single-element
    /// assoc read fast path: extend an ALREADY-structured assoc cell by one
    /// binding without rebuilding the map. Returns `false` when the cell is
    /// absent, of another shape, readonly, or when the resulting size
    /// disagrees with `expected_len` (the caller's own unique-key count);
    /// the caller then performs the full structured sync, which drops a
    /// refused cell. GNU assoc.c `assoc_insert` overwrites the binding in
    /// place — an O(1) hash op, never a table re-serialisation.
    pub fn extend_associative_element(
        &mut self,
        name: &str,
        key: &str,
        value: &str,
        expected_len: usize,
    ) -> bool {
        self.note_cell_candidate(name);
        if !self.unshare_if_bound(name) {
            return false;
        }
        let Some(variable) = self.map_mut(name).get_mut(name) else {
            return false;
        };
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return false;
        }
        let ShellValue::AssociativeArray(entries) = &mut variable.value else {
            return false;
        };
        entries.insert(key.to_string(), value.to_string());
        entries.len() == expected_len
    }

    /// rubash#616 (plan Phase 1a): refresh a complete indexed cell from a
    /// freshly parsed mirror WITHOUT rebuilding it, when the new map is an
    /// extension of the current one. This is the append-shaped case the
    /// compound write path (`a+=(...)`) hits once per iteration; a full
    /// rebuild there copies every value per write, which made the
    /// compound-append battery measurably slower than the pre-#616 baseline
    /// (GNU `array.c:516 array_insert` appends to the ARRAY object and
    /// `array.h:121` counts it — nothing is re-serialised).
    ///
    /// The retained prefix is **verified key-by-key**, not assumed: a cell
    /// that is not an exact prefix of `parsed` returns `false` and the caller
    /// performs the full sync. That keeps this a cache-refresh, never a
    /// second source of truth. Returns `true` only when the cell is now
    /// exactly `parsed`.
    pub fn extend_indexed_array_from_parsed(
        &mut self,
        name: &str,
        parsed: &BTreeMap<usize, String>,
    ) -> bool {
        self.note_cell_candidate(name);
        if !self.unshare_if_bound(name) {
            return false;
        }
        let Some(variable) = self.map_mut(name).get_mut(name) else {
            return false;
        };
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return false;
        }
        let ShellValue::IndexedArray(cell) = &mut variable.value else {
            return false;
        };
        if parsed.len() < cell.len() {
            return false;
        }
        if !cell.iter().zip(parsed.iter()).all(|((a, va), (b, vb))| {
            i64::try_from(*b).map(|b| b == *a).unwrap_or(false) && va == vb
        }) {
            return false;
        }
        let tail = parsed
            .iter()
            .skip(cell.len())
            .map(|(index, value)| (i64::try_from(*index).unwrap_or(i64::MAX), value.clone()))
            .collect::<Vec<_>>();
        for (index, value) in tail {
            cell.insert(index, value);
        }
        true
    }

    /// rubash#616 (plan Phase 1b): `(len, max_index)` of a complete indexed
    /// cell, or `None` when `name` is not an indexed cell. This is GNU's
    /// `ARRAY` shape — `num_elements` and `max_index` (array.h:30-41) — read
    /// without touching the mirror render, so the element-write path can
    /// decide whether a write is an append (index == max_index + 1) in
    /// O(log n) instead of re-parsing the whole array.
    pub fn indexed_array_shape(&self, name: &str) -> Option<(usize, Option<i64>)> {
        match self.get(name).map(|variable| &variable.value) {
            Some(ShellValue::IndexedArray(values)) => {
                Some((values.len(), values.keys().next_back().copied()))
            }
            _ => None,
        }
    }

    /// rubash#616 (plan Phase 1c): the structured cell for `name` — GNU's
    /// ARRAY object — or `None` when `name` holds no indexed cell. The
    /// compound-append scan seeds from this instead of re-parsing the rendered
    /// mirror, so an append-only `a+=(...)` never materialises the whole
    /// element map (GNU assign_compound_array_list edits the ARRAY object in
    /// place, arrayfunc.c:700). The 1a invariant — the cell is a COMPLETE
    /// mirror of the render or absent — is what makes the seed equivalent to
    /// that parse.
    pub fn indexed_array_cell(&self, name: &str) -> Option<&BTreeMap<i64, String>> {
        match self.get(name).map(|variable| &variable.value) {
            Some(ShellValue::IndexedArray(values)) => Some(values),
            _ => None,
        }
    }

    pub fn replace_associative_array<I, K, V>(
        &mut self,
        name: &str,
        values: I,
    ) -> Result<(), &'static str>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.note_cell_candidate(name);
        let variable = self
            .map_mut(name)
            .entry(name.to_string())
            .or_insert_with(|| {
                Rc::new(Variable {
                    value: ShellValue::AssociativeArray(HashMap::new()),
                    ..Variable::scalar("")
                })
            });
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return Err("readonly variable");
        }
        if !matches!(variable.value, ShellValue::AssociativeArray(_)) {
            variable.value = ShellValue::AssociativeArray(HashMap::new());
        }
        let ShellValue::AssociativeArray(entries) = &mut variable.value else {
            unreachable!();
        };
        entries.clear();
        for (key, value) in values {
            entries.insert(key.into(), value.into());
        }
        Ok(())
    }

    pub fn set_associative_element(
        &mut self,
        name: &str,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), &'static str> {
        self.note_cell_candidate(name);
        let variable = self
            .map_mut(name)
            .entry(name.to_string())
            .or_insert_with(|| {
                Rc::new(Variable {
                    value: ShellValue::AssociativeArray(HashMap::new()),
                    ..Variable::scalar("")
                })
            });
        let variable = Rc::make_mut(variable);
        if variable.readonly {
            return Err("readonly variable");
        }
        if matches!(variable.value, ShellValue::Scalar(_)) {
            variable.value = ShellValue::AssociativeArray(HashMap::new());
        }
        match &mut variable.value {
            ShellValue::AssociativeArray(values) => {
                values.insert(key.into(), value.into());
                Ok(())
            }
            ShellValue::IndexedArray(_) => {
                Err("cannot assign associative element to indexed array")
            }
            ShellValue::Scalar(_) => unreachable!(),
        }
    }

    pub fn remove_indexed_element(
        &mut self,
        name: &str,
        index: i64,
    ) -> Result<Option<String>, &'static str> {
        let Some(variable) = self.get_mut(name) else {
            return Ok(None);
        };
        if variable.readonly {
            return Err("readonly variable");
        }
        match &mut variable.value {
            ShellValue::IndexedArray(values) => Ok(values.remove(&index)),
            _ => Ok(None),
        }
    }

    pub fn remove_associative_element(
        &mut self,
        name: &str,
        key: &str,
    ) -> Result<Option<String>, &'static str> {
        let Some(variable) = self.get_mut(name) else {
            return Ok(None);
        };
        if variable.readonly {
            return Err("readonly variable");
        }
        match &mut variable.value {
            ShellValue::AssociativeArray(values) => Ok(values.remove(key)),
            _ => Ok(None),
        }
    }
}
