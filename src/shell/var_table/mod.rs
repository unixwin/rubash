//! Structured variable attributes — the GNU `att_*` flag port.
//!
//! GNU reference: `variables.h:124-133` stores every declare-family
//! attribute as an `att_*` bit on the `SHELL_VAR` struct itself
//! (`att_exported`, `att_readonly`, `att_integer`, `att_uppercase`,
//! `att_lowercase`, `att_nameref`, `att_array`, `att_associative`,
//! `att_trace`, ...). Reading, setting, or clearing one is a bit test on
//! the variable's cell — there is no list to scan.
//!
//! Rubash historically encoded the same facts as membership in
//! `__RUBASH_*_VARS` marker strings inside the flat env map (a
//! DATA_DOLLAR-joined name list per attribute). Every query was a
//! split+scan and every write a collect+join+insert; `local a=$1 b=$2
//! c=$3` paid 77 list scans and 60 list rewrites per call (perf11:
//! 1.54M `is_marked_var` + 1.2M `set_marked_var` per 20000-iteration
//! run). `VarTable` ports the GNU model: a `HashMap<String, VarAttrs>`
//! beside the value map, one lookup per query, bit compares per write.
//!
//! All six maps/sets use the FxHash hasher (`rustc_hash`) instead of
//! the std SipHash hasher (rubash#3232): profiling ranked SipHash on
//! the name-keyed tables as the #1 cost of scalar variable access —
//! one read/write pays several hashes across `values`, `attrs` and
//! the freshness side tables. The swap is safe because no consumer
//! depends on iteration order: `set` / `declare -p` / `export -p`
//! sort before printing, child-env composition is ordered-Vec based,
//! and std HashMap iteration order was per-process randomized anyway.
//!
//! ## The two forms and who owns them
//!
//! - `attrs` (the `VarAttrs` map) is AUTHORITATIVE for the ten
//!   declare-family keys listed in `attr_flag`. All reads of those keys
//!   go through `VarTable` methods.
//! - The marker strings in `values` remain as the SERIALIZED form and
//!   stay synchronized on every real flip, because they are still load
//!   bearing at the boundaries:
//!   - **Process boundary**: `Executor::new` imports the whole process
//!     environment verbatim, so a child rubash started by a parent
//!     rubash receives the attribute lists as env entries
//!     (`from_values` parses them back into `attrs` at construction).
//!   - **List enumeration** (child-env export lists, `declare -p`
//!     renderers) reads the strings, which preserve insertion order.
//! - Keys outside the ten (`__RUBASH_*_FUNCTIONS`,
//!   `__RUBASH_ASSOC_128_VARS`, `__RUBASH_CAPCASE_VARS`,
//!   `__RUBASH_UNSET_DYNAMIC_VARS`, ...) are list-shaped facts, not
//!   SHELL_VAR attributes; they live in the strings only and the
//!   dispatch helpers fall through to the string path for them.
//!
//! Direct writes of the ten marker strings through the `DerefMut` value
//! view are FORBIDDEN — they would desynchronize the two forms. All
//! attribute mutation goes through `mark_name` / `unmark_name` /
//! `set_attrs` / `replace_attr_list`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Deref;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::executor::assignment_helpers::{assoc_entries_cached, assoc_entries_uncached};
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use crate::executor::{
    indexed_array_entries_cached, indexed_array_segment, ARRAY_VARS, ASSOC_VARS,
    DECLARED_UNSET_VARS, EXPORTED_VARS, INTEGER_VARS, LOWERCASE_VARS, NAMEREF_VARS, READONLY_VARS,
    TRACE_VARS, UPPERCASE_VARS,
};

/// The ten declare-family SHELL_VAR attributes (variables.h:124-133
/// att_* port). Captured and restored as one unit by function frames
/// (`local_attr_scopes`), tempenv snapshots, and `declare -g` save/restore.
///
/// The listing underlay for the innermost tempenv frame (rubash#1569):
/// for each name bound by the frame, `None` when no binding existed
/// before the frame (listings must hide the name) or `Some((env text,
/// attrs))` for the pre-frame binding a listing must render instead of
/// the live tempvar cell. See Executor::tempenv_listing_underlay.
pub type TempenvListingUnderlay =
    std::collections::HashMap<String, Option<(Option<String>, VarAttrs)>>;

/// `pub` because builtin dispatch entries (`set::set`, `declare::execute`,
/// ...) take `&mut VarTable`; every method stays crate-visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VarAttrs {
    pub(crate) exported: bool,
    pub(crate) readonly: bool,
    pub(crate) integer: bool,
    pub(crate) uppercase: bool,
    pub(crate) lowercase: bool,
    pub(crate) nameref: bool,
    pub(crate) array: bool,
    pub(crate) assoc: bool,
    pub(crate) trace: bool,
    /// variables.c `unset` with att_invisible semantics: `local x` with
    /// no value leaves the name bound-but-valueless until the frame pops.
    pub(crate) declared_unset: bool,
}

impl VarAttrs {
    pub(crate) fn is_empty(&self) -> bool {
        *self == VarAttrs::default()
    }

    /// Flag state for one of the ten attribute keys, or `None` for a key
    /// that is not a SHELL_VAR attribute (function marks, capcase, ...).
    pub(crate) fn flag(&self, key: &str) -> Option<bool> {
        Some(match key {
            EXPORTED_VARS => self.exported,
            READONLY_VARS => self.readonly,
            INTEGER_VARS => self.integer,
            UPPERCASE_VARS => self.uppercase,
            LOWERCASE_VARS => self.lowercase,
            NAMEREF_VARS => self.nameref,
            ARRAY_VARS => self.array,
            ASSOC_VARS => self.assoc,
            TRACE_VARS => self.trace,
            DECLARED_UNSET_VARS => self.declared_unset,
            _ => return None,
        })
    }

    /// Mutable flag slot for one of the ten attribute keys.
    pub(crate) fn flag_mut(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            EXPORTED_VARS => &mut self.exported,
            READONLY_VARS => &mut self.readonly,
            INTEGER_VARS => &mut self.integer,
            UPPERCASE_VARS => &mut self.uppercase,
            LOWERCASE_VARS => &mut self.lowercase,
            NAMEREF_VARS => &mut self.nameref,
            ARRAY_VARS => &mut self.array,
            ASSOC_VARS => &mut self.assoc,
            TRACE_VARS => &mut self.trace,
            DECLARED_UNSET_VARS => &mut self.declared_unset,
            _ => return None,
        })
    }
}

/// The ten attribute keys, in `VarAttrs` declaration order.
pub(crate) const ATTR_KEYS: [&str; 10] = [
    EXPORTED_VARS,
    READONLY_VARS,
    INTEGER_VARS,
    UPPERCASE_VARS,
    LOWERCASE_VARS,
    NAMEREF_VARS,
    ARRAY_VARS,
    ASSOC_VARS,
    TRACE_VARS,
    DECLARED_UNSET_VARS,
];

/// Process-unique id source for `VarTable::instance_id` (rubash#3232).
/// Ids start at 1 so the all-zero gate record in the signals module can
/// never alias a real table.
static NEXT_TABLE_INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// What one in-place subshell boundary must put back: the first prior value
/// of every name written since it opened, plus the small bookkeeping fields.
/// Saving costs nothing per variable; restoring costs one step per written
/// name, however often it was written.
#[derive(Clone, Debug)]
struct Layer {
    values: FxHashMap<String, Option<String>>,
    attrs: FxHashMap<String, Option<VarAttrs>>,
    trap_generation: u64,
    setopt_generation: u64,
    setopt_cache: Option<(u64, u64)>,
    debug_trap_active_cache: Option<(u64, bool)>,
    any_trap_action_cache: Option<(u64, bool)>,
    histtimeformat_known: Option<bool>,
    canonical_stdin: bool,
    stdin_rewrites: u64,
    stdin_rebound: bool,
    array_cells_dirty: bool,
    tracked: FxHashSet<String>,
    stale: FxHashSet<String>,
    mirror_epoch: FxHashMap<String, u64>,
    synced_epoch: FxHashMap<String, u64>,
    /// Open list snapshots and how much of their undo log existed.
    list_marks: Vec<ListMark>,
    list_log_len: usize,
    list_log_epoch: u64,
    /// Debug builds also take the full copy and check the journal against it.
    #[cfg(debug_assertions)]
    shadow: (FxHashMap<String, String>, FxHashMap<String, VarAttrs>),
}

/// The attribute lists a prefix assignment snapshots and replays.
const SNAPSHOT_LISTS: [&str; 2] = [EXPORTED_VARS, NAMEREF_VARS];

/// Past this many logged attribute writes (plus four per attributed name) the
/// open snapshots are forgotten; restoring one then rebuilds the whole list.
const LIST_LOG_LIMIT: usize = 4096;

