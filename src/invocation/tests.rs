use super::*;

#[test]
fn parses_combined_flags_and_command() {
    let args = vec![
        "-ne".into(),
        "-c".into(),
        "printf ok".into(),
        "demo".into(),
        "x".into(),
    ];
    let parsed = ShellInvocation::parse(&args).unwrap();
    assert_eq!(parsed.command.as_deref(), Some("printf ok"));
    assert!(parsed.shell_flags.contains(&("noexec".into(), true)));
    assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
    assert_eq!(parsed.positional_params, vec!["x"]);
}

/// shell.c:839-892 parse_long_options consumes a value-taking long
/// option's NEXT argv word inside its own walk, so the words behind
/// the value still parse as options — `bash --rcfile f -ic 'cmd'`
/// is GNU-valid (verified WSL GNU 5.3.20: rc sourced, `$-` himBHc).
/// The normalizer used to treat the value word as the first operand
/// (shell.c:899's rule, which belongs to the SHORT pass) and left
/// `-ic` unexpanded, so the loop reported `-ic: invalid option`.
#[test]
fn parses_short_cluster_after_long_option_value() {
    for args in [
        vec![
            "--rcfile".to_string(),
            "rc.sh".to_string(),
            "-ic".to_string(),
            "echo hi".to_string(),
        ],
        vec![
            "--init-file".to_string(),
            "rc.sh".to_string(),
            "-ic".to_string(),
            "echo hi".to_string(),
        ],
        vec![
            "--rcfile".to_string(),
            "rc.sh".to_string(),
            "-i".to_string(),
            "-c".to_string(),
            "echo hi".to_string(),
        ],
    ] {
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert_eq!(parsed.command.as_deref(), Some("echo hi"), "{args:?}");
        assert_eq!(parsed.rc_file.as_deref(), Some("rc.sh"), "{args:?}");
        assert!(parsed.interactive, "{args:?}");
    }
}

/// A value-taking long option at the END of argv still reports the
/// GNU missing-argument error (parse_long_options:867-871).
#[test]
fn rcfile_without_value_reports_requires_argument() {
    let error = ShellInvocation::parse(&["--rcfile".to_string()]).unwrap_err();
    assert!(
        error.contains("option requires an argument"),
        "got {error:?}"
    );
}

#[test]
fn parses_combined_login_command_flags() {
    // Harnesses (ZCode snapshot probe, tmux default-shell) spawn
    // `<shell> -lc '<script>'`; GNU bash accepts the combined form.
    let args = vec!["-lc".into(), "env -0".into()];
    let parsed = ShellInvocation::parse(&args).unwrap();
    assert_eq!(parsed.command.as_deref(), Some("env -0"));
    assert!(parsed.login);

    let interactive = ShellInvocation::parse(&["-ilc".into(), "env -0".into()]).unwrap();
    assert_eq!(interactive.command.as_deref(), Some("env -0"));
    assert!(interactive.login && interactive.interactive);
}

#[test]
fn login_invocation_reports_login_shell_shopt() {
    // GNU: `bash -l -c 'shopt login_shell'` is on; frameworks probe
    // `shopt -q login_shell`. A plain invocation must leave it off.
    let login = ShellInvocation::parse(&["-l".into(), "-c".into(), "true".into()]).unwrap();
    let mut executor = crate::executor::Executor::new();
    login
        .apply_to_executor_before_startup(&mut executor)
        .unwrap();
    assert!(crate::builtins::shopt::option_enabled(
        &executor.shell_state.env_vars,
        "login_shell"
    ));

    let plain = ShellInvocation::parse(&["-c".into(), "true".into()]).unwrap();
    let mut plain_executor = crate::executor::Executor::new();
    plain
        .apply_to_executor_before_startup(&mut plain_executor)
        .unwrap();
    assert!(!crate::builtins::shopt::option_enabled(
        &plain_executor.shell_state.env_vars,
        "login_shell"
    ));
}

// rubash#382: GNU shell.c parse_shell_options (shell.c:931-958) lets
// `o`/`O` in a combined option take the NEXT argv word as their value.
// `-eo pipefail -c ...` is a common CI/Makefile invocation, so the
// clustered form must match the separated one byte for byte.

#[test]
fn clustered_value_option_consumes_the_next_argv() {
    let clustered =
        ShellInvocation::parse(&["-eo".into(), "pipefail".into(), "-c".into(), "true".into()])
            .unwrap();
    let separated = ShellInvocation::parse(&[
        "-e".into(),
        "-o".into(),
        "pipefail".into(),
        "-c".into(),
        "true".into(),
    ])
    .unwrap();
    assert_eq!(clustered.shell_flags, separated.shell_flags);
    assert!(clustered.shell_flags.contains(&("errexit".into(), true)));
    assert!(clustered.shell_flags.contains(&("pipefail".into(), true)));
    assert_eq!(clustered.command.as_deref(), Some("true"));
}

