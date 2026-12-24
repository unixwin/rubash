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

/// The simulated value of one `:=`/`=` binding the error pre-scan's
/// in-order walk has passed (rubash#2762): either the exact bound value
/// (the operator word was a literal, so it is known without evaluating
/// anything) or set-ness only (the word needs evaluation, so only the
/// fact that the parameter is now set is known).
#[derive(Clone, Debug)]
pub(in crate::executor) enum ScanSimValue {
    Exact(String),
    SetUnknown,
}

thread_local! {
    /// Cross-pass carry for subscript resolutions computed by the
    /// parameter-error pre-scan (rubash#2595): raw subscript text ->
    /// queue of expanded texts, one entry per scan evaluation, consumed
    /// in order by the real expansion's element fetches. The scan and
    /// the real expansion are separate passes that GNU performs as one
    /// walk (subst.c:9777 parameter_brace_expand fetches once), so the
    /// scan's resolution of a command substitution inside a subscript
    /// is the single evaluation and the real expansion must reuse it
    /// instead of executing the substitution a second time. Only the
    /// EXPANDED TEXT is carried, never the value: the element itself is
    /// always read from the live environment at fetch time, so a
    /// binding applied between the scan and the fetch is still seen.
    /// An entry is stored only when the scan's resolution queued no
    /// deferred subscript writes (otherwise the real expansion must
    /// re-evaluate to apply them, e.g. `$((i++))`) and only when the
    /// raw text cannot observe state the scan has not yet seen (no
    /// `$?`, no reference to a name the simulated-binding table below
    /// has bound). Identical fragments queue separately, so two
    /// identical `${a[$(...)]:?}` fragments still execute the
    /// substitution once each, exactly as GNU does.
    static SCAN_SUBSCRIPT_CARRY: std::cell::RefCell<
        HashMap<String, std::collections::VecDeque<String>>,
    > = std::cell::RefCell::new(HashMap::new());
    /// Simulated `:=`/`=` bindings recorded by the error pre-scan's
    /// in-order walk (rubash#2762): name -> simulated value state.
    /// GNU expands one left-to-right walk (subst.c:13219
    /// expand_word_list_internal), so a `:=`/`=` fragment binds before
    /// the walk reaches a later `:?` fragment; the scan, which used to
    /// judge every fragment against the pre-command environment, keeps
    /// the same order by recording each bind as it passes it. The table
    /// lives only for one scan call (cleared by `scan_ctx_begin`) and
    /// is consulted only by the scan's own verdicts, never by the real
    /// expansion, which binds for real.
    static SCAN_SIM_BINDINGS: std::cell::RefCell<HashMap<String, ScanSimValue>> =
        std::cell::RefCell::new(HashMap::new());
    /// Pure mode for the pipeline-admission predicate
    /// (`parameter_expansion_error_pending`, rubash#1540): its scan is
    /// documented side-effect-free, so an undecidable `:?` span counts
    /// as pending instead of being evaluated. Set only by the
    /// predicate's guard, never by a reporting scan.
    static SCAN_PURE_MODE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Begin one error pre-scan call: fresh simulated bindings and an empty
/// subscript carry. Nested scans of the same walk (operator words,
/// `:?` message words) share the context and must NOT call this.
pub(in crate::executor) fn scan_ctx_begin() {
    SCAN_SUBSCRIPT_CARRY.with(|map| map.borrow_mut().clear());
    SCAN_SIM_BINDINGS.with(|map| map.borrow_mut().clear());
}

/// Record one simulated `:=`/`=` binding for the current scan walk.
pub(in crate::executor) fn scan_sim_record(name: String, value: ScanSimValue) {
    SCAN_SIM_BINDINGS.with(|map| {
        map.borrow_mut().insert(name, value);
    });
}

/// Look up one simulated binding for the current scan walk.
pub(in crate::executor) fn scan_sim_lookup(name: &str) -> Option<ScanSimValue> {
    SCAN_SIM_BINDINGS.with(|map| map.borrow().get(name).cloned())
}

/// Clear only the simulated bindings (niubash#993 §1): the simple-
/// command pre-scan's nounset pass records each `:=`/`=` fragment it
/// passes for its own in-order adjudication, and the per-word `${...}`
/// error walk that follows must re-record them as IT reaches them — a
/// `:?` earlier in the list than a `:=` still fires first. The
/// subscript carry is untouched: its entries remain the real
/// expansion's single-evaluation contract.
pub(in crate::executor) fn scan_sim_clear() {
    SCAN_SIM_BINDINGS.with(|map| map.borrow_mut().clear());
}

/// Snapshot the simulated bindings (niubash#993 §1). The nounset walk
/// inside `parameter_expansion_error_in_word_context` records `:=`/`=`
/// binds for its own left-to-right adjudication; restoring the
/// snapshot after it returns keeps those records private to that pass
/// while binds recorded by earlier fragments of the enclosing walk
/// stay visible.
pub(in crate::executor) fn scan_sim_snapshot() -> HashMap<String, ScanSimValue> {
    SCAN_SIM_BINDINGS.with(|map| map.borrow().clone())
}

/// Restore a `scan_sim_snapshot` result.
pub(in crate::executor) fn scan_sim_restore(snapshot: HashMap<String, ScanSimValue>) {
    SCAN_SIM_BINDINGS.with(|map| *map.borrow_mut() = snapshot);
}

/// Whether the current scan walk is the pipeline-admission predicate's
/// pure probe.
pub(in crate::executor) fn scan_pure_mode() -> bool {
    SCAN_PURE_MODE.with(|flag| flag.get())
}

/// RAII guard installing pure mode for the pipeline-admission predicate.
pub(in crate::executor) struct ScanPureGuard {
    saved: bool,
}

impl ScanPureGuard {
    pub(in crate::executor) fn new() -> Self {
        let saved = SCAN_PURE_MODE.with(|flag| flag.replace(true));
        Self { saved }
    }
}

impl Drop for ScanPureGuard {
    fn drop(&mut self) {
        SCAN_PURE_MODE.with(|flag| flag.set(self.saved));
    }
}

/// Whether the raw subscript text may be carried from the scan to the
/// real expansion: it must be able to execute (contain `$` or a
/// backtick), must not read the volatile `$?` status (which changes as
/// the expansion walk proceeds), and must not reference a name the
/// simulated-binding table has bound (the scan evaluated it against
/// the pre-command value, while the real expansion would see the
/// bound one). Over-blocking is safe: the caller falls back to
/// re-evaluating, which is today's behavior.
pub(in crate::executor) fn scan_carry_may_store(raw: &str) -> bool {
    if !raw.contains('$') && !raw.contains('`') {
        return false;
    }
    if raw.contains("$?") || raw.contains("${?") {
        return false;
    }
    SCAN_SIM_BINDINGS.with(|bindings| {
        let bindings = bindings.borrow();
        if bindings.is_empty() {
            return true;
        }
        !bindings.keys().any(|name| {
            let base = name.split('[').next().unwrap_or(name.as_str());
            subscript_text_references_name(raw, base)
        })
    })
}

/// Whether the raw subscript text references the parameter `name`
/// (`$name` / `${name...}` with a non-name character following).
fn subscript_text_references_name(raw: &str, name: &str) -> bool {
    let bytes = raw.as_bytes();
    let name_bytes = name.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'$' {
            index += 1;
            continue;
        }
        let after = index + 1;
        // `${name...}` form.
        if bytes.get(after) == Some(&b'{')
            && after + 1 + name_bytes.len() <= bytes.len()
            && &bytes[after + 1..after + 1 + name_bytes.len()] == name_bytes
        {
            return true;
        }
        // `$name` form: the name followed by a non-name character (or
        // the end of the text).
        if after + name_bytes.len() <= bytes.len()
            && &bytes[after..after + name_bytes.len()] == name_bytes
        {
            let end = after + name_bytes.len();
            // Byte-level form of `is_shell_name_char` (ASCII-only
            // predicate): a byte >= 0x80 is never `_` or ASCII
            // alphanumeric, so the check is exact without widening.
            if end >= bytes.len() || !(bytes[end] == b'_' || bytes[end].is_ascii_alphanumeric()) {
                return true;
            }
        }
        index += 1;
    }
    false
}

