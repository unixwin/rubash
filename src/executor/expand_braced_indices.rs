use super::*;

thread_local! {
    /// Side-effect writes from arithmetic evaluation in array subscripts
    /// (e.g. `count++` in `${arr[$((count++))]}`). Applied by the mutable
    /// caller after `expand_braced_indexed_parameter` returns.
    pub(in crate::executor) static PENDING_SUBSCRIPT_WRITES:
        std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// env_vars overlaid with the queued subscript writes, so a deferred
/// subscript evaluation sees the side effects earlier subscripts in the
/// same word produced. GNU evaluates each subscript against the live
/// environment, left-to-right (arrayfunc.c:1353 array_expand_index ->
/// evalexp); the deferred evaluators clone the env for `&self` callers, so
/// the clone must start from the accumulated writes, and the returned
/// write list then holds only that evaluation's own deltas.
pub(in crate::executor) fn env_vars_with_pending_subscript_writes<'a>(
    env_vars: &'a crate::shell::var_table::VarTable,
) -> std::borrow::Cow<'a, crate::shell::var_table::VarTable> {
    PENDING_SUBSCRIPT_WRITES.with(|pending| {
        let pending = pending.borrow();
        if pending.is_empty() {
            std::borrow::Cow::Borrowed(env_vars)
        } else {
            let mut overlaid = env_vars.clone();
            for (name, value) in pending.iter() {
                overlaid.insert(name.clone(), value.clone());
            }
            std::borrow::Cow::Owned(overlaid)
        }
    })
}