/// One open list snapshot: the text handed out and where the undo log stood.
/// Equal text means equal membership, so any mark with the same text serves.
#[derive(Clone, Debug)]
struct ListMark {
    list: usize,
    text: Option<std::rc::Rc<str>>,
    log_at: usize,
}

/// Parsed forms of one variable's array storage string, each filled on its
/// first read. A name can be read both ways (`${#m[3]}` on an assoc takes
/// the indexed parse), hence two slots behind one invalidation key.
#[derive(Debug, Default)]
struct ParsedArray {
    indexed: Option<Arc<BTreeMap<usize, String>>>,
    assoc: Option<AssocView>,
    /// The string is known to be in canonical form: one segment per element,
    /// each spelled as a full render would spell it. Only the one-element
    /// edits of `edit_element` carry this forward.
    canonical: bool,
    /// Every segment of the string parses on its own, so appending one adds
    /// exactly that binding. Duplicate segments are allowed.
    sound: bool,
}

/// One binding per distinct key. Order lives only in the storage string.
pub(crate) type AssocView = Arc<FxHashMap<String, String>>;

/// What a one-element edit of an array storage string did to its parse.
pub(crate) enum ElementEdit<'a> {
    /// A `[index]=value` segment was appended. `segment` is a storage string
    /// holding only it; `replaced` says the index was already bound, so the
    /// string now carries it twice.
    SetIndexed {
        segment: &'a str,
        replaced: bool,
    },
    /// The assoc counterpart of `SetIndexed`.
    SetAssoc {
        segment: &'a str,
        replaced: bool,
    },
    RemoveIndexed(usize),
    RemoveAssoc(&'a str),
}

/// Whether appending a segment to `value` leaves the parse of what is already
/// there alone: balanced quotes and no spelling (`$'...'`, unquoted escapes,
/// control or carrier characters) that the parsers read across segments.
fn sound_storage(value: &str) -> bool {
    let mut quoted = false;
    let mut chars = value.chars();
    if value.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX) {
        chars.next();
    }
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                chars.next();
            }
            '\\' | '\'' if !quoted => return false,
            '$' if !quoted && chars.as_str().starts_with('\'') => return false,
            _ if ch < ' ' || (0xe000..=0xf8ff).contains(&u32::from(ch)) => return false,
            _ => {}
        }
    }
    !quoted
}

/// A segment a full render could spell differently (`$'...'`, control or
/// carrier characters).
fn unstable_segment(segment: &str) -> bool {
    let mut chars = segment.chars();
    chars.next();
    unstable_text(chars.as_str())
}

/// Whether `value` holds a character of the marker block U+E300..=U+E3FF.
/// `declare -A m=(["$k"]=v)` can leave one in a stored key, and only a full
/// render turns it back into the character it stands for.
fn holds_carrier(value: &str) -> bool {
    value
        .as_bytes()
        .windows(2)
        .any(|pair| matches!(pair, [0xee, 0x8c..=0x8f]))
}

fn unstable_text(text: &str) -> bool {
    text.contains("$'")
        || text
            .chars()
            .any(|ch| ch < ' ' || (0xe000..=0xf8ff).contains(&u32::from(ch)))
}

/// The value map plus the structured attribute map.
///
/// `Deref` exposes the value map for the hundreds of existing read-only
/// call sites (plain `get`/`contains_key`/iteration). There is deliberately
/// NO `DerefMut`: every mirror write must pass through the inherent
/// choke-point methods below (`insert`/`remove`/`get_mut`/`entry`/`retain`),
/// which call `note_mirror_write` so a write to a tracked name marks its
/// typed cell stale. Attribute operations MUST use the methods below.
#[derive(Debug)]
pub struct VarTable {
    /// Exact decimal values last installed by stamp_line. The map remains
    /// authoritative, including across ambient restores and subshells.
    line_stamps: [Option<usize>; 2],
    values: FxHashMap<String, String>,
    attrs: FxHashMap<String, VarAttrs>,
    /// Identity of this logical table (rubash#3232). Assigned at
    /// construction — and re-assigned by `Clone` (see the manual impl
    /// below): every table object owns a unique id for its whole life.
    /// The kernel-trap reconcile gate keys on `(instance_id,
    /// trap_generation, kernel verdict epoch)`: equality proves the
    /// trap-relevant inputs are unchanged since the last reconcile, so
    /// the per-command boundary poll can skip it. A wholesale fresh
    /// table gets a fresh id and can never alias a previous table's
    /// recorded gate state.
    // Dead-code note: on non-unix targets no lib code reads this
    // field — its only readers are the unix-gated trap-reconcile gate
    // in `crate::signals::dispositions` and its tests. The field stays
    // ungated so `Default`/`Clone` keep one uniform shape (gating it
    // would split both struct literals); the id assignment is a single
    // atomic increment and the clone-freshness invariant is
    // platform-independent.
    #[allow(dead_code)]
    instance_id: u64,
    /// Bump-on-write generation for the `__RUBASH_TRAP_*` key family
    /// (plus `__RUBASH_INTERACTIVE`, which the reconcile verdict also
    /// reads). Bumped in `note_mirror_write`, the single funnel every
    /// value write passes through, so no trap-table writer can be
    /// missed (rubash#3232 plan item 3).
    trap_generation: u64,
    /// Bump-on-write generation for the `__RUBASH_SETOPT_*` key family,
    /// same funnel. Tags the cached option bitmap below (plan item 4).
    setopt_generation: u64,
    /// The FUNCTION_STDIN mirror is in canonical `bytes_to_shell_text`
    /// form from the read cursor on. Any write to that key clears it
    /// through `note_mirror_write`; `read` sets it after re-encoding the
    /// remainder, so the next split character needs only the bytes at
    /// the cursor rewritten.
    canonical_stdin: bool,
    /// Times FUNCTION_STDIN was rewritten in place (`get_mut`), so a copy
    /// of the table can tell that its offsets now index another buffer.
    stdin_rewrites: u64,
    /// This copy of the table bound FUNCTION_STDIN to an input of its own
    /// for the rest of its life.
    stdin_rebound: bool,
    /// Cached `set -o` option bitmap for `setopt_generation`:
    /// `(generation, bitmap)` as built by
    /// `crate::builtins::set::shell_option_bitmap`. `None` until first
    /// use. Sound against every mutation path — including a user
    /// assigning `__RUBASH_SETOPT_*` variables directly — because any
    /// such write funnels through `note_mirror_write` and bumps the
    /// generation, invalidating the cache.
    setopt_cache: std::cell::Cell<Option<(u64, u64)>>,
    /// Cached DEBUG trap active state keyed on `trap_generation`.
    debug_trap_active_cache: std::cell::Cell<Option<(u64, bool)>>,
    loop_trap_cache: std::cell::Cell<Option<(u64, bool)>>,
    /// Cached "some trap action is non-empty", keyed on `trap_generation`.
    any_trap_action_cache: std::cell::Cell<Option<(u64, bool)>>,
    /// Cached presence of `HISTTIMEFORMAT`, invalidated on any write to that key or `retain`.
    histtimeformat_known: std::cell::Cell<Option<bool>>,
    /// Set when a mirror write bypassed the typed-cell sync (declare-family
    /// builtins write through this table but cannot reach the executor's
    /// structured store). Readers consult it before trusting a typed cell;
    /// see `take_array_cells_dirty`.
    array_cells_dirty: bool,
    /// Names with a live typed cell in the executor's structured store
    /// (`shell_state.variables`). Only tracked names participate in the
    /// per-name freshness protocol; untracked writes skip the stale set
    /// entirely so marker/housekeeping keys never pollute it.
    tracked: FxHashSet<String>,
    /// Tracked names with an unsynced mirror write pending. A name is
    /// fresh when it is tracked and absent here (plus epoch equality, see
    /// below). Cleared per name by `mark_cell_synced`.
    stale: FxHashSet<String>,
    /// Names under a write watch (see `watch_writes`): `None` until the first
    /// write, then the value that write replaced. Empty except while a
    /// `mapfile -C` callback runs.
    write_watches: FxHashMap<String, Option<String>>,
    /// Per-name mirror-write epoch, bumped by every choked write to a
    /// tracked name. Lets read gates compare versions instead of only set
    /// membership (P1b/P1c).
    mirror_epoch: FxHashMap<String, u64>,
    /// Epoch the typed cell was last synced at (P1b sync helpers record
    /// here via `mark_cell_synced`).
    synced_epoch: FxHashMap<String, u64>,
    /// One layer per open boundary, innermost last. A clone copies them, so
    /// a clone assigned back later is still coherent with its boundaries.
    journal: Vec<Layer>,
    /// Set only on the empty placeholder a saved `ShellState` carries.
    boundary: Option<usize>,
    /// Rendered text of each snapshot list while its membership is unchanged.
    list_text: [Option<Option<std::rc::Rc<str>>>; 2],
    /// Snapshots not yet restored, and the attributes each write replaced
    /// since the oldest one opened.
    list_marks: Vec<ListMark>,
    list_log: Vec<(String, VarAttrs)>,
    list_log_epoch: u64,
    /// Per-name parsed views of array storage. The content-addressed parse
    /// memos hash and compare the whole storage string on every hit, so a
    /// length or element read cost O(array size); a view keyed by NAME is
    /// O(1) and stays right because every value write passes
    /// `note_mirror_write` (or `retain`), which drops it. A `&mut String`
    /// handed out by `get_mut`/`entry` borrows the table exclusively, so no
    /// view can be filled from the old value while that borrow is alive.
    parsed: RefCell<FxHashMap<String, ParsedArray>>,
    /// Arrays whose storage string holds an element twice since its last
    /// whole-string write, and no `\'` (see `admits_segment`).
    shadowed: FxHashSet<String>,
}