#[test]
fn clustered_value_option_after_other_flags_still_takes_next_argv() {
    // `-euo pipefail`: `e` and `u` are boolean, `o` takes `pipefail`.
    let parsed =
        ShellInvocation::parse(&["-euo".into(), "pipefail".into(), "-c".into(), "true".into()])
            .unwrap();
    assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
    assert!(parsed.shell_flags.contains(&("nounset".into(), true)));
    assert!(parsed.shell_flags.contains(&("pipefail".into(), true)));
    assert_eq!(parsed.command.as_deref(), Some("true"));
}

#[test]
fn clustered_value_option_does_not_take_the_rest_of_the_cluster() {
    // GNU takes the next ARGV word, not the cluster tail: the letters
    // after `o` stay flags, so `-eopipefail` binds the following `-c`
    // as the option name (and later fails) rather than setting
    // pipefail. Pin the flag scanning shape.
    let parsed =
        ShellInvocation::parse(&["-eop".into(), "pipefail".into(), "-c".into(), "true".into()])
            .unwrap();
    // `p` is `privileged` (a flag), and the option name is `pipefail`
    // from the next argv — the letters after `o` are not swallowed as
    // the value.
    assert!(parsed.shell_flags.contains(&("privileged".into(), true)));
    assert_eq!(
        parsed
            .shell_flags
            .iter()
            .filter(|(name, _)| name == "pipefail")
            .count(),
        1
    );
}

#[test]
fn clustered_shopt_option_consumes_the_next_argv() {
    let parsed =
        ShellInvocation::parse(&["-eO".into(), "extglob".into(), "-c".into(), "true".into()])
            .unwrap();
    assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
    assert_eq!(parsed.shopt_flags, vec![("extglob".into(), true)]);
    assert_eq!(parsed.command.as_deref(), Some("true"));
}

#[test]
fn clustered_plus_value_option_carries_the_sign() {
    let parsed =
        ShellInvocation::parse(&["+eo".into(), "pipefail".into(), "-c".into(), "true".into()])
            .unwrap();
    assert_eq!(
        parsed.shell_flags,
        vec![("errexit".into(), false), ("pipefail".into(), false),]
    );
    assert_eq!(parsed.command.as_deref(), Some("true"));
}

#[test]
fn cluster_after_the_script_is_a_positional_parameter() {
    // GNU stops option parsing at the first non-option word: a
    // `-`-looking word after the script name is an ordinary positional,
    // not a flag cluster to expand.
    let parsed =
        ShellInvocation::parse(&["script.sh".into(), "-eo".into(), "pipefail".into()]).unwrap();
    assert_eq!(parsed.script.as_deref(), Some("script.sh"));
    assert_eq!(parsed.positional_params, vec!["-eo", "pipefail"]);
}

#[test]
fn parses_compat_options_after_c_before_command_string() {
    let args = vec![
        "-c".into(),
        "-l".into(),
        "--norc".into(),
        "-e".into(),
        "printf ok".into(),
        "demo".into(),
        "x".into(),
    ];
    let parsed = ShellInvocation::parse(&args).unwrap();
    assert!(parsed.login);
    assert!(parsed.no_rc);
    assert!(parsed.shell_flags.contains(&("errexit".into(), true)));
    assert_eq!(parsed.command.as_deref(), Some("printf ok"));
    assert_eq!(parsed.command_name.as_deref(), Some("demo"));
    assert_eq!(parsed.positional_params, vec!["x"]);
}

#[test]
fn parses_full_bash_invocation_surface() {
    let args = vec![
        "--posix".into(),
        "--norc".into(),
        "--noprofile".into(),
        "--noediting".into(),
        "-i".into(),
        "-D".into(),
        "--rcfile".into(),
        "custom.rc".into(),
        "-c".into(),
        "true".into(),
    ];
    let parsed = ShellInvocation::parse(&args).unwrap();
    assert!(parsed.posix);
    assert!(parsed.no_rc);
    assert!(parsed.no_profile);
    assert!(parsed.no_editing);
    assert!(parsed.interactive);
    assert!(parsed.dump_strings);
    assert_eq!(parsed.rc_file.as_deref(), Some("custom.rc"));
    assert_eq!(parsed.command.as_deref(), Some("true"));
}

#[test]
fn parses_dump_po_pretty_print_debugger_and_long_flags() {
    let args = vec![
        "--dump-po-strings".into(),
        "--pretty-print".into(),
        "--debugger".into(),
        "--restricted".into(),
        "--verbose".into(),
        "--init-file".into(),
        "alt.rc".into(),
    ];
    let parsed = ShellInvocation::parse(&args).unwrap();
    assert!(parsed.dump_strings);
    assert!(parsed.dump_po);
    assert!(parsed.pretty_print);
    assert!(parsed.debugger);
    assert!(!parsed.debug);
    assert!(parsed.restricted);
    assert!(parsed.shell_flags.contains(&("verbose".into(), true)));
    assert_eq!(parsed.rc_file.as_deref(), Some("alt.rc"));
}

