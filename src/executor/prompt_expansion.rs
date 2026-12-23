use super::*;
use std::hash::BuildHasher;

/// Apply `ansic_quote` to a word when it contains non-printable characters
/// or raw-byte markers (GNU print_cmd.c xtrace_print_word calls ansic_quote
/// on words needing quoting). Words that are already printable are returned
/// unchanged.
pub(in crate::executor) fn xtrace_quote_word(word: &str) -> String {
    // GNU print_cmd.c:549 xtrace_print_word_list: an empty word prints as
    // `''`, then ansic_shouldquote → `$'...'`, then sh_contains_shell_metas
    // → `'...'`, otherwise the bare word.
    let visible = crate::locale::decode_to_visible_text(word);
    if visible.is_empty() {
        "''".to_string()
    } else if super::execution_misc::word_needs_ansic_quote(word) {
        super::execution_misc::ansic_quote_with_markers(word)
    } else if xtrace_contains_shell_metas(&visible) {
        xtrace_single_quote(&visible)
    } else {
        // xtrace prints user-visible text: decode transport carriers
        // (E400 literal-char escape, C0 carriers) or marker escapes leak.
        visible
    }
}

/// lib/sh/shquote.c sh_contains_shell_metas (376-407): IFS whitespace,
/// quoting chars, shell metacharacters, globbing chars, expansion chars.
fn xtrace_contains_shell_metas(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        match ch {
            ' ' | '\t' | '\n' | '\'' | '"' | '\\' | '|' | '&' | ';' | '(' | ')' | '<' | '>'
            | '!' | '{' | '}' | '*' | '[' | '?' | ']' | '^' | '$' | '`' => return true,
            '~' => {
                if index == 0 || chars[index - 1] == '=' || chars[index - 1] == ':' {
                    return true;
                }
            }
            '#' if index == 0 => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// GNU read_token_word token text for one compound-assignment element:
/// source-verbatim except `$'...'`, which the lexer replaces with
/// `sh_single_quote(ansiexpand(body))` (parse.y:5563-5574).
///
/// Iterated over `chars()`, not `as_bytes()`: widening each payload byte to
/// a char Latin-1-encodes multi-byte elements, so `set -x` traced
/// `arr=(中文)` as `arr=(ä¸­æ–‡)` and the `$'...'` body handed
/// decode_ansi_c_quoted mojibake. The recognized metacharacters (`$`, `'`,
/// `\`) are ASCII, so char iteration keeps the same scan semantics.
fn compound_element_xtrace_text(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'\'') {
            let mut j = i + 2;
            let mut body = String::new();
            let mut closed = false;
            while j < chars.len() {
                match chars[j] {
                    '\\' if j + 1 < chars.len() => {
                        body.push('\\');
                        body.push(chars[j + 1]);
                        j += 2;
                    }
                    '\'' => {
                        closed = true;
                        j += 1;
                        break;
                    }
                    c => {
                        body.push(c);
                        j += 1;
                    }
                }
            }
            if closed {
                out.push('\'');
                for c in crate::lexer::ansi::decode_ansi_c_quoted(&body).chars() {
                    if c == '\'' {
                        out.push_str("'\\''");
                    } else {
                        out.push(c);
                    }
                }
                out.push('\'');
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// A word of a traced simple command: either printed as-is, or a
/// declaration-builtin compound-assignment argument that GNU prints as its
/// own assignment line plus a bare-name command word.
pub(in crate::executor) enum XtraceCommandWord {
    Plain(String),
    /// `NAME=(quoted elements)` line + the bare `NAME` surviving in argv.
    DeclarationAssignment {
        line: String,
        arg: String,
    },
}

/// Detect a declaration-builtin compound-assignment argument in its
/// transport form `NAME[+]=<COMPOUND_ASSIGNMENT_MARKER>(...)` and render it
/// the GNU way. GNU subst.c:13084 (shell_expand_word_list) routes
/// W_COMPASSIGN|W_ASSIGNARG words to expand_declaration_argument: the word
/// is expanded and re-quoted by subst.c:12909 expand_compound_assignment_word
/// (each element single-quoted; `[ind]=value` becomes `['ind']='value'` per
/// arrayfunc.c:1135 quote_compound_array_word / subst.c:12896 expand_oneword),
/// traced as its own assignment line by subst.c:3580 (do_assignment_internal
/// → print_cmd.c:514 xtrace_print_assignment, assign_list form), and then
/// truncated to the bare NAME (subst.c:13053) so the command line reads
/// `declare -A name`.
pub(in crate::executor) fn split_xtrace_declaration_word(word: &str) -> XtraceCommandWord {
    const MARKER: &str = crate::executor::types::COMPOUND_ASSIGNMENT_MARKER;
    let Some(eq) = word.find(MARKER) else {
        return XtraceCommandWord::Plain(word.to_string());
    };
    let (lhs, rest) = word.split_at(eq);
    // GNU expand_declaration_argument (subst.c:12930+) accepts NAME= and
    // NAME+= (append); anything else is an ordinary word.
    let (name, append) = if let Some(base) = lhs.strip_suffix("+=") {
        (base, true)
    } else {
        (lhs.strip_suffix('=').unwrap_or(lhs), false)
    };
    let valid_name = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_name {
        return XtraceCommandWord::Plain(word.to_string());
    }
    let interior = rest
        .strip_prefix(MARKER)
        .unwrap_or(rest)
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(rest.strip_prefix(MARKER).unwrap_or(rest));
    let rendered = declaration_compound_trace_text(interior);
    let operator = if append { "+=" } else { "=" };
    XtraceCommandWord::DeclarationAssignment {
        line: format!("{name}{operator}({rendered})"),
        arg: name.to_string(),
    }
}

/// Element text inside a traced declaration assignment: GNU expand_oneword
/// (subst.c:12896) expands each element (quote removal included) and then
/// single-quotes it — plain words via sh_single_quote, `[ind]=value` words
/// as `['ind']='value'` (arrayfunc.c:1135 quote_compound_array_word).
/// `$'...'` elements are decoded first (parse.y:5563 rewrites them to plain
/// single quotes in the word text).
fn declaration_compound_trace_text(interior: &str) -> String {
    crate::parser::assignment::split_compound_assignment_words(interior)
        .iter()
        .map(|element| {
            let text = compound_element_xtrace_text(element);
            // A glued word-expansion product (compound_field_split_
            // transport) rides behind the ARRAY_FIELD_SPLIT_MARKER
            // prefix with U+E309-tagged field separators; the trace
            // prints the element's visible text (GNU expands the RAW
            // word list), so the transport markers come off here — and
            // `E400 + c` literal-char pairs resolve to the user char,
            // since the trace is output text (rubash#840).
            let dequoted = crate::executor::markers::decode_bare_sentinels(
                crate::lexer::quotes::remove_shell_quotes(&text)
                    .trim_start_matches(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER),
                &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
            );
            match crate::parser::assignment::split_subscripted_element(&dequoted) {
                Some((subscript, value, append)) => {
                    let operator = if append { "+=" } else { "=" };
                    format!(
                        "[{}]{operator}{}",
                        xtrace_single_quote(subscript),
                        xtrace_single_quote(value)
                    )
                }
                None => xtrace_single_quote(&dequoted),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// lib/sh/shquote.c sh_single_quote: wrap a string in single quotes,
/// `'` → `'\''`.
fn xtrace_single_quote(word: &str) -> String {
    let mut ret = String::with_capacity(word.len() + 2);
    ret.push('\'');
    for c in word.chars() {
        if c == '\'' {
            ret.push_str("'\\''");
        } else {
            ret.push(c);
        }
    }
    ret.push('\'');
    ret
}

impl Executor {
    /// GNU parse.y:6683 — the second, parameter/command-substitution pass
    /// over a decoded prompt string runs when the `promptvars` shopt is on
    /// (the default) OR posix mode is enabled; `shopt -u promptvars` alone
    /// leaves `$`/backtick text in the prompt literal (issue #757).
    pub(in crate::executor) fn prompt_expansion_enabled(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "promptvars")
            || self.posix_mode_enabled()
    }

    /// parse.y:6588 gates the `\$` backslash-quoting on `current_user.euid
    /// != 0`; prompt_dollar reads the same EUID cell, so the root branch
    /// emits `#` unquoted exactly when this is false.
    fn running_as_root(&self) -> bool {
        self.shell_state.env_vars.get("EUID").map(String::as_str) == Some("0")
    }

    pub(in crate::executor) fn indirect_pattern_removal(&self, name: &str) -> Option<String> {
        let (ref_expr, pattern, operation) = parse_indirect_pattern_removal(name)?;
        let ref_name = ref_expr
            .strip_suffix("[@]")
            .or_else(|| ref_expr.strip_suffix("[*]"))
            .unwrap_or(ref_expr);
        // GNU parameter_brace_expand_indir (subst.c:7883-7952) resolves the
        // `!`-source to t through parameter_brace_find_indir
        // (subst.c:7839-7881) BEFORE the removal runs, so the holder need
        // not be a plain variable: `${!#%*}` with no positionals strips
        // from the resolved t (`0` — the script name, or `${N}` with
        // positionals), `${!0#h}` from $0's value, `${!?%*}` from the
        // status text. A named source contributes its value; a
        // positional/special/array source goes through the holder
        // (subst.c:8529 get_var_and_type).
        let target_expr = match self.shell_state.env_vars.get(ref_name) {
            Some(target_expr) => target_expr.clone(),
            None if !is_shell_name(ref_name) => self.indirect_holder_target_name(ref_expr)?,
            None => return None,
        };
        let target_expr = &target_expr;
        // GNU subst.c:10320-10327 (`case '#': case '%':`): removal skips
        // the pattern expansion entirely when the indirect target's value
        // word is absent or empty (rubash#3501) — the same gate the scalar
        // removal entry point applies, keyed on the `!`-holder. The gate
        // reads the joined word, so one "" element is silent while two ""
        // elements join to " " and diagnose; the empty-list arm below is
        // subsumed but kept as the direct statement of that case.
        if self.pattern_word_is_silent(&format!("!{ref_expr}"), true, false) {
            return Some(String::new());
        }
        let values = self.indirect_target_values(target_expr);
        if values.is_empty() {
            return Some(String::new());
        }

        let pattern = self.expand_embedded_parameters(pattern);
        let values = values
            .into_iter()
            .map(|value| match operation {
                PatternRemoval::ShortestPrefix => remove_matching_prefix(
                    &value,
                    &pattern,
                    MatchLength::Shortest,
                    self.extglob_enabled(),
                ),
                PatternRemoval::LongestPrefix => remove_matching_prefix(
                    &value,
                    &pattern,
                    MatchLength::Longest,
                    self.extglob_enabled(),
                ),
                PatternRemoval::ShortestSuffix => remove_matching_suffix(
                    &value,
                    &pattern,
                    MatchLength::Shortest,
                    self.extglob_enabled(),
                ),
                PatternRemoval::LongestSuffix => remove_matching_suffix(
                    &value,
                    &pattern,
                    MatchLength::Longest,
                    self.extglob_enabled(),
                ),
            })
            .collect::<Vec<_>>();
        Some(self.join_expanded_array_values(values, target_expr))
    }

    pub(in crate::executor) fn indirect_target_values(&self, target_expr: &str) -> Vec<String> {
        // A numeric target designates a positional parameter (the
        // subst.c:7955 re-expansion the plain leg in
        // expand_braced_special mirrors); index 0 is $0, which lives
        // outside the $1.. positional window. Without this arm a
        // PIPESTATUS indirection's operator adjudication saw its
        // target — element 0, most often "0" — as an unset variable
        // (rubash#1566). GNU's valid_number (general.c:248) accepts
        // leading zeros, so "007" designates $7 (rubash#3784).
        if matches!(target_expr, "@" | "*") {
            return self.shell_state.positional_window().to_vec();
        }
        if matches!(target_expr, "#" | "?" | "-" | "$" | "!") {
            return self
                .parameter_error_value(target_expr)
                .into_iter()
                .collect();
        }
        if let Ok(index) = target_expr.parse::<usize>() {
            return self.numeric_parameter_value(index).into_iter().collect();
        }
        if let Some(array_name) = target_expr
            .strip_suffix("[@]")
            .or_else(|| target_expr.strip_suffix("[*]"))
        {
            let resolved = self
                .resolved_variable_name(array_name)
                .unwrap_or_else(|| array_name.to_string());
            return self
                .parameter_array_storage(array_name)
                .map(|value| {
                    if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                        // GNU assoc_reference iterates the hash table in
                        // bucket order (hashlib.c), not storage order —
                        // `${!aref}` with aref=`assoc[@]` must match
                        // `${assoc[@]}` (quotearray4.sub).
                        assoc_hash_ordered_values(
                            &value,
                            assoc_nbuckets(&self.shell_state.env_vars, &resolved),
                        )
                    } else {
                        array_values(&value)
                    }
                })
                .unwrap_or_default();
        }

        if let Some(value) = self.array_element_parameter_value(target_expr) {
            return vec![value];
        }

        self.shell_state
            .env_vars
            .get(target_expr)
            .map(|value| {
                if is_array_storage(value)
                    || is_marked_array_var(&self.shell_state.env_vars, target_expr)
                {
                    array_value_at(value, 0).into_iter().collect()
                } else {
                    vec![value.clone()]
                }
            })
            .unwrap_or_default()
    }

    pub(in crate::executor) fn decode_prompt_string(&self, value: &str) -> String {
        let mut output = String::new();
        let mut chars = value.chars().peekable();
        while let Some(ch) = chars.next() {
            // GNU parse.y:6269-6288: in POSIX mode a bare `!' expands to the
            // prompt history number and `!!' is a literal `!'. This runs
            // before the backslash switch, so it covers unescaped `!' too.
            if self.posix_mode_enabled() && ch == '!' {
                if chars.peek() == Some(&'!') {
                    chars.next();
                    output.push('!');
                } else {
                    output.push_str(&self.prompt_history_number().to_string());
                }
                continue;
            }
            if ch != '\\' {
                output.push(ch);
                continue;
            }

            match chars.next() {
                Some('a') => output.push('\x07'),
                Some('e') | Some('E') => output.push(crate::executor::markers::QUOTED_WORD_PREFIX),
                Some('n') => output.push('\n'),
                Some('r') => output.push('\r'),
                Some('t') => output.push_str(&self.prompt_time("%H:%M:%S")),
                Some('T') => output.push_str(&self.prompt_time("%I:%M:%S")),
                Some('@') => output.push_str(&self.prompt_time("%I:%M %p")),
                Some('A') => output.push_str(&self.prompt_time("%H:%M")),
                Some('d') => output.push_str(&self.prompt_time("%a %b %d")),
                Some('D') => output.push_str(&self.decode_prompt_date_escape(&mut chars)),
                Some('u') => output.push_str(
                    &self.prompt_quote_for_expansion(&prompt_username(&self.shell_state.env_vars)),
                ),
                Some('h') => output.push_str(&self.prompt_quote_for_expansion(&prompt_hostname(
                    &self.shell_state.env_vars,
                    false,
                ))),
                Some('H') => output.push_str(&self.prompt_quote_for_expansion(&prompt_hostname(
                    &self.shell_state.env_vars,
                    true,
                ))),
                Some('w') => output.push_str(
                    &self.prompt_quote_for_expansion(&self.prompt_working_directory(false)),
                ),
                Some('W') => output.push_str(
                    &self.prompt_quote_for_expansion(&self.prompt_working_directory(true)),
                ),
                Some('l') => output.push_str(&prompt_terminal_basename(&self.shell_state.env_vars)),
                // GNU prompt.c decode_prompt_string: \s is the shell name —
                // base_pathname(shell_name) from argv[0] (shell.c
                // set_shell_name), NOT a hardcoded "bash" (rubash#1484).
                Some('s') => output.push_str(&Self::interactive_shell_basename(
                    &self.shell_state.env_vars,
                )),
                Some('v') => output.push_str(&prompt_short_version(&self.shell_state.env_vars)),
                Some('V') => output.push_str(&prompt_release_version(&self.shell_state.env_vars)),
                Some('j') => output.push_str(&self.prompt_job_count().to_string()),
                // GNU parse.y: the `\!' escape always renders the prompt
                // history number (no POSIX gate here; the POSIX rule governs
                // only a bare `!').
                Some('!') => output.push_str(&self.prompt_history_number().to_string()),
                Some('#') => output.push_str(&self.prompt_command_number().to_string()),
                Some('\\') => output.push('\\'),
                Some('$') => {
                    // GNU parse.y:6586-6592: with a second expansion pass
                    // ahead (promptvars || posixly_correct) a non-root
                    // backslashed dollar is emitted BACKSLASH-QUOTED so that
                    // pass keeps it literal (dequote removes the backslash);
                    // root renders the hash and the promptvars-off branch
                    // renders the bare character with no pass to protect it
                    // from.
                    if self.prompt_expansion_enabled() && !self.running_as_root() {
                        output.push('\\');
                    }
                    output.push(prompt_dollar(&self.shell_state.env_vars));
                }
                Some(marker @ ('[' | ']')) => {
                    // GNU parse.y:6609-6622: \[ and \] emit the readline
                    // prompt-ignore markers (RL_PROMPT_START/END_IGNORE) only
                    // when the line editor is active; with no_line_editing (a
                    // script without `set -o emacs`/`vi`) they are dropped
                    // entirely.
                    if crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "emacs",
                    ) || crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "vi",
                    ) {
                        output.push(if marker == '[' {
                            crate::executor::markers::PROMPT_IGNORE_START
                        } else {
                            crate::executor::markers::PROMPT_IGNORE_END
                        });
                    }
                }
                Some(octal @ '0'..='7') => {
                    match read_prompt_octal(octal, &mut chars) {
                        PromptOctal::Value(value) => {
                            // GNU parse.y:6332-6337: NUL is emitted as a
                            // CTLESC/CTLNUL pair and contributes no byte to
                            // the decoded string (following text survives);
                            // every other value is the single decoded byte.
                            if value != 0 {
                                push_ansi_c_codepoint(&mut output, Some(value));
                            }
                        }
                        // GNU parse.y:6326-6329 with builtins/common.c:562
                        // read_octal: when the three-byte window is not all
                        // octal digits the escape is not decoded at all —
                        // the backslash and the first digit pass through
                        // literally and scanning resumes after the digit.
                        PromptOctal::Literal => {
                            output.push('\\');
                            output.push(octal);
                        }
                    }
                }
                Some(other) => {
                    output.push('\\');
                    output.push(other);
                }
                None => output.push('\\'),
            }
        }
        // Command substitutions preserve control bytes as owner-tagged
        // private-use code points while they pass through shell variables.
        // Prompt expansion is the byte-oriented output boundary, so restore
        // those markers before reedline or another terminal renderer sees the
        // prompt text.
        let decoded =
            crate::executor::substitution_metadata::decode_raw_byte_markers(output.as_bytes());
        String::from_utf8_lossy(&decoded).into_owned()
    }

    pub(in crate::executor) fn prompt_working_directory(&self, basename_only: bool) -> String {
        let pwd = self
            .shell_state
            .env_vars
            .get("PWD")
            .cloned()
            .unwrap_or_default();
        let rendered = if let Some(home) = self.shell_state.env_vars.get("HOME") {
            if pwd == *home {
                "~".to_string()
            } else if let Some(rest) = pwd.strip_prefix(&format!("{home}/")) {
                format!("~/{rest}")
            } else {
                pwd
            }
        } else {
            pwd
        };

        if basename_only {
            // GNU polite_directory_format (parse.y): ROOT_PATH renders as
            // itself; the basename of `/` is not the empty string.
            let base = if rendered == "/" {
                rendered
            } else {
                rendered
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(&rendered)
                    .to_string()
            };
            prompt_dirtrim(&base, &self.shell_state.env_vars)
        } else {
            prompt_dirtrim(&rendered, &self.shell_state.env_vars)
        }
    }

    pub(in crate::executor) fn prompt_job_count(&self) -> usize {
        // GNU parse.y:6594-6596 `case 'j'` -> itos(count_all_jobs());
        // jobs.c:5130 count_all_jobs counts `jobs[i] && DEADJOB(i) == 0`
        // ("all non-dead jobs"). Completed is the rubash JDEAD encoding;
        // Running and Stopped both count.
        self.shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| job.state != crate::jobs::ProcessState::Completed)
            .count()
    }

    pub(in crate::executor) fn prompt_history_number(&self) -> usize {
        // GNU parse.y prompt_history_number (parse.y:6209-6216): with no
        // history entries history_number() returns history_base (1) and the
        // value is returned unchanged, which is what a script-driven
        // ${var@P} \! sees (new-exp.tests new-exp10: 1).
        1
    }

    pub(in crate::executor) fn prompt_command_number(&self) -> usize {
        // shell.c:183 current_command_number; eval.c:178 increments it in
        // the reader_loop before each command list executes. In a script's
        // `${var@P}` the parse.y:6573 ps0/ps1/ps2 compensation does not
        // apply (decoding_prompt and ps0_prompt are both NULL), so the raw
        // counter is what GNU prints — verified: an echo on script line k
        // shows k+1 (WSL GNU 5.3.0 probes target/gapfix2/h9{a,b,c}.sh).
        self.shell_state.command_number
    }

    /// Marks the executor as running a `bash -c` command string: shell.c
    /// run_one_command never enters reader_loop, so
    /// current_command_number stays at its init 1 (WSL GNU 5.3.0 probe
    /// target/gapfix2/cc.sh). The execute_ast walk checks this before
    /// stepping the counter.
    pub fn set_command_string_mode(&mut self, enabled: bool) {
        self.command_string_mode.set(enabled);
    }

    pub fn command_string_mode(&self) -> bool {
        self.command_string_mode.get()
    }

    /// rubash#1497: arms the final reader unit of a `-c` string for
    /// tail exec replacement (see command_string_final_pending).
    /// run_source_impl consumes the arming; the grouped -c driver
    /// re-arms it per group so only the string's last group carries it.
    pub fn set_command_string_final_pending(&mut self, armed: bool) {
        self.command_string_final_pending.set(armed);
    }

    /// rubash#2332: arms the root-body line-span re-seed for the
    /// `-c` root driver call (see root_line_span_run_armed);
    /// run_source_impl consumes the transported spans while armed.
    pub fn set_root_line_span_run_armed(&mut self, armed: bool) {
        self.root_line_span_run_armed.set(armed);
    }

    pub(in crate::executor) fn prompt_time(&self, format: &str) -> String {
        crate::builtins::printf::time::format_current_time(format, &self.shell_state.env_vars)
    }

    fn decode_prompt_date_escape<I>(&self, chars: &mut std::iter::Peekable<I>) -> String
    where
        I: Iterator<Item = char>,
    {
        if chars.peek() != Some(&'{') {
            return "\\D".to_string();
        }
        chars.next();

        let mut format = String::new();
        for ch in chars.by_ref() {
            if ch == '}' {
                break;
            }
            format.push(ch);
        }
        // GNU parse.y:6390-6425 `case 'D'`: the format run ends at `}` or
        // at end of string alike — an unclosed brace still formats
        // (parse.y:6398-6400 scan stops at NUL; `c` stays 0 so add_string
        // does not re-emit `\D`). An empty timefmt becomes "%X" (locale-
        // specific current time) before the system strftime call; the
        // result is backslash-quoted for double quotes when the
        // expansion pass will run (parse.y:6430-6436). rubash#1099.
        let effective = if format.is_empty() {
            "%X"
        } else {
            format.as_str()
        };
        let rendered = self.prompt_time(effective);
        self.prompt_quote_for_expansion(&rendered)
    }

    /// parse.y:6434/6452/6533/6549/6563 — the decode outputs that carry
    /// filesystem/user/host text (`\w` `\u` `\h` `\D{}`) are run through
    /// sh_backslash_quote_for_double_quotes (lib/sh/shquote.c:312) when the
    /// second expansion pass is enabled, so their data cannot be misread as
    /// expansion syntax by that pass; the pass's dequote removes the
    /// backslashes again. With the pass off there is nothing to protect
    /// (parse.y stores the plain text) and the output is unchanged. The
    /// escaped set is slashify_in_quotes (syntax.h:26) minus newline, which
    /// shquote.c:328 exempts.
    fn prompt_quote_for_expansion(&self, text: &str) -> String {
        if !self.prompt_expansion_enabled() || !text.matches(['\\', '`', '$', '"']).any(|_| true) {
            return text.to_string();
        }
        let mut quoted = String::with_capacity(text.len() + 4);
        for ch in text.chars() {
            if matches!(ch, '\\' | '`' | '$' | '"') {
                quoted.push('\\');
            }
            quoted.push(ch);
        }
        quoted
    }

    pub(in crate::executor) fn expand_assignment_tilde(&self, value: &str) -> String {
        if value.contains('=') {
            return value.to_string();
        }
        tilde_expand::expand_assignment_value(value, &self.shell_state.env_vars)
    }

    /// rubash#2651: like [`Self::expand_assignment_tilde`], but the
    /// resolved tilde prefixes are carrier-encoded as data so the
    /// caller's second expansion walk cannot rescan them (GNU joins
    /// the tilde result as a quoted string, subst.c:11862).
    pub(in crate::executor) fn expand_assignment_tilde_protected(&self, value: &str) -> String {
        if value.contains('=') {
            return value.to_string();
        }
        tilde_expand::expand_assignment_value_protected(value, &self.shell_state.env_vars)
    }

    pub(in crate::executor) fn home_value(&self) -> String {
        tilde_expand::home_value(&self.shell_state.env_vars)
    }

    pub(in crate::executor) fn shell_option_flags(&self) -> String {
        // Order matches GNU Bash flags.c:165 shell_flags[] so `$-` output
        // agrees (`set -e -h -B` prints `ehB`, set-e3.sub `echo $-`). `i` is
        // the one table letter with no `set -o` name — flags.c:174 maps it
        // to `forced_interactive`, which shell.c:672 turns on for every
        // interactive shell (`-i` forced, or tty-detected at
        // shell.c:540-547) — so it renders from that state in its table
        // position between `h` and `k`. The state is seeded from the
        // invocation shape but change_flag can move it afterwards
        // (`set -ovi` / `set +ovi`, rubash#2961), so it must NOT be
        // read off the immutable invocation bit.
        //
        // GNU which_set_flags (flags.c:294-311) reads each letter's int
        // through the table pointer; the counterpart here is ONE read of
        // the cached option bitmap and a bit test per letter, instead of
        // 23 name-keyed probes.
        let mut bitmap = self.shell_state.env_vars.shell_option_bitmap();
        // GNU print_cmd.c:462: the PS4 expansion runs with the `x` flag
        // off, so a `$-` read from inside the prefix omits `x`
        // (rubash#1042) while every other flag — and `$-` anywhere else —
        // is unaffected.
        if self.shell_state.xtrace_suspended.get() > 0 {
            if let Some(bit) = crate::builtins::set::shell_option_bit("xtrace") {
                bitmap &= !(1u64 << bit);
            }
        }
        let mut flags = String::with_capacity(32);
        for &(flag, source) in dash_flag_sources() {
            let on = match source {
                DashFlagSource::Option(bit) => bitmap & (1u64 << bit) != 0,
                DashFlagSource::ForcedInteractive => self.shell_state.forced_interactive,
                DashFlagSource::Never => false,
            };
            if on {
                flags.push(flag);
            }
        }
        // flags.c:304-307 which_set_flags appends the invocation-only letters
        // after the option table, in this order.
        // Bash exposes `c` in `$-` while executing a command string passed
        // with `-c`; script-file and stdin execution do not set it.
        if self
            .shell_state
            .env_vars
            .contains_key("BASH_EXECUTION_STRING")
        {
            flags.push('c');
        }
        // `s` shows while the shell reads commands from stdin: explicit `-s`
        // (shell.c:928), a non-interactive shell with no script operand
        // (shell.c:780-786), or an interactive shell with no operand
        // (shell.c:787-790) — GNU's `read_from_stdin` (shell.c:301). The
        // marker is set by the stdin drivers (run_stdin_script,
        // run_interactive_stdin, run_repl) and, like the C global, is not
        // exported to child processes.
        if self
            .shell_state
            .env_vars
            .get(crate::script_driver::READ_STDIN_MARKER)
            .map(String::as_str)
            == Some("1")
        {
            flags.push('s');
        }
        flags
    }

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

fn prompt_release_version<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    let version = env_vars
        .get("BASH_VERSION")
        .cloned()
        .unwrap_or_else(bash_version_value);
    version
        .split_once('(')
        .map(|(release, _)| release.to_string())
        .unwrap_or(version)
}

fn prompt_short_version<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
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
fn prompt_dirtrim<S: BuildHasher>(name: &str, env_vars: &HashMap<String, String, S>) -> String {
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

fn prompt_terminal_basename<S: BuildHasher>(_env_vars: &HashMap<String, String, S>) -> String {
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

fn prompt_dollar<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> char {
    if env_vars.get("EUID").map(String::as_str) == Some("0") {
        '#'
    } else {
        '$'
    }
}

/// Outcome of a prompt `\nnn` escape, mirroring GNU decode_prompt_string:
/// either the escape decoded to a byte value, or the three-byte window was
/// not a valid octal number and the escape stays literal.
enum PromptOctal {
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
fn read_prompt_octal<I>(first: char, chars: &mut std::iter::Peekable<I>) -> PromptOctal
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