impl<'a> IntoIterator for &'a VarTable {
    type Item = (&'a String, &'a String);
    type IntoIter = std::collections::hash_map::Iter<'a, String, String>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}

impl Deref for VarTable {
    type Target = FxHashMap<String, String>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

// NOTE: no `DerefMut` by design (P1a dirty choke-point). Mutable access
// goes through the inherent methods below so every write is observed.

const CURRENT_LINE: &str = "__RUBASH_CURRENT_LINE";
const START_LINE: &str = "__RUBASH_CMD_START_LINE";

#[derive(Clone, Copy)]
pub(crate) enum LineStamp {
    Current,
    Start,
}

impl VarTable {
    /// GNU execute_cmd.c:295 SET_LINE_NUMBER assigns an integer. Repeated
    /// commands on one line need no formatting, hashing or journal access.
    /// Keep the two stamps independent: a multiline word can end on a
    /// different line, and an ambient restore only updates Current.
    pub(crate) fn stamp_line(&mut self, stamp: LineStamp, line: usize) {
        if self.line_stamps[stamp as usize] == Some(line) {
            return;
        }
        let key = match stamp {
            LineStamp::Current => CURRENT_LINE,
            LineStamp::Start => START_LINE,
        };
        self.write_line(key, line);
        // Publish only after get_mut/insert has invalidated the old stamp.
        self.line_stamps[stamp as usize] = Some(line);
    }

    fn write_line(&mut self, key: &str, line: usize) {
        let mut buffer = [0u8; 20];
        let mut value = line;
        let mut position = buffer.len();
        loop {
            position -= 1;
            buffer[position] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let rendered = std::str::from_utf8(&buffer[position..]).unwrap_or("0");
        // Reuse the stored key's allocation: `insert(key.to_string(), ...)`
        // rebuilt the key String on every stamp (two stamps per command in the
        // reader loop), and the map already owns that key. `get_mut` hashes the
        // same way, so the only observable difference is the skipped alloc.
        if let Some(slot) = self.get_mut(key) {
            if slot.as_str() == rendered {
                return;
            }
            slot.clear();
            slot.push_str(rendered);
        } else {
            self.insert(key.to_string(), rendered.to_string());
        }
    }
}

impl Default for VarTable {
    fn default() -> Self {
        VarTable {
            line_stamps: [None; 2],
            values: FxHashMap::default(),
            attrs: FxHashMap::default(),
            instance_id: NEXT_TABLE_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            trap_generation: 0,
            setopt_generation: 0,
            canonical_stdin: false,
            stdin_rewrites: 0,
            stdin_rebound: false,
            setopt_cache: std::cell::Cell::new(None),
            debug_trap_active_cache: std::cell::Cell::new(None),
            loop_trap_cache: std::cell::Cell::new(None),
            any_trap_action_cache: std::cell::Cell::new(None),
            histtimeformat_known: std::cell::Cell::new(Some(false)),
            array_cells_dirty: false,
            tracked: FxHashSet::default(),
            stale: FxHashSet::default(),
            write_watches: FxHashMap::default(),
            mirror_epoch: FxHashMap::default(),
            synced_epoch: FxHashMap::default(),
            journal: Vec::new(),
            boundary: None,
            list_text: [None, None],
            list_marks: Vec::new(),
            list_log: Vec::new(),
            list_log_epoch: 0,
            parsed: RefCell::default(),
            shadowed: FxHashSet::default(),
        }
    }
}

impl Clone for VarTable {
    fn clone(&self) -> Self {
        // rubash#4463 (A): a clone must NOT keep the source's
        // `instance_id`. The clone starts with identical content, but
        // from here on the two tables mutate independently, and
        // `trap_generation` is a per-table write counter: two clones
        // that each take one trap-family write land on the SAME
        // generation. If they also shared the id, their gate keys
        // `(instance_id, trap_generation, epoch)` would alias, and the
        // second clone's reconcile would be skipped against the first
        // clone's record — its trap changes never reaching the kernel.
        // A fresh id makes aliasing impossible; the clone's first poll
        // pays one full reconcile, and its unchanged polls after that
        // hit the gate exactly like the source's do.
        VarTable {
            line_stamps: self.line_stamps,
            values: self.values.clone(),
            attrs: self.attrs.clone(),
            instance_id: NEXT_TABLE_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            trap_generation: self.trap_generation,
            setopt_generation: self.setopt_generation,
            canonical_stdin: self.canonical_stdin,
            stdin_rewrites: self.stdin_rewrites,
            stdin_rebound: self.stdin_rebound,
            setopt_cache: self.setopt_cache.clone(),
            debug_trap_active_cache: self.debug_trap_active_cache.clone(),
            loop_trap_cache: self.loop_trap_cache.clone(),
            any_trap_action_cache: self.any_trap_action_cache.clone(),
            histtimeformat_known: self.histtimeformat_known.clone(),
            array_cells_dirty: self.array_cells_dirty,
            tracked: self.tracked.clone(),
            stale: self.stale.clone(),
            write_watches: self.write_watches.clone(),
            mirror_epoch: self.mirror_epoch.clone(),
            synced_epoch: self.synced_epoch.clone(),
            journal: self.journal.clone(),
            boundary: self.boundary,
            // A copy restores any outstanding snapshot by rebuilding it.
            list_text: self.list_text.clone(),
            list_marks: Vec::new(),
            list_log: Vec::new(),
            list_log_epoch: 0,
            // Derived data: a clone refills on its own first read.
            parsed: RefCell::default(),
            shadowed: self.shadowed.clone(),
        }
    }
}

impl From<HashMap<String, String>> for VarTable {
    fn from(values: HashMap<String, String>) -> Self {
        let mut table = VarTable {
            values: values.into_iter().collect(),
            histtimeformat_known: std::cell::Cell::new(None),
            ..VarTable::default()
        };
        table.import_attr_strings();
        table
    }
}

impl VarTable {
    /// Build from a plain value map, importing the ten attribute marker
    /// strings (the cross-process serialization) into the structured map.
    /// The strings stay in `values` — they are the transport encoding.
    pub(crate) fn from_values(values: HashMap<String, String>) -> Self {
        VarTable::from(values)
    }

    // ---- Boundary journal. Every change to `values` or `attrs` must go
    // through `journal_value` / `journal_attr` first. ----

    /// Open a boundary on this table and return the placeholder that stands
    /// for the parent's table in the saved state.
    pub(crate) fn open_boundary(&mut self) -> VarTable {
        self.journal.push(Layer {
            values: FxHashMap::default(),
            attrs: FxHashMap::default(),
            trap_generation: self.trap_generation,
            setopt_generation: self.setopt_generation,
            setopt_cache: self.setopt_cache.get(),
            debug_trap_active_cache: self.debug_trap_active_cache.get(),
            any_trap_action_cache: self.any_trap_action_cache.get(),
            histtimeformat_known: self.histtimeformat_known.get(),
            canonical_stdin: self.canonical_stdin,
            stdin_rewrites: self.stdin_rewrites,
            stdin_rebound: self.stdin_rebound,
            array_cells_dirty: self.array_cells_dirty,
            tracked: self.tracked.clone(),
            stale: self.stale.clone(),
            mirror_epoch: self.mirror_epoch.clone(),
            synced_epoch: self.synced_epoch.clone(),
            list_marks: self.list_marks.clone(),
            list_log_len: self.list_log.len(),
            list_log_epoch: self.list_log_epoch,
            #[cfg(debug_assertions)]
            shadow: (self.values.clone(), self.attrs.clone()),
        });
        VarTable {
            boundary: Some(self.journal.len() - 1),
            ..VarTable::default()
        }
    }

    /// The boundary a placeholder stands for; `None` for a real table.
    pub(crate) fn boundary_mark(&self) -> Option<usize> {
        self.boundary
    }