#[test]
fn parses_plus_d_as_dump_strings() {
    // GNU shell.c:960-964: case 'D' fires for either sign
    // (oracle-probed: `bash +D script` dumps, never executes).
    let parsed = ShellInvocation::parse(&["+D".into(), "script.sh".into()]).unwrap();
    assert!(parsed.dump_strings);
    assert!(!parsed.dump_po);
    assert_eq!(parsed.script.as_deref(), Some("script.sh"));
}

#[test]
fn parses_debug_and_debugger_as_distinct_flags() {
    // GNU shell.c:255-257: --debug and --debugger set different internal
    // variables; ours split the same way (debug = extdebug extension,
    // debugger = bashdb starter mode).
    let parsed = ShellInvocation::parse(&["--debug".to_string()]).unwrap();
    assert!(parsed.debug);
    assert!(!parsed.debugger);
    let both = ShellInvocation::parse(&["--debug".to_string(), "--debugger".to_string()]).unwrap();
    assert!(both.debug && both.debugger);
}

#[test]
fn parses_combined_flags_with_interactive_and_dump() {
    let args = vec!["-iDc".into(), "printf hi".into()];
    let parsed = ShellInvocation::parse(&args).unwrap();
    assert!(parsed.interactive);
    assert!(parsed.dump_strings);
    assert_eq!(parsed.command.as_deref(), Some("printf hi"));
}

#[test]
fn maps_all_short_set_flags_to_option_names() {
    let args = vec!["-abefhkmnprtuvxBCEHPT".into(), "script.sh".into()];
    let parsed = ShellInvocation::parse(&args).unwrap();
    for name in [
        "allexport",
        "notify",
        "errexit",
        "noglob",
        "hashall",
        "keyword",
        "monitor",
        "noexec",
        "privileged",
        "onecmd",
        "nounset",
        "verbose",
        "xtrace",
        "braceexpand",
        "noclobber",
        "errtrace",
        "histexpand",
        "physical",
        "functrace",
    ] {
        assert!(
            parsed.shell_flags.contains(&(name.to_string(), true)),
            "missing set flag {name}"
        );
    }
    assert_eq!(parsed.script.as_deref(), Some("script.sh"));
    assert!(parsed.restricted);
}

#[test]
fn login_profile_chain_prefers_bash_profile_then_falls_back() {
    // /etc/profile always leads (when present); the personal file is the
    // FIRST existing of bash_profile > bash_login > profile, never all.
    let set = |present: &[&str]| {
        let owned: Vec<String> = present.iter().map(|p| p.to_string()).collect();
        move |p: &str| owned.iter().any(|candidate| candidate == p)
    };
    let files = crate::invocation::login_profile_files(
        "/home/u",
        set(&[
            "/etc/profile",
            "/home/u/.bash_profile",
            "/home/u/.bash_login",
            "/home/u/.profile",
        ]),
    );
    assert_eq!(files, vec!["/etc/profile", "/home/u/.bash_profile"]);

    // Fallback order: bash_login when bash_profile is missing.
    let files = crate::invocation::login_profile_files(
        "/home/u",
        set(&["/etc/profile", "/home/u/.bash_login", "/home/u/.profile"]),
    );
    assert_eq!(files, vec!["/etc/profile", "/home/u/.bash_login"]);

    // Final fallback .profile; missing /etc/profile is silently skipped.
    let files = crate::invocation::login_profile_files("/home/u", set(&["/home/u/.profile"]));
    assert_eq!(files, vec!["/home/u/.profile"]);

    // Nothing exists: the chain is empty, not an error.
    assert!(crate::invocation::login_profile_files("/home/u", set(&[])).is_empty());
}

#[test]
fn nonlogin_interactive_chain_is_personal_rc_only() {
    // rubash#2536: no system-rc slot — execute_bashrc_file reads
    // SYS_BASHRC only under #ifdef, undefined in the baseline
    // build, so an existing /etc/bash.bashrc never enters the
    // chain (its unconditional PS1 assignment used to clobber the
    // environment-imported PS1 on Debian/Ubuntu hosts).
    let set = |present: &[&str]| {
        let owned: Vec<String> = present.iter().map(|p| p.to_string()).collect();
        move |p: &str| owned.iter().any(|candidate| candidate == p)
    };
    let files = crate::invocation::nonlogin_interactive_files(
        "/home/u",
        None,
        set(&["/etc/bash.bashrc", "/home/u/.bashrc"]),
    );
    assert_eq!(files, vec!["/home/u/.bashrc"]);

    // The personal rc runs whether or not a system rc exists.
    let files =
        crate::invocation::nonlogin_interactive_files("/home/u", None, set(&["/home/u/.bashrc"]));
    assert_eq!(files, vec!["/home/u/.bashrc"]);

    // --rcfile replaces the personal rc; a present system rc
    // still contributes nothing.
    let files = crate::invocation::nonlogin_interactive_files(
        "/home/u",
        Some("custom.rc"),
        set(&["/etc/bash.bashrc"]),
    );
    assert_eq!(files, vec!["custom.rc"]);
}

