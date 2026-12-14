//! Rubash - A Rust implementation of GNU Bash
//!
//! Run with: cargo run

use rubash::executor::Executor;
use rubash::script_driver::{
    check_binary_file, finish_shell, prepare_interactive_history, run_interactive_stdin,
    run_script_with_history, run_source, run_source_with_line_offset, script_may_set_onecmd,
    script_uses_aliases, script_uses_history, script_uses_runtime_parse_gates,
};
use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};

/// Drop environment entries Windows can hand a process but Unicode cannot represent.
///
/// An inherited entry can hold an unpaired surrogate, and `std::env::vars()` panics on one
/// (`library/std/src/env.rs`). GNU bash reads its environment as bytes and carries an entry it cannot
/// decode as an opaque string; this engine's variable table is Unicode, so the honest equivalent is to
/// lose that one variable rather than abort before the first command runs.
fn drop_undecodable_environment_entries() {
    let undecodable = std::env::vars_os()
        .filter(|(name, value)| name.to_str().is_none() || value.to_str().is_none())
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    for name in undecodable {
        std::env::remove_var(name);
    }
}

/// rubash#2129: this process's OWN invocation shape, recorded by the
/// argv[0]/argv handling in this file as it runs — never imported from
/// the environment. GNU decides startup behavior from the invocation
/// itself: shell.c:540-549 makes a shell interactive only for
/// `forced_interactive` (the `-i` flag) or the no-operand tty pair, and
/// shell.c:497-503 sets LOGIN_SHELL only from `-l`/`--login` (with the
/// argv[0] `-` mark at shell.c set_shell_name). The
/// `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL` env carriers are
/// session state written by the shell that owns the session; an
/// interactive parent exports them to every child, so a plain `-c`
/// child that merely INHERITED them must not adopt the parent's
/// startup behavior — with an rc/profile line that respawns the shell
/// (fzf's `__fzf_orig_completion < <(complete -p ...)`), each
/// generation re-sourced the startup files and respawned again,
/// recursing without bound. The startup-shape decision therefore
/// reads these statics, and the env carriers keep serving only the
/// in-session faces (option state, `$-`, the exit echo) they already
/// serve.
static OWN_INTERACTIVE_SHELL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static OWN_LOGIN_SHELL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// GNU shell.c set_shell_name's act_like_sh: this process was invoked
/// under the name `sh` (a leading `-` login mark is stripped before
/// the comparison). GNU's run_startup_files branches on it
/// (shell.c:1216, 1238) — a sh shell reads $ENV when interactive and
/// never reads $BASH_ENV — so the startup chain needs the fact beside
/// the OWN_* shape statics, recorded by apply_invocation_shell_mode
/// from this process's own invocation name, never from the env.
static OWN_ACT_LIKE_SH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn own_act_like_sh() -> bool {
    OWN_ACT_LIKE_SH.load(std::sync::atomic::Ordering::Relaxed)
}

fn own_interactive_shell() -> bool {
    OWN_INTERACTIVE_SHELL.load(std::sync::atomic::Ordering::Relaxed)
}

fn own_login_shell() -> bool {
    OWN_LOGIN_SHELL.load(std::sync::atomic::Ordering::Relaxed)
}

/// rubash#2133: run_startup_files' run-once guard as a process-local
/// static. It used to be the `__RUBASH_STARTUP_FILES_DONE` env carrier,
/// which Executor::set_env mirrors into the process env — so every
/// child inherited "startup files already ran" from its parent, and a
/// genuine nested login shell (`rubash -lc 'rubash -lc true'`) skipped
/// its own profile chain entirely. As a static the guard still runs
/// the chain at most once per process, but it can never cross a spawn
/// boundary: DONE never enters any child's environment.
static STARTUP_FILES_DONE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
fn mask_parked_initial_thread_signals() -> Option<libc::sigset_t> {
    // rubash#4630: the initial OS thread only parks in `handle.join()` while
    // the shell runs on `rubash-main`. If the parked thread leaves signals
    // unblocked, Linux delivers process-directed signals (SIGINT/SIGTERM/...)
    // to the parked thread first, racing with `rubash-main` across CPUs when a
    // group SIGINT kills both the foreground child and the shell. Blocking
    // async signals on the parked thread and restoring the original mask on
    // `rubash-main` guarantees synchronous, single-threaded delivery semantics
    // matching GNU bash.
    unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        if libc::sigfillset(&mut block) != 0 {
            return None;
        }
        for sig in [
            libc::SIGSEGV,
            libc::SIGBUS,
            libc::SIGFPE,
            libc::SIGILL,
            libc::SIGABRT,
            libc::SIGTRAP,
            libc::SIGSYS,
        ] {
            libc::sigdelset(&mut block, sig);
        }
        if libc::pthread_sigmask(libc::SIG_SETMASK, &block, &mut old) != 0 {
            return None;
        }
        Some(old)
    }
}

fn main() {
    drop_undecodable_environment_entries();

    #[cfg(unix)]
    let saved_sigmask = mask_parked_initial_thread_signals();

    let code = match std::thread::Builder::new()
        .name("rubash-main".to_string())
        // GNU variables.c FUNCNEST: 0/unset means no limit, so recursion
        // depth is bounded only by the real stack. Debug frames in the
        // executor's call chain run ~150KB each; 512MiB (reserved, not
        // committed) covers func4.sub's FUNCNEST=0 recursion to f=201
        // with headroom for deeper user recursion.
        .stack_size(512 * 1024 * 1024)
        .spawn(move || {
            #[cfg(unix)]
            if let Some(old) = saved_sigmask {
                unsafe {
                    libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
                }
            }
            run_main()
        }) {
        Ok(handle) => handle.join().unwrap_or(1),
        Err(err) => {
            eprintln!("rubash: failed to spawn main thread: {err}");
            1
        }
    };
    #[cfg(feature = "alloc-counter")]
    emit_alloc_stats_if_configured();
    std::process::exit(code);
}

#[cfg(feature = "alloc-counter")]
fn emit_alloc_stats_if_configured() {
    let stats = rubash::alloc_stats();
    let Some(target) = env::var_os("RUBASH_ALLOC_STATS") else {
        return;
    };
    if target.is_empty() || target == "0" {
        return;
    }
    let line = format!(
        "alloc_count={} dealloc_count={} realloc_count={} alloc_bytes={} live_bytes={} peak_bytes={}\n",
        stats.alloc_count,
        stats.dealloc_count,
        stats.realloc_count,
        stats.alloc_bytes,
        stats.live_bytes,
        stats.peak_bytes,
    );
    if target == "1" || target == "stderr" || target == "-" {
        let _ = io::stderr().write_all(line.as_bytes());
    } else if let Ok(mut file) = fs::File::create(&target) {
        let _ = file.write_all(line.as_bytes());
    } else {
        let _ = io::stderr().write_all(line.as_bytes());
    }
}

fn run_main() -> i32 {
    // rubash#2233: GNU calls check_dev_tty from main (shell.c:410)
    // before dispatching any mode — a session leader started on a
    // bare tty slave acquires it as its controlling terminal here,
    // which is what later delivers SIGHUP on hangup. The library
    // interactive entry repeats the (idempotent) acquisition for
    // hosts that embed the engine instead of this binary.
    rubash::script_driver::acquire_controlling_terminal();
    // Initialize locale state from environment (LC_ALL > LC_CTYPE > LANG)
    rubash::locale::init_locale();

    // rubash#1175: this process IS the shell, so a top-level `exec` may
    // replace its image for real (GNU shell_execve) instead of being
    // simulated by a child process with a different PID. Library hosts
    // (niubash) never opt in — their process is not the shell's.
    rubash::builtins::exec::enable_process_replacement();

    // rubash#2345: this process IS the shell, so a same-shell script
    // child (`"$THIS_SH" child.sh`, or a shebangless script this shell
    // would interpret after ENOEXEC) is spawned as a real child
    // process with its own pid, signal domain, and trap domain (GNU
    // execute_cmd.c:6139 shell_execve in the forked child), not run
    // in-process. Library hosts (niubash) never opt in — the
    // in-process emulation is their only sound model.
    rubash::builtins::exec::enable_real_shell_children();

    // rubash#4296: this process IS the shell, so the shell-exit
    // sweep may hand deferred procsub bodies to a detached re-exec
    // of this binary (the --internal-procsub-body dispatch below)
    // instead of running them synchronously on the exiting thread.
    rubash::builtins::exec::enable_detached_procsub_finish();

    // rubash#590: the bash.exe shim (src/bin/bash.rs) erases Windows argv[0]
    // when it re-execs this engine, so the invocation face travels in
    // NIU_INVOKED_AS (rubash#504 forwarded the sh/ash faces for the POSIX
    // contract; #590 extends the forward to every shell face). GNU
    // set_shell_name (shell.c:1778-1806) binds dollar_vars[0] AND the
    // sh/su/rbash contracts to that same argv[0], so the forwarded name is
    // the honest reconstruction of the erased argv[0]: it ranks ahead of the
    // process argv[0] path and behind an explicit BASH_ARGV0 import
    // (variables.c:1547-1555, which GNU itself ranks above argv[0]).
    // Consumed BEFORE the executor imports the process environment — it
    // describes how THIS process was invoked, never a shell variable or a
    // child-inheritable setting (the same consume-on-read rule the niubash
    // runtime host applies). rubash#4205 audit: this block and the
    // carrier strip below are the binary's own single-threaded startup
    // (no Executor or Session exists yet, no thread has been spawned) —
    // the only place process-environment writes remain; execution paths
    // write the session environment view instead.
    let invoked_as = env::var("NIU_INVOKED_AS").ok().filter(|v| !v.is_empty());
    if invoked_as.is_some() {
        env::remove_var("NIU_INVOKED_AS");
    }
    // rubash#2129/#2133: the intra-process startup-carrier family is
    // THIS process's private startup bookkeeping, never an inheritable
    // setting: __RUBASH_STARTUP_FILES_DONE (run_startup_files' run-once
    // guard — a process-local static since #2133, stripped here so a
    // stale inherited copy cannot re-enter through any other reader),
    // __RUBASH_SOURCED_RC (the rc file THIS process's startup chain
    // already sourced), and the --noprofile/--norc suppressors
    // __RUBASH_NO_PROFILE/__RUBASH_NO_RC. Executor::set_env records
    // __RUBASH_* markers in the session environment view, which projects
    // them into spawned children, so every child of a
    // shell that ran its startup inherits copies describing the
    // PARENT's startup, not this invocation: an inherited DONE made a
    // genuine nested `rubash -lc 'rubash -lc true'` skip its own
    // profile chain, and an inherited __RUBASH_NO_PROFILE defeated an
    // explicit `-l` on this process's own argv. Strip the family
    // consume-on-read — the same rule as NIU_INVOKED_AS above — before
    // Executor::new imports the process environment; after this point
    // only this process's own argv (--noprofile/--norc arms in
    // run_args/parse_long_options) may arm the suppressors again.
    for carrier in [
        "__RUBASH_STARTUP_FILES_DONE",
        "__RUBASH_SOURCED_RC",
        "__RUBASH_NO_PROFILE",
        "__RUBASH_NO_RC",
    ] {
        env::remove_var(carrier);
    }
    let mut args: Vec<String> = env::args().collect();
    // niubash#362: a respawned async `&` child too large for the
    // OS command line arrives with its `-c` script named by
    // __RUBASH_CMD_FILE; splice it back into argv here, before anything reads
    // it and before the executor imports the process environment.
    rubash::invocation::materialize_command_file(&mut args);
    // rubash#866: consume the background-wrapper spawn handshake (the
    // --internal-bg-wrapper=<nonce> argv flag + the matching
    // __RUBASH_BACKGROUND_WRAPPER env nonce) before any parser or the
    // `--internal-*` dispatch below sees it; the env key is scrubbed
    // unconditionally so a user-forged value can neither arm the wrapper
    // role nor leak into children. Also runs for plain invocations, where
    // it is just the scrub — and (rubash#873) the run itself marks this
    // process as a handshake consumer, which licenses the wrapper spawn
    // site to attach the argv flag to respawns; host CLIs that never call
    // this get env-only respawns and never see the niu-specific flag.
    rubash::script_driver::consume_background_wrapper_handshake(&mut args);
    // rubash#1035: an asynchronous-job respawn starts with SIGINT/SIGQUIT
    // ignored (GNU execute_cmd.c setup_async_signals, job_control == 0).
    // Consume the spawn-site marker here — before the executor seeds the
    // trap table and captures kernel entry dispositions — so the ignore is
    // in place for both. Runs for plain invocations too, where it is just
    // the scrub.
    #[cfg(unix)]
    rubash::builtins::kill::apply_async_child_entry_ignores();
    let invocation_name = invoked_as.clone().or_else(|| args.first().cloned());
    if let Some(name) = args
        .get(1)
        .and_then(|arg| arg.strip_prefix("--internal-"))
        .filter(|name| matches!(*name, "yes" | "head" | "wc"))
    {
        run_internal_pipeline_utility(name, &args[2..]);
    }
    // rubash#154 identity disclosure: engine-specific meta flag, handled
    // before the GNU option parser (like --internal-*), so the GNU
    // long-option contract (LONG_OPTIONS table / show_shell_usage byte
    // parity with bash 5.3) stays untouched.
    // rubash#4296: detached finisher for one persistent output
    // process substitution body handed off by an exiting shell (see
    // Executor::close_all_persistent_output_process_substitutions).
    // argv is `--internal-procsub-body <carrier> <body-file>` and
    // the parent wired this process's fd 0 to the carrier file; the
    // body runs as this process's one command string and both
    // scratch files are removed afterwards. Handled before the GNU
    // option parser, like the --internal-* utilities above.
    if args.get(1).map(String::as_str) == Some("--internal-procsub-body") {
        return run_internal_procsub_body(&args);
    }
    if args.get(1).map(String::as_str) == Some("--identity") {
        print_identity_report();
        return 0;
    }
    let mut executor = Executor::new_process_exit();
    // startup21: the process-exit executor's Drop skips the process-env
    // restore and the signal-mailbox unregister — a dying process's
    // environment is unobservable, and stale markers self-heal in
    // deliver()'s dead-pid path plus the registration thread's prune.
    // rubash#3318: GNU variables.c:776 get_bash_name seeds $BASH from the
    // INVOCATION path (shell_name, i.e. argv[0]) — absolute verbatim,
    // `./` PWD-joined, bare name through the PATH walk — never
    // canonicalized, so an invocation through a symlink keeps the link.
    // std::env::current_exe resolves symlinks; it stays only as the
    // fallback when the invocation name resolves to nothing.
    let process_env: std::collections::HashMap<String, String> = env::vars().collect();
    let bash_value = args
        .first()
        .and_then(|argv0| rubash::executor::bash_invocation_name(argv0, &process_env))
        .or_else(|| {
            env::current_exe()
                .ok()
                .map(|path| path.to_string_lossy().into_owned())
        });
    if let Some(path) = bash_value {
        // rubash#331: self-produced path values render in POSIX form
        // (/d/...) like $PWD — GNU's own BASH is a POSIX path, and the
        // previous drive-form export made `$BASH` and `$PWD` disagree in
        // form within one shell.
        let path = rubash::executor::shell_pwd_display_path(&path.replace('\\', "/"));
        // rubash#1325: GNU seeds $BASH WITHOUT the export attribute
        // (variables.c: BASH is a plain shell variable; `export -p` in a
        // clean env lists only OLDPWD/PWD/SHLVL). export_env here made
        // `env -i rubash -c 'export -p'` diverge by leaking BASH.
        executor.set_env("BASH", &path);
    }
    // GNU variables.c:1547-1555 (set_argv0, called from
    // initialize_shell_variables:608 via assign_bash_argv0:1528-1545): a
    // BASH_ARGV0 value imported from the environment becomes dollar_vars[0]
    // AND shell_name, so "BASH_ARGV0=this-bash bash -c 'echo $0 $BASH_ARGV0'"
    // prints this-bash twice. The executable path is only the fallback when
    // the environment did not supply a value.
    // rubash#3413: the test is EXISTENCE, never non-emptiness — GNU
    // marks every imported env string att_imported
    // (initialize_shell_variables: bind_variable + VSETATTR
    // att_imported) and set_argv0 (variables.c:1547-1555) asks only
    // `v && imported_p (v)`; assign_bash_argv0 (variables.c:1528-1545)
    // copies the value verbatim, empty string included. "Set to
    // empty" therefore seeds an empty $0 (and empty diagnostic name);
    // only a genuinely absent BASH_ARGV0 falls back to argv[0].
    // rubash#590: the invocation face read above (NIU_INVOKED_AS, else
    // argv[0]) reconstructs the argv[0] the shim erased, per GNU
    // set_shell_name (shell.c:1778-1806): it feeds dollar_vars[0]/shell_name
    // and apply_invocation_shell_mode below. It ranks behind an explicit
    // BASH_ARGV0 import — variables.c:1547-1555 ranks the environment value
    // above argv[0] ("BASH_ARGV0=this-bash bash -c 'echo $0 $BASH_ARGV0'"
    // prints this-bash twice).
    match env::var("BASH_ARGV0").ok() {
        Some(imported) => {
            // rubash#3105: this re-seed reads the RAW process
            // environment, so it entry-encodes like every raw-data
            // channel — otherwise it overwrote the import table's
            // encoded value (entry_encode_imported_env) with the
            // bare spelling and $0 lost carrier bytes at word
            // finalization.
            executor.set_env("BASH_ARGV0", &entry_encode_argv_value(&imported));
        }
        None => {
            if let Some(shell_name) = &invocation_name {
                // rubash#3355: GNU shell.c:1779-1806 set_shell_name binds
                // dollar_vars[0] to argv[0] VERBATIM and only afterwards
                // rescues an empty shell_name to PROGRAM ("bash") — the
                // rescue never reaches $0. The old code ran the name
                // through shell_pwd_display_path, whose empty-input arm
                // returns "/", so an empty argv[0] seeded $0 as "/" and
                // every diagnostic printed "/: ...". Keep the two
                // carriers apart: BASH_ARGV0 ($0) keeps argv[0] verbatim
                // (empty stays empty); __RUBASH_SHELL_NAME (shell_name)
                // takes the display form, or PROGRAM when argv[0] is
                // empty. (shell_pwd_display_path's "" -> "/" arm itself
                // is correct for PWD and stays untouched.)
                if shell_name.is_empty() {
                    executor.set_env("__RUBASH_SHELL_NAME", "bash");
                    executor.set_env("BASH_ARGV0", "");
                } else {
                    // rubash#331 (#224 legacy): a full-path argv[0] the parent
                    // handed over in Windows form is OUR produced `$0` value —
                    // render it POSIX (/d/...) so `-c 'echo $0'` matches the
                    // PWD family. Relative and bare names stay verbatim; a
                    // shim-forwarded face is a bare name by construction.
                    let display = rubash::executor::shell_pwd_display_path(shell_name);
                    executor.set_env("__RUBASH_SHELL_NAME", &display);
                    // rubash#3105: BASH_ARGV0 is a shell-visible
                    // variable seeded from raw argv[0] — entry-encode
                    // the display spelling (the __RUBASH_SHELL_NAME
                    // carrier above keeps the raw spelling).
                    executor.set_env("BASH_ARGV0", &entry_encode_argv_value(&display));
                }
            }
        }
    }
    apply_invocation_shell_mode(&mut executor, invocation_name.as_deref());

    // rubash#3254: the single startup diagnostic name (GNU shell.c:467
    // set_shell_name + error.c:90-120 get_name_for_error): the invocation
    // name verbatim — the NIU_INVOKED_AS reconstruction when the shim
    // erased argv[0] (rubash#590), else argv[0] itself. An empty name
    // stays empty (#3355); only a genuinely absent name (argc == 0)
    // falls back to PROGRAM ("bash"). An imported BASH_ARGV0 does NOT
    // rename these diagnostics: set_argv0 (variables.c:1547-1555) runs
    // after the option parse (shell.c:475/493), so at parse time $0 is
    // still argv[0] (probed: BASH_ARGV0=custom still prints the argv[0]
    // path, twice for -o). The driver-time sites (debugger, startup
    // files) read the then-current $0 from the executor instead — see
    // driver_error_name.
    let startup_error_name = invocation_name.unwrap_or_else(|| "bash".to_string());

    // rubash#2828 graft: both exits funnel through one code value so the
    // env-gated cache report below runs for every invocation form (-c,
    // script file, stdin, interactive).
    let code = if args.len() > 1 {
        run_args(
            &mut executor,
            &args[1..],
            args.first().map(String::as_str),
            &startup_error_name,
        )
    } else {
        // GNU shell.c:541-547: with no operands (and no -c string), tty stdin +
        // tty stderr make the shell interactive — init_interactive — and POSIX
        // says "the -s option shall be assumed", so commands come from stdin
        // either way (shell.c:787-790 read_from_stdin). The stdin-script vs
        // interactive-reader split inside run_no_script_with_init mirrors the
        // same C: a non-tty stdin stays the script driver (shell.c:780-786).
        run_no_script_with_init(&mut executor, None, None)
    };
    report_runtime_parse_cache_stats(&executor);
    code
}