    /// The value `key` had when boundary `mark` opened.
    pub(crate) fn value_at(&self, mark: usize, key: &str) -> Option<&String> {
        match self
            .journal
            .iter()
            .skip(mark)
            .find_map(|layer| layer.values.get(key))
        {
            Some(prior) => prior.as_ref(),
            None => self.values.get(key),
        }
    }

    /// Put the table back to what it was when boundary `mark` opened, along
    /// with any inner boundary that was left without a restore.
    /// `changed(name, child, parent)` sees every value that differs.
    pub(crate) fn roll_back(
        &mut self,
        mark: usize,
        mut changed: impl FnMut(&str, Option<&str>, Option<&str>),
    ) {
        debug_assert!(self.journal.len() > mark, "boundary journal lost");
        // Rollback restores values directly, bypassing note_mirror_write.
        self.line_stamps = [None; 2];
        while self.journal.len() > mark {
            let Some(layer) = self.journal.pop() else {
                break;
            };
            for (name, prior) in layer.values {
                // A view parsed inside the boundary describes the child's text.
                self.parsed.get_mut().remove(&name);
                let child = self.values.get(&name);
                if child != prior.as_ref() {
                    changed(&name, child.map(String::as_str), prior.as_deref());
                }
                match prior {
                    Some(value) => {
                        self.values.insert(name, value);
                    }
                    None => {
                        self.values.remove(&name);
                    }
                }
            }
            for (name, prior) in layer.attrs {
                match prior {
                    Some(attrs) => {
                        self.attrs.insert(name, attrs);
                    }
                    None => {
                        self.attrs.remove(&name);
                    }
                }
            }
            #[cfg(debug_assertions)]
            {
                assert_eq!(self.values, layer.shadow.0, "journal missed a value");
                assert_eq!(self.attrs, layer.shadow.1, "journal missed an attribute");
            }
            // Snapshots opened inside the region die with it; older ones
            // keep their marks, and the writes logged since are dropped
            // because the attributes are back where they were.
            self.list_text = [None, None];
            if self.list_log_epoch == layer.list_log_epoch {
                self.list_marks = layer.list_marks;
                self.list_log.truncate(layer.list_log_len);
            } else {
                self.forget_list_marks();
            }
            // Generations only move forward. What a cache held at the
            // boundary describes the restored content again, so it is carried
            // over to the new generation instead of being recomputed.
            if self.trap_generation != layer.trap_generation {
                let generation = self.trap_generation.wrapping_add(1);
                self.trap_generation = generation;
                let carry = |cache: Option<(u64, bool)>| {
                    cache
                        .filter(|(at, _)| *at == layer.trap_generation)
                        .map(|(_, value)| (generation, value))
                };
                self.debug_trap_active_cache
                    .set(carry(layer.debug_trap_active_cache));
                self.any_trap_action_cache
                    .set(carry(layer.any_trap_action_cache));
            }
            if self.setopt_generation != layer.setopt_generation {
                let generation = self.setopt_generation.wrapping_add(1);
                self.setopt_generation = generation;
                self.setopt_cache.set(
                    layer
                        .setopt_cache
                        .filter(|(at, _)| *at == layer.setopt_generation)
                        .map(|(_, bitmap)| (generation, bitmap)),
                );
            }
            self.histtimeformat_known.set(layer.histtimeformat_known);
            self.canonical_stdin = layer.canonical_stdin;
            self.stdin_rewrites = layer.stdin_rewrites;
            self.stdin_rebound = layer.stdin_rebound;
            self.array_cells_dirty = layer.array_cells_dirty;
            self.tracked = layer.tracked;
            self.stale = layer.stale;
            // Epochs the region moved go past it; a cell that was in sync at
            // the boundary stays in sync.
            let mut mirror_epoch = layer.mirror_epoch;
            let mut synced_epoch = layer.synced_epoch;
            for (name, child) in &self.mirror_epoch {
                let saved = mirror_epoch.get(name).copied();
                if saved == Some(*child) {
                    continue;
                }
                let next = child.wrapping_add(1);
                if synced_epoch.get(name).copied() == saved {
                    synced_epoch.insert(name.clone(), next);
                }
                mirror_epoch.insert(name.clone(), next);
            }
            self.mirror_epoch = mirror_epoch;
            self.synced_epoch = synced_epoch;
        }
        // As a restored clone would: a fresh id forces one trap reconcile.
        self.instance_id = NEXT_TABLE_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Become `next` wholesale without losing the open boundaries: with any
    /// open, every name on either side is journaled first.
    pub(crate) fn replace_with(&mut self, mut next: VarTable) {
        if !self.journal.is_empty() {
            let names: Vec<String> = self
                .values
                .keys()
                .chain(next.values.keys())
                .cloned()
                .collect();
            for name in &names {
                self.journal_value(name);
            }
            let names: Vec<String> = self
                .attrs
                .keys()
                .chain(next.attrs.keys())
                .cloned()
                .collect();
            for name in &names {
                self.journal_attr(name);
            }
            next.trap_generation = self.trap_generation.wrapping_add(1);
            next.setopt_generation = self.setopt_generation.wrapping_add(1);
            next.setopt_cache.set(None);
            next.debug_trap_active_cache.set(None);
            next.any_trap_action_cache.set(None);
            next.journal = std::mem::take(&mut self.journal);
            next.list_log_epoch = self.list_log_epoch.wrapping_add(1);
        }
        *self = next;
    }

    /// Call before any change to `values[key]`.
    #[inline]
    fn journal_value(&mut self, key: &str) {
        if let Some(layer) = self.journal.last_mut() {
            if !layer.values.contains_key(key) {
                layer
                    .values
                    .insert(key.to_owned(), self.values.get(key).cloned());
            }
        }
    }

    /// Call before any change to `attrs[name]`.
    #[inline]
    fn journal_attr(&mut self, name: &str) {
        if !self.list_marks.is_empty() {
            self.list_log.push((name.to_owned(), self.attr_of(name)));
            if self.list_log.len() > LIST_LOG_LIMIT + 4 * self.attrs.len() {
                self.forget_list_marks();
            }
        }
        if let Some(layer) = self.journal.last_mut() {
            if !layer.attrs.contains_key(name) {
                layer
                    .attrs
                    .insert(name.to_owned(), self.attrs.get(name).copied());
            }
        }
    }

    fn forget_list_marks(&mut self) {
        self.list_marks.clear();
        self.list_log.clear();
        self.list_log_epoch = self.list_log_epoch.wrapping_add(1);
    }

    /// Call when the membership of a snapshot list may have changed.
    fn lists_changed(&mut self, old: VarAttrs, new: VarAttrs) {
        if old.exported != new.exported {
            self.list_text[0] = None;
        }
        if old.nameref != new.nameref {
            self.list_text[1] = None;
        }
    }

    /// `rendered_attr_list` for a list that will be handed back to
    /// `restore_attr_string`. The cost is one string copy while the list does
    /// not change, and restoring it costs one step per attribute write made
    /// in between, not one per listed name.
    pub(crate) fn snapshot_attr_list(&mut self, key: &str) -> Option<String> {
        let Some(list) = SNAPSHOT_LISTS.iter().position(|known| *known == key) else {
            return self.rendered_attr_list(key);
        };
        let text = match &self.list_text[list] {
            Some(text) => text.clone(),
            None => {
                let text: Option<std::rc::Rc<str>> = self.rendered_attr_list(key).map(Into::into);
                self.list_text[list] = Some(text.clone());
                text
            }
        };
        debug_assert_eq!(text.as_deref(), self.rendered_attr_list(key).as_deref());
        self.list_marks.push(ListMark {
            list,
            text: text.clone(),
            log_at: self.list_log.len(),
        });
        text.map(|text| text.to_string())
    }

    /// Put a snapshot list back by undoing the logged writes. False when no
    /// open snapshot carries this text.
    fn restore_marked_list(&mut self, key: &str, value: Option<&str>) -> bool {
        let Some(list) = SNAPSHOT_LISTS.iter().position(|known| *known == key) else {
            return false;
        };
        let Some(found) = self
            .list_marks
            .iter()
            .rposition(|mark| mark.list == list && mark.text.as_deref() == value)
        else {
            return false;
        };
        let mark = self.list_marks.remove(found);
        // Newest first, so the oldest write of a name decides.
        let mut earlier: FxHashMap<String, bool> = FxHashMap::default();
        for (name, prior) in self.list_log[mark.log_at..].iter().rev() {
            earlier.insert(name.clone(), prior.flag(key) == Some(true));
        }
        for (name, member) in earlier {
            if (self.attr_of(&name).flag(key) == Some(true)) != member {
                self.write_flag(key, &name, member);
            }
        }
        if self.list_marks.is_empty() {
            self.list_log.clear();
        }
        self.list_text[list] = Some(mark.text);
        debug_assert_eq!(self.rendered_attr_list(key).as_deref(), value);
        if self.values.get(key).map(String::as_str) != value {
            self.note_mirror_write(key);
            self.journal_value(key);
            match value {
                Some(value) => {
                    self.values.insert(key.to_string(), value.to_string());
                }
                None => {
                    self.values.remove(key);
                }
            }
        }
        true
    }

    // ---- P1a dirty choke-point: every mirror write observes here. ----

    /// Record a mirror write to `name`: when the name has a live typed
    /// cell, mark it stale and bump its mirror epoch. Untracked names are
    /// a no-op beyond this call (the global `array_cells_dirty` bit keeps
    /// its existing owners and semantics; P1b wires the sync helpers to
    /// the per-name protocol).
    pub(crate) fn note_mirror_write(&mut self, name: &str) {
        // Drop the parsed view first: it must go for untracked names too.
        let parsed = self.parsed.get_mut();
        if !parsed.is_empty() {
            parsed.remove(name);
        }
        if !self.shadowed.is_empty() {
            self.shadowed.remove(name);
        }
        // Callers get here before they change the value, so the first write
        // to a watched name can still save what it is about to replace.
        if !self.write_watches.is_empty() {
            if let Some(prior @ None) = self.write_watches.get_mut(name) {
                *prior = self.values.get(name).cloned();
            }
        }
        // rubash#3232: family generations bump FIRST, before the
        // tracked-name early return — trap/option keys are never
        // tracked, but their writes must still invalidate the reconcile
        // gate and the option bitmap. Every value write in the crate
        // funnels through this method (the choke-point methods below
        // and the internal list helpers), so the generations are a
        // complete write log for the two families.
        // rubash#3232 R1: the process-global ARMED_EPOCH moves for every
        // `__RUBASH_*` key except the per-command bookkeeping allowlist.
        // A compiled loop plan (executor::loop_plan) re-validates its
        // admission whenever the epoch differs from the one it was
        // admitted under, so an unlisted key costs a recompile, never a
        // wrong result.
        if crate::executor::loop_plan::key_moves_armed_epoch(name) {
            crate::executor::loop_plan::bump_armed_epoch();
        }
        if name.starts_with("__RUBASH_TRAP_") || name == "__RUBASH_INTERACTIVE" {
            self.trap_generation = self.trap_generation.wrapping_add(1);
        } else if name.starts_with("__RUBASH_SETOPT_") {
            self.setopt_generation = self.setopt_generation.wrapping_add(1);
        } else if name == CURRENT_LINE {
            self.line_stamps[LineStamp::Current as usize] = None;
        } else if name == START_LINE {
            self.line_stamps[LineStamp::Start as usize] = None;
        } else if name == "HISTTIMEFORMAT" {
            self.histtimeformat_known.set(None);
        } else if name == crate::executor::types::FUNCTION_STDIN {
            self.canonical_stdin = false;
        }
        if !self.tracked.contains(name) {
            return;
        }
        self.stale.insert(name.to_string());
        self.mirror_epoch
            .entry(name.to_string())
            .and_modify(|epoch| *epoch = epoch.wrapping_add(1))
            .or_insert(1);
    }

    /// Whether the FUNCTION_STDIN mirror is still in the canonical form
    /// `read` left it in (see the field docs).
    pub(crate) fn canonical_stdin(&self) -> bool {
        self.canonical_stdin
    }

    /// Record that `read` has just re-encoded the mirror's remainder.
    pub(crate) fn mark_stdin_canonical(&mut self) {
        self.canonical_stdin = true;
    }

    pub(crate) fn stdin_rewrites(&self) -> u64 {
        self.stdin_rewrites
    }

    pub(crate) fn stdin_rebound(&self) -> bool {
        self.stdin_rebound
    }

    pub(crate) fn set_stdin_rebound(&mut self, rebound: bool) {
        self.stdin_rebound = rebound;
    }

    /// Mirror `HashMap::insert` through the choke-point.
    pub(crate) fn insert(&mut self, key: String, value: String) -> Option<String> {
        self.note_mirror_write(&key);
        self.journal_value(&key);
        self.values.insert(key, value)
    }

    /// Mirror `HashMap::remove` through the choke-point. A mirror removal
    /// also invalidates the typed cell (the verifier skips absent mirrors,
    /// but the read gates must not trust a cell with no mirror behind it).
    pub(crate) fn remove(&mut self, key: &str) -> Option<String> {
        self.note_mirror_write(key);
        self.journal_value(key);
        self.values.remove(key)
    }

    /// Mirror `HashMap::get_mut` through the choke-point. Conservative:
    /// the returned reference can mutate without further observation, so
    /// the name is marked at call time (all current call sites mutate).
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut String> {
        self.note_mirror_write(key);
        self.journal_value(key);
        if key == crate::executor::types::FUNCTION_STDIN {
            self.stdin_rewrites += 1;
        }
        self.values.get_mut(key)
    }

    /// Mirror `HashMap::entry` through the choke-point. Conservative like
    /// `get_mut`: a tracked key is marked at call time, so any subsequent
    /// `or_insert`/`and_modify` mutation is already observed. Returns the
    /// plain `HashMap` entry so all existing combinators keep working.
    pub(crate) fn entry(
        &mut self,
        key: String,
    ) -> std::collections::hash_map::Entry<'_, String, String> {
        self.note_mirror_write(&key);
        self.journal_value(&key);
        self.values.entry(key)
    }