/// Whether a word-expansion context is installed (rubash#2595): the
/// real expansion's fetches run inside one; the error pre-scan's
/// fetches run outside it, at command level. The subscript carry keys
/// on this: only out-of-scope resolutions are stored, and only
/// in-scope fetches consume them.
pub(in crate::executor) fn word_ctx_active() -> bool {
    CURRENT_WORD_CTX.with(|current| current.get()) != 0
}

/// Record one scan-resolved subscript expansion for the real expansion
/// to consume. Called only by out-of-scope (pre-scan) fetches — a
/// real-expansion fetch that re-expands must not hand its result to a
/// later fragment (GNU evaluates the substitution once per fragment).
pub(in crate::executor) fn scan_carry_store(raw: &str, expanded: String) {
    SCAN_SUBSCRIPT_CARRY.with(|map| {
        map.borrow_mut()
            .entry(raw.to_string())
            .or_default()
            .push_back(expanded);
    });
}

/// Consume one scan-resolved subscript expansion, in queue order.
/// Called only by in-scope (real expansion) fetches: each fragment's
/// fetch takes exactly one entry, so a later identical fragment
/// re-expands — GNU evaluates the substitution once per fragment.
pub(in crate::executor) fn scan_carry_take(raw: &str) -> Option<String> {
    SCAN_SUBSCRIPT_CARRY.with(|map| {
        let mut map = map.borrow_mut();
        let queue = map.get_mut(raw)?;
        let hit = queue.pop_front();
        if queue.is_empty() {
            map.remove(raw);
        }
        hit
    })
}

/// Peek at the next scan-resolved expansion for `raw` without
/// consuming it. Called only by out-of-scope (pre-scan) fetches:
/// identical fragments share the scan's single evaluation, and the
/// entry stays for the real expansion to consume.
pub(in crate::executor) fn scan_carry_peek(raw: &str) -> Option<String> {
    SCAN_SUBSCRIPT_CARRY.with(|map| {
        map.borrow()
            .get(raw)
            .and_then(|queue| queue.front().cloned())
    })
}

pub(in crate::executor) fn sub_idx_lookup(
    key: &(SubSite, String),
) -> Option<crate::executor::subscript_expansion::IndexedSubscript> {
    SUB_IDX_XPASS.with(|maps| {
        maps.borrow()
            .iter()
            .rev()
            .find_map(|frame| frame.get(key).copied())
    })
}

pub(in crate::executor) fn sub_idx_store(
    key: (SubSite, String),
    result: crate::executor::subscript_expansion::IndexedSubscript,
) {
    SUB_IDX_XPASS.with(|maps| {
        if let Some(frame) = maps.borrow_mut().last_mut() {
            frame.insert(key, result);
        }
    });
}

mod expansion;

pub(in crate::executor) use expansion::parameter_char_length;
