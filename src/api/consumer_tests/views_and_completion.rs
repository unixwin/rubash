use super::*;

// ---------------------------------------------------------------
// niubash#863 GAP-3: the tier-A bind view. The registry is the
// bind builtin's data plane; the view is one owned snapshot of
// it — generation, editing mode, the variable table, and every
// entry with the canonical bytes the ENGINE's keyseq_bytes
// produces (rl_translate_keyseq, lib/readline/bind.c:516), the
// written form, the kind, the resolved keymap, and the dump
// line the builtin's own format helpers render
// (rl_function_dumper bind.c:2800, rl_macro_dumper bind.c:2899,
// print_unix_command_map bashline.c:4729). Pins drive the
// registry through the session's own `bind` commands and read
// it back through Session::bind_view only.
// ---------------------------------------------------------------

use crate::api::bind::{BindKindView, BindView};

pub(super) fn issue863_gap3_session() -> Session {
    // An empty INPUTRC keeps the host's own inputrc out of the
    // registry: the first `bind` runs initialize_readline.
    #[cfg(unix)]
    const EMPTY_INPUTRC: &str = "/dev/null";
    #[cfg(windows)]
    const EMPTY_INPUTRC: &str = "NUL";
    Session::builder()
        .env("INPUTRC", EMPTY_INPUTRC)
        .build()
        .expect("session builds")
}

pub(super) fn issue863_gap3_run(session: &mut Session, source: &str) {
    let outcome = session.run(source, &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

pub(super) fn issue863_gap3_variable<'a>(view: &'a BindView, name: &str) -> Option<&'a str> {
    view.variables
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, value)| value.as_str())
}

pub(super) fn issue863_gap3_entry<'a>(
    view: &'a BindView,
    keyseq: &str,
) -> &'a crate::api::bind::BindEntryView {
    view.entries
        .iter()
        .find(|entry| entry.keyseq == keyseq)
        .unwrap_or_else(|| panic!("entry {keyseq} registered"))
}

