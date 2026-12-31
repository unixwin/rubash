use crate::executor::Executor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellInvocation {
    pub posix: bool,
    pub login: bool,
    pub no_profile: bool,
    pub no_rc: bool,
    /// --rcfile <file> / --init-file <file>: use this startup file instead of
    /// the default interactive startup file.
    pub rc_file: Option<String>,
    /// --noediting: do not use readline-style line editing in the REPL.
    pub no_editing: bool,
    /// -i: force an interactive shell even when stdin is not a terminal.
    pub interactive: bool,
    /// -D / --dump-strings / --dump-po-strings: print locale strings ($"...")
    /// and exit instead of executing.
    pub dump_strings: bool,
    /// --dump-po-strings selects GNU gettext PO output format.
    pub dump_po: bool,
    /// --pretty-print: parse input and print it back in normalized form.
    pub pretty_print: bool,
    /// --debug: GNU shell.c:255 sets the vestigial `debugging` variable.
    /// The native debugger owns this name since PLAN row 11
    /// (rubash#497; debugger design section 2): in the rubash
    /// binary, the script-operand form dispatches to the
    /// interactive frontend in main.rs's leading-option scan,
    /// before this parser runs. The forms that reach this parser
    /// (-c, -s, interactive) keep the recorded-flag behavior plus
    /// the extdebug arming main.rs applies for them — the
    /// debugger implies the gate internally on its own path and
    /// never flips the user's extdebug observably.
    pub debug: bool,
    /// --debugger: GNU parity (shell.c:257 sets debugging_mode). The flag
    /// itself never touches extdebug — startup runs the bashdb starter file
    /// (main.rs start_debugger) and clears the mode when it is missing
    /// (shell.c:1547-1566).
    pub debugger: bool,
    /// --dap: the native debugger's protocol frontend (1.5.0
    /// debugger design section 13; PLAN row 10) — the same debug
    /// session `--debug` will front, over DAP. This is an engine
    /// meta flag, not a GNU option: it is recorded here so a
    /// host can dispatch on it before running anything (the
    /// adapter owns its executor and the process stdio, so
    /// `apply` deliberately takes no DAP action). The rubash
    /// binary dispatches in main.rs's leading-option scan,
    /// before the GNU parser, so the GNU long-option contract is
    /// untouched.
    pub dap: bool,
    pub command: Option<String>,
    pub command_name: Option<String>,
    pub positional_params: Vec<String>,
    pub script: Option<String>,
    pub read_stdin: bool,
    /// `-o`/`+o` with no following option word (GNU shell.c:931-938): the
    /// argument-less form is the LIST request, not a usage error. `Some(false)`
    /// is the `-o` name/state table, `Some(true)` the `+o` recreate list; the
    /// listing is emitted by `apply_to_executor_before_startup` so every host
    /// that applies the invocation gets the same output. `None` means a normal
    /// `-o <name>` / `+o <name>` pair (recorded in `shell_flags`).
    pub list_shell_options: Option<bool>,
    /// `-O`/`+O` with no following option word (rubash#780): the sibling of
    /// `list_shell_options`, routed by GNU shell.c to the shopt table.
    /// `Some(false)` is the `-O` name/state table (the `shopt` bytes),
    /// `Some(true)` the `+O` `shopt -s|-u name` recreate list (the `shopt -p`
    /// bytes). `None` means a normal `-O <name>` / `+O <name>` pair.
    pub list_shopt_options: Option<bool>,
    pub restricted: bool,
    pub shell_flags: Vec<(String, bool)>,
    pub shopt_flags: Vec<(String, bool)>,
}

