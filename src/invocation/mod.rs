use crate::executor::Executor;

mod apply;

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
