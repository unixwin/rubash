//! Typed shell variable storage.
//!
//! GNU Bash references: `variables.c`, `array.c`, `assoc.c`, and
//! `builtins/declare.def`. The executor's legacy environment map remains an
//! adapter while callers migrate to this owner.

use std::cmp::Ordering;
#[cfg(debug_assertions)]
use std::collections::HashSet;
use std::collections::{btree_map, BTreeMap, HashMap};
use std::fmt;
use std::iter::Peekable;
use std::rc::Rc;

#[cfg(debug_assertions)]
use super::cow::CowStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellValue {
    Scalar(String),
    IndexedArray(BTreeMap<i64, String>),
    AssociativeArray(HashMap<String, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub value: ShellValue,
    pub exported: bool,
    pub readonly: bool,
    pub integer: bool,
    pub nameref: Option<String>,
    pub uppercase: bool,
    pub lowercase: bool,
}

impl Variable {
    pub fn scalar(value: impl Into<String>) -> Self {
        Self {
            value: ShellValue::Scalar(value.into()),
            exported: false,
            readonly: false,
            integer: false,
            nameref: None,
            uppercase: false,
            lowercase: false,
        }
    }
}

/// The typed variable table (variables.c `shell_variables`).
///
/// rubash#2245: the table is LAYERED so the in-process fork copy
/// (`ShellState::clone`, this port's emulation of the fork at
/// subst.c:7143 `command_substitute` / execute_cmd.c:1576
/// `execute_in_subshell`) is O(1) instead of a deep copy of every
/// variable, and a child's writes cost O(log n) instead of copying the
/// whole table. `base` is shared by reference count between a store and
/// its clones and is never written while shared: a store whose base is
/// shared writes its private `delta` layer instead, and reads consult
/// `delta` before `base`. The first write after the base is exclusive
/// again folds `delta` back into it, and a private layer that outgrows
/// `delta_budget` is folded into a private copy of the base — the deep
/// copy the boundary used to pay up front, now paid only by a child
/// that writes that much. Observable behavior is the deep-copy model's
/// exactly: no write through one store is ever visible through another,
/// and iteration stays name-ordered.
#[derive(Default, Clone)]
pub struct VariableStore {
    /// The shared base layer (see the type docs). No `Weak` handle to
    /// it is ever created, so a strong count of one is exclusivity.
    base: Rc<BTreeMap<String, Variable>>,
    /// The private write layer of a store whose `base` is shared:
    /// `Some` binds a name (shadowing or extending the base), `None` is
    /// a tombstone hiding a base binding this store removed. Empty
    /// whenever the store owns its base exclusively and has written
    /// since.
    delta: BTreeMap<String, Option<Variable>>,
    /// rubash#1956: registry of names that may currently hold a
    /// structured cell, feeding the debug-only command-boundary
    /// verifier's candidate set. Over-approximation is the safe side
    /// (a registered scalar costs one lookup at the next boundary and
    /// is dropped there); under-approximation would blind the net.
    /// Every mutation method that can create, replace, or destroy a
    /// cell registers accordingly — the array-directed setters register
    /// unconditionally, `get_mut` registers conservatively (the caller
    /// may rewrite the value in place), wholesale `set` registers the
    /// exact outcome, and removal drops the name. Debug-only state:
    /// release builds compile the field and its upkeep out entirely,
    /// like the verifier itself. A copy-on-write handle (rubash#2245) so
    /// debug fork copies share it like the table itself.
    #[cfg(debug_assertions)]
    cell_candidates: CowStore<HashSet<String>>,
}

impl fmt::Debug for VariableStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// The merged view: what a reader of this store observes.
        struct Bindings<'a>(&'a VariableStore);
        impl fmt::Debug for Bindings<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_map().entries(self.0.iter()).finish()
            }
        }
        f.debug_struct("VariableStore")
            .field("variables", &Bindings(self))
            .finish()
    }
}

/// Stores are equal when a reader observes the same bindings, however
/// they are split across the layers.
impl PartialEq for VariableStore {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for VariableStore {}

/// rubash#2245: the merged, name-ordered view of a layered store — a
/// private-layer binding shadows the base binding of the same name and a
/// tombstone hides it.
struct LayeredIter<'a> {
    base: Peekable<btree_map::Iter<'a, String, Variable>>,
    delta: Peekable<btree_map::Iter<'a, String, Option<Variable>>>,
}

