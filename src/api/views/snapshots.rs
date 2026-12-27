//! Owned state snapshots and option metadata types for the Session API.

/// The ten declare-family attributes of a variable, as the API
/// reports them. Mirrors the attribute word GNU keeps on the
/// SHELL_VAR (variables.c) and the typed store + mark sets rubash
/// maintains; capture merges those sources (see
/// `executor::state_views`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VariableAttrs {
    pub exported: bool,
    pub readonly: bool,
    pub integer: bool,
    pub nameref: bool,
    pub trace: bool,
    pub uppercase: bool,
    pub lowercase: bool,
    pub capcase: bool,
    pub array: bool,
    pub assoc: bool,
}

impl VariableAttrs {
    /// No attribute set (a plain scalar binding).
    pub fn is_empty(&self) -> bool {
        *self == VariableAttrs::default()
    }
}

/// A variable's value in typed-cell form (§5.3: array access goes
/// through the typed-cell view so hosts never touch the mirror
/// encoding). Indexed entries carry their real indices — a sparse
/// array snapshots sparse, never renumbered (debugger design §7.3).
/// Associative entries are sorted by key for snapshot determinism;
/// the shell's own hash order remains a presentation detail of the
/// mirror format functions, not of this view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariableValue {
    /// Declared but unset: distinct from unset-entirely (no snapshot
    /// is produced for an unbound name) and from empty.
    Unset,
    Scalar(String),
    Indexed(Vec<(i64, String)>),
    Associative(Vec<(String, String)>),
}

impl VariableValue {
    /// The scalar text, when the value is a scalar.
    pub fn as_scalar(&self) -> Option<&str> {
        match self {
            VariableValue::Scalar(text) => Some(text),
            _ => None,
        }
    }

    /// Element count for array values; None for scalar/unset.
    pub fn element_count(&self) -> Option<usize> {
        match self {
            VariableValue::Indexed(entries) => Some(entries.len()),
            VariableValue::Associative(entries) => Some(entries.len()),
            _ => None,
        }
    }
}

/// One variable, captured as the debuggee itself resolves it
/// (debugger design §7.2): innermost `local` scope outward to the
/// globals, through the engine's own stores — never a raw map index
/// under a different resolution rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableSnapshot {
    pub name: String,
    pub value: VariableValue,
    pub attrs: VariableAttrs,
    /// True when the binding is a dynamic parameter (RANDOM,
    /// PIPESTATUS, the stack arrays, …): its value is materialized
    /// by a getter at read time, so the snapshot is one read of a
    /// moving value — for RANDOM/SRANDOM-family names a second read
    /// would draw again, exactly as `$RANDOM` does.
    pub dynamic: bool,
    /// The local scope this binding was found in, counted outward
    /// from the innermost live scope (0 = innermost); None for a
    /// global binding.
    pub scope_depth: Option<usize>,
    /// The `declare -p NAME` line for this binding, rendered at
    /// capture time by the shared declaration printer; None when no
    /// printer form exists (a dynamic name whose declaration view
    /// does not render, e.g. FUNCNAME outside the named-lookup seed).
    pub declaration: Option<String>,
}

/// One call frame, zipped from the engine's dynamic stack views
/// (debugger design §7.1): `function`/`source` are FUNCNAME[i] /
/// BASH_SOURCE[i], and `line` is the line in `source` this frame is
/// currently executing — for frame 0 the live line stamp, for frame
/// i > 0 the BASH_LINENO[i-1] call line. That is exactly the triple
/// `caller i-1` prints for this frame, which is what keeps `where`
/// and `caller` from ever disagreeing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameSnapshot {
    pub function: String,
    pub source: String,
    pub line: String,
    /// The frame's positional parameters, in call order, from the
    /// BASH_ARGC/BASH_ARGV views. Empty when the arg arrays have not
    /// materialized (GNU pushes call frames only in debugging mode —
    /// execute_cmd.c push_args — so this is a state fact, not a
    /// snapshot gap).
    pub args: Vec<String>,
}

/// Which option family an [`OptionState`] belongs to: `set -o`
/// shell options or `shopt` options (§5.3's OptionView covers both,
/// with validity checked and reported).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionFamily {
    Shell,
    Shopt,
}

/// One option's current state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionState {
    pub name: String,
    pub family: OptionFamily,
    pub enabled: bool,
}

/// The dynamic state a stop inspection reports alongside frames and
/// variables (debugger design §7.3): PIPESTATUS is a first-class
/// inspection target, and `$?` / `$BASH_COMMAND` render through the
/// same dynamic views the expander uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicStateSnapshot {
    /// `$?` at capture time.
    pub last_status: i32,
    /// The live PIPESTATUS cell's entries, with real (possibly
    /// sparse) indices; empty unless the cell is a live array.
    pub pipestatus: Vec<(i64, i32)>,
    /// `$BASH_COMMAND` — at a stop, the about-to-run command (the
    /// §4.2 ordering sets it before the consult).
    pub bash_command: Option<String>,
    /// The live line stamp (`$LINENO`'s source) at capture time.
    pub current_line: Option<u32>,
}

/// Everything a frontend renders at a stop: frames, the visible
/// variables, and the dynamic state — one capture, one moment, from
/// the engine's own views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionSnapshot {
    pub frames: Vec<FrameSnapshot>,
    pub variables: Vec<VariableSnapshot>,
    pub dynamic: DynamicStateSnapshot,
}

impl InspectionSnapshot {
    /// One variable by name, as captured.
    pub fn variable(&self, name: &str) -> Option<&VariableSnapshot> {
        self.variables.iter().find(|var| var.name == name)
    }
}