    /// Mirror `HashMap::retain` through the choke-point. The predicate
    /// receives `(&String, &mut String)` exactly as before and may mutate
    /// values in place, so every tracked name present before the call is
    /// marked afterwards (current call sites only touch `__RUBASH_*`
    /// housekeeping keys, which are never tracked, so this stays a no-op
    /// in practice).
    pub(crate) fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&String, &mut String) -> bool,
    {
        // rubash#3232: `retain` can drop or rewrite any key without a
        // per-key funnel call, so conservatively bump both family
        // generations. Current call sites are rare housekeeping paths
        // (init, alias/job cleanup), so the worst case is one extra
        // reconcile / bitmap rebuild per retain.
        self.line_stamps = [None; 2];
        self.trap_generation = self.trap_generation.wrapping_add(1);
        self.setopt_generation = self.setopt_generation.wrapping_add(1);
        // It can rewrite a watched name too: end every write watch.
        self.write_watches.clear();
        // `retain` can drop or rewrite any key: fail safe for the plan epoch.
        crate::executor::loop_plan::bump_armed_epoch();
        self.histtimeformat_known.set(None);
        self.canonical_stdin = false;
        // Inside a boundary, remember every entry the predicate changes.
        let mut f = f;
        let journal = &mut self.journal;
        let f = move |name: &String, value: &mut String| {
            let Some(layer) = journal.last_mut() else {
                return f(name, value);
            };
            let before = value.clone();
            let keep = f(name, value);
            if (!keep || *value != before) && !layer.values.contains_key(name) {
                layer.values.insert(name.clone(), Some(before));
            }
            keep
        };
        // The predicate may rewrite any value in place.
        self.parsed.get_mut().clear();
        if self.tracked.is_empty() {
            self.values.retain(f);
            return;
        }
        let maybe_touched: Vec<String> = self
            .tracked
            .iter()
            .filter(|name| self.values.contains_key(*name))
            .cloned()
            .collect();
        self.values.retain(f);
        for name in maybe_touched {
            self.note_mirror_write(&name);
        }
    }

    // ---- Parsed array views (see the `parsed` field). ----

    /// The indexed parse of `name`'s storage string, or `None` when the name
    /// has no value. Equals `indexed_array_entries` of the live value.
    pub(crate) fn indexed_view(&self, name: &str) -> Option<Arc<BTreeMap<usize, String>>> {
        if let Some(hit) = self
            .parsed
            .borrow()
            .get(name)
            .and_then(|view| view.indexed.clone())
        {
            return Some(hit);
        }
        let parsed = indexed_array_entries_cached(self.values.get(name)?);
        self.parsed
            .borrow_mut()
            .entry(name.to_string())
            .or_default()
            .indexed = Some(Arc::clone(&parsed));
        Some(parsed)
    }

    /// The associative parse of `name`'s storage string, or `None` when the
    /// name has no value.
    pub(crate) fn assoc_view(&self, name: &str) -> Option<AssocView> {
        if let Some(hit) = self
            .parsed
            .borrow()
            .get(name)
            .and_then(|view| view.assoc.clone())
        {
            return Some(hit);
        }
        let entries = assoc_entries_cached(self.values.get(name)?);
        let parsed: AssocView = Arc::new(entries.iter().cloned().collect());
        self.parsed
            .borrow_mut()
            .entry(name.to_string())
            .or_default()
            .assoc = Some(parsed.clone());
        Some(parsed)
    }

