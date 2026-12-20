use super::*;

#[test]
fn utf8_invalid_option_is_not_widened_as_latin1() {
    assert!(matches!(
        scan(&["-é".to_string()]),
        ScanOutcome::InvalidOption('é')
    ));
    assert!(matches!(
        scan(&["-a中".to_string()]),
        ScanOutcome::InvalidOption('中')
    ));
}

/// rubash#4475 — the Windows emulation's enforcement model. These run
/// only where `plat` is the emulated table; on unix the same builtins
/// go through real getrlimit/setrlimit and the issue's guard-script
/// AC is carried by the kernel itself (the `ulimit -f` + dd SIGXFSZ
/// pins: rubash#1493, rubash#2697, rubash#2769).
#[cfg(all(test, windows))]
mod windows_emulation {
    use super::*;

    /// Drive the builtin against one VarTable; returns (rc, stdout,
    /// stderr). `virtualized` is false — the top-level dispatch.
    fn run_in(vars: &mut VarTable, args: &[&str]) -> (i32, String, String) {
        let args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let rc =
            execute_with_io(&args, vars, false, &mut stdout, &mut stderr).expect("no io error");
        (
            rc,
            String::from_utf8(stdout).expect("utf8 stdout"),
            String::from_utf8(stderr).expect("utf8 stderr"),
        )
    }

    fn cell(vars: &VarTable, option: char) -> Option<(u64, u64)> {
        vars.get(&key(option)).map(|c| parse_limit_cell(c))
    }

    /// The issue's seed: `ulimit -n 99999999` was accepted rc=0 and
    /// read back 99999999 — above the hard limit the shell itself
    /// reports (1048576). Now the set fails "Operation not
    /// permitted" rc 1 (the Git Bash oracle's text) and the
    /// read-back stays at the defaults.
    #[test]
    fn set_above_hard_is_rejected_and_readback_unchanged() {
        let mut vars = VarTable::default();
        let (rc, stdout, stderr) = run_in(&mut vars, &["-n", "99999999"]);
        assert_eq!(rc, EXECUTION_FAILURE);
        assert_eq!(stdout, "");
        assert!(
            stderr.contains("open files: cannot modify limit: Operation not permitted"),
            "stderr: {stderr}"
        );
        assert_eq!(cell(&vars, 'n'), None);
        let (rc_soft, stdout_soft, _) = run_in(&mut vars, &["-Sn"]);
        assert_eq!(rc_soft, EXECUTION_SUCCESS);
        assert_eq!(stdout_soft, "10240\n");
        let (rc_hard, stdout_hard, _) = run_in(&mut vars, &["-Hn"]);
        assert_eq!(rc_hard, EXECUTION_SUCCESS);
        assert_eq!(stdout_hard, "1048576\n");
    }

    /// A hard-raise-only set (`ulimit -Hn`) hits the same EPERM;
    /// setting the hard side to its current value (no raise) still
    /// succeeds.
    #[test]
    fn hard_raise_alone_is_rejected_no_raise_succeeds() {
        let mut vars = VarTable::default();
        let (rc, _, stderr) = run_in(&mut vars, &["-Hn", "2097152"]);
        assert_eq!(rc, EXECUTION_FAILURE);
        assert!(
            stderr.contains("cannot modify limit: Operation not permitted"),
            "stderr: {stderr}"
        );
        assert_eq!(cell(&vars, 'n'), None);
        let (rc_ok, _, _) = run_in(&mut vars, &["-Hn", "1048576"]);
        assert_eq!(rc_ok, EXECUTION_SUCCESS);
        assert_eq!(cell(&vars, 'n'), Some((10240, 1048576)));
    }

    /// The plain no-flag set is soft|hard, so `ulimit -n unlimited`
    /// is a hard raise and fails EPERM like GNU non-root.
    #[test]
    fn plain_unlimited_set_is_a_hard_raise_and_fails() {
        let mut vars = VarTable::default();
        let (rc, _, stderr) = run_in(&mut vars, &["-n", "unlimited"]);
        assert_eq!(rc, EXECUTION_FAILURE);
        assert!(
            stderr.contains("cannot modify limit: Operation not permitted"),
            "stderr: {stderr}"
        );
        assert_eq!(cell(&vars, 'n'), None);
    }