impl<'a> Iterator for LayeredIter<'a> {
    type Item = (&'a String, &'a Variable);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let order = match (self.base.peek(), self.delta.peek()) {
                (None, None) => return None,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some((base_name, _)), Some((delta_name, _))) => base_name.cmp(delta_name),
            };
            match order {
                Ordering::Less => return self.base.next(),
                // The private layer decides this name: skip the base cell.
                Ordering::Equal => {
                    self.base.next();
                }
                Ordering::Greater => {}
            }
            match self.delta.next() {
                Some((name, Some(variable))) => return Some((name, variable)),
                // A tombstone: the name is unbound in this store.
                Some((_, None)) => continue,
                None => return None,
            }
        }
    }
}

fn empty_indexed_variable() -> Variable {
    Variable {
        value: ShellValue::IndexedArray(BTreeMap::new()),
        ..Variable::scalar("")
    }
}

fn empty_associative_variable() -> Variable {
    Variable {
        value: ShellValue::AssociativeArray(HashMap::new()),
        ..Variable::scalar("")
    }
}

impl VariableStore {
    pub fn get(&self, name: &str) -> Option<&Variable> {
        match self.delta.get(name) {
            Some(slot) => slot.as_ref(),
            None => self.base.get(name),
        }
    }
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Variable> {
        self.note_cell_candidate(name);
        self.binding_mut(name)
    }

    pub(crate) fn remove(&mut self, name: &str) -> Option<Variable> {
        self.drop_cell_candidate(name);
        self.take_binding(name)
    }