    /// Whether `name`'s storage string is known to be canonical.
    pub(crate) fn is_canonical_array(&self, name: &str) -> bool {
        self.parsed
            .borrow()
            .get(name)
            .is_some_and(|view| view.canonical)
    }

    /// Record that the caller proved `name`'s storage string canonical.
    pub(crate) fn mark_canonical_array(&mut self, name: &str) {
        self.parsed
            .get_mut()
            .entry(name.to_string())
            .or_default()
            .canonical = true;
        if let Some(view) = self.parsed.get_mut().get_mut(name) {
            view.sound = true;
        }
    }

    /// Whether `segment` may be appended to `name`'s storage string in place.
    /// A string that holds an element twice must not also hold a `\'`, which
    /// the storage quoter writes inside `$'...'`: a reader that takes that
    /// quote for the closing one (`declare` does) copes with a canonical
    /// string only. `replaced` says this append makes such a string.
    /// Nor may it hold a marker character (see `holds_carrier`).
    ///
    /// The string is searched once per whole-string write, so a run of
    /// element writes does not pay for the array's size each time.
    ///
    /// For writers that used to render the whole string; `name[i]=value` never
    /// did (see `must_fold_before`).
    pub(crate) fn admits_segment(&mut self, name: &str, segment: &str, replaced: bool) -> bool {
        let known = self.shadowed.contains(name);
        if segment.contains("\\'") {
            return !(replaced || known);
        }
        if replaced && !known {
            let splices = |value: &String| !value.contains("\\'") && !holds_carrier(value);
            if !self.get(name).is_some_and(splices) {
                return false;
            }
            self.shadowed.insert(name.to_string());
        }
        true
    }

    /// Whether `name`'s string must be rendered before `segment` goes behind
    /// it: it holds an element twice and `segment` would bring the first `\'`.
    /// `name[i]=value` keeps such a value last rather than asking
    /// `admits_segment`, whose full render would move it in front of others.
    pub(crate) fn must_fold_before(&self, name: &str, segment: &str) -> bool {
        self.shadowed.contains(name) && segment.contains("\\'")
    }

    /// `get_mut` for text appended for elements the array does not have yet,
    /// when there is no parsed map to patch and nothing is shadowed: keeps the
    /// canonical mark by the rules of `edit_element`. `edit` returns where the
    /// new text starts, or `None` with the string untouched.
    pub(crate) fn append_tail(
        &mut self,
        name: &str,
        edit: impl FnOnce(&mut String) -> Option<usize>,
    ) -> Option<()> {
        if self.shadowed.contains(name) {
            return None;
        }
        let parsed = self.parsed.get_mut();
        if parsed
            .get(name)
            .is_some_and(|view| view.indexed.is_some() || view.assoc.is_some())
        {
            return None;
        }
        let taken = parsed.remove_entry(name);
        let value = self.get_mut(name)?;
        let start = edit(value)?;
        if let Some((key, mut view)) = taken.filter(|(_, view)| view.sound) {
            if unstable_text(&value[start..]) {
                view.canonical = false;
                view.sound = false;
            }
            self.parsed.get_mut().insert(key, view);
        }
        Some(())
    }

    /// `get_mut` for an edit that changes exactly one element: the parsed view
    /// is patched to match instead of being dropped, so the next read parses
    /// nothing. `edit` must leave the string untouched when it returns false.
    pub(crate) fn edit_element(
        &mut self,
        name: &str,
        change: ElementEdit<'_>,
        edit: impl FnOnce(&mut String) -> bool,
    ) -> bool {
        let taken = self.parsed.get_mut().remove(name);
        // `get_mut` forgets the mark like any write; this edit keeps it.
        let shadowed = self.shadowed.take(name);
        let Some(value) = self.get_mut(name) else {
            return false;
        };
        // Read before the edit, and only when there is a parse to keep.
        let sound = taken.as_ref().is_some_and(|view| {
            view.sound || ((view.indexed.is_some() || view.assoc.is_some()) && sound_storage(value))
        });
        let done = edit(value);
        if let Some(name) = shadowed {
            self.shadowed.insert(name);
        }
        let Some(mut view) = taken else {
            return done;
        };
        if done
            && !sound
            && matches!(
                change,
                ElementEdit::SetIndexed { .. } | ElementEdit::SetAssoc { .. }
            )
        {
            return done;
        }
        view.sound = sound;
        if done {
            match change {
                ElementEdit::SetIndexed { segment, replaced } => {
                    view.assoc = None;
                    view.canonical &= !replaced && !unstable_segment(segment);
                    view.sound &= !unstable_segment(segment);
                    if let Some(entries) = &mut view.indexed {
                        // The first patch copies a map still shared with the
                        // parse memo; later ones are in place.
                        let entries = Arc::make_mut(entries);
                        for (index, value) in indexed_array_segment(segment) {
                            view.canonical &= entries.insert(index, value).is_none();
                        }
                    }
                }
                ElementEdit::SetAssoc { segment, replaced } => {
                    view.indexed = None;
                    view.canonical &= !replaced && !unstable_segment(segment);
                    view.sound &= !unstable_segment(segment);
                    if let Some(entries) = &mut view.assoc {
                        let entries = Arc::make_mut(entries);
                        for (key, value) in assoc_entries_uncached(segment) {
                            view.canonical &= entries.insert(key, value).is_none();
                        }
                    }
                }
                ElementEdit::RemoveIndexed(index) => {
                    view.assoc = None;
                    if let Some(entries) = &mut view.indexed {
                        Arc::make_mut(entries).remove(&index);
                    }
                }
                ElementEdit::RemoveAssoc(key) => {
                    view.indexed = None;
                    if let Some(entries) = &mut view.assoc {
                        Arc::make_mut(entries).remove(key);
                    }
                }
            }
        }
        self.parsed.get_mut().insert(name.to_string(), view);
        done
    }

    /// Start watching the value of `name`. Nothing is copied unless a write
    /// comes: the first one saves the value it replaces.
    pub(crate) fn watch_writes(&mut self, name: &str) {
        if self.values.contains_key(name) {
            self.write_watches.insert(name.to_string(), None);
        } else {
            self.write_watches.remove(name);
        }
    }

    /// Stop watching `name`; true when its value is provably what it was at
    /// `watch_writes`: never written, or written back to the same bytes.
    /// False, which proves nothing, when the watch is gone: the name had no
    /// value, a nested watch on it ended first, or the table was rebuilt.
    pub(crate) fn end_write_watch(&mut self, name: &str) -> bool {
        match self.write_watches.remove(name) {
            Some(None) => true,
            Some(prior) => self.values.get(name) == prior.as_ref(),
            None => false,
        }
    }

    // ---- Per-name freshness protocol (read gates consume this in P1c). ----

    /// Register a live typed cell for `name`. Starts fresh at the current
    /// mirror epoch (a just-created cell agrees with the mirror by
    /// construction; the writer synced it).
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn track_cell(&mut self, name: &str) {
        self.tracked.insert(name.to_string());
        self.stale.remove(name);
        let mirror = self.mirror_epoch.get(name).copied().unwrap_or(0);
        self.synced_epoch.insert(name.to_string(), mirror);
    }

    /// Drop all per-name state for `name` (typed cell destroyed).
    #[cfg(test)]
    pub(crate) fn untrack_cell(&mut self, name: &str) {
        self.tracked.remove(name);
        self.stale.remove(name);
        self.mirror_epoch.remove(name);
        self.synced_epoch.remove(name);
    }

    /// Record that the typed cell was (re)synced with the mirror: clears
    /// the stale mark and pins the synced epoch to the current mirror
    /// epoch. No-op for untracked names.
    #[cfg(test)]
    pub(crate) fn mark_cell_synced(&mut self, name: &str) {
        if !self.tracked.contains(name) {
            return;
        }
        self.stale.remove(name);
        let mirror = self.mirror_epoch.get(name).copied().unwrap_or(0);
        self.synced_epoch.insert(name.to_string(), mirror);
    }

    /// Whether the typed cell for `name` may be trusted: tracked, not
    /// stale, and epochs equal. Untracked names report stale (`false`) so
    /// read gates fall through to the mirror path.
    pub(crate) fn cell_is_fresh(&self, name: &str) -> bool {
        if !self.tracked.contains(name) || self.stale.contains(name) {
            return false;
        }
        self.mirror_epoch.get(name).copied().unwrap_or(0)
            == self.synced_epoch.get(name).copied().unwrap_or(0)
    }

    /// The tracked names a choked mirror write has marked since their
    /// last proof — one half of the boundary verifier's candidate set
    /// (rubash#1956; the other half is the store's cell registry).
    #[cfg(debug_assertions)]
    pub(crate) fn stale_names(&self) -> &FxHashSet<String> {
        &self.stale
    }

