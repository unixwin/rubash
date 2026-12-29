use super::*;

impl Executor {
    pub(in crate::executor) fn noexec_enabled(&self) -> bool {
        const NOEXEC: u64 = crate::builtins::set::shell_option_mask(&["noexec"]);
        self.shell_state.env_vars.any_shell_option(NOEXEC)
    }

    pub(in crate::executor) fn errexit_enabled(&self) -> bool {
        // GNU flags.c:56 keeps ONE flag variable per option (`errexit_flag`,
        // flags.c:171) that change_flag (flags.c:226) writes and every
        // reader reads. The historical `__RUBASH_ERREXIT` live marker was a
        // redundant second encoding written only by the short `-e` form —
        // a long-form `set +o errexit` left it behind and resurrected the
        // flag through the old `marker || attr` read. The option-table
        // entry is the single source (same for xtrace below).
        const ERREXIT: u64 = crate::builtins::set::shell_option_mask(&["errexit"]);
        self.shell_state.env_vars.any_shell_option(ERREXIT)
    }

    pub(in crate::executor) fn errexit_is_active(&self) -> bool {
        self.suppress_errexit == 0
    }

    pub(crate) fn with_errexit_suppressed<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, ExecuteError>,
    ) -> Result<T, ExecuteError> {
        self.suppress_errexit += 1;
        let result = body(self);
        self.suppress_errexit -= 1;
        // rubash#2652: record whether this suppressed execution is
        // what produced the terminal status — a nonzero status left
        // by a CMD_IGNORE_RETURN position (execute_cmd.c's
        // ignore_return arms) is errexit-exempt, and the
        // driver-level verdict must not re-fire on it. A success
        // clears the record: the terminal status is no longer the
        // suppressed failure's.
        self.errexit_suppressed_terminal.set(self.exit_code != 0);
        result
    }

    pub(in crate::executor) fn xtrace_enabled(&self) -> bool {
        // GNU print_cmd.c:462 indirection_level_string runs the PS4
        // expansion with the `x` flag off (change_flag ('x', FLAG_OFF)
        // around decode_prompt_string): nothing expanded as part of the
        // prefix — command substitutions included — may trace (rubash#1040).
        // The suspension counter is that flag flip; it also gates the
        // `$-` read below (rubash#1042).
        const XTRACE: u64 = crate::builtins::set::shell_option_mask(&["xtrace"]);
        self.shell_state.xtrace_suspended.get() == 0
            && self.shell_state.env_vars.any_shell_option(XTRACE)
    }

    /// Expanded PS4 prefix for `set -x` tracing (Bash prints the expanded
    /// value of PS4 before each traced command). Defaults to `+ ` like Bash.
    /// Write xtrace output to the current trace target. GNU print_cmd.c
    /// xtrace_fd defaults to stderr; `BASH_XTRACEFD=N` retargets it
    /// (variables.c sv_xtracefd) and xtrace_fdchk silently resets to stderr
    /// when that descriptor is closed.
    pub(in crate::executor) fn xtrace_write(&mut self, bytes: &[u8]) {
        // Realign when BASH_XTRACEFD changed through a path that skipped the
        // assignment hook (read/local/unset/direct store).
        let current = self
            .shell_state
            .env_vars
            .get("BASH_XTRACEFD")
            .cloned()
            .unwrap_or_default();
        if current != *self.shell_state.xtrace_fd_source.borrow() {
            self.resolve_xtracefd(false);
        }
        let fd = self.shell_state.xtrace_fd.get();
        if fd >= 0 {
            if !self.fd_table.has_entry(fd as u32) || self.fd_table.is_closed(fd as u32) {
                // xtrace_fdchk (print_cmd.c:436): a closed trace fd silently
                // falls back to stderr until the next BASH_XTRACEFD assign.
                self.shell_state.xtrace_fd.set(-1);
            } else {
                let _ = self.write_fd_endpoint(fd as u32, bytes);
                return;
            }
        }
        let _ = self.write_default_stderr(bytes);
    }

    /// GNU variables.c:6424 sv_xtracefd: resolve BASH_XTRACEFD after an
    /// assignment. Empty/unset resets to stderr; a non-numeric or closed fd
    /// reports `invalid value for trace file descriptor` and keeps the
    /// previous target. `report` controls the diagnostic (skipped for lazy
    /// realignment, which is not an assignment event).
    pub(in crate::executor) fn apply_xtracefd_assignment(&mut self) {
        self.resolve_xtracefd(true);
    }

    fn resolve_xtracefd(&mut self, report: bool) {
        let value = self
            .shell_state
            .env_vars
            .get("BASH_XTRACEFD")
            .cloned()
            .unwrap_or_default();
        if !value.is_empty() {
            // strtol: leading whitespace ok, the entire rest must parse.
            let parsed = value.trim_start().parse::<i64>().ok();
            let mut fd: Option<i32> = None;
            if let Some(n) = parsed.filter(|n| (0..=i32::MAX as i64).contains(n)) {
                // sh_validfd (shvalidfd.c): the descriptor only has to be
                // open — fdopen("w") failure is a separate diagnostic GNU
                // only reaches for exotic states, so open-for-anything
                // suffices here.
                if self.fd_table.has_entry(n as u32) && !self.fd_table.is_closed(n as u32) {
                    fd = Some(n as i32);
                }
            }
            if let Some(n) = fd {
                self.shell_state.xtrace_fd.set(n);
            } else {
                // internal_error: the diagnostic fires but the previous
                // trace target stays bound (sv_xtracefd returns early).
                if report {
                    let line = format!(
                        "{}BASH_XTRACEFD: {value}: invalid value for trace file descriptor\n",
                        self.diagnostic_prefix()
                    );
                    let _ = self.write_default_stderr(line.as_bytes());
                }
            }
        } else {
            self.shell_state.xtrace_fd.set(-1);
        }
        *self.shell_state.xtrace_fd_source.borrow_mut() = value;
    }

    pub(in crate::executor) fn xtrace_prefix(&self) -> String {
        // GNU print_cmd.c:455-466 indirection_level_string reads PS4 via
        // get_string_value: an UNSET PS4 yields NULL and an empty one
        // yields "" — both render an EMPTY prefix, not the startup
        // default. The "+ " default only exists because startup binds it
        // (init.rs); an explicit `unset PS4` must remove the prefix
        // (rubash#1343).
        let ps4 = match self.shell_state.env_vars.get("PS4") {
            Some(value) => value.clone(),
            None => return String::new(),
        };
        if ps4.is_empty() {
            return String::new();
        }
        // GNU print_cmd.c:469: the PS4 text goes through
        // decode_prompt_string, so prompt escapes (\w, \t, \$, ...) are
        // decoded before the expansion pass — the same decode-then-expand
        // composition as the PS1 channel (parse.y prompt decoding). The
        // old expansion-only pipeline left `\w` literal in the prefix
        // (rubash#1343).
        let decoded = self.decode_prompt_string(&ps4);
        // GNU print_cmd.c:462-466 indirection_level_string: `change_flag
        // ('x', FLAG_OFF)` around decode_prompt_string, restored after —
        // the prefix expansion runs untraced. The suspension counter is
        // that flag flip: command substitutions inside PS4 execute with
        // xtrace off (rubash#1040), and `$-` expanded there reads without
        // `x` (rubash#1042). The cloned comsub child inherits the count
        // through Clone, and the shared-executor fast paths read it
        // through xtrace_enabled/shell_option_flags, so both routes agree.
        let suspended = self.shell_state.xtrace_suspended.get();
        self.shell_state.xtrace_suspended.set(suspended + 1);
        // rubash#3542: PS4 expands through the same containment channel
        // as PS1/`${var@P}` — GNU expand_prompt_string (subst.c:4392-4418)
        // runs the pass under no_longjmp_on_fatal_error and falls back to
        // the DECODED string on any verdict, so `${q:?err}` reports
        // `q: err` and the prefix stays `+${q:?err}` instead of
        // substituting the message (`+err`).
        let expanded = self.expand_embedded_parameters_double_quoted(&decoded);
        self.shell_state.xtrace_suspended.set(suspended);
        let expanded = strip_prompt_ignore_markers(&expanded);
        // Decode the transport pairs before the indirection repeat so the
        // repeated first character is the same byte GNU would repeat.
        let expanded = decode_prompt_transport(&expanded);
        // GNU print_cmd.c:445-510 indirection_level_string: expand PS4
        // (decode_prompt_string), then repeat its FIRST CHARACTER once per
        // indirection_level and append the rest of the string. The base
        // reader level renders the PS4 unchanged (level 0 keeps the string;
        // level 1 rebuilds it identically), so each stacked
        // parse_and_execute-style list (trap.c:496 trap actions) adds one
        // repetition — `set -x` + an ERR trap traces the action as `++...`
        // (trap3.sub: `++[8] echo trap: 8`).
        let level = self.shell_state.xtrace_indirection_level.get();
        if level == 0 || expanded.is_empty() {
            return expanded;
        }
        let mut first = String::new();
        let rest_start = match expanded.chars().next() {
            Some(firstc) => {
                first.push(firstc);
                first.push_str(&firstc.to_string().repeat(level));
                firstc.len_utf8()
            }
            None => return expanded,
        };
        first.push_str(&expanded[rest_start..]);
        first
    }

    /// Run a parse_and_execute-style nested command list (GNU eval.c:63-70
    /// increments indirection_level around its reader loop; trap.c:496/1071
    /// route every trap action through it) with the xtrace indirection
    /// level raised by one, restoring the previous level on the way out.
    // Shared by the eval/source execution paths (GNU evalstring.c:348
    // parse_and_execute bumps indirection_level around the nested list),
    // so this is pub(crate), not executor-private (rubash#1341).
    pub(crate) fn with_xtrace_indirection<R>(&mut self, body: impl FnOnce(&mut Self) -> R) -> R {
        let saved = self.shell_state.xtrace_indirection_level.get();
        self.shell_state.xtrace_indirection_level.set(saved + 1);
        let result = body(self);
        self.shell_state.xtrace_indirection_level.set(saved);
        result
    }

    /// Rendered xtrace lines for a simple command (no PS4 prefix). GNU
    /// order (execute_cmd.c:4610-4649): the declaration-builtin
    /// compound-assignment arguments expand first — each traced as its own
    /// assignment line (subst.c:3580 via expand_declaration_argument,
    /// before the command words) and reduced to bare names in argv
    /// (subst.c:13053) — then the assignment prefix line, then the command
    /// words. Probe `a=1 declare -A m=([q]=r)`:
    /// `+ m=(['q']='r')` `+ a=1` `+ declare -A m`.
    pub(in crate::executor) fn xtrace_command_lines(&mut self, cmd: &CommandNode) -> Vec<String> {
        let mut declaration_lines = Vec::new();
        let mut parts: Vec<String> = Vec::new();
        for word in &cmd.words {
            // W_ARRAYREF (in-band ARRAYREF_FLAG) is node metadata in GNU —
            // invisible in xtrace output.
            let bare = crate::builtins::arrayref::take_arrayref_flag(word).1;
            match split_xtrace_declaration_word(bare) {
                XtraceCommandWord::DeclarationAssignment { line, arg } => {
                    declaration_lines.push(line);
                    parts.push(xtrace_quote_word(&arg));
                }
                XtraceCommandWord::Plain(text) => parts.push(xtrace_quote_word(&text)),
            }
        }
        let mut lines = declaration_lines;
        let assignments = self.xtrace_assignment_text(cmd, cmd.words.is_empty());
        if !assignments.is_empty() {
            lines.push(assignments.join(" "));
        }
        if !parts.is_empty() {
            lines.push(parts.join(" "));
        }
        lines
    }

    /// GNU execute_simple_command traces the assignment prefix on its own
    /// line, separate from the command words: `foo=one echo hi` traces as
    /// `+ foo=one` then `+ echo hi` (assignments are traced as they are
    /// performed, before the command words are dispatched).
    /// STANDALONE selects the two compound forms: a standalone assignment
    /// `x=([a]=1)` traces its raw element list (do_assignment_internal
    /// assign_list=1, subst.c:3560 extract_array_assignment_list), while a
    /// command-prefix tempenv assignment `w=([b]=2) echo hi` traces the
    /// whole parenthesized text as a single-quoted scalar `w='([b]=2)'`
    /// (probe 2026-09-27: the tempenv path bypasses the W_COMPASSIGN
    /// branch, so print_cmd.c:514 sh_single_quotes the value).
    /// Render ONE assignment's xtrace line from the value an apply path
    /// already computed. GNU subst.c:3565 expands the RHS exactly once inside
    /// do_assignment_internal and subst.c:3576 hands the COMPUTED value to
    /// xtrace_print_assignment — the trace never re-runs the expansion (a
    /// `v=$(cmd)` RHS must not execute twice just because `set -x` is on).
    /// STANDALONE selects the compound `name=(raw elements)` form; the scalar
    /// branch renders `expanded` (which may be empty).
    pub(in crate::executor) fn xtrace_assignment_line_from_expanded(
        &self,
        name: &str,
        raw_value: &str,
        expanded: &str,
        standalone: bool,
    ) -> String {
        if let Some(raw) =
            raw_value.strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
        {
            if standalone {
                let interior = raw
                    .strip_prefix('(')
                    .and_then(|inner| inner.strip_suffix(')'))
                    .unwrap_or(raw);
                let joined = crate::parser::assignment::split_compound_assignment_words(interior)
                    .iter()
                    .map(|element| {
                        crate::locale::decode_to_visible_text(&compound_element_xtrace_text(
                            element,
                        ))
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                return format!("{name}=({joined})");
            }
            // Command-prefix tempenv form: scalar-quote the whole `(...)`
            // text like any other shell-meta value.
            let visible = crate::locale::decode_to_visible_text(raw);
            return format!("{name}={}", xtrace_single_quote(&visible));
        }
        let expanded = expanded
            .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
            .unwrap_or(expanded);
        let visible = crate::locale::decode_to_visible_text(expanded);
        let rendered = if visible.is_empty() {
            visible
        } else if super::execution_misc::word_needs_ansic_quote(expanded) {
            super::execution_misc::ansic_quote_with_markers(expanded)
        } else if xtrace_contains_shell_metas(&visible) {
            xtrace_single_quote(&visible)
        } else {
            visible
        };
        format!("{name}={rendered}")
    }

    /// GNU setattr.def:275: export/readonly perform each assignment
    /// operand through do_assignment_no_expand, and subst.c:3580 traces
    /// the performed bind (xtrace_print_assignment) — one
    /// `{prefix}name=value` line per operand, after the command's own
    /// trace line and in operand order. declare/typeset/local perform
    /// the same do_assignment but GNU emits no such lines for them, so
    /// only the export/readonly executors call this (rubash#1340). The
    /// records are (written name, append flag, RHS text) collected by
    /// builtins/setattr/apply.rs. Compound operands are skipped: the
    /// declaration expansion phase already traced them before the
    /// command line, exactly as GNU orders it.
    pub(in crate::executor) fn xtrace_setattr_assignments(
        &mut self,
        traced: &[(String, bool, String)],
    ) {
        if !self.xtrace_enabled() {
            return;
        }
        for (name, append, rhs) in traced {
            if rhs.starts_with('(') && rhs.ends_with(')') {
                continue;
            }
            let mut line = self.xtrace_assignment_line_from_expanded(name, rhs, rhs, true);
            if *append {
                line = line.replacen('=', "+=", 1);
            }
            let text = format!("{}{}\n", self.xtrace_prefix(), line);
            self.xtrace_write(text.as_bytes());
        }
    }

    pub(in crate::executor) fn xtrace_assignment_text(
        &mut self,
        cmd: &CommandNode,
        standalone: bool,
    ) -> Vec<String> {
        let mut parts: Vec<String> = Vec::new();
        for (name, value) in &cmd.assignments {
            // GNU subst.c:3580 xtrace_print_assignment: a compound assignment
            // (assign_list) prints `name=(raw-inner)` — the space-joined
            // element WORD texts, unexpanded (arrayfunc.c
            // extract_array_assignment_list). rubash's marker value already
            // carries the parenthesized interior; rebuild GNU's join by
            // re-splitting on unquoted whitespace and applying the lexer's
            // `$'...'` → `'<decoded>'` token rewrite (parse.y:5563-5574).
            if let Some(raw) =
                value.strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
            {
                if standalone {
                    let interior = raw
                        .strip_prefix('(')
                        .and_then(|inner| inner.strip_suffix(')'))
                        .unwrap_or(raw);
                    let joined =
                        crate::parser::assignment::split_compound_assignment_words(interior)
                            .iter()
                            .map(|element| {
                                crate::locale::decode_to_visible_text(
                                    &compound_element_xtrace_text(element),
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                    parts.push(format!("{name}=({joined})"));
                    continue;
                }
                // Command-prefix tempenv form: scalar-quote the whole `(...)`
                // text like any other shell-meta value.
                let visible = crate::locale::decode_to_visible_text(raw);
                parts.push(format!("{name}={}", xtrace_single_quote(&visible)));
                continue;
            }
            // Scalar: the EXPANDED value is quoted like an xtrace word,
            // except an empty value prints as nothing (GNU print_cmd.c:522).
            // GNU subst.c:3565/3576: the RHS was already expanded exactly
            // once by the apply path — reuse the memoized computed value so
            // the trace never executes a `v=$(cmd)` RHS a second time
            // (rubash#254: `args=$(echo hi) echo x` ran `echo hi` twice).
            let memoized = self
                .assignment_expansion_memo
                .borrow()
                .get(&(name.clone(), value.clone()))
                .cloned();
            let expanded = match memoized {
                Some(memoized) => memoized,
                None => self.expand_assignment_value(name, value),
            };
            let expanded = expanded
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded);
            let visible = crate::locale::decode_to_visible_text(expanded);
            let rendered = if visible.is_empty() {
                visible
            } else if super::execution_misc::word_needs_ansic_quote(expanded) {
                super::execution_misc::ansic_quote_with_markers(expanded)
            } else if xtrace_contains_shell_metas(&visible) {
                xtrace_single_quote(&visible)
            } else {
                visible
            };
            parts.push(format!("{name}={rendered}"));
        }
        parts
    }

    /// GNU print_cmd.c:986 `xtrace_print_arith_cmd`: print `(( expr ))` when
    /// `set -x` is on.  Called before evaluating each arithmetic expression
    /// (both `(( ... ))` commands and `for ((init; test; update))` loops).
    /// The expression is the already-expanded string that will be evaluated.
    /// GNU's `expand_arith_string` strips leading whitespace; trailing
    /// whitespace is preserved (e.g. `i++  ` from `for ((...; ...; i++ ))`).
    pub(in crate::executor) fn xtrace_print_arith_cmd(&mut self, expression: &str) {
        if self.xtrace_enabled() {
            let prefix = self.xtrace_prefix();
            self.xtrace_write(format!("{prefix}(( {} ))\n", expression.trim_start()).as_bytes());
        }
    }

    /// Same trace for plain `(( expr ))` commands (GNU execute_cmd.c:3940):
    /// GNU prints the between-parens text untouched on both sides —
    /// `(( n ))` traces as `+ ((  n  ))` — unlike the arith-for sections,
    /// whose parsed word lists drop the leading blanks (xtrace above).
    pub(in crate::executor) fn xtrace_print_arith_cmd_raw(&mut self, expression: &str) {
        if self.xtrace_enabled() {
            let prefix = self.xtrace_prefix();
            self.xtrace_write(format!("{prefix}(( {} ))\n", expression).as_bytes());
        }
    }
}

pub(super) fn prompt_release_version<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    let version = env_vars
        .get("BASH_VERSION")
        .cloned()
        .unwrap_or_else(bash_version_value);
    version
        .split_once('(')
        .map(|(release, _)| release.to_string())
        .unwrap_or(version)
}

pub(super) fn prompt_short_version<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    let release = prompt_release_version(env_vars);
    let mut parts = release.split('.');
    match (parts.next(), parts.next()) {
        (Some(major), Some(minor)) => format!("{major}.{minor}"),
        _ => release,
    }
}

/// GNU general.c:942 trim_pathname — with PROMPT_DIRTRIM=N (N > 0), keep
/// any `~' prefix plus the final N directory components and replace the
/// elided middle with `...'. decode_prompt_string applies it to both \w
/// and \W (parse.y:6524, after the tilde collapse at :6519 / the \W
/// basename at :6501-6510). No trim when the variable is unset, empty,
/// non-numeric, or <= 0 (general.c:947-953), when the path has fewer
/// than N separators after the prefix (general.c:967-968), when nothing
/// precedes the kept tail (general.c:984-985), or when the elided span
/// is <= 3 characters (general.c:987-988).
pub(super) fn prompt_dirtrim<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let Some(value) = env_vars.get("PROMPT_DIRTRIM") else {
        return name.to_string();
    };
    let value = value.trim();
    if value.is_empty() {
        return name.to_string();
    }
    let Ok(skip) = value.parse::<i64>() else {
        return name.to_string();
    };
    if skip <= 0 {
        return name.to_string();
    }
    // Skip a `~' prefix: GNU advances past the first `/' (general.c:956);
    // a name that is only `~' (or `~/') is left alone (general.c:962).
    let beg = match name.starts_with('~') {
        true => match name.find('/') {
            Some(slash) => slash + 1,
            None => return name.to_string(),
        },
        false => 0,
    };
    if beg >= name.len() {
        return name.to_string();
    }
    let body = &name[beg..];
    if (body.matches('/').count() as i64) < skip {
        return name.to_string();
    }
    // Walk back over the final N separators (general.c:975-982): the tail
    // starts at the Nth-from-last `/'.
    let mut remaining = skip;
    let mut tail = None;
    for (index, ch) in body.char_indices().rev() {
        if ch == '/' {
            remaining -= 1;
            if remaining == 0 {
                tail = Some(beg + index);
                break;
            }
        }
    }
    let Some(tail) = tail else {
        return name.to_string();
    };
    if tail == beg || tail - beg <= 3 {
        return name.to_string();
    }
    format!("{}...{}", &name[..beg], &name[tail..])
}

