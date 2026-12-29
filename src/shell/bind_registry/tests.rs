use super::*;

fn xentry(keyseq: &str, command: &str) -> BindEntry {
    BindEntry {
        keyseq: keyseq.to_string(),
        kind: BindKind::Execute {
            command: command.to_string(),
        },
        keymap: None,
    }
}

#[test]
fn register_replaces_same_keyseq_and_bumps_generation() {
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-g", "one"));
    let gen = registry.generation;
    registry.register(xentry("\\C-g", "two"));
    assert_eq!(registry.entries.len(), 1);
    assert_eq!(registry.generation, gen + 1);
    match &registry.entries[0].kind {
        BindKind::Execute { command } => assert_eq!(command, "two"),
        other => panic!("unexpected kind: {other:?}"),
    }
}

#[test]
fn unbind_keyseq_removes_and_reports() {
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-g", "one"));
    assert!(registry.unbind_keyseq("\\C-g"));
    assert!(!registry.unbind_keyseq("\\C-g"));
    assert!(registry.entries.is_empty());
}

#[test]
fn unbind_function_only_touches_function_entries() {
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-g", "cmd"));
    registry.register(BindEntry {
        keyseq: "\\C-a".to_string(),
        kind: BindKind::Function {
            name: "beginning-of-line".to_string(),
        },
        keymap: None,
    });
    assert_eq!(registry.unbind_function("beginning-of-line"), 1);
    assert_eq!(registry.entries.len(), 1);
}

#[test]
fn entries_for_keymap_defaults_to_emacs_standard_and_folds_aliases() {
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-g", "default"));
    registry.register(BindEntry {
        keyseq: "\\C-i".to_string(),
        kind: BindKind::Execute {
            command: "vi-insert-only".to_string(),
        },
        keymap: Some("vi-insert".to_string()),
    });
    let names: Vec<_> = registry
        .entries_for_keymap(None)
        .map(|entry| entry.keyseq.as_str())
        .collect();
    assert_eq!(names, vec!["\\C-g"]);
    let vi_names: Vec<_> = registry
        .entries_for_keymap(Some("vi"))
        .map(|entry| entry.keyseq.as_str())
        .collect();
    assert!(vi_names.is_empty(), "vi alias must not match vi-insert");
    let viins_names: Vec<_> = registry
        .entries_for_keymap(Some("vi-insert"))
        .map(|entry| entry.keyseq.as_str())
        .collect();
    assert_eq!(viins_names, vec!["\\C-i"]);
}

#[test]
fn invoking_keyseqs_reports_gnu_defaults_in_scan_order() {
    // rubash#2338: the oracle's `bind -q backward-char` answer,
    // per keymap (hunt cases bd01/bd27/bd28).
    let registry = BindRegistry::default();
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\C-b", r"\eOD", r"\e[D"]
    );
    assert_eq!(
        registry.invoking_keyseqs("backward-char", Some("vi-insert")),
        vec![r"\eOD", r"\e[D"]
    );
    assert_eq!(
        registry.invoking_keyseqs("backward-char", Some("vi-command")),
        vec![r"\C-h", r"\eOD", r"\e[D", "h"]
    );
    assert_eq!(registry.invoking_keyseqs("yank", None), vec![r"\C-y"]);
    assert_eq!(
        registry.invoking_keyseqs("complete", None),
        vec![r"\C-i", r"\e\e"]
    );
}

#[test]
fn invoking_keyseqs_merges_session_bindings_in_scan_order() {
    // A session binding joins the list at its byte position; a
    // session binding for an existing default sequence shadows the
    // default (the sequence leaves the old function's list).
    let mut registry = BindRegistry::default();
    registry.register(BindEntry {
        keyseq: r"\ez".to_string(),
        kind: BindKind::Function {
            name: "backward-char".to_string(),
        },
        keymap: None,
    });
    registry.register(BindEntry {
        keyseq: r"\C-b".to_string(),
        kind: BindKind::Function {
            name: "forward-char".to_string(),
        },
        keymap: None,
    });
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\eOD", r"\e[D", r"\ez"]
    );
    assert_eq!(
        registry.invoking_keyseqs("forward-char", None),
        vec![r"\C-b", r"\C-f", r"\eOC", r"\e[C"]
    );
}

