#[cfg(test)]
mod mapfile_drain_redirect_form_tests {
    use super::super::mapfile_drain_redirect_form;
    use std::collections::HashMap;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| word.to_string()).collect()
    }

    fn drain(list: &[&str]) -> bool {
        mapfile_drain_redirect_form(&words(list), &HashMap::new())
    }

    #[test]
    fn plain_and_option_forms_drain() {
        assert!(drain(&["mapfile"]));
        assert!(drain(&["mapfile", "arr"]));
        assert!(drain(&["mapfile", "-t", "arr"]));
        assert!(drain(&["mapfile", "-t"]));
        assert!(drain(&["readarray", "-t", "arr"]));
        assert!(drain(&["mapfile", "-d", "x", "arr"]));
        assert!(drain(&["mapfile", "-s", "1", "-O", "1", "arr"]));
        assert!(drain(&["mapfile", "--", "arr"]));
        // The `-n` here is -d's delimiter argument, not a bound.
        assert!(drain(&["mapfile", "-d", "-n", "arr"]));
        assert!(drain(&["x=1", "mapfile", "arr"]));
        assert!(drain(&["builtin", "mapfile", "-t", "arr"]));
        assert!(drain(&["command", "mapfile", "arr"]));
    }

    #[test]
    fn zero_bound_and_fd0_forms_drain() {
        assert!(drain(&["mapfile", "-n", "0", "arr"]));
        assert!(drain(&["mapfile", "-n0", "arr"]));
        assert!(drain(&["mapfile", "-tn", "0", "arr"]));
        assert!(drain(&["mapfile", "-u", "0", "arr"]));
        assert!(drain(&["mapfile", "-u0", "arr"]));
    }

    #[test]
    fn bounded_and_foreign_forms_decline() {
        assert!(!drain(&["mapfile", "-n", "1", "arr"]));
        assert!(!drain(&["mapfile", "-n1", "arr"]));
        assert!(!drain(&["mapfile", "-n"]));
        assert!(!drain(&["mapfile", "-C", "cb", "arr"]));
        assert!(!drain(&["mapfile", "-C", "cb", "-c", "1", "arr"]));
        assert!(!drain(&["mapfile", "-c", "1", "arr"]));
        assert!(!drain(&["mapfile", "-u", "3", "arr"]));
        assert!(!drain(&["mapfile", "-x", "arr"]));
        assert!(!drain(&["cat"]));
        assert!(!drain(&["read", "x"]));
        assert!(!drain(&["builtin", "cat"]));
        assert!(!drain(&["x=1"]));
        assert!(!drain(&[]));
    }

    #[test]
    fn function_shadow_declines() {
        let mut functions = HashMap::new();
        functions.insert(
            "mapfile".to_string(),
            std::rc::Rc::new(crate::parser::Ast {
                commands: Vec::new(),
            }),
        );
        assert!(!mapfile_drain_redirect_form(
            &words(&["mapfile", "arr"]),
            &functions
        ));
    }
}