    /// Every resource without a Windows enforcement point refuses
    /// the set with the Git Bash oracle's errno text (rc 1), and no
    /// cell is recorded — a read-back can no longer echo a value
    /// nothing enforces. (MSYS accepts `-s`/`-c` sets without
    /// enforcing or even persisting them; the issue's AC — refuse
    /// what cannot be enforced — governs instead.)
    #[test]
    fn unenforceable_sets_are_refused_like_the_oracle() {
        for (args, description) in [
            (vec!["-f", "1"], "file size"),
            (vec!["-f", "0"], "file size"),
            (vec!["-f", "unlimited"], "file size"),
            (vec!["-t", "1"], "cpu time"),
            (vec!["-v", "1"], "virtual memory"),
            (vec!["-s", "1"], "stack size"),
            (vec!["-c", "100"], "core file size"),
            (vec!["-u", "4096"], "max user processes"),
            (vec!["-d", "1"], "data seg size"),
        ] {
            let mut vars = VarTable::default();
            let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
            let arg_refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            let (rc, stdout, stderr) = run_in(&mut vars, &arg_refs);
            assert_eq!(rc, EXECUTION_FAILURE, "ulimit {args:?} must fail");
            assert_eq!(stdout, "", "ulimit {args:?} must not print");
            assert!(
                stderr.contains(&format!(
                    "{description}: cannot modify limit: Invalid argument"
                )),
                "ulimit {args:?}: stderr {stderr:?}"
            );
            let letter = args[0].chars().nth(1).expect("option letter");
            assert_eq!(cell(&vars, letter), None, "ulimit {args:?} recorded a cell");
        }
    }

    /// The guard-script property (the issue's title): a
    /// `ulimit -f 1 || exit` guard must actually trip — the builtin
    /// reports failure so `||` fires.
    #[test]
    fn guard_style_conditional_trips_on_refused_set() {
        let mut vars = VarTable::default();
        let (rc, _, _) = run_in(&mut vars, &["-f", "1"]);
        assert_eq!(rc, EXECUTION_FAILURE);
    }

    /// `-p` keeps its pre-existing fiction (a kernel constant is not
    /// a limit — EINVAL on both oracle platforms).
    #[test]
    fn pipe_size_set_stays_refused() {
        let mut vars = VarTable::default();
        let (rc, _, stderr) = run_in(&mut vars, &["-p", "1"]);
        assert_eq!(rc, EXECUTION_FAILURE);
        assert!(
            stderr.contains("pipe size: cannot modify limit: Invalid argument"),
            "stderr: {stderr}"
        );
    }

    /// The one settable resource keeps GNU's kernel invariants: a
    /// soft set within the hard succeeds (lower and raise) and the
    /// read-back reflects it; a soft raise past the hard fails
    /// EINVAL; a hard lower below the current soft fails EINVAL
    /// (the submitted pair would be kernel-invalid).
    #[test]
    fn open_files_sets_follow_gnu_pair_semantics() {
        let mut vars = VarTable::default();
        let (rc, _, _) = run_in(&mut vars, &["-Sn", "4096"]);
        assert_eq!(rc, EXECUTION_SUCCESS);
        assert_eq!(cell(&vars, 'n'), Some((4096, 1048576)));
        let (rc, stdout, _) = run_in(&mut vars, &["-Sn"]);
        assert_eq!(rc, EXECUTION_SUCCESS);
        assert_eq!(stdout, "4096\n");
        let (rc, _, _) = run_in(&mut vars, &["-Sn", "500000"]);
        assert_eq!(rc, EXECUTION_SUCCESS);
        let (rc, stdout, _) = run_in(&mut vars, &["-Sn"]);
        assert_eq!(rc, EXECUTION_SUCCESS);
        assert_eq!(stdout, "500000\n");
        let (rc, _, stderr) = run_in(&mut vars, &["-Sn", "unlimited"]);
        assert_eq!(rc, EXECUTION_FAILURE);
        assert!(
            stderr.contains("open files: cannot modify limit: Invalid argument"),
            "stderr: {stderr}"
        );
        let (rc, _, stderr) = run_in(&mut vars, &["-Hn", "16"]);
        assert_eq!(rc, EXECUTION_FAILURE);
        assert!(
            stderr.contains("open files: cannot modify limit: Invalid argument"),
            "stderr: {stderr}"
        );
        // The plain no-flag set moves both sides when no raise is
        // involved (ulimit.def: mode==0 + setting = soft|hard).
        let mut fresh = VarTable::default();
        let (rc, _, _) = run_in(&mut fresh, &["-n", "2048"]);
        assert_eq!(rc, EXECUTION_SUCCESS);
        assert_eq!(cell(&fresh, 'n'), Some((2048, 2048)));
    }
}