pub(super) fn prompt_terminal_basename<S: BuildHasher>(
    _env_vars: &HashMap<String, String, S>,
) -> String {
    // GNU parse.y:6598-6607 `case 'l'`: ttyname(fileno(stdin)) basename,
    // else the literal "tty". The TTY/SSH_TTY lookup was wrong (those are
    // not consulted); the name comes from the stdin file descriptor.
    #[cfg(unix)]
    {
        // SAFETY: ttyname returns a static NUL-terminated string or NULL;
        // copied immediately into an owned String.
        let name = unsafe {
            let ptr = libc::ttyname(0);
            if ptr.is_null() {
                None
            } else {
                std::ffi::CStr::from_ptr(ptr)
                    .to_str()
                    .ok()
                    .map(|s| s.to_string())
            }
        };
        match name {
            Some(path) => path
                .rsplit('/')
                .next()
                .filter(|base| !base.is_empty())
                .unwrap_or("tty")
                .to_string(),
            None => "tty".to_string(),
        }
    }
    #[cfg(not(unix))]
    {
        "tty".to_string()
    }
}

pub(super) fn prompt_dollar<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> char {
    if env_vars.get("EUID").map(String::as_str) == Some("0") {
        '#'
    } else {
        '$'
    }
}

/// Outcome of a prompt `\nnn` escape, mirroring GNU decode_prompt_string:
/// either the escape decoded to a byte value, or the three-byte window was
/// not a valid octal number and the escape stays literal.
pub(super) enum PromptOctal {
    Value(u32),
    Literal,
}