#[cfg(test)]
mod procsub_stream_registry_tests {
    /// rubash#4598: `write_process_substitution_temp_bytes` registers
    /// every carrier in `ShellState::procsub_streams`, and nothing
    /// ever removed an entry — a long-lived shell pinned a full copy
    /// of every process substitution's bytes forever. Entries must
    /// die with their carrier files at command finish.
    #[test]
    fn procsub_stream_entries_die_with_their_carriers() {
        let mut executor = crate::executor::Executor::new();
        let status = crate::script_driver::run_source(
            &mut executor,
            "read -r line < <(printf 'hi\\n')",
            false,
        );
        assert_eq!(status, 0);
        let streams = executor.shell_state.procsub_streams.borrow();
        assert!(
            streams.is_empty(),
            "procsub_streams leaked {} entr{} past command finish: {:?}",
            streams.len(),
            if streams.len() == 1 { "y" } else { "ies" },
            streams.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn procsub_stream_entries_die_for_materialized_text_carriers() {
        let mut executor = crate::executor::Executor::new();
        let status = crate::script_driver::run_source(
            &mut executor,
            "exec 4<<< four\ncat <(cat <&4)",
            false,
        );
        assert_eq!(status, 0);
        let streams = executor.shell_state.procsub_streams.borrow();
        assert!(
            streams.is_empty(),
            "procsub_streams leaked {} entr{} past command finish: {:?}",
            streams.len(),
            if streams.len() == 1 { "y" } else { "ies" },
            streams.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn procsub_inproc_fastpath_predicate_and_equivalence() {
        let exec = crate::executor::Executor::new();
        assert!(exec.procsub_source_is_finite_in_process("echo hello"));
        assert!(exec.procsub_source_is_finite_in_process("  printf '%s\\n' a b "));
        assert!(exec.procsub_source_is_finite_in_process(":"));
        assert!(exec.procsub_source_is_finite_in_process("true"));
        assert!(exec.procsub_source_is_finite_in_process("false"));
        assert!(!exec.procsub_source_is_finite_in_process(""));
        assert!(!exec.procsub_source_is_finite_in_process("cat /etc/hosts"));
        assert!(!exec.procsub_source_is_finite_in_process("echo a | cat"));
        assert!(!exec.procsub_source_is_finite_in_process("echo a; exit 7"));
        assert!(!exec.procsub_source_is_finite_in_process("echo $BASHPID"));
        assert!(!exec.procsub_source_is_finite_in_process("echo $(pwd)"));
        assert!(!exec.procsub_source_is_finite_in_process("echo hi >/dev/null"));

        let pairs = [
            (
                r#"read -r x < <(echo hello); printf '%s' "$x""#,
                r#"read -r x < <(echo hello; :); printf '%s' "$x""#,
            ),
            (
                r#"mapfile -t a < <(printf 'p\nq\n'); printf '%s,%s' "${a[0]}" "${a[1]}""#,
                r#"mapfile -t a < <(printf 'p\nq\n'; :); printf '%s,%s' "${a[0]}" "${a[1]}""#,
            ),
            (
                r#"read -r x < <(false); printf 'rc=%d' "$?""#,
                r#"read -r x < <(false; :); printf 'rc=%d' "$?""#,
            ),
        ];
        for (fast_src, slow_src) in pairs {
            let mut e_fast = crate::executor::Executor::new();
            let (out_fast, rc_fast) = crate::executor::shell_options::capture_stdout(|| {
                crate::script_driver::run_source(&mut e_fast, fast_src, false)
            });
            let mut e_slow = crate::executor::Executor::new();
            let (out_slow, rc_slow) = crate::executor::shell_options::capture_stdout(|| {
                crate::script_driver::run_source(&mut e_slow, slow_src, false)
            });
            assert_eq!(rc_fast, rc_slow, "rc mismatch for {fast_src}");
            assert_eq!(out_fast, out_slow, "stdout mismatch for {fast_src}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn mapfile_input_placeholder_is_a_waitable_child() {
        let mut exec = crate::executor::Executor::new();
        // Check the OS child independently of the shell's status cache.
        let pid = exec.register_input_procsub_status(37);
        let mut status = 0;
        // SAFETY: wait only for this executor's direct child.
        let waited = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
        assert_eq!(waited, pid as libc::pid_t);
        assert!(libc::WIFEXITED(status));
        assert_eq!(libc::WEXITSTATUS(status), 37);
        assert!(exec.reap_procsub_placeholder(pid, true));
    }

    #[test]
    fn mapfile_reaps_inline_inputs_but_keeps_each_wait_status() {
        let mut exec = crate::executor::Executor::new();
        for (script, expected) in [
            ("mapfile -t a < <(false)", 1),
            (r"readarray -n 1 -t a < <(printf 'a\nb\n')", 0),
        ] {
            assert_eq!(
                crate::script_driver::run_source(&mut exec, script, false),
                0
            );
            let pid = exec.shell_state.last_background_pid.unwrap();
            assert_eq!(exec.shell_state.last_procsub_pid, Some(pid));
            assert!(!exec
                .shell_state
                .job_table
                .procsub_placeholders
                .contains(&pid));
            assert_eq!(
                exec.shell_state.job_table.completed_statuses.get(&pid),
                Some(&expected)
            );
        }
        assert_eq!(exec.shell_state.job_table.completed_statuses.len(), 2);
    }

    #[test]
    fn draining_mapfile_prefills_small_producers_without_temp_files() {
        for builtin in ["mapfile", "readarray"] {
            let script = format!(r"{builtin} -t a < <(printf 'p\r\nq\0r\n')");
            let ast = crate::parser::parse(&crate::lexer::tokenize(&script));
            let mut exec = crate::executor::Executor::new();
            let (cmd, files) = exec
                .command_with_process_substitution_files(&ast.commands[0])
                .unwrap();
            assert!(files.inputs.is_empty(), "{script}");
            let target = cmd.redirect_in.unwrap().target;
            let fd = target.strip_prefix("/dev/fd/").unwrap().parse().unwrap();
            assert_eq!(exec.fd_table.read_all_bytes(fd).unwrap(), b"p\r\nq\0r\n");
        }
    }

    #[test]
    fn mapfile_early_stop_prefills_only_output_that_fits_the_pipe() {
        let mut exec = crate::executor::Executor::new();
        for source in [
            "printf 'a\\nb\\n'",
            "printf '%s\\n' a b",
            "echo hi",
            ":",
            "printf '100%%\\n'",
        ] {
            assert!(exec.procsub_source_fits_pipe_in_process(source), "{source}");
        }
        let long = format!("echo {}", "x".repeat(600));
        for source in [
            "printf '%s\\n' {1..30000}",
            "printf '%99999d' 1",
            r"printf %\99999d 1",
            "printf '%.99999d' 1",
            "printf '%*d' 99999 1",
            "echo $big",
            "echo *",
            "yes",
            long.as_str(),
        ] {
            assert!(
                !exec.procsub_source_fits_pipe_in_process(source),
                "{source}"
            );
        }

        // The prefilled and streamed forms agree, and the callback still
        // shares the input stream with the driver.
        for (args, body) in [
            ("-n 1 -t a", ":"),
            ("-n 2 -s 1 a", ":"),
            ("-C cb -c 1 -t a", "read -r z; echo \"$1 $2 $z ${#a[@]}\""),
            // A second open of the stream must not see consumed records.
            ("-C cb -c 1 -t a", "echo \"$2\"; cat /dev/stdin"),
        ] {
            let mut outputs = Vec::new();
            for tail in ["", "; :"] {
                let script = format!(
                    "cb() {{ {body}; }}; mapfile {args} < <(printf 'p\\nq\\nr\\ns\\n'{tail}); declare -p a"
                );
                exec = crate::executor::Executor::new();
                outputs.push(crate::executor::shell_options::capture_stdout(|| {
                    crate::script_driver::run_source(&mut exec, &script, false)
                }));
            }
            assert_eq!(outputs[0], outputs[1], "mapfile {args}");
        }
    }
}
