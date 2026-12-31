use super::*;

fn table() -> VarTable {
    VarTable::default()
}

fn indexed_len(t: &VarTable) -> Option<usize> {
    t.indexed_view("a").map(|view| view.len())
}

#[test]
fn parsed_views_are_dropped_by_every_value_write() {
    let mut t = table();
    assert_eq!(indexed_len(&t), None);
    t.insert("a".into(), "(x y)".into());
    assert_eq!(indexed_len(&t), Some(2));
    t.insert("a".into(), "(x y z)".into());
    assert_eq!(indexed_len(&t), Some(3));
    t.get_mut("a").unwrap().replace_range(.., "(x)");
    assert_eq!(indexed_len(&t), Some(1));
    t.entry("a".into())
        .and_modify(|v| v.replace_range(.., "(p q)"));
    assert_eq!(indexed_len(&t), Some(2));
    t.retain(|_, value| {
        value.replace_range(.., "(p q r s)");
        true
    });
    assert_eq!(indexed_len(&t), Some(4));
    t.remove("a");
    assert_eq!(indexed_len(&t), None);
}

#[test]
fn parsed_views_do_not_outlive_the_boundary_they_were_read_in() {
    let mut t = table();
    t.insert("a".into(), "(x y)".into());
    let mark = t.open_boundary().boundary_mark().unwrap();
    t.insert("a".into(), "(x y z)".into());
    t.insert("m".into(), "([k]=1)".into());
    assert_eq!(indexed_len(&t), Some(3));
    assert!(t.assoc_view("m").is_some());
    t.roll_back(mark, |_, _, _| {});
    assert_eq!(indexed_len(&t), Some(2));
    assert!(t.assoc_view("m").is_none());
}

#[test]
fn one_element_edits_patch_the_view_and_leave_clones_alone() {
    let mut t = table();
    t.insert("a".into(), "([k]=1)".into());
    assert_eq!(t.assoc_view("a").unwrap().len(), 1);
    t.mark_canonical_array("a");
    let child = t.clone();
    assert!(!child.is_canonical_array("a"));
    let set = ElementEdit::SetAssoc {
        segment: "([j]=2)",
        replaced: false,
    };
    assert!(t.edit_element("a", set, |value| {
        value.replace_range(.., "([k]=1 [j]=2)");
        true
    }));
    assert!(t.is_canonical_array("a"));
    assert_eq!(t.parsed.borrow()["a"].assoc.as_ref().unwrap().len(), 2);
    assert_eq!(child.assoc_view("a").unwrap().len(), 1);
    let remove = ElementEdit::RemoveAssoc("k");
    assert!(t.edit_element("a", remove, |value| {
        value.replace_range(.., "([j]=2)");
        true
    }));
    assert_eq!(t.assoc_view("a").unwrap().len(), 1);
    // A second segment for a bound key ends the canonical form.
    let again = ElementEdit::SetAssoc {
        segment: "([j]=3)",
        replaced: false,
    };
    assert!(t.edit_element("a", again, |value| {
        value.replace_range(.., "([j]=2 [j]=3)");
        true
    }));
    assert!(!t.is_canonical_array("a"));
    assert_eq!(t.assoc_view("a").unwrap()["j"], "3");
    // A string that does not parse segment by segment is parsed afresh.
    t.insert("b".into(), "([k]=$'x' )".into());
    assert_eq!(t.assoc_view("b").unwrap().len(), 1);
    let set = ElementEdit::SetAssoc {
        segment: "([j]=2)",
        replaced: false,
    };
    assert!(t.edit_element("b", set, |_| true));
    assert!(t.parsed.borrow().get("b").is_none());
    t.get_mut("a").unwrap().replace_range(.., "()");
    assert_eq!(t.assoc_view("a").unwrap().len(), 0);
}

#[test]
fn parsed_views_are_per_name_and_not_shared_with_clones() {
    let mut t = table();
    t.insert("a".into(), "([k]=1 [0]=two [k]=3)".into());
    let view = t.assoc_view("a").unwrap();
    // Distinct keys, and where key "0" sits.
    assert_eq!(
        (view.len(), view.get("0").map(String::as_str)),
        (2, Some("two"))
    );
    // A write to another name keeps this view.
    t.insert("b".into(), "1".into());
    assert!(t.parsed.borrow().contains_key("a"));
    let mut child = t.clone();
    child.insert("a".into(), "([k]=1)".into());
    assert_eq!(child.assoc_view("a").unwrap().len(), 1);
    assert_eq!(t.assoc_view("a").unwrap().len(), 2);
}