/// rubash#2828 graft: env-gated observability for the runtime parse cache.
/// `RUBASH_PARSE_CACHE_STATS=1` prints the cache counters to stderr at
/// exit so tests can assert the cache actually fires; unset means zero
/// output and zero behavior change.
fn report_runtime_parse_cache_stats(executor: &Executor) {
    if std::env::var_os("RUBASH_PARSE_CACHE_STATS").is_none() {
        return;
    }
    let (entries, cap, hits, misses) = executor.runtime_parse_cache_stats();
    eprintln!(
        "rubash: runtime-parse-cache entries={entries} cap={cap} hits={hits} misses={misses}"
    );
}

fn print_usage() {
    println!("Usage: rubash [-c command] [script]");
    println!("       rubash --debug [--dap] [script] [args]");
    println!();
    println!("Debugger:");
    println!("  --debug                Debug a script in the interactive CLI");
    println!("                         (reads commands from the controlling terminal)");
    println!("  --dap                  Serve the Debug Adapter Protocol on stdio");
    println!("                         (`--debug --dap` is the editor launch form)");
    print_identity_disclosure();
}

/// Identity disclosure block shared by `--help` and `--identity`
/// (rubash#154): the user must always be able to see which persona is
/// active and how to switch.
fn print_identity_disclosure() {
    let identity = rubash::executor::identity::persona_name();
    println!();
    println!("Identity:");
    if identity == "msys" {
        println!("  persona: msys (default; MSYS2-compatible)");
        println!("  switch:  export RUBASH_IDENTITY=native for the honest-native persona");
    } else if cfg!(windows) {
        println!("  persona: native (honest-native; RUBASH_IDENTITY=native)");
        println!("  switch:  unset RUBASH_IDENTITY (or set any other value) to return to msys");
    } else {
        // Non-Windows builds are always native (identity.rs): the MSYS
        // persona exists to keep Windows inside the MSYS/Cygwin script
        // ecosystem and is unreachable here, so the disclosure must not
        // advertise a switch back to it.
        println!("  persona: native (honest-native; non-Windows builds are always native)");
        println!("  switch:  n/a (RUBASH_IDENTITY only selects personas on Windows)");
    }
    println!("  query:   rubash --identity prints the persona and effective values");
}

/// `rubash --identity` (rubash#154): print the active persona and every
/// effective identity value in one place.
fn print_identity_report() {
    use rubash::executor::identity;
    println!(
        "identity:    {} ({})",
        identity::persona_name(),
        if identity::current_identity() == identity::ShellIdentity::Msys {
            "default; MSYS2-compatible"
        } else if cfg!(windows) {
            "RUBASH_IDENTITY=native; honest-native"
        } else {
            "non-Windows build; honest-native"
        }
    );
    println!("uname -s:    {}", identity::sysname());
    println!("uname -m:    {}", identity::machine());
    println!("arch:        {}", identity::machine());
    println!("uname -r:    {}", identity::release());
    println!("uname -o:    {}", identity::operating_system());
    println!("OSTYPE:      {}", identity::ostype());
    println!("MACHTYPE:    {}", identity::machtype());
    if cfg!(windows) {
        println!("switch:     export RUBASH_IDENTITY=native (native) / unset it (msys default)");
    } else {
        println!("switch:     n/a (RUBASH_IDENTITY only selects personas on Windows)");
    }
}

fn apply_invocation_shell_mode(executor: &mut Executor, argv0: Option<&str>) {
    let Some(name) = argv0.and_then(invocation_shell_name) else {
        return;
    };

    if matches!(name.as_str(), "sh" | "ash") {
        // GNU shell.c:733-737: invoked as `sh' binds POSIXLY_CORRECT and
        // runs sv_strict_posix (the posix_vars walk) — carried by
        // set::set_shell_option.
        executor.set_shell_option("posix", true);
    }
    // GNU shell.c set_shell_name: act_like_sh is set when the shell
    // name is exactly "sh" (a leading '-' login mark is skipped
    // before the comparison); run_startup_files branches on it
    // (shell.c:1216, 1238-1239), so record it for the startup chain.
    if name.strip_prefix('-').unwrap_or(name.as_str()) == "sh" {
        OWN_ACT_LIKE_SH.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // GNU shell.c set_shell_name: an argv[0] whose first character is '-'
    // (after the basename) marks a login shell, independent of --login/-l.
    if name.starts_with('-') {
        OWN_LOGIN_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
        executor.mark_login_shell();
    }
    // GNU shell.c shell_is_restricted/maybe_make_restricted
    // (shell.c:1258-1299, config-bot.h:96): a shell invoked under the name
    // `rbash` (a leading `-` login-shell marker is stripped first) starts
    // restricted, which makes PATH/SHELL/ENV/BASH_ENV/HISTFILE read-only.
    if name.strip_prefix('-').unwrap_or(name.as_str()) == "rbash" {
        executor.set_shell_option("restricted", true);
    }
}

fn invocation_shell_name(argv0: &str) -> Option<String> {
    let basename = argv0.rsplit(['/', '\\']).next()?;
    let stem = basename.strip_suffix(".exe").unwrap_or(basename);
    Some(stem.to_ascii_lowercase())
}

/// rubash#3105: OS argv is RAW data entering the storage domain.
/// GNU binds it verbatim (shell.c:1505-1515 `-c` dollar_vars +
/// remember_args; shell.c:1613-1614 the script-name $0;
/// variables.c:368 environ verbatim) because GNU has no transport
/// domain; this engine's storage contract entry-encodes every
/// raw-data value channel — environment import does, through
/// `entry_encode_value_text` — so the argv faces encode here, at the
/// entry. Never encode in the shared `set_positional_params`
/// setter: its other callers (the `set` builtin, function calls,
/// source args) hand it cooked shell words, and encoding there
/// would double-encode them. The public `bytes_to_shell_text` is
/// the same encoding (its valid-text arm is exactly
/// `entry_encode_value_text`'s escape).
fn entry_encode_argv_value(value: &str) -> String {
    rubash::executor::bytes_to_shell_text(value.as_bytes())
}

fn entry_encode_argv(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| entry_encode_argv_value(value))
        .collect()
}

