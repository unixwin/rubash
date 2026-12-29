use super::*;

fn run(args: &[&str], env_vars: &mut crate::shell::var_table::VarTable) -> (i32, String) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let status =
        unset_with_stderr(args.iter().copied(), env_vars, &mut stdout, &mut stderr).unwrap();
    (status, String::from_utf8(stderr).unwrap())
}

fn run_set(args: &[&str], env_vars: &crate::shell::var_table::VarTable) -> (i32, String, String) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut env_vars = env_vars.clone();
    let status = run_set_with_io(args, &mut env_vars, &mut stdout, &mut stderr);
    (
        status,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

/// The migrated call shape: build the row + Diag, call, flush
/// with a fixed test prolog (`t.sh: line 1: `).
fn run_set_with_io(
    args: &[&str],
    env_vars: &mut crate::shell::var_table::VarTable,
    stdout: &mut Vec<u8>,
    stderr: &mut Vec<u8>,
) -> i32 {
    let row = crate::executor::builtin_table::builtin_table_row("set").unwrap();
    let words: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut diag = Diag::new(row, stderr);
    let status = set_with_io(
        row,
        &words,
        env_vars,
        &mut diag,
        stdout,
        &crate::shell::var_table::TempenvListingUnderlay::new(),
        &|| Vec::new(),
    )
    .unwrap();
    diag.flush_with(|| Prolog {
        interactive: false,
        shell_basename: "bash".to_string(),
        error_name: "bash".to_string(),
        script_file: Some("t.sh".to_string()),
        line: Some("1".to_string()),
    });
    status
}

#[test]
fn set_without_arguments_prints_variables() {
    let env_vars = crate::shell::var_table::VarTable::from_values(HashMap::from([(
        "NAME".to_string(),
        "value".to_string(),
    )]));
    let (status, stdout, stderr) = run_set(&[], &env_vars);

    assert_eq!(status, EXECUTION_SUCCESS);
    assert_eq!(stdout, "NAME=value\n");
    assert!(stderr.is_empty());
}

#[test]
fn set_rejects_unknown_flag() {
    let env_vars = crate::shell::var_table::VarTable::default();
    let (status, _stdout, stderr) = run_set(&["-Z"], &env_vars);

    assert_eq!(status, EX_USAGE);
    assert!(stderr.contains("invalid option"));
}

#[test]
fn set_o_invalid_name_is_usage_error() {
    let env_vars = crate::shell::var_table::VarTable::default();
    let (status, _stdout, stderr) = run_set(&["-o", "no_such"], &env_vars);

    assert_eq!(status, EX_USAGE);
    assert!(stderr.contains("invalid option name"));
}

#[test]
fn restricted_short_option_is_enabled() {
    let mut env_vars = crate::shell::var_table::VarTable::default();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    assert_eq!(
        run_set_with_io(&["-r"], &mut env_vars, &mut stdout, &mut stderr),
        EXECUTION_SUCCESS
    );
    assert!(shell_option_enabled(&env_vars, "restricted"));
}

#[test]
fn restricted_option_cannot_be_unset() {
    let mut env_vars = crate::shell::var_table::VarTable::default();
    set_shell_option(&mut env_vars, "restricted", true);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    assert_eq!(
        run_set_with_io(&["+r"], &mut env_vars, &mut stdout, &mut stderr),
        EXECUTION_FAILURE
    );
    assert!(shell_option_enabled(&env_vars, "restricted"));
}

#[test]
fn unsets_variable() {
    let mut env_vars = crate::shell::var_table::VarTable::from_values(HashMap::from([(
        "NAME".to_string(),
        "value".to_string(),
    )]));

    assert_eq!(run(&["NAME"], &mut env_vars).0, EXECUTION_SUCCESS);
    assert!(!env_vars.contains_key("NAME"));
}

#[test]
fn rejects_invalid_identifier_for_variable_unset() {
    // GNU builtins/set.def:899-920: `unset -v 1BAD` reports sh_invalidid
    // ("`1BAD': not a valid identifier") and fails; without -v the invalid
    // name is treated as a potential function name and unset silently.
    // The raw status is EX_UTILERROR (263 > EX_SHERRBASE); the executor
    // converts it to EXECUTION_FAILURE (1) via builtin_status.
    let mut env_vars = crate::shell::var_table::VarTable::default();
    let (status, stderr) = run(&["-v", "1BAD"], &mut env_vars);

    assert_eq!(status, super::unset::EX_UTILERROR);
    assert!(stderr.contains("`1BAD': not a valid identifier"));

    let (silent_status, silent_stderr) = run(&["1BAD"], &mut env_vars);
    assert_eq!(silent_status, EXECUTION_SUCCESS);
    assert!(silent_stderr.is_empty());
}

#[test]
fn rejects_function_and_variable_modes_together() {
    let mut env_vars = crate::shell::var_table::VarTable::default();
    let (status, stderr) = run(&["-fv", "NAME"], &mut env_vars);

    assert_eq!(status, EXECUTION_FAILURE);
    assert!(stderr.contains("cannot simultaneously"));
}