    pub fn set(&mut self, name: impl Into<String>, variable: Variable) -> Result<(), &'static str> {
        let name = name.into();
        if self.get(&name).map_or(false, |old| old.readonly) {
            return Err("readonly variable");
        }
        let is_cell = matches!(
            variable.value,
            ShellValue::IndexedArray(_) | ShellValue::AssociativeArray(_)
        );
        if is_cell {
            self.note_cell_candidate(&name);
        } else {
            self.drop_cell_candidate(&name);
        }
        self.bind(name, variable);
        Ok(())
    }

    // ---- rubash#2245 layer machinery: every write funnels through the
    // four primitives below (binding_mut, binding_or_insert_with, bind,
    // take_binding); `base` is never mutated anywhere else. ----

    /// How many bindings the private layer may hold before a write folds
    /// it into a private copy of the shared base: a child that rebinds a
    /// handful of names (`$_`, a few locals) stays O(1) per write, while
    /// one that rewrites a sizable share of the table pays the one copy
    /// the deep clone used to pay up front — keeping lookups two-level
    /// shallow and later fork copies of this store cheap.
    fn delta_budget(base_len: usize) -> usize {
        32 + base_len / 8
    }

    /// Whether a write may go straight to `base`: no clone shares it, or
    /// the private layer has outgrown its budget and this write detaches
    /// a private copy of the base.
    fn writes_to_base(&self) -> bool {
        Rc::strong_count(&self.base) == 1 || self.delta.len() >= Self::delta_budget(self.base.len())
    }

    /// The writable base with the private layer folded in: in place when
    /// the base is exclusive, after one copy otherwise (`Rc::make_mut` —
    /// a shared base is never written).
    fn writable_base(&mut self) -> &mut BTreeMap<String, Variable> {
        let base = Rc::make_mut(&mut self.base);
        if !self.delta.is_empty() {
            for (name, slot) in std::mem::take(&mut self.delta) {
                match slot {
                    Some(variable) => {
                        base.insert(name, variable);
                    }
                    None => {
                        base.remove(&name);
                    }
                }
            }
        }
        base
    }

    /// Mutable access to a live binding. While the base is shared the
    /// binding is first copied up into the private layer (the caller may
    /// rewrite the cell; the shared base must not move).
    fn binding_mut(&mut self, name: &str) -> Option<&mut Variable> {
        if self.writes_to_base() {
            return self.writable_base().get_mut(name);
        }
        if !self.delta.contains_key(name) {
            let copied = self.base.get(name)?.clone();
            self.delta.insert(name.to_string(), Some(copied));
        }
        self.delta.get_mut(name).and_then(Option::as_mut)
    }

    /// Mutable access to the binding of `name`, created from `default`
    /// when the name is unbound (the `entry().or_insert_with()` shape).
    fn binding_or_insert_with(
        &mut self,
        name: &str,
        default: impl FnOnce() -> Variable,
    ) -> &mut Variable {
        if self.writes_to_base() {
            return self
                .writable_base()
                .entry(name.to_string())
                .or_insert_with(default);
        }
        if !self.delta.contains_key(name) {
            let copied = self.base.get(name).cloned();
            self.delta.insert(name.to_string(), copied);
        }
        // A `None` slot here is a tombstone or a name the base lacks:
        // either way the name is unbound in this store and binds fresh.
        self.delta
            .get_mut(name)
            .map(|slot| slot.get_or_insert_with(default))
            .expect("the private layer holds a slot for this name")
    }

    /// Bind `name` wholesale.
    fn bind(&mut self, name: String, variable: Variable) {
        if self.writes_to_base() {
            self.writable_base().insert(name, variable);
        } else {
            self.delta.insert(name, Some(variable));
        }
    }

    /// Unbind `name`, returning the binding it held.
    fn take_binding(&mut self, name: &str) -> Option<Variable> {
        if self.writes_to_base() {
            return self.writable_base().remove(name);
        }
        let in_base = self.base.contains_key(name);
        let previous = match self.delta.remove(name) {
            Some(slot) => slot,
            None if in_base => self.base.get(name).cloned(),
            None => None,
        };
        if in_base {
            // The shared base still binds the name: hide it.
            self.delta.insert(name.to_string(), None);
        }
        previous
    }

    /// rubash#2245 test probe: whether two stores still share one base
    /// layer (neither has detached a private copy since the clone).
    #[cfg(test)]
    pub(crate) fn shares_base_with(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.base, &other.base)
    }

    /// rubash#2245 test probe: bindings held in the private layer.
    #[cfg(test)]
    pub(crate) fn private_layer_len(&self) -> usize {
        self.delta.len()
    }

    #[cfg(debug_assertions)]
    fn note_cell_candidate(&mut self, name: &str) {
        // Membership first: re-noting a registered name must not detach
        // a shared registry (rubash#2245).
        if !self.cell_candidates.contains(name) {
            self.cell_candidates.insert(name.to_string());
        }
    }

    #[cfg(not(debug_assertions))]
    fn note_cell_candidate(&mut self, _name: &str) {}

    /// Drop `name` from the cell registry (it provably holds no cell:
    /// removed, replaced by a scalar, or observed cell-less by the
    /// verifier). No-op in release builds.
    #[cfg(debug_assertions)]
    pub fn drop_cell_candidate(&mut self, name: &str) {
        if self.cell_candidates.contains(name) {
            self.cell_candidates.remove(name);
        }
    }

    /// Drop `name` from the cell registry (it provably holds no cell:
    /// removed, replaced by a scalar, or observed cell-less by the
    /// verifier). No-op in release builds.
    #[cfg(not(debug_assertions))]
    pub fn drop_cell_candidate(&mut self, _name: &str) {}

    /// The registered cell-candidate names (verifier input).
    #[cfg(debug_assertions)]
    pub fn cell_candidate_names(&self) -> &HashSet<String> {
        &self.cell_candidates
    }

    pub fn set_scalar(
        &mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), &'static str> {
        self.set(name, Variable::scalar(value))
    }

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
        let variable = self.binding_or_insert_with(name, empty_indexed_variable);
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
        let variable = self.binding_or_insert_with(name, empty_indexed_variable);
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
        let variable = self.binding_or_insert_with(name, empty_indexed_variable);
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
        let Some(variable) = self.binding_mut(name) else {
            return false;
        };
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
        let Some(variable) = self.binding_mut(name) else {
            return false;
        };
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
        let Some(variable) = self.binding_mut(name) else {
            return false;
        };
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
        let variable = self.binding_or_insert_with(name, empty_associative_variable);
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
        let variable = self.binding_or_insert_with(name, empty_associative_variable);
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

    pub fn unset(&mut self, name: &str) -> Result<Option<Variable>, &'static str> {
        if self.get(name).map_or(false, |variable| variable.readonly) {
            return Err("readonly variable");
        }
        self.drop_cell_candidate(name);
        Ok(self.take_binding(name))
    }

    /// Every binding, in name order (the merged view of both layers).
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Variable)> {
        LayeredIter {
            base: self.base.iter().peekable(),
            delta: self.delta.iter().peekable(),
        }
    }

    /// A store whose base layer holds exactly `variables`.
    fn from_bindings(variables: BTreeMap<String, Variable>) -> Self {
        Self {
            base: Rc::new(variables),
            ..Self::default()
        }
    }

    /// Import the process environment as exported scalar shell variables.
    ///
    /// This is the initial migration boundary: executor writes still update the
    /// legacy environment mirror, while typed array and attribute state can be
    /// introduced without changing child-process setup in one step.
    ///
    /// The blanket `exported` here is correct only for a RAW process
    /// environment map (every entry arrived exported, variables.c:511-518).
    /// Executor birth tables are seeded with the shell's own variables
    /// before the store is built; those go through
    /// [`VariableStore::from_var_table`] so seeded names keep their
    /// unexported provenance (rubash#3108).
    pub fn from_environment(environment: &HashMap<String, String>) -> Self {
        let mut variables = BTreeMap::new();
        for (name, value) in environment {
            // GNU variables.c:511-526 (initialize_shell_variables): only
            // valid identifiers are bound as shell variables; entries with
            // invalid names (Windows inherits names like
            // `CommonProgramFiles(x86)`) go into the invisible invalid_env
            // table (variables.c:3307 bind_invalid_envvar) — exported to
            // children, never expandable or listable. Rubash keeps those
            // entries in the executor's env_vars mirror for child-process
            // passthrough; the typed store only mirrors shell variables.
            if !is_valid_identifier(name) {
                continue;
            }
            let mut variable = Variable::scalar(value.clone());
            variable.exported = true;
            variables.insert(name.clone(), variable);
        }
        Self::from_bindings(variables)
    }

    /// Bind the typed store from a shell variable table whose entries
    /// carry per-name attribute provenance.
    ///
    /// The executor's birth table is NOT a raw process environment:
    /// `initialize_fresh_shell_env_vars` has already seeded it with
    /// the shell's own managed variables (BASH_VERSINFO, DIRSTACK,
    /// BASH_ALIASES, BASH_CMDS, ...) alongside the imported entries.
    /// GNU's provenance is per-entry — only the entries that arrive
    /// via the environment are bound att_exported|att_imported
    /// (variables.c:511-518, initialize_shell_variables); the shell's
    /// own cells are born without it (variables.c:1010
    /// make_vers_array; variables.c:1882 init_dynamic_array_var
    /// registers DIRSTACK with attrs 0). So each entry's `exported`
    /// comes from the table's own attribute record, the same record
    /// the env side reads — one source of truth, decided at the
    /// binding source (rubash#3108; binding the whole seeded table
    /// exported made every seed name snapshot as exported).
    pub fn from_var_table(table: &crate::shell::var_table::VarTable) -> Self {
        let mut variables = BTreeMap::new();
        for (name, value) in table.iter() {
            // Same identifier gate as from_environment
            // (variables.c:511-526): invalid names never become shell
            // variables in the typed store either.
            if !is_valid_identifier(name) {
                continue;
            }
            let mut variable = Variable::scalar(value.clone());
            variable.exported = table.attr_of(name).exported;
            variables.insert(name.clone(), variable);
        }
        Self::from_bindings(variables)
    }

    /// Serialize only exported scalar values for a child process.
    pub fn export_environment(&self) -> HashMap<String, String> {
        self.iter()
            .filter_map(|(name, variable)| {
                if !variable.exported {
                    return None;
                }
                let ShellValue::Scalar(value) = &variable.value else {
                    return None;
                };
                let value = if variable.uppercase {
                    crate::locale::simple_uppercase(value)
                } else if variable.lowercase {
                    crate::locale::simple_lowercase(value)
                } else {
                    value.clone()
                };
                Some((name.clone(), value))
            })
            .collect()
    }
}