    /// The current mirror epoch of a tracked name, or `None` when
    /// the name is untracked. This is the freshness coordinate the
    /// debugger's stop-and-diff watch compares across stops
    /// (debugger design section 5.4): equal epochs prove the value
    /// did not move, without comparing rendered text. An untracked
    /// name reports `None`, so the watch falls back to comparing
    /// rendered values.
    pub(crate) fn mirror_epoch_of(&self, name: &str) -> Option<u64> {
        if !self.tracked.contains(name) {
            return None;
        }
        Some(self.mirror_epoch.get(name).copied().unwrap_or(0))
    }

    fn import_attr_strings(&mut self) {
        for key in ATTR_KEYS {
            for name in self.string_marked_names(key) {
                let attrs = self.attrs.entry(name).or_default();
                if let Some(flag) = attrs.flag_mut(key) {
                    *flag = true;
                }
            }
        }
        self.attrs.retain(|_, attrs| !attrs.is_empty());
    }

    /// The value map itself (the `Deref` target, named for call sites
    /// that need an explicit map reference, e.g. returning it).
    pub(crate) fn values_map(&self) -> &FxHashMap<String, String> {
        &self.values
    }

    /// This logical table's identity (rubash#3232; see the field docs).
    /// Read on every platform: the arithmetic write batch checks that it
    /// still belongs to this table (`executor::arrays::arith_writes`).
    pub(crate) fn instance_id(&self) -> u64 {
        self.instance_id
    }

    /// Current `__RUBASH_TRAP_*` family generation (rubash#3232).
    /// Unix-only: the sole non-test consumer is the `#[cfg(unix)]`
    /// trap-reconcile gate in `crate::signals::dispositions`.
    #[cfg(unix)]
    pub(crate) fn trap_generation(&self) -> u64 {
        self.trap_generation
    }

    /// The `set -o` option state for `name`, served from the cached
    /// bitmap whenever the SETOPT generation is unchanged (rubash#3232
    /// plan item 4). Names outside the bitmap universe (not a
    /// `SHELL_OPTIONS` entry and not `restricted`) fall through to the
    /// plain map probe, preserving its exact semantics (including a
    /// user-forged `__RUBASH_SETOPT_<unknown>` key reading as set).
    pub(crate) fn shell_option_enabled(&self, name: &str) -> bool {
        let Some(bit) = crate::builtins::set::shell_option_bit(name) else {
            return crate::builtins::set::shell_option_enabled(&self.values, name);
        };
        self.shell_option_bitmap() & (1u64 << bit) != 0
    }

    /// Whether any option in `mask` (`builtins::set::shell_option_mask`) is on.
    pub(crate) fn any_shell_option(&self, mask: u64) -> bool {
        self.shell_option_bitmap() & mask != 0
    }

    /// The whole `set -o` option state as one bitmap (bit layout:
    /// `crate::builtins::set::shell_option_bit`), rebuilt only when the
    /// SETOPT generation moved since the last read. Readers that need
    /// several options at once (`$-`, `$SHELLOPTS`) take this once
    /// instead of probing per name.
    pub(crate) fn shell_option_bitmap(&self) -> u64 {
        let generation = self.setopt_generation;
        match self.setopt_cache.get() {
            Some((cached_generation, bitmap)) if cached_generation == generation => bitmap,
            _ => {
                let bitmap = crate::builtins::set::shell_option_bitmap(&self.values);
                self.setopt_cache.set(Some((generation, bitmap)));
                bitmap
            }
        }
    }

    /// Each table owns its cache. Clones start with identical contents
    /// and independently invalidate on trap mutations and retain.
    pub(crate) fn has_loop_blocking_trap(&self) -> bool {
        use crate::builtins::trap::{TRAP_ORIG_IGNORES, TRAP_PREFIX, TRAP_RESET};
        if let Some((generation, active)) = self.loop_trap_cache.get() {
            if generation == self.trap_generation {
                return active;
            }
        }
        // EXIT runs only at shell termination, outside the planned body.
        let active = self.iter().any(|(key, action)| {
            key.starts_with(TRAP_PREFIX)
                && key.as_str() != TRAP_RESET
                && key.as_str() != TRAP_ORIG_IGNORES
                && key.as_str() != "__RUBASH_TRAP_EXIT"
                && !action.is_empty()
        });
        self.loop_trap_cache
            .set(Some((self.trap_generation, active)));
        active
    }

    /// Cached DEBUG trap active predicate keyed on `trap_generation`.
    pub(crate) fn debug_trap_active(&self) -> bool {
        let generation = self.trap_generation;
        match self.debug_trap_active_cache.get() {
            Some((cached_generation, active)) if cached_generation == generation => active,
            _ => {
                let active = crate::builtins::trap::has_active_trap_action(
                    &self.values,
                    "DEBUG",
                    "__RUBASH_TRAP_DEBUG",
                );
                self.debug_trap_active_cache.set(Some((generation, active)));
                active
            }
        }
    }

    /// Whether any trap has a non-empty action (`trap '' SIG` installs no
    /// shell code). Finding out walks the whole table, so the answer is kept
    /// until a trap-family write bumps `trap_generation`.
    pub(crate) fn any_trap_action(&self) -> bool {
        use crate::builtins::trap::{TRAP_ORIG_IGNORES, TRAP_PREFIX, TRAP_RESET};
        let generation = self.trap_generation;
        match self.any_trap_action_cache.get() {
            Some((cached, any)) if cached == generation => any,
            _ => {
                let any = self.values.iter().any(|(key, action)| {
                    key.starts_with(TRAP_PREFIX)
                        && key.as_str() != TRAP_RESET
                        && key.as_str() != TRAP_ORIG_IGNORES
                        && !action.is_empty()
                });
                self.any_trap_action_cache.set(Some((generation, any)));
                any
            }
        }
    }

    /// Cached presence check for `HISTTIMEFORMAT`, invalidated on any
    /// write to `HISTTIMEFORMAT` or `retain`.
    pub(crate) fn has_histtimeformat(&self) -> bool {
        if let Some(present) = self.histtimeformat_known.get() {
            return present;
        }
        let present = self.values.contains_key("HISTTIMEFORMAT");
        self.histtimeformat_known.set(Some(present));
        present
    }

    /// The full attribute set of one variable (GNU: the SHELL_VAR's flag
    /// word). Absent name = no attributes.
    pub(crate) fn attr_of(&self, name: &str) -> VarAttrs {
        self.attrs.get(name).copied().unwrap_or_default()
    }

    /// Every name holding at least one attribute, valued or not, in no
    /// particular order.
    pub(crate) fn attr_entries(&self) -> impl Iterator<Item = (&String, &VarAttrs)> {
        self.attrs.iter()
    }

    /// Mark typed indexed-array cells potentially stale: a mirror write
    /// happened outside the executor's syncing paths (declare-family
    /// builtins write through VarTable and cannot reach the structured
    /// store). Readers check the flag before trusting a typed cell;
    /// executor sync points clear it again.
    pub(crate) fn mark_array_cells_dirty(&mut self) {
        self.array_cells_dirty = true;
    }

    /// Whether an unsynced mirror write happened since the last executor
    /// sync. Read-only; only `clear_array_cells_dirty` resets it.
    pub(crate) fn array_cells_dirty(&self) -> bool {
        self.array_cells_dirty
    }

    /// Clear the dirty bit: the caller just re-synced every typed cell
    /// with the mirror (or dropped the stale ones).
    pub(crate) fn clear_array_cells_dirty(&mut self) {
        self.array_cells_dirty = false;
    }

    /// Membership query for any marker key. The ten attribute keys read
    /// the structured map (one lookup); other keys scan their list.
    /// The key is classified FIRST (a flag test on a default VarAttrs,
    /// no map access): a non-attribute key used to pay a full attr_of
    /// hash lookup plus the ten-way key match only to fall through to
    /// the string scan anyway (rubash#4324 C2: the dispatch baseline
    /// pays ~5 such fall-through probes per command).
    pub(crate) fn is_marked(&self, key: &str, name: &str) -> bool {
        if VarAttrs::default().flag(key).is_none() {
            return self.string_is_marked(key, name);
        }
        self.attr_of(name).flag(key).unwrap_or(false)
    }

    /// Append `name` to a marker list. For the ten attribute keys the
    /// structured map is authoritative AND the whole store: no serialized
    /// string is maintained (GNU keeps them as flag words on the SHELL_VAR;
    /// serializing per mark cost O(n) and dominated export/unset loops).
    /// Readers use `marked_names` (rendered on demand from the flags) or
    /// `is_marked`, never the raw string.
    pub(crate) fn mark_name(&mut self, key: &str, name: &str) {
        let current = self.attr_of(name);
        if let Some(flag) = current.flag(key) {
            if !flag {
                self.write_flag(key, name, true);
            }
            return;
        }
        self.string_append(key, name);
    }

