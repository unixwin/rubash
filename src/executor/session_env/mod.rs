//! rubash#4205: the session-owned view of the process environment.
//!
//! GNU bash never edits its own `environ` while it runs. Assignments
//! bind shell variables (variables.c bind_variable); the block a child
//! receives is assembled per spawn from the variable table
//! (variables.c:5065 maybe_make_export_env ->
//! variables.c:4850 make_env_array_from_var_list) and handed to execve
//! as an argument (execute_cmd.c:5931 `shell_execve (command, args,
//! export_env)`); and even the C library's own getenv() calls inside the
//! shell are answered from the variable table rather than from environ
//! (lib/sh/getenv.c:40-67, "we want library routines that get the
//! environment to use the value that bash has in the current shell
//! variables").
//!
//! Rubash used to mirror a special-name set (the PATH/HOME/PWD family,
//! the locale family, every `__RUBASH_*` carrier) into the real process
//! environment with `std::env::set_var` / `remove_var`, journal each
//! lineage's writes (G-03) and roll them back at Executor drop. One
//! process may host several Sessions on several threads (the embed
//! API's Q5 shape), and they raced on that single block: a data race
//! against every libc getenv reader on Unix (undefined behavior under
//! the Rust 2024 `unsafe` set_var contract), and a semantic leak — each
//! session observed its siblings' carriers (a sibling's
//! `__RUBASH_CURRENT_LINE` in its builtin diagnostics, a sibling's PATH
//! in its lookup fallbacks, a sibling's `unset` in its children).
//!
//! The mirror now lands in this executor-owned overlay instead, layered
//! over the block the lineage was born into: the live process
//! environment (which no runtime path mutates any more), or a private
//! block the lineage was handed (the in-process `${THIS_SH}` child, a
//! respawn's spilled entries).
//!
//! * Writes funnel here (`local_helpers::set_session_env` and its
//!   siblings), attributed to the running lineage through a
//!   thread-local stack that the run entry points push.
//! * Every former process-environment fallback read consults the
//!   overlay: `Executor::session_env_var*` with an executor in hand,
//!   the thread-local `active_session_env_var*` faces without one.
//! * Children receive it through their explicit spawn environment
//!   (`env_clear` + `Command::env`, composed by
//!   `compose_child_environment` and the respawn env maps) — GNU's
//!   export_env handoff.
//!
//! In-process fork copies (`command_substitution_executor`: command and
//! process substitutions, pipeline elements) share their parent's
//! overlay handle, exactly as they used to share the one process block.
//! The only process-environment mutation left in the library is
//! [`scrub_process_env_at_startup`], reserved for the single-threaded
//! startup consumers that run before any Session exists.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::rc::{Rc, Weak};

/// One lineage's view of its process environment block.
#[derive(Clone, Debug, Default)]
pub(crate) struct SessionEnvOverlay {
    /// The block this lineage inherited: `None` is the live process
    /// environment (a root session's own birth block), `Some` a private
    /// block handed to the lineage.
    inherited: Option<HashMap<String, String>>,
    /// This lineage's own writes over `inherited`: name -> `Some(value)`
    /// (set) or `None` (removed) — the former G-03 journal, now the
    /// storage itself rather than a record of process-env writes.
    writes: rustc_hash::FxHashMap<String, Option<String>>,
    /// Windows only: ASCII-upper-cased name -> the spelling its write is
    /// stored under in `writes`. Environment names are case-insensitive
    /// there (`std::env::var("Path")` and `("PATH")` read one variable),
    /// so one variable keeps one write whatever spelling wrote it last.
    folded: HashMap<String, String>,
}

/// The shared handle: the executor owns one (fork copies clone it), and
/// the thread-local stack carries the running lineage's.
pub(crate) type SessionEnv = Rc<RefCell<SessionEnvOverlay>>;

impl SessionEnvOverlay {
    /// A view over the live process environment (a root lineage).
    pub(crate) fn over_process() -> Self {
        Self::default()
    }

    /// A view over a private block: the in-process `${THIS_SH}` child,
    /// whose environment is exactly the block it was handed — what an
    /// execve'd child's environ would be.
    pub(crate) fn over_block(block: HashMap<String, String>) -> Self {
        Self {
            inherited: Some(block),
            ..Self::default()
        }
    }