impl ShellInvocation {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        // GNU shell.c parse_shell_options walks the leading option words and
        // treats each `-`/`+` word as a cluster of single-letter flags. Most
        // letters are boolean flags, but `o` and `O` consume the NEXT argv
        // word as their value — never the rest of the cluster (shell.c:931-
        // 958; empirical GNU 5.3.0: `-eo pipefail` == `-e -o pipefail`,
        // while `-eopipefail` takes `-c` as the option name and fails).
        // Normalize each cluster into the token shapes the loop below
        // consumes: one `-<letter>` / `+<letter>` per flag, with `-o`/`-O`
        // immediately followed by the argv word they take. Long options
        // (`--rcfile`) and the first non-option word are copied verbatim.
        let mut expanded = Vec::with_capacity(args.len());
        let mut i = 0usize;
        while i < args.len() {
            let arg = args[i].as_str();
            if arg == "-" || arg == "--" {
                // End of options (shell.c:905-911): the rest is the operand.
                expanded.extend(args[i..].iter().cloned());
                break;
            }
            if let Some(name) = arg.strip_prefix("--") {
                // shell.c:839-892 parse_long_options: a long option whose
                // table entry carries a value (`--rcfile`/`--init-file`,
                // the Charp arm at shell.c:867-872) consumes the NEXT argv
                // word inside the long-option walk (`argv[++arg_index]`)
                // and the walk CONTINUES (arg_index++ at :891) — the value
                // word never ends the option run, so the short-option pass
                // behind it (shell.c:899's first-operand rule belongs to
                // parse_shell_options, which only ever sees the remaining
                // words) still parses words like `-ic`. `--rcfile=value`
                // is not GNU syntax (parse_long_options STREQs the whole
                // word), so only the separate-word form consumes a value.
                if crate::usage::LONG_OPTIONS_WITH_VALUE.contains(&name) {
                    expanded.push(arg.to_string());
                    if let Some(value) = args.get(i + 1) {
                        expanded.push(value.clone());
                        i += 2;
                    } else {
                        // Missing value: push the word alone; the loop
                        // below reports `option requires an argument`.
                        i += 1;
                    }
                    continue;
                }
                expanded.push(arg.to_string());
                i += 1;
                continue;
            }
            // A word that does not begin with `-`/`+` ends the option run
            // (shell.c:899): copy it and everything after it untouched.
            let Some(sign) = arg.chars().next().filter(|c| *c == '-' || *c == '+') else {
                expanded.extend(args[i..].iter().cloned());
                break;
            };
            let letters: Vec<char> = arg[1..].chars().collect();
            if letters.is_empty() {
                expanded.push(arg.to_string());
                i += 1;
                continue;
            }
            // A lone `-o`/`-O` takes the next argv word directly; a cluster
            // that includes `o`/`O` takes the following words in turn. Only
            // clusters made entirely of accepted letters are expanded — a
            // cluster with an unknown letter is left for the loop below to
            // report as GNU's invalid option.
            let lone_value_option = letters.len() == 1 && (letters[0] == 'o' || letters[0] == 'O');
            let known_cluster = letters.len() > 1
                && letters
                    .iter()
                    .all(|flag| crate::usage::is_short_option_letter(*flag));
            if lone_value_option || known_cluster {
                let mut next_value = i + 1;
                for &flag in &letters {
                    if flag == 'o' || flag == 'O' {
                        expanded.push(format!("{sign}{flag}"));
                        if let Some(value) = args.get(next_value) {
                            expanded.push(value.clone());
                            next_value += 1;
                        }
                    } else if flag == 'c' {
                        expanded.push("-c".to_string());
                    } else if flag == 's' {
                        expanded.push("-s".to_string());
                    } else if flag == 'l' {
                        expanded.push("-l".to_string());
                    } else if flag == 'i' {
                        expanded.push("-i".to_string());
                    } else if flag == 'D' {
                        expanded.push("-D".to_string());
                    } else {
                        expanded.push(format!("{sign}{flag}"));
                    }
                }
                i = next_value;
                continue;
            }
            expanded.push(arg.to_string());
            i += 1;
        }

