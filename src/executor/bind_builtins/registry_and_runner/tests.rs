use super::*;

fn executor_without_host_inputrc() -> Executor {
    let mut executor = Executor::new();
    #[cfg(unix)]
    const EMPTY_INPUTRC: &str = "/dev/null";
    #[cfg(windows)]
    const EMPTY_INPUTRC: &str = "NUL";
    executor.set_env("INPUTRC", EMPTY_INPUTRC);
    executor
}

#[test]
fn run_bind_x_sets_reads_back_and_unbinds() {
    let mut executor = Executor::new();
    // The command sees READLINE_LINE; on return the variables are
    // unbound (unbind_readline_variables, bashline.c:4573).
    let outcome = executor.run_bind_x_command("COPIED=$READLINE_LINE", "hello", 2, 0);
    assert_eq!(outcome.status, 0);
    assert!(!outcome.interrupted);
    assert_eq!(outcome.line.as_deref(), Some("hello"));
    // Unchanged READLINE_LINE reads back identical; the editor keeps
    // its own buffer (maybe_make_readline_line is a no-op then).
    assert_eq!(outcome.point, Some(2));
    assert_eq!(executor.get_env("READLINE_LINE"), None);
    assert_eq!(executor.get_env("READLINE_POINT"), None);
    assert_eq!(executor.get_env("READLINE_MARK"), None);
    assert_eq!(executor.shell_state.variables.get("READLINE_LINE"), None);
}

#[test]
fn run_bind_x_write_back_replaces_line_and_honors_point() {
    let mut executor = Executor::new();
    let outcome = executor.run_bind_x_command(
        r#"READLINE_LINE="replaced-$READLINE_LINE"; READLINE_POINT=${#READLINE_LINE}"#,
        "AB",
        2,
        0,
    );
    assert_eq!(outcome.line.as_deref(), Some("replaced-AB"));
    assert_eq!(outcome.point, Some("replaced-AB".chars().count()));
}

#[test]
fn run_bind_x_point_read_back_is_char_offset_and_clamped() {
    let mut executor = Executor::new();
    // 999 is beyond the new line's end: readline_set_char_offset
    // clamps to rl_end (bashline.c:4559-4569). Multibyte content
    // counts CHARACTERS (readline_get_char_offset MB_STRLEN).
    let outcome =
        executor.run_bind_x_command(r#"READLINE_LINE="中文"; READLINE_POINT=999"#, "start", 0, 0);
    assert_eq!(outcome.line.as_deref(), Some("中文"));
    assert_eq!(outcome.point, Some(2));
}

#[test]
fn run_bind_x_unset_readline_line_preserves_point_and_clamps_to_input_line() {
    let mut executor = Executor::new();
    // When READLINE_LINE is unset, maybe_make_readline_line is a no-op
    // (bashline.c:2808-2820, 4692-4693), so READLINE_POINT/READLINE_MARK
    // remain clamped against the unchanged input line.
    let unset_outcome = executor.run_bind_x_command("unset READLINE_LINE", "hello world", 5, 2);
    assert_eq!(unset_outcome.line, None);
    assert_eq!(unset_outcome.point, Some(5));
    assert_eq!(unset_outcome.mark, Some(2));

    // Setting READLINE_LINE="" replaces the buffer with empty, clamping to 0.
    let empty_outcome = executor.run_bind_x_command("READLINE_LINE=", "hello world", 5, 2);
    assert_eq!(empty_outcome.line.as_deref(), Some(""));
    assert_eq!(empty_outcome.point, Some(0));
    assert_eq!(empty_outcome.mark, Some(0));

    // Unsetting READLINE_LINE while raising READLINE_POINT clamps to input length.
    let clamped_outcome =
        executor.run_bind_x_command("unset READLINE_LINE; READLINE_POINT=999", "hello", 2, 0);
    assert_eq!(clamped_outcome.line, None);
    assert_eq!(clamped_outcome.point, Some(5));
}

#[test]
fn bind_x_registration_is_visible_and_process_global_across_clones() {
    let mut executor = executor_without_host_inputrc();
    let code = crate::script_driver::run_source(
        &mut executor,
        r#"bind -x '"\C-g": echo bound-c-g'"#,
        false,
    );
    assert_eq!(code, 0);
    let entries = executor.bind_registry_snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].keyseq, r#"\C-g"#);
    match &entries[0].kind {
        BindKind::Execute { command } => assert_eq!(command, "echo bound-c-g"),
        other => panic!("unexpected kind: {other:?}"),
    }
    // ShellState clones SHARE the registry (readline keymaps are
    // process-global in GNU): a bind inside a subshell reaches the
    // parent.
    let clone = executor.shell_state().clone();
    crate::script_driver::run_source(&mut executor, r#"bind -r '\C-g'"#, false);
    assert!(clone.bind_registry.borrow().entries.is_empty());
    assert!(executor.bind_registry_snapshot().is_empty());
}

#[test]
fn bind_x_listing_and_removal_round_trip() {
    let mut executor = executor_without_host_inputrc();
    crate::script_driver::run_source(
        &mut executor,
        r#"bind -m emacs-standard -x '"\C-h": echo bound-c-h'"#,
        false,
    );
    let entries = executor.bind_registry_snapshot();
    assert_eq!(entries[0].keymap.as_deref(), Some("emacs-standard"));
    // -r in the default (emacs-standard) keymap removes it.
    crate::script_driver::run_source(&mut executor, r#"bind -r '\C-h'"#, false);
    assert!(executor.bind_registry_snapshot().is_empty());
}

#[test]
fn macro_and_function_bindings_register_and_unbind_by_function() {
    let mut executor = executor_without_host_inputrc();
    crate::script_driver::run_source(
        &mut executor,
        r#"bind '"\C-t": "ins-macro"'; bind '"\C-o": accept-line'"#,
        false,
    );
    let entries = executor.bind_registry_snapshot();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|entry| matches!(
        &entry.kind,
        BindKind::Macro { text } if text == "ins-macro"
    )));
    assert!(entries.iter().any(|entry| matches!(
        &entry.kind,
        BindKind::Function { name } if name == "accept-line"
    )));
    // bind -u accept-line removes every binding of that function.
    crate::script_driver::run_source(&mut executor, "bind -u accept-line", false);
    let entries = executor.bind_registry_snapshot();
    assert_eq!(entries.len(), 1);
    assert!(matches!(&entries[0].kind, BindKind::Macro { .. }));
}