    /// Record one write of this lineage: `Some(value)` binds, `None`
    /// removes.
    pub(crate) fn record(&mut self, name: &str, value: Option<&str>) {
        if cfg!(windows) {
            let upper = name.to_ascii_uppercase();
            if let Some(previous) = self.folded.get(&upper) {
                if previous != name {
                    // The same Windows variable under another spelling:
                    // the newest write governs it.
                    let previous = previous.clone();
                    self.writes.remove(&previous);
                }
            }
            self.folded.insert(upper, name.to_string());
        }
        match (self.writes.get_mut(name), value) {
            // Function calls alternate caller and body line stamps. Reuse
            // the slot when a binding changes without being removed.
            (Some(Some(current)), Some(next)) => {
                if current != next {
                    next.clone_into(current);
                }
            }
            (Some(slot), value) => *slot = value.map(str::to_string),
            (None, value) => {
                self.writes
                    .insert(name.to_string(), value.map(str::to_string));
            }
        }
    }

    /// Splice one entry into the INHERITED block: transport this lineage
    /// was born with (a respawn's spilled oversized entries, rubash#2356),
    /// not a write of its own — so the `__RUBASH_*` projection gate in
    /// `compose_child_environment` never re-projects it (rubash#3049).
    pub(crate) fn graft_inherited(&mut self, name: &str, value: &str) {
        // The graft supersedes an earlier write of the same name, as the
        // set_var it replaces superseded an earlier remove_var.
        if let Some((spelling, _)) = self.write_for(name) {
            let spelling = spelling.to_string();
            self.writes.remove(&spelling);
            self.folded.remove(&spelling.to_ascii_uppercase());
        }
        self.inherited
            .get_or_insert_with(|| live_pairs().into_iter().collect())
            .insert(name.to_string(), value.to_string());
    }

    /// Whether this lineage's own last write of `name` binds a value.
    pub(crate) fn wrote(&self, name: &str) -> bool {
        matches!(self.write_for(name), Some((_, Some(_))))
    }

    /// The write governing `name` and the spelling it is stored under:
    /// the exact spelling, then (Windows) any case variant.
    fn write_for(&self, name: &str) -> Option<(&str, &Option<String>)> {
        if let Some((key, write)) = self.writes.get_key_value(name) {
            return Some((key.as_str(), write));
        }
        if cfg!(windows) {
            let key = self.folded.get(&name.to_ascii_uppercase())?;
            return self
                .writes
                .get_key_value(key)
                .map(|(key, write)| (key.as_str(), write));
        }
        None
    }

    /// Zero-allocation existence check with `std::env::var` semantics.
    pub(crate) fn contains(&self, name: &str) -> bool {
        if let Some((_, write)) = self.write_for(name) {
            return write.is_some();
        }
        match &self.inherited {
            Some(block) => {
                if block.contains_key(name) {
                    return true;
                }
                if cfg!(windows) {
                    return block.keys().any(|key| key.eq_ignore_ascii_case(name));
                }
                false
            }
            None => std::env::var_os(name).is_some_and(|v| v.to_str().is_some()),
        }
    }

    /// `std::env::var` semantics over this view: the name matches under
    /// the platform's identity rules (case-insensitively on Windows).
    pub(crate) fn var(&self, name: &str) -> Option<String> {
        if let Some((_, write)) = self.write_for(name) {
            return write.clone();
        }
        match &self.inherited {
            Some(block) => block_var(block, name),
            None => std::env::var(name).ok(),
        }
    }

    /// Exact-spelling lookup — the rubash#273 bare-`$NAME` fallback
    /// contract: a case-variant entry is a different variable, even on
    /// Windows, so `$m2` never resolves against an ambient `M2`.
    pub(crate) fn var_exact(&self, name: &str) -> Option<String> {
        if let Some((spelling, write)) = self.write_for(name) {
            if cfg!(windows) {
                // Windows SetEnvironmentVariableW updates an existing
                // entry under its EXISTING spelling (probe: setting
                // `PATH` over an inherited `Path` leaves `Path`), so the
                // write's effective spelling is the inherited one when
                // there is one.
                let inherited = self.inherited_spelling(name);
                let effective = inherited.as_deref().unwrap_or(spelling);
                return if effective == name {
                    write.clone()
                } else {
                    None
                };
            }
            return write.clone();
        }
        match &self.inherited {
            Some(block) => block.get(name).cloned(),
            None => live_var_exact(name),
        }
    }

