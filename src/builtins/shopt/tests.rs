use super::*;

fn fresh_env() -> crate::shell::var_table::VarTable {
    crate::shell::var_table::VarTable::default()
}

#[test]
fn assoc_expand_once_aliases_array_expand_once() {
    let mut env_vars = fresh_env();

    assert!(!option_enabled(&env_vars, "assoc_expand_once"));
    assert!(!option_enabled(&env_vars, "array_expand_once"));

    let _ = set_option(&mut env_vars, "assoc_expand_once", true);

    assert!(option_enabled(&env_vars, "assoc_expand_once"));
    assert!(option_enabled(&env_vars, "array_expand_once"));
    // The canonical entry persists, the alias does not.
    assert!(state(&env_vars).contains("array_expand_once"));
    assert!(!state(&env_vars).contains("assoc_expand_once"));

    // Unsetting either name clears the shared flag for both.
    let _ = set_option(&mut env_vars, "array_expand_once", false);

    assert!(!option_enabled(&env_vars, "assoc_expand_once"));
    assert!(!option_enabled(&env_vars, "array_expand_once"));
}

#[test]
fn redundant_writes_normalize_to_absent_state() {
    // Perf: a state equal to the defaults must not materialize the
    // serialized entry — its presence flips every option_enabled
    // lookup from the static path to the split-scan. A host pinning
    // expand_aliases off at startup (its default) must leave the
    // fast path intact.
    let mut env_vars = fresh_env();
    assert!(env_vars.get(SHOPT_STATE).is_none());

    let _ = set_option(&mut env_vars, "expand_aliases", false);
    assert!(env_vars.get(SHOPT_STATE).is_none());
    assert!(!option_enabled(&env_vars, "expand_aliases"));
    // BASHOPTS still renders (from the default state, identically).
    assert!(!bashopts_value(&env_vars).contains("expand_aliases"));

    // A real deviation still materializes, and clearing it removes
    // the entry again.
    let _ = set_option(&mut env_vars, "expand_aliases", true);
    assert!(option_enabled(&env_vars, "expand_aliases"));
    assert!(env_vars.get(SHOPT_STATE).is_some());

    let _ = set_option(&mut env_vars, "expand_aliases", false);
    assert!(!option_enabled(&env_vars, "expand_aliases"));
    assert!(env_vars.get(SHOPT_STATE).is_none());
}

#[test]
fn bashopts_lists_both_expand_once_names_when_enabled() {
    let mut env_vars = fresh_env();

    assert!(!bashopts_value(&env_vars)
        .split(':')
        .any(|name| name == "assoc_expand_once" || name == "array_expand_once"));

    let _ = set_option(&mut env_vars, "assoc_expand_once", true);

    let bashopts = bashopts_value(&env_vars);
    assert!(bashopts.split(':').any(|name| name == "assoc_expand_once"));
    assert!(bashopts.split(':').any(|name| name == "array_expand_once"));

    let _ = set_option(&mut env_vars, "array_expand_once", false);

    let bashopts = bashopts_value(&env_vars);
    assert!(!bashopts.split(':').any(|name| name == "assoc_expand_once"));
    assert!(!bashopts.split(':').any(|name| name == "array_expand_once"));
}

/// Reference implementation: the pre-patch per-row probe.
fn bashopts_by_probe(env_vars: &crate::shell::var_table::VarTable) -> String {
    SHOPT_OPTIONS
        .iter()
        .copied()
        .filter(|name| option_enabled(env_vars, name))
        .collect::<Vec<_>>()
        .join(":")
}

#[test]
fn bashopts_bitmap_render_matches_per_row_probe() {
    let mut env_vars = fresh_env();
    assert_eq!(bashopts_value(&env_vars), bashopts_by_probe(&env_vars));
    for name in [
        "extglob",
        "nullglob",
        "dotglob",
        "globstar",
        "assoc_expand_once",
    ] {
        let _ = set_option(&mut env_vars, name, true);
        assert_eq!(
            bashopts_value(&env_vars),
            bashopts_by_probe(&env_vars),
            "{name}"
        );
    }
    for name in ["cmdhist", "promptvars", "extquote", "nullglob"] {
        let _ = set_option(&mut env_vars, name, false);
        assert_eq!(
            bashopts_value(&env_vars),
            bashopts_by_probe(&env_vars),
            "{name}"
        );
    }
    // A forged unknown segment never reaches BASHOPTS either way.
    env_vars.insert(
        SHOPT_STATE.to_string(),
        format!("cmdhist{DATA_DOLLAR_STR}not_a_shopt{DATA_DOLLAR_STR}extglob"),
    );
    assert_eq!(bashopts_value(&env_vars), bashopts_by_probe(&env_vars));
    assert!(option_enabled(&env_vars, "not_a_shopt"));
}

#[test]
fn state_bits_absent_state_is_the_default_bitmap() {
    let env_vars = fresh_env();
    assert_eq!(state_bits(&env_vars), default_state_bits());
}

#[test]
fn is_default_state_agrees_with_set_equality() {
    assert!(is_default_state(&default_state()));
    let mut state = default_state();
    state.insert("extglob".to_string());
    assert!(!is_default_state(&state));
    state.remove("cmdhist");
    assert!(!is_default_state(&state)); // same size, different members
    assert!(!is_default_state(&HashSet::new()));
}

#[test]
fn other_shopts_keep_independent_names() {
    let mut env_vars = fresh_env();

    let _ = set_option(&mut env_vars, "dotglob", true);

    assert!(option_enabled(&env_vars, "dotglob"));
    assert!(state(&env_vars).contains("dotglob"));
    assert!(!option_enabled(&env_vars, "assoc_expand_once"));
}