#[test]
fn marker_append_preserves_duplicates_and_import_normalization() {
    let mut vars = table();
    let key = "__RUBASH_UNSTREAMED_FUNCTION_BODIES";
    for seed in [
        vec!["a", "b"],
        vec!["", "a", "", "b", ""],
        vec![""],
        vec!["a", "a"],
    ] {
        for name in ["", "a", "b", "new", "α"] {
            let old = seed.join(DATA_DOLLAR_STR);
            vars.values.insert(key.into(), old.clone());
            let expected = if seed.contains(&name) {
                old
            } else {
                let mut kept: Vec<_> = seed.iter().copied().filter(|s| !s.is_empty()).collect();
                kept.push(name);
                kept.join(DATA_DOLLAR_STR)
            };
            vars.string_append(key, name);
            assert_eq!(vars.values[key], expected);
        }
    }
}

#[test]
fn attr_roundtrip_and_flip_sync() {
    let mut t = table();
    t.mark_name(EXPORTED_VARS, "a");
    assert!(t.is_marked(EXPORTED_VARS, "a"));
    // Write-behind: the serialized string is not maintained per mark;
    // readers use is_marked/marked_names instead.
    assert!(!t.values.contains_key(EXPORTED_VARS));
    assert!(t.marked_names(EXPORTED_VARS).contains(&"a".to_string()));
    // No-op mark leaves everything alone.
    t.mark_name(EXPORTED_VARS, "a");
    assert!(!t.values.contains_key(EXPORTED_VARS));
    t.unmark_name(EXPORTED_VARS, "a");
    assert!(!t.is_marked(EXPORTED_VARS, "a"));
    assert!(t.marked_names(EXPORTED_VARS).is_empty());
    assert!(t.attr_of("a").is_empty());
}

#[test]
fn set_attrs_updates_flags_not_strings() {
    let mut t = table();
    t.mark_name(EXPORTED_VARS, "a");
    t.mark_name(READONLY_VARS, "a");
    let mut attrs = t.attr_of("a");
    attrs.integer = true;
    t.set_attrs("a", attrs);
    assert!(t.is_marked(INTEGER_VARS, "a"));
    assert!(t.is_marked(EXPORTED_VARS, "a"));
    assert!(t.is_marked(READONLY_VARS, "a"));
    // No serialized strings are written for attribute keys.
    assert!(!t.values.contains_key(INTEGER_VARS));
    // Restoring the previous set is a pure no-op.
    attrs.integer = false;
    t.set_attrs("a", attrs);
    assert!(!t.is_marked(INTEGER_VARS, "a"));
    assert_eq!(
        t.values.get(EXPORTED_VARS),
        None,
        "no exported string maintained"
    );
}

#[test]
fn from_values_imports_strings_into_flags() {
    let mut values = HashMap::new();
    values.insert(
        EXPORTED_VARS.to_string(),
        format!("x{sep}y", sep = DATA_DOLLAR),
    );
    values.insert(NAMEREF_VARS.to_string(), "z".to_string());
    let t = VarTable::from_values(values);
    assert!(t.is_marked(EXPORTED_VARS, "x"));
    assert!(t.is_marked(EXPORTED_VARS, "y"));
    assert!(t.is_marked(NAMEREF_VARS, "z"));
    assert!(!t.is_marked(EXPORTED_VARS, "z"));
    // Non-attribute keys keep working through the same helpers.
    assert!(!t.string_is_marked("__RUBASH_EXPORTED_FUNCTIONS", "f"));
}

#[test]
fn non_attribute_keys_stay_string_only() {
    let mut t = table();
    t.mark_name("__RUBASH_EXPORTED_FUNCTIONS", "fn");
    assert!(t.is_marked("__RUBASH_EXPORTED_FUNCTIONS", "fn"));
    assert!(t.attr_of("fn").is_empty());
    t.unmark_name("__RUBASH_EXPORTED_FUNCTIONS", "fn");
    assert!(!t.is_marked("__RUBASH_EXPORTED_FUNCTIONS", "fn"));
}