#[test]
fn issue863_gap3_canonical_bytes_cover_the_spelling_family() {
    let mut session = issue863_gap3_session();
    issue863_gap3_run(&mut session, r#"bind '"\C-a": beginning-of-line'"#);
    issue863_gap3_run(&mut session, r#"bind '"\C-?": backward-delete-char'"#);
    issue863_gap3_run(&mut session, r#"bind '"\e[A": previous-history'"#);
    issue863_gap3_run(&mut session, r#"bind '"\M-a": do-lowercase-version'"#);
    issue863_gap3_run(&mut session, r#"bind '"\x41": self-insert'"#);
    issue863_gap3_run(&mut session, r#"bind '"\010": backward-char'"#);
    issue863_gap3_run(&mut session, r#"bind '"\C-x\C-f": character-search'"#);
    let view = session.bind_view();
    let bytes = |keyseq: &str| issue863_gap3_entry(&view, keyseq).bytes.clone();
    // \C- control form and the \C-? DEL spelling.
    assert_eq!(bytes(r"\C-a"), vec![0x01]);
    assert_eq!(bytes(r"\C-?"), vec![0x7f]);
    // CSI written form: ESC + the literal tail.
    assert_eq!(bytes(r"\e[A"), vec![0x1b, b'[', b'A']);
    // \M- meta form: ESC + the base byte.
    assert_eq!(bytes(r"\M-a"), vec![0x1b, b'a']);
    // \x hex and \0 octal escapes.
    assert_eq!(bytes(r"\x41"), vec![0x41]);
    assert_eq!(bytes(r"\010"), vec![0x08]);
    // A multi-unit chord decodes unit by unit.
    assert_eq!(bytes(r"\C-x\C-f"), vec![0x18, 0x06]);
    // The written form and the kind ride along verbatim.
    let entry = issue863_gap3_entry(&view, r"\C-a");
    assert_eq!(entry.keyseq, r"\C-a");
    assert_eq!(
        entry.kind,
        BindKindView::Function {
            name: "beginning-of-line".to_string()
        }
    );
}

#[test]
fn issue863_gap3_generation_bumps_on_mutation_not_on_read() {
    let mut session = issue863_gap3_session();
    let g0 = session.bind_view().generation;
    // A pure read moves nothing: the view reports the generation
    // it leaves behind.
    assert_eq!(session.bind_view().generation, g0);
    issue863_gap3_run(&mut session, r#"bind '"\C-a": beginning-of-line'"#);
    assert_eq!(session.bind_view().generation, g0 + 1);
    // A `bind 'set …'` variable update is a mutation too.
    issue863_gap3_run(&mut session, "bind 'set bell-style none'");
    assert_eq!(session.bind_view().generation, g0 + 2);
    // Unregister bumps (entry removal + the recorded tombstone)
    // and the entry is gone from the next view.
    issue863_gap3_run(&mut session, r"bind -r '\C-a'");
    assert!(session.bind_view().generation > g0 + 2);
    assert!(session
        .bind_view()
        .entries
        .iter()
        .all(|entry| entry.keyseq != r"\C-a"));
}

#[test]
fn issue863_gap3_variables_snapshot_reflects_bind_set() {
    let mut session = issue863_gap3_session();
    let before = session.bind_view();
    assert_eq!(
        issue863_gap3_variable(&before, "keyseq-timeout"),
        Some("500")
    );
    assert_eq!(
        issue863_gap3_variable(&before, "completion-ignore-case"),
        Some("off")
    );
    let slot = before
        .variables
        .iter()
        .position(|(name, _)| name == "keyseq-timeout");
    let count = before.variables.len();
    issue863_gap3_run(&mut session, "bind 'set keyseq-timeout 250'");
    issue863_gap3_run(&mut session, "bind 'set completion-ignore-case on'");
    let view = session.bind_view();
    assert_eq!(issue863_gap3_variable(&view, "keyseq-timeout"), Some("250"));
    assert_eq!(
        issue863_gap3_variable(&view, "completion-ignore-case"),
        Some("on")
    );
    // Updates land in place: registry order and size are the
    // table's own, unchanged by the sets.
    assert_eq!(
        view.variables
            .iter()
            .position(|(name, _)| name == "keyseq-timeout"),
        slot
    );
    assert_eq!(view.variables.len(), count);
}

#[test]
fn issue863_gap3_dump_lines_match_the_builtin_dumps() {
    let dir = temp_dir("gap3-dump");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = issue863_gap3_session();
    session.variables().set("OUT", &dir_text);
    issue863_gap3_run(&mut session, r#"bind '"\C-t": "ins-macro"'"#);
    issue863_gap3_run(&mut session, r#"bind -x '"\C-g": echo bound-c-g'"#);
    issue863_gap3_run(&mut session, r#"bind '"\C-a": beginning-of-line'"#);
    let view = session.bind_view();
    assert_eq!(
        issue863_gap3_entry(&view, r"\C-t").dump,
        r#""\C-t": "ins-macro""#
    );
    assert_eq!(
        issue863_gap3_entry(&view, r"\C-g").dump,
        r#""\C-g" "echo bound-c-g""#
    );
    assert_eq!(
        issue863_gap3_entry(&view, r"\C-a").dump,
        r#""\C-a": beginning-of-line"#
    );
    assert_eq!(
        issue863_gap3_entry(&view, r"\C-g").kind,
        BindKindView::Execute {
            command: "echo bound-c-g".to_string()
        }
    );
    assert_eq!(
        issue863_gap3_entry(&view, r"\C-t").kind,
        BindKindView::Macro {
            text: "ins-macro".to_string()
        }
    );
    // The builtin's own dumps print the same lines for the same
    // registry state: -s is exactly the macro set, -X exactly the
    // execute set, and -p carries the function line among its
    // effective-map listing.
    issue863_gap3_run(&mut session, "bind -s > \"$OUT/macros.txt\"");
    assert_eq!(
        read(&dir, "macros.txt").lines().collect::<Vec<_>>(),
        vec![r#""\C-t": "ins-macro""#]
    );
    issue863_gap3_run(&mut session, "bind -X > \"$OUT/exec.txt\"");
    assert_eq!(
        read(&dir, "exec.txt").lines().collect::<Vec<_>>(),
        vec![r#""\C-g" "echo bound-c-g""#]
    );
    issue863_gap3_run(&mut session, "bind -p > \"$OUT/funcs.txt\"");
    assert!(read(&dir, "funcs.txt")
        .lines()
        .any(|line| line == r#""\C-a": beginning-of-line"#));
}

#[test]
fn issue863_gap3_none_keymap_lands_under_the_current_keymap() {
    let mut session = issue863_gap3_session();
    assert_eq!(session.bind_view().editing_mode, None);
    issue863_gap3_run(&mut session, r#"bind '"\C-a": beginning-of-line'"#);
    issue863_gap3_run(
        &mut session,
        r#"bind -m vi-insert '"\C-a": beginning-of-line'"#,
    );
    issue863_gap3_run(&mut session, "bind 'set editing-mode vi'");
    // Registered after the mode flip, with no -m: the registry's
    // current keymap is vi-insert now, and the entry lands there.
    issue863_gap3_run(&mut session, r#"bind '"\C-b": backward-char'"#);
    let view = session.bind_view();
    assert_eq!(view.editing_mode.as_deref(), Some("vi"));
    let keymaps: Vec<&str> = view
        .entries
        .iter()
        .filter(|entry| entry.keyseq == r"\C-a")
        .map(|entry| entry.keymap.as_str())
        .collect();
    assert_eq!(keymaps, vec!["emacs-standard", "vi-insert"]);
    assert_eq!(issue863_gap3_entry(&view, r"\C-b").keymap, "vi-insert");
}

#[test]
fn issue863_gap3_removals_ride_the_view() {
    let mut session = issue863_gap3_session();
    issue863_gap3_run(&mut session, r#"bind '"\C-a": beginning-of-line'"#);
    let view = session.bind_view();
    assert!(view.removals.is_empty());
    assert!(view.entries.iter().any(|entry| entry.keyseq == r"\C-a"));

    // Removing a registered entry: it leaves `entries` and its
    // tombstone rides the view with canonical bytes + the
    // resolved keymap, so a mirroring host needs no tier-C read.
    // (`bind -r` takes the bare seq — bind.def:168/292 hands the
    // raw optarg to unbind_keyseq, no inputrc quoting.)
    issue863_gap3_run(&mut session, r"bind -r '\C-a'");
    let view = session.bind_view();
    assert!(view.entries.iter().all(|entry| entry.keyseq != r"\C-a"));
    assert_eq!(view.removals.len(), 1);
    assert_eq!(view.removals[0].keyseq, r"\C-a");
    assert_eq!(view.removals[0].bytes, vec![0x01]);
    assert_eq!(view.removals[0].keymap, "emacs-standard");

    // Removing a sequence that only ever lived in the DEFAULT
    // table records a tombstone too (GNU deletes the slot from
    // the map itself, defaults included — rubash#2337).
    issue863_gap3_run(&mut session, r"bind -r '\C-t'");
    let view = session.bind_view();
    assert_eq!(view.removals.len(), 2);
    assert_eq!(view.removals[1].keyseq, r"\C-t");
    assert_eq!(view.removals[1].bytes, vec![0x14]);

    // Registering the sequence again clears its tombstone.
    issue863_gap3_run(&mut session, r#"bind '"\C-a": beginning-of-line'"#);
    let view = session.bind_view();
    assert!(view
        .removals
        .iter()
        .all(|removal| removal.keyseq != r"\C-a"));
    assert!(view.entries.iter().any(|entry| entry.keyseq == r"\C-a"));
}

// ---------------------------------------------------------------
// niubash#863 GAP-4 (+ GAP-4b): the tier-A completion-state
// view. A completer reads live state — session cwd, the whole
// variable table, function names, open fds — and until GAP-4
// the contract carried only pieces of it, so hosts mirrored
// the rest through the tier-C executor seam into a snapshot
// struct re-synchronized after every line. The view is one
// capture through `&self` from the executor's own snapshot
// functions; these pins drive state through the session's own
// run lines and read it back through Session::completion_view
// / Session::has_function only, checking every field against
// the executor truth the seam used to expose. The host's /tmp
// answer is deliberately NOT in the view (GAP-5's object).
// ---------------------------------------------------------------

use crate::api::completion_view::CompletionView;

fn issue863_gap4_session() -> Session {
    Session::builder().build().expect("session builds")
}

fn issue863_gap4_run(session: &mut Session, source: &str) {
    let outcome = session.run(source, &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

/// The executor truth, in the view's presentation: the
/// snapshot map's items, sorted by name.
fn issue863_gap4_executor_env(session: &Session) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> =
        session.executor().env_vars_snapshot().into_iter().collect();
    env.sort();
    env
}

fn issue863_gap4_env_get<'a>(view: &'a CompletionView, name: &str) -> Option<&'a str> {
    view.env
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, value)| value.as_str())
}

/// Every field of the view, against the executor truth the
/// tier-C seam used to hand the host piece by piece.
fn issue863_gap4_assert_view_matches_truth(session: &Session, view: &CompletionView) {
    assert_eq!(view.cwd, session.executor().session_cwd());
    assert_eq!(view.env, issue863_gap4_executor_env(session));
    assert_eq!(view.functions, session.executor().functions_snapshot());
    assert_eq!(view.open_fds, session.executor().open_fds());
}

#[test]
fn issue863_gap4_shared_reference_reads_both_faces() {
    let session = issue863_gap4_session();
    // Both faces are `&self`: a shared reference is all a
    // completer (or a widget probe) ever holds. That this
    // compiles is half the pin; the reads below are the other.
    let shared: &Session = &session;
    let view = shared.completion_view();
    assert!(!shared.has_function("gap4_no_such_function"));
    assert_eq!(view.cwd, shared.cwd());
    // The env presentation is sorted by name (names unique).
    assert!(view.env.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert_eq!(view.functions, shared.functions());
    issue863_gap4_assert_view_matches_truth(shared, &view);
}

#[test]
fn issue863_gap4_has_function_flips_with_define_and_unset() {
    let mut session = issue863_gap4_session();
    assert!(!session.has_function("gap4_probe_fn"));
    issue863_gap4_run(&mut session, "gap4_probe_fn() { return 7; }");
    assert!(session.has_function("gap4_probe_fn"));
    // Same answer from every face: the executor's own probe
    // and the &mut-shaped state view delegate to it, and the
    // tier-A face must not drift from either.
    assert!(session.executor().has_function("gap4_probe_fn"));
    assert!(session.views().has_function("gap4_probe_fn"));
    assert!(session
        .functions()
        .iter()
        .any(|name| name == "gap4_probe_fn"));
    issue863_gap4_run(&mut session, "unset -f gap4_probe_fn");
    assert!(!session.has_function("gap4_probe_fn"));
    assert!(!session.executor().has_function("gap4_probe_fn"));
}

#[test]
fn issue863_gap4_view_tracks_executor_truth_step_by_step() {
    let mut session = issue863_gap4_session();
    issue863_gap4_assert_view_matches_truth(&session, &session.completion_view());

    // A plain variable lands in the table.
    issue863_gap4_run(&mut session, "GAP4_ALPHA=one");
    let view = session.completion_view();
    assert_eq!(issue863_gap4_env_get(&view, "GAP4_ALPHA"), Some("one"));
    issue863_gap4_assert_view_matches_truth(&session, &view);

    // An attribute change moves the ATTR pseudo-entry the
    // snapshot materializes (exported names list), which the
    // narrower Session::environment subset could never show.
    issue863_gap4_run(&mut session, "export GAP4_BETA=two");
    let view = session.completion_view();
    assert_eq!(issue863_gap4_env_get(&view, "GAP4_BETA"), Some("two"));
    let exported = issue863_gap4_env_get(&view, "__RUBASH_EXPORTED_VARS")
        .expect("exported pseudo-entry present once a variable is exported");
    assert!(
        exported.contains("GAP4_BETA"),
        "exported list {exported:?} names GAP4_BETA"
    );
    issue863_gap4_assert_view_matches_truth(&session, &view);

    // Readonly is another attribute class, another pseudo-entry.
    issue863_gap4_run(&mut session, "readonly GAP4_GAMMA=three");
    let view = session.completion_view();
    let readonly = issue863_gap4_env_get(&view, "__RUBASH_READONLY_VARS")
        .expect("readonly pseudo-entry present once a variable is readonly");
    assert!(
        readonly.contains("GAP4_GAMMA"),
        "readonly list {readonly:?} names GAP4_GAMMA"
    );
    issue863_gap4_assert_view_matches_truth(&session, &view);

    // A defined function joins the names.
    issue863_gap4_run(&mut session, "gap4_tracked_fn() { return 3; }");
    let view = session.completion_view();
    assert!(view.functions.iter().any(|name| name == "gap4_tracked_fn"));
    issue863_gap4_assert_view_matches_truth(&session, &view);

    // `exec {fd}>file` opens an fd in the session's table; the
    // number the shell assigned rides the variable, and the
    // view's fd list is the table itself.
    let dir = temp_dir("gap4-fd");
    let target = dir.join("gap4-fd.txt");
    let spelled = target.to_string_lossy().replace('\\', "/");
    issue863_gap4_run(&mut session, &format!("exec {{gap4fd}}>{spelled}"));
    let view = session.completion_view();
    let assigned: u32 = issue863_gap4_env_get(&view, "gap4fd")
        .expect("fd variable assigned")
        .parse()
        .expect("fd variable holds a number");
    assert!(
        view.open_fds.contains(&assigned),
        "open_fds {:?} contains the exec-opened {assigned}",
        view.open_fds
    );
    assert!(target.exists());
    issue863_gap4_assert_view_matches_truth(&session, &view);

    // A cd moves the session cwd the view reports.
    issue863_gap4_run(&mut session, "cd /");
    let view = session.completion_view();
    assert_eq!(view.cwd, session.cwd());
    issue863_gap4_assert_view_matches_truth(&session, &view);
}

#[test]
fn issue863_gap4_env_fingerprint_stability_and_sensitivity() {
    let mut session = issue863_gap4_session();
    // Same state, captured twice: same fingerprint (and the
    // whole view is byte-identical — nothing re-renders
    // differently between reads).
    let first = session.completion_view();
    let second = session.completion_view();
    assert_eq!(first, second);
    assert_eq!(first.env_fingerprint, second.env_fingerprint);

    // A variable appearing changes it.
    issue863_gap4_run(&mut session, "GAP4_FP=1");
    let after_set = session.completion_view();
    assert_ne!(after_set.env_fingerprint, first.env_fingerprint);

    // A value change changes it.
    issue863_gap4_run(&mut session, "GAP4_FP=2");
    let after_change = session.completion_view();
    assert_ne!(after_change.env_fingerprint, after_set.env_fingerprint);
    assert_ne!(after_change.env, after_set.env);

    // An attribute-only change — same name, same value, the
    // exported rendering moves — changes it too: the
    // fingerprint covers the rendered snapshot, attributes
    // included, not just values.
    issue863_gap4_run(&mut session, "export GAP4_FP");
    let after_export = session.completion_view();
    assert_eq!(issue863_gap4_env_get(&after_export, "GAP4_FP"), Some("2"));
    assert_ne!(after_export.env_fingerprint, after_change.env_fingerprint);
}

// ---------------------------------------------------------------
// niubash#863 GAP-5: the host adopts the path resolver through
// Session faces only — the `&self` instance form, the two
// associated env forms, and the associated display form. The
// pins are parity pins: for every shape, the Session face's
// result equals the tier-C face's result, because both
// delegate to the one resolver in `executor::path`. The ruled
// path contract itself (bare `/` is the payload root,
// Option B, the drive spellings) is pinned by the resolver's
// own suites; here only the consumption shape is.
// ---------------------------------------------------------------

use std::collections::HashMap;

fn issue863_gap5_session() -> Session {
    Session::builder().build().expect("session builds")
}

fn issue863_gap5_run(session: &mut Session, source: &str) {
    let outcome = session.run(source, &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

/// The shape matrix the instance and from-env pins share:
/// the payload root, virtual-system spellings, both drive
/// spellings, relative shapes, the device/proc classes, and
/// the empty string.
const ISSUE863_GAP5_SHAPES: &[&str] = &[
    "/",
    "/tmp",
    "/etc/profile",
    "/d/.",
    "/mnt/d/",
    "D:/",
    "plainname",
    "foo/bar",
    "/dev/null",
    "/proc/self/fd",
    "",
];

fn issue863_gap5_populated_env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("HOME".to_string(), "/home/gap5".to_string());
    env.insert("TMPDIR".to_string(), "/mnt/d/tmp".to_string());
    env.insert("PATH".to_string(), "/usr/bin:/mnt/d/tools".to_string());
    env.insert("USERPROFILE".to_string(), "D:\\Users\\gap5".to_string());
    env
}

#[test]
fn issue863_gap5_instance_face_matches_executor_matrix() {
    let session = issue863_gap5_session();
    // The instance face is `&self`: a shared reference is all
    // a host consumer ever holds. That this compiles is half
    // the pin; the matrix below is the other.
    let shared: &Session = &session;
    for shape in ISSUE863_GAP5_SHAPES {
        assert_eq!(
            shared.resolve_shell_path(shape),
            shared.executor().resolve_shell_path(shape),
            "instance parity for {shape:?}"
        );
    }
}

#[test]
fn issue863_gap5_instance_face_reads_live_session_state() {
    let mut session = issue863_gap5_session();
    // The face reads the session's live environment (the
    // executor form feeds `&self.shell_state.env_vars`), so
    // parity must survive the state moving under it: a cd, a
    // plain assignment, an export, a cd back.
    let steps = ["cd /tmp", "GAP5_MARK=one", "export GAP5_MARK", "cd /"];
    for step in steps {
        issue863_gap5_run(&mut session, step);
        let shared: &Session = &session;
        for shape in ISSUE863_GAP5_SHAPES {
            assert_eq!(
                shared.resolve_shell_path(shape),
                shared.executor().resolve_shell_path(shape),
                "instance parity for {shape:?} after {step:?}"
            );
        }
    }
}

#[test]
fn issue863_gap5_from_env_matches_executor_assoc() {
    // The associated form resolves against a caller-supplied
    // map — an empty one and a populated one — and must agree
    // with the executor's associated form on every shape,
    // because both call the one `executor::path` function.
    let envs = [HashMap::new(), issue863_gap5_populated_env()];
    for env in &envs {
        for shape in ISSUE863_GAP5_SHAPES {
            assert_eq!(
                Session::resolve_shell_path_from_env(shape, env),
                Executor::resolve_shell_path_from_env(shape, env),
                "from-env parity for {shape:?} with env {env:?}"
            );
        }
    }
}

#[test]
fn issue863_gap5_process_entries_match_executor_assoc() {
    // PATH-shaped inputs: one shell PATH entry resolved to
    // its native directories, Session face against the
    // executor's associated form, under both env shapes.
    let inputs = ["/usr/bin", "/mnt/d/tools", "bin", "/d/.", "D:/tools", ""];
    let envs = [HashMap::new(), issue863_gap5_populated_env()];
    for env in &envs {
        for input in inputs {
            assert_eq!(
                Session::resolve_shell_path_process_entries_from_env(input, env),
                Executor::resolve_shell_path_process_entries_from_env(input, env),
                "process-entries parity for {input:?} with env {env:?}"
            );
        }
    }
}

#[test]
fn issue863_gap5_display_path_matches_module_function() {
    // The display form is three-way pinned: the Session
    // associated face, the module function it delegates to,
    // and the executor's script-identity wrapper over the
    // same function must all spell a path identically.
    let session = issue863_gap5_session();
    let inputs = [
        "D:\\Users\\cmx",
        "D:/Users/cmx",
        "/c/Users/cmx",
        "\\\\?\\C:\\Users\\cmx",
        "//?/C:/Users/cmx",
        "/tmp",
        "relative/name",
        "",
    ];
    for input in inputs {
        let expected = crate::executor::shell_pwd_display_path(input);
        assert_eq!(
            Session::shell_pwd_display_path(input),
            expected,
            "display parity (module function) for {input:?}"
        );
        assert_eq!(
            session.executor().script_identity_display_path(input),
            expected,
            "display parity (executor wrapper) for {input:?}"
        );
    }
}

// ---------------------------------------------------------------
// niubash#863 GAP-6: the `&self` variable read faces — the
// full-table snapshot (`environment_full`) and the single-value
// probe (`variable_value`). Until GAP-6 the contract's variable
// reads were `&mut`-shaped (the variables view) or exported-only
// (`environment()`), so `&self` host methods read the table
// through the tier-C seam: `executor().env_vars_snapshot()` for
// the full table (the process-PATH synchronization's conversion
// context) and `executor().get_env(name)` for the probes in
// prompt / title / mode code (ledger §2.2's retained-set note
// counts both). The pins are parity pins against those seam
// reads, plus a recorded divergence map: `variable_value` is
// the table's STORED string, while the variables view's
// `resolved_value` is the `$name` expansion read — the two
// agree on plain shapes and differ exactly where expansion
// semantics live (dynamic getters, nameref resolution, array
// element-0). The face is defined to match the seam read it
// replaces (`get_env`); the divergence pins below record both
// readings per shape so the difference is a documented fact,
// not a silent choice.
// ---------------------------------------------------------------

fn issue863_gap6_session() -> Session {
    Session::builder().build().expect("session builds")
}

pub(super) fn issue863_gap6_run(session: &mut Session, source: &str) {
    let outcome = session.run(source, &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

/// One session carrying every shape the parity matrix reads:
/// plain and empty scalars, an exported scalar, an indexed
/// array (plus empty-element-0 and empty forms), an associative
/// array, an integer-attribute scalar, a readonly scalar, and
/// a nameref with its target.
fn issue863_gap6_populated_session() -> Session {
    let mut session = issue863_gap6_session();
    for line in [
        "GAP6_PLAIN=alpha",
        "GAP6_EMPTY=",
        "export GAP6_EXPORTED=beta",
        "GAP6_ARR=(aa bb cc)",
        "GAP6_ARR0=('' bb)",
        "GAP6_ARR_EMPTY=()",
        "declare -A GAP6_ASSOC=([k1]=v1 [k2]=v2)",
        "declare -i GAP6_INT=41+1",
        "declare -r GAP6_RO=locked",
        "GAP6_TARGET=hello_target",
        "declare -n GAP6_REF=GAP6_TARGET",
    ] {
        issue863_gap6_run(&mut session, line);
    }
    session
}

/// The executor truth, in the faces' presentation: the
/// snapshot map's items, sorted by name.
fn issue863_gap6_executor_env(session: &Session) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> =
        session.executor().env_vars_snapshot().into_iter().collect();
    env.sort();
    env
}

fn issue863_gap6_env_get<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn issue863_gap6_environment_full_matches_snapshot_and_view() {
    let session = issue863_gap6_populated_session();
    // The face is `&self`: a shared reference is all a host
    // consumer ever holds.
    let shared: &Session = &session;
    let full = shared.environment_full();
    // Byte-identical to the tier-C snapshot it replaces, in
    // the sorted presentation.
    assert_eq!(full, issue863_gap6_executor_env(shared));
    // And to the GAP-4 completion view's env component: one
    // source (the shared `full_env_sorted` rendering over the
    // executor's snapshot), so the readings cannot disagree.
    assert_eq!(full, shared.completion_view().env);
    // The populated shapes are all in the table, exported or
    // not — that width is the face's reason to exist.
    for name in [
        "GAP6_PLAIN",
        "GAP6_EMPTY",
        "GAP6_EXPORTED",
        "GAP6_ARR",
        "GAP6_ASSOC",
        "GAP6_INT",
        "GAP6_RO",
    ] {
        assert!(
            issue863_gap6_env_get(&full, name).is_some(),
            "full table carries {name}"
        );
    }
    assert_eq!(issue863_gap6_env_get(&full, "GAP6_PLAIN"), Some("alpha"));
    assert_eq!(issue863_gap6_env_get(&full, "GAP6_INT"), Some("42"));
    // The attribute pseudo-entries ride the snapshot: the
    // exported rendering names the exported variable, the
    // readonly rendering names the readonly one.
    let exported = issue863_gap6_env_get(&full, "__RUBASH_EXPORTED_VARS")
        .expect("exported pseudo-entry present");
    assert!(
        exported.split('\u{1f}').any(|name| name == "GAP6_EXPORTED"),
        "exported rendering names GAP6_EXPORTED: {exported:?}"
    );
    let readonly = issue863_gap6_env_get(&full, "__RUBASH_READONLY_VARS")
        .expect("readonly pseudo-entry present");
    assert!(
        readonly.split('\u{1f}').any(|name| name == "GAP6_RO"),
        "readonly rendering names GAP6_RO: {readonly:?}"
    );
}

#[test]
fn issue863_gap6_environment_is_the_exported_subset_of_full() {
    let session = issue863_gap6_populated_session();
    let full = session.environment_full();
    let exported = session.environment();
    // Every exported pair appears in the full table with the
    // same value — `environment()` is a strict subset
    // statement about `environment_full()`.
    for (name, value) in &exported {
        assert_eq!(
            issue863_gap6_env_get(&full, name),
            Some(value.as_str()),
            "exported {name} appears in the full table with its value"
        );
    }
    // The subset is strict in exactly the designed place: an
    // unexported variable is in the full table and absent
    // from the exported subset, while an exported one is in
    // both.
    assert_eq!(issue863_gap6_env_get(&full, "GAP6_PLAIN"), Some("alpha"));
    assert!(
        !exported.iter().any(|(name, _)| name == "GAP6_PLAIN"),
        "unexported GAP6_PLAIN is absent from environment()"
    );
    assert_eq!(
        issue863_gap6_env_get(&exported, "GAP6_EXPORTED"),
        Some("beta")
    );
}

#[test]
fn issue863_gap6_variable_value_matches_get_env_matrix() {
    let session = issue863_gap6_populated_session();
    // Both reads are `&self`; parity is asserted through one
    // shared reference, the only handle a host probe holds.
    let shared: &Session = &session;
    for name in [
        // The populated shapes.
        "GAP6_PLAIN",
        "GAP6_EMPTY",
        "GAP6_EXPORTED",
        "GAP6_ARR",
        "GAP6_ARR0",
        "GAP6_ARR_EMPTY",
        "GAP6_ASSOC",
        "GAP6_INT",
        "GAP6_RO",
        "GAP6_TARGET",
        "GAP6_REF",
        // Unset, and the names `&self` host methods probe.
        "GAP6_NEVER_SET",
        "PS1",
        "PWD",
        "SHELLOPTS",
        // Dynamic names: parity with the seam read is None on
        // both sides (see the divergence pin for the other
        // reading).
        "RANDOM",
        "SECONDS",
        "BASHPID",
    ] {
        assert_eq!(
            shared.variable_value(name),
            shared.executor().get_env(name).map(str::to_string),
            "variable_value parity with get_env for {name}"
        );
    }
    // Spot values, so the matrix is not only self-referential.
    assert_eq!(
        shared.variable_value("GAP6_PLAIN"),
        Some("alpha".to_string())
    );
    assert_eq!(shared.variable_value("GAP6_EMPTY"), Some(String::new()));
    assert_eq!(shared.variable_value("GAP6_INT"), Some("42".to_string()));
    assert_eq!(shared.variable_value("GAP6_RO"), Some("locked".to_string()));
    assert_eq!(shared.variable_value("GAP6_NEVER_SET"), None);
}

#[test]
fn issue863_gap6_variable_value_agrees_with_resolved_on_plain_shapes() {
    let mut session = issue863_gap6_populated_session();
    // On shapes with no expansion semantics in play, the
    // stored read and the `$name` read are the same read —
    // including the associative rendering and the empty
    // array's stored rendering, which the expansion read
    // falls through to.
    for name in [
        "GAP6_PLAIN",
        "GAP6_EMPTY",
        "GAP6_EXPORTED",
        "GAP6_ASSOC",
        "GAP6_ARR_EMPTY",
        "GAP6_INT",
        "GAP6_RO",
        "GAP6_NEVER_SET",
        "PWD",
    ] {
        assert_eq!(
            session.variable_value(name),
            session.variables().resolved_value(name),
            "stored and resolved readings agree for {name}"
        );
    }
}

#[test]
fn issue863_gap6_readings_diverge_exactly_at_expansion_semantics() {
    let mut session = issue863_gap6_populated_session();
    // Nameref: the table stores the target NAME; the
    // expansion read follows the reference.
    assert_eq!(
        session.variable_value("GAP6_REF"),
        Some("GAP6_TARGET".to_string())
    );
    assert_eq!(
        session.variables().resolved_value("GAP6_REF"),
        Some("hello_target".to_string())
    );
    // Indexed arrays: the table stores the compound rendering
    // (the carrier-prefixed snapshot string); the expansion
    // read yields element 0 — including the empty-element-0
    // form.
    assert_eq!(
        session.variable_value("GAP6_ARR"),
        session.executor().get_env("GAP6_ARR").map(str::to_string)
    );
    assert_eq!(
        session.variables().resolved_value("GAP6_ARR"),
        Some("aa".to_string())
    );
    assert_ne!(
        session.variable_value("GAP6_ARR"),
        session.variables().resolved_value("GAP6_ARR")
    );
    assert_eq!(
        session.variables().resolved_value("GAP6_ARR0"),
        Some(String::new())
    );
    // Dynamic parameters: nothing is stored under the name,
    // so the stored read is None; the expansion read computes
    // the value (a digit string for each of these).
    for name in ["RANDOM", "SECONDS", "BASHPID"] {
        assert_eq!(session.variable_value(name), None, "stored read of {name}");
        let resolved = session
            .variables()
            .resolved_value(name)
            .unwrap_or_else(|| panic!("resolved read of {name} is computed"));
        assert!(
            !resolved.is_empty() && resolved.bytes().all(|b| b.is_ascii_digit()),
            "resolved read of {name} is a digit string: {resolved:?}"
        );
    }
}

#[test]
fn issue863_gap6_faces_read_live_state() {
    let mut session = issue863_gap6_session();
    // Neither face is a cache: a set, a change and an unset
    // between reads are all visible in the second read, in
    // both faces (and in the completion view's env, the third
    // reading of the same source).
    assert_eq!(session.variable_value("GAP6_LIVE"), None);
    assert!(issue863_gap6_env_get(&session.environment_full(), "GAP6_LIVE").is_none());

    issue863_gap6_run(&mut session, "GAP6_LIVE=first");
    assert_eq!(
        session.variable_value("GAP6_LIVE"),
        Some("first".to_string())
    );
    assert_eq!(
        issue863_gap6_env_get(&session.environment_full(), "GAP6_LIVE"),
        Some("first")
    );
    assert_eq!(
        issue863_gap6_env_get(&session.completion_view().env, "GAP6_LIVE"),
        Some("first")
    );

    issue863_gap6_run(&mut session, "GAP6_LIVE=second");
    assert_eq!(
        session.variable_value("GAP6_LIVE"),
        Some("second".to_string())
    );
    assert_eq!(
        issue863_gap6_env_get(&session.environment_full(), "GAP6_LIVE"),
        Some("second")
    );

    issue863_gap6_run(&mut session, "unset GAP6_LIVE");
    assert_eq!(session.variable_value("GAP6_LIVE"), None);
    assert!(issue863_gap6_env_get(&session.environment_full(), "GAP6_LIVE").is_none());
}

// ---------------------------------------------------------------------------
// GAP-7 (niubash#863): the completion-bridge execution core.
// The contract shape decision is (b) — an explicit,
// reentrancy-aware guard object — over (a) a scoped `&self`
// context: an attempt EXECUTES (it runs compspec functions,
// captures COMPREPLY, mutates the governing-compspec copy
// through compopt, and lets function bodies write session
// state), and no `&self` context can own that without
// interior mutability across the whole executor; the read
// half already has `&self` faces. The first three pins are
// the prototype differential promoted verbatim: they measured
// current behavior before the guard landed and all three were
// already green — nested engine reads were live, the dark
// faces were host-side only (the scoped bridge's "no bridge"
// under nesting). The guard pins prove the new shape keeps
// them live through the guard.
// ---------------------------------------------------------------------------

/// Nested `compgen` inside a -F function reads live state: a
/// function defined during the outer attempt is visible to
/// the inner compgen.
#[test]
fn issue863_gap7_nested_compgen_sees_live_state() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "_f() { _gap7_inner_fn() { :; }; COMPREPLY=( $(compgen -A function -- _gap7) ); }; complete -F _f mycmd",
    );
    let outcome = session.complete_detailed("mycmd d", 7);
    assert_eq!(
        outcome
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        vec!["_gap7_inner_fn"],
        "inner compgen inside a -F function must see state created during the outer attempt"
    );
}

/// The bare-`compopt` window (RL_STATE_COMPLETING port)
/// survives an inner compgen run inside the -F function: the
/// window is an attempt property, not a single-resolution
/// property.
#[test]
fn issue863_gap7_compopt_window_survives_inner_compgen() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "_f() { compgen -W 'a b' -- \"$2\" > /dev/null; compopt -o nospace; COMPREPLY=(zz); }; complete -F _f mycmd",
    );
    let outcome = session.complete_detailed("mycmd zz", 8);
    assert_eq!(
        outcome
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        vec!["zz"]
    );
    assert!(
        outcome.policy.suppress_append,
        "bare compopt after an inner compgen must still reach the policy"
    );
}

/// Nested dynamic resolution integrity: an inner `compgen -F`
/// run inside the outer -F function must not clobber the
/// outer attempt's governing-compspec copy, and the inner
/// function's side effects persist.
#[test]
fn issue863_gap7_nested_dynamic_resolution_keeps_outer_copy() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "_g() { GAP7_INNER_SEEN=1; COMPREPLY=(inner_done); }; _f() { compgen -F _g -- x > /dev/null; compopt -o nospace; COMPREPLY=(outer_done); }; complete -F _f mycmd",
    );
    let outcome = session.complete_detailed("mycmd ou", 8);
    assert_eq!(
        outcome
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        vec!["outer_done"],
        "the outer function's COMPREPLY wins; the inner compgen output was captured aside"
    );
    assert!(
        outcome.policy.suppress_append,
        "outer compopt after nested dynamic resolution must reach the outer policy"
    );
    assert_eq!(
        session.variable_value("GAP7_INNER_SEEN"),
        Some("1".to_string()),
        "the inner completion function's side effects persist"
    );
}

/// Availability probe under nesting, through the guard: the
/// -F function registers a spec and runs `complete -p`
/// DURING the in-flight attempt; the guard's `&self` reads
/// afterwards observe the registration live — never dark.
#[test]
fn issue863_gap7_guard_attempt_reads_live_state() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "_f() { complete -F _g othercmd; RESULT=$(complete -p othercmd); COMPREPLY=(x); }; complete -F _f mycmd",
    );
    let mut attempt = session.begin_completion_attempt();
    assert!(!attempt.session().has_compspec("othercmd"));
    let outcome = attempt.complete_detailed("mycmd x", 7);
    assert_eq!(
        outcome
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        vec!["x"]
    );
    assert!(attempt.session().has_compspec("othercmd"));
    let result = attempt
        .session()
        .variable_value("RESULT")
        .unwrap_or_else(|| panic!("the in-flight complete -p capture persisted"));
    assert!(
        result.contains("othercmd") && result.contains("_g"),
        "the in-flight availability probe saw the just-registered spec: {result:?}"
    );
}

/// rubash#2856 (B5-11): the position-aware compspec gate
/// `Session::has_compspec_at` agrees with the generation path on
/// the shapes the command-name form cannot name — the `-E` empty
/// line (no command), the `-I` initial word (the command being
/// completed), and the whitespace-line corners (W1/W2/W3). The
/// position-blind `has_compspec` stays (Q-E): an `-I`-only
/// registration still opens it.
#[test]
fn issue2856_b511_session_has_compspec_at() {
    let mut session = issue863_gap6_session();
    // Nothing registered: the gate stays shut everywhere.
    assert!(!session.has_compspec_at("", 0));
    assert!(!session.has_compspec_at("   ", 3));
    assert!(!session.has_compspec_at("d", 1));
    issue863_gap6_run(
        &mut session,
        "complete -E -W 'eone etwo'; complete -I -W 'ione itwo'; complete -D -W 'dalpha dbeta'",
    );
    // Empty line: -E governs (b01/b05); the -I fallback (W3) is
    // covered by the Executor pins.
    assert!(session.has_compspec_at("", 0));
    // Whitespace line at end-of-line: -E never governs (W1/b09) —
    // no -I-free shape governs here because -I IS registered, so
    // the -I arm answers instead.
    assert!(session.has_compspec_at("   ", 3));
    // Column 0 ahead of the name: -E governs (W2/b11/b15).
    assert!(session.has_compspec_at("   ls", 0));
    assert!(session.has_compspec_at("   ", 0));
    // Command word: -I governs, -D never does (b02/b06).
    assert!(session.has_compspec_at("i", 1));
    // Argument word: -D governs (b07).
    assert!(session.has_compspec_at("zzcmd d", 6));
    // Separator-followed position: -I governs (arm 8).
    assert!(session.has_compspec_at("echo hi; ", 9));
    // The position-blind face is kept (Q-E) and still counts -I.
    assert!(session.has_compspec("git"));
    assert!(session.has_compspec("zzcmd"));
}

#[test]
fn issue2856_b511_session_gate_d_only_never_governs_command_word() {
    // Q-D through the Session face: with only -D registered, no
    // command-word position opens the gate.
    let mut session = issue863_gap6_session();
    issue863_gap6_run(&mut session, "complete -D -W 'dalpha dbeta'");
    assert!(!session.has_compspec_at("d", 1), "b04");
    assert!(!session.has_compspec_at("d", 0), "b16");
    // The empty line still opens it (-D fallback, b03).
    assert!(session.has_compspec_at("", 0));
    // But a whitespace line at end-of-line does not (W1/b09:
    // no -I registered, so nothing governs).
    assert!(!session.has_compspec_at("   ", 3));
}

/// Best-effort cleanup for the #2859 pins: kill every background job
/// this pin started and reap it, so no `sleep 30` outlives the pin.
/// The result is ignored — a missing jobspec errors harmlessly.
fn issue2859_jobs_face_cleanup(session: &mut Session) {
    let _ = session.run(
        "kill %1 %2 %3 2>/dev/null; wait 2>/dev/null",
        &RunOptions::new(),
    );
}

/// rubash#2859 Q-B rule (a), background Running: one `sleep 30 &`
/// counts 1; after `kill` + `wait` it counts 0 (P-J1 j1a/j1e).
#[test]
fn issue2859_jobs_face_background_running_counts() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(&mut session, "sleep 30 &");
    assert_eq!(session.background_job_count(), 1);
    issue2859_jobs_face_cleanup(&mut session);
    assert_eq!(
        session.background_job_count(),
        0,
        "killed + reaped job leaves the count"
    );
}

/// Two background Running jobs count 2 (P-J1 j1a).
#[test]
fn issue2859_jobs_face_two_background_jobs_count() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(&mut session, "sleep 30 &");
    issue863_gap6_run(&mut session, "sleep 31 &");
    assert_eq!(session.background_job_count(), 2);
    issue2859_jobs_face_cleanup(&mut session);
    assert_eq!(session.background_job_count(), 0);
}

/// A reaped job does not count (P-J1 j1c), and repeated reads do not
/// flicker (P-J3): `sleep 0.1 &` dies while the foreground `sleep 0.5`
/// runs; the `:` boundary refresh reaps it, so the face reads 0 and
/// stays 0 — a completed job never counts whether or not the cleanup
/// below has deleted its entry yet.
#[test]
fn issue2859_jobs_face_reaped_job_does_not_count() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(&mut session, "sleep 0.1 &");
    // Under heavy parallel CI load (notably macOS), the background
    // `sleep 0.1` child can take longer than a fixed 0.5s window to
    // spawn and exit. Poll with `:` (boundary refresh, no explicit
    // `wait`) until the child exits and is reaped, then assert repeated
    // reads stay 0 without flickering.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        issue863_gap6_run(&mut session, ":");
        if session.background_job_count() == 0 || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(session.background_job_count(), 0);
    assert_eq!(session.background_job_count(), 0);
    assert_eq!(session.background_job_count(), 0);
}

/// A disowned job does not count (P-J1 j1d): `disown` deletes the
/// table entry (GNU jobs.c delete_job).
#[test]
fn issue2859_jobs_face_disowned_job_does_not_count() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(&mut session, "sleep 30 &");
    assert_eq!(session.background_job_count(), 1);
    issue863_gap6_run(&mut session, "disown");
    assert_eq!(session.background_job_count(), 0);
}

/// A ^Z-stopped job counts (P-J1 j1b): the stop path flips the job
/// to `background = true`, so rule (a) includes it while Stopped
/// and while Running again after CONT.
#[test]
fn issue2859_jobs_face_stopped_job_counts() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(&mut session, "sleep 30 &");
    assert_eq!(session.background_job_count(), 1);
    issue863_gap6_run(&mut session, "kill -STOP %1");
    // The intervening builtin is the observation event that applies
    // the deferred Stopped mark (rubash#1494).
    issue863_gap6_run(&mut session, ":");
    assert_eq!(
        session.background_job_count(),
        1,
        "stopped background job still counts"
    );
    issue863_gap6_run(&mut session, "kill -CONT %1");
    issue863_gap6_run(&mut session, ":");
    assert_eq!(session.background_job_count(), 1);
    issue2859_jobs_face_cleanup(&mut session);
    assert_eq!(session.background_job_count(), 0);
}

/// A process-substitution child never counts: it lives in
/// `background_children` only (GNU keeps procsub children off `jobs`,
/// jobs.c procsub_add), so rule (a) — table entries only — excludes
/// it. This pins the rejection of rule (b).
#[test]
fn issue2859_jobs_face_procsub_child_does_not_count() {
    let mut session = issue863_gap6_session();
    assert_eq!(session.background_job_count(), 0);
    issue863_gap6_run(&mut session, ": <(true)");
    assert_eq!(
        session.background_job_count(),
        0,
        "procsub child is not a table entry"
    );
}

/// rubash#3292: the cell needs a real rubash binary for its `<(`
/// child, and a lib-only run (`cargo test --lib`) on a fresh target
/// builds none — so fail fast naming the precondition instead of
/// letting the spawn fall back to the lib-test binary, which
/// rejects `-c` with a misleading error.
pub(super) fn issue2875_require_rubash_binary() {
    let binary_name = if cfg!(windows) {
        "rubash.exe"
    } else {
        "rubash"
    };
    let env_arm = crate::executor::test_rubash_binary_from_env();
    let exe_arm = crate::executor::test_rubash_binary_from_current_exe();
    let current = std::env::current_exe().ok();
    let resolved = env_arm
        .clone()
        .or(exe_arm.clone())
        .or_else(|| current.clone());
    let is_rubash = resolved
        .as_ref()
        .is_some_and(|path| path.file_name().and_then(|name| name.to_str()) == Some(binary_name));
    assert!(
        is_rubash,
        "issue2875 precondition (rubash#3292): no rubash binary found — on a fresh target run `cargo build --locked --bin rubash` first, or run the full `cargo test` so cargo builds the bin; otherwise the `<(` child falls back to the lib-test binary, which rejects `-c`.\n\
         diagnostics: CARGO_BIN_EXE_rubash={:?} env_arm={:?} exe_arm={:?} current_exe={:?} resolved={:?}",
        std::env::var_os("CARGO_BIN_EXE_rubash"),
        env_arm,
        exe_arm,
        current,
        resolved,
    );
}

#[test]
/// rubash#2875: an input process-substitution child must be a real
/// rubash shell, not the lib-test binary. The `<(` spawn resolved
/// its exe as `CARGO_BIN_EXE_rubash` -> `current_exe()` with no
/// `test_rubash_binary_from_current_exe()` fallback (unlike the
/// `>(...)` sibling and the compound_exec spawns), so under
/// `cargo test --lib` the child was the test binary invoked with
/// `-c`: it printed `error: Unrecognized option: 'c'` and wrote
/// nothing to the pipe, so the body never ran. With the fallback
/// the child is the real rubash binary and the body executes.
fn issue2875_input_procsub_child_runs_as_rubash_shell() {
    issue2875_require_rubash_binary();
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "read ISSUE2875_OUT < <(printf 'hello2875\\n')",
    );
    assert_eq!(
        session.variable_value("ISSUE2875_OUT"),
        Some("hello2875".to_string()),
        "input-procsub child must execute its body as a shell"
    );
}

/// Sequential attempts through one guard share live state:
/// the inner attempt resolves a compspec the outer
/// attempt's function registered; after the guard drops, the
/// completion window is closed (bare `compopt` errors).
#[test]
fn issue863_gap7_guard_sequential_attempts_share_live_state() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "_f() { complete -W 'q1 q2' othercmd; COMPREPLY=(x); }; complete -F _f mycmd",
    );
    let mut attempt = session.begin_completion_attempt();
    let outer = attempt.complete_detailed("mycmd x", 7);
    assert_eq!(
        outer
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        vec!["x"]
    );
    let inner = attempt.complete_detailed("othercmd q", 10);
    assert_eq!(
        inner
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        vec!["q1", "q2"],
        "the inner attempt through the same guard resolves the spec the outer attempt registered"
    );
    let outcome = session.run("compopt", &RunOptions::new()).expect("run");
    assert_eq!(
        outcome.status, 1,
        "bare compopt outside any attempt errors once the guard has dropped"
    );
}

/// Widget/compdef callback through the guard: the function
/// runs with its temporary bindings (the NIU_COMP_WORDS /
/// NIU_COMP_CWORD injection shape), its `compgen` reads live
/// state, and the temporary bindings are restored after.
#[test]
fn issue863_gap7_guard_widget_callback_runs_compgen_live() {
    let mut session = issue863_gap6_session();
    issue863_gap6_run(
        &mut session,
        "wfun() { OUT=$(compgen -W 'w1 w2' -- w); WSEEN=$NIU_COMP_WORDS; }",
    );
    let mut attempt = session.begin_completion_attempt();
    let status = attempt
        .call_function_with_env(
            "wfun",
            ["a"],
            [("NIU_COMP_WORDS", "mycmd w"), ("NIU_COMP_CWORD", "1")],
        )
        .expect("widget callback runs");
    assert_eq!(status, 0);
    let out = attempt
        .session()
        .variable_value("OUT")
        .unwrap_or_else(|| panic!("the callback's compgen capture persisted"));
    assert!(
        out.contains("w1") && out.contains("w2"),
        "compgen inside the callback read live state: {out:?}"
    );
    assert_eq!(
        attempt.session().variable_value("WSEEN"),
        Some("mycmd w".to_string())
    );
    assert_eq!(
        attempt.session().variable_value("NIU_COMP_WORDS"),
        None,
        "the temporary binding is restored after the callback"
    );
}

// ----------------------------------------------------------------
// GAP-8 (niubash#863): the finish guard — `Session::begin_finish`
// decomposes the one finish pass around the host's interleaved
// duties. GNU anchors: exit_shell's single funnel (shell.c:985)
// with the trap at shell.c:1000-1002 BEFORE the history save at
// shell.c:1007-1009 (the captain's D1 adjudication);
// run_exit_trap's override pair (trap.c:1075-1081);
// maybe_save_shell_history reading HISTFILE/HISTFILESIZE at the
// write (bashhist.c:488-530).

use crate::api::finish::{FinishDuties, SessionHistoryWrite};

pub(super) fn issue863_gap8_session() -> Session {
    Session::builder().build().expect("session builds")
}

fn issue863_gap8_run(session: &mut Session, source: &str) {
    let outcome = session.run(source, &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

#[test]
fn issue863_gap8_finish_trap_step_observes_pending_status() {
    let dir = temp_dir("gap8-pending");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(
        &mut session,
        &format!(
            "trap 'echo \"saw=$?\" > \"{}/trap_saw\"' EXIT",
            dir.display()
        ),
    );
    // The session's own last status is 0 (the trap registration
    // succeeded). The guard's pending status is a caller-supplied
    // VALUE — the trap must observe 41, not the executor's 0.
    // This is the contract the host's set_last_status injection
    // into a consuming close used to fake.
    let mut finish = session.begin_finish(41);
    assert_eq!(finish.run_exit_trap(), 41);
    assert_eq!(read(&dir, "trap_saw"), "saw=41\n");
}

#[test]
fn issue863_gap8_finish_trap_exit_overrides_pending_status() {
    // The trap.c:1075-1076 arm: an explicit `exit` inside the
    // action makes the result.
    let mut session = issue863_gap8_session();
    issue863_gap8_run(&mut session, "trap 'exit 7' EXIT");
    let mut finish = session.begin_finish(3);
    let outcome = finish.finish_all();
    assert_eq!(outcome.status, 7);
    assert!(outcome.trap_ran);
    assert!(outcome.duties_run);
    drop(session);

    // The trap.c:1081 arm: plain completion keeps the pending
    // status — the action's own last-command status (0 here)
    // does not override.
    let mut session = issue863_gap8_session();
    issue863_gap8_run(&mut session, "trap 'true' EXIT");
    let mut finish = session.begin_finish(3);
    let outcome = finish.finish_all();
    assert_eq!(outcome.status, 3);
    assert!(outcome.trap_ran);
}

#[test]
fn issue863_gap8_finish_trap_runs_once_across_entries() {
    let dir = temp_dir("gap8-once");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(
        &mut session,
        &format!("trap 'echo fired >> \"{}/fires\"' EXIT", dir.display()),
    );
    {
        let mut finish = session.begin_finish(5);
        assert_eq!(finish.run_exit_trap(), 5);
        let outcome = finish.finish_all();
        assert!(outcome.trap_ran);
        assert_eq!(outcome.status, 5);
    }
    // A second guard over the same session re-enters the finish;
    // the action must not fire again (rubash#2212: the trap runs
    // once per exit), and the outcome says so as a value.
    {
        let mut finish = session.begin_finish(9);
        let outcome = finish.finish_all();
        assert!(!outcome.trap_ran, "the trap action must not fire twice");
        assert_eq!(outcome.status, 9);
    }
    // The consuming close is a third entry over the same finish;
    // still no second firing.
    let _ = session.close();
    assert_eq!(read(&dir, "fires"), "fired\n");
}

#[test]
fn issue863_gap8_finish_final_cwd_is_post_trap() {
    let dir = temp_dir("gap8-cwd");
    std::fs::create_dir_all(dir.join("sub")).expect("subdir");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(&mut session, &format!("cd \"{}\"", dir.display()));
    issue863_gap8_run(&mut session, "trap 'cd sub' EXIT");
    let mut finish = session.begin_finish(0);
    let before = finish.final_cwd();
    assert_ne!(
        before.file_name().and_then(|name| name.to_str()),
        Some("sub"),
        "pre-trap cwd is the session's own directory: {before:?}"
    );
    assert_eq!(finish.run_exit_trap(), 0);
    // The rubash#668 value as a face: the directory the trap
    // left behind, read while the guard holds the session —
    // no field-parking across a consuming close.
    let after = finish.final_cwd();
    assert_eq!(after, before.join("sub"));
    let outcome = finish.finish_all();
    assert_eq!(outcome.final_cwd, after);
}

#[test]
fn issue863_gap8_finish_after_exec_replacement_runs_no_trap() {
    let dir = temp_dir("gap8-exec");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(
        &mut session,
        &format!("trap 'echo fired > \"{}/fired\"' EXIT", dir.display()),
    );
    // A successful exec replaces the image — no exit path
    // exists for a finish to complete (builtins/exec.def ->
    // execute_cmd.c:6126 shell_execve; the trap flag is cleared
    // before it, trap.c:1440; rubash#1012). The finish over the
    // replaced session must report that no trap ran.
    let _ = session.run("exec true", &RunOptions::new());
    let mut finish = session.begin_finish(0);
    let outcome = finish.finish_all();
    assert!(!outcome.trap_ran);
    assert!(
        !dir.join("fired").exists(),
        "no exit trap fires after an exec replacement"
    );
}

#[test]
fn issue863_gap8_finish_order_history_write_observes_post_trap_state() {
    // D1, arm (a): the trap's HISTFILE edit governs the save —
    // the differential probe D shape (GNU: the session lines
    // land in the post-trap HISTFILE; the pre-trap file is
    // never written). shell.c:1000-1002 (trap) precedes
    // shell.c:1007-1009 (save); bashhist.c:488 reads HISTFILE
    // at the write.
    let dir = temp_dir("gap8-order-a");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(&mut session, "set -o history");
    issue863_gap8_run(
        &mut session,
        &format!("HISTFILE=\"{}/orig\"", dir.display()),
    );
    issue863_gap8_run(&mut session, "HISTFILESIZE=10000");
    issue863_gap8_run(&mut session, "history -s \"echo gap8-order-marker\"");
    issue863_gap8_run(
        &mut session,
        &format!("trap 'HISTFILE=\"{}/fromtrap\"' EXIT", dir.display()),
    );
    {
        let mut finish = session.begin_finish(0);
        let outcome = finish.finish_all();
        assert!(outcome.trap_ran);
        assert!(outcome.history_written);
    }
    assert!(
        read(&dir, "fromtrap").contains("gap8-order-marker"),
        "the save lands in the post-trap HISTFILE"
    );
    assert!(
        !dir.join("orig").exists(),
        "the save must not land in the pre-trap HISTFILE"
    );
    drop(session);

    // D1, arm (b): a history line the trap itself adds is in
    // the save (the differential probe E shape; GNU's file
    // carries the trap-added line because the save runs after
    // the trap).
    let dir = temp_dir("gap8-order-b");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(&mut session, "set -o history");
    issue863_gap8_run(
        &mut session,
        &format!("HISTFILE=\"{}/hist\"", dir.display()),
    );
    issue863_gap8_run(&mut session, "HISTFILESIZE=10000");
    issue863_gap8_run(&mut session, "history -s \"echo gap8-before-trap\"");
    issue863_gap8_run(
        &mut session,
        "trap 'history -s \"echo gap8-trap-added\"' EXIT",
    );
    {
        let mut finish = session.begin_finish(0);
        let outcome = finish.finish_all();
        assert!(outcome.history_written);
    }
    let saved = read(&dir, "hist");
    assert!(
        saved.contains("gap8-before-trap"),
        "the session line is saved: {saved:?}"
    );
    assert!(
        saved.contains("gap8-trap-added"),
        "the trap-added line is saved — the write observes post-trap state: {saved:?}"
    );
}

#[test]
fn issue863_gap8_finish_duties_without_history_step() {
    // The D3 shape: the interactive route's finish — trap step
    // and stream-end duties with the engine history step gated
    // OFF (the host's history is its own provider's store;
    // writing both double-writes, niu#642). The duties still
    // run: the persistent output procsub closes (its deferred
    // body receives the accumulated input, rubash#1336).
    let dir = temp_dir("gap8-duties");
    let mut session = issue863_gap8_session();
    issue863_gap8_run(&mut session, "set -o history");
    issue863_gap8_run(
        &mut session,
        &format!("HISTFILE=\"{}/hist\"", dir.display()),
    );
    issue863_gap8_run(&mut session, "HISTFILESIZE=10000");
    issue863_gap8_run(&mut session, "history -s \"echo gap8-duties-marker\"");
    issue863_gap8_run(
        &mut session,
        &format!("exec > >(cat > \"{}/procsub_out\")", dir.display()),
    );
    issue863_gap8_run(&mut session, "echo gap8-procsub-payload");
    let outcome = {
        let mut finish = session.begin_finish(0);
        finish.run_stream_end_duties(FinishDuties {
            history: SessionHistoryWrite::Skip,
        });
        finish.finish_all()
    };
    assert!(outcome.duties_run);
    assert!(
        !outcome.history_written,
        "the gated-off history step writes nothing"
    );
    assert!(
        !dir.join("hist").exists(),
        "gated-off duties must not write the history file"
    );
    assert_eq!(read(&dir, "procsub_out"), "gap8-procsub-payload\n");
}