    /// Bulk clear for `unset` (#916): one HashMap removal drops all SHELL_VAR
    /// attribute bits instead of ten attr_of + write_flag round-trips. The
    /// ASSOC_128 bucket-count list is non-attribute bookkeeping and is
    /// dropped through its string path; TRACE goes with the rest (the
    /// variable is gone, GNU keeps no trace without a variable).
    pub(crate) fn remove_unset_marks(&mut self, name: &str) {
        self.journal_attr(name);
        if let Some(old) = self.attrs.remove(name) {
            self.lists_changed(old, VarAttrs::default());
            crate::executor::loop_plan::bump_armed_epoch();
        }
        self.string_remove(crate::executor::types::ASSOC_128_VARS, name);
    }

    /// Remove `name` from a marker list (same contract as `mark_name`:
    /// attribute keys touch only the structured map).
    pub(crate) fn unmark_name(&mut self, key: &str, name: &str) {
        let current = self.attr_of(name);
        if let Some(flag) = current.flag(key) {
            if flag {
                self.write_flag(key, name, false);
            }
            return;
        }
        self.string_remove(key, name);
    }

    /// Replace the whole attribute set of one variable (frame restore,
    /// `declare -g` save/restore). Structured flags are the store; the
    /// serialized string is not maintained (see `mark_name`). An
    /// identical set is a no-op bit compare.
    pub(crate) fn set_attrs(&mut self, name: &str, new: VarAttrs) {
        self.journal_attr(name);
        let old = self.attr_of(name);
        if new == old {
            return;
        }
        crate::executor::loop_plan::bump_armed_epoch();
        self.lists_changed(old, new);
        if new.is_empty() {
            self.attrs.remove(name);
        } else {
            self.attrs.insert(name.to_string(), new);
        }
    }

    /// Rewrite one attribute list wholesale (startup import, fresh-shell
    /// rebuild): `names` becomes both the serialized string and the
    /// structured bits.
    pub(crate) fn replace_attr_list<I, S>(&mut self, key: &str, names: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let names: Vec<String> = names
            .into_iter()
            .map(|name| name.as_ref().to_string())
            .filter(|name| !name.is_empty())
            .collect();
        self.note_mirror_write(key);
        self.journal_value(key);
        if names.is_empty() {
            self.values.remove(key);
        } else {
            self.values
                .insert(key.to_string(), names.join(DATA_DOLLAR_STR));
        }
        self.list_text = [None, None];
        if VarAttrs::default().flag(key).is_some() {
            // Ten-key family: rebuild the structured bits. Clear the bit
            // for every name not in the new list, set it for every name
            // that is.
            let members: std::collections::HashSet<&str> =
                names.iter().map(String::as_str).collect();
            let flagged: Vec<String> = self
                .attrs
                .iter()
                .filter(|(_, attrs)| attrs.flag(key) == Some(true))
                .map(|(name, _)| name.clone())
                .collect();
            for name in flagged {
                if !members.contains(name.as_str()) {
                    self.journal_attr(&name);
                    if let Some(flag) = self.attrs.get_mut(&name).and_then(|a| a.flag_mut(key)) {
                        *flag = false;
                    }
                }
            }
            for name in &members {
                self.journal_attr(name);
                let attrs = self.attrs.entry(name.to_string()).or_default();
                if let Some(flag) = attrs.flag_mut(key) {
                    *flag = true;
                }
            }
            self.attrs.retain(|_, attrs| !attrs.is_empty());
        }
    }

    /// Full marker-list enumeration (list-shaped consumers: child-env
    /// export lists, `declare -p` renderers). Attribute keys render on
    /// demand from the structured flags (sorted for determinism);
    /// non-attribute keys read their maintained string.
    pub(crate) fn marked_names(&self, key: &str) -> Vec<String> {
        if VarAttrs::default().flag(key).is_some() {
            return self.render_attr_names(key);
        }
        self.string_marked_names(key)
    }

    /// Render one attribute list from the structured flags. The ten
    /// attribute keys never consult the serialized string here: writers
    /// stopped maintaining it (see `mark_name`), so a parse would be
    /// stale. Sorted: `export -p` sorts anyway and every other consumer
    /// is order-insensitive.
    fn render_attr_names(&self, key: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .attrs
            .iter()
            .filter(|(_, attrs)| attrs.flag(key) == Some(true))
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        names
    }

    /// Serialized form of one attribute list, for snapshots that persist
    /// the string (tempenv save/restore). Rendered from the structured
    /// flags so a write-behind list still round-trips; None when empty,
    /// matching the "emptied list drops the key" storage rule.
    pub(crate) fn rendered_attr_list(&self, key: &str) -> Option<String> {
        let names = self.marked_names(key);
        if names.is_empty() {
            return None;
        }
        Some(names.join(crate::executor::markers::DATA_DOLLAR_STR))
    }

    /// Restore a whole serialized marker list from a snapshot (tempenv
    /// save/restore of the `__RUBASH_*_VARS` entries). Rebuilds the
    /// structured bits for the ten attribute keys so a restored list and
    /// the flags map cannot diverge; `None` means the key was absent.
    pub(crate) fn restore_attr_string(&mut self, key: &str, value: Option<String>) {
        if self.restore_marked_list(key, value.as_deref()) {
            return;
        }
        self.list_text = [None, None];
        let Some(value) = value else {
            self.note_mirror_write(key);
            self.journal_value(key);
            self.values.remove(key);
            if VarAttrs::default().flag(key).is_some() {
                let flagged: Vec<String> = self
                    .attrs
                    .iter()
                    .filter(|(_, attrs)| attrs.flag(key) == Some(true))
                    .map(|(name, _)| name.clone())
                    .collect();
                for name in flagged {
                    self.journal_attr(&name);
                    if let Some(flag) = self.attrs.get_mut(&name).and_then(|a| a.flag_mut(key)) {
                        *flag = false;
                    }
                }
                self.attrs.retain(|_, attrs| !attrs.is_empty());
            }
            return;
        };
        let names: Vec<String> = value
            .split(DATA_DOLLAR)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        self.replace_attr_list(key, names);
    }

    fn write_flag(&mut self, key: &str, name: &str, value: bool) {
        crate::executor::loop_plan::bump_armed_epoch();
        self.journal_attr(name);
        let mut attrs = self.attr_of(name);
        let old = attrs;
        if let Some(flag) = attrs.flag_mut(key) {
            *flag = value;
        }
        self.lists_changed(old, attrs);
        if attrs.is_empty() {
            self.attrs.remove(name);
        } else {
            self.attrs.insert(name.to_string(), attrs);
        }
    }

    fn string_is_marked(&self, key: &str, name: &str) -> bool {
        self.values
            .get(key)
            .is_some_and(|value| value.split(DATA_DOLLAR).any(|marked| marked == name))
    }

    fn string_marked_names(&self, key: &str) -> Vec<String> {
        self.values
            .get(key)
            .map(|value| {
                value
                    .split(DATA_DOLLAR)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn string_append(&mut self, key: &str, name: &str) {
        // Membership pre-check: appending an already-present name must
        // leave the string byte-identical (perf11's no-op fast path,
        // kept for the non-attribute keys that still route here).
        // Function definitions use the non-attribute list of unstreamed
        // bodies. Re-splitting it into owned strings and joining on every
        // append copied the entire prefix of a library for each definition.
        // An imported list can contain empty fields: the old join stripped
        // those on a real insertion, but never on a membership hit.
        let mut normalize = false;
        if let Some(value) = self.values.get(key) {
            for member in value.split(DATA_DOLLAR) {
                if member == name {
                    return;
                }
                normalize |= member.is_empty();
            }
        }
        self.note_mirror_write(key);
        self.journal_value(key);
        if normalize {
            let mut names = self.string_marked_names(key);
            names.push(name.to_owned());
            self.values
                .insert(key.to_owned(), names.join(DATA_DOLLAR_STR));
        } else if let Some(value) = self.values.get_mut(key) {
            value.push_str(DATA_DOLLAR_STR);
            value.push_str(name);
        } else {
            self.values.insert(key.to_owned(), name.to_owned());
        }
    }

    fn string_remove(&mut self, key: &str, name: &str) {
        if !self.string_is_marked(key, name) {
            return;
        }
        let names: Vec<String> = self
            .string_marked_names(key)
            .into_iter()
            .filter(|current| current != name)
            .collect();
        // An emptied list drops the key (unset.rs's whole-family unbind
        // removes the entry; no consumer distinguishes "" from absent).
        self.note_mirror_write(key);
        self.journal_value(key);
        if names.is_empty() {
            self.values.remove(key);
        } else {
            self.values
                .insert(key.to_string(), names.join(DATA_DOLLAR_STR));
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod per_command_cache_equiv_tests;