#[test]
fn replace_attr_list_rebuilds_both_forms() {
    let mut t = table();
    t.mark_name(EXPORTED_VARS, "a");
    t.mark_name(EXPORTED_VARS, "b");
    t.replace_attr_list(EXPORTED_VARS, ["b", "c"]);
    assert!(!t.is_marked(EXPORTED_VARS, "a"));
    assert!(t.is_marked(EXPORTED_VARS, "b"));
    assert!(t.is_marked(EXPORTED_VARS, "c"));
    assert_eq!(
        t.values.get(EXPORTED_VARS).map(String::as_str),
        Some(format!("b{sep}c", sep = DATA_DOLLAR).as_str())
    );
    t.replace_attr_list(EXPORTED_VARS, Vec::<&str>::new());
    assert!(!t.values.contains_key(EXPORTED_VARS));
    assert!(!t.is_marked(EXPORTED_VARS, "b"));
}

#[test]
fn values_still_reachable_through_deref() {
    let mut t = table();
    t.insert("PATH".to_string(), "/bin".to_string());
    assert_eq!(t.get("PATH").map(String::as_str), Some("/bin"));
    t.remove("PATH");
    assert!(t.get("PATH").is_none());
}

#[test]
fn dirty_flag_mark_clear_cycle() {
    let mut t = table();
    assert!(!t.array_cells_dirty());
    t.mark_array_cells_dirty();
    assert!(t.array_cells_dirty());
    t.clear_array_cells_dirty();
    assert!(!t.array_cells_dirty());
}

#[test]
fn attr_flag_ops_do_not_touch_dirty_bit() {
    let mut t = table();
    // Attribute writes on a clean table leave it clean.
    t.mark_name(EXPORTED_VARS, "a");
    t.unmark_name(EXPORTED_VARS, "a");
    t.set_attrs("a", t.attr_of("a"));
    t.remove_unset_marks("a");
    assert!(!t.is_marked(EXPORTED_VARS, "a"));
    assert!(!t.array_cells_dirty());
    // The same writes on a dirty table leave it dirty.
    t.mark_name(READONLY_VARS, "b");
    t.mark_array_cells_dirty();
    let mut attrs = t.attr_of("b");
    attrs.integer = true;
    t.set_attrs("b", attrs);
    assert!(t.is_marked(INTEGER_VARS, "b"));
    t.unmark_name(READONLY_VARS, "b");
    assert!(!t.is_marked(READONLY_VARS, "b"));
    t.remove_unset_marks("b");
    assert!(!t.is_marked(INTEGER_VARS, "b"));
    assert!(t.array_cells_dirty());
    t.clear_array_cells_dirty();
    assert!(!t.array_cells_dirty());
}

#[test]
fn untracked_writes_stay_out_of_stale_set() {
    let mut t = table();
    t.insert("PWD".to_string(), "/tmp".to_string());
    t.remove("OLDPWD");
    let _ = t.get_mut("PWD");
    t.entry("HOME".to_string()).or_insert("/root".to_string());
    t.retain(|_, _| true);
    assert!(!t.cell_is_fresh("PWD"));
    assert!(!t.cell_is_fresh("HOME"));
}

#[test]
fn tracked_write_marks_stale_and_sync_clears() {
    let mut t = table();
    t.insert("a".to_string(), "(1 2)".to_string());
    // Untracked: no freshness either way.
    assert!(!t.cell_is_fresh("a"));
    t.track_cell("a");
    assert!(t.cell_is_fresh("a"));
    // Each choked write path marks stale + bumps the epoch.
    t.insert("a".to_string(), "(1 2 3)".to_string());
    assert!(!t.cell_is_fresh("a"));
    t.mark_cell_synced("a");
    assert!(t.cell_is_fresh("a"));
    t.remove("a");
    assert!(!t.cell_is_fresh("a"));
    t.mark_cell_synced("a");
    assert!(t.cell_is_fresh("a"));
    t.untrack_cell("a");
    assert!(!t.cell_is_fresh("a"));
}