    /// Windows: the spelling the inherited block stores `name` under
    /// (exact first, then any case variant).
    fn inherited_spelling(&self, name: &str) -> Option<String> {
        match &self.inherited {
            Some(block) => {
                if block.contains_key(name) {
                    return Some(name.to_string());
                }
                block
                    .keys()
                    .find(|key| key.eq_ignore_ascii_case(name))
                    .cloned()
            }
            None => {
                std::env::var_os(name)?;
                let mut variant = None;
                for (key, _) in std::env::vars_os() {
                    let Some(key) = key.to_str() else {
                        continue;
                    };
                    if key == name {
                        return Some(key.to_string());
                    }
                    if variant.is_none() && key.eq_ignore_ascii_case(name) {
                        variant = Some(key.to_string());
                    }
                }
                variant
            }
        }
    }

    /// The whole view as (name, value) pairs: the inherited block in its
    /// own order with this lineage's writes applied in place (a write to
    /// an inherited name keeps that entry's position and, on Windows, its
    /// spelling), followed by the names the lineage created, sorted.
    pub(crate) fn pairs(&self) -> Vec<(String, String)> {
        let base: Vec<(String, String)> = match &self.inherited {
            Some(block) => {
                let mut pairs: Vec<(String, String)> = block
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                pairs.sort();
                pairs
            }
            None => live_pairs(),
        };
        if self.writes.is_empty() {
            return base;
        }
        let mut applied: HashSet<&str> = HashSet::new();
        let mut pairs = Vec::with_capacity(base.len() + self.writes.len());
        for (name, value) in base {
            match self.write_for(&name) {
                Some((spelling, write)) => {
                    applied.insert(spelling);
                    if let Some(written) = write {
                        pairs.push((name, written.clone()));
                    }
                }
                None => pairs.push((name, value)),
            }
        }
        let mut created: Vec<(&String, &String)> = self
            .writes
            .iter()
            .filter(|(name, _)| !applied.contains(name.as_str()))
            .filter_map(|(name, write)| write.as_ref().map(|value| (name, value)))
            .collect();
        created.sort();
        pairs.extend(
            created
                .into_iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        pairs
    }
}

/// A private block's `std::env::var`-semantics lookup.
fn block_var<S: BuildHasher>(block: &HashMap<String, String, S>, name: &str) -> Option<String> {
    if let Some(value) = block.get(name) {
        return Some(value.clone());
    }
    if cfg!(windows) {
        return block
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone());
    }
    None
}

/// The live process block (decodable entries, environ order).
fn live_pairs() -> Vec<(String, String)> {
    super::env_helpers::process_env_pairs()
}