#[test]
fn unbind_keyseq_removes_default_bindings_too() {
    // rubash#2337 (hunt bd07): `bind -r "\C-b"` must delete the
    // DEFAULT binding, not just session entries — GNU's maps are
    // mutable (bind.def:390-427).
    let mut registry = BindRegistry::default();
    registry.unbind_keyseq_for_keymap(r"\C-b", None);
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\eOD", r"\e[D"]
    );
    // Other keymaps are untouched.
    assert_eq!(
        registry.invoking_keyseqs("backward-char", Some("vi-command")),
        vec![r"\C-h", r"\eOD", r"\e[D", "h"]
    );
    // Rebinding the sequence revives it.
    registry.register(BindEntry {
        keyseq: r"\C-b".to_string(),
        kind: BindKind::Function {
            name: "backward-char".to_string(),
        },
        keymap: None,
    });
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\C-b", r"\eOD", r"\e[D"]
    );
}

#[test]
fn unbind_function_removes_defaults_in_that_keymap_only() {
    // rubash#2337: `bind -u backward-char` deletes every default
    // sequence for the function in the current keymap
    // (bind.def:375-388); the vi-insert map keeps its own.
    let mut registry = BindRegistry::default();
    registry.unbind_function_for_keymap("backward-char", None);
    assert!(registry.invoking_keyseqs("backward-char", None).is_empty());
    assert_eq!(
        registry.invoking_keyseqs("backward-char", Some("vi-insert")),
        vec![r"\eOD", r"\e[D"]
    );
    // Scoped to vi: `bind -m vi-command -u backward-char`.
    registry.unbind_function_for_keymap("backward-char", Some("vi-command"));
    assert!(registry
        .invoking_keyseqs("backward-char", Some("vi"))
        .is_empty());
}

#[test]
fn invoking_keyseqs_follow_the_current_keymap() {
    // rubash#2386: with no -m, GNU's dumpers read the CURRENT
    // keymap (_rl_keymap). `set editing-mode vi` moves it to
    // vi-insert (sv_editmode, bind.c:2097), so the same query
    // answers from the vi-insert table.
    let mut registry = BindRegistry::default();
    registry.set_readline_variable("editing-mode", "vi");
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\eOD", r"\e[D"]
    );
    // The `keymap` variable selects the map directly (bind.c:2517),
    // and reads back under its canonical name (bind.c:3018).
    registry.set_readline_variable("keymap", "vi-command");
    assert_eq!(registry.variable_value("keymap"), Some("vi"));
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\C-h", r"\eOD", r"\e[D", "h"]
    );
    registry.set_readline_variable("editing-mode", "emacs");
    assert_eq!(
        registry.invoking_keyseqs("backward-char", None),
        vec![r"\C-b", r"\eOD", r"\e[D"]
    );
}

#[test]
fn registration_lands_in_the_keymap_current_at_bind_time() {
    // rubash#2386: rl_parse_and_bind writes into the current map;
    // the binding stays there when the mode later flips.
    let mut registry = BindRegistry::default();
    registry.set_readline_variable("editing-mode", "vi");
    registry.register(BindEntry {
        keyseq: r"\C-a".to_string(),
        kind: BindKind::Function {
            name: "kill-line".to_string(),
        },
        keymap: None,
    });
    assert_eq!(registry.entries[0].keymap.as_deref(), Some("vi-insert"));
    assert_eq!(registry.invoking_keyseqs("kill-line", None), vec![r"\C-a"]);
    // The emacs map is untouched by the vi registration: \C-a
    // still invokes beginning-of-line there (a contains check —
    // the exact list is the #2338 tables' business, not this
    // routing test's).
    assert!(registry
        .invoking_keyseqs("beginning-of-line", Some("emacs"))
        .iter()
        .any(|seq| seq == r"\C-a"));
    registry.set_readline_variable("editing-mode", "emacs");
    assert_eq!(registry.invoking_keyseqs("kill-line", None), vec![r"\C-k"]);
}

#[test]
fn removal_tombstone_stays_in_its_keymap_across_mode_flips() {
    // rubash#2386: `bind -r` in vi mode deletes from the vi-insert
    // map only; flipping back to emacs must not reinterpret the
    // tombstone as an emacs removal.
    let mut registry = BindRegistry::default();
    registry.set_readline_variable("editing-mode", "vi");
    registry.unbind_keyseq_for_keymap(r"\C-a", None);
    assert!(registry
        .invoking_keyseqs("self-insert", Some("vi-insert"))
        .iter()
        .all(|seq| seq != r"\C-a"));
    registry.set_readline_variable("editing-mode", "emacs");
    assert!(registry
        .invoking_keyseqs("beginning-of-line", None)
        .iter()
        .any(|seq| seq == r"\C-a"));
}

