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

impl Executor {
    /// Apply side-effect writes from arithmetic evaluation in array
    /// subscripts (e.g. `count++` in `${arr[$((count++))]}`) to the real
    /// env_vars. Called by the mutable parameter expansion path after
    /// `expand_braced_indexed_parameter` or `array_element_parameter_value`
    /// returns.
    ///
    /// The deferred `&self` subscript evaluation records its
    /// evaluation-order events (rubash#3246: a failed nameref bind,
    /// rubash#3078: a locale bind) in the shared ArithEvalEvent log,
    /// but no arithmetic entry ever drains them — the subscript is
    /// memoized, so the mutable entry never re-evaluates it. Drain
    /// them here, at the same boundary where the evaluation's writes
    /// land, with no command label: GNU array_expand_index runs with
    /// this_command_name NULL (arrayfunc.c:1374-1378), so
    /// expansion-context diagnostics carry none. The drain runs even
    /// when the write queue is empty — a failed bind writes nothing —
    /// and it can only see expansion-context events: the four call
    /// sites are word-expansion/command boundaries, never inside an
    /// arithmetic entry's clear-to-drain window, so no entry-owned
    /// event can be in the log here.
    pub(in crate::executor) fn apply_pending_subscript_writes(&mut self) {
        self.drain_arith_eval_events();
        let writes = PENDING_SUBSCRIPT_WRITES.with(|w| std::mem::take(&mut *w.borrow_mut()));
        for (name, value) in writes {
            if self.shell_state.env_vars.get(&name) != Some(&value) {
                self.shell_state
                    .env_vars
                    .insert(name.clone(), value.clone());
                // Also sync to shell_state.variables, which is checked
                // first by shell_variable_value (variable_state.rs:178-184).
                if let Some(variable) = self.shell_state.variables.get_mut(&name) {
                    variable.value = crate::shell::ShellValue::Scalar(value);
                } else if !name.starts_with("__RUBASH_") {
                    let _ = self.shell_state.variables.set_scalar(&name, &value);
                }
            }
        }
    }

    /// rubash#3649: commit arithmetic writes a substring offset/length
    /// evaluation produced. The `&self` substring parse evaluates the
    /// offset against a snapshot env, so its writes ride with the parse
    /// result (`parse_parameter_substring_with_writes`); only the caller
    /// that actually USES the parsed result may call this -- a probe
    /// that discards the result must never commit them, or the real
    /// expansion's re-evaluation would apply the write twice.
    pub(in crate::executor) fn queue_pending_subscript_writes(
        &self,
        writes: Vec<(String, String)>,
    ) {
        if !writes.is_empty() {
            PENDING_SUBSCRIPT_WRITES.with(|pending| pending.borrow_mut().extend(writes));
        }
    }

    /// rubash#2558: mark the deferred-write queue before a command-level
    /// `:?`/`?` pre-scan pass, and roll the queue back to the mark when
    /// the scan reaches no error verdict.
    ///
    /// GNU fetches a `${parameter:?word}` parameter exactly once:
    /// `parameter_brace_expand` (subst.c:9777) calls
    /// `array_value_internal` (arrayfunc.c), which evaluates the
    /// subscript inside that single fetch, and the error check reads the
    /// fetched value (`parameter_brace_expand_error`, subst.c:8216-8230,
    /// expands the message word only on the error path). Rubash's
    /// pre-scan is a second, verdict-only fetch layered over the real
    /// expansion, so the side-effect writes its subscript evaluations
    /// queue here must not survive a no-error verdict — the real
    /// expansion is about to evaluate the same subscript for real, and
    /// applying both copies runs the side effect twice (and the real
    /// fetch reads the element at the already-advanced index). On an
    /// error verdict the command aborts before any real expansion, so
    /// the scan's evaluation is the only one and its writes stay queued
    /// for the usual apply points, exactly as if no window existed.
    ///
    /// The mark is taken at whole-scan granularity, never per fragment:
    /// later fragments of the same scan legitimately observe earlier
    /// fragments' queued writes through the overlay (sparse-array
    /// verdicts depend on it), and nested scan windows compose because
    /// each rollback only truncates what its own window appended.
    pub(in crate::executor) fn scan_pending_writes_mark() -> usize {
        PENDING_SUBSCRIPT_WRITES.with(|w| w.borrow().len())
    }

