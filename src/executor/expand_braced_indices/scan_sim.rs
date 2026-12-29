use super::*;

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
