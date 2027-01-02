use super::*;

impl Executor {
    /// Finalizes an env_vars map into a fresh shell's variable environment:
    /// managed variables, attribute marks, option replay, and id/host
    /// defaults. GNU reference: variables.c:511-526
    /// (initialize_shell_variables) plus shell.c:1974-1986
    /// (initialize_shell_options SHELLOPTS/BASHOPTS replay).
    ///
    /// Shared by `Executor::new` (real process start) and the in-process
    /// `${THIS_SH} ./x.sub` child path (executor/external_finish.rs
    /// execute_direct_shell_script), so in-process children get the same
    /// managed variables and attribute marks a spawned rubash.exe would.
    /// Callers must provide env_vars that already contains only the env a
    /// fresh shell inherits (exported names, BASH_FUNC_* payloads, and the
    /// required Windows host vars).
    pub(in crate::executor) fn initialize_fresh_shell_env_vars(
        env_vars: &mut crate::shell::var_table::VarTable,
        cwd: &std::path::Path,
        // rubash#2058: true for a validated internal respawn — a fork
        // is not a new shell, so SHLVL keeps the parent's value
        // instead of taking the startup increment.
        keep_shlvl: bool,
        // rubash#2212: ShellStartup::Process marks the standalone
        // shell's own birth. It imports export attributes wholesale (see
        // env_helpers::is_process_startup_export_candidate).
        // In-process children and embedded executors keep the
        // anti-leak heuristic: their "environment" is a parent
        // session's serialization or a shared host process env.
        startup: ShellStartup,
    ) -> String {
        let process_startup = matches!(startup, ShellStartup::Process { .. });
        // variables.c:1850 (initialize_dynamic_variables)
        // INIT_DYNAMIC_VAR("BASH_ARGV0", NULL, get_bash_argv0, ...)
        // rebinds the imported cell valueless — the imported
        // att_exported survives on the attributes — and get_bash_argv0
        // materializes dollar_vars[0] on each read. The env entry
        // therefore dies like GNU's NULL cell; the -x mark is
        // re-applied below when the name was imported (rubash#3534).
        // A validated respawn (keep_shlvl) keeps the transported cell:
        // GNU's fork copies the variable table, materialized values
        // included (execute_cmd.c execute_in_subshell).
        let bash_argv0_imported = !keep_shlvl && env_vars.remove("BASH_ARGV0").is_some();
        // BASH_EXECUTION_STRING is bound only while a -c string
        // executes (variables.c:638): an imported cell survives a
        // script-mode shell untouched, and the -c bind replaces it
        // through the ordinary bind path either way.
        // GNU variables.c:907 set_pwd: an imported $PWD that is
        // absolute and names the current directory (same_file with
        // ".") is ADOPTED as the shell's logical cwd,
        // the_current_working_directory, canonicalized by sh_canonpath
        // — and the $PWD variable keeps its imported spelling in
        // non-POSIX mode. Only a value naming ANOTHER directory (or no
        // directory) is replaced: WSL interop forwards the Windows
        // session's PWD (e.g. D:/repo/rubash) rather than the WSL
        // shell's actual CWD, and trusting THAT value desynchronized
        // cd/OLDPWD (`cd $OLDPWD` in assoc.tests landed in the wrong
        // directory). The unconditional overwrite also discarded a
        // VALID inherited logical PWD — a child shell born in a
        // symlinked directory reset its logical cwd to the physical
        // path (rubash#2799). G-02: the "real CWD" is the caller's
        // session cwd field, passed in (at process birth it is the
        // process cwd; for an in-process fresh shell it is the parent
        // session's cwd). The adopted-or-physical logical cwd is this
        // function's return value; the caller stores it in
        // ShellState::logical_cwd.
        //
        // rubash#3268 (e): an empty cwd is the unknown birth state
        // (the birth getcwd failed). GNU does not rebind PWD there:
        // set_pwd calls get_working_directory("shell-init"), which
        // fails WITHOUT binding the variable (variables.c:907), so an
        // imported PWD keeps its stale value and an absent one stays
        // unbound; no logical value is adopted either — the readers
        // gate on the empty field itself.
        // rubash#3347: a validated internal respawn (keep_shlvl) is
        // GNU's forked child — its tcwd is the spawner's logical cwd,
        // carried in the fork-context stamp (LOGICAL_CWD_TRANSPORT),
        // not re-derived from the exported $PWD. Adopt the transported
        // value verbatim once it still names this session's cwd (the
        // same_file judgment variables.c:907 set_pwd applies, in the
        // runtime form logical_value_names_cwd); any other value —
        // stale, foreign, or naming another directory — falls through
        // to the $PWD adoption below. A fresh shell (keep_shlvl false:
        // explicit `-c`, script file, top-level) is a fresh exec in
        // GNU too and keeps adopting from $PWD. The key itself is
        // stripped by the FORK_TRANSPORT_KEYS sweep in Executor::new,
        // so it never surfaces as a shell variable.
        let transported_logical_cwd = if keep_shlvl {
            env_vars
                .get(crate::executor::compound_exec::LOGICAL_CWD_TRANSPORT)
                .cloned()
                .filter(|value| {
                    !value.is_empty()
                        && crate::builtins::pwd::logical_value_names_cwd(value, cwd, env_vars)
                })
        } else {
            None
        };
        // rubash#3570: the `\`→`/` rewrite is a Windows path-form
        // normalization — on Unix a backslash is an ordinary filename byte
        // (general.h:264-270 ABSPATH), and GNU set_pwd (variables.c:907)
        // binds the get_working_directory spelling verbatim, so a physical
        // cwd named `dir\name` must NOT become the nonexistent `dir/name`.
        #[cfg(windows)]
        let physical_pwd = shell_pwd_display(&cwd.to_string_lossy().replace('\\', "/"));
        #[cfg(not(windows))]
        let physical_pwd = shell_pwd_display(cwd.to_string_lossy().as_ref());
        let startup_logical_cwd = if cwd.as_os_str().is_empty() {
            String::new()
        } else if let Some(logical) = transported_logical_cwd {
            logical
        } else {
            match crate::builtins::pwd::adopted_logical_pwd(env_vars, cwd) {
                Some(logical) => logical,
                None => {
                    env_vars.insert("PWD".to_string(), physical_pwd.clone());
                    physical_pwd
                }
            }
        };
        // Windows-only: suites write $TMPDIR/$HOME into generated scripts
        // unquoted (posix2.tests conftest2: `$TMPDIR/conftest2 "$@"`; exp.tests
        // `${x#$HOME}`), and an inherited Windows backslash path is escape
        // syntax to the shell reader (`D:\repo` corrupts to `D:repo`). Windows
        // filesystem APIs accept forward slashes, so normalize to the
        // shell-safe form. Unix never rewrites inherited values: `\` is a
        // legal filename byte there and GNU bash imports the environment
        // verbatim (variables.c initialize_shell_variables) — a HOME of
        // /home/a\b must survive as-is.
        #[cfg(windows)]
        for name in ["TMPDIR", "HOME"] {
            if let Some(value) = env_vars.get_mut(name) {
                if value.contains('\\') {
                    *value = value.replace('\\', "/");
                }
                // niubash#1363: HOME additionally takes the POSIX
                // display form $PWD is born with (shell_pwd_display:
                // `C:/...` -> `/c/...`). The MSYS runtime presents
                // HOME in that form in both birth cases -- derived
                // from the profile when absent (the USERPROFILE seed
                // in Executor::new lands here before this
                // finalization) and converted when inherited in
                // native drive spelling (Git Bash probe: HOME unset
                // and HOME=C:\Users\... both yield /c/Users/...).
                // Prefix consumers that fold $PWD against $HOME --
                // starship's directory module is the field report --
                // need the two spellings to agree. Native-child
                // materialization converts back at the spawn
                // boundary (shell_path_to_windows), so no consumer
                // depends on the drive spelling here. TMPDIR keeps
                // the slash-only normalization above: only its
                // injected default is form-managed, and that default
                // is already POSIX by construction.
                if name == "HOME" {
                    *value = shell_pwd_display(value);
                }
            }
        }
        // Whether SHELL/PATH arrived with the environment: the fabricated
        // fallbacks below are bound WITHOUT att_exported in GNU (a
        // passwd-derived SHELL and the set_if_not PATH default are plain
        // shell variables; `env -i` export -p lists neither), so any name
        // fabricated here must be unmarked again after
        // mark_initial_exported_vars sweeps the table (rubash#1325).
        let shell_inherited = env_vars.contains_key("SHELL");
        env_vars
            .entry("SHELL".to_string())
            .or_insert_with(login_shell_value);
        // GNU variables.c:550 initialize_shell_variables:
        // set_if_not("PATH", DEFAULT_PATH_VALUE) with config-top.h:60-61
        // DEFAULT_PATH_VALUE "/usr/local/bin:/usr/local/sbin:/usr/bin:
        // /usr/sbin:/bin:/sbin:." — a shell started with no PATH in its
        // environment (env -i) still resolves the standard utilities; a
        // PATH that is present but empty is imported verbatim (rubash#1129).
        #[cfg(unix)]
        let path_inherited = env_vars.contains_key("PATH");
        #[cfg(unix)]
        env_vars.entry("PATH".to_string()).or_insert_with(|| {
            "/usr/local/bin:/usr/local/sbin:/usr/bin:/usr/sbin:/bin:/sbin:.".to_string()
        });
        // Whether THIS_SH arrived with the environment: like the
        // SHELL/PATH fallbacks above, a value fabricated here is a
        // shell-internal convenience (the shell-under-test pointer for
        // ${THIS_SH} recursion), not a GNU shell variable — GNU has no
        // THIS_SH at all — so a fabricated one must NOT carry the export
        // mark into child environments (rubash#1806). An inherited
        // THIS_SH keeps its imported mark, as any imported variable does.
        let this_sh_inherited = env_vars.contains_key("THIS_SH");
        // GNU test scripts use ${THIS_SH} to invoke the shell under test
        // (e.g. `${THIS_SH} -c '...'`). Rubash is always the shell under
        // test, so the auto-detected executable path must OVERRIDE any
        // inherited value: the winuxsh wrapper exports THIS_SH pointing at
        // its own shim in the Windows environment, and WSL interop feeds
        // that Windows value to every rubash.exe spawned from the test
        // harness - keeping it would silently run test children under the
        // old shim instead of rubash (found via func.tests: func5 children
        // executed niu.exe semantics and truncated the family output).
        // Exception: a suite that copies THIS_SH to an `sh`-named file
        // (`cp ${THIS_SH} $TMPDIR/sh`; posixexp.tests) relies on the argv[0]
        // basename to select posix mode for child invocations. Keeping the
        // inherited name preserves that signal — the copy is still the
        // rubash binary, and a nonexistent target keeps the auto-detected
        // path so a stale winuxsh export cannot hijack children. The same
        // applies to a `bash`-named wrapper a harness installs so test
        // scripts see the GNU-conventional shell name in ${THIS_SH##*/}
        // (type.tests expects `bash`, not the product binary name).
        let inherited_sh = env_vars.get("THIS_SH").is_some_and(|value| {
            let basename = value.rsplit(['/', '\\']).next().unwrap_or(value.as_str());
            let stem = basename.strip_suffix(".exe").unwrap_or(basename);
            (stem.eq_ignore_ascii_case("sh") || stem.eq_ignore_ascii_case("bash"))
                && crate::executor::path::shell_path_to_windows(value, env_vars).is_file()
        });
        if !inherited_sh {
            env_vars.insert(
                "THIS_SH".to_string(),
                std::env::current_exe()
                    .map(|path| path.to_string_lossy().replace('\\', "/").to_string())
                    .unwrap_or_else(|_| "rubash".to_string()),
            );
        }
        // GNU variables.c:952-963 initialize_shell_variables: an imported
        // OLDPWD is kept only when it names a directory
        // (OLDPWD_CHECK_DIRECTORY, config-top.h:183); otherwise Bash binds a
        // dummy invisible variable, which is why `cd -` then reports
        // "OLDPWD not set". The directory check runs in the shell path
        // namespace, so a WSL-style /mnt/d/... value counts when its
        // Windows translation exists.
        let keep_oldpwd = env_vars.get("OLDPWD").is_some_and(|value| {
            !value.is_empty()
                && crate::executor::path::shell_path_to_windows(value, env_vars).is_dir()
        });
        if !keep_oldpwd {
            env_vars.remove("OLDPWD");
            // Word expansion falls back to the live process environment
            // when a name is absent from env_vars, so clear it there too or
            // `$OLDPWD` would still expand to the rejected value.
            remove_session_env("OLDPWD");
        }
        // rubash#2058: see the keep_shlvl parameter.
        if !keep_shlvl {
            initialize_shell_level(env_vars);
            mark_initial_exported_vars(env_vars, process_startup);
            mark_env_name(env_vars, EXPORTED_VARS, "OLDPWD");
            // Undo the export mark for the SHELL/PATH fallbacks
            // fabricated above (see the note at the SHELL bind): GNU
            // binds both without att_exported, so `env -i` shells must
            // not export them (rubash#1325). Inherited values keep
            // their imported mark.
            if !shell_inherited {
                unmark_env_name(env_vars, EXPORTED_VARS, "SHELL");
            }
            #[cfg(unix)]
            if !path_inherited {
                unmark_env_name(env_vars, EXPORTED_VARS, "PATH");
            }
            if !this_sh_inherited {
                unmark_env_name(env_vars, EXPORTED_VARS, "THIS_SH");
            }
            // rubash#3534 — GNU initialize_dynamic_variables
            // (variables.c:1844-1878): each scalar INIT_DYNAMIC_VAR
            // rebinds its name to a NULL cell with the getter
            // installed — the imported VALUE dies at the rebind while
            // the imported att_exported survives on the attributes.
            // A kept env entry would let the stale value shadow reads
            // GNU answers from the getter (imported RANDOM=1 must not
            // fix the stream) and would emit the stale value into
            // child environments where GNU emits nothing until the
            // cell materializes. The export mark applied above stands.
            for name in [
                "RANDOM",
                "SRANDOM",
                "LINENO",
                "BASHPID",
                "BASH_COMMAND",
                "BASH_SUBSHELL",
                "EPOCHSECONDS",
                "EPOCHREALTIME",
                "BASH_MONOSECONDS",
                "HISTCMD",
            ] {
                env_vars.remove(name);
            }
            // init_seconds_var (variables.c:1350-1361) is the one
            // exception: the imported value is rebound into the cell
            // AND seeds the offset (seconds_value_assigned =
            // valid_number(value)), so $SECONDS starts counting from
            // the imported base — keep the cell and record the offset
            // under its own key. The offset stays OUT of
            // __RUBASH_SHELL_START_EPOCH: shell.c:470 sets
            // shell_start_time at startup and printf %T -2 reads it
            // directly (printf.def:626-627), so folding the offset
            // into the epoch shifted %T -2 by -offset (rubash#4059).
            // Every SECONDS reader computes now - epoch + offset, so
            // the pair (true epoch, imported offset) reproduces the
            // imported base exactly, and the assignment arms (which
            // read the same epoch when they install the offset key
            // themselves) stay self-consistent. A raw
            // __RUBASH_SECONDS_OFFSET riding a fresh shell's birth
            // environment without SECONDS is foreign state, not an
            // import, and is dropped; continuity across the respawn
            // boundary rides the keep_shlvl transport, which skips
            // this whole block.
            if let Some(imported) = env_vars.get("SECONDS").cloned() {
                let offset = imported.trim().parse::<i64>().unwrap_or(0);
                env_vars.insert(SECONDS_OFFSET.to_string(), offset.to_string());
            } else {
                env_vars.remove(SECONDS_OFFSET);
            }
            // A foreign __RUBASH_SHELL_START_EPOCH in the birth
            // environment is likewise not an import: a fresh start
            // derives the epoch at the insert site below, and the key
            // is only ever read from the environment across the
            // validated keep_shlvl respawn transport.
            env_vars.remove(SHELL_START_EPOCH);
        }
        // keep_shlvl (a validated respawn) skips the whole export-set
        // recompute: GNU's forked child copies the variable table
        // verbatim (execute_cmd.c execute_in_subshell / make_child;
        // subst.c process_substitute), so the exported set is exactly
        // the parent's — already imported into the structured attrs
        // from the transported __RUBASH_EXPORTED_VARS list.
        // mark_initial_exported_vars would promote every serialized
        // env entry — including the parent's UNEXPORTED variables, which
        // ride the respawn env as the fork channel — to att_exported,
        // after which compose_child_environment emitted them into real
        // exec'd children as a snowballing leak (rubash#3049).
        // GNU variables.c initialize_shell_variables only imports TMPDIR from
        // the environment — it never invents a value (WSL probe: `env -i
        // bash -c 'echo ${TMPDIR-UNSET}'` prints UNSET), and a value it never
        // had is never exported either. The injection below is the Windows
        // fixture: suites write unquoted `$TMPDIR/...` paths and /tmp
        // resolution needs a backing directory, so keep the SHELL variable —
        // but it MUST be inserted after mark_initial_exported_vars so the
        // injected default never enters the exported set (unixwin/niubash#162):
        // an exported POSIX-form `/c/...` TMPDIR reaches every foreign child
        // (Bun-compiled opencode resolves TMPDIR ahead of TEMP/TMP, treats the
        // slash-drive value as a drive-relative path, and its bunfs `B:`
        // virtual-drive extraction fails -> dlopen falls back to
        // `B:/~BUN/root/...` -> ERROR_MOD_NOT_FOUND 126). An inherited TMPDIR
        // still is: the or_insert no-ops and the import-time export marking
        // stands.
        // The /var/tmp backing directory is NOT created here: GNU touches
        // $TMPDIR only when a scratch file is actually needed (rubash#328 —
        // an eager `var/tmp` subtree below every TMPDIR, including the
        // caller's cwd, was visible to `ls`/globs of untouched directories;
        // the mapping in path.rs now materializes it lazily on first
        // /var/tmp use).
        #[cfg(windows)]
        {
            env_vars.entry("TMPDIR".to_string()).or_insert_with(|| {
                // rubash#331: the injected TMPDIR default is a value WE
                // produce, so it renders in POSIX form (/d/...) like $PWD
                // — the doc's FFmpeg-TMPDIR corollary and the form clash
                // with $PWD both die here. path.rs resolves /d/ paths for
                // /tmp mapping, so the internal consumers are unaffected.
                shell_pwd_display(&safe_temp_dir_string().replace('\\', "/"))
            });
        }
        // variables.c:587 initialize_shell_variables discards imported IFS
        // on startup (#1334). A validated respawn models a fork, e.g.
        // execute_cmd.c:2704 execute_pipeline, and inherits even empty or
        // unset IFS from the shell variable table.
        if !keep_shlvl {
            env_vars.insert("IFS".to_string(), " \t\n".to_string());
        }
        // GNU variables.c initialize_shell_variables binds these defaults
        // for every fresh shell: OPTERR=1 unconditionally
        // (variables.c:612-613 bind_variable, getopts diagnostic default —
        // an imported value dies but the imported export mark survives,
        // rubash#3534), PS4="+ " unconditionally for euid==0 and only
        // when absent otherwise (variables.c:575-579, xtrace prefix),
        // and the compiled-in BASH_LOADABLES_PATH search list
        // (rubash#1075, rubash#1076). They are ordinary (non-exported)
        // variables, so introspection (`${OPTERR-unset}`, `declare -p
        // PS4`) sees them exactly like GNU.
        env_vars.insert("OPTERR".to_string(), "1".to_string());
        if real_euid() == 0 {
            env_vars.insert("PS4".to_string(), "+ ".to_string());
        } else {
            env_vars
                .entry("PS4".to_string())
                .or_insert_with(|| "+ ".to_string());
        }
        env_vars
            .entry("BASH_LOADABLES_PATH".to_string())
            .or_insert_with(|| {
                "/usr/local/lib/bash:/usr/lib/bash:/opt/local/lib/bash:/usr/pkg/lib/bash:/opt/pkg/lib/bash:."
                    .to_string()
            });
        // GNU shell.c/variables.c: at startup $_ falls back to the
        // absolute pathname of the shell itself when the environment did
        // not carry one (the invoking parent normally supplies it, and
        // env -i script runs showed the binary path) — rubash#1076.
        env_vars
            .entry("_".to_string())
            .or_insert_with(bash_path_value);
        // GNU bashline.c initializes COMP_WORDBREAKS at startup from
        // rl_basic_word_break_characters, so the variable is always set
        // (declare -p COMP_WORDBREAKS succeeds in a fresh shell) even
        // non-interactively (rubash#1086). variables.c:1878 binds the
        // INIT_DYNAMIC_VAR cell NULL unconditionally — an imported
        // value dies while its export mark survives (rubash#3534) —
        // and get_comp_wordbreaks materializes the compiled-in
        // default on first read, so store the default directly.
        env_vars.insert(
            "COMP_WORDBREAKS".to_string(),
            " \t\n\"'@><=;|&(:".to_string(),
        );
        // GNU binds COMP_WORDBREAKS with att_invisible: the variable
        // exists (`declare -p COMP_WORDBREAKS` succeeds) but print_var_list
        // (the `set` listing) skips invisible variables (rubash#1325).
        mark_env_name(env_vars, INVISIBLE_VARS, "COMP_WORDBREAKS");
        // BASH_ARGV0 carries att_invisible in GNU too (variables.c
        // table registration): the same two listing rules apply — the
        // `set` form skips it, and declaration listings render the
        // bare name (show_var_attributes) while a NAMED lookup still
        // prints its value (rubash#2973).
        mark_env_name(env_vars, INVISIBLE_VARS, "BASH_ARGV0");
        // GNU shell.c: a shell whose environment carries no TERM binds
        // TERM="dumb" (plain, unexported) instead of leaving it unset
        // (rubash#1325).
        env_vars
            .entry("TERM".to_string())
            .or_insert_with(|| "dumb".to_string());
        // GNU shell.c:470: shell_start_time is this shell's own
        // start on a fresh start; a validated respawn (keep_shlvl) is
        // a fork, whose shell_start_time is the parent's — the
        // transported value stands (or_insert). Fresh starts removed
        // any foreign copy above, so or_insert cannot adopt one
        // (rubash#4059).
        env_vars
            .entry(SHELL_START_EPOCH.to_string())
            .or_insert_with(|| current_epoch_seconds().to_string());
        // GNU shell.c:1974-1986 (shell_initialize -> initialize_shell_options
        // set.def:607-630 via parse_shellopts set.def:600-604, and
        // initialize_bashopts shopt.def): when allowed, the shell applies the
        // inherited $SHELLOPTS / $BASHOPTS ADDITIVELY - every colon-separated
        // name is turned on, while options absent from the value keep their
        // defaults. The rebuilds below overwrite the imported values, so the
        // inherited names must be applied first (invocation1.sub/2.sub child
        // inheritance).
        // The option imports below must consume the values the shell was
        // BORN with (GNU shell.c:1974-1986 applies the imported strings,
        // then rebuilds them). Snapshot both before any mutation:
        // set_shell_option / the compat sync REBUILD BASHOPTS (and
        // SHELLOPTS) into env_vars as a side effect, and reading the
        // rebuilt BASHOPTS back as if it were imported re-applies the
        // compatNN flags through the toggling path, whose
        // set_compatibility_level side effect rebinds an inherited
        // verbatim BASH_COMPAT="4.3" to "43" (audit B4-F09; GNU keeps
        // "4.3" — the rebind fires only for a genuinely imported
        // BASHOPTS carrying compatNN, shopt.def parse_bashopts).
        // GNU shell.c:1955-1982 shell_initialize suppresses both parses on
        // restricted entry. Keep the bindings and their export attributes:
        // set.def:608 and shopt.def:896 still rebuild both readonly lists.
        let (imported_shellopts, imported_bashopts) = match startup {
            ShellStartup::Process { restricted: true } => (None, None),
            _ => (
                env_vars.get("SHELLOPTS").cloned(),
                env_vars.get("BASHOPTS").cloned(),
            ),
        };
        // GNU variables.c:5820 + 6257 (sv_strict_posix in the special-var
        // table, run by initialize_shell_variables): an IMPORTED
        // POSIXLY_CORRECT — present with ANY value, even empty — turns
        // posix mode on at startup (rubash#1054). This must run before
        // the SHELLOPTS/BASHOPTS snapshots below so both list posix and
        // the posix_vars walk results.
        if env_vars.contains_key("POSIXLY_CORRECT") {
            crate::builtins::set::set_shell_option(env_vars, "posix", true);
        }
        //
        // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: an inherited
        // BASH_COMPAT already synced the compatNN flags at import time, but
        // VarTable imports the process environment verbatim — derive the
        // flags here instead (before the BASHOPTS loop, which may itself
        // carry compatNN names additively like initialize_bashopts'
        // parse_bashopts). The range diagnostic is a BIND-time report:
        // GNU emits it when initialize_shell_variables binds the imported
        // value, i.e. at a real process birth — so it is printed only on
        // the process_startup path; re-entered constructors (in-process
        // children whose parent session already reported the same value
        // at bind time) stay silent. The level/flags are still exact.
        if let Err(diagnostic) =
            crate::builtins::shopt::sync_compat_flags_from_bash_compat(env_vars)
        {
            if process_startup {
                let shell_name = std::env::args()
                    .next()
                    .filter(|arg| !arg.is_empty())
                    .unwrap_or_else(|| "bash".to_string());
                eprintln!("{shell_name}: {diagnostic}");
            }
        }
        if let Some(value) = imported_shellopts {
            for name in value.split(':').filter(|name| !name.is_empty()) {
                if crate::builtins::set::is_shell_option(name) {
                    crate::builtins::set::set_shell_option(env_vars, name, true);
                } else {
                    // GNU shell.c initialize_shell_options -> set.def
                    // parse_shellopts: an unknown inherited name is
                    // reported once at startup (`<shell>: line 0: <name>:
                    // invalid option name`) and startup continues
                    // (rubash#1246). The value is rebuilt sanitized below,
                    // so re-entered constructors (subshells) never repeat
                    // the report.
                    let shell_name = std::env::args()
                        .next()
                        .filter(|arg| !arg.is_empty())
                        .unwrap_or_else(|| "bash".to_string());
                    eprintln!("{shell_name}: line 0: {name}: invalid option name");
                }
            }
        }
        if let Some(value) = imported_bashopts {
            for name in value.split(':').filter(|name| !name.is_empty()) {
                if crate::builtins::shopt::is_supported_option(name) {
                    let _ = crate::builtins::shopt::set_option(env_vars, name, true);
                }
            }
        }
        let shelopts = crate::builtins::set::shellopts_value(env_vars);
        env_vars.insert("SHELLOPTS".to_string(), shelopts);
        mark_env_name(env_vars, READONLY_VARS, "SHELLOPTS");
        let bashopts = crate::builtins::shopt::bashopts_value(env_vars);
        env_vars.insert("BASHOPTS".to_string(), bashopts);
        mark_env_name(env_vars, READONLY_VARS, "BASHOPTS");
        // GNU variables.c:6291-6303 set_pipestatus_array does nothing
        // to a non-array cell — an imported scalar PIPESTATUS keeps
        // its value and its scalar shape (rubash#3534); only an absent
        // cell gets the array mark.
        if !env_vars.contains_key("PIPESTATUS") {
            mark_env_name(env_vars, ARRAY_VARS, "PIPESTATUS");
        }
        // variables.c:609-611: OPTIND is bound unconditionally to "1"
        // with att_integer — the imported value dies while the
        // imported att_exported survives (rubash#3534).
        env_vars.insert("OPTIND".to_string(), "1".to_string());
        // GNU variables.c creates OPTIND with att_integer (it prints as
        // `declare -i OPTIND="1"`), which is also why a getopts name bind
        // into OPTIND arith-evaluates (rubash#1270).
        mark_env_name(env_vars, INTEGER_VARS, "OPTIND");
        // OPTARG is bound by getopts at runtime only (builtins/
        // getopts.def) — an imported cell keeps its value and mark
        // (rubash#3534); nothing is bound here.
        env_vars.remove("__RUBASH_GETOPTS_OFFSET");
        // rubash#2586: the readonly-OPTIND shadow counter is the OFFSET
        // key's pair (temporary_assignments.rs drops both together on an
        // OPTIND bind). GNU's getopts scan state is the shell-internal
        // sh_optind (builtins/getopts.def), reset for a new shell — an
        // ambient shadow surviving fresh construction made getopts
        // resume a foreign parent's counter and replay consumed args.
        env_vars.remove("__RUBASH_GETOPTS_OPTIND");
        // variables.c:618-634 (initialize_shell_variables): BASH and
        // BASH_VERSION are bound unconditionally — the imported value
        // dies while the imported att_exported survives (rubash#3534).
        env_vars.insert("BASH_VERSION".to_string(), bash_version_value());
        env_vars.insert("BASH".to_string(), bash_path_value());
        // variables.c:1010-1033 make_vers_array: BASH_VERSINFO is
        // unbound and rebuilt as a readonly array — one of the two
        // managed names that also lose the imported att_exported
        // (PPID is the other, set_ppid).
        env_vars.remove("BASH_VERSINFO");
        store_indexed_array(env_vars, "BASH_VERSINFO", bash_versinfo_values());
        mark_env_name(env_vars, READONLY_VARS, "BASH_VERSINFO");
        unmark_env_name(env_vars, EXPORTED_VARS, "BASH_VERSINFO");
        // The cell-level half of that same adjudication is above (the
        // guarded defaults); this is its dynamic-face half. Keeping
        // the imported cell is not enough while the name still
        // resolves through the live dynamic machinery: declaration
        // views render the stack/owner-table state instead of the
        // cell, the stack read arms answer from the views, and
        // DIRSTACK materializes from the live stack — the imported
        // scalar was shadowed or overwritten on every face. Sever
        // the dynamic link for an imported name with the tree's
        // existing severance record, UNSET_DYNAMIC_VARS — the same
        // mark `unset` leaves behind (variables.c:3839: the name
        // loses its special meaning for the shell's lifetime). Every
        // dynamic face consults it: declaration views return None,
        // DIRSTACK defers via dirstack_shadowed, the
        // BASH_ALIASES/BASH_CMDS owner-table views fall through to
        // the plain binding. The ARRAY/ASSOC marks come off so the
        // surviving cell renders and reads as the scalar it is.
        // Fresh shells only: a validated respawn (keep_shlvl) is a
        // fork — its dynamic arrays are live state, not imports.
        if !keep_shlvl {
            for name in [
                "BASH_ALIASES",
                "BASH_ARGC",
                "BASH_ARGV",
                "BASH_CMDS",
                "BASH_LINENO",
                "BASH_SOURCE",
                "DIRSTACK",
                "FUNCNAME",
                // GROUPS has no stored seed below (its dynamic face is
                // the live group set), but an imported GROUPS cell is
                // the same GNU shape: init_dynamic_array_var returns
                // it unchanged, so the sever mark alone stands the
                // dynamic face down for it (rubash#4060).
                "GROUPS",
            ] {
                if env_vars.contains_key(name) {
                    mark_env_name(env_vars, UNSET_DYNAMIC_VARS, name);
                    unmark_env_name(env_vars, ARRAY_VARS, name);
                    unmark_env_name(env_vars, ASSOC_VARS, name);
                }
            }
        }
        // variables.c:1255-1277 init_dynamic_array_var /
        // init_dynamic_assoc_var and variables.c:1831 init_funcname_var
        // return an EXISTING variable unchanged — an imported scalar
        // cell for BASH_ARGC/BASH_ARGV/BASH_LINENO/BASH_SOURCE/
        // BASH_CMDS/BASH_ALIASES/DIRSTACK/FUNCNAME keeps its value,
        // its scalar shape, and the imported att_exported; the dynamic
        // array/assoc object is never installed (rubash#3534). Only
        // absent names get the fresh cells below.
        if !env_vars.contains_key("BASH_ARGC") {
            store_indexed_array(env_vars, "BASH_ARGC", Vec::new());
        }
        if !env_vars.contains_key("BASH_ARGV") {
            store_indexed_array(env_vars, "BASH_ARGV", Vec::new());
        }
        if !env_vars.contains_key("BASH_LINENO") {
            store_indexed_array(env_vars, "BASH_LINENO", vec!["0".to_string()]);
        }
        if !env_vars.contains_key("BASH_SOURCE") {
            store_indexed_array(env_vars, "BASH_SOURCE", Vec::new());
        }
        if !env_vars.contains_key("BASH_CMDS") {
            env_vars.insert("BASH_CMDS".to_string(), "()".to_string());
            mark_env_name(env_vars, ASSOC_VARS, "BASH_CMDS");
        }
        if !env_vars.contains_key("BASH_ALIASES") {
            env_vars.insert("BASH_ALIASES".to_string(), "()".to_string());
            mark_env_name(env_vars, ASSOC_VARS, "BASH_ALIASES");
        }
        // The stored DIRSTACK cell starts as an empty indexed array, not
        // scalar-empty: a bare `declare -a` listing prints the last
        // materialized cell (variables.c get_dirstack runs on named access
        // only), and GNU shows `declare -a DIRSTACK=()` there.
        if !env_vars.contains_key("DIRSTACK") {
            store_indexed_array(env_vars, "DIRSTACK", Vec::new());
        }
        if !env_vars.contains_key("FUNCNAME") {
            env_vars.insert("FUNCNAME".to_string(), String::new());
            mark_env_name(env_vars, ARRAY_VARS, "FUNCNAME");
        }
        env_vars
            .entry("HOSTTYPE".to_string())
            .or_insert_with(hosttype_value);
        env_vars
            .entry("HOSTNAME".to_string())
            .or_insert_with(hostname_value);
        env_vars
            .entry("OSTYPE".to_string())
            .or_insert_with(ostype_value);
        env_vars
            .entry("MACHTYPE".to_string())
            .or_insert_with(machtype_value);
        // variables.c:984-1008 uidset binds UID/EUID only when the
        // name is ABSENT — an imported cell keeps its scalar value and
        // the imported att_exported, and never gains readonly/integer
        // (rubash#3534). The fresh binds get V_INTEGER|V_READONLY
        // (`declare -p UID` reports -ir, rubash#1326).
        if !env_vars.contains_key("UID") {
            env_vars.insert("UID".to_string(), uid_value());
            mark_env_name(env_vars, READONLY_VARS, "UID");
            mark_env_name(env_vars, INTEGER_VARS, "UID");
        }
        if !env_vars.contains_key("EUID") {
            env_vars.insert("EUID".to_string(), euid_value());
            mark_env_name(env_vars, READONLY_VARS, "EUID");
            mark_env_name(env_vars, INTEGER_VARS, "EUID");
        }
        // variables.c:970-982 set_ppid: PPID is the ONE managed name
        // that always loses its imported att_exported (VUNSETATTR
        // before the forced readonly-integer rebind).
        env_vars.insert("PPID".to_string(), ppid_startup_value(env_vars));
        mark_env_name(env_vars, READONLY_VARS, "PPID");
        mark_env_name(env_vars, INTEGER_VARS, "PPID");
        unmark_env_name(env_vars, EXPORTED_VARS, "PPID");
        if bash_argv0_imported {
            mark_env_name(env_vars, EXPORTED_VARS, "BASH_ARGV0");
        }
        startup_logical_cwd
    }
}
