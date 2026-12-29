//! Rubash - A Rust implementation of GNU Bash
//!
//! Run with: cargo run

mod main_startup;
use main_startup::{
    apply_interactive_alias_default, run_command_string_with_init, run_internal_pipeline_utility,
    run_internal_procsub_body, run_no_script_with_init, run_script_file_with_init,
    run_stdin_script_with_init,
};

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
    // Must run while this is still the only thread.
    #[cfg(unix)]
    presize_descriptor_table();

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

/// Linux grows a descriptor table on the first use of a number past its
/// size, and when threads share the table the growth waits for an RCU
/// grace period (fs/file.c expand_fdtable, synchronize_rcu): measured at
/// 15-50 ms per process. The shell parks descriptors up to 255 (GNU
/// general.c move_to_high_fd; the cwd anchor here), so a launch from a
/// parent with a small table paid that wait. Touch slot 255 once, before
/// the second thread exists; growth is free then and the table never
/// shrinks. The duplicate is closed at once, so no descriptor changes.
/// A RLIMIT_NOFILE below 256 makes the fcntl fail, which is harmless.
#[cfg(unix)]
fn presize_descriptor_table() {
    for fd in 0..3 {
        // SAFETY: fcntl/close on plain descriptor numbers.
        let high = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 255) };
        if high >= 0 {
            unsafe { libc::close(high) };
            break;
        }
    }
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
            if !long.contains('=')
                && matches!(long_name, "init-file" | "rcfile")
                && index < args.len()
            {
                expanded_args.push(args[index].clone());
                index += 1;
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
                && index < args.len()
            {
                expanded_args.push(args[index].clone());
                index += 1;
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
    let interactive = executor.get_env("__RUBASH_INTERACTIVE") == Some("1");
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
    if executor.get_env("__RUBASH_SETOPT_monitor") != Some("1") {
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
    let posix = executor.get_env("__RUBASH_POSIX_MODE") == Some("1");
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
        executor.get_env("__RUBASH_LOGIN_SHELL") == Some("1")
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
        assert_eq!(executor.get_env("__RUBASH_LOGIN_SHELL"), Some("1"));
    }
}