#[test]
fn get_mut_entry_retain_mark_tracked_stale() {
    let mut t = table();
    t.insert("a".to_string(), "(1)".to_string());
    t.insert("b".to_string(), "(2)".to_string());
    t.track_cell("a");
    t.track_cell("b");
    assert!(t.cell_is_fresh("a"));
    if let Some(slot) = t.get_mut("a") {
        slot.push('x');
    }
    assert!(!t.cell_is_fresh("a"));
    assert!(t.cell_is_fresh("b"));
    t.mark_cell_synced("a");
    t.entry("b".to_string()).or_insert("v".to_string());
    assert!(!t.cell_is_fresh("b"));
    assert!(t.cell_is_fresh("a"));
    t.mark_cell_synced("b");
    t.retain(|_, _| true);
    assert!(!t.cell_is_fresh("a"));
    assert!(!t.cell_is_fresh("b"));
    // Epochs advance monotonically per write; sync pins them equal.
    t.mark_cell_synced("a");
    t.mark_cell_synced("b");
    assert!(t.cell_is_fresh("a"));
    assert!(t.cell_is_fresh("b"));
    t.untrack_cell("a");
    t.untrack_cell("b");
}

#[test]
fn family_generations_track_their_key_families() {
    let mut t = table();
    let trap0 = t.trap_generation;
    let setopt0 = t.setopt_generation;
    // Unrelated writes bump neither generation.
    t.insert("FOO".to_string(), "1".to_string());
    assert_eq!(t.trap_generation, trap0);
    assert_eq!(t.setopt_generation, setopt0);
    // Trap-family writes (insert and remove) bump only trap.
    t.insert("__RUBASH_TRAP_SIGTERM".to_string(), "echo x".to_string());
    assert_eq!(t.trap_generation, trap0 + 1);
    assert_eq!(t.setopt_generation, setopt0);
    t.remove("__RUBASH_TRAP_SIGTERM");
    assert_eq!(t.trap_generation, trap0 + 2);
    // The reconcile verdict also reads __RUBASH_INTERACTIVE.
    t.insert("__RUBASH_INTERACTIVE".to_string(), "1".to_string());
    assert_eq!(t.trap_generation, trap0 + 3);
    // SETOPT writes bump only setopt.
    t.insert("__RUBASH_SETOPT_errexit".to_string(), "1".to_string());
    assert_eq!(t.setopt_generation, setopt0 + 1);
    assert_eq!(t.trap_generation, trap0 + 3);
    // retain conservatively bumps both.
    t.retain(|_, _| true);
    assert_eq!(t.trap_generation, trap0 + 4);
    assert_eq!(t.setopt_generation, setopt0 + 2);
}

#[test]
fn option_bitmap_cache_invalidates_on_direct_assignment() {
    let mut t = table();
    // Defaults come through the bitmap: braceexpand defaults on,
    // errexit defaults off.
    assert!(t.shell_option_enabled("braceexpand"));
    assert!(!t.shell_option_enabled("errexit"));
    // A direct user-style assignment to the backing key is a
    // funnel write: the generation bump invalidates the cache.
    t.insert("__RUBASH_SETOPT_errexit".to_string(), "1".to_string());
    assert!(t.shell_option_enabled("errexit"));
    t.insert("__RUBASH_SETOPT_braceexpand".to_string(), "0".to_string());
    assert!(!t.shell_option_enabled("braceexpand"));
    t.remove("__RUBASH_SETOPT_errexit");
    assert!(!t.shell_option_enabled("errexit"));
    // restricted rides the extra bitmap slot.
    assert!(!t.shell_option_enabled("restricted"));
    t.insert("__RUBASH_SETOPT_restricted".to_string(), "1".to_string());
    assert!(t.shell_option_enabled("restricted"));
    // Unknown names keep the plain-probe semantics.
    assert!(!t.shell_option_enabled("not_an_option"));
    t.insert("__RUBASH_SETOPT_not_an_option".to_string(), "1".to_string());
    assert!(t.shell_option_enabled("not_an_option"));
}

// Note: these pins read the fields directly — the accessors are
// #[cfg(unix)] (their only non-test consumers are the unix gate),
// while the Clone/Default/generation behaviour they pin is
// platform-independent.
#[test]
fn instance_ids_are_unique_and_clone_fresh() {
    let a = table();
    let b = table();
    assert_ne!(a.instance_id, b.instance_id);
    // rubash#4463 (A): a clone gets a FRESH id — it mutates
    // independently of the source, so sharing the id would let
    // the two tables alias in the trap-reconcile gate.
    assert_ne!(a.clone().instance_id, a.instance_id);
}