fn keymap_entry(keyseq: &str, target: &str, keymap: Option<&str>) -> BindEntry {
    BindEntry {
        keyseq: keyseq.to_string(),
        kind: BindKind::Keymap {
            name: target.to_string(),
        },
        keymap: keymap.map(str::to_string),
    }
}

fn function_entry(keyseq: &str, name: &str, keymap: Option<&str>) -> BindEntry {
    BindEntry {
        keyseq: keyseq.to_string(),
        kind: BindKind::Function {
            name: name.to_string(),
        },
        keymap: keymap.map(str::to_string),
    }
}

#[test]
fn prefix_meta_expands_the_target_keymap() {
    // rubash#2923: a Keymap registration composes the target
    // map's rows under its prefix and displaces the slot's
    // previous default (transpose-chars is gone, as in GNU).
    let mut registry = BindRegistry::default();
    registry.register(keymap_entry("\\C-t", "emacs-meta", None));
    assert_eq!(
        registry.invoking_keyseqs("transpose-words", None),
        vec![r"\C-tt", r"\et"]
    );
    assert!(registry
        .invoking_keyseqs("transpose-chars", None)
        .is_empty());
}

#[test]
fn function_at_a_keymap_slot_becomes_the_shared_fallback() {
    // rubash#2923: the fallback belongs to the target map, so
    // it lists at the default ESC prefix and at the session
    // prefix alike; unbinding at either prefix clears it and
    // leaves both maps bound.
    let mut registry = BindRegistry::default();
    registry.register(function_entry("\\e", "undo", None));
    assert!(matches!(
        registry.keymap_fallback("emacs-meta"),
        Some(BindKind::Function { name }) if name == "undo"
    ));
    registry.register(keymap_entry("\\C-t", "emacs-meta", None));
    assert_eq!(
        registry.invoking_keyseqs("undo", None),
        vec![r"\C-t", r"\C-x\C-u", r"\e", r"\C-_"]
    );
    registry.unbind_keyseq_for_keymap("\\C-t", None);
    assert_eq!(
        registry.invoking_keyseqs("undo", None),
        vec![r"\C-x\C-u", r"\C-_"]
    );
    assert_eq!(
        registry.invoking_keyseqs("transpose-words", None),
        vec![r"\C-tt", r"\et"]
    );
}

#[test]
fn keymap_bind_discards_the_slots_previous_function() {
    // rubash#2923: the ISKMAP assignment replaces the slot —
    // the function bound there first is not saved anywhere.
    let mut registry = BindRegistry::default();
    registry.register(function_entry("\\C-t", "undo", None));
    registry.register(keymap_entry("\\C-t", "emacs-meta", None));
    assert_eq!(
        registry.invoking_keyseqs("undo", None),
        vec![r"\C-x\C-u", r"\C-_"]
    );
    assert!(registry.keymap_fallback("emacs-meta").is_none());
}

#[test]
fn self_referential_keymap_expansion_terminates() {
    // rubash#2923: GNU crashes on this query; the visited-path
    // guard returns the finite rows.
    let mut registry = BindRegistry::default();
    registry.register(keymap_entry("\\C-t", "emacs-meta", Some("emacs-meta")));
    assert_eq!(
        registry.invoking_keyseqs("transpose-words", Some("emacs-meta")),
        vec!["t"]
    );
    assert_eq!(
        registry.invoking_keyseqs("transpose-words", None),
        vec![r"\et"]
    );
}

