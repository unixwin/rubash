//! State views: the §5.3 layer of the Session API, plus the owned
//! snapshots the debugger's inspection surface renders (WP-6).
//!
//! Two shapes share this file, deliberately:
//!
//! - **Live views** ([`StateViews`] and the views it hands out) borrow
//!   the executor and operate on live state: this is the surface a
//!   host drives between runs — the designed form of the calls the
//!   API ledger's census found niubash making most (`get_env` ×84,
//!   `set_env` ×49, option setters, `last_exit_code` ×11). Every
//!   operation delegates to the engine's existing machinery; the view
//!   introduces no second write path (§7.6's rule for the debugger
//!   applies to hosts too: a state write goes through the machinery
//!   every other write uses).
//! - **Snapshots** ([`VariableSnapshot`], [`FrameSnapshot`],
//!   [`InspectionSnapshot`]) are owned data captured at a moment —
//!   at a debug stop, the consult fills the session's inspection
//!   slot from these types — and rendered by the debugger's WP-6
//!   rendering (`crate::debugger::inspect`). A snapshot's
//!   `declaration` text is rendered at capture time by the one
//!   declaration printer (`builtins::declare`), so snapshot text and
//!   `declare -p` output are the same bytes by construction.

use std::path::{Path, PathBuf};

use crate::executor::Executor;

#[path = "views/snapshots.rs"]
mod snapshots;
pub use snapshots::{
    DynamicStateSnapshot, FrameSnapshot, InspectionSnapshot, OptionFamily, OptionState,
    VariableAttrs, VariableSnapshot, VariableValue,
};

/// The §5.3 state views over one executor. Constructed per use from
/// [`Executor::state_views`]; the borrow is the session's
/// single-thread contract made literal (API design §11 Q5).
pub struct StateViews<'a> {
    executor: &'a mut Executor,
}

impl<'a> StateViews<'a> {
    /// The variables view.
    pub fn variables(&mut self) -> VariablesView<'_> {
        VariablesView {
            executor: self.executor,
        }
    }

    /// The options view.
    pub fn options(&mut self) -> OptionsView<'_> {
        OptionsView {
            executor: self.executor,
        }
    }

    /// `$?`, named plainly (§5.3: the ×11 call in the census).
    pub fn last_status(&self) -> i32 {
        self.executor.last_exit_code()
    }

    /// Set `$?` (the host-side counterpart niubash uses today as
    /// `set_last_exit_code`).
    pub fn set_last_status(&mut self, status: i32) {
        self.executor.set_last_exit_code(status);
    }

    /// The session's current working directory (G-02: a session
    /// field, never the process cwd).
    pub fn cwd(&self) -> &Path {
        self.executor.session_cwd()
    }

    /// Move the session's working directory through the `cd`
    /// machinery itself (bindpwd semantics: PWD/OLDPWD and the cwd
    /// field move together, or not at all). False when the move
    /// failed, with the session left where it was.
    pub fn set_cwd(&mut self, path: &Path) -> bool {
        self.executor.view_set_cwd(path)
    }

    /// The session's positional parameters (`$@` as a list).
    pub fn positional(&self) -> Vec<String> {
        self.executor.positional_params()
    }

    /// Replace the positional parameters. Hosts pass RAW data:
    /// the engine entry-encodes each value into the storage domain
    /// at this boundary (rubash#3105), so callers must not
    /// pre-encode. (The shell's own `set --` path hands the shared
    /// setter cooked words and does not pass through here.)
    pub fn set_positional(&mut self, args: Vec<String>) {
        self.executor.set_positional_params(
            args.iter()
                .map(|value| crate::executor::substitution_metadata::entry_encode_value_text(value))
                .collect(),
        );
    }

    /// Alias snapshot: (name, value) pairs, sorted by name.
    pub fn aliases(&self) -> Vec<(String, String)> {
        let mut aliases: Vec<(String, String)> =
            self.executor.aliases_snapshot().into_iter().collect();
        aliases.sort();
        aliases
    }

    /// Define or replace an alias, through the same store the
    /// `alias` builtin writes (BASH_ALIASES re-syncs from it).
    pub fn define_alias(&mut self, name: &str, value: &str) {
        self.executor.view_define_alias(name, value);
    }

    /// Remove an alias; false when it did not exist.
    pub fn undefine_alias(&mut self, name: &str) -> bool {
        self.executor.view_undefine_alias(name)
    }

    /// Function names currently defined, sorted.
    pub fn functions(&self) -> Vec<String> {
        self.executor.functions_snapshot()
    }

    /// Whether a function of this name is defined.
    pub fn has_function(&self, name: &str) -> bool {
        self.executor.has_function(name)
    }

    /// Remove a function definition; false when it did not exist.
    /// Defining a function is running its definition — code goes
    /// through the run path (§5.2), not through a state view.
    pub fn undefine_function(&mut self, name: &str) -> bool {
        self.executor.view_undefine_function(name)
    }

    /// What children will inherit (§5.3's environment view): the
    /// exported scalar variables with their values — the same
    /// exportability filter the spawn paths apply
    /// (`is_exportable_env_name`: array/assoc cells never cross).
    /// Sorted by name.
    pub fn environment(&self) -> Vec<(String, String)> {
        self.executor.view_environment()
    }

    /// Capture the full inspection snapshot of the current state
    /// (frames + visible variables + dynamic state). At a debug
    /// stop the consult captures this into the session; hosts may
    /// capture it between runs.
    pub fn inspection(&self) -> InspectionSnapshot {
        self.executor.capture_inspection()
    }
}