#[test]
fn cloned_tables_gate_keys_diverge_after_equal_write_counts() {
    // rubash#4463 (A): the bot's aliasing scenario at the table
    // level. Clone one table twice; each clone takes ONE
    // trap-family write, so both land on the same
    // `trap_generation`. Their gate keys `(instance_id,
    // trap_generation)` must still differ — with a shared
    // instance_id they were identical, and the second clone's
    // reconcile was skipped against the first clone's record.
    let base = table();
    let mut a = base.clone();
    let mut b = base.clone();
    a.insert("__RUBASH_TRAP_SIGUSR1".to_string(), String::new());
    b.insert("__RUBASH_TRAP_SIGUSR1".to_string(), ":".to_string());
    assert_eq!(a.trap_generation, b.trap_generation);
    assert_ne!(
        (a.instance_id, a.trap_generation),
        (b.instance_id, b.trap_generation)
    );
}

#[test]
fn a_string_with_a_marker_character_admits_no_overwrite() {
    // `declare -A m=(["$j"]=q)` with j='$a' stores the key as U+E30A + `a`.
    let mut table = VarTable::default();
    let marker = crate::executor::markers::ASSIGN_SQ_DOLLAR;
    table.insert("m".to_string(), format!("([d]=y [{marker}a]=q)"));
    assert!(!table.admits_segment("m", "", true));
    // The full render that follows writes the character itself.
    table.insert("m".to_string(), "([d]=y [\"\\$a\"]=q)".to_string());
    assert!(table.admits_segment("m", "", true));
    // Private-use data outside the marker block does not block the splice.
    table.insert("n".to_string(), "([d]=\"\u{f015}\")".to_string());
    assert!(table.admits_segment("n", "", true));
}

#[test]
fn boundary_rolls_back_every_write_route() {
    let mut t = table();
    t.insert("a".into(), "1".into());
    t.insert("b".into(), "2".into());
    t.mark_name(EXPORTED_VARS, "a");
    let (values, attrs) = (t.values.clone(), t.attrs.clone());
    t.mark_stdin_canonical();
    let outer = t.open_boundary().boundary_mark().unwrap();
    for i in 0..100 {
        t.insert("a".into(), i.to_string());
    }
    assert_eq!(t.journal[outer].values.len(), 1);
    t.remove("b");
    t.entry("c".into()).or_insert_with(|| "3".into());
    t.mark_name(READONLY_VARS, "a");
    // An inner boundary left without a restore.
    t.open_boundary();
    t.get_mut("a").unwrap().push('x');
    t.retain(|name, _| name != "a");
    t.remove_unset_marks("a");
    t.replace_attr_list(EXPORTED_VARS, ["z"]);
    t.restore_attr_string(EXPORTED_VARS, None);
    let mut next = VarTable::default();
    next.insert("fresh".into(), "1".into());
    t.replace_with(next);
    let generation = t.trap_generation;
    t.insert("__RUBASH_TRAP_USR1".into(), "x".into());
    t.roll_back(outer, |_, _, _| {});
    assert_eq!(t.values, values);
    assert_eq!(t.attrs, attrs);
    assert!(t.journal.is_empty());
    assert!(t.canonical_stdin());
    t.insert(crate::executor::types::FUNCTION_STDIN.into(), "q".into());
    let mark = t.open_boundary().boundary_mark().unwrap();
    t.mark_stdin_canonical();
    t.roll_back(mark, |_, _, _| {});
    assert!(!t.canonical_stdin());
    assert!(t.trap_generation > generation);
}