    /// Roll back the deferred-write queue to a mark taken by
    /// `scan_pending_writes_mark`, discarding every write a no-error
    /// pre-scan pass appended. A queue shorter than the mark (a mid-scan
    /// apply drained it) truncates as a no-op.
    pub(in crate::executor) fn scan_pending_writes_rollback(mark: usize) {
        PENDING_SUBSCRIPT_WRITES.with(|w| w.borrow_mut().truncate(mark));
    }

    pub(in crate::executor) fn expand_braced_indexed_parameter(
        &self,
        name: &str,
    ) -> Option<String> {
        // A plain local/tempenv shadow owns the name (rubash#2424):
        // the carrier-derived faces below are the dynamic variable's
        // reads and must not answer for the shadowing binding.
        if name == "DIRSTACK[@]" || name == "DIRSTACK[*]" {
            if self.dirstack_shadowed() {
                return None;
            }
            return Some(crate::builtins::pushd::stack_words(
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
            ));
        }
        if !self.dirstack_shadowed() {
            if let Some(index) = name
                .strip_prefix("DIRSTACK[")
                .and_then(|rest| rest.strip_suffix(']'))
                .and_then(|index| self.dirstack_subscript(index))
            {
                return Some(
                    crate::builtins::pushd::stack_value(
                        &self.shell_state.env_vars,
                        &self.shell_state.cwd,
                        index,
                    )
                    .unwrap_or_default(),
                );
            }
        }
        // The substring form is tried BEFORE the `#`-prefix arms below:
        // `${#:0:1}` is a substring of the `$#` value, but the `#` arm
        // claims every `#`-initial name and returns None for non-length
        // operands, so a substring arm placed after them never saw it
        // (rubash#3063). The parse admits only a bare `#`
        // name before the colon, so the length forms (`${#arr[@]}`,
        // `${#?}`, `${#v}`) — none of which carry a top-level colon
        // after a bare `#` — still fall through to the arms below.
        if let Some(((var_name, offset, length), writes)) =
            self.parse_parameter_substring_with_writes(name)
        {
            // rubash#3649: this parse's result is the expansion, so commit
            // its offset/length arithmetic writes.
            self.queue_pending_subscript_writes(writes);
            return Some(self.expand_braced_substring_parameter(var_name, offset, length));
        }
        if let Some(array_name) = name.strip_prefix('#').and_then(|name| {
            name.strip_suffix("[@]")
                .or_else(|| name.strip_suffix("[*]"))
        }) {
            if array_name == "GROUPS" && !self.groups_shadowed() {
                return Some(self.groups_words().len().to_string());
            }
            let storage = self.parameter_array_storage(array_name);
            let resolved = self
                .resolved_variable_name(array_name)
                .unwrap_or_else(|| array_name.to_string());
            // Cell type, not storage text: `${#x[@]}` on a scalar
            // `x='(a b c)'` is 1, not 3 (rubash#755).
            let is_array = self.parameter_is_array_variable(&resolved);
            // GNU subst.c:7502-7517 array_length_reference: with nounset
            // active, an absent (var == 0), declared-unset
            // (att_invisible -> DECLARED_UNSET_VARS), or non-array
            // (assoc_p == 0 && array_p == 0, i.e. a plain scalar) variable
            // is an error in the all-elements length form. Because the
            // subscript IS `@'/`*', the ksh93 branch applies (subst.c:7510-
            // 7516): err_unboundvar prints `name: unbound variable` (the
            // subscript is temporarily NUL'd at subst.c:7512-7513, so the
            // message carries only the bare name), set_exit_status(1) runs
            // (subst.c:7504), and the returned -1 becomes &expand_wdesc_error
            // (subst.c:9955-9956): the enclosing command is abandoned but
            // the script continues with $? == 1. The non-fatal
            // expansion-error rails below mirror the err_badarraysub path
            // (subst.c:7568) already used by expand_braced_length_parameter.
            // FUNCNAME carries att_invisible outside any function
            // (variables.c:1812 make_funcname_visible), so it joins the
            // unbound class at function_depth == 0 even though the init
            // marks it in ARRAY_VARS (probe 2026-09-27: set -u;
            // echo ${#FUNCNAME[@]} at top level errors non-fatally, the
            // other dynamic arrays do not).
            let unbound_class = storage.is_none()
                || (array_name == "FUNCNAME" && self.shell_state.function_depth == 0)
                || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, &resolved)
                || !is_array;
            if unbound_class && self.shell_state.env_vars.shell_option_enabled("nounset") {
                self.write_diagnostic_fd2(
                    format!("{}{array_name}: unbound variable\n", self.error_prefix()).as_bytes(),
                );
                self.shell_state.arithmetic_nonfatal_error.set(true);
                return Some(String::new());
            }
            return Some(
                storage
                    .map(|_value| {
                        if is_array {
                            self.array_length(array_name)
                        } else {
                            1
                        }
                    })
                    .unwrap_or(0)
                    .to_string(),
            );
        }
        // `${#}` is the braced spelling of `$#`; `${##pat}` and `${#%pat}`
        // are prefix/suffix removal on `$#`, not length expansions. The
        // bare `${##}` however is the LENGTH of `$#` (exp.tests:376 prints
        // 1 with $#=5), like `${#!}` is the length of `$!`.
        if name == "#" {
            return Some(self.expand_parameter_named_value("#"));
        }
        if let Some(rest) = name.strip_prefix('#') {
            // subst.c:9798-9810 + 9837-9862 + 9931-9938
            // valid_length_expression: `${#` is the length form only when
            // the text after `#` is an identifier, an all-digit
            // positional, an array reference, or a single
            // special-parameter char (`${#-}` is len($-), `${##}` is
            // len($#)). Otherwise `#` IS the `$#` parameter and the next
            // char is an operator on it — `${#/x/y}` is pattern
            // substitution on `$#`, `${#-x}` the default-word op, and
            // `${##pat}`/`${#%pat}` are removal ops on `$#`. The
            // parameter_errors gate (is_length_operator_expression) has
            // already rejected the empty-word operator forms and the
            // `#`+starter bad-length names.
            let bytes = rest.as_bytes();
            // rubash#1287: `${#$'...'}` — GNU accepts a complete ANSI-C
            // quoted literal as the length operand and expands the
            // length of the unset parameter: 0.
            if crate::executor::expand_word::ansi_c_literal_end(bytes) == Some(bytes.len() - 1) {
                return Some("0".to_string());
            }
            let is_length_operand = bytes.iter().all(|b| b.is_ascii_digit())
                || is_shell_name(rest)
                || (rest.len() == 1
                    && matches!(bytes[0], b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!'))
                || parse_array_subscript(rest)
                    .is_some_and(|(array_name, _)| is_shell_name(array_name));
            if is_length_operand {
                return Some(self.expand_braced_length_parameter(rest));
            }
            return None;
        }
        // (The substring form is handled near the top of this function,
        // before the `#`-prefix arms — see the comment there.)
        // GNU valid_array_reference only treats NAME[...] as an array
        // subscript when NAME is a valid identifier. A pattern-replacement
        // word like `z//[^;]` extracts array name "z//" here; without the
        // identifier check the `;` key failed arithmetic evaluation and
        // printed a spurious "z//: bad array subscript" (new-exp8.sub).
        if let Some((array_name, _)) = parse_array_subscript(name) {
            if is_shell_name(array_name) {
                return self.array_element_parameter_value(name);
            }
        }
        None
    }

    fn expand_braced_length_parameter(&self, var_name: &str) -> String {
        if matches!(var_name, "@" | "*") {
            return self.shell_state.positional_window().len().to_string();
        }
        if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
            // rubash#1635: measure in data units like every other leg
            // of this function — the transport text counts a carrier
            // escape pair (U+E400 + payload, raw-byte pair) as two
            // chars for what is one data character.
            return parameter_char_length(&self.expand_parameter_named_value(var_name)).to_string();
        }
        if let Some((array_name, index)) = parse_array_integer_subscript(var_name) {
            // GNU subst.c:7488 array_length_reference: an absent or
            // invisible (declared-unset) variable returns 0 BEFORE the
            // subscript is adjudicated — no diagnostic even for a
            // negative subscript.
            if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, array_name) {
                return "0".to_string();
            }
            // PIPESTATUS elements live in the cell, never in the env
            // mirror, so the mirror legs below read 0 for every live
            // element; adjudicate through the shape machinery instead
            // (rubash#1555: live lengths, and the scalar-shape window
            // form ${#PIPESTATUS[-1]} is the bad-subscript case).
            if self.resolved_variable_name(array_name).as_deref() == Some("PIPESTATUS") {
                use crate::shell::state::PipestatusShape;
                let shape = self.shell_state.pipestatus_shape;
                if shape == PipestatusShape::Absent {
                    return "0".to_string();
                }
                if let Some(element) = self.pipestatus_element(index) {
                    return parameter_char_length(&element).to_string();
                }
                if index < 0
                    && matches!(shape, PipestatusShape::Scalar | PipestatusShape::LiveArray)
                    && !self.pipestatus_subscript_resolves(index)
                {
                    self.write_diagnostic_fd2(
                        format!("{}[{}]: bad array subscript\n", self.error_prefix(), index)
                            .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
                return "0".to_string();
            }
            // GNU subst.c:7561-7569: negative subscripts to indexed arrays
            // count back from end; if still negative, err_badarraysub is
            // called and the expansion returns empty (array.tests:232-240
            // ${#xpath[-10]} with max_index=5 -> -4 -> bad array subscript,
            // echo produces an empty line, not "0"). The rebase is gated
            // on array_p(var) (subst.c:7563), so a SCALAR base with a
            // negative subscript takes the same error return
            // (rubash#1555: ${#v[-1]} printed the scalar's length via
            // the dense mirror resolve instead).
            if index < 0 && !self.parameter_is_array_variable(array_name) {
                if self.shell_state.env_vars.get(array_name).is_none() {
                    return "0".to_string();
                }
                self.write_diagnostic_fd2(
                    format!("{}[{}]: bad array subscript\n", self.error_prefix(), index).as_bytes(),
                );
                self.shell_state.arithmetic_nonfatal_error.set(true);
                return String::new();
            }
            if let Some(value) = self.shell_state.env_vars.get(array_name) {
                if let Some(resolved) = resolve_indexed_array_subscript(value, index) {
                    if let Some(element) = array_value_at(value, resolved) {
                        return parameter_char_length(&element).to_string();
                    }
                } else if index < 0 {
                    self.write_diagnostic_fd2(
                        format!("{}[{}]: bad array subscript\n", self.error_prefix(), index)
                            .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
            }
            return "0".to_string();
        }
        if let Some((array_name, index)) = parse_array_numeric_subscript(var_name) {
            return self
                .shell_state
                .env_vars
                .get(array_name)
                .and_then(|value| array_value_at(value, index))
                .map(|value| parameter_char_length(&value).to_string())
                .unwrap_or_else(|| "0".to_string());
        }
        if let Some((array_name, raw_key)) = parse_array_subscript(var_name) {
            if self.is_assoc_parameter_array(array_name) {
                let key = self.assoc_subscript_key(raw_key);
                // GNU subst.c:7545-7552: for assoc arrays, if the expanded
                // key is empty, report `bad array subscript` and return empty
                // (assoc.tests:99 ${#wheat[$unset]} with $unset empty).
                // GNU reports the raw (unexpanded) subscript text in the
                // error: `[$unset]: bad array subscript`.
                if key.is_empty() {
                    self.write_diagnostic_fd2(
                        format!(
                            "{}[{}]: bad array subscript\n",
                            self.error_prefix(),
                            raw_key
                        )
                        .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
                // rubash#2004: the typed cell settles hit and miss; the
                // storage leg below runs only when it cannot.
                if let Some(settled) = self.assoc_element_value_settled(array_name, &key) {
                    return settled
                        .map(|value| parameter_char_length(&value).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                return self
                    .parameter_array_storage(array_name)
                    .and_then(|value| assoc_value_at(&value, &key))
                    .map(|value| parameter_char_length(&value).to_string())
                    .unwrap_or_else(|| "0".to_string());
            }
            // GNU subst.c param_expand: a subscript that is not a plain
            // integer is evaluated as an arithmetic expression
            // (array4.sub: ${#LNAME[$(( 0 ))]} -> length of LNAME[0]).
            // parse_array_integer_subscript / parse_array_numeric_subscript
            // only accept bare digit strings, so evaluate the subscript
            // here for scalar vars and indexed arrays alike.
            let index = if let Some(raw_expr) =
                crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(raw_key)
            {
                // rubash#4768: expand nested parameter/command/arithmetic
                // substitutions and `$#`/`$-` inside `$((...))` before evalexp.
                let expr = self.expand_arithmetic_special_parameters(raw_expr.trim());
                let expr = self.expand_embedded_parameters(&expr);
                // `$((...))` keeps its own writes-capturing evaluation so
                // `count++` side effects survive the cloned env. Dynamic
                // variables resolve through the Executor's RNG/dynamic
                // snapshot like every other subscript evaluation path
                // (arrayfunc.c:1353 -> expr.c:1183 expr_streval,
                // rubash#299).
                let overlaid = env_vars_with_pending_subscript_writes(&self.shell_state.env_vars);
                let dynamic_values = self.arith_dynamic_context();
                // GNU arrayfunc.c:1373-1377 array_expand_index clears
                // this_command_name around evalexp (rubash#3295).
                let (result, writes) = {
                    let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                    eval_conditional_arith_value_with_writes(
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
                    PENDING_SUBSCRIPT_WRITES.with(|w| {
                        w.borrow_mut().extend(writes);
                    });
                }
                result
            } else {
                // GNU array_expand_index -> evalexp (arrayfunc.c:1353-1391):
                // one expand_subscript_string pass (Raw), then no-expand
                // evaluation — a surviving $name/$(...) is "operand
                // expected" and evalerror aborts the command list.
                match self.eval_indexed_subscript_deferred(SubscriptSource::Raw(raw_key)) {
                    IndexedSubscript::Index(index) => Some(index),
                    // Empty (${#a[]}) and Error both abandon the expansion;
                    // GNU reports the error / drops the word and produces
                    // empty output (bad substitution / operand expected).
                    IndexedSubscript::Empty | IndexedSubscript::Error => None,
                }
            };
            if let Some(index) = index {
                if let Some(value) = self.shell_state.env_vars.get(array_name) {
                    if let Some(resolved) = resolve_indexed_array_subscript(value, index) {
                        if let Some(element) = array_value_at(value, resolved) {
                            return parameter_char_length(&element).to_string();
                        }
                    }
                    // Scalar variable: ${#scalar[$(( 0 ))]} is the length
                    // of the scalar value (GNU variables.c: a scalar is a
                    // one-element array at index 0).
                    if !self.parameter_is_array_variable(array_name) && index == 0 {
                        if let Some(scalar) = self.scalar_parameter_value(array_name, value) {
                            return parameter_char_length(&scalar).to_string();
                        }
                    }
                }
            }
            return "0".to_string();
        }
        if let Some(value) = self.dynamic_parameter_value(var_name) {
            return parameter_char_length(&value).to_string();
        }
        // GNU subst.c ${#name} over a nameref: the length of the value the
        // reference resolves to. A cell naming a variable resolves through
        // it (an array contributes element 0); a cell naming an array
        // element contributes that element; an invalid cell falls back to
        // the length of the cell string itself
        // (nameref24.sub: name4 -> 'aa&bb' prints 5, name2 -> unset prints 0).
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, var_name) {
            let cell = self
                .shell_state
                .env_vars
                .get(var_name)
                .cloned()
                .unwrap_or_default();
            if is_shell_name(&cell) {
                // The resolved target may itself be a dynamic variable
                // (SECONDS/RANDOM/...): the read runs its get hook, so
                // the length is the dynamic value's (rubash#1352).
                if let Some(dynamic) = self.dynamic_parameter_value(&cell) {
                    return parameter_char_length(&dynamic).to_string();
                }
                if let Some(target_value) = self.shell_state.env_vars.get(&cell) {
                    if self.parameter_is_array_variable(&cell) {
                        let element_zero = if self.is_assoc_parameter_array(&cell) {
                            assoc_value_at(target_value, "0")
                        } else {
                            array_value_at(target_value, 0)
                        };
                        return element_zero
                            .map(|value| parameter_char_length(&value).to_string())
                            .unwrap_or_else(|| "0".to_string());
                    }
                    return parameter_char_length(target_value).to_string();
                }
                if let Some(crate::shell::Variable {
                    value: crate::shell::ShellValue::Scalar(scalar),
                    ..
                }) = self.shell_state.variables.get(&cell)
                {
                    return parameter_char_length(scalar).to_string();
                }
                return "0".to_string();
            }
            if let Some((array_name, key)) = parse_array_subscript(&cell) {
                if self.is_assoc_parameter_array(array_name) {
                    let key = self.assoc_subscript_key(key);
                    // rubash#2004: settled cell lookup first, as in the
                    // direct length leg above.
                    if let Some(settled) = self.assoc_element_value_settled(array_name, &key) {
                        return settled
                            .map(|value| parameter_char_length(&value).to_string())
                            .unwrap_or_else(|| "0".to_string());
                    }
                    return self
                        .parameter_array_storage(array_name)
                        .and_then(|value| assoc_value_at(&value, &key))
                        .map(|value| parameter_char_length(&value).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                if let Ok(index) = key.parse::<usize>() {
                    return self
                        .shell_state
                        .env_vars
                        .get(array_name)
                        .and_then(|value| array_value_at(value, index))
                        .map(|value| parameter_char_length(&value).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                return "0".to_string();
            }
            return parameter_char_length(&cell).to_string();
        }
        self.shell_state
            .env_vars
            .get(var_name)
            .map(|value| {
                // Cell type, not storage text: `${#x}` is the whole-string
                // length for a scalar `x='(a b c)'`, element 0's length for
                // a genuine array (rubash#755).
                if self.parameter_is_array_variable(var_name) {
                    let element_zero = if self.is_assoc_parameter_array(var_name) {
                        assoc_value_at(value, "0")
                    } else {
                        array_value_at(value, 0)
                    };
                    element_zero
                        .map(|value| parameter_char_length(&value).to_string())
                        .unwrap_or_else(|| "0".to_string())
                } else {
                    parameter_char_length(value).to_string()
                }
            })
            .unwrap_or_else(|| "0".to_string())
    }

    pub(in crate::executor) fn expand_braced_substring_parameter(
        &self,
        var_name: &str,
        offset: isize,
        length: Option<isize>,
    ) -> String {
        if let Some(value) = self.indirect_substring_parameter(var_name, offset, length) {
            return value;
        }
        if matches!(var_name, "@" | "*") {
            let separator = if var_name == "*" {
                self.ifs_first_char_separator()
            } else {
                " ".to_string()
            };
            return positional_parameter_substring_with_zero(
                self.shell_state.positional_window(),
                &self.script_name_value(),
                offset,
                length,
            )
            .join(&separator);
        }
        if let Some(array_name) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            return self
                .array_subscript_range_values(array_name, offset, length)
                .map(|values| {
                    let values = values
                        .into_iter()
                        .map(normalize_array_expanded_value)
                        .collect::<Vec<_>>();
                    self.join_expanded_array_values(values, var_name)
                })
                .unwrap_or_default();
        }
        if let Some(value) = self.array_element_parameter_value(var_name) {
            return parameter_substring(&value, offset, length);
        }
        // GNU param_expand fetches the parameter's value generically
        // BEFORE the substring dispatch and hands it to
        // parameter_brace_substring (subst.c:9050, call site
        // subst.c:10179) — special parameters included (`?` is
        // itos(last_command_exit_value)). Resolve them here, in the
        // callee, the same way expand_braced_length_parameter does:
        // two of the call sites used to fetch the value on this
        // function's behalf, but the plain-word dispatcher path did
        // not, so the whole family sliced empty there (rubash#3063).
        if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
            let value = self.expand_parameter_named_value(var_name);
            return parameter_substring(&value, offset, length);
        }
        if is_shell_name(var_name) {
            // GNU variables.c get_string_value returns element [0] when a
            // bare array name is expanded without a subscript, so the slice
            // must operate on element 0 rather than the raw typed array
            // storage (probe: av=(abcd efgh); ${av:1:2} -> "bc").
            return self
                .parameter_pattern_scalar_value(var_name)
                .map(|value| parameter_substring(&value, offset, length))
                .unwrap_or_default();
        }
        String::new()
    }

    fn indirect_substring_parameter(
        &self,
        var_name: &str,
        offset: isize,
        length: Option<isize>,
    ) -> Option<String> {
        let indirect_name = self
            .indirect_parameter_body(var_name)
            .filter(|body| !body.is_empty())?;
        // A bare nameref `${!r:off:len}` slices the target's NAME text
        // (GNU parameter_brace_expand_indir), not the target's value.
        if is_shell_name(indirect_name) {
            if let Some(target_name) = self.nameref_target_name(indirect_name) {
                return Some(parameter_substring(&target_name, offset, length));
            }
        }
        // rubash#4633: resolve every indirect holder (`y`, `y[@]`, `y[*]`,
        // `y[0]`, `#`, `?`, `@`, `*`, digits) through the unified
        // `indirect_holder_target_name` and delegate the slice to
        // `expand_braced_substring_parameter(&target_expr, ...)` so array
        // targets (including sparse arrays and `[*]`), positionals, and
        // scalars all share GNU's exact slicing semantics.
        let Some(target_expr) = self.indirect_holder_target_name(indirect_name) else {
            return Some(String::new());
        };
        if !Self::is_valid_indirect_target(&target_expr) {
            // `<target_expr>: invalid variable name` is diagnosed by the
            // parameter-expansion error pre-scan.
            return Some(String::new());
        }
        if target_expr == "*" {
            return Some(
                positional_parameter_substring_with_zero(
                    self.shell_state.positional_window(),
                    &self.script_name_value(),
                    offset,
                    length,
                )
                .join(" "),
            );
        }
        Some(self.expand_braced_substring_parameter(&target_expr, offset, length))
    }
}

/// GNU subst.c ${#name} length: MB_STRLEN over the value (subst.c:8308)
/// -> MBSLEN (include/shmbutil.h:48-49) -> mbstrlen
/// (lib/sh/shmbchar.c:56-79), which steps with the C library's
/// `mbrlen`.
///
/// In a multibyte locale this is one character per valid multibyte sequence,
/// one per byte of an invalid sequence (MB_INVALIDCH -> clen = 1). In a
/// single-byte locale MB_CUR_MAX is 1 and every byte is one character,
/// including a byte that only starts a multibyte sequence, so intl1.sub
/// reports 31/30 instead of 16/15 once setlocale() has fallen back to the C
/// locale.
///
/// Raw bytes >= 0x80 travel inside rubash words as U+E000 marker pairs
/// (substitution_metadata), so the value must be decoded to its byte view
/// before counting (intl.tests: a=$'\303\251' is 1, not the 4 chars of two
/// marker pairs).
pub(in crate::executor) fn parameter_char_length(value: &str) -> usize {
    // Pure ASCII contains neither U+E000 raw-byte markers nor U+E400 literal
    // escapes, and every byte is a single character in both single-byte and
    // multibyte locales.
    if value.is_ascii() {
        return value.len();
    }

    // decode_raw_byte_markers also restores the E400 literal-char escape
    // (E400 + c -> c), so a value carrying user PUA data like
    // `$'\uE301'` (stored as E400 E301) must take the decode path too —
    // otherwise the escape introducer is miscounted as a character
    // (rubash#735: `${#x}` was 2, not 1).
    let literal_escape = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    let has_sentinel =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
            .is_some_and(|sentinel| value.contains(sentinel));
    let decoded;
    let bytes: &[u8] = if has_sentinel || value.contains(literal_escape) {
        decoded = crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes());
        &decoded
    } else {
        value.as_bytes()
    };

    if !crate::locale::is_multi_byte() {
        return bytes.len();
    }

    // mbstrlen (lib/sh/shmbchar.c:56) counts one character per valid
    // mbrlen sequence — including glibc's extended 5/6-byte UTF-8 forms
    // — and one per byte of an invalid sequence (utf8_mblen,
    // locale.rs).
    crate::locale::multibyte_char_count(bytes)
}

#[cfg(test)]
mod fragment_path_tests {
    use super::*;

    #[test]
    fn live_path_restores_parent_and_frozen_values_do_not_cross_sites() {
        // GNU subst.c:9777 parameter_brace_expand resolves each occurrence
        // at its own position, even if two fragments have identical text.
        let _ctx = WordCtxGuard::new(next_word_ctx());
        assert!(sub_site_key("same").is_none());
        {
            let _outer = SubSiteGuard::new(3);
            let key = sub_site_key("same").unwrap();
            assert_eq!(key.0 .1, vec![3]);
            assert_eq!(frozen_fragment_for("same"), None);
            frozen_fragment_store(key.clone(), "before".to_owned());
            {
                let _nested = SubSiteGuard::new(usize::MAX);
                let child = sub_site_key("same").unwrap();
                assert_eq!(child.0 .1, vec![3, usize::MAX]);
                assert_eq!(frozen_fragment_for("same"), None);
            }
            assert_eq!(sub_site_key("same").unwrap(), key);
            assert_eq!(frozen_fragment_for("same").as_deref(), Some("before"));
        }
        assert!(!sub_site_active());
        let _sibling = SubSiteGuard::new(4);
        assert_eq!(frozen_fragment_for("same"), None);
    }

    #[test]
    fn parameter_char_length_ascii_fastpath_matches_decode_path() {
        for sample in ["", "a", "hello world 1234567890", "\t\n !~"] {
            assert_eq!(parameter_char_length(sample), sample.len());
        }
        // Non-ASCII UTF-8 and literal-char-escaped PUA still take the decode path.
        let pua_escaped = format!(
            "{}{}",
            crate::executor::markers::LITERAL_CHAR_ESCAPE,
            char::from_u32(0xE301).unwrap()
        );
        let expected_pua_len = if crate::locale::is_multi_byte() { 1 } else { 3 };
        assert_eq!(parameter_char_length(&pua_escaped), expected_pua_len);
        let raw_utf8 = crate::executor::substitution_metadata::bytes_to_shell_text(&[0xC3, 0xA9]);
        if crate::locale::is_multi_byte() {
            assert_eq!(parameter_char_length(&raw_utf8), 1);
            assert_eq!(parameter_char_length("café"), 4);
        } else {
            assert_eq!(parameter_char_length(&raw_utf8), 2);
            assert_eq!(parameter_char_length("café"), 5);
        }
    }
}