        let mut out = Self {
            posix: false,
            login: false,
            no_profile: false,
            no_rc: false,
            rc_file: None,
            no_editing: false,
            interactive: false,
            dump_strings: false,
            dump_po: false,
            pretty_print: false,
            debug: false,
            debugger: false,
            dap: false,
            command: None,
            command_name: None,
            positional_params: Vec::new(),
            script: None,
            read_stdin: false,
            list_shell_options: None,
            list_shopt_options: None,
            restricted: false,
            shell_flags: Vec::new(),
            shopt_flags: Vec::new(),
        };
        let mut i = 0usize;
        while i < expanded.len() {
            let arg = expanded[i].as_str();
            match arg {
                "-c" => {
                    i += 1;
                    while let Some(next) = parse_post_c_option(&expanded, i, &mut out)? {
                        i = next;
                    }
                    let command = expanded
                        .get(i)
                        .ok_or_else(|| "-c: option requires an argument".to_string())?;
                    out.command = Some(command.clone());
                    if let Some(name) = expanded.get(i + 1) {
                        out.command_name = Some(name.clone());
                        out.positional_params = expanded[i + 2..].to_vec();
                    }
                    return Ok(out);
                }
                "-s" => {
                    // GNU shell.c:897-966 parse_shell_options: `-s` sets
                    // read_from_stdin and continues parsing subsequent options
                    // (including `-e`, `-o ...`, and the `--`/`-` end-of-options
                    // marker) instead of swallowing them as $1.. (niubash#1356).
                    out.read_stdin = true;
                    i += 1;
                }
                "-i" => {
                    out.interactive = true;
                    i += 1;
                }
                "-D" | "+D" => {
                    // GNU shell.c:960-964: case 'D' fires for either
                    // sign — `bash +D` dumps exactly like `-D`
                    // (oracle-probed on 5.3.20; the rubash binary's own
                    // loop has had both arms since rubash#1977, this
                    // shared parser only had the minus form, so a niu
                    // `+D` was swallowed and the script executed).
                    out.dump_strings = true;
                    i += 1;
                }
                "--posix" => {
                    out.posix = true;
                    i += 1;
                }
                "--login" | "-l" => {
                    out.login = true;
                    i += 1;
                }
                "--noprofile" => {
                    out.no_profile = true;
                    i += 1;
                }
                "--norc" => {
                    out.no_rc = true;
                    i += 1;
                }
                "--rcfile" | "--init-file" => {
                    let file = expanded
                        .get(i + 1)
                        .ok_or_else(|| format!("{arg}: option requires an argument"))?;
                    out.rc_file = Some(file.clone());
                    i += 2;
                }
                "--noediting" => {
                    out.no_editing = true;
                    i += 1;
                }
                "--dump-strings" => {
                    out.dump_strings = true;
                    i += 1;
                }
                "--dump-po-strings" => {
                    out.dump_strings = true;
                    out.dump_po = true;
                    i += 1;
                }
                "--pretty-print" => {
                    out.pretty_print = true;
                    i += 1;
                }
                "--debug" => {
                    out.debug = true;
                    i += 1;
                }
                "--debugger" => {
                    out.debugger = true;
                    i += 1;
                }
                "--dap" => {
                    out.dap = true;
                    i += 1;
                }
                "--restricted" => {
                    out.restricted = true;
                    i += 1;
                }
                "--verbose" => {
                    out.shell_flags.push(("verbose".to_string(), true));
                    i += 1;
                }
                "-o" | "+o" => {
                    match expanded.get(i + 1) {
                        Some(name) => {
                            out.shell_flags.push((name.clone(), arg == "-o"));
                            i += 2;
                        }
                        // GNU shell.c:933-938: `-o`/`+o` with no following
                        // argv word is the LIST form (list_minus_o_opts),
                        // not a usage error. Parsing continues; the table is
                        // emitted while options are applied (see
                        // apply_to_executor_before_startup).
                        None => {
                            out.list_shell_options = Some(arg == "+o");
                            i += 1;
                        }
                    }
                }
                "-O" | "+O" => {
                    match expanded.get(i + 1) {
                        Some(name) => {
                            out.shopt_flags.push((name.clone(), arg == "-O"));
                            i += 2;
                        }
                        // rubash#780: the `-o` sibling above — GNU shell.c
                        // routes an argument-less `-O`/`+O` to the shopt
                        // table (`-O` name/state, `+O` the recreate list)
                        // instead of a usage error. Parsing continues; the
                        // table is emitted while options are applied.
                        None => {
                            out.list_shopt_options = Some(arg == "+O");
                            i += 1;
                        }
                    }
                }
                "-" | "--" => {
                    // GNU shell.c:905-911: a lone `-' or `--' ends option
                    // parsing (next_arg returned). With `-s` already set, every
                    // remaining word is a positional parameter (niubash#1356);
                    // otherwise a following word is the script file and with
                    // none the shell reads standard input (shell.c:780-786).
                    i += 1;
                    if out.read_stdin {
                        out.positional_params = expanded[i..].to_vec();
                    } else {
                        match expanded.get(i) {
                            Some(script) => {
                                out.script = Some(script.clone());
                                out.positional_params = expanded[i + 1..].to_vec();
                            }
                            None => out.read_stdin = true,
                        }
                    }
                    return Ok(out);
                }
                option if option.starts_with('-') || option.starts_with('+') => {
                    let enabled = option.starts_with('-');
                    let flags = &option[1..];
                    if flags.is_empty() || flags.contains('o') {
                        return Err(format!("{option}: invalid option"));
                    }
                    for flag in flags.chars() {
                        match flag {
                            'i' => {
                                out.interactive = enabled;
                                continue;
                            }
                            'D' => {
                                out.dump_strings = enabled;
                                continue;
                            }
                            'r' => {
                                if out.restricted && !enabled {
                                    return Err(format!("{option}: invalid option"));
                                }
                                out.restricted = enabled;
                                continue;
                            }
                            _ => {}
                        }
                        let name = cli_flag_name(flag)
                            .ok_or_else(|| format!("{option}: invalid option"))?;
                        if name == "posix" {
                            out.posix = enabled;
                        }
                        out.shell_flags.push((name.to_string(), enabled));
                    }
                    i += 1;
                }
                script => {
                    if out.read_stdin {
                        out.positional_params = expanded[i..].to_vec();
                    } else {
                        out.script = Some(script.to_string());
                        out.positional_params = expanded[i + 1..].to_vec();
                    }
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// Apply invocation options when startup files have already run, or when
    /// the host does not run startup files. Hosts with startup files must use
    /// `apply_to_executor_before_startup`, run startup, then `finish_startup`.
    pub fn apply_to_executor(&self, executor: &mut Executor) -> Result<(), String> {
        self.apply_to_executor_before_startup(executor)?;
        self.finish_startup(executor);
        Ok(())
    }

    /// Apply options without activating invocation restrictions during startup.
    /// GNU shell.c:679-744 main saves -r across run_startup_files and activates
    /// it afterward through maybe_make_restricted (shell.c:1278).
    pub fn apply_to_executor_before_startup(&self, executor: &mut Executor) -> Result<(), String> {
        if self.interactive {
            executor.set_shopt_option("expand_aliases", true);
        }
        // shell.c:497-503: --login/-l flips LOGIN_SHELL so the `logout`
        // builtin and exit path see a login shell. GNU also reports the
        // login_shell shopt as on (frameworks probe `shopt -q
        // login_shell`); mark_login_shell keeps shopt and carrier together.
        if self.login {
            executor.mark_login_shell();
        }
        for (name, enabled) in &self.shell_flags {
            if !executor.is_shell_option(name) {
                return Err(format!("{name}: invalid shell option name"));
            }
            // posix flips (with the set_posix_mode walk and the
            // __RUBASH_POSIX_MODE sync) live in set::set_shell_option.
            executor.set_shell_option(name, *enabled);
        }
        if let Some(_recreate) = self.list_shell_options {
            // GNU shell.c:933-938: `-o`/`+o` with no operand printed the
            // set -o table during option parsing (options.c
            // print_all_shell_options) and parsing continued. The shell
            // flags parsed before the request are already applied above, so
            // the table renders their live state exactly as GNU's
            // left-to-right walk does; `+o` selects the recreate list.
            let _ = self.write_shell_options_listing(executor, &mut std::io::stdout());
        }
        for (name, enabled) in &self.shopt_flags {
            if !executor.set_shopt_option(name, *enabled) {
                return Err(format!("{name}: invalid shell option name"));
            }
            // rubash#3909: startup arming of extdebug sets
            // bash_argv_initialized before any positional binding
            // (shell.c:576 run_shopt_alist) — see
            // mark_bash_argv_initialized.
            if name.as_str() == "extdebug" && *enabled {
                executor.mark_bash_argv_initialized();
            }
        }
        if let Some(_recreate) = self.list_shopt_options {
            // rubash#780: the `-o` sibling. The `-O`/`+O` pairs parsed
            // before the argument-less request are applied just above, so
            // the table renders their live state exactly as GNU's
            // left-to-right walk does; `+O` selects the recreate list
            // (`shopt -s|-u name`).
            let _ = self.write_shopt_options_listing(executor, &mut std::io::stdout());
        }
        if self.interactive {
            // rubash#2948 face C: GNU runs initialize_job_control at
            // startup for interactive shells (shell.c:1969, before
            // run_startup_files), and jobs.c:4869 makes the monitor
            // letter its result. A library one-shot form (a host's
            // `-i -c` / `-i script` route) reaches no other
            // establishment site — the binary's apply_startup_job_
            // control is main.rs-only and the stdin reader never runs
            // — so the establishment belongs to the invocation
            // application itself: every host that applies an
            // interactive invocation gets it. It runs AFTER the flag
            // applications above on purpose: the funnel's decision
            // overrides the raw -m/+m transports exactly as
            // initialize_job_control overrides jobs_m_flag, and
            // because this face is the before-startup phase, a
            // startup file's `set ±m` still wins afterward.
            crate::script_driver::establish_interactive_job_control(executor);
        }
        // niu extension (GNU shell.c:255's `debugging` variable is
        // write-only in bash — nothing reads it — so the name carries no
        // observable GNU behavior to conflict with): --debug arms extdebug
        // from the first command, the DEBUG-trap substrate a script
        // debugger needs when it cannot edit the script. rubash#497's
        // native debugger builds on the same gate predicate and upgrades
        // this meaning in place.
        if self.debug {
            executor.set_shopt_option("extdebug", true);
            // rubash#3909: startup arming — see
            // mark_bash_argv_initialized.
            executor.mark_bash_argv_initialized();
        }
        if self.debugger {
            // GNU shell.c:257: --debugger sets debugging_mode only; the
            // bashdb starter file runs at startup (main.rs start_debugger)
            // and a missing starter clears the mode (shell.c:1547-1566).
            // The flag itself never touches extdebug.
            executor.set_env("__RUBASH_DEBUGGER_MODE", "1");
        }
        if self.posix {
            executor.set_shell_option("posix", true);
        }
        if let Some(script) = &self.script {
            // shell.c:717-726 temporarily exposes the file operand as
            // $0 to startup files. There is no script main frame yet.
            executor.set_env(
                "BASH_ARGV0",
                &crate::executor::substitution_metadata::entry_encode_value_text(script),
            );
        } else if let Some(name) = &self.command_name {
            // GNU shell.c:523-528: the operand after the -c command string
            // becomes dollar_vars[0]; BASH_ARGV0 mirrors it (variables.c).
            // Hosts like niu pre-seed BASH_ARGV0 with their own name, so the
            // explicit operand must overwrite it or `$0` keeps the host name.
            // rubash#3105: the operand is host-supplied RAW data seeding a
            // shell-visible variable — entry-encode it (the reader-name
            // carrier keeps the raw spelling).
            executor.set_env("__RUBASH_SCRIPT_NAME", name);
            executor.set_env(
                "BASH_ARGV0",
                &crate::executor::substitution_metadata::entry_encode_value_text(name),
            );
        } else if self.command.is_some() && executor.get_env("__RUBASH_SCRIPT_NAME").is_none() {
            // GNU error.c:88-120 get_name_for_error: a `-c` string's
            // BASH_SOURCE[0] is empty, so diagnostics report
            // dollar_vars[0] — the invocation name verbatim. Mirror
            // main.rs's twin site (rubash#2714, #3355): seed the
            // reader-name carrier from the BASH_ARGV0 the host
            // pre-seeded with its own name, NOT the literal "bash"
            // this used to plant (rubash#3255) — a host (niu-class)
            // driving `-c` under a renamed argv[0] otherwise gets its
            // diagnostics named "bash". A present-but-empty $0 stays
            // empty (get_name_for_error stops at dollar_vars[0]
            // itself), so it leaves the carrier unset; only the
            // no-carrier-at-all case (library host / argc==0) takes
            // PROGRAM. Internal respawns (coproc / async `&` children)
            // carry the parent's script name through init.rs — GNU's
            // forked subshell keeps $0, so do not clobber it here.
            // Owned copy: get_env borrows the executor, set_env needs
            // it mutably.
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
        if let Some(command) = &self.command {
            // GNU variables.c:638-639 binds the actual command before
            // shell.c:722 runs startup files. They may change or unset
            // this variable without changing the pending command.
            executor.set_env("__RUBASH_IS_C", "1");
            executor.set_env(
                "BASH_EXECUTION_STRING",
                &crate::executor::substitution_metadata::entry_encode_value_text(command),
            );
        }
        if self.read_stdin {
            // rubash#591: flags.c:294-306 which_set_flags shows `s` in `$-`
            // while GNU's read_from_stdin (shell.c:301) is set, and
            // shell.c:928 records the explicit -s at option-parse time. The
            // engine's own drivers arm the marker inside run_stdin_script /
            // run_interactive_stdin; a library host (niu) drives the stdin
            // script through its own reader after this shared invocation
            // surface, so the marker must be armed here too — an explicit
            // -s keeps the `s` in `$-` whatever driver serves the input.
            // Like the C global it never reaches child processes (the
            // `__RUBASH_` env filter).
            executor.set_env(crate::script_driver::READ_STDIN_MARKER, "1");
        }
        // rubash#2032: an internal respawn's birth seed carries the
        // fork-inherited positional window (Executor::new consumed
        // POSITIONAL_PARAMS_TRANSPORT); the respawn argv is just
        // `-c source`, so this invocation's empty parameter list must
        // not clear the seed. An invocation that DOES carry parameters
        // wins verbatim, as before.
        if !self.positional_params.is_empty() || executor.positional_params().is_empty() {
            // rubash#3105: `positional_params` carries host-supplied
            // RAW argv — entry-encode each value at this boundary.
            // The shared setter stays unencoded: its other callers
            // (the `set` builtin, function calls, source args) hand
            // it cooked shell words.
            executor.set_positional_params(
                self.positional_params
                    .iter()
                    .map(|value| {
                        crate::executor::substitution_metadata::entry_encode_value_text(value)
                    })
                    .collect(),
            );
            // rubash#3909: bind_args latch (shell.c:1504-1529) —
            // inside the guard on purpose: the #2032 respawn-seed
            // case (empty invocation params, non-empty executor
            // window) binds nothing here, so the inherited seed
            // window must not be latched.
            executor.latch_bash_argv_after_startup_bind();
        }
        Ok(())
    }

    /// Enter the script, if any, and activate restrictions after startup.
    pub fn finish_startup(&self, executor: &mut Executor) {
        if let Some(script) = &self.script {
            // shell.c:1613-1614 rebinds dollar_vars[0] on file entry
            // only. An unset BASH_ARGV0 has lost its dynamic getter, so
            // preserve any ordinary variable created in its place.
            executor.set_env("__RUBASH_SCRIPT_NAME", script);
            executor.remove_env("__RUBASH_ARGV0_AFTER_UNSET");
            if !executor
                .env_vars_table()
                .is_marked(crate::executor::UNSET_DYNAMIC_VARS, "BASH_ARGV0")
            {
                executor.set_env(
                    "BASH_ARGV0",
                    &crate::executor::substitution_metadata::entry_encode_value_text(script),
                );
            }
        }
        if self.restricted {
            executor.set_shell_option("restricted", true);
        }
    }

    /// GNU shell.c:933-938 (`list_minus_o_opts`): write the argument-less
    /// `-o`/`+o` listing. `-o` renders the `name\tstate` table, `+o` the
    /// `set +o name` / `set -o name` recreate list (options.c
    /// print_all_shell_options; the same bytes the engine's `set -o`
    /// builtin prints). A no-op when the invocation used `-o <name>`
    /// (`shell_flags`) rather than the list form, so hosts may call it
    /// unconditionally. Exposed as a writer method so the exact output is
    /// testable without capturing the process stdout.
    pub fn write_shell_options_listing<W: std::io::Write>(
        &self,
        executor: &Executor,
        out: &mut W,
    ) -> std::io::Result<()> {
        if let Some(recreate) = self.list_shell_options {
            executor.print_shell_options_listing(recreate, out)?;
        }
        Ok(())
    }

    /// rubash#780: the argument-less `-O`/`+O` listing (the `-o` sibling in
    /// `write_shell_options_listing`). `-O` renders the `name\tstate` shopt
    /// table, `+O` the `shopt -s|-u name` recreate list. A no-op when the
    /// invocation used `-O <name>` (`shopt_flags`) rather than the list form.
    pub fn write_shopt_options_listing<W: std::io::Write>(
        &self,
        executor: &Executor,
        out: &mut W,
    ) -> std::io::Result<()> {
        if let Some(recreate) = self.list_shopt_options {
            executor.print_shopt_options_listing(recreate, out)?;
        }
        Ok(())
    }
}

fn parse_post_c_option(
    args: &[String],
    index: usize,
    out: &mut ShellInvocation,
) -> Result<Option<usize>, String> {
    let Some(arg) = args.get(index).map(String::as_str) else {
        return Ok(None);
    };
    match arg {
        "--login" | "-l" => {
            out.login = true;
            Ok(Some(index + 1))
        }
        "-s" => {
            out.read_stdin = true;
            Ok(Some(index + 1))
        }
        "--posix" => {
            out.posix = true;
            Ok(Some(index + 1))
        }
        "--noprofile" => {
            out.no_profile = true;
            Ok(Some(index + 1))
        }
        "--norc" => {
            out.no_rc = true;
            Ok(Some(index + 1))
        }
        "--noediting" => {
            out.no_editing = true;
            Ok(Some(index + 1))
        }
        "--debug" => {
            out.debug = true;
            Ok(Some(index + 1))
        }
        "--dap" => {
            out.dap = true;
            Ok(Some(index + 1))
        }
        "--debugger" => {
            out.debugger = true;
            Ok(Some(index + 1))
        }
        "-o" | "+o" => {
            match args.get(index + 1) {
                Some(name) => {
                    out.shell_flags.push((name.clone(), arg == "-o"));
                    Ok(Some(index + 2))
                }
                // rubash#780 sibling: argument-less `-o`/`+o` is the list
                // request, exactly as in `ShellInvocation::parse`.
                None => {
                    out.list_shell_options = Some(arg == "+o");
                    Ok(Some(index + 1))
                }
            }
        }
        "-O" | "+O" => match args.get(index + 1) {
            Some(name) => {
                out.shopt_flags.push((name.clone(), arg == "-O"));
                Ok(Some(index + 2))
            }
            None => {
                out.list_shopt_options = Some(arg == "+O");
                Ok(Some(index + 1))
            }
        },
        option if option.starts_with('-') || option.starts_with('+') => {
            let enabled = option.starts_with('-');
            let flags = &option[1..];
            if flags.is_empty() || flags.contains('o') || flags.contains('O') {
                return Ok(None);
            }
            for flag in flags.chars() {
                match flag {
                    'i' => {
                        out.interactive = enabled;
                        continue;
                    }
                    'D' => {
                        out.dump_strings = enabled;
                        continue;
                    }
                    'r' => {
                        if out.restricted && !enabled {
                            return Err(format!("{option}: invalid option"));
                        }
                        out.restricted = enabled;
                        continue;
                    }
                    _ => {}
                }
                let name = match cli_flag_name(flag) {
                    Some(name) => name,
                    None => return Ok(None),
                };
                if name == "posix" {
                    out.posix = enabled;
                }
                out.shell_flags.push((name.to_string(), enabled));
            }
            Ok(Some(index + 1))
        }
        _ => Ok(None),
    }
}

fn cli_flag_name(flag: char) -> Option<&'static str> {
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

mod respawn_transport;
mod startup_files;

pub use respawn_transport::{
    decode_respawn_state_entries, encode_respawn_state_entries, materialize_command_file,
    RESPAWN_STATE_FILE_ENV_KEY,
};
pub use startup_files::{
    bash_env_file, env_file, login_profile_files, nonlogin_interactive_files, startup_env_file,
};

#[cfg(test)]
mod tests;