fn run_args(
    executor: &mut Executor,
    args: &[String],
    argv0: Option<&str>,
    startup_error_name: &str,
) -> i32 {
    // rubash#815: `--profile` / `--profile-output <file>` are engine meta
    // flags handled BEFORE the GNU option parser (the same shape as
    // --identity and --internal-* at the run_main gate), so the GNU
    // long-option contract stays untouched: LONG_OPTIONS keeps its exact
    // 16-entry table bytes, and an unknown long option still reports
    // "%s: invalid option" with rc 2. `--profile` does not consume the
    // script operand directly — the first non-option word still runs as the
    // script file through the normal launcher path; only LEADING option
    // words are scanned, so `script.sh --profile-output f` keeps both words
    // as the operand and $1 (GNU parses options until the first non-option
    // argument). The session wraps the script-file driver only: `-c`, `-s`
    // and interactive forms are unprofiled in M1 (owner ticket #815).
    let mut profile_mode = false;
    let mut profile_output: Option<String> = None;
    // 1.5.0 debugger design section 13: `--dap` is an engine meta
    // flag handled in this same leading scan, for the same reason
    // as --profile — the GNU long-option contract stays untouched.
    let mut dap_mode = false;
    // `--debug` (design section 2; PLAN row 11): the native
    // debugger's interactive frontend. The word itself stays in
    // the filtered args — the extdebug arming below is still the
    // behavior for the forms the frontend does not take over
    // (-c, -s, interactive) — and the diversion after the scan
    // claims exactly the one form the design names:
    // `rubash --debug script.sh [args…]`.
    let mut debug_flag = false;
    let mut filtered_args: Vec<String> = Vec::with_capacity(args.len());
    {
        let mut index = 0usize;
        while index < args.len() {
            let arg = args[index].as_str();
            match arg {
                "--profile" => {
                    profile_mode = true;
                    index += 1;
                }
                "--dap" => {
                    dap_mode = true;
                    index += 1;
                }
                "--debug" => {
                    debug_flag = true;
                    filtered_args.push(arg.to_string());
                    index += 1;
                }
                "--profile-output" => match args.get(index + 1) {
                    Some(value) => {
                        profile_output = Some(value.clone());
                        index += 2;
                    }
                    None => {
                        eprintln!(
                            "{startup_error_name}: --profile-output: option requires an argument"
                        );
                        return 2;
                    }
                },
                "--" | "-" => {
                    filtered_args.extend_from_slice(&args[index..]);
                    break;
                }
                _ if arg.starts_with('-') => {
                    filtered_args.push(arg.to_string());
                    index += 1;
                }
                _ => {
                    // First non-option word: the script operand. The rest is
                    // the operand's positional parameters — verbatim.
                    filtered_args.extend_from_slice(&args[index..]);
                    break;
                }
            }
        }
    }
    let args: &[String] = &filtered_args;
    if dap_mode {
        // The editor launch form: leading shell options (an
        // editor's own `--debug`, say) are skipped — the DAP
        // dispatch owns the run, so none of them are applied;
        // in particular `--debug`'s extdebug arming does not
        // happen on this path (design section 2: the debugger
        // implies the gate internally and never flips the user's
        // extdebug observably). The first non-option word is the
        // program and the rest are its arguments; with no
        // operand the adapter runs as a pure DAP server and the
        // program arrives in the client's `launch` request.
        // Like the scan above, value-taking options before the
        // operand are not understood here.
        let mut start = 0usize;
        while start < args.len() {
            let word = args[start].as_str();
            if word == "--" {
                start += 1;
                break;
            }
            if word == "-" || !word.starts_with('-') {
                break;
            }
            start += 1;
        }
        let operands = &args[start..];
        return rubash::run_dap_stdio(rubash::DapLaunchPreset {
            program: operands.first().cloned(),
            args: operands.get(1..).unwrap_or(&[]).to_vec(),
        });
    }
    if debug_flag {
        // The `--debug` diversion (design section 2): claim the
        // run only when a script operand follows and no -c / -s
        // form appears among the leading options — those forms,
        // and the interactive form, keep today's behavior (the
        // invocation layer arms extdebug from the flag). A `--`
        // ends the option region: the word after it is the
        // operand even if it starts with '-'.
        let mut operand_at: Option<usize> = None;
        let mut index = 0usize;
        while index < args.len() {
            let word = args[index].as_str();
            if word == "--" {
                if index + 1 < args.len() {
                    operand_at = Some(index + 1);
                }
                break;
            }
            if word == "-" || !word.starts_with('-') {
                if !word.starts_with('-') {
                    operand_at = Some(index);
                }
                break;
            }
            if !word.starts_with("--") && word[1..].contains(['c', 's']) {
                break;
            }
            index += 1;
        }
        if let Some(start) = operand_at {
            return rubash::run_debug_cli(rubash::DebugCliPreset {
                program: Some(args[start].clone()),
                args: args[start + 1..].to_vec(),
                // This binary's leading scan has no rcfile
                // channel on the --debug route (niubash#692 is
                // the niubash host's dispatch, which passes its
                // --rcfile here).
                startup_file: None,
            });
        }
    }
    // TODO(shell.c): GNU Bash has a full option parser and shell-name handling.
    // This narrow parser supports the `-c` and `-o posix -c` forms used by
    // upstream alias tests.
    // Bash merges short options: `-ce 'script'` is `-c -e 'script'` (used by
    // upstream set-e2.sub with THIS_SH=rubash). Expand any combined `-Xc`
    // form into separate `-X` / `-c` arguments first so the `-c` branch can
    // consume the command string that follows.
    //
    // GNU shell.c parse_shell_options consumes option words only until
    // the first operand — the script name, the command string after
    // `-c`, or `--`. Every word from the operand on is the script's (or
    // the -c string's) own argv and must pass through VERBATIM:
    // expanding a bundled-flag shape there rewrites the child's
    // positional parameters (rubash#2212: `rubash bats -cf -- -- -tr`
    // delivered `-f -c` to the script — its option bundle split and
    // reversed — and `rubash script -o posix` would eat the operand).
    // The scan therefore tracks the option region. It ends at `--`, at
    // the first word that is not an option word and was not consumed as
    // an option's operand, and right after the `-c` command string.
    // Words consumed as `-o`/`-O` operands or as the operands of the
    // long options that take one (--init-file/--rcfile, the only such
    // pair in parse_long_options below) pass through unexpanded
    // without ending the region.
    let mut expanded_args: Vec<String> = Vec::with_capacity(args.len());
    let mut index = 0usize;
    let mut options_open = true;
    while index < args.len() {
        let arg = args[index].clone();
        index += 1;
        if !options_open {
            expanded_args.push(arg);
            continue;
        }
        if arg == "--" {
            expanded_args.push(arg);
            options_open = false;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            expanded_args.push(arg.clone());
            let long_name = long.split('=').next().unwrap_or(long);
            if !long.contains('=') && matches!(long_name, "init-file" | "rcfile") {
                if index < args.len() {
                    expanded_args.push(args[index].clone());
                    index += 1;
                }
            }
            continue;
        }
        if arg == "-" || arg == "+" || (!arg.starts_with('-') && !arg.starts_with('+')) {
            // The operand itself: the script name (or the stdin face).
            // From here on everything is the operand's own argv.
            expanded_args.push(arg);
            options_open = false;
            continue;
        }
        if let Some(plus_flags) = arg.strip_prefix('+') {
            // `+flag` words are option words for GNU's parser too; the
            // expansion arms below only cover `-` bundles, so pass the
            // word through — but a trailing `o`/`O` still consumes the
            // next word as its operand, exactly like the `-` form.
            expanded_args.push(arg.clone());
            if (plus_flags.ends_with('o') || plus_flags.ends_with('O'))
                && plus_flags[..plus_flags.len() - 1].chars().all(|flag| {
                    flag == 'l' || flag == 'i' || flag == 's' || cli_shell_flag_name(flag).is_some()
                })
            {
                if index < args.len() {
                    expanded_args.push(args[index].clone());
                    index += 1;
                }
            }
            continue;
        }
        let flags = &arg[1..];
        // Whether this word reaches the parser as an expanded bundle or
        // as one exact flag word, the `-o`/`-O` and `-c` tokens in it
        // consume following words; account for them after emitting so
        // the region boundary matches the parser's own consumption.
        let mut tokens: Vec<String> = Vec::new();
        if flags.len() > 1
            && flags.contains('c')
            && flags.chars().all(|flag| {
                flag == 'c'
                    || flag == 'l'
                    || flag == 'i'
                    || cli_shell_flag_name(flag).is_some()
                    || flag == 's'
                    || flag == 'o'
            })
        {
            // Bash's getopt consumes the next argv for `-c`, so emit the
            // boolean flags first and `-c` last (`-ce 'x'` == `-e -c 'x'`).
            // `-l` (login) and `-i` (interactive) are not shell options:
            // they have dedicated arms in the option loop below, so they
            // are emitted as their own flags (`-ilc` == `-i -l -c`).
            let mut c_count = 0usize;
            for flag in flags.chars() {
                if flag == 'c' {
                    c_count += 1;
                } else if flag == 's' {
                    tokens.push("-s".to_string());
                } else if flag == 'l' {
                    tokens.push("-l".to_string());
                } else if flag == 'i' {
                    tokens.push("-i".to_string());
                } else {
                    tokens.push(format!("-{flag}"));
                }
            }
            for _ in 0..c_count {
                tokens.push("-c".to_string());
            }
        } else if flags.len() > 1
            && !flags.contains('c')
            && !flags.contains('o')
            && !flags.contains('O')
            && flags.chars().all(|flag| {
                flag == 's'
                    || flag == 'i'
                    || flag == 'l'
                    || flag == 'D'
                    || cli_shell_flag_name(flag).is_some()
            })
        {
            // shell.c:913-974 parse_shell_options: short flags are parsed
            // character by character. Expand clusters without -c/-o/-O
            // (e.g. `-in` -> `-i` `-n`) so the per-flag match below sees
            // them individually.
            for flag in flags.chars() {
                tokens.push(format!("-{flag}"));
            }
        } else {
            tokens.push(arg.clone());
        }
        // Operands the emitted tokens make the parser consume are
        // collected here and appended AFTER the tokens themselves —
        // `-ce 'script'` must stay `-e -c 'script'`, in that order.
        let mut consumed: Vec<String> = Vec::new();
        for token in &tokens {
            if token == "-o" || token == "-O" {
                if index < args.len() {
                    consumed.push(args[index].clone());
                    index += 1;
                }
            } else if token == "-c" {
                if index < args.len() {
                    consumed.push(args[index].clone());
                    index += 1;
                }
                options_open = false;
            }
        }
        expanded_args.extend(tokens);
        expanded_args.extend(consumed);
    }
    let args = &expanded_args;
    // GNU shell.c:838-889 (parse_long_options): argv entries starting with
    // '-' are matched against the long-option table first (with and without
    // the doubled dash). An unknown long option is a usage error
    // ("%s: invalid option" + usage, exit 2, shell.c:874-881); a single-dash
    // unknown name falls through to the short-option parser (shell.c:882).
    let mut long_state = LongOptionState::default();
    let (mut index, early_exit) =
        parse_long_options(executor, args, &mut long_state, argv0, startup_error_name);
    if let Some(code) = early_exit {
        return code;
    }
    let mut init_file: Option<String> = long_state.init_file.take();
    let pretty_print = long_state.pretty_print;
    // GNU shell.c:506-510: dump mode lists the input's locale strings
    // instead of executing (read_but_dont_execute); the -D short flag
    // below can still raise it during the short-option scan.
    let mut dump_strings = long_state.dump_strings;
    let dump_po = long_state.dump_po;
    // niubash #107 / GNU shell.c: `-c` does not bind the NEXT argv — commands
    // are read from the FIRST NON-OPTION argument. Options between `-c` and
    // the command string (`bash -c -l 'echo hi'`) keep being parsed as
    // options below, so remember that a command string is still owed.
    let mut pending_command = false;
    let mut alias_expansion_override = None;
    // shell.c parse_short_options: `-s` only marks read_from_stdin and the
    // argv scan continues, so options AFTER `-s` (`bash -s -r`) still apply
    // and non-option words become positional parameters ($1, $2, ...; $0
    // stays the shell name). Running stdin immediately would swallow a
    // trailing -r as a positional and drop the restriction.
    let mut read_from_stdin = false;
    let mut stdin_positionals: Vec<String> = Vec::new();
    // rubash#1480: after a `--`/`-` marker every remaining argv is an
    // operand; the tuple scrutinee routes them all to the `script` arm.
    let mut options_ended = false;
    while index < args.len() {
        match (options_ended, args[index].as_str()) {
            (false, "-o") | (false, "+o") => {
                if let Some(option) = args.get(index + 1) {
                    if !executor.is_shell_option(option) {
                        // GNU shell.c:940-941: set_minus_o_option failure
                        // exits EX_BADUSAGE. Empirical GNU 5.3.0 output:
                        // `bash: line 0: bash: badname: invalid option name`
                        // — the report_error prolog carries shell_name +
                        // "line 0" (startup line number) + this_command_name
                        // ("bash", the option parser's caller name).
                        eprintln!(
                            "{startup_error_name}: line 0: {startup_error_name}: {option}: invalid option name"
                        );
                        return 2;
                    }
                    let enabled = args[index] == "-o";
                    // posix flips (with the set_posix_mode walk) live in
                    // set::set_shell_option.
                    executor.set_shell_option(option, enabled);
                    index += 2;
                } else {
                    // rubash#547: a `-o'/`+o` with NO option argument is the
                    // list form, not a usage error. Empirical GNU 5.3.0
                    // (2026-10-12, WSL): `bash -o` prints the set -o table
                    // (`name\tstate`, rc 0) and `bash +o` prints the
                    // `set +o name` / `set -o name` recreate list (rc 0) —
                    // the same output as `set -o` / `set +o` with no
                    // operand (options.c print_all_shell_options) — then
                    // startup continues normally.
                    let recreate = args[index] == "+o";
                    let mut stdout = io::stdout();
                    let _ = executor.print_shell_options_listing(recreate, &mut stdout);
                    let _ = stdout.flush();
                    index += 1;
                }
            }
            (false, "-i") => {
                OWN_INTERACTIVE_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
                executor.set_env("__RUBASH_INTERACTIVE", "1");
                index += 1;
            }
            (false, "--rcfile") | (false, "--init-file") => {
                if let Some(path) = args.get(index + 1) {
                    init_file = Some(path.clone());
                    index += 2;
                } else {
                    // GNU shell.c:863-867: a Charp option without a
                    // following argv reports its name WITHOUT dashes —
                    // `init-file` for --init-file, `rcfile` for
                    // --rcfile — never the `--init-file` spelling this
                    // used to print for both arms.
                    let option_name = args[index].trim_start_matches('-');
                    eprintln!("{startup_error_name}: {option_name}: option requires an argument");
                    return 2;
                }
            }
            (false, "--debugger") => {
                // Consumed by parse_long_options above (this arm exists for
                // the respawn/pre-scan shapes that skip it). GNU
                // shell.c:257: debugging_mode only; the starter runs via
                // start_debugger at the driver sites.
                executor.set_env("__RUBASH_DEBUGGER_MODE", "1");
                index += 1;
            }
            (false, "--posix") => {
                // GNU shell.c:566-572: --posix runs sv_strict_posix (the
                // posix_vars walk) — carried by set::set_shell_option.
                executor.set_shell_option("posix", true);
                index += 1;
            }
            (false, "--login") | (false, "-l") => {
                // GNU shell.c:497-503: --login/-l flips LOGIN_SHELL; a login
                // shell accepts the logout builtin and runs ~/.bash_logout
                // at exit.
                OWN_LOGIN_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
                executor.mark_login_shell();
                index += 1;
            }
            (false, "--noprofile") | (false, "--norc") => {
                // shell.c:269-270 (--norc/--noprofile -> no_rc/no_profile):
                // recorded so run_startup_files can honor the skips. On a
                // login shell --norc does not inhibit the profile chain and
                // --noprofile does not inhibit the rc chain (they gate
                // different branches, shell.c:1833-1880).
                if args[index] == "--noprofile" {
                    executor.set_env("__RUBASH_NO_PROFILE", "1");
                } else {
                    executor.set_env("__RUBASH_NO_RC", "1");
                }
                index += 1;
            }
            (false, "-O") | (false, "+O") => {
                if let Some(option) = args.get(index + 1) {
                    if !executor.set_shopt_option(option, args[index] == "-O") {
                        // GNU shell.c:2118-2125 (run_shopt_alist) ->
                        // shopt.def:457 (shopt_error -> builtin_error):
                        // builtin_error_prolog (builtins/common.c:82-95)
                        // prints "name: line N: " for every non-interactive
                        // shell, N = executing_line_number() = 0 during
                        // startup, and this_command_name is NULL there, so
                        // the diagnostic carries no builtin segment. The
                        // shell then exits EX_BADUSAGE (2) without running
                        // any pending -c command.
                        eprintln!(
                            "{startup_error_name}: line 0: {option}: invalid shell option name"
                        );
                        return 2;
                    }
                    // rubash#3909: startup arming of extdebug sets
                    // bash_argv_initialized (variables.c:5640-5650)
                    // before any positional binding — GNU's
                    // run_shopt_alist (shell.c:576) arms the mode while
                    // the arrays do not exist yet, so the flag is set
                    // without pushing a frame. See
                    // mark_bash_argv_initialized for why this lives at
                    // the arming sites, not inside set_shopt_option.
                    if option == "extdebug" && args[index] == "-O" {
                        executor.mark_bash_argv_initialized();
                    }
                    if option == "expand_aliases" {
                        alias_expansion_override = Some(args[index] == "-O");
                    }
                    index += 2;
                } else {
                    // rubash#780: the `-o` sibling above (rubash#547). An
                    // argument-less `-O`/`+O` is the LIST request, not a
                    // usage error. Empirical GNU 5.3.0: `bash -O` prints
                    // the shopt table (`name\tstate`, rc 0) and `bash +O`
                    // the `shopt -u name` / `shopt -s name` recreate list
                    // (rc 0) — the same bytes as `shopt` / `shopt -p` —
                    // then startup continues normally.
                    let recreate = args[index] == "+O";
                    let mut stdout = io::stdout();
                    let _ = executor.print_shopt_options_listing(recreate, &mut stdout);
                    let _ = stdout.flush();
                    index += 1;
                }
            }
            (false, "-c") => {
                // niubash #107 / GNU shell.c:857-889: keep parsing options —
                // the first non-option argument encountered later in this
                // loop becomes the command string (`script` arm). A `-c`
                // with no remaining arguments at all keeps GNU's usage
                // error, checked after the loop (shell.c:519-528).
                pending_command = true;
                index += 1;
            }
            (false, "-s") => {
                read_from_stdin = true;
                index += 1;
            }
            (false, "-D") | (false, "+D") => {
                // GNU shell.c:960-964 (case 'D', either sign):
                // dump_translatable_strings — the input's locale strings
                // are listed instead of executed (shell.c:506-510).
                dump_strings = true;
                index += 1;
            }
            (false, "--") | (false, "-") => {
                // GNU shell.c:905-911: a lone - or -- ends option parsing;
                // the next argv is the script file. rubash#1480: the marker
                // must END option processing — without the flag the loop
                // went on to parse `-c` as an option (`rubash -- -c '...'`
                // executed the string instead of failing on the file).
                options_ended = true;
                index += 1;
            }
            (false, option) if apply_cli_shell_flags(executor, option) => {
                index += 1;
            }
            (_, script) => {
                // niubash #107: GNU parses options until the first
                // non-option argument; with a pending `-c`, that argument is
                // the command string and the rest of argv becomes $0, $1, ...
                // (shell.c:523-528). Option-looking arguments still get the
                // GNU invalid-option check first (`bash -c -Z ...`).
                if !options_ended && (script.starts_with('-') || script.starts_with('+')) {
                    let sign = &script[..1];
                    let invalid = script[1..]
                        .chars()
                        .find(|ch| !rubash::usage::is_short_option_letter(*ch));
                    if let Some(ch) = invalid {
                        eprintln!("{startup_error_name}: {sign}{ch}: invalid option");
                        show_shell_usage(startup_error_name);
                        return 2;
                    }
                }
                if pending_command {
                    if dump_strings {
                        // GNU shell.c:506-510 with a -c string: the
                        // string is read but not executed; its locale
                        // strings dump (locale.c:550), anchored as `-c`
                        // in PO mode. Nothing runs — no startup files,
                        // no side effects (rubash#1977).
                        dump_strings_text(script, dump_po, "-c");
                        return 0;
                    }
                    executor.set_env("BASH_EXECUTION_STRING", script);
                    if let Some(command_name) = args.get(index + 1) {
                        executor.set_env("__RUBASH_SCRIPT_NAME", command_name);
                        // rubash#3105: the `-c` name operand and the
                        // trailing positionals are raw argv — entry-
                        // encode both (GNU binds them verbatim,
                        // shell.c:1505-1515; the storage contract
                        // encodes at the entry). __RUBASH_SCRIPT_NAME
                        // above is the internal reader-name carrier
                        // and keeps the raw spelling.
                        executor.set_env("BASH_ARGV0", &entry_encode_argv_value(command_name));
                        executor.set_positional_params(entry_encode_argv(&args[index + 2..]));
                        // rubash#3909: GNU bind_args (shell.c:1504-1529)
                        // latches the bottom frame right after the
                        // binding when extdebug is on; inside the
                        // `Some(command_name)` arm on purpose — a
                        // respawn child's `-c source` carries no $0
                        // operand, no binding happens there, and the
                        // inherited seed window must not be latched.
                        executor.latch_bash_argv_after_startup_bind();
                    } else if executor.get_env("__RUBASH_SCRIPT_NAME").is_none() {
                        // GNU error.c:88-120 get_name_for_error: a `-c`
                        // string's BASH_SOURCE[0] is empty, so diagnostics
                        // report dollar_vars[0] — the invocation name
                        // verbatim (`/path/to/sh -c ...` reports under
                        // that full spelling). Seed the reader-name
                        // carrier with the invocation $0 face (the
                        // BASH_ARGV0 seeded from argv[0] in main, or an
                        // imported BASH_ARGV0), NOT the literal "bash"
                        // this used to plant: the prolog follows argv[0]
                        // (rubash#2714, owner decision D1 2026-11-04;
                        // the earlier canonical-name seed existed only
                        // so suite seds normalized both shells to the
                        // same word). Internal respawns (coproc / async
                        // `&` children) inherit the parent's script name
                        // through init.rs — GNU's forked subshell keeps
                        // $0, so do not clobber it here.
                        // rubash#3355: a present-but-empty $0 (empty
                        // argv[0]) must stay empty — GNU error.c:90-120
                        // get_name_for_error stops at dollar_vars[0] ==
                        // "" and prints an empty name, so planting
                        // "bash" in the reader-name carrier here would
                        // make the script-name arm report "bash"
                        // instead of the empty $0. Only the
                        // no-carrier-at-all case (library host /
                        // argc==0) takes PROGRAM; an empty $0 leaves
                        // the carrier absent so the $0 arm owns the
                        // prolog (BASH_SOURCE[0] is empty for -c in
                        // GNU too).
                        // Owned copy: get_env borrows the executor,
                        // set_env needs it mutably.
                        let invocation_name: Option<String> =
                            executor.get_env("BASH_ARGV0").map(str::to_string);
                        match invocation_name.as_deref() {
                            Some(value) if !value.is_empty() => {
                                executor.set_env("__RUBASH_SCRIPT_NAME", value);
                            }
                            Some(_) => {}
                            None => {
                                executor.set_env("__RUBASH_SCRIPT_NAME", "bash");
                            }
                        }
                    }
                    executor.set_env("__RUBASH_IS_C", "1");
                    apply_interactive_alias_default(executor, alias_expansion_override);
                    return run_command_string_with_init(executor, script, init_file.as_deref());
                }
                // shell.c: a non-option word after `-s` is a positional
                // parameter, never a script file — stdin stays the source and
                // the argv scan keeps going so later options still apply.
                if read_from_stdin {
                    stdin_positionals.push(script.to_string());
                    index += 1;
                    continue;
                }
                if dump_strings {
                    // GNU shell.c:506-510 + locale.c:550: dump the script
                    // file's locale strings and exit; the script never
                    // executes (rubash#1977 — the flag used to be accepted
                    // and silently dropped, so the operand ran).
                    executor.set_env("__RUBASH_SCRIPT_NAME", script);
                    return run_dump_strings(executor, script, dump_po);
                }
                if pretty_print {
                    // GNU shell.c:830-831: --pretty-print replaces execution
                    // with pretty_print_loop over the input file
                    // (eval.c:215-253). Parser diagnostics cite the script
                    // path (error.c get_name_for_error uses $0), so the
                    // prefix env must be armed before any parse error
                    // reports.
                    executor.set_env("__RUBASH_SCRIPT_NAME", script);
                    return run_pretty_print(executor, script);
                }
                apply_interactive_alias_default(executor, alias_expansion_override);
                if profile_mode {
                    // rubash#815: the profiler session wraps the script-file
                    // driver. Reports go to --profile-output (or the process
                    // temp directory) — never stdout/stderr, so profile mode
                    // stays byte-identical with profiling off.
                    rubash::executor::profiler::session_begin(profile_output.take());
                }
                let status = run_script_file_with_init(
                    executor,
                    script,
                    &args[index + 1..],
                    init_file.as_deref(),
                );
                if profile_mode {
                    rubash::executor::profiler::session_end();
                }
                return status;
            }
        }
    }

    if pending_command {
        // GNU shell.c:519-528: a pending -c with no following argv reports
        // through report_error and exits EX_BADUSAGE. Empirical GNU 5.3.0:
        // `bash -c` -> "bash: -c: option requires an argument", exit 2.
        eprintln!("{startup_error_name}: -c: option requires an argument");
        return 2;
    }

    if dump_strings {
        // GNU shell.c:506-510: with no script operand the dump pass
        // reads standard input (the -s route included). PO anchors cite
        // the shell's own argv[0] (locale.c yy_input_name).
        let mut contents = String::new();
        let _ = io::stdin().read_to_string(&mut contents);
        let source_name = argv0.unwrap_or("bash");
        dump_strings_text(&contents, dump_po, source_name);
        return 0;
    }

    if pretty_print {
        // GNU shell.c: --pretty-print with no script file runs
        // pretty_print_loop over stdin (eval.c:215-253): the input is
        // printed back canonically, never executed (rubash#1084).
        use std::io::Read;
        let mut contents = String::new();
        let _ = io::stdin().read_to_string(&mut contents);
        return run_pretty_print_text(executor, &contents);
    }

    if read_from_stdin {
        // rubash#3105: `-s` positionals are raw argv words.
        executor.set_positional_params(entry_encode_argv(&std::mem::take(&mut stdin_positionals)));
        // rubash#3909: bind_args latch (shell.c:1504-1529) — see the
        // `-c` arm above.
        executor.latch_bash_argv_after_startup_bind();
        return run_stdin_script_with_init(
            executor,
            init_file.as_deref(),
            alias_expansion_override,
        );
    }

    // shell.c:1830-1842 init_interactive: when -i is set, the shell
    // enables history (remember_on_history = enable_history_list = 1).
    // prepare_interactive_history now runs inside run_no_script_with_init
    // (after the init file, matching shell.c:799-811 ordering) so the -c /
    // script / -s paths share it (rubash#151).
    run_no_script_with_init(executor, init_file.as_deref(), alias_expansion_override)
}