#[test]
fn generation_changes_on_mutation_only() {
    let mut executor = executor_without_host_inputrc();
    let before = executor.bind_registry_generation();
    crate::script_driver::run_source(&mut executor, "bind -p >/dev/null", false);
    assert_eq!(executor.bind_registry_generation(), before);
    crate::script_driver::run_source(&mut executor, r#"bind -x '"\C-g": true'"#, false);
    assert!(executor.bind_registry_generation() > before);
}

#[test]
fn bind_x_exit_status_flows_through() {
    let mut executor = Executor::new();
    let outcome = executor.run_bind_x_command("exit 3", "line", 0, 0);
    assert_eq!(outcome.status, 3);
    // An `exit` jump is an exit classification, not a signal
    // discard (niubash#977).
    assert!(!outcome.interrupted);
}

#[test]
fn issue2183_bind_readline_variable_reads_back_bind_set_value() {
    let mut executor = executor_without_host_inputrc();
    // Fresh registry: the readline default table is live, so the
    // variable niubash's bridge probes reads back its GNU
    // default (keyseq-timeout = 500ms).
    assert_eq!(
        executor.bind_readline_variable("keyseq-timeout").as_deref(),
        Some("500")
    );
    // Set through the engine's own bind path
    // (`bind 'set NAME VALUE'`, bind.def's rl_parse_and_bind
    // leg); the accessor reads the same value back.
    let code =
        crate::script_driver::run_source(&mut executor, "bind 'set keyseq-timeout 250'", false);
    assert_eq!(code, 0);
    assert_eq!(
        executor.bind_readline_variable("keyseq-timeout").as_deref(),
        Some("250")
    );
    // A later set replaces the value the accessor reports.
    let code =
        crate::script_driver::run_source(&mut executor, "bind 'set keyseq-timeout 125'", false);
    assert_eq!(code, 0);
    assert_eq!(
        executor.bind_readline_variable("keyseq-timeout").as_deref(),
        Some("125")
    );
}

#[test]
fn issue2183_bind_readline_variable_unknown_name_is_none() {
    let executor = Executor::new();
    // A name outside the readline variable table has no value;
    // hosts read that as "the engine has no such variable".
    assert_eq!(executor.bind_readline_variable("no-such-variable"), None);
}