/// Exact-case lookup in the live process block.
///
/// GNU variables.c: the shell variable table is case-sensitive and the
/// process environment is imported once at startup with its stored
/// spelling (variables.c:368 initialize_shell_variables). Windows
/// `std::env::var` looks up the environment block case-INSENSITIVELY, so
/// using it for the bare `$NAME` fallback resolves `$m2` against an
/// ambient `M2` (e.g. `$username` leaking `USERNAME`). The fallback must
/// match the stored key exactly; a case-variant miss is simply unbound
/// (rubash#273: `M2=x rubash -u -c 'echo $m2'` must fail like GNU).
///
/// rubash#4333: the fallback runs on every shell-table lookup miss, so a
/// direct probe gates the enumeration: `std::env::var_os` performs one
/// block lookup (byte-exact on Unix; case-INSENSITIVE on Windows — a
/// superset of the exact-case contract, so a probe MISS proves no
/// exact-case entry exists in any spelling, while a HIT only means one
/// MAY exist and the enumeration decides).
fn live_var_exact(name: &str) -> Option<String> {
    std::env::var_os(name)?;
    live_pairs()
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

thread_local! {
    /// The lineages currently executing on this thread, innermost last:
    /// execute_ast / call_function_owned / the host-directed set_env /
    /// remove_env faces and Executor construction push their executor's
    /// handle for their span.
    static ACTIVE_SESSION_ENVS: RefCell<Vec<SessionEnv>> = const { RefCell::new(Vec::new()) };
    /// The lineage whose outermost span last ended on this thread. Code
    /// that runs on a session's behalf BETWEEN its runs (prompt
    /// expansion, line-editor locale and width reads, host bookkeeping)
    /// still observes that session's view, as it observed the session's
    /// mirror in the shared process block before; a dropped session
    /// leaves only a dead handle, and readers fall back to the live
    /// process block.
    static AMBIENT_SESSION_ENV: RefCell<Weak<RefCell<SessionEnvOverlay>>> =
        const { RefCell::new(Weak::new()) };
}

/// RAII push of a lineage's handle onto this thread's stack (see
/// [`push_session_env`]).
pub(crate) struct SessionEnvGuard {
    pushed: bool,
}

/// Push `env` for the guard's span. A nested push of the handle already
/// on top (a recursive run on one executor, or a fork copy sharing its
/// parent's handle) is a no-op.
pub(crate) fn push_session_env(env: &SessionEnv) -> SessionEnvGuard {
    let pushed = ACTIVE_SESSION_ENVS
        .try_with(|stack| {
            let Ok(mut stack) = stack.try_borrow_mut() else {
                return false;
            };
            if stack.last().is_some_and(|top| Rc::ptr_eq(top, env)) {
                return false;
            }
            stack.push(env.clone());
            true
        })
        .unwrap_or(false);
    SessionEnvGuard { pushed }
}

impl Drop for SessionEnvGuard {
    fn drop(&mut self) {
        if !self.pushed {
            return;
        }
        // try_with: an Executor stored in a thread_local may drop during
        // TLS teardown, after these slots are gone (rubash#4228).
        let _ = ACTIVE_SESSION_ENVS.try_with(|stack| {
            let Ok(mut stack) = stack.try_borrow_mut() else {
                return;
            };
            let Some(popped) = stack.pop() else {
                return;
            };
            if stack.is_empty() {
                let _ = AMBIENT_SESSION_ENV.try_with(|ambient| {
                    if let Ok(mut ambient) = ambient.try_borrow_mut() {
                        *ambient = Rc::downgrade(&popped);
                    }
                });
            }
        });
    }
}

fn with_active_session_env<T>(read: impl FnOnce(&SessionEnvOverlay) -> T) -> Option<T> {
    let mut read = Some(read);
    let fast = ACTIVE_SESSION_ENVS
        .try_with(|stack| {
            let stack = stack.try_borrow().ok()?;
            let top = stack.last()?;
            let overlay = top.try_borrow().ok()?;
            Some((read.take()?)(&overlay))
        })
        .ok()
        .flatten();
    if fast.is_some() {
        return fast;
    }
    let read = read?;
    let env = AMBIENT_SESSION_ENV
        .try_with(|ambient| {
            ambient
                .try_borrow()
                .ok()
                .and_then(|ambient| ambient.upgrade())
        })
        .ok()
        .flatten()?;
    let overlay = env.try_borrow().ok()?;
    Some(read(&overlay))
}

/// Record one write for the running lineage. Without one (a host-side
/// call before any session ran on this thread) there is no session view
/// to update — and the process block is never the fallback target.
pub(crate) fn record_active_session_env_write(name: &str, value: Option<&str>) {
    let handled = ACTIVE_SESSION_ENVS
        .try_with(|stack| {
            let Ok(stack) = stack.try_borrow() else {
                return false;
            };
            let Some(top) = stack.last() else {
                return false;
            };
            if let Ok(mut overlay) = top.try_borrow_mut() {
                overlay.record(name, value);
            }
            true
        })
        .unwrap_or(false);
    if handled {
        return;
    }
    if let Some(env) = AMBIENT_SESSION_ENV
        .try_with(|ambient| {
            ambient
                .try_borrow()
                .ok()
                .and_then(|ambient| ambient.upgrade())
        })
        .ok()
        .flatten()
    {
        if let Ok(mut overlay) = env.try_borrow_mut() {
            overlay.record(name, value);
        }
    }
}

/// Zero-allocation existence check for `unset_session_env`.
pub(crate) fn active_session_env_contains(name: &str) -> bool {
    with_active_session_env(|overlay| overlay.contains(name))
        .unwrap_or_else(|| std::env::var_os(name).is_some_and(|v| v.to_str().is_some()))
}

/// `std::env::var` for code without an executor in hand (builtins, the
/// arithmetic and path helpers, the locale readers): the running
/// lineage's view, else the live process block.
pub(crate) fn active_session_env_var(name: &str) -> Option<String> {
    with_active_session_env(|overlay| overlay.var(name)).unwrap_or_else(|| std::env::var(name).ok())
}

/// The whole running-lineage view as pairs (see
/// [`SessionEnvOverlay::pairs`]), else the live process block.
pub(crate) fn active_session_env_pairs() -> Vec<(String, String)> {
    with_active_session_env(SessionEnvOverlay::pairs).unwrap_or_else(live_pairs)
}

/// Whether the running lineage's view can differ from the live process
/// block for any of `names`: it is a view over a private block, or it
/// recorded a write (a binding or a removal) of one of them. C-library
/// calls that read environ themselves (setlocale's "" argument) consult
/// this to decide whether they must be fed from the view instead.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn active_session_env_shadows(names: &[&str]) -> bool {
    with_active_session_env(|overlay| {
        overlay.inherited.is_some() || names.iter().any(|name| overlay.write_for(name).is_some())
    })
    .unwrap_or(false)
}