fn apply_cli_shell_flags(executor: &mut Executor, option: &str) -> bool {
    let (enabled, flags) = if let Some(flags) = option.strip_prefix('-') {
        (true, flags)
    } else if let Some(flags) = option.strip_prefix('+') {
        (false, flags)
    } else {
        return false;
    };
    if flags.is_empty() || flags.contains('c') || flags.contains('o') || flags.contains('s') {
        return false;
    }
    for flag in flags.chars() {
        let Some(name) = cli_shell_flag_name(flag) else {
            return false;
        };
        executor.set_shell_option(name, enabled);
        // rubash#131: under -n nothing executes, so a top-level
        // `shopt -s extglob` line must not open the parse-time extglob
        // gate for later lines (GNU parses but never runs the shopt;
        // verified: `bash -n` on shopt+pattern still fails rc 2).
        if name == "noexec" {
            rubash::lexer::set_parse_execution_expected(!enabled);
        }
    }
    true
}

fn cli_shell_flag_name(flag: char) -> Option<&'static str> {
    // The full letter set GNU's parse_shell_options (shell.c:913-974)
    // admits as invocation shell flags — the same table the library
    // keeps for its own invocation parse (invocation.rs cli_flag_name).
    // The partial table that stood here made every unlisted letter
    // fall through to the script-operand arm, so `rubash -t script`
    // treated `-t` as the script name and exited 127 (rubash#2960);
    // completing the table from the library's own list fixes the
    // class, not just the one letter.
    match flag {
        'a' => Some("allexport"),
        'b' => Some("notify"),
        'e' => Some("errexit"),
        'f' => Some("noglob"),
        'h' => Some("hashall"),
        'k' => Some("keyword"),
        'm' => Some("monitor"),
        'n' => Some("noexec"),
        'p' => Some("privileged"),
        'r' => Some("restricted"),
        't' => Some("onecmd"),
        'u' => Some("nounset"),
        'v' => Some("verbose"),
        'x' => Some("xtrace"),
        'B' => Some("braceexpand"),
        'C' => Some("noclobber"),
        'E' => Some("errtrace"),
        'H' => Some("histexpand"),
        'P' => Some("physical"),
        'T' => Some("functrace"),
        _ => None,
    }
}

/// GNU jobs.c:4735 initialize_job_control (shell.c:1969 passes force =
/// jobs_m_flag) ends with jobs.c:4869 `change_flag ('m', job_control ? '-' :
/// '+')`. Without a terminal to take a process group on, give_terminal_to /
/// tcgetpgrp fail with ENOTTY, job_control stays 0, and two
/// sys_error/internal_error lines are printed (jobs.c:4844 "cannot set
/// terminal process group (%d)" and jobs.c:4858 "no job control in this
/// shell") before `m` is dropped from `$-`. Windows has no POSIX terminal
/// process groups, so stderr-not-a-terminal is the honest port of that
/// branch for the non-interactive `-m` arm below: the option is turned back
/// off exactly as jobs.c:4869 does. The interactive arm runs the SAME
/// establishment through the engine funnel
/// (script_driver::establish_interactive_job_control, rubash#2948): the
/// WSL 5.3.0 probe behind the old unconditional set (`bash -i -c 'echo $-'`
/// -> `himBHc`) ran WITH a terminal — without one GNU drops `m` there too
/// (5.3.20: `hiBHc` + the two diagnostics).
fn apply_startup_job_control(executor: &mut Executor) {
    // A respawned `rubash -c` background child (marked with
    // __RUBASH_SHELL_PID by the background-spawn path) is GNU's forked
    // child: it inherits the parent's job_control state and NEVER re-runs
    // initialize_job_control, so the terminal-grab diagnostics cannot fire
    // there (rubash#234: a monitored `sleep 0.1 &` printed the two-line
    // noise from the child's startup while GNU's exec'd sleep is silent).
    if rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
    if interactive {
        // jobs.c:4869 `change_flag ('m', job_control ? '-' : '+')`: for
        // interactive shells the letter is initialize_job_control's
        // RESULT, not the interactive bit — established when a
        // controlling terminal can be taken, dropped (with the two
        // diagnostics) when it cannot, with or without an explicit
        // -m/-o monitor (rubash#2948). The engine funnel owns the
        // rule so the library entries land on the same answer.
        rubash::script_driver::establish_interactive_job_control(executor);
        // jobs.c:4871 `if (interactive) get_tty_state ()` -> jobs.c:2647-2648
        // -> winsize.c:98-100: initialize_job_control binds LINES/COLUMNS
        // from the controlling terminal before the startup files run
        // (shell.c:1969 precedes run_startup_files at shell.c:722), so an
        // interactive rcfile sees real values (rubash#300; ecosweep GNU
        // baseline: `--rcfile t3.rc -i` echoes COLUMNS=80 from the console).
        rubash::script_driver::bind_interactive_console_winsize(executor);
        return;
    }
    // shell_option_enabled semantics via the option's env key (options.rs:323
    // shell_option_key); monitor defaults off (options.rs:66-69), so "1" is
    // an explicit enable (-m or -o monitor).
    if executor.get_env("__RUBASH_SETOPT_monitor").as_deref() != Some("1") {
        return;
    }
    if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        // Non-interactive with a real terminal on stderr: GNU takes the
        // terminal process group successfully and keeps `m`.
        return;
    }
    executor.set_shell_option("monitor", false);
    let shell_name = executor
        .get_env("__RUBASH_SHELL_NAME")
        .or_else(|| executor.get_env("BASH_ARGV0"))
        .unwrap_or("bash");
    // jobs.c:4844 prints shell_pgrp (jobs.c:4737 getpgid (0)), not
    // the shell's pid (rubash#2774) — the shared helper owns the value.
    eprintln!(
        "{shell_name}: cannot set terminal process group ({}): Inappropriate ioctl for device",
        rubash::script_driver::shell_process_group_id()
    );
    eprintln!("{shell_name}: no job control in this shell");
}

/// State produced by the GNU long-option parser (shell.c:838-889).
#[derive(Default)]
struct LongOptionState {
    init_file: Option<String>,
    pretty_print: bool,
    dump_strings: bool,
    dump_po: bool,
}

/// The long-option table of the contractual GNU 5.3.0 build
/// (shell.c:254-284 with DEBUGGER and TRANSLATABLE_STRINGS enabled and
/// WORDEXP_OPTION disabled - the same 16 entries the usage block lists).
// LONG_OPTIONS / LONG_OPTIONS_WITH_VALUE live in `rubash::usage` since the
// #585 host-half move: the usage tables print from the lib so every
// embedding binary answers identically.
use rubash::usage::{LONG_OPTIONS, LONG_OPTIONS_WITH_VALUE};

/// The set -o short-flag letters GNU's change_flag accepts
/// (shell.c:966-971 reports any other character as an invalid option) now
/// lives in `rubash::usage::SHORT_OPTIONS` / `is_short_option_letter`, the
/// same table the product help is generated from.