/// GNU general.c valid_identifier: `[A-Za-z_][A-Za-z0-9_]*` (with the POSIX
/// function-name restriction compiled out of the 5.3 baseline — see
/// executor/support_names.rs valid_function_identifier).
fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first == '_' || first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_and_associative_values_are_typed() {
        let mut store = VariableStore::default();
        let mut indexed = BTreeMap::new();
        indexed.insert(4, "four".into());
        store
            .set(
                "indexed",
                Variable {
                    value: ShellValue::IndexedArray(indexed),
                    ..Variable::scalar("")
                },
            )
            .unwrap();
        let mut associative = HashMap::new();
        associative.insert("key".into(), "value".into());
        store
            .set(
                "assoc",
                Variable {
                    value: ShellValue::AssociativeArray(associative),
                    ..Variable::scalar("")
                },
            )
            .unwrap();
        assert!(matches!(
            store.get("indexed").unwrap().value,
            ShellValue::IndexedArray(_)
        ));
        assert!(matches!(
            store.get("assoc").unwrap().value,
            ShellValue::AssociativeArray(_)
        ));
    }

    #[test]
    fn export_is_an_adapter_not_array_storage() {
        let mut store = VariableStore::default();
        let mut variable = Variable::scalar("mixed");
        variable.exported = true;
        variable.uppercase = true;
        store.set("value", variable).unwrap();
        assert_eq!(store.export_environment()["value"], "MIXED");
    }

    // GNU variables.c:511-526: inherited entries whose names are not valid
    // identifiers (Windows `CommonProgramFiles(x86)`) never become shell
    // variables (niubash issue #102).
    #[test]
    fn from_environment_skips_invalid_identifier_names() {
        let mut environment = HashMap::new();
        environment.insert("VALID_NAME".to_string(), "kept".to_string());
        environment.insert("CommonProgramFiles(x86)".to_string(), "dropped".to_string());
        environment.insert(
            "BASH_FUNC_rm%%".to_string(),
            "() { rm \"$@\"; }".to_string(),
        );
        environment.insert("WITH SPACE".to_string(), "dropped".to_string());
        environment.insert("1STARTS_DIGIT".to_string(), "dropped".to_string());
        let store = VariableStore::from_environment(&environment);
        assert_eq!(store.get("VALID_NAME").map(|v| v.exported), Some(true));
        assert!(store.get("CommonProgramFiles(x86)").is_none());
        assert!(store.get("BASH_FUNC_rm%%").is_none());
        assert!(store.get("WITH SPACE").is_none());
        assert!(store.get("1STARTS_DIGIT").is_none());
    }

    // rubash#3108: the table-aware binding takes each entry's
    // exported provenance from the table's attribute record — a
    // seeded name the table never marked exported binds unexported
    // and an imported (marked) name binds exported. The serialized
    // marker key itself stays in the table's values (it is the
    // transport encoding, VarTable::from keeps the strings) and
    // binds unexported like any other unmarked entry.
    #[test]
    fn from_var_table_binds_exported_from_table_attrs() {
        let mut values = HashMap::new();
        values.insert("IMPORTED_NAME".to_string(), "kept".to_string());
        values.insert("SEEDED_NAME".to_string(), "seed".to_string());
        values.insert(
            crate::executor::types::EXPORTED_VARS.to_string(),
            "IMPORTED_NAME".to_string(),
        );
        let table = crate::shell::var_table::VarTable::from_values(values);
        let store = VariableStore::from_var_table(&table);
        assert_eq!(
            store.get("IMPORTED_NAME").map(|v| v.exported),
            Some(true),
            "table-marked name binds exported"
        );
        assert_eq!(
            store.get("SEEDED_NAME").map(|v| v.exported),
            Some(false),
            "unmarked seed name binds unexported"
        );
        // The serialized marker key itself is a valid identifier and
        // binds like the old from_environment bound it (the transport
        // string stays in the table's values) — but nothing marks it
        // exported, so it now binds unexported too.
        assert_eq!(
            store
                .get(crate::executor::types::EXPORTED_VARS)
                .map(|v| v.exported),
            Some(false),
            "marker key binds unexported"
        );
    }

    #[test]
    fn element_apis_preserve_sparse_and_readonly_semantics() {
        let mut store = VariableStore::default();
        store.set_indexed_element("items", 3, "three").unwrap();
        store.set_indexed_element("items", 9, "nine").unwrap();
        assert_eq!(store.indexed_element("items", 3), Some("three"));
        assert_eq!(store.indexed_element("items", 4), None);
        assert_eq!(
            store.remove_indexed_element("items", 3).unwrap(),
            Some("three".into())
        );
        assert_eq!(store.indexed_element("items", 3), None);

        store
            .set_associative_element("map", "a b]", "value")
            .unwrap();
        assert_eq!(store.associative_element("map", "a b]"), Some("value"));

        store.get_mut("items").unwrap().readonly = true;
        assert_eq!(
            store.set_indexed_element("items", 1, "blocked"),
            Err("readonly variable")
        );
        assert_eq!(
            store.remove_indexed_element("items", 9),
            Err("readonly variable")
        );
    }

    // ---- rubash#2245: the layered (copy-on-write) store. ----

    fn populated(count: usize) -> VariableStore {
        let mut store = VariableStore::default();
        for index in 0..count {
            store
                .set_scalar(format!("v{index}"), format!("value{index}"))
                .unwrap();
        }
        store.set_indexed_element("arr", 0, "a0").unwrap();
        store.set_indexed_element("arr", 7, "a7").unwrap();
        store.set_associative_element("map", "k", "kv").unwrap();
        store
    }

    /// A never-shared copy: a fresh exclusive base, so every write on it
    /// takes the plain-map path — the pre-#2245 deep-copy semantics.
    fn deep_copy(store: &VariableStore) -> VariableStore {
        VariableStore::from_bindings(
            store
                .iter()
                .map(|(name, variable)| (name.clone(), variable.clone()))
                .collect(),
        )
    }

    fn snapshot(store: &VariableStore) -> Vec<(String, Variable)> {
        store
            .iter()
            .map(|(name, variable)| (name.clone(), variable.clone()))
            .collect()
    }

    #[test]
    fn issue2245_fork_copy_shares_and_child_writes_stay_private() {
        let parent = populated(200);
        let before = snapshot(&parent);
        let mut child = parent.clone();
        assert!(child.shares_base_with(&parent), "the fork copy is O(1)");

        // The comsub child's typical writes: `$_`, a new local-ish name,
        // an array element, an unset, an in-place rewrite.
        child.set_scalar("_", "last-arg").unwrap();
        child.set_scalar("fresh", "child-only").unwrap();
        child.set_indexed_element("arr", 3, "child-a3").unwrap();
        child.unset("v10").unwrap();
        child.get_mut("v11").unwrap().value = ShellValue::Scalar("rewritten".into());
        child
            .set_associative_element("map", "k2", "child-k2")
            .unwrap();

        // Still sharing: the writes cost the private layer, not a copy.
        assert!(child.shares_base_with(&parent));
        assert!(child.private_layer_len() <= 6);

        // The parent observes none of it (fork isolation).
        assert_eq!(snapshot(&parent), before);
        assert!(parent.get("_").is_none());
        assert!(parent.get("fresh").is_none());
        assert_eq!(parent.indexed_element("arr", 3), None);
        assert!(parent.get("v10").is_some());

        // The child observes all of it, through every read face.
        assert_eq!(
            child.get("_").map(|v| v.value.clone()),
            Some(ShellValue::Scalar("last-arg".into()))
        );
        assert_eq!(child.indexed_element("arr", 3), Some("child-a3"));
        assert_eq!(child.indexed_element("arr", 7), Some("a7"));
        assert_eq!(child.associative_element("map", "k"), Some("kv"));
        assert_eq!(child.associative_element("map", "k2"), Some("child-k2"));
        assert!(child.get("v10").is_none());
        let names: Vec<&String> = child.iter().map(|(name, _)| name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "iteration stays name-ordered");
        assert!(!names.iter().any(|name| name.as_str() == "v10"));
    }

    #[test]
    fn issue2245_exclusive_store_folds_its_private_layer() {
        let parent = populated(50);
        let mut child = parent.clone();
        child.set_scalar("_", "x").unwrap();
        child.unset("v1").unwrap();
        assert!(child.private_layer_len() > 0);
        let expected = snapshot(&child);
        // The parent (the fork-copy's other owner) goes away: the next
        // write folds the private layer into the now-exclusive base.
        drop(parent);
        child.set_scalar("after", "1").unwrap();
        assert_eq!(child.private_layer_len(), 0);
        let mut expected_after = expected;
        expected_after.push(("after".to_string(), Variable::scalar("1")));
        expected_after.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(snapshot(&child), expected_after);
    }

    #[test]
    fn issue2245_private_layer_budget_detaches_one_copy() {
        let parent = populated(80);
        let before = snapshot(&parent);
        let mut child = parent.clone();
        let budget = VariableStore::delta_budget(80 + 2);
        for index in 0..(budget + 5) {
            child.set_scalar(format!("w{index}"), "x").unwrap();
        }
        assert!(
            !child.shares_base_with(&parent),
            "a child that rewrites a sizable share detaches its own copy"
        );
        assert!(child.private_layer_len() < budget);
        assert_eq!(snapshot(&parent), before);
        assert_eq!(
            child.get("w0").map(|v| v.value.clone()),
            Some(ShellValue::Scalar("x".into()))
        );
        assert!(child.get("v79").is_some());
    }

    #[test]
    fn issue2245_nested_fork_copies_isolate_every_level() {
        let top = populated(20);
        let top_before = snapshot(&top);
        let mut child = top.clone();
        child.set_scalar("level", "child").unwrap();
        child.unset("v0").unwrap();
        let child_before = snapshot(&child);
        let mut grandchild = child.clone();
        grandchild.set_scalar("level", "grandchild").unwrap();
        grandchild.set_scalar("v0", "resurrected").unwrap();
        grandchild.unset("v1").unwrap();
        assert_eq!(snapshot(&top), top_before);
        assert_eq!(snapshot(&child), child_before);
        assert_eq!(
            grandchild.get("v0").map(|v| v.value.clone()),
            Some(ShellValue::Scalar("resurrected".into()))
        );
        assert!(child.get("v0").is_none());
        assert!(top.get("level").is_none());
        drop(grandchild);
        drop(child);
        // Back to one owner: the top store writes in place again.
        let mut top = top;
        top.set_scalar("v2", "top-write").unwrap();
        assert_eq!(top.private_layer_len(), 0);
    }

    /// Differential model test: random operation sequences over a family
    /// of fork-copied stores must leave every store byte-identical to a
    /// never-shared deep-copy model receiving the same operations — the
    /// layering changes cost, never semantics, and a write through one
    /// store never reaches another.
    #[test]
    fn issue2245_layered_store_matches_deep_copy_model() {
        struct Lcg(u64);
        impl Lcg {
            fn next(&mut self) -> usize {
                self.0 = self
                    .0
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (self.0 >> 33) as usize
            }
        }
        let mut names: Vec<String> = (0..60).map(|index| format!("v{index}")).collect();
        names.extend(["_", "arr", "map", "a", "b", "fresh"].map(String::from));
        let mut rng = Lcg(0x2245);
        let seed = populated(60);
        let mut stores = vec![seed.clone()];
        let mut models = vec![deep_copy(&seed)];
        for step in 0..4000 {
            let which = rng.next() % stores.len();
            let name = names[rng.next() % names.len()].clone();
            let value = format!("s{step}");
            match rng.next() % 9 {
                0 | 1 => assert_eq!(
                    stores[which].set_scalar(name.clone(), value.clone()),
                    models[which].set_scalar(name, value)
                ),
                2 => assert_eq!(stores[which].unset(&name), models[which].unset(&name)),
                3 => assert_eq!(stores[which].remove(&name), models[which].remove(&name)),
                4 => {
                    let index = (rng.next() % 5) as i64;
                    assert_eq!(
                        stores[which].set_indexed_element(&name, index, value.clone()),
                        models[which].set_indexed_element(&name, index, value)
                    );
                }
                5 => {
                    let key = format!("k{}", rng.next() % 4);
                    assert_eq!(
                        stores[which].set_associative_element(&name, key.clone(), value.clone()),
                        models[which].set_associative_element(&name, key, value)
                    );
                }
                6 => {
                    let touch = |variable: Option<&mut Variable>| {
                        if let Some(variable) = variable {
                            if let ShellValue::Scalar(text) = &mut variable.value {
                                text.push('!');
                            }
                            variable.exported = !variable.exported;
                        }
                    };
                    touch(stores[which].get_mut(&name));
                    touch(models[which].get_mut(&name));
                }
                7 => {
                    // Fork: the clone under test shares; the model's copy
                    // is a fresh, never-shared deep copy.
                    if stores.len() < 6 {
                        let forked = stores[which].clone();
                        let forked_model = deep_copy(&models[which]);
                        stores.push(forked);
                        models.push(forked_model);
                    }
                }
                _ => {
                    // A boundary closes: its store is discarded.
                    if stores.len() > 1 {
                        stores.remove(which);
                        models.remove(which);
                    }
                }
            }
            for (store, model) in stores.iter().zip(models.iter()) {
                assert_eq!(snapshot(store), snapshot(model), "step {step}");
                for probe in &names {
                    assert_eq!(store.get(probe), model.get(probe), "step {step} {probe}");
                }
            }
        }
    }
}