#[test]
fn canonical_keyseq_renders_translated_bytes_like_the_dumpers() {
    // _rl_get_keyname (lib/readline/bind.c:2580) forms, checked
    // against the spellings the #2606 probes pinned.
    assert_eq!(canonical_keyseq("\\C-u"), "\\C-u");
    assert_eq!(canonical_keyseq("\\C-U"), "\\C-u");
    assert_eq!(canonical_keyseq("\u{15}"), "\\C-u");
    assert_eq!(canonical_keyseq("\\d"), "\\C-?");
    assert_eq!(canonical_keyseq("\u{7f}"), "\\C-?");
    assert_eq!(canonical_keyseq("\\M-z"), "\\ez");
    assert_eq!(canonical_keyseq("\\ez"), "\\ez");
    assert_eq!(canonical_keyseq("\\C-@"), "\\C-@");
    assert_eq!(canonical_keyseq("\u{1c}"), "\\C-\\\\");
    assert_eq!(canonical_keyseq("\\e[D"), "\\e[D");
    // Idempotent: rendering a canonical form changes nothing.
    for spelling in [
        "\\C-u",
        "\\C-?",
        "\\ez",
        "\\C-\\\\",
        "\\e[D",
        "a",
        "\\C-x\\C-f",
    ] {
        assert_eq!(canonical_keyseq(&canonical_keyseq(spelling)), spelling);
    }
}

#[test]
fn default_table_spellings_are_canonical() {
    // The snapshot renders stored sequences through the
    // canonical rendering for presentation; the default
    // tables' spellings are GNU's own dump spellings, so each
    // must be a fixed point of the rendering — a row that
    // moved would mean the renderer disagrees with the
    // dumper forms the tables were transcribed from.
    for selector in KEYMAP_TABLE_SELECTORS {
        for (seq, _) in crate::builtins::bind::default_bindings_for_keymap(selector) {
            assert_eq!(canonical_keyseq(seq), *seq, "table row for {selector:?}");
        }
    }
}

#[test]
fn register_keys_identity_on_bytes_not_spelling() {
    // rubash#2606: "\C-u" and the raw-byte spelling are one
    // slot — the second registration replaces the first. The
    // stored form is the later registration's written form
    // (the bind view reports written forms verbatim,
    // niubash#863 GAP-3); identity never consults it.
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-u", "one"));
    registry.register(xentry("\u{15}", "two"));
    assert_eq!(registry.entries.len(), 1);
    assert_eq!(registry.entries[0].keyseq, "\u{15}");
    match &registry.entries[0].kind {
        BindKind::Execute { command } => assert_eq!(command, "two"),
        other => panic!("unexpected kind: {other:?}"),
    }
    // Removal by the other spelling removes the slot, and a
    // re-registration under the first spelling clears the
    // tombstone the removal recorded.
    assert!(registry.unbind_keyseq_for_keymap("\u{15}", None));
    assert!(registry.entries.is_empty());
    registry.register(xentry("\\C-u", "three"));
    assert!(!registry.is_removed("\\C-u", None));
    assert_eq!(registry.entries.len(), 1);
    // The snapshot (the `bind -X` face) presents the slot in
    // canonical form regardless of the stored spelling.
    registry.register(xentry("\u{15}", "four"));
    let snapshot = registry.snapshot();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].keyseq, "\\C-u");
}

/// The transport spelling of raw bytes: each byte rides a
/// raw-byte marker pair (RAW_BYTE_MARKER_*, src/executor/
/// markers.rs), which is the form a $'...' byte actually has
/// when it reaches the builtin (captain review of PR #3237 —
/// a bare "\u{15}" char was never the failing shape).
fn raw_pair_spelling(bytes: &[u8]) -> String {
    let escape =
        char::from_u32(crate::executor::markers::RAW_BYTE_MARKER_ESCAPE).expect("escape char");
    let mut spelling = String::new();
    for byte in bytes {
        spelling.push(escape);
        spelling.push(
            char::from_u32(crate::executor::markers::RAW_BYTE_MARKER_FIRST + u32::from(*byte))
                .expect("payload char"),
        );
    }
    spelling
}

#[test]
fn identity_folds_raw_byte_carrier_pairs() {
    // rubash#2606, captain rework: identity is computed on the
    // decoded byte string, so the pair-carried spellings of
    // 0x15 / 0x07 / 0x7f share the slots of "\C-u" / "\C-g" /
    // "\C-?", and a pair-carried high byte stands as the byte
    // itself (the folded [0xC3, 0xA9] is also the written
    // form é's identity — GNU's slot bytes either way).
    assert_eq!(keyseq_identity(&raw_pair_spelling(&[0x15])), vec![0x15]);
    assert_eq!(
        keyseq_identity(&raw_pair_spelling(&[0x15])),
        keyseq_identity("\\C-u")
    );
    assert_eq!(
        keyseq_identity(&raw_pair_spelling(&[0x07])),
        keyseq_identity("\\C-g")
    );
    assert_eq!(
        keyseq_identity(&raw_pair_spelling(&[0x7f])),
        keyseq_identity("\\C-?")
    );
    assert_eq!(
        keyseq_identity(&raw_pair_spelling(&[0xc3, 0xa9])),
        keyseq_identity("é")
    );
    assert_eq!(canonical_keyseq(&raw_pair_spelling(&[0x15])), "\\C-u");
}