#[test]
fn nonlogin_interactive_personal_slot_is_fallback_only() {
    // rubash#1158 fallback-only: ~/.niubashrc owns the personal slot
    // when it exists; ~/.bashrc is the migration fallback and the two
    // NEVER stack (owner decision — one config file, one blast radius;
    // stacking stays explicit via `source ~/.bashrc` in .niubashrc).
    let set = |present: &[&str]| {
        let owned: Vec<String> = present.iter().map(|p| p.to_string()).collect();
        move |p: &str| owned.iter().any(|candidate| candidate == p)
    };
    let files = crate::invocation::nonlogin_interactive_files(
        "/home/u",
        None,
        set(&["/home/u/.bashrc", "/home/u/.niubashrc"]),
    );
    assert_eq!(files, vec!["/home/u/.niubashrc"]);

    // .niubashrc alone is a valid personal rc (existing niu users).
    let files = crate::invocation::nonlogin_interactive_files(
        "/home/u",
        None,
        set(&["/home/u/.niubashrc"]),
    );
    assert_eq!(files, vec!["/home/u/.niubashrc"]);

    // --rcfile replaces the WHOLE personal slot — neither default is
    // sourced alongside it (GNU bashrc_file semantics, #1158 design).
    let files = crate::invocation::nonlogin_interactive_files(
        "/home/u",
        Some("custom.rc"),
        set(&["/home/u/.bashrc", "/home/u/.niubashrc"]),
    );
    assert_eq!(files, vec!["custom.rc"]);
}

#[test]
fn dash_s_continues_option_parsing_and_drops_end_of_options_marker() {
    // niubash#1356 / GNU shell.c:897-966: `-s` sets read_stdin without ending
    // option parsing, so `--` / `-` is consumed as end-of-options rather than
    // kept as $1, and options after `-s` (or clustered like `-se`) still apply.
    for marker in ["--", "-"] {
        let parsed =
            ShellInvocation::parse(&["-s".into(), marker.into(), "x".into(), "y".into()]).unwrap();
        assert!(parsed.read_stdin, "marker={marker}");
        assert_eq!(parsed.script, None, "marker={marker}");
        assert_eq!(parsed.positional_params, vec!["x", "y"], "marker={marker}");
    }

    let empty = ShellInvocation::parse(&["-s".into(), "--".into()]).unwrap();
    assert!(empty.read_stdin);
    assert_eq!(empty.script, None);
    assert!(empty.positional_params.is_empty());

    let after_marker =
        ShellInvocation::parse(&["-s".into(), "--".into(), "-e".into(), "x".into()]).unwrap();
    assert!(after_marker.read_stdin);
    assert!(after_marker.shell_flags.is_empty());
    assert_eq!(after_marker.positional_params, vec!["-e", "x"]);

    for args in [
        vec![
            "-s".into(),
            "-e".into(),
            "--".into(),
            "x".into(),
            "y".into(),
        ],
        vec!["-s".into(), "-e".into(), "x".into(), "y".into()],
        vec!["-se".into(), "x".into(), "y".into()],
    ] {
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert!(parsed.read_stdin, "args={args:?}");
        assert_eq!(parsed.script, None, "args={args:?}");
        assert!(
            parsed.shell_flags.contains(&("errexit".into(), true)),
            "args={args:?}"
        );
        assert_eq!(parsed.positional_params, vec!["x", "y"], "args={args:?}");
    }

    for args in [
        vec![
            "-s".into(),
            "-c".into(),
            "echo hi".into(),
            "name0".into(),
            "arg1".into(),
        ],
        vec![
            "-c".into(),
            "-s".into(),
            "echo hi".into(),
            "name0".into(),
            "arg1".into(),
        ],
    ] {
        let parsed = ShellInvocation::parse(&args).unwrap();
        assert_eq!(parsed.command.as_deref(), Some("echo hi"), "args={args:?}");
        assert_eq!(
            parsed.command_name.as_deref(),
            Some("name0"),
            "args={args:?}"
        );
        assert_eq!(parsed.positional_params, vec!["arg1"], "args={args:?}");
    }
}