fn parse_long_options(
    executor: &mut Executor,
    args: &[String],
    state: &mut LongOptionState,
    argv0: Option<&str>,
    startup_error_name: &str,
) -> (usize, Option<i32>) {
    let mut index = 0usize;
    while index < args.len() && args[index].starts_with('-') {
        let arg = args[index].as_str();
        let (long_form, name) = match arg.strip_prefix("--") {
            Some(rest) => (true, rest),
            None => (false, &arg[1..]),
        };
        if name.is_empty() {
            // "-" / "--": end-of-options markers handled by the short
            // option parser (shell.c:908-911).
            break;
        }
        if !LONG_OPTIONS.contains(&name) {
            if long_form {
                // shell.c:874-881: an unknown long option is a usage error:
                // "%s: invalid option", the usage block on stderr, exit 2.
                eprintln!("{startup_error_name}: {arg}: invalid option");
                show_shell_usage(startup_error_name);
                return (index, Some(2));
            }
            // shell.c:882: a single-dash non-table name may still be a
            // short flag cluster; leave it to parse_shell_options.
            break;
        }
        if LONG_OPTIONS_WITH_VALUE.contains(&name) {
            // shell.c:863-867: a Charp option without a following argv is a
            // usage error; report_error names the option WITHOUT dashes.
            let Some(value) = args.get(index + 1) else {
                eprintln!("{startup_error_name}: {name}: option requires an argument");
                return (index, Some(2));
            };
            state.init_file = Some(value.clone());
            index += 2;
            continue;
        }
        match name {
            "help" => {
                // Issue #585: the help surface forks on the invocation name,
                // exactly like GNU keys `--help` off argv[0] (shell.c:477-482
                // show_shell_usage(stdout, 1)). Under a bash/sh invocation
                // name the GNU usage contract prints (rc 0, stdout); under
                // any other name the product help stays byte-identical.
                match rubash::usage::invocation_help_name(argv0) {
                    Some(shell_name) => rubash::usage::show_shell_help(
                        &shell_name,
                        executor.get_env("BASH_VERSION"),
                    ),
                    None => print_usage(),
                }
                return (index, Some(0));
            }
            "version" => {
                // GNU show_shell_version (version.c:88-104) — printed from
                // `rubash::usage` since the #585 host-half move, so the niu
                // launcher answers `bash --version` with the same bytes.
                rubash::usage::show_shell_version(executor.get_env("BASH_VERSION"));
                return (index, Some(0));
            }
            "login" => {
                OWN_LOGIN_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
                executor.mark_login_shell();
            }
            "posix" => {
                // GNU shell.c:566-572: --posix runs sv_strict_posix (the
                // posix_vars walk) — carried by set::set_shell_option.
                executor.set_shell_option("posix", true);
            }
            "restricted" => {
                executor.set_shell_option("restricted", true);
            }
            "verbose" => {
                executor.set_shell_option("verbose", true);
            }
            "pretty-print" => {
                state.pretty_print = true;
            }
            "dump-strings" => {
                state.dump_strings = true;
            }
            "dump-po-strings" => {
                // GNU shell.c:506-507: --dump-po-strings implies
                // dump_translatable_strings, rendered in PO format
                // (locale.c mk_msgstr).
                state.dump_strings = true;
                state.dump_po = true;
            }
            "noediting" => {
                // shell.c:269 --noediting sets no_line_editing=1: both
                // editing modes report off (`[[ -o emacs ]]` /
                // `[[ -o vi ]]`, builtins/set.def:446-449) and the REPL
                // reads plain lines.
                executor.set_env("__RUBASH_NO_EDITING", "1");
            }
            // GNU shell.c:255: --debug writes the `debugging` variable that
            // NO code in bash ever reads — a write-only fossil, so the flag
            // carries zero observable GNU behavior to conflict with. niu
            // extension: --debug arms extdebug from the first command, the
            // DEBUG-trap substrate a script debugger needs when it cannot
            // edit the script (the same gate predicate rubash#497's native
            // debugger builds on; that work upgrades this meaning in place).
            "debug" => {
                executor.set_shopt_option("extdebug", true);
                // rubash#3909: startup arming — see the -O arm above.
                executor.mark_bash_argv_initialized();
            }
            // GNU shell.c:257: --debugger sets debugging_mode; the bashdb
            // starter runs at startup (start_debugger, shell.c:764/:795).
            "debugger" => {
                executor.set_env("__RUBASH_DEBUGGER_MODE", "1");
            }
            "noprofile" => {
                executor.set_env("__RUBASH_NO_PROFILE", "1");
            }
            "norc" => {
                executor.set_env("__RUBASH_NO_RC", "1");
            }
            _ => {}
        }
        index += 1;
    }
    (index, None)
}

/// show_shell_usage (shell.c:2056-2103) with extra=0: the usage block the
/// option parser writes to stderr. GNU renders it with the invoked shell
/// name (shell.c:2084-2088 `shell_name`), which the upstream suites
/// normalize (sed) to the canonical name; under the canonical `bash`
/// invocation these bytes are unchanged. rubash#3254: the name is the
/// startup diagnostic name — except an empty argv[0] rescues to PROGRAM
/// here, because set_shell_name rebinds an empty `shell_name` to
/// `"bash"` while `dollar_vars[0]` stays empty (#3355), so the usage
/// block prints `bash` where the diagnostic line itself prints an empty
/// name.
fn show_shell_usage(startup_error_name: &str) {
    // The usage name is the shell_name face, not the $0 face: empty
    // means "bash" here (see the doc comment above).
    let usage_name = if startup_error_name.is_empty() {
        "bash"
    } else {
        startup_error_name
    };
    eprint!(
        "{usage_name} [GNU long option] [option] ...
{usage_name} [GNU long option] [option] script-file ...
"
    );
    eprintln!("GNU long options:");
    for name in LONG_OPTIONS {
        eprintln!("	--{name}");
    }
    eprintln!("Shell options:");
    eprintln!("	-ilrsD or -c command or -O shopt_option		(invocation only)");
    eprintln!("	-abefhkmnptuvxBCEHPT or -o option");
}

// `invocation_help_name` and `show_shell_help` moved to `rubash::usage`
// (issue #585 host-half): the niu launcher answers `bash --help` through
// the lib so both binaries print byte-identical GNU usage.

/// Read a script operand for the --pretty-print / --dump-strings
/// drivers (the same open_shell_script exit matrix as the script-file
/// driver: ENOENT -> 127 (EX_NOTFOUND), any other open error -> 126
/// (EX_NOINPUT) — `bash -D missing` exits 127, not 1 (rubash#262)).
/// On error the diagnostic is printed here and the exit code returned.
fn read_script_operand(executor: &mut Executor, script: &str) -> Result<String, i32> {
    let path = executor.resolve_shell_path(script);
    let Ok(contents) = rubash::script_driver::read_script_bytes(&path) else {
        let (message, code) = match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => ("Is a directory".to_string(), 126),
            Ok(_) => ("Permission denied".to_string(), 126),
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::NotFound {
                    127
                } else {
                    126
                };
                (rubash::posix_errors::message(&e), code)
            }
        };
        let shell_name = executor
            .get_env("__RUBASH_SHELL_NAME")
            .or_else(|| executor.get_env("BASH_ARGV0"))
            .unwrap_or("bash");
        eprintln!("{shell_name}: {script}: {message}");
        return Err(code);
    };
    Ok(contents)
}

/// pretty_print_loop (eval.c:215-253): parse the script and print each
/// command canonically (print_cmd.c) followed by one newline, then exit
/// successfully (shell.c:830-831).
fn run_pretty_print(executor: &mut Executor, script: &str) -> i32 {
    match read_script_operand(executor, script) {
        Ok(contents) => run_pretty_print_text(executor, &contents),
        Err(code) => code,
    }
}

/// The contents-based core of [`run_pretty_print`] (pretty_print_loop,
/// eval.c:215-253), shared by the script-file form and the stdin form.
/// The loop itself lives in the library
/// (`rubash::parser::ast_print::pretty_print_input`) so hosts print
/// identically; this wrapper owns the executor-side parse-error
/// report and the exit code.
fn run_pretty_print_text(executor: &mut Executor, contents: &str) -> i32 {
    let posix = executor.get_env("__RUBASH_POSIX_MODE").as_deref() == Some("1");
    let outcome = rubash::parser::ast_print::pretty_print_input(contents, posix);
    if let Some(command) = &outcome.parse_error {
        // GNU eval.c:215-253 pretty_print_loop: read_command's parse
        // error longjmps to top_level — yyerror's stderr diagnostic
        // already fired, commands parsed before the error have printed,
        // nothing after it does, and the loop returns
        // EXECUTION_FAILURE.
        executor.report_pretty_print_parse_error(command);
        print!("{}", outcome.output);
        let _ = io::stdout().flush();
        return 1;
    }
    print!("{}", outcome.output);
    0
}

/// -D / --dump-strings over a script file (shell.c:506-510,
/// locale.c:550): dump the file's locale strings and exit; the script
/// never executes (rubash#1977).
fn run_dump_strings(executor: &mut Executor, script: &str, po: bool) -> i32 {
    match read_script_operand(executor, script) {
        Ok(contents) => {
            dump_strings_text(&contents, po, script);
            0
        }
        Err(code) => code,
    }
}

/// The text-based core of the dump drivers, shared by the script-file,
/// -c and stdin forms: collect the locale strings through the library
/// entry (`rubash::locale::collect_locale_strings`) and print the GNU
/// rendering.
fn dump_strings_text(contents: &str, po: bool, source_name: &str) {
    let mut strings = Vec::new();
    rubash::locale::collect_locale_strings(contents, 1, &mut strings);
    print!(
        "{}",
        rubash::locale::render_locale_string_dump(&strings, po, source_name)
    );
    let _ = io::stdout().flush();
}

fn run_command_string_with_init(
    executor: &mut Executor,
    command: &str,
    init_file: Option<&str>,
) -> i32 {
    // rubash#948: -c operand entry escaping — the boundary documented on
    // substitution_metadata::command_string_entry_text. The respawn
    // exclusion is a DOUBLE-ESCAPE exclusion only, not an all-`-c`
    // exclusion: a respawned `&`/coproc child's operand is serialized AST
    // already in transport spelling (E400 pairs, raw-byte markers) and must
    // not be re-escaped, while a user-supplied -c string is fresh source —
    // the same class as a script file or stdin — and gets marker-zone
    // entry escaping so a literal marker-zone char stays user data instead
    // of live protocol. The escaping preserves existing E400 pairs so
    // transport-spelled argv from a rubash parent is not double-encoded.
    let command = if rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        std::borrow::Cow::Borrowed(command)
    } else {
        std::borrow::Cow::Owned(rubash::script_driver::command_string_entry_text(command))
    };
    executor.inherit_process_stdin();
    // GNU shell.c:1969 initialize_job_control runs inside
    // initialize_shell_basics, long before the -c string is parsed, so the
    // `-m`-without-a-terminal diagnostics and `$-` drop land before any
    // command output (empirical: `bash -m -c 'echo $-'` -> two stderr lines
    // then `hBc`).
    apply_startup_job_control(executor);
    // rubash#2072: a respawned internal child is GNU's forked subshell
    // (execute_cmd.c:1576 execute_in_subshell), not a new interactive
    // process — shell.c init_interactive runs only for a process the
    // user invoked with -i, and this child's argv carries no -i (the
    // __RUBASH_INTERACTIVE marker merely rode the spawn env from the
    // interactive parent). Re-running the interactive defaults here
    // clobbered the verbatim-inherited option state (a parent's
    // `set +H` came back on inside every background child).
    // rubash#2129: the same reasoning covers a NON-respawned `-c`
    // child that inherited the marker — init_interactive is an
    // own-invocation step (shell.c:540-549), so the gate reads the
    // process's own shape, not the env carrier.
    if own_interactive_shell()
        && !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed)
    {
        apply_init_interactive_defaults(executor);
    }
    // shell.c:722 run_startup_files runs before the rcfile/-c string
    // (rubash#487): `bash -lc` reads the profile chain, `bash -ic` the rc
    // chain; `exit` in a startup file terminates before the command runs.
    // shell.c:764: start_debugger precedes run_one_command, so the starter
    // file lands before both the rc chain and the -c string.
    if executor.get_env("__RUBASH_DEBUGGER_MODE").as_deref() == Some("1") {
        start_debugger(executor);
    }
    let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, interactive);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // rubash#297: `exit` in the rcfile terminates the shell before the
        // -c string runs (GNU builtins/exit.def -> exit_shell; verified
        // `bash --rcfile rc -i -c 'echo XC'` with `exit 7` in rc -> `A`
        // only, rc 7 — the -c string is never executed).
        if executor.take_exit_jump_pending() {
            let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
            return finish_shell(executor, status, interactive);
        }
    }
    // shell.c:546-547 `-i` forces init_interactive (histexp_flag -> H in
    // `$-`), and shell.c:799-811 runs bash_initialize_history + load_history
    // for every interactive shell — including one executing a -c string —
    // after the startup files. rubash#151: this path previously skipped
    // prepare_interactive_history entirely.
    // rubash#2072: same fork-child exclusion as the defaults above — a
    // respawned child neither loads $HISTFILE nor saves to it at exit;
    // GNU runs the history-file protocol only in the top-level
    // interactive shell (bashhist.c load_history / exit_shell's
    // maybe_save_shell_history on the reader shell).
    // rubash#2129: gated on the OWN invocation shape for the same
    // reason as the defaults above — an inherited marker alone does
    // not make this `-c` process interactive.
    if own_interactive_shell()
        && !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed)
    {
        prepare_interactive_history(executor);
    }
    let line_offset = executor
        .get_env("__RUBASH_LINE_OFFSET")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
    // bash -c text goes through the same grouped driver when it enables
    // aliases or history: `bash -c 'alias a=b\na'` must see the definition
    // before the reader expands `a` (GNU reads command-by-command,
    // parse.y:3249), and `bash -c 'set -H\necho !!'` must expand history on
    // the lines read after `set -H` runs (bashhist.c pre_process_line is
    // applied per input line as the parser pulls it).
    // Either way this is shell.c run_one_command, NOT reader_loop:
    // current_command_number never increments (`\#` prints 1 — GNU probe
    // target/gapfix2/cc.sh).
    executor.set_command_string_mode(true);
    // rubash#1497: arm the final-unit exec replacement for this -c
    // string (consumed by its last reader unit; the grouped driver
    // re-arms per group so only the final group carries it).
    // Respawned children (background/coproc bodies) run under a
    // different process contract — the parent shell reaps and reports
    // them as jobs — so they never arm.
    if !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        executor.set_command_string_final_pending(true);
    }
    // rubash#414: alias expansion live at reader start (CLI -o posix /
    // --posix / -O expand_aliases — shell.c:1853 init_noninteractive sets
    // expand_aliases = posixly_correct) takes the incremental grouped
    // driver; GNU's reader is always command-by-command.
    let alias_live_at_start = executor.alias_expansion_enabled();
    // rubash#2332: a respawned child's `-c` text IS its transported
    // root body; arm the root-span re-seed for exactly this driver
    // call (run_source_impl consumes the __RUBASH_FORK_ROOT_SPANS
    // install unit by unit while armed). Ordinary `-c` strings carry
    // no install and the re-seed is a no-op for them.
    executor.set_root_line_span_run_armed(true);
    // shell.c run_one_command executes the -c string through
    // parse_and_execute (builtins/evalstring.c), whose DISCARD arm
    // folds the pre-set status to EXECUTION_FAILURE and continues the
    // string (evalstring.c:425-442) — unlike the script reader_loop
    // (eval.c:111-118), which preserves the pre-set status. Enter the
    // frame for the run so the discard catches fold the same way
    // (rubash#2369: `bash -c 'echo ${BASH_SOURCE:=X}'` exits 1).
    let saved_frame = executor.enter_parse_and_execute_frame();
    let status = if script_uses_history(&command)
        || script_uses_aliases(&command, alias_live_at_start)
        || rubash::script_driver::script_may_toggle_verbose(&command)
    {
        run_script_with_history(executor, &command, None)
    } else {
        // rubash#2773: GNU reads a `-c` string line by line like any
        // other input (flags.c:284 echo_input_at_read = verbose_flag;
        // parse.y:2712 prints each line as read, under the flag state
        // then in effect — verified against GNU bash 5.3.20: a
        // mid-string `set +v` stops the echo, a mid-string `set -v`
        // starts it). The scan above routed every string that may
        // toggle the flag to the grouped reader, whose per-line read
        // point samples the live state; on this fast path the entry
        // state is the state at every line's read, so one boundary
        // echo of the whole string is the same answer.
        rubash::script_driver::echo_verbose_input_lines(executor, &command);
        run_source_with_line_offset(executor, &command, interactive, line_offset, None, None)
    };
    executor.exit_parse_and_execute_frame(saved_frame);
    executor.set_root_line_span_run_armed(false);
    // rubash#2928: a `-c` string has no second read after its last
    // list, so GNU never prints its background death notices (parse.y
    // shell_getc has no next pull) — drop them before finish_shell's
    // stream-end flush. Foreground notices stay (GNU reports those
    // synchronously from wait_for). Respawned children keep the
    // stream-end behavior: their own background deaths belong to the
    // transporting parent's job table, not this `-c` run.
    if !rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        executor.drop_pending_background_signal_notices();
    }
    executor.set_command_string_mode(false);
    finish_shell(executor, status, interactive)
}