thread_local! {
    /// Per-`${}` memo for array-element expansion. GNU param_expand resolves
    /// a subscript once per parameter expansion (subst.c array_variable_part
    /// -> array_expand_index), but the `&self` walkers re-fetch the element
    /// through several helper layers — `${a[i],,}` reaches
    /// `array_element_parameter_value` 3-4 times with the same `name[sub]`
    /// text. Each frame maps the raw `name[sub]` expression to its result,
    /// so subscript side effects (`$((i++))`) run exactly once per `${}`
    /// expansion; distinct `name[sub]` texts never share an entry.
    static AEPV_MEMO: std::cell::RefCell<Vec<HashMap<String, Option<String>>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// RAII frame: pushes a memo scope on construction, pops on drop. The frame
/// is only pushed when the stack is empty — one memo per top-level `${}`
/// fragment. Nested `${}` inside the body share the outer frame (their
/// `name[sub]` keys differ, so there are no false hits) while repeated
/// probes of the same `${}` all dedup against it.
pub(in crate::executor) struct AepvMemoFrame {
    pushed: bool,
}

impl AepvMemoFrame {
    pub(in crate::executor) fn new() -> Self {
        let pushed = AEPV_MEMO.with(|memo| {
            let mut memo = memo.borrow_mut();
            if memo.is_empty() {
                memo.push(HashMap::new());
                true
            } else {
                false
            }
        });
        Self { pushed }
    }
}

impl Drop for AepvMemoFrame {
    fn drop(&mut self) {
        if self.pushed {
            AEPV_MEMO.with(|memo| {
                memo.borrow_mut().pop();
            });
        }
    }
}

/// RAII guard for command-substitution boundaries: GNU command_substitute
/// runs the body in a subshell, so arithmetic writes made inside `$(...)`
/// never reach the parent environment. The deferred subscript-write queue is
/// thread-local and would otherwise carry inner writes into the parent's
/// next flush; save+clear on entry, restore on drop.
pub(in crate::executor) struct PendingSubscriptWritesGuard {
    saved: Vec<(String, String)>,
}

impl PendingSubscriptWritesGuard {
    pub(in crate::executor) fn new() -> Self {
        let saved = PENDING_SUBSCRIPT_WRITES.with(|w| std::mem::take(&mut *w.borrow_mut()));
        Self { saved }
    }
}

impl Drop for PendingSubscriptWritesGuard {
    fn drop(&mut self) {
        PENDING_SUBSCRIPT_WRITES.with(|w| {
            *w.borrow_mut() = std::mem::take(&mut self.saved);
        });
    }
}

/// Look up the top memo frame only — a different `${}` expansion may share
/// the same `name[sub]` text and must evaluate it independently.
pub(in crate::executor) fn aepv_memo_lookup(expression: &str) -> Option<Option<String>> {
    AEPV_MEMO.with(|memo| {
        memo.borrow()
            .last()
            .and_then(|frame| frame.get(expression).cloned())
    })
}

pub(in crate::executor) fn aepv_memo_store(expression: &str, value: Option<String>) {
    AEPV_MEMO.with(|memo| {
        if let Some(frame) = memo.borrow_mut().last_mut() {
            frame.insert(expression.to_string(), value);
        }
    });
}

/// Site of one `${}` occurrence: (word-context id, fragment path). The
/// path is the sequence of `${` ordinals at each scan level — the first
/// top-level `${` is [0], a `${}` nested inside it at index k is [0,k] —
/// so two identical `${}` fragments, a nested `${}` inside a body, and a
/// different word all key differently. GNU param_expand resolves a
/// subscript once per `${}` expansion (arrayfunc.c:1353
/// array_expand_index -> evalexp); this site key identifies that
/// occurrence across the layered validate/pre-scan/real passes, which all
/// scan the same fragments in the same order.
type SubSite = (u64, Vec<usize>);

thread_local! {
    static SUB_RES_XPASS: std::cell::RefCell<Vec<HashMap<(SubSite, String), String>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static SUB_IDX_XPASS: std::cell::RefCell<
        Vec<HashMap<(SubSite, String), crate::executor::subscript_expansion::IndexedSubscript>>,
    > = const { std::cell::RefCell::new(Vec::new()) };
    /// Word-context id for site keys — one per command-word expansion (and
    /// per non-command word entry such as an assignment RHS), so sibling
    /// words and re-executions of the same text never share entries.
    static CURRENT_WORD_CTX: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static NEXT_WORD_CTX: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    /// Fragment path of the `${` currently being evaluated (see SubSite).
    static CURRENT_FRAG_PATH: std::cell::RefCell<Vec<usize>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Allocate a fresh word-context id for site keys.
pub(in crate::executor) fn next_word_ctx() -> u64 {
    NEXT_WORD_CTX.with(|next| {
        let id = next.get();
        next.set(id + 1);
        id
    })
}

/// RAII guard installing a word-context id; nested uses restore the
/// enclosing context on drop.
pub(in crate::executor) struct WordCtxGuard {
    saved: u64,
}

impl WordCtxGuard {
    /// Install `ctx` unconditionally. Installing at the outermost level
    /// (no enclosing word context) starts a new word expansion, so the
    /// `:=`-application memo of previous words is dead and cleared.
    pub(in crate::executor) fn new(ctx: u64) -> Self {
        let saved = CURRENT_WORD_CTX.with(|current| current.replace(ctx));
        if saved == 0 {
            assign_applied_clear();
        }
        Self { saved }
    }

    /// Install a fresh context only when none is active — used by word
    /// expansion entries that may run either top-level or inside an
    /// already-scoped word (`${}` body expansions keep the parent's).
    pub(in crate::executor) fn new_if_absent() -> Option<Self> {
        if CURRENT_WORD_CTX.with(|current| current.get()) != 0 {
            return None;
        }
        Some(Self::new(next_word_ctx()))
    }
}

impl Drop for WordCtxGuard {
    fn drop(&mut self) {
        CURRENT_WORD_CTX.with(|current| current.set(self.saved));
    }
}

/// RAII frame: one cross-pass memo scope per word-expansion entry. The
/// map lives only while the word is expanded, so a later command (or loop
/// iteration) re-expanding the same word text cannot hit stale entries.
pub(in crate::executor) struct SubXpassFrame;

impl SubXpassFrame {
    pub(in crate::executor) fn new() -> Self {
        SUB_RES_XPASS.with(|maps| maps.borrow_mut().push(HashMap::new()));
        SUB_IDX_XPASS.with(|maps| maps.borrow_mut().push(HashMap::new()));
        Self
    }
}

impl Drop for SubXpassFrame {
    fn drop(&mut self) {
        SUB_RES_XPASS.with(|maps| {
            maps.borrow_mut().pop();
        });
        SUB_IDX_XPASS.with(|maps| {
            maps.borrow_mut().pop();
        });
    }
}

/// RAII guard extending the current fragment path with the `${` ordinal
/// `frag_index` within the scan that found it, for the duration of that
/// fragment's evaluation.
pub(in crate::executor) struct SubSiteGuard {
    depth: usize,
}

impl SubSiteGuard {
    pub(in crate::executor) fn new(frag_index: usize) -> Self {
        // The active path is a stack, not an owned snapshot per guard.
        // Only a key that escapes this scope needs to copy its ordinals.
        CURRENT_FRAG_PATH.with(|path| {
            let mut path = path.borrow_mut();
            let depth = path.len();
            path.push(frag_index);
            Self { depth }
        })
    }
}

impl Drop for SubSiteGuard {
    fn drop(&mut self) {
        CURRENT_FRAG_PATH.with(|path| {
            let mut path = path.borrow_mut();
            debug_assert_eq!(path.len(), self.depth + 1);
            path.truncate(self.depth);
        });
    }
}

pub(in crate::executor) fn sub_site_active() -> bool {
    CURRENT_FRAG_PATH.with(|path| !path.borrow().is_empty())
}

pub(in crate::executor) fn sub_site_key(text: &str) -> Option<(SubSite, String)> {
    let ctx = CURRENT_WORD_CTX.with(|current| current.get());
    if ctx == 0 {
        return None;
    }
    CURRENT_FRAG_PATH.with(|path| {
        let path = path.borrow();
        (!path.is_empty()).then(|| ((ctx, path.clone()), text.to_string()))
    })
}

pub(in crate::executor) fn sub_res_lookup(key: &(SubSite, String)) -> Option<String> {
    SUB_RES_XPASS.with(|maps| {
        maps.borrow()
            .iter()
            .rev()
            .find_map(|frame| frame.get(key).cloned())
    })
}

pub(in crate::executor) fn sub_res_store(key: (SubSite, String), resolved: String) {
    SUB_RES_XPASS.with(|maps| {
        if let Some(frame) = maps.borrow_mut().last_mut() {
            frame.insert(key, resolved);
        }
    });
}

thread_local! {
    /// Cross-pass memo for `${name:=word}` operator APPLICATION (envfix3).
    /// GNU parameter_brace_expand (subst.c:9777) evaluates each `${}`
    /// occurrence exactly once: the `:=` arm (subst.c:10346 `case '='`
    /// with check_nullness) expands the alternate and assigns in one
    /// parameter_brace_expand_rhs call. Rubash's layered passes (the
    /// assignment-RHS pre-scan, the walker pre-scan, and the real operator
    /// arm) each re-derive the same fragment; when the alternate resolves
    /// to NULL the `value non-empty` set-check fails in every pass and the
    /// alternate — possibly a command substitution — re-executes
    /// (`v=${v:=$(echo HI >&2)}` ran the comsub 4x, GNU 1x). The pre-scan
    /// stores the applied fragment's resolved value under the same
    /// (site, text) key the subscript memo uses; later passes look it up
    /// instead of re-expanding. Distinct `${}` occurrences key differently
    /// (frag ordinal), and the store is cleared when a fresh OUTERMOST
    /// word context installs (every command word allocates one), so
    /// sibling words and loop iterations never share entries. The map
    /// cannot ride the SubXpassFrame stack: the pre-scan passes run under
    /// DIFFERENT (or no) frames while sharing the one word context.
    static ASSIGN_APPLIED: std::cell::RefCell<HashMap<(SubSite, String), String>> =
        std::cell::RefCell::new(HashMap::new());
}

thread_local! {
    /// Frozen results of pure `${}` fragments that precede a `:=`/`=`
    /// assignment to a variable they read, in the same word (rubash#1169).
    /// GNU subst.c:9777 parameter_brace_expand evaluates a word's
    /// fragments strictly left-to-right, so `${e:-d}` in
    /// `"${e:-d}/${e:=x}"` resolves against the PRE-assignment value of
    /// `e`. Rubash's layered passes apply every `:=` in the word during
    /// the pre-scan, before the real pass evaluates any fragment, so an
    /// earlier fragment re-derived from live env saw the assigned value
    /// (the leak). The pre-scan — which itself walks fragments in order —
    /// freezes the earlier fragment's resolved value under its site key
    /// at the moment just before the first later assignment to a variable
    /// it reads; the real pass (expand_braced_parameter_word) consults
    /// this map first. Only side-effect-free fragments are frozen (no
    /// `$(`, no backticks), so computing the value during the pre-scan
    /// cannot execute anything twice. Same lifecycle as ASSIGN_APPLIED:
    /// cleared when a fresh outermost word context installs.
    static FROZEN_FRAGMENTS: std::cell::RefCell<HashMap<(SubSite, String), String>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Consult the frozen-fragment map (rubash#1169).
pub(in crate::executor) fn frozen_fragment_lookup(key: &(SubSite, String)) -> Option<String> {
    FROZEN_FRAGMENTS.with(|map| map.borrow().get(key).cloned())
}

/// Avoid constructing an owned key on both read-only passes when
/// this word context has no pre-assignment values (rubash#1169).
pub(in crate::executor) fn frozen_fragment_for(text: &str) -> Option<String> {
    if FROZEN_FRAGMENTS.with(|map| map.borrow().is_empty()) {
        return None;
    }
    frozen_fragment_lookup(&sub_site_key(text)?)
}

/// Record one frozen fragment result (rubash#1169).
pub(in crate::executor) fn frozen_fragment_store(key: (SubSite, String), resolved: String) {
    FROZEN_FRAGMENTS.with(|map| {
        map.borrow_mut().insert(key, resolved);
    });
}

/// Consult the `:=`-application memo.
pub(in crate::executor) fn assign_applied_lookup(key: &(SubSite, String)) -> Option<String> {
    ASSIGN_APPLIED.with(|map| map.borrow().get(key).cloned())
}

/// Record one applied `:=` fragment (resolved alternate value).
pub(in crate::executor) fn assign_applied_store(key: (SubSite, String), resolved: String) {
    ASSIGN_APPLIED.with(|map| map.borrow_mut().insert(key, resolved));
}

/// Drop all `:=`-application entries: called when a fresh outermost word
/// context installs, so entries never outlive their word.
pub(in crate::executor) fn assign_applied_clear() {
    ASSIGN_APPLIED.with(|map| map.borrow_mut().clear());
    FROZEN_FRAGMENTS.with(|map| map.borrow_mut().clear());
}

mod scan_sim;

pub(in crate::executor) use scan_sim::{
    scan_carry_may_store, scan_carry_peek, scan_carry_store, scan_carry_take, scan_ctx_begin,
    scan_pure_mode, scan_sim_clear, scan_sim_lookup, scan_sim_record, scan_sim_restore,
    scan_sim_snapshot, sub_idx_lookup, sub_idx_store, word_ctx_active, ScanPureGuard, ScanSimValue,
};

mod expansion;

pub(in crate::executor) use expansion::parameter_char_length;