/// rubash#4205: the one process-environment mutation left in the
/// library. Reserved for the startup consumers of THIS process's own
/// transport keys — the background-wrapper handshake and the async-child
/// entry marker (signals/delivery.rs), the `-c` command-file spill
/// (invocation.rs) — which the host CLI's `main` runs before any
/// Executor or Session exists and before any thread is spawned: the one
/// window in which removing a variable cannot race a reader (the
/// precondition a Rust 2024 `unsafe` block around `remove_var` asserts).
/// No execution path may call it; runtime environment mutations belong
/// to the session overlay.
pub(crate) fn scrub_process_env_at_startup(name: &str) {
    std::env::remove_var(name);
}

impl super::Executor {
    /// This lineage's view of `name` (`std::env::var` semantics).
    pub(crate) fn session_env_var(&self, name: &str) -> Option<String> {
        self.session_env.borrow().var(name)
    }

    /// Exact-spelling lookup (the bare-`$NAME` fallback contract).
    pub(crate) fn session_env_var_exact(&self, name: &str) -> Option<String> {
        self.session_env.borrow().var_exact(name)
    }

    /// This lineage's whole view as pairs.
    pub(crate) fn session_env_pairs(&self) -> Vec<(String, String)> {
        self.session_env.borrow().pairs()
    }

    /// Whether this lineage's own last write of `name` binds a value.
    pub(in crate::executor) fn session_env_wrote(&self, name: &str) -> bool {
        self.session_env.borrow().wrote(name)
    }

    /// Record one write directly on this executor's view — for callers
    /// that hold the executor (the per-command frame stamps, the winsize
    /// bind) and must not depend on which lineage the thread-local stack
    /// names.
    pub(crate) fn record_session_env(&self, name: &str, value: Option<&str>) {
        self.session_env.borrow_mut().record(name, value);
    }

    /// The base block of a respawned rubash child (the coproc route and
    /// both process-substitution forms) that layers its state entries
    /// with `Command::env` over an INHERITED block instead of composing a
    /// whole one. Those spawns used to inherit the process block itself,
    /// which the mirror kept equal to this lineage's view — its writes
    /// in, its removals out (an `unset` inherited variable, the transport
    /// stamps init.rs consumes, e.g. a respawned parent's own
    /// `__RUBASH_FD_*` carriers). The process block is never written any
    /// more, so inheriting it would revive every removed name in the
    /// child: clear it and apply this view instead, before the entries.
    pub(in crate::executor) fn apply_session_env_base(&self, command: &mut std::process::Command) {
        command.env_clear();
        for (name, value) in self.session_env_pairs() {
            // subst.c:6426 process_substitute restores caught signals. A
            // subshell restoring a parent trap can leave its action in the
            // session mirror even when the spawn snapshot excludes it.
            // Only startup ignores belong in the base. Explicit runtime
            // ignores travel through fork_context_transport_entries.
            if name.starts_with("__RUBASH_TRAP") && name != crate::builtins::trap::TRAP_ORIG_IGNORES
            {
                continue;
            }
            command.env(name, value);
        }
    }

    /// Install `overlay` as this lineage's view, returning the previous
    /// one (the `${THIS_SH}` fresh-shell boundary swaps the child's block
    /// in for its run and the parent's view back afterwards).
    pub(in crate::executor) fn replace_session_env(
        &self,
        overlay: SessionEnvOverlay,
    ) -> SessionEnvOverlay {
        std::mem::replace(&mut *self.session_env.borrow_mut(), overlay)
    }
}

#[cfg(test)]
mod tests;