/// GNU parse.y:6326-6329 copies a three-byte window starting at the first
/// octal digit (NUL-padded when the string ends inside the window) and
/// passes it to read_octal (builtins/common.c:562), which returns -1
/// unless the window's digit run reaches the end of the window. So `\101`
/// decodes and `\7` at end of string decodes, but `\07 `, `\18` and `\70x`
/// stay literal with no digits consumed. Mirror that contract: inspect
/// the window without consuming, and commit the extra digits only when
/// the whole window is octal digits.
pub(super) fn read_prompt_octal<I>(first: char, chars: &mut std::iter::Peekable<I>) -> PromptOctal
where
    I: Iterator<Item = char> + Clone,
{
    let mut lookahead = chars.clone();
    let mut window = vec![first];
    while window.len() < 3 {
        match lookahead.next() {
            Some(next) => window.push(next),
            None => break,
        }
    }
    if !window.iter().all(|ch| ch.is_digit(8)) {
        return PromptOctal::Literal;
    }
    for _ in 1..window.len() {
        chars.next();
    }
    let text: String = window.iter().collect();
    PromptOctal::Value(u32::from_str_radix(&text, 8).unwrap_or(0))
}

/// Post-expansion transport decode for prompt channels. The template half
/// of a prompt string is decoded inside `decode_prompt_string`, but the
/// expansion pass (parameter expansion, command substitution) runs AFTER
/// it and its results carry control bytes as raw-byte marker pairs
/// (E000+payload) — GNU inserts command-substitution output verbatim
/// (subst.c command_substitute → the prompt string bytes), so a PS0 like
/// `$(printf '\033]3008;…\033\\')` must reach the terminal as real ESC
/// bytes, not U+E000/U+E01C PUA pairs that render as `]3008;…` text.
/// The same pass carries typed registry-zone chars from stored values as
/// E400 literal-char pairs (markers::push_literal_char): a stored
/// `$'\uE314'` reaches the expansion result as E400+E314, and GNU renders
/// the raw char (parse.y:6689 inserts the stored value verbatim), so the
/// E400 pair must fold here too. The gate therefore opens on EITHER
/// transport family — gating on the raw-byte marker alone left the E400
/// pair unfolded whenever no unrelated raw-byte pair happened to be
/// present in the same prompt (rubash#3038).
pub(in crate::executor) fn decode_prompt_transport(text: &str) -> String {
    if !crate::executor::markers::contains_decodable_transport(text) {
        return text.to_string();
    }
    let decoded = crate::executor::substitution_metadata::decode_raw_byte_markers(text.as_bytes());
    String::from_utf8_lossy(&decoded).into_owned()
}