/// The §5.3 variables view: get / set / export / unset / attributes,
/// with array access through the typed-cell view.
pub struct VariablesView<'a> {
    executor: &'a mut Executor,
}

impl VariablesView<'_> {
    /// Capture one variable as the shell resolves it; None when the
    /// name is unbound.
    pub fn get(&self, name: &str) -> Option<VariableSnapshot> {
        self.executor.capture_variable(name)
    }

    /// The value a `$name` read produces (dynamic getters and
    /// nameref resolution included), as one scalar text; None when
    /// the read is unset.
    pub fn resolved_value(&self, name: &str) -> Option<String> {
        self.executor.view_resolved_value(name)
    }

    /// Bind a scalar through the host write path (the designed form
    /// of `set_env`: the mirror write that also syncs the typed
    /// scalar cell in place). The value is RAW host data: entry-encode
    /// it at this boundary (rubash#3207, the #3105 contract) so carrier
    /// bytes survive finalization instead of being stripped as live
    /// protocol.
    pub fn set(&mut self, name: &str, value: &str) {
        let encoded = crate::executor::env_helpers::entry_encode_imported_env_value(name, value);
        self.executor.set_env(name, &encoded);
    }

    /// Whole-value bind of an indexed array from typed cells,
    /// through the engine's own array-state store. Attribute-driven
    /// transforms (integer evaluation, case mods) are the assignment
    /// path's job, not the view's — semantic writes go through
    /// execution (§7.6's rule). False on a refused bind (negative
    /// index, or the name is an associative array).
    pub fn set_array(&mut self, name: &str, cells: &[(i64, String)]) -> bool {
        // rubash#3207: each cell value is RAW host data — entry-encode
        // at this boundary (fail-first: unencoded cells lost the
        // carrier byte at finalization, like the scalar `set`).
        let encoded: Vec<(i64, String)> = cells
            .iter()
            .map(|(index, value)| {
                (
                    *index,
                    crate::executor::env_helpers::entry_encode_imported_env_value(name, value),
                )
            })
            .collect();
        self.executor.view_set_indexed_array(name, &encoded)
    }

    /// Whole-value bind of an associative array from typed cells;
    /// same contract as [`VariablesView::set_array`].
    pub fn set_assoc(&mut self, name: &str, cells: &[(String, String)]) -> bool {
        // rubash#3207: same entry-encoding as `set_array` (rubash#3207).
        let encoded: Vec<(String, String)> = cells
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    crate::executor::env_helpers::entry_encode_imported_env_value(name, value),
                )
            })
            .collect();
        self.executor.view_set_assoc_array(name, &encoded)
    }

    /// Set or clear the exported attribute, through the same mark
    /// machinery the `export` builtin uses.
    pub fn set_exported(&mut self, name: &str, exported: bool) {
        self.executor.view_set_exported(name, exported);
    }

    /// Unbind a variable with the unset builtin's own leaf sequence
    /// (dynamic unbind record, mirror + typed removal, PIPESTATUS
    /// cell reset). False when the name refuses unbinding (the
    /// att_nounset stack arrays) or was not bound.
    pub fn unset(&mut self, name: &str) -> bool {
        self.executor.view_unset_variable(name)
    }

    /// The attributes of one bound variable.
    pub fn attributes(&self, name: &str) -> Option<VariableAttrs> {
        self.executor.capture_variable(name).map(|snap| snap.attrs)
    }
}