#[test]
fn register_keys_identity_on_raw_pair_spelling() {
    // The pair-carried raw spelling replaces, is removed by
    // the backslash spelling, and its re-registration clears
    // the tombstone — the whole spelling family is one slot
    // (the PR #3237 head left these in parallel slots).
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-u", "one"));
    registry.register(xentry(&raw_pair_spelling(&[0x15]), "two"));
    assert_eq!(registry.entries.len(), 1);
    match &registry.entries[0].kind {
        BindKind::Execute { command } => assert_eq!(command, "two"),
        other => panic!("unexpected kind: {other:?}"),
    }
    assert!(registry.unbind_keyseq_for_keymap("\\C-u", None));
    assert!(registry.entries.is_empty());
    registry.register(xentry(&raw_pair_spelling(&[0x15]), "three"));
    assert!(!registry.is_removed("\\C-u", None));
    // Removal by the bare pair spelling removes a slot that
    // was registered under the backslash spelling.
    assert!(registry.unbind_keyseq_for_keymap(&raw_pair_spelling(&[0x15]), None));
    assert!(registry.entries.is_empty());
}

#[test]
fn listing_faces_render_canonical_spellings() {
    // rubash#2606: the invoking listing (`bind -q` / -p) and
    // the macro listing (`bind -s`) print the canonical
    // rendering of the byte identity — a function bound via
    // "\M-z" lists as "\ez", a macro bound under the pair-
    // carried raw spelling lists as "\C-u".
    let mut registry = BindRegistry::default();
    registry.register(BindEntry {
        keyseq: "\\M-z".to_string(),
        kind: BindKind::Function {
            name: "kill-whole-line".to_string(),
        },
        keymap: None,
    });
    let seqs = registry.invoking_keyseqs("kill-whole-line", None);
    assert!(seqs.contains(&"\\ez".to_string()), "got {seqs:?}");
    assert!(!seqs.iter().any(|seq| seq == "\\M-z"), "got {seqs:?}");
    registry.register(BindEntry {
        keyseq: raw_pair_spelling(&[0x15]),
        kind: BindKind::Macro {
            text: "text".to_string(),
        },
        keymap: None,
    });
    let macros = registry.macro_bindings(None);
    assert_eq!(macros, vec![("\\C-u".to_string(), "text".to_string())]);
}

#[test]
fn snapshot_lists_execute_entries_in_scan_order() {
    // rubash#3194: the snapshot (the `bind -X` face) presents
    // shell-command entries in translated-byte scan order, not
    // registration order; other kinds keep their positions.
    let mut registry = BindRegistry::default();
    registry.register(xentry("\\C-u", "u"));
    registry.register(BindEntry {
        keyseq: "\\C-t".to_string(),
        kind: BindKind::Macro {
            text: "m".to_string(),
        },
        keymap: None,
    });
    registry.register(xentry("\\C-g", "g"));
    registry.register(xentry("\\C-x\\C-f", "xf"));
    registry.register(xentry("\\C-x", "x"));
    let snapshot = registry.snapshot();
    let seqs: Vec<&str> = snapshot
        .iter()
        .filter(|entry| matches!(entry.kind, BindKind::Execute { .. }))
        .map(|entry| entry.keyseq.as_str())
        .collect();
    assert_eq!(seqs, vec!["\\C-g", "\\C-u", "\\C-x\\C-f", "\\C-x"]);
    // The stored order is untouched (registration order).
    let stored: Vec<&str> = registry
        .entries
        .iter()
        .map(|entry| entry.keyseq.as_str())
        .collect();
    assert_eq!(
        stored,
        vec!["\\C-u", "\\C-t", "\\C-g", "\\C-x\\C-f", "\\C-x"]
    );
}

#[test]
fn shared_handle_is_shared_across_clone() {
    let shared: SharedBindRegistry = Rc::new(RefCell::new(BindRegistry::default()));
    let cloned = shared.clone();
    shared.borrow_mut().register(xentry("\\C-g", "one"));
    assert_eq!(cloned.borrow().entries.len(), 1);
}
