use super::{
    Breakpoint, BreakpointId, BreakpointKind, BreakpointResolution, BreakpointTable,
    BreakpointTarget, HitOutcome,
};

#[test]
fn has_enabled_seam_entries_counts_only_enabled_line_and_function() {
    let mut table = BreakpointTable::new();
    assert!(!table.has_enabled_seam_entries(), "empty table");
    let watch = table.insert_watch("x");
    assert!(
        !table.has_enabled_seam_entries(),
        "watch is not a seam stop"
    );
    let line = table.insert_line("a.sh", 10);
    assert!(table.has_enabled_seam_entries(), "enabled line entry");
    table.set_enabled(line, false);
    assert!(
        !table.has_enabled_seam_entries(),
        "a disabled line entry is inert"
    );
    table.set_enabled(line, true);
    let _ = table.remove(line);
    let func = table.insert_function("main");
    assert!(table.has_enabled_seam_entries(), "enabled function entry");
    table.set_enabled(func, false);
    assert!(!table.has_enabled_seam_entries());
    let _ = watch;
}

#[test]
fn ids_start_at_one_and_advance_in_creation_order() {
    let mut table = BreakpointTable::new();
    let a = table.insert_line("a.sh", 10);
    let b = table.insert_function("main");
    let c = table.insert_watch("x");
    assert_eq!(a.number(), 1);
    assert_eq!(b.number(), 2);
    assert_eq!(c.number(), 3);
    assert_eq!(table.len(), 3);
}

#[test]
fn ids_are_never_reused_after_delete_or_clear() {
    let mut table = BreakpointTable::new();
    let a = table.insert_line("a.sh", 1);
    assert!(table.remove(a).is_some());
    let b = table.insert_line("a.sh", 2);
    assert_eq!(b.number(), 2, "deleted id 1 must not come back");
    table.clear();
    assert!(table.is_empty());
    let c = table.insert_line("a.sh", 3);
    assert_eq!(c.number(), 3, "clear does not reset the counter");
}

#[test]
fn entry_defaults_follow_the_design_field_set() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("lib.sh", 20);
    let entry = table.get(id).expect("just inserted");
    assert_eq!(entry.kind, BreakpointKind::Line);
    assert_eq!(
        entry.target,
        BreakpointTarget::Line {
            // The stored key is the canonical identity of the
            // spelling, per row 11's keying convergence.
            file: crate::debugger::resolution::file_identity("lib.sh"),
            line: 20
        }
    );
    assert!(entry.enabled);
    assert!(!entry.one_shot);
    assert_eq!(entry.ignore_remaining, 0);
    assert_eq!(entry.hit_count, 0);
    assert_eq!(entry.condition, None);
    assert!(entry.commands.is_empty());
    assert_eq!(entry.resolution, BreakpointResolution::Verified);
    assert_eq!(entry.watch_snapshot, None);
}

#[test]
fn function_entries_start_pending() {
    let mut table = BreakpointTable::new();
    let id = table.insert_function("helper");
    let entry = table.get(id).expect("just inserted");
    assert_eq!(entry.kind, BreakpointKind::Function);
    assert_eq!(entry.resolution, BreakpointResolution::Pending);
    assert!(table.set_resolution(id, BreakpointResolution::Verified));
    assert_eq!(
        table.get(id).expect("entry").resolution,
        BreakpointResolution::Verified
    );
}

#[test]
fn watch_kinds_are_distinct_and_flagged_as_watches() {
    let mut table = BreakpointTable::new();
    let by_name = table.insert_watch("counter");
    let by_expr = table.insert_watch_expression("counter + step");
    assert_eq!(
        table.get(by_name).expect("entry").kind,
        BreakpointKind::Watch
    );
    assert_eq!(
        table.get(by_expr).expect("entry").kind,
        BreakpointKind::WatchExpression
    );
    assert!(BreakpointKind::Watch.is_watch());
    assert!(BreakpointKind::WatchExpression.is_watch());
    assert!(!BreakpointKind::Line.is_watch());
    let watches: Vec<_> = table.watch_entries().map(|entry| entry.id).collect();
    assert_eq!(watches, vec![by_name, by_expr]);
}

#[test]
fn disabled_entries_count_nothing() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 5);
    assert!(table.set_enabled(id, false));
    assert_eq!(table.register_hit(id), HitOutcome::Disabled);
    assert_eq!(table.get(id).expect("entry").hit_count, 0);
}

#[test]
fn ignore_credits_are_spent_before_stopping_but_hits_still_count() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 5);
    assert!(table.set_ignore(id, 2));
    assert_eq!(table.register_hit(id), HitOutcome::Ignored);
    assert_eq!(table.register_hit(id), HitOutcome::Ignored);
    assert_eq!(
        table.register_hit(id),
        HitOutcome::Stop {
            id,
            consumed: false
        }
    );
    let entry = table.get(id).expect("entry");
    assert_eq!(entry.hit_count, 3, "ignored hits still increment");
    assert_eq!(entry.ignore_remaining, 0);
}

#[test]
fn ignore_is_evaluated_before_conditions() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 5);
    assert!(table.set_ignore(id, 1));
    assert!(table.set_condition(id, Some("(( x > 1 ))".to_string())));
    assert_eq!(
        table.register_hit(id),
        HitOutcome::Ignored,
        "the ignore rule runs before the condition (design 5.5)"
    );
    assert_eq!(table.register_hit(id), HitOutcome::NeedsCondition { id });
}