/// The §5.3 options view: `set -o` and `shopt` options by name,
/// with validity checked and reported (an unknown name reads None
/// and refuses to set, the honesty `set_shopt_option` already had).
pub struct OptionsView<'a> {
    executor: &'a mut Executor,
}

impl OptionsView<'_> {
    /// One option's state by name (either family); None for a name
    /// neither family knows.
    pub fn get(&self, name: &str) -> Option<bool> {
        self.executor.view_option_enabled(name)
    }

    /// Set one option by name; false when the name is unknown to both
    /// families, or when the flip itself is refused (no state changes
    /// then). Flag-only shell options (the `restricted` of GNU
    /// flags.c shell_flags[]) go through the same `set_shell_option`
    /// machinery the `set -r` builtin branch uses (rubash#2040), with
    /// GNU's one-way gate intact: change_flag refuses FLAG_OFF while
    /// the option is on (flags.c:231-233).
    /// Reapplying the current extglob value only restores the parser
    /// setting after whole-script tokenization.
    pub fn set(&mut self, name: &str, enabled: bool) -> bool {
        if self.executor.is_shell_option(name) {
            self.executor.set_shell_option(name, enabled);
            true
        } else if crate::builtins::set::is_flag_only_shell_option(name) {
            let armed = self.executor.view_option_enabled(name) == Some(true);
            if armed && !enabled {
                return false;
            }
            self.executor.set_shell_option(name, enabled);
            true
        } else if name == "extglob" && self.get(name) == Some(enabled) {
            // GNU parse.y:3502 reset_parser copies extglob_flag without
            // running toggle_shopts (builtins/shopt.def:461-485). Rebinding
            // BASHOPTS here would expose restricted_shell before the first
            // real shopt write (shell.c:580,682).
            crate::lexer::set_parse_extended_glob(enabled);
            true
        } else {
            let ok = self.executor.set_shopt_option(name, enabled);
            // rubash#3909: a host arming extdebug through Session::set
            // before running anything is startup arming (shell.c:576)
            // — see mark_bash_argv_initialized.
            if ok && name == "extdebug" && enabled {
                self.executor.mark_bash_argv_initialized();
            }
            ok
        }
    }

    /// Every option in both families with its current state, shell
    /// options first, each family in its table order.
    pub fn list(&self) -> Vec<OptionState> {
        self.executor.capture_options()
    }
}

impl Executor {
    /// The §5.3 state views over this executor (API design §5.3;
    /// PLAN row 6).
    pub fn state_views(&mut self) -> StateViews<'_> {
        StateViews { executor: self }
    }

    /// The §5.3 variables view directly over this executor —
    /// the one-hop form for owners that return the view itself
    /// (the Session API): a view borrowed through a temporary
    /// `StateViews` cannot outlive the call, so the constructor
    /// lives here, beside `state_views`.
    pub fn variables_view(&mut self) -> VariablesView<'_> {
        VariablesView { executor: self }
    }

    /// The §5.3 options view directly over this executor (the
    /// one-hop form of `state_views().options()`).
    pub fn options_view(&mut self) -> OptionsView<'_> {
        OptionsView { executor: self }
    }

    /// The session cwd as an owned path (convenience for hosts that
    /// cannot hold the borrow).
    pub fn state_cwd_owned(&self) -> PathBuf {
        self.session_cwd().to_path_buf()
    }
}