fn run_script_file_with_init(
    executor: &mut Executor,
    script: &str,
    args: &[String],
    init_file: Option<&str>,
) -> i32 {
    // GNU shell.c:1969 initialize_job_control runs before open_shell_script
    // (shell.c:1572), so the `-m`-without-a-terminal diagnostics precede
    // both the script-name binding and any script output, and report the
    // shell's own name, not the script's (empirical: `bash -m p.sh` ->
    // "bash: cannot set terminal process group ... / no job control in this
    // shell" then `hB`).
    apply_startup_job_control(executor);
    // GNU shell.c:1572-1601 (open_shell_script): the script name is tried
    // as given; when that fails and the name has no path separator, it is
    // searched in $PATH (find_path_file, findcmd.c:258) - that is how
    // "bash ls" finds and then refuses the binary /bin/ls.
    let mut path = executor.resolve_shell_path(script);
    let mut bytes = fs::read(&path).ok();
    // rubash#2302: when the PATH search below supplies the file, GNU
    // open_shell_script REPLACES filename with the found path
    // (shell.c:1595-1597: filename = path_filename) and push_source
    // records THAT name in BASH_SOURCE (shell.c:1640 push_source
    // (filename)) — while dollar_vars[0] keeps script_name as spelled
    // (shell.c:1613). Remember the found name for the reader seed.
    let mut path_found_name: Option<String> = None;
    if bytes.is_none() && !script.contains('/') && !script.contains('\\') {
        if let Some(found) = executor.find_script_on_path(script) {
            if let Ok(found_bytes) = fs::read(&found) {
                // rubash#2317: the recorded name is the search's own
                // string — the as-written join of the winning PATH
                // element (find_in_path_element's sh_makepath) — so a
                // relative element records `sub/name`, not the anchored
                // absolute form `found` carries for the open. Fall back
                // to the found path's display form if the walk no
                // longer resolves the name.
                let recorded = executor
                    .find_script_recorded_name(script)
                    .unwrap_or_else(|| found.to_string_lossy().into_owned());
                path_found_name = Some(executor.script_identity_display_path(&recorded));
                path = found;
                bytes = Some(found_bytes);
            }
        }
    }
    let Some(bytes) = bytes else {
        // GNU shell.c:1572-1601 open_shell_script: on open failure,
        // file_error(filename) prints the diagnostic and
        // sh_exit ((e == ENOENT) ? EX_NOTFOUND : EX_NOINPUT) exits 127
        // for a missing file and 126 for every other open error
        // (shell.h:65-66 EX_NOINPUT=126, EX_NOTFOUND=127); the directory
        // case (file_isdir, just below the open) prints "Is a directory"
        // with the same EX_NOINPUT. Windows reports ERROR_ACCESS_DENIED
        // when a directory is opened, so classify from metadata rather
        // than the errno of the failed read (rubash#262).
        let is_dir = std::fs::metadata(&path)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        let (message, code) = match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => ("Is a directory".to_string(), 126),
            Ok(_) => ("Permission denied".to_string(), 126),
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::NotFound {
                    127
                } else {
                    126
                };
                (rubash::posix_errors::message(&e), code)
            }
        };
        // GNU error.c:90-117 get_name_for_error: in non-interactive mode,
        // $0 (dollar_vars[0]) is used as the error prefix. When running
        // `${THIS_SH} ./errors1.sub`, $0 is the full path of the shell
        // executable (e.g. /usr/local/bin/bash). The directory arm is the
        // exception: open(2) succeeds on a directory, so dollar_vars[0]
        // has already been rebound to the spelled script name when
        // file_isdir reports EISDIR (shell.c:1604-1620) — `bash /`
        // reports `/: /: Is a directory`, not `bash: /: Is a directory`.
        // Every other failure happens at open, before the rebind, so the
        // prolog stays the shell's own name.
        if is_dir {
            // The filename slot is the name GNU opened: the spelled
            // operand, or the PATH-found path when the search supplied
            // it (shell.c:1595-1597 replaces filename with
            // path_filename).
            let shown = path_found_name.as_deref().unwrap_or(script);
            eprintln!("{script}: {shown}: {message}");
        } else {
            let shell_name = executor
                .get_env("__RUBASH_SHELL_NAME")
                .or_else(|| executor.get_env("BASH_ARGV0"))
                .unwrap_or("bash");
            eprintln!("{shell_name}: {script}: {message}");
        }
        return code;
    };
    // GNU shell.c:1685-1692 + general.c:718-741 (check_binary_file): a
    // script whose first line (two lines when it starts with a #!
    // interpreter specifier) contains NUL, or an ELF image, is refused with
    // "cannot execute binary file" and EX_BINARY_FILE (126).
    if check_binary_file(&bytes) {
        // GNU shell.c:1685-1692 + error.c:74-117: dollar_vars[0] was
        // rebound to the spelled script name right after the open
        // (shell.c:1604-1609), so internal_error's prolog is the script
        // name and the %s is the opened filename — `bash /bin/sh`
        // reports `/bin/sh: /bin/sh: cannot execute binary file`,
        // `bash ls` (PATH hit) reports `ls: /bin/ls: ...`. The
        // invocation suite's `sed 's|^.*: ||'` normalizes the full
        // form back to the bare diagnostic, so emitting the GNU prolog
        // is correct under both harnesses.
        let shown = path_found_name.as_deref().unwrap_or(script);
        eprintln!("{script}: {shown}: cannot execute binary file");
        return 126;
    }
    // general.c:718 check_binary_file is GNU's ONLY script rejection gate
    // (ELF magic / NUL in the first line, two with `#!`); shell.c reads the
    // rest as raw bytes with no UTF-8 validity check, so invalid-sequence
    // bytes decode as raw-byte marker pairs instead of refusing the script
    // (rubash#132).
    let contents = rubash::script_driver::bytes_to_script_text(&bytes);

    // GNU shell.c:1572-1601 binds dollar_vars[0] to the script name exactly
    // as the caller spelled it. rubash's native launch cannot see that
    // spelling: an MSYS-style caller passes `/d/...` and the MSYS runtime
    // hands native processes a converted `D:/...` argv. The shell's own $PWD
    // displays in the POSIX domain (shell_pwd_display_path), so $0 and
    // BASH_SOURCE must be mapped back to that same domain or
    // dirname/parameter-chops compose across two path domains
    // (rubash#224: bats-core builds `1-D:\...src` when BASH_SOURCE is `D:/`
    // while $PWD stays `/d/`). Relative and already-POSIX names pass through
    // unchanged.
    let script_name = if script.as_bytes().get(1) == Some(&b':') {
        executor.script_identity_display_path(script)
    } else {
        script.to_string()
    };
    // rubash#2302: __RUBASH_SCRIPT_NAME is the reader-name carrier (it
    // seeds BASH_SOURCE and the in-script diagnostic names), so it
    // takes the PATH-found name when the search supplied the file;
    // BASH_ARGV0 ($0) keeps the spelled name either way (shell.c:1613
    // vs shell.c:1640, above).
    let reader_name = path_found_name.as_deref().unwrap_or(&script_name);
    executor.set_env("__RUBASH_SCRIPT_NAME", reader_name);
    // rubash#3105: the script name is raw argv seeding a
    // shell-visible variable — entry-encode it (GNU binds
    // dollar_vars[0] verbatim, shell.c:1613-1614). The reader-name
    // carrier above keeps the raw spelling.
    executor.set_env("BASH_ARGV0", &entry_encode_argv_value(&script_name));
    // shell.c:1613 rebinds dollar_vars[0] to script_name at every script
    // entry, so a parent's BASH_ARGV0 assignment snapshot must not survive
    // the boundary (the __RUBASH_* keys ride the process env).
    executor.remove_env("__RUBASH_ARGV0_AFTER_UNSET");
    executor.inherit_process_stdin();
    // rubash#3105: script-file positionals are raw argv words.
    executor.set_positional_params(entry_encode_argv(args));
    // rubash#3909: bind_args latch (shell.c:1504-1529) — see the `-c`
    // arm above.
    executor.latch_bash_argv_after_startup_bind();
    // shell.c:722 run_startup_files precedes the rcfile/script body
    // (rubash#487): `bash -l script` reads the profile chain first.
    // shell.c:795: start_debugger gates scripts too, before any body
    // command runs.
    if executor.get_env("__RUBASH_DEBUGGER_MODE").as_deref() == Some("1") {
        start_debugger(executor);
    }
    // shell.c:546-547: forced_interactive (`-i script`) reaches
    // init_interactive too, and shell.c:580 shell_initialize then applies
    // the history-variable defaults (variables.c:654-661) — both BEFORE
    // the startup files (shell.c:722). Without this arm the engine never
    // defaults the history option or HISTFILE on the script-file path,
    // and after the niubash#661 removal of the post-startup re-default
    // the session would neither load nor save at all.
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        apply_interactive_history_defaults(executor);
    }
    let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, interactive);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // rubash#297: `exit` in the rcfile terminates the shell before the
        // script body runs (GNU builtins/exit.def -> exit_shell).
        if executor.take_exit_jump_pending() {
            let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
            return finish_shell(executor, status, interactive);
        }
    }
    // shell.c:546-547 + 799-811: `-i` before a script file still forces
    // init_interactive and the interactive history setup, so `$-` gains
    // H (rubash#151: previously missing on this path; empirical GNU:
    // `bash -i p.sh` -> `himBH`).
    let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
    if interactive {
        prepare_interactive_history(executor);
    }
    // shell.c:1715-1717: `bash -i scriptname` with a non-tty script fd runs
    // init_interactive_script, which zeroes GNU's `interactive` C global
    // (keeping interactive_shell=1) — so an `exit` inside the script does
    // not echo "exit" the way a reader-phase exit does. Only the
    // exit.def:59-62 echo is suppressed (rubash#297).
    executor.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
    let uses_hist = script_uses_history(&contents);
    // rubash#414: alias expansion live at reader start (CLI -o posix /
    // --posix / -O expand_aliases — shell.c:1853) takes the incremental
    // grouped driver, matching GNU's command-by-command reader.
    let uses_alias = script_uses_aliases(&contents, executor.alias_expansion_enabled());
    // rubash#1093: a runtime `shopt -s extglob` (eval/function/sourced
    // file) opens the parse-time extglob gate for later commands under
    // GNU's incremental script reader, but the whole-file fast path
    // below already parsed them. Route such scripts through the grouped
    // driver, which lexes each group after the previous groups ran.
    let uses_parse_gates = script_uses_runtime_parse_gates(&contents);
    // rubash#2960: a script that may leave `onecmd` standing — or one
    // entered with the flag already on (`-t` at invocation, read
    // through the option's env key like apply_startup_job_control
    // reads monitor's) — needs the grouped reader's per-unit
    // consultation (eval.c:206-207); the whole-file fast path has no
    // unit boundary to consult at.
    let uses_onecmd = script_may_set_onecmd(&contents)
        || executor.get_env("__RUBASH_SETOPT_onecmd").as_deref() == Some("1");
    // rubash#2773: `set -v` echo is a READ-time effect (flags.c:284
    // echo_input_at_read = verbose_flag; parse.y:2712 prints the line
    // as read, under the flag state then in effect). A script that
    // may toggle verbose mid-read — or one entered with the flag
    // already on — needs the grouped reader's per-line read point;
    // the whole-file fast path parses every line before any of them
    // executes, so it can neither start echoing at a mid-script
    // `set -v` nor stop at a `set +v`.
    let uses_verbose = rubash::script_driver::script_may_toggle_verbose(&contents)
        || executor.shell_option_enabled("verbose");
    let status = if uses_hist || uses_alias || uses_parse_gates || uses_onecmd || uses_verbose {
        run_script_with_history(executor, &contents, None)
    } else {
        run_source(executor, &contents, interactive)
    };
    executor.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
    let fin = finish_shell(executor, status, interactive);
    fin
}

/// shell.c:1830-1842 init_interactive: `-i` forces the interactive
/// defaults IMMEDIATELY (shell.c:540-549), long before the startup files
/// run — expand_aliases, history on, and histexp_flag (the H in `$-`).
/// init_interactive never sets no_line_editing, so the readline DEFAULT
/// editing mode applies: `[[ -o emacs ]]` is
/// `no_line_editing == 0 && rl_editing_mode == 1`
/// (builtins/set.def:446-449) and readline defaults to emacs — ON for
/// every interactive shell regardless of stdin being a tty (rubash#312:
/// `--rcfile`/`-s`/`-c` paths under piped stdin kept it off and killed
/// ble.sh at its noediting gate). shell.c:1863-1870
/// init_interactive_script (the `bash -i script` path) instead runs
/// init_noninteractive first — `no_line_editing = 1` — which is why that
/// one shape reports emacs OFF; the script-file init path therefore does
/// NOT call this. `--noediting` (no_line_editing=1) and an explicit
/// `-o vi` both keep emacs off.
fn apply_init_interactive_defaults(executor: &mut Executor) {
    // GNU shell.c:1835-1837 init_interactive: `if (enable_history_list ==
    // -1) enable_history_list = 1;` — the interactive default arms history
    // only when nothing has set the option yet; a preset (an embedding
    // host, a host contract carrier) stands. Forcing the option ON here is
    // what a startup file's `set +o history` must be able to survive: the
    // defaults run BEFORE the startup files, whose opt-out is the user's
    // word (niubash#660 — the unconditional set made an opted-out shell
    // record and save anyway).
    apply_interactive_history_defaults(executor);
    // GNU shell.c:1839 init_interactive seeds histexp_flag from the
    // invocation-time state (bashhist.c: the interactive default is
    // HISTEXPAND_DEFAULT) — an explicit `+H` on the command line has
    // already written the carrier by now and must survive the default
    // (rubash#2733). Same set-if-unset shape as the history default
    // in apply_interactive_history_defaults.
    if executor.get_env("__RUBASH_SETOPT_histexpand").is_none() {
        executor.set_shell_option("histexpand", true);
    }
    if executor.get_env("__RUBASH_NO_EDITING").as_deref() == Some("1") {
        return;
    }
    if executor.get_env("__RUBASH_SETOPT_vi").as_deref() == Some("1") {
        return;
    }
    executor.set_shell_option("emacs", true);
}

/// The interactive defaults of the history-WRITE family, applied at
/// startup-option time — before the startup files can override either.
///
/// GNU shell.c:1835-1837 init_interactive: `if (enable_history_list == -1)
/// enable_history_list = 1;` — the option default arms history only when
/// nothing has set it yet. GNU variables.c:654-661 initialize_shell_variables
/// (shell.c:580 shell_initialize, right after init_interactive at 547 and
/// still BEFORE run_startup_files at 722): `if (remember_on_history) {
/// name = bash_default_histfile(); set_if_not("HISTFILE", name); }` —
/// bashhist.c:420 bash_default_histfile is the user's ~/.bash_history.
/// Both are set_if_not-shaped: a preset or an inherited value stands, and
/// a startup file may freely reassign or unset HISTFILE afterwards — the
/// post-startup load site (shell.c:806-811) reads whatever HISTFILE then
/// holds and never re-defaults it (niubash#661: the engine re-defaulted
/// HISTFILE AFTER the startup files, resurrecting the default after an
/// rcfile `unset HISTFILE` so the shell loaded and saved the default file
/// anyway).
fn apply_interactive_history_defaults(executor: &mut Executor) {
    if executor.get_env("__RUBASH_SETOPT_history").is_none() {
        executor.set_shell_option("history", true);
    }
    // The remember_on_history gate: the option default above just armed
    // the carrier when absent, so the carrier now reads "1"/"0".
    if executor.get_env("__RUBASH_SETOPT_history").as_deref() != Some("1") {
        return;
    }
    if executor.get_env("HISTFILE").is_none() {
        if let Some(home) = executor.get_env("HOME") {
            if !home.is_empty() {
                executor.set_env("HISTFILE", &format!("{home}/.bash_history"));
            }
        }
    }
}