#[test]
fn one_shot_is_deleted_at_its_committed_hit() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 5);
    table.get_mut(id).expect("entry").one_shot = true;
    assert_eq!(
        table.register_hit(id),
        HitOutcome::Stop { id, consumed: true }
    );
    assert!(table.get(id).is_none(), "one-shot entry deleted at the hit");
    assert_eq!(table.register_hit(id), HitOutcome::NoSuchEntry);
}

#[test]
fn one_shot_survives_a_false_condition_and_dies_on_the_true_one() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 5);
    table.get_mut(id).expect("entry").one_shot = true;
    assert!(table.set_condition(id, Some("[[ -n $go ]]".to_string())));
    assert_eq!(table.register_hit(id), HitOutcome::NeedsCondition { id });
    // A false verdict commits nothing; the harness simply does
    // not call commit. The entry must still be there.
    assert!(table.get(id).is_some());
    assert_eq!(table.register_hit(id), HitOutcome::NeedsCondition { id });
    assert!(table.commit_conditional_stop(id));
    assert!(table.get(id).is_none());
}

#[test]
fn plain_conditional_commit_reports_not_consumed() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 5);
    assert!(table.set_condition(id, Some("true".to_string())));
    assert_eq!(table.register_hit(id), HitOutcome::NeedsCondition { id });
    assert!(!table.commit_conditional_stop(id));
    assert!(table.get(id).is_some());
}

#[test]
fn clear_at_removes_only_the_matching_line() {
    let mut table = BreakpointTable::new();
    let a = table.insert_line("a.sh", 7);
    let b = table.insert_line("a.sh", 7);
    let c = table.insert_line("a.sh", 8);
    let d = table.insert_line("b.sh", 7);
    assert_eq!(table.clear_at("a.sh", 7), 2);
    assert!(table.get(a).is_none() && table.get(b).is_none());
    assert!(table.get(c).is_some() && table.get(d).is_some());
    assert_eq!(table.clear_at("a.sh", 7), 0);
}

#[test]
fn location_lookups_skip_disabled_entries() {
    let mut table = BreakpointTable::new();
    let on = table.insert_line("a.sh", 3);
    let off = table.insert_line("a.sh", 3);
    let fun = table.insert_function("worker");
    assert!(table.set_enabled(off, false));
    let at: Vec<_> = table.line_entries_at("a.sh", 3).map(|e| e.id).collect();
    assert_eq!(at, vec![on]);
    let named: Vec<_> = table
        .function_entries_named("worker")
        .map(|e| e.id)
        .collect();
    assert_eq!(named, vec![fun]);
    assert_eq!(table.line_entries_at("a.sh", 4).count(), 0);
    assert_eq!(table.function_entries_named("other").count(), 0);
}

#[test]
fn administration_on_unknown_ids_is_a_quiet_false() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 1);
    let missing = BreakpointId(999);
    assert!(!table.set_enabled(missing, true));
    assert!(!table.set_ignore(missing, 1));
    assert!(!table.set_condition(missing, None));
    assert!(!table.set_commands(missing, Vec::new()));
    assert!(!table.set_resolution(missing, BreakpointResolution::Verified));
    assert!(table.get(id).is_some());
}

#[test]
fn silent_first_command_line_suppresses_the_banner() {
    let mut table = BreakpointTable::new();
    let id = table.insert_line("a.sh", 1);
    assert!(!table.get(id).expect("entry").commands_are_silent());
    assert!(table.set_commands(id, vec!["silent".to_string(), "print x".to_string()]));
    assert!(table.get(id).expect("entry").commands_are_silent());
    assert!(table.set_commands(id, vec!["print x".to_string()]));
    assert!(!table.get(id).expect("entry").commands_are_silent());
}

#[test]
fn watch_diff_first_evaluation_only_sets_the_baseline() {
    let mut entry = Breakpoint::watch(BreakpointId(1), "counter");
    assert_eq!(entry.diff_watch(Some("1".to_string()), None), None);
    assert_eq!(
        entry.diff_watch(Some("2".to_string()), None),
        Some((Some("1".to_string()), Some("2".to_string())))
    );
    assert_eq!(entry.diff_watch(Some("2".to_string()), None), None);
    assert_eq!(
        entry.diff_watch(None, None),
        Some((Some("2".to_string()), None)),
        "becoming unset is a change too"
    );
}

#[test]
fn watch_diff_epoch_equality_short_circuits_the_rendering() {
    let mut entry = Breakpoint::watch(BreakpointId(1), "counter");
    assert_eq!(entry.diff_watch(Some("same".to_string()), Some(7)), None);
    assert_eq!(
        entry.diff_watch(Some("different text".to_string()), Some(7)),
        None,
        "equal epochs decide: the rendering is not consulted"
    );
    assert_eq!(
        entry.diff_watch(Some("different text".to_string()), Some(8)),
        Some((Some("same".to_string()), Some("different text".to_string()))),
        "a moved epoch falls back to the rendered comparison"
    );
}

#[test]
fn iteration_is_in_id_order() {
    let mut table = BreakpointTable::new();
    let ids: Vec<_> = (0..5).map(|i| table.insert_line("a.sh", i + 1)).collect();
    let seen: Vec<_> = table.iter().map(|entry| entry.id).collect();
    assert_eq!(seen, ids);
}
