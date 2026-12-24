use super::*;

#[test]
fn debug_trap_and_histtimeformat_caches_match_direct_lookups() {
    let mut table = VarTable::default();
    let check = |t: &VarTable, label: &str| {
        let expected_debug = crate::builtins::trap::has_active_trap_action(
            t.values_map(),
            "DEBUG",
            "__RUBASH_TRAP_DEBUG",
        );
        assert_eq!(
            t.debug_trap_active(),
            expected_debug,
            "debug mismatch at {label}"
        );
        assert_eq!(
            t.has_histtimeformat(),
            t.values_map().contains_key("HISTTIMEFORMAT"),
            "histtimeformat mismatch at {label}"
        );
    };

    check(&table, "initial");
    table.insert("__RUBASH_TRAP_DEBUG".to_string(), "echo dbg".to_string());
    check(&table, "debug set");
    table.insert("__RUBASH_TRAP_RESET".to_string(), "DEBUG".to_string());
    check(&table, "debug reset");
    table.remove("__RUBASH_TRAP_RESET");
    check(&table, "debug unreset");
    table.insert("HISTTIMEFORMAT".to_string(), "%F ".to_string());
    check(&table, "histtimeformat set");

    let mut cloned = table.clone();
    check(&cloned, "cloned");
    cloned.remove("HISTTIMEFORMAT");
    check(&cloned, "cloned histtimeformat removed");
    cloned.retain(|k, _| k != "__RUBASH_TRAP_DEBUG");
    check(&cloned, "cloned retain dropped debug");
    check(&table, "original unaffected");
}