fn apply_interactive_alias_default(executor: &mut Executor, explicit: Option<bool>) {
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        executor.set_shopt_option("expand_aliases", explicit.unwrap_or(true));
    }
}

fn run_no_script_with_init(
    executor: &mut Executor,
    init_file: Option<&str>,
    alias_expansion_override: Option<bool>,
) -> i32 {
    // GNU shell.c:541-547: `forced_interactive (-i) || (no -c command and
    // no --wordexp and (no remaining operands or -s) and isatty(stdin) and
    // isatty(stderr))` -> init_interactive, which runs before the startup
    // files. Every caller of this driver has consumed its operands (bare
    // invocation or trailing options only), so the tty pair alone derives
    // the same interactivity `-i` forces. stderr not a terminal (e.g.
    // `rubash 2>log` on a console) keeps the shell NON-interactive — GNU
    // then reads the tty stdin as a plain script with no prompts.
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        // rubash#2129: the tty pair is this process's OWN interactive
        // shape (shell.c:540-549) — record it even when the env carrier
        // already rode in, so a genuine nested interactive shell still
        // sources its startup files.
        OWN_INTERACTIVE_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
        if executor.get_env("__RUBASH_INTERACTIVE").is_none() {
            executor.set_env("__RUBASH_INTERACTIVE", "1");
        }
    }
    apply_interactive_alias_default(executor, alias_expansion_override);
    executor.inherit_process_stdin();
    apply_startup_job_control(executor);
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        apply_init_interactive_defaults(executor);
    }
    // shell.c:722 run_startup_files before the rcfile/reader (rubash#487):
    // a bare login shell reads the profile chain, a non-login interactive
    // shell reads the rc chain.
    // shell.c:795: start_debugger fires here too, but only when this shell
    // is NOT interactive (`reading_shell_script || interactive_shell == 0`)
    // — a piped-stdin bare invocation is exactly GNU's plain-script case.
    if executor.get_env("__RUBASH_DEBUGGER_MODE").as_deref() == Some("1")
        && executor.get_env("__RUBASH_INTERACTIVE").as_deref() != Some("1")
    {
        start_debugger(executor);
    }
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, true);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // GNU: `exit` in a sourced startup file terminates the shell —
        // builtins/exit.def exit_builtin -> exit_shell unwinds through the
        // evalstring parse_and_execute driven by run_startup_files
        // (shell.c:722), and NOTHING after it runs: not the interactive
        // reader, not the remaining stdin (rubash#297; verified GNU 5.3.0:
        // `bash --rcfile rc -i < stdin` with `echo A\nexit 7\necho B` ->
        // stdout `A`, stderr empty, rc 7, stdin line never read).
        if executor.take_exit_jump_pending() {
            return finish_shell(executor, status, true);
        }
    }
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        // shell.c:806-811 runs after the startup files; the -i no-arg
        // fallback previously did this before them (main.rs call site).
        prepare_interactive_history(executor);
    }
    // parse.y:1710-1711: an interactive shell reads EVERY command through
    // yy_readline_get -> bashline.c:460-461 bash_readline -> readline(),
    // whose prompt stream is stderr — for the tty (console) case just as
    // for the piped one. The old branch here ran a placeholder banner +
    // hardcoded `$ ` reader instead (rubash#419).
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        run_interactive_stdin(executor)
    } else {
        run_stdin_script(executor)
    }
}

fn run_stdin_script_with_init(
    executor: &mut Executor,
    init_file: Option<&str>,
    alias_expansion_override: Option<bool>,
) -> i32 {
    // GNU shell.c:541-547: the interactive test's second arm is
    // `(arg_index == argc) || read_from_stdin`; `-s` sets read_from_stdin,
    // so tty stdin + tty stderr make `bash -s` interactive too. Without
    // `-i` and with a piped stdin the shell stays non-interactive.
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        // rubash#2129: the tty pair is this process's OWN interactive
        // shape (shell.c:540-549) — record it even when the env carrier
        // already rode in, so a genuine nested interactive shell still
        // sources its startup files.
        OWN_INTERACTIVE_SHELL.store(true, std::sync::atomic::Ordering::Relaxed);
        if executor.get_env("__RUBASH_INTERACTIVE").is_none() {
            executor.set_env("__RUBASH_INTERACTIVE", "1");
        }
    }
    apply_interactive_alias_default(executor, alias_expansion_override);
    executor.inherit_process_stdin();
    // Same ordering as the script-file path: shell.c:1969
    // initialize_job_control precedes stdin reader setup, and shell.c:547 +
    // 799-811 make `-i -s` an interactive shell with history initialized, so
    // `$-` gains H (rubash#151; empirical GNU: `echo 'echo $-' | bash -i -s`
    // -> `himBHs`).
    apply_startup_job_control(executor);
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        apply_init_interactive_defaults(executor);
    }
    // shell.c:722 run_startup_files before the rcfile/stdin reader
    // (rubash#487), same branch structure as the no-script driver.
    // shell.c:795's gate covers the stdin script reader as well.
    if executor.get_env("__RUBASH_DEBUGGER_MODE").as_deref() == Some("1") {
        start_debugger(executor);
    }
    if let Some(status) = run_startup_files(executor, init_file) {
        return finish_shell(executor, status, true);
    }
    if let Some(init_file) = init_file.filter(|rc| init_file_needs_direct_run(executor, rc)) {
        let status = run_init_file(executor, init_file);
        // rubash#297: `exit` in the rcfile terminates the shell before the
        // stdin reader starts (GNU builtins/exit.def -> exit_shell; verified
        // `bash --rcfile rc -i -s < stdin` -> `A`, rc 7, stdin unread).
        if executor.take_exit_jump_pending() {
            let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
            return finish_shell(executor, status, interactive);
        }
    }
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        prepare_interactive_history(executor);
    }
    // Interactive (-i forced, or the `-s` tty pair above): GNU reads the
    // commands through readline with the prompt on stderr (parse.y:1710
    // yy_readline_get; verified WSL GNU 5.3.0: `printf 'echo $-\n' | bash
    // -i -s` renders PS1 on stderr before the echo). Non-interactive `-s`
    // with piped stdin stays the promptless script driver.
    if executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1") {
        run_interactive_stdin(executor)
    } else {
        run_stdin_script(executor)
    }
}

/// Whether the drivers' direct --rcfile call should run: false when
/// run_startup_files already sourced this exact file (recorded in
/// __RUBASH_SOURCED_RC) — without this, interactive shells source
/// --rcfile twice (issue312 gate test).
///
/// GNU shell.c run_startup_files (shell.c:1156-1245): the file named
/// by --init-file/--rcfile (bashrc_file) is executed by exactly one
/// arm — execute_bashrc_file, reached only by an interactive,
/// non-login, non-posix shell invoked as bash with no_rc clear
/// (shell.c:1235-1237). Every other shape closes the door: a
/// non-interactive shell returns right after the $BASH_ENV step
/// (shell.c:1214-1221), a login shell bumps no_rc and reads the
/// profile chain instead (shell.c:1196-1206, 1223-1233), --norc sets
/// no_rc at parse time, and the sh/posix arms read $ENV
/// (shell.c:1238-1245). The direct run survives only for the shapes
/// where that one arm applies but the chain could not record the
/// file — an empty HOME empties the chain's file list — and must not
/// reopen any of the four closed doors (rubash#2436; the interactive
/// $ENV-arm door was rubash#2412).
fn init_file_needs_direct_run(executor: &Executor, init_file: &str) -> bool {
    if executor.get_env("__RUBASH_SOURCED_RC").as_deref() == Some(init_file) {
        return false;
    }
    if !own_interactive_shell() {
        return false;
    }
    if own_login_shell() {
        return false;
    }
    if executor.get_env("__RUBASH_NO_RC").as_deref() == Some("1") {
        return false;
    }
    if own_act_like_sh() || executor.shell_option_enabled("posix") {
        return false;
    }
    true
}

/// rubash#3254: the driver-time diagnostic name — GNU error.c:90-120
/// `get_name_for_error` at the point the debugger / startup-file
/// diagnostic fires: `dollar_vars[0]` as currently bound. The `-c`
/// and script arms rebind `BASH_ARGV0` before the drivers run (the
/// `-c` `$0` operand, the script name as spelled — shell.c:1613), so
/// it is read from the executor, not from the invocation name: an
/// imported `BASH_ARGV0` has applied by now (variables.c set_argv0)
/// and a script's `$0` wins over it (probed: `BASH_ARGV0=custom`
/// still prints the script path for `--debugger script.sh`, and
/// `custom:` for `--debugger -c 'echo hi'`). Presence-based, so an
/// empty `$0` stays empty (#3355); only a genuinely absent name falls
/// back to the invocation shell name, then PROGRAM.
fn driver_error_name(executor: &Executor) -> String {
    if let Some(name) = executor.get_env("BASH_ARGV0") {
        return name.to_string();
    }
    executor
        .get_env("__RUBASH_SHELL_NAME")
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "bash".to_string())
}

/// GNU shell.c:1547 start_debugger: run the bashdb starter file once before
/// any user command (-c string, script, or stdin script — never a bare
/// interactive shell, shell.c:795's `reading_shell_script ||
/// interactive_shell == 0` gate). GNU bakes one configure-time starter path
/// (DEBUGGER_START_FILE); we cannot know the host bash's prefix, so the
/// search is `BASHDB_START_FILE` (documented seam for hosts whose prefix
/// differs — Termux, custom --prefix builds) then the two conventional
/// install locations. On a total miss GNU warns internally and clears
/// debugging_mode (shell.c:1559-1561); the flag itself never sets extdebug —
/// bashdb's own init does, which the sourced file performs here through the
/// normal shopt path.
fn start_debugger(executor: &mut Executor) {
    if executor.get_env("__RUBASH_DEBUGGER_ATTEMPTED").is_some() {
        return;
    }
    executor.set_env("__RUBASH_DEBUGGER_ATTEMPTED", "1");
    let mut candidates: Vec<String> = vec![
        "/usr/local/share/bashdb/bashdb-main.inc".to_string(),
        "/usr/share/bashdb/bashdb-main.inc".to_string(),
    ];
    if let Some(over) = executor.get_env("BASHDB_START_FILE") {
        candidates.insert(0, over.to_string());
    }
    let starter = candidates
        .iter()
        .find(|path| std::fs::metadata(executor.resolve_shell_path(path)).is_ok())
        .cloned();
    match starter {
        Some(path) => {
            let _ = run_init_file(executor, &path);
        }
        None => {
            // GNU force_execute_file reports the open failure with the
            // baked path, then start_debugger warns internally
            // (shell.c:1556-1561) and drops the mode; errexit stays
            // suppressed for the attempt (shell.c:1551-1553).
            // rubash#3254: both lines carry the driver-time name
            // (see driver_error_name), not the literal this used
            // to print.
            let name = driver_error_name(executor);
            eprintln!("{name}: {}: No such file or directory", candidates[0]);
            eprintln!("{name}: warning: cannot start debugger; debugging mode disabled");
        }
    }
}

fn run_init_file(executor: &mut Executor, init_file: &str) -> i32 {
    let path = executor.resolve_shell_path(init_file);
    // GNU builtins/evalfile.c:133-138 _evalfile: the fstat'd descriptor
    // is checked for S_ISDIR before any read and reported as `%s: is a
    // directory` (internal_error). Windows refuses to open a directory
    // for reading at all (PermissionDenied), so test the file type first
    // to keep GNU's text instead of the open error's.
    if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
        eprintln!("rubash: {init_file}: is a directory");
        return 1;
    }
    let contents = match rubash::script_driver::read_script_bytes(&path) {
        Ok(contents) => contents,
        // GNU shell.c run_startup_files sources every startup file through
        // builtins/evalfile.c:339 maybe_execute_file, whose flags carry
        // FEVAL_ENOENTOK: a file that does not exist is skipped without a
        // diagnostic (evalfile.c:120 `if (((flags & FEVAL_ENOENTOK) == 0)
        // || errno != ENOENT) file_error (filename);`) and the call returns
        // 0 (evalfile.c:130). Every other open failure (EACCES, ...) is
        // still reported (rubash#3457).
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(e) => {
            // rubash#3254: the driver-time name (see
            // driver_error_name). NOTE: GNU stays silent when a
            // startup file cannot be opened (shell.c run_startup_files
            // / maybe_execute_file); whether this diagnostic should
            // fire at all is a separate divergence, not this ticket —
            // only the name is fixed here.
            eprintln!(
                "{}: {}: {}",
                driver_error_name(executor),
                init_file,
                rubash::posix_errors::message(&e)
            );
            return 1;
        }
    };
    // GNU runs the startup files before the reader-phase `interactive` flag
    // applies (gdb on WSL GNU 5.3.0: exit_builtin inside a --rcfile sees
    // interactive=0 while interactive_shell=1), so builtins/exit.def:59-62
    // does not echo "exit" for an rcfile exit. The marker suppresses only
    // that echo; everything else interactive (expansion flags, $-) is
    // unaffected (rubash#297).
    executor.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
    // GNU shell.c run_startup_files sources the startup files
    // (maybe_execute_file -> source_file): while one runs, the file IS
    // the input stream (error.c:300-316 yy_input_name) and a top-level
    // `return` is legal. The direct whole-file run below set neither
    // marker, so diagnostics fell back to the invocation's `-c` stream
    // name (`bash: -c: line 1:` for a bad rcfile) and a startup file's
    // `return` — e.g. /etc/bash.bashrc's `[ -z "$PS1" ] && return`
    // guard — errored as if typed at top level (rubash#1161). Establish
    // the sourced-file context for the run and restore the caller's
    // afterwards.
    let old_in_source = executor.get_env("__RUBASH_IN_SOURCE").map(str::to_string);
    let old_script_name = executor.get_env("__RUBASH_SCRIPT_NAME").map(str::to_string);
    executor.set_env("__RUBASH_IN_SOURCE", "1");
    executor.set_env("__RUBASH_SCRIPT_NAME", init_file);
    // Drop any stale parse latch so the check below reflects THIS file.
    let _ = executor.take_parse_error();
    let status = run_source(executor, &contents, false);
    // GNU evalstring.c:585-606 (parse_and_execute): a syntax error in a
    // startup file aborts the rest of THAT file and returns EX_BADUSAGE as
    // an ordinary value — the shell prints the diagnostic and keeps
    // starting (verified WSL GNU 5.3.20: `bash --rcfile bad.rc -i -c 'echo
    // AFTER'` prints the error, runs AFTER, exits 0). The flagged ExitCode
    // is the reader-discard jump, not jump_to_top_level — consume it like
    // the `source` builtin's arm (builtins/source/execution.rs) so a broken
    // rc cannot end startup (rubash#1158). A real `exit` carries no parse
    // flag and still propagates (rubash#297).
    if executor.take_parse_error() {
        executor.take_exit_jump_pending();
    }
    match old_script_name {
        Some(value) => executor.set_env("__RUBASH_SCRIPT_NAME", &value),
        None => executor.remove_env("__RUBASH_SCRIPT_NAME"),
    }
    match old_in_source {
        Some(value) => executor.set_env("__RUBASH_IN_SOURCE", &value),
        None => executor.remove_env("__RUBASH_IN_SOURCE"),
    }
    executor.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
    status
}