#[test]
fn restoring_a_list_snapshot_undoes_every_later_membership_change() {
    let mut t = VarTable::default();
    t.mark_name(EXPORTED_VARS, "kept");
    t.mark_name(EXPORTED_VARS, "dropped");
    let snapshot = t.snapshot_attr_list(EXPORTED_VARS);
    t.mark_name(EXPORTED_VARS, "added");
    t.unmark_name(EXPORTED_VARS, "dropped");
    let mark = t.open_boundary().boundary_mark().unwrap();
    t.mark_name(EXPORTED_VARS, "inside");
    let inner = t.snapshot_attr_list(EXPORTED_VARS);
    t.unmark_name(EXPORTED_VARS, "kept");
    t.roll_back(mark, |_, _, _| {});
    drop(inner);
    t.restore_attr_string(EXPORTED_VARS, snapshot.clone());
    assert_eq!(t.marked_names(EXPORTED_VARS), ["dropped", "kept"]);
    assert_eq!(t.get(EXPORTED_VARS), snapshot.as_ref());
}

#[test]
fn line_stamps_follow_mirror_mutations() {
    let mut t = table();
    for (stamp, key) in [
        (LineStamp::Start, START_LINE),
        (LineStamp::Current, CURRENT_LINE),
    ] {
        t.stamp_line(stamp, 42);
        let restamp = |t: &mut VarTable| {
            t.stamp_line(stamp, 42);
            assert_eq!(t[key], "42");
        };
        t.insert(key.into(), "0042".into());
        restamp(&mut t);
        t.get_mut(key).unwrap().clear();
        restamp(&mut t);
        t.entry(key.into()).and_modify(|s| s.push('1'));
        restamp(&mut t);
        t.remove(key);
        restamp(&mut t);
        t.retain(|name, _| name != key);
        restamp(&mut t);
    }
}

#[test]
fn line_stamps_are_independent_across_boundary_rollback() {
    let mut t = table();
    t.stamp_line(LineStamp::Start, 3);
    t.stamp_line(LineStamp::Current, 5);
    let mark = t.open_boundary().boundary_mark().unwrap();
    t.stamp_line(LineStamp::Start, 3);
    t.stamp_line(LineStamp::Current, 5);
    assert!(t.journal[mark].values.is_empty());
    t.stamp_line(LineStamp::Current, 9);
    assert_eq!(t[START_LINE], "3");
    t.stamp_line(LineStamp::Start, 8);
    t.roll_back(mark, |_, _, _| {});
    assert_eq!(t[CURRENT_LINE], "5");
    assert_eq!(t[START_LINE], "3");
    t.stamp_line(LineStamp::Current, 9);
    t.stamp_line(LineStamp::Start, 8);
    assert_eq!(t[CURRENT_LINE], "9");
    assert_eq!(t[START_LINE], "8");
}

#[test]
fn write_watch_sees_every_choked_change() {
    let writes: [fn(&mut VarTable); 6] = [
        |t| drop(t.insert("a".to_string(), "(1 3)".to_string())),
        |t| drop(t.remove("a")),
        |t| t.get_mut("a").unwrap().push(' '),
        |t| drop(t.entry("a".to_string()).and_modify(|v| v.push(' '))),
        |t| t.retain(|_, _| true),
        |t| {
            // The second write must not replace the saved value.
            t.insert("a".to_string(), "(8)".to_string());
            t.insert("a".to_string(), "(9)".to_string());
        },
    ];
    for (case, write) in writes.into_iter().enumerate() {
        let mut t = table();
        t.insert("a".to_string(), "(1 2)".to_string());
        t.watch_writes("a");
        write(&mut t);
        assert!(!t.end_write_watch("a"), "write {case}");
    }
}

#[test]
fn write_watch_accepts_the_same_bytes_written_back() {
    let mut t = table();
    t.insert("a".to_string(), "(1 2)".to_string());
    t.watch_writes("a");
    t.remove("a");
    t.insert("a".to_string(), "(1 2)".to_string());
    assert!(t.end_write_watch("a"));
}

#[test]
fn write_watch_ignores_other_names_and_survives_a_copy() {
    let mut t = table();
    t.watch_writes("a");
    assert!(!t.end_write_watch("a"), "no value, nothing to prove");
    t.insert("a".to_string(), "(1 2)".to_string());
    t.watch_writes("a");
    t.insert("b".to_string(), "x".to_string());
    // A subshell works on a copy: its writes are not the parent's.
    let mut child = t.clone();
    child.insert("a".to_string(), "(9)".to_string());
    assert!(!child.end_write_watch("a"));
    assert!(t.end_write_watch("a"));
    // The watch is over, as it is for an outer watch after a nested one.
    assert!(!t.end_write_watch("a"));
}