/// readline display.c:437-463 (expand_prompt): the `\[`/`\]` prompt-ignore
/// markers (RL_PROMPT_START/END_IGNORE, rubash `markers::PROMPT_IGNORE_*`)
/// are width-accounting delimiters only — the displayed prompt is assembled
/// WITHOUT them, so no terminal-bound render path may carry the bytes (nor
/// the literal `\[`/`\]` text they decode from). The render consumers funneled
/// through here (rubash#431) are the piped `-i` driver and the host
/// line-editor channel (`expand_prompt_string{,_mut}`). The `${var@P}`
/// transform deliberately does NOT funnel through here: a script-visible
/// transform result must keep bytes that were literally in the value (GNU
/// exp.right:253), and its `\[`/`\]` handling already lives inside
/// decode_prompt_string's no_line_editing branch. ESC and other real control
/// bytes are untouched by this strip, so cursor-positioning and color
/// geometry survive intact.
pub(in crate::executor) fn strip_prompt_ignore_markers(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            ch != &crate::executor::markers::PROMPT_IGNORE_START
                && ch != &crate::executor::markers::PROMPT_IGNORE_END
        })
        .collect()
}

/// Where one `$-` letter reads its state (see `shell_option_flags`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) enum DashFlagSource {
    /// A `set -o` option: its bit in the cached option bitmap.
    Option(u32),
    /// `i` (flags.c:174 `forced_interactive`).
    ForcedInteractive,
    /// A name that fell out of the option universe — never on. Kept
    /// instead of a panic; `dash_flag_table_resolves_every_letter` pins
    /// that no row resolves here.
    Never,
}