/// GNU shell.c:722 run_startup_files: the login/interactive startup chain.
/// A login shell sources /etc/profile then the first existing personal
/// profile (rubash#487); a non-login interactive shell sources
/// ~/.bashrc + ~/.niubashrc — no system rc: execute_bashrc_file
/// (shell.c:1130-1141) reads SYS_BASHRC only under `#ifdef SYS_BASHRC`,
/// which the baseline build leaves undefined (config-top.h:95), so
/// /etc/bash.bashrc never runs (rubash#2536; --rcfile replaces the
/// personal rc slot entirely; rubash#1158's .niubashrc sibling is the
/// owner-decided compatible-reading extension). A login shell NEVER takes
/// the rc branch (shell.c:1833 if/else), so `bash -lc` reads profiles
/// only, and `bash -l -i` reads profiles only.
///
/// The login chain is a Unix requirement (getty/ssh/chsh login shells must
/// inherit the system environment; macOS shares the same
/// /etc/profile → ~/.bash_profile chain), so it stays `not(windows)`: on
/// Windows there is no real login concept, -l/--login is accepted, and the
/// branch sources nothing — the pre-existing no-regression behavior. The
/// non-login interactive rc branch instead runs on every platform
/// (rubash#1158: `niu -i` ignored ~/.bashrc because this whole function
/// was cfg-gated out on Windows). `--noprofile` / `--norc` inhibit their
/// respective branches.
///
/// rubash#2129: WHICH branch runs is decided by this process's own
/// invocation shape (the OWN_* statics: own argv `-i`/`-l`, the argv[0]
/// `-` mark, the no-operand tty pair) — never by the inherited
/// `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL` env carriers — and a
/// respawned internal child (RESPAWNED_CHILD) runs no branch at all,
/// $BASH_ENV included.
///
/// Returns Some(exit_status) when a startup file executed `exit`
/// (rubash#297: nothing after a startup-file exit runs) — the caller must
/// return finish_shell immediately.
fn run_startup_files(executor: &mut Executor, rc_override: Option<&str>) -> Option<i32> {
    // rubash#2129: a respawned internal child (process substitution,
    // coproc, async wrapper — every engine spawn site that re-execs
    // this shell stamps `__RUBASH_SHELL_PID` or `__RUBASH_COPROC_CHILD`,
    // which Executor::new folds into RESPAWNED_CHILD) is GNU's forked
    // subshell (execute_cmd.c:1576 execute_in_subshell): it inherits
    // the parent's POST-startup state through the respawn transport
    // and never runs the startup chain — not the profile/rc branches
    // and not $BASH_ENV. The #2072 fix gated the interactive defaults
    // and the history faces on this same door; the startup files were
    // the ungated face.
    if rubash::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    // Run once per process: the four *_with_init drivers are
    // alternatives, but a driver re-entry must not re-source. The
    // guard is the process-local STARTUP_FILES_DONE static
    // (rubash#2133), not an env carrier — as a carrier it was exported
    // to children and suppressed a genuine nested shell's own startup
    // chain (see run_main's consume-on-read strip).
    if STARTUP_FILES_DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    // rubash#2129: the branch shape is this process's OWN invocation
    // shape (shell.c:540-549, shell.c:497-503), never the inherited
    // env carriers — see the OWN_* statics. A `-c` child of an
    // interactive session therefore takes the plain non-interactive
    // branch (no profile, no rc; $BASH_ENV only), exactly like GNU.
    let login = own_login_shell();
    let interactive = own_interactive_shell();
    // GNU shell.c:660-663 (in main, before run_startup_files): a
    // non-interactive shell unbinds the environment-imported PS1/PS2.
    // variables.c imports them like every other environment name;
    // only the interactive shape keeps them (and otherwise gets the
    // set_if_not defaults at the reader). rubash imported them and
    // never unbound, so `rubash -c 'echo $PS1'` echoed the
    // environment's prompt string where GNU prints nothing, and a
    // $BASH_ENV file's `[ -z "$PS1" ]` interactivity guard misread
    // (rubash#2536). The unbind sits after the respawn return above:
    // a fork keeps the parent's post-unbind binding state, it does
    // not re-derive it.
    if !interactive {
        executor.remove_env("PS1");
        executor.remove_env("PS2");
    }
    if !login {
        // The exit door reads the same carrier (the logout-file face
        // in finish_shell): a login mark this process did not earn
        // from its own argv[0]/argv must not make it run
        // ~/.bash_logout either — and dropping the carrier here also
        // stops it riding into this process's children. A genuine
        // login shell (own mark) keeps the carrier untouched.
        executor.remove_env("__RUBASH_LOGIN_SHELL");
    }
    // GNU shell.c run_startup_files branches on the invocation mode
    // (act_like_sh at shell.c:1216/1238, posixly_correct at
    // shell.c:1216/1223): read this process's own mode facts once —
    // act_like_sh from the OWN_* statics, posix from the option state
    // the invocation layer armed (POSIXLY_CORRECT import at
    // Executor::new, --posix in option parsing, the sh binding in
    // apply_invocation_shell_mode).
    let act_like_sh = own_act_like_sh();
    let posix = executor.shell_option_enabled("posix");
    // The $BASH_ENV directory diagnosis belongs to the same gated
    // branch that sources it: a sh/posix shell never touches
    // $BASH_ENV, so it never diagnoses it either.
    if !act_like_sh && !posix {
        diagnose_bash_env_directory(executor, interactive);
    }
    let no_profile = executor.get_env("__RUBASH_NO_PROFILE").as_deref() == Some("1");
    let no_rc = executor.get_env("__RUBASH_NO_RC").as_deref() == Some("1");
    let home = executor.get_env("HOME").unwrap_or_default();
    // The profile/rc branches need HOME; the $BASH_ENV branch below does
    // not (GNU sources it with HOME unset), so an empty HOME only empties
    // the file list instead of returning early (rubash#1479).
    let files = if home.is_empty() {
        Vec::new()
    } else {
        let exists = |path: &str| std::fs::metadata(executor.resolve_shell_path(path)).is_ok();
        // GNU shell.c gates BOTH login profile blocks on
        // posixly_correct == 0: the argv[0]-dash/--login block at
        // shell.c:1196 and the interactive non-posix arm at
        // shell.c:1223 (the posix arm, shell.c:1242-1245, sources
        // $ENV only). A posix-mode login shell therefore never runs
        // the profile chain — interactive it reads $ENV (the env-file
        // step below), non-interactive it reads nothing (rubash#2411).
        if login && !posix {
            login_profile_branch(&home, no_profile, exists)
        } else if interactive && !no_rc && !act_like_sh && !posix {
            // GNU shell.c:1235-1239 / 1242-1245: the bashrc chain is
            // the plain-bash interactive arm only — an interactive
            // shell invoked as `sh` or in posix mode sources $ENV
            // (the env-file step below) instead of any rc file.
            rubash::invocation::nonlogin_interactive_files(&home, rc_override, exists)
        } else {
            Vec::new()
        }
    };
    // issue312 gate: record the rc override sourced here (verbatim CLI
    // form, matching nonlogin_interactive_files) so the drivers'
    // direct run_init_file call can skip it — else interactive shells
    // source --rcfile twice. Only set when actually included: the
    // empty-HOME early return above and the non-interactive/login
    // shapes leave it unset and keep the direct call.
    if let Some(rc) = rc_override {
        if files.iter().any(|file| file == rc) {
            executor.set_env("__RUBASH_SOURCED_RC", rc);
        }
    }
    for file in files {
        let status = run_init_file(executor, &file);
        if executor.take_exit_jump_pending() {
            return Some(status);
        }
    }
    // GNU shell.c run_startup_files (shell.c:1214-1245): the env-file
    // step is selected by invocation mode (see
    // invocation::startup_env_file) — a non-interactive shell sources
    // $BASH_ENV only when it is neither posix mode nor invoked as
    // `sh` (rubash#2392; login shells included, after the profile
    // chain, rubash#1479), and an interactive sh/posix shell sources
    // $ENV in place of the rc chain suppressed above (rubash#2394).
    if let Some(file) =
        rubash::invocation::startup_env_file(executor, interactive, act_like_sh, posix)
    {
        let status = run_init_file(executor, &file);
        if executor.take_exit_jump_pending() {
            return Some(status);
        }
    }
    None
}

/// The login branch of run_startup_files (shell.c:1836-1880
/// run_login_profile_files): /etc/profile then the FIRST EXISTING of
/// ~/.bash_profile, ~/.bash_login, ~/.profile, honouring --noprofile. On
/// Windows the branch is deliberately empty — there is no real login
/// concept, so -l/--login is accepted and the pre-existing behavior is
/// kept (no sourcing, no regression; rubash#1158 changes only the
/// non-login interactive rc branch).
#[cfg(not(windows))]
fn login_profile_branch(
    home: &str,
    no_profile: bool,
    exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    if no_profile {
        Vec::new()
    } else {
        rubash::invocation::login_profile_files(home, exists)
    }
}

#[cfg(windows)]
fn login_profile_branch(
    _home: &str,
    _no_profile: bool,
    _exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    Vec::new()
}

/// GNU shell.c run_startup_files / maybe_execute_env_file: a
/// non-interactive shell sources $BASH_ENV; when that name is a
/// directory the read fails and bash reports `<file>: is a directory`
/// on stderr, then continues (execution is unaffected). The standalone
/// rubash binary silently ignored the failure (rubash#1146). Report
/// the directory case here, once per process (guarded by the caller's
/// run-once startup guard).
fn diagnose_bash_env_directory(executor: &mut Executor, interactive: bool) {
    // rubash#2129: `interactive` is the caller's OWN invocation shape,
    // not the inherited env carrier (see run_startup_files).
    if interactive {
        return;
    }
    let Some(bash_env) = executor
        .get_env("BASH_ENV")
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let path = executor.resolve_shell_path(&bash_env);
    if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
        // GNU shell.c maybe_execute_env_file reports startup-file
        // failures with the shell's $0 and the lowercase strerror text
        // (`<script>: /tmp: is a directory`, rubash#1246) — the capital
        // "Is a directory" belongs to the script-ARGUMENT open path,
        // which is a different diagnostic and keeps it.
        let shell_name = executor
            .get_env("__RUBASH_SCRIPT_NAME")
            .filter(|value| !value.is_empty())
            .unwrap_or("rubash");
        eprintln!("{shell_name}: {bash_env}: is a directory");
    }
}

fn run_stdin_script(executor: &mut Executor) -> i32 {
    // rubash#586: the driver lives in the library (script_driver) so every
    // entry — this binary's `-s`/`bash < file` route and the embedding
    // hosts' ShellInvocation -s route — runs the SAME on-demand reader
    // instead of a host-local slurp that pre-buffers the stream.
    rubash::script_driver::run_stdin_script(executor)
}

/// rubash#4296: run one deferred procsub body handed off by an
/// exiting parent shell (`--internal-procsub-body <carrier>
/// <body-file>`, dispatched in run_main). The parent wired this
/// process's fd 0 to the carrier file, so the body reads its
/// accumulated input from the real stdin exactly as a `-c` string
/// does, and its stdout/stderr are the inherited real stdio. The
/// body is GNU's forked reader, not a new session: the session-shape
/// carriers an interactive parent exports are scrubbed so the run
/// takes the plain command-string shape regardless of the
/// handing-off shell's session. Both scratch files belong to this
/// process — the parent deliberately never waits, so a body that
/// never finishes leaves them behind rather than blocking an exit.
fn run_internal_procsub_body(args: &[String]) -> i32 {
    let (Some(carrier), Some(body_file)) = (args.get(2), args.get(3)) else {
        return 2;
    };
    let source = fs::read_to_string(body_file).unwrap_or_default();
    let mut executor = Executor::new_process_exit();
    executor.set_env("__RUBASH_INTERACTIVE", "0");
    executor.set_env("__RUBASH_LOGIN_SHELL", "0");
    // The command-string machinery arms exec replacement for the
    // string's final unit when this process owns its image: the
    // body's last command would replace this process, and the
    // scratch cleanup below — and the body's own finish pass (its
    // EXIT trap, its own substitutions' sweep) — would never run.
    // A trailing `:` builtin takes the final slot instead, so the
    // body's last command runs as an ordinary command, exactly as
    // in the synchronous in-process delivery; a body `exit` still
    // ends this process itself. The string's exit status becomes
    // the no-op's, which no one observes — the parent never waits.
    let source = format!("{source}\n:");
    let code = run_command_string_with_init(&mut executor, &source, None);
    let _ = fs::remove_file(carrier);
    let _ = fs::remove_file(body_file);
    code
}

fn run_internal_pipeline_utility(name: &str, args: &[String]) -> ! {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut stdout = stdout.lock();
    match name {
        "yes" => {
            let line = if args.is_empty() {
                "y".to_string()
            } else {
                args.join(" ")
            };
            let chunk = format!("{line}\n").repeat(256);
            loop {
                if stdout.write_all(chunk.as_bytes()).is_err() || stdout.flush().is_err() {
                    std::process::exit(0);
                }
            }
        }
        "head" => {
            let count = internal_head_line_count(args).unwrap_or(10);
            let mut input = std::io::BufReader::new(stdin.lock());
            let mut line = Vec::new();
            for _ in 0..count {
                line.clear();
                match input.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if stdout.write_all(&line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = stdout.flush();
            std::process::exit(0);
        }
        "wc" => {
            let mut input = stdin.lock();
            let mut buffer = [0_u8; 8192];
            let mut lines = 0usize;
            loop {
                match input.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(size) => {
                        lines += buffer[..size].iter().filter(|byte| **byte == b'\n').count()
                    }
                    Err(_) => break,
                }
            }
            let _ = writeln!(stdout, "{lines}");
            std::process::exit(0);
        }
        _ => std::process::exit(127),
    }
}

fn internal_head_line_count(args: &[String]) -> Option<usize> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "-n" {
            return args.get(index + 1)?.parse().ok();
        }
        if let Some(value) = arg.strip_prefix("-n") {
            if !value.is_empty() {
                return value.parse().ok();
            }
        }
        if let Some(value) = arg.strip_prefix('-') {
            if !value.is_empty() && value.chars().all(|ch| ch.is_ascii_digit()) {
                return value.parse().ok();
            }
        }
        if let Some(value) = arg.strip_prefix("--lines=") {
            return value.parse().ok();
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod login_shell_tests {
    use super::*;

    /// GNU shell.c set_shell_name (via get_name_for_error / login shell
    /// conventions): an argv[0] whose basename starts with '-' marks a
    /// login shell, independent of -l/--login (rubash#487).
    fn login_marker_set(argv0: &str) -> bool {
        // set_env mirrors __RUBASH_* markers into the process env and
        // new_process_exit re-imports the process env, so a previous
        // helper call would leak into this one — reset the ambient
        // marker before each probe.
        std::env::remove_var("__RUBASH_LOGIN_SHELL");
        let mut executor = Executor::new_process_exit();
        apply_invocation_shell_mode(&mut executor, Some(argv0));
        executor.get_env("__RUBASH_LOGIN_SHELL").as_deref() == Some("1")
    }

    #[test]
    fn argv0_leading_dash_marks_login_shell() {
        assert!(login_marker_set("-rubash"));
        assert!(login_marker_set("-bash"));
        assert!(login_marker_set("-bash.exe"));
        // A full path whose basename carries the marker still counts.
        assert!(login_marker_set("/usr/bin/-bash"));
        assert!(login_marker_set("D:\\bin\\-bash.exe"));
        // A plain name never sets the marker.
        assert!(!login_marker_set("bash"));
        assert!(!login_marker_set("rubash.exe"));
        assert!(!login_marker_set("/usr/bin/bash"));
    }

    #[test]
    fn argv0_dash_basename_still_applies_name_modes() {
        // `-rbash` keeps the restricted-shell derivation after the login
        // marker is stripped (shell.c maybe_make_restricted).
        let mut executor = Executor::new_process_exit();
        apply_invocation_shell_mode(&mut executor, Some("-rbash"));
        assert_eq!(
            executor.get_env("__RUBASH_LOGIN_SHELL").as_deref(),
            Some("1")
        );
    }
}
