use super::*;
use std::hash::BuildHasher;

mod xtrace_and_flags;

pub(in crate::executor) use xtrace_and_flags::{
    dash_flag_sources, decode_prompt_transport, strip_prompt_ignore_markers, DashFlagSource,
};
use xtrace_and_flags::{
    prompt_dirtrim, prompt_dollar, prompt_release_version, prompt_short_version,
    prompt_terminal_basename, read_prompt_octal, PromptOctal,
};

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
/// parse.y:6434/6452/6533/6549/6563 — append `text` to `output`, applying
/// `sh_backslash_quote_for_double_quotes` (lib/sh/shquote.c:312) when the
/// second expansion pass is enabled (`quote == true`).
fn push_prompt_quoted(output: &mut String, text: &str, quote: bool) {
    if !quote
        || !text
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, b'\\' | b'`' | b'$' | b'"'))
    {
        output.push_str(text);
        return;
    }
    output.reserve(text.len() + 4);
    for ch in text.chars() {
        if matches!(ch, '\\' | '`' | '$' | '"') {
            output.push('\\');
        }
        output.push(ch);
    }
}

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
        let posix_mode = self.posix_mode_enabled();
        let prompt_expand = self.prompt_expansion_enabled();
        let mut output = String::with_capacity(value.len() + 32);
        let mut chars = value.chars().peekable();
        while let Some(ch) = chars.next() {
            // GNU parse.y:6269-6288: in POSIX mode a bare `!' expands to the
            // prompt history number and `!!' is a literal `!'. This runs
            // before the backslash switch, so it covers unescaped `!' too.
            if posix_mode && ch == '!' {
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
                Some('D') => {
                    self.push_prompt_date_escape(&mut chars, &mut output, prompt_expand);
                }
                Some('u') => {
                    push_prompt_quoted(&mut output, prompt_username_str(), prompt_expand);
                }
                Some('h') => {
                    let host = prompt_hostname_cow(&self.shell_state.env_vars, false);
                    push_prompt_quoted(&mut output, &host, prompt_expand);
                }
                Some('H') => {
                    let host = prompt_hostname_cow(&self.shell_state.env_vars, true);
                    push_prompt_quoted(&mut output, &host, prompt_expand);
                }
                Some('w') => {
                    self.push_prompt_working_directory(false, &mut output, prompt_expand);
                }
                Some('W') => {
                    self.push_prompt_working_directory(true, &mut output, prompt_expand);
                }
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
                    if prompt_expand && !self.running_as_root() {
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
        if output.is_ascii() {
            return output;
        }
        let decoded =
            crate::executor::substitution_metadata::decode_raw_byte_markers(output.as_bytes());
        String::from_utf8_lossy(&decoded).into_owned()
    }

    fn push_prompt_working_directory(&self, basename_only: bool, output: &mut String, quote: bool) {
        if !self.shell_state.env_vars.contains_key("PROMPT_DIRTRIM") {
            let pwd = self
                .shell_state
                .env_vars
                .get("PWD")
                .map(String::as_str)
                .unwrap_or("");
            let home = self.shell_state.env_vars.get("HOME").map(String::as_str);
            if !basename_only {
                if let Some(home) = home {
                    if pwd == home {
                        push_prompt_quoted(output, "~", quote);
                        return;
                    }
                    if let Some(rest) = pwd.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
                        output.push('~');
                        output.push('/');
                        push_prompt_quoted(output, rest, quote);
                        return;
                    }
                }
                push_prompt_quoted(output, pwd, quote);
                return;
            }
        }
        let rendered = self.prompt_working_directory(basename_only);
        push_prompt_quoted(output, &rendered, quote);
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

    fn push_prompt_date_escape<I>(
        &self,
        chars: &mut std::iter::Peekable<I>,
        output: &mut String,
        quote: bool,
    ) where
        I: Iterator<Item = char>,
    {
        if chars.peek() != Some(&'{') {
            output.push_str("\\D");
            return;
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
        push_prompt_quoted(output, &rendered, quote);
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
}