/// GNU flags.c:165-204 shell_flags[] in table order (the `$-` order),
/// each letter with its `set -o` name (`None` for `i`).
const DASH_FLAG_TABLE: [(char, Option<&str>); 21] = [
    ('a', Some("allexport")),
    ('b', Some("notify")),
    ('e', Some("errexit")),
    ('f', Some("noglob")),
    ('h', Some("hashall")),
    ('i', None),
    ('k', Some("keyword")),
    // flags.c:177 `{ 'm', &jobs_m_flag }` in its table slot between
    // `k` and `n`. GNU turns jobs_m_flag on via `set -m` / change_flag
    // (flags.c:216 case 'm') and at startup initialize_job_control ends
    // with `change_flag ('m', job_control ? '-' : '+')` (jobs.c:4869) —
    // dropping the letter when no terminal process group could be
    // taken. The invocation-side drop lives in main.rs
    // apply_startup_job_control.
    ('m', Some("monitor")),
    ('n', Some("noexec")),
    ('p', Some("privileged")),
    ('r', Some("restricted")),
    ('t', Some("onecmd")),
    ('u', Some("nounset")),
    ('v', Some("verbose")),
    ('x', Some("xtrace")),
    ('B', Some("braceexpand")),
    ('C', Some("noclobber")),
    ('E', Some("errtrace")),
    ('H', Some("histexpand")),
    ('P', Some("physical")),
    ('T', Some("functrace")),
];

/// [`DASH_FLAG_TABLE`] with every option name resolved to its bitmap
/// bit, once per process.
pub(in crate::executor) fn dash_flag_sources() -> &'static [(char, DashFlagSource); 21] {
    static SOURCES: std::sync::OnceLock<[(char, DashFlagSource); 21]> = std::sync::OnceLock::new();
    SOURCES.get_or_init(|| {
        DASH_FLAG_TABLE.map(|(flag, option)| {
            let source = match option {
                None => DashFlagSource::ForcedInteractive,
                Some(name) => match crate::builtins::set::shell_option_bit(name) {
                    Some(bit) => DashFlagSource::Option(bit),
                    None => DashFlagSource::Never,
                },
            };
            (flag, source)
        })
    })
}

#[cfg(test)]
mod dash_flag_tests {
    use super::*;

    #[test]
    fn dash_flag_table_resolves_every_letter() {
        for &(flag, source) in dash_flag_sources() {
            assert_ne!(
                source,
                DashFlagSource::Never,
                "`{flag}` lost its option bit"
            );
        }
        assert_eq!(
            dash_flag_sources()
                .iter()
                .map(|(flag, _)| *flag)
                .collect::<String>(),
            "abefhikmnprtuvxBCEHPT"
        );
    }
}
