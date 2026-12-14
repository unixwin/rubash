use super::*;

/// Strip the `set` keyword of a variable-assignment line; `None` when
/// the line is not one. rl_parse_and_bind scans the first token up to
/// a `:`, space or tab (lib/readline/bind.c:1637) and compares it
/// against `set` case-insensitively (bind.c:1658), so the token may
/// be terminated by a colon as well as by whitespace —
/// `set: completion-ignore-case on` is a variable assignment whose
/// variable is the next word, exactly like the spaced form
/// (rubash#2915). Returns the text after the separator; a bare `set`
/// with no separator at all is not an assignment here (the caller
/// reports its empty variable name itself).
pub fn strip_set_keyword(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let sep = trimmed.find([':', ' ', '\t'])?;
    if trimmed[..sep].eq_ignore_ascii_case("set") {
        Some(&trimmed[sep + 1..])
    } else {
        None
    }
}

/// The environment an inputrc file's conditionals evaluate against:
/// `$if term=VALUE` compares `$TERM` verbatim (case-sensitively — GNU
/// probe: `$if term=XTERM` does not match TERM=xterm) and `$if mode=VALUE`
/// compares the current editing mode (`set editing-mode` lines earlier in
/// the same file update it for later conditionals — GNU probe: a
/// `mode=vi` block after `set editing-mode vi` applies). A bare
/// `$if word` or unknown key is an error whose block never applies
/// (GNU probe: `readline: ...: equality comparison operator expected,
/// found `end-of-line'`).
#[derive(Debug, Clone, Default)]
pub struct InputrcEnv<'a> {
    pub term: Option<&'a str>,
    pub editing_mode: Option<&'a str>,
}

/// One `readline: ...` diagnostic from parsing. `file` is the file the
/// line came from ($include files carry their own name), `line` its
/// 1-based number, and `core` the message body GNU prints after the
/// `file: line N: ` middle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputrcDiagnostic {
    pub file: String,
    pub line: usize,
    pub core: String,
}

/// Everything one inputrc parse produced, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputrcParsed {
    /// `"keyseq": value` bindings from active regions.
    pub bindings: Vec<(String, BindingSpec)>,
    /// The keymap each `bindings` entry was parsed under, parallel to
    /// `bindings`: `Some(name)` once the file itself moved the keymap
    /// (an in-file `set editing-mode` / `set keymap` — sv_editmode,
    /// lib/readline/bind.c:2092-2110, moves `_rl_keymap` at the moment
    /// the set line runs, so a later binding belongs to the new map);
    /// `None` for entries parsed before any in-file move, which belong
    /// to the keymap current when the file started (the caller's map).
    pub binding_keymaps: Vec<Option<String>>,
    /// Validated `set NAME VALUE` lines (value normalized the way
    /// [`apply_readline_variable`] normalizes; `editing-mode` normalized
    /// lowercase).
    pub variables: Vec<(String, String)>,
    pub diagnostics: Vec<InputrcDiagnostic>,
}

/// Parse an inputrc body (`bind -f` / the startup ~/.inputrc read):
/// bindings, `set NAME VALUE` variables, `$include FILE`, and
/// `$if term=…/mode=…` / `$else` / `$endif` conditionals (nesting
/// supported; a `$if`-family line is recognized even inside inactive
/// regions so its `$endif` still matches). `load` fetches `$include`
/// content — a missing include is silently skipped (GNU probe:
/// `bind -f` over a file with `$include nope.rc` proceeds, rc 0).
pub fn parse_inputrc_with_env(
    text: &str,
    file: &str,
    env: &InputrcEnv,
    load: &mut dyn FnMut(&str) -> Option<String>,
) -> InputrcParsed {
    let mut state = InputrcParseState {
        result: InputrcParsed::default(),
        env: env.clone(),
        file: file.to_string(),
        // GNU/readline caps conditional nesting (INIT_NEST_DEPTH 10 in
        // readline's encapsulations); deeper `$if`s are ignored.
        conditionals: Vec::new(),
        include_depth: 0,
        keymap: None,
    };
    state.parse_text(text, load);
    state.result
}

struct InputrcParseState<'a> {
    result: InputrcParsed,
    env: InputrcEnv<'a>,
    file: String,
    conditionals: Vec<ConditionalRegion>,
    include_depth: u8,
    /// The keymap the file itself has selected so far (`set
    /// editing-mode` / `set keymap`), in `keymap`-variable spelling;
    /// `None` until the file moves it — bindings parsed before that
    /// belong to the caller's starting keymap.
    keymap: Option<String>,
}

#[derive(Clone, Copy)]
struct ConditionalRegion {
    /// Whether lines in this region are active.
    active: bool,
    /// Whether any branch of this region has already been active (an
    /// `$else` is only active when no earlier branch was).
    taken: bool,
}

impl<'a> InputrcParseState<'a> {
    fn active(&self) -> bool {
        self.conditionals.iter().all(|region| region.active)
    }

    fn diagnostic(&mut self, line: usize, core: String) {
        self.result.diagnostics.push(InputrcDiagnostic {
            file: self.file.clone(),
            line,
            core,
        });
    }

    fn parse_text(&mut self, text: &str, load: &mut dyn FnMut(&str) -> Option<String>) {
        for (index, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            let number = index + 1;
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(rest) = line.strip_prefix('$') {
                self.parse_directive(rest.trim(), number, load);
                continue;
            }
            if !self.active() {
                continue;
            }
            if let Some(rest) = strip_set_keyword(line) {
                self.parse_set_line(rest, number);
                continue;
            }
            match parse_binding_line(line) {
                Some(Ok(parsed)) => {
                    self.result.bindings.push((parsed.keyseq, parsed.spec));
                    self.result.binding_keymaps.push(self.keymap.clone());
                }
                // rl_parse_and_bind errors do not fail the bind builtin
                // (bind.def:304-333 ignores the return value; GNU probe:
                // `bind '"\C-t'` prints
                // `readline: "\C-t: no closing `"' in key binding`, rc 0).
                Some(Err(_)) => {}
                // A line the quoted parser does not claim is an
                // old-style keyname line for rl_parse_and_bind's
                // other arm (bind.c:1594): _rl_read_init_file feeds
                // every line to the same parser, so route it through
                // parse_old_style_binding like the positional `bind`
                // argument (rubash#2924 — these lines were silently
                // dropped, bindings and diagnostics alike).
                None => match parse_old_style_binding(line) {
                    OldStyleSpec::Bind(parsed) => {
                        self.result.bindings.push((parsed.keyseq, parsed.spec));
                        self.result.binding_keymaps.push(self.keymap.clone());
                    }
                    OldStyleSpec::Diagnostic(core) => self.diagnostic(number, core),
                    OldStyleSpec::Silent => {}
                },
            }
        }
    }

    fn parse_directive(
        &mut self,
        rest: &str,
        number: usize,
        load: &mut dyn FnMut(&str) -> Option<String>,
    ) {
        if let Some(condition) = rest.strip_prefix("if") {
            let condition = condition.trim();
            let active = if let Some((key, value)) = condition.split_once('=') {
                match key.trim() {
                    // `$if term=…` compares $TERM verbatim (case
                    // sensitive, GNU probe: XTERM ≠ xterm).
                    "term" => self.env.term == Some(value),
                    // `$if mode=…` compares the CURRENT editing mode:
                    // unset means emacs — readline's default editing
                    // mode (the variable table's own default, and
                    // the oracle: a bare `$if mode=emacs` block
                    // applies with no `set` line at all, rubash#2924).
                    // A `set editing-mode` earlier in the file
                    // already updated env.editing_mode (GNU probe:
                    // the mode=vi block after `set editing-mode vi`
                    // applies).
                    "mode" => self.env.editing_mode.unwrap_or("emacs") == value,
                    _ => false,
                }
            } else {
                self.diagnostic(
                    number,
                    "equality comparison operator expected, found `end-of-line'".to_string(),
                );
                false
            };
            self.conditionals.push(ConditionalRegion {
                active,
                taken: active,
            });
            return;
        }
        if rest == "else" {
            if let Some(region) = self.conditionals.last_mut() {
                region.active = !region.taken;
                region.taken |= region.active;
            }
            return;
        }
        if rest == "endif" {
            self.conditionals.pop();
            return;
        }
        if let Some(name) = rest.strip_prefix("include") {
            let name = name.trim();
            if self.active() && self.include_depth < 10 {
                if let Some(content) = load(name) {
                    let saved_file = std::mem::replace(&mut self.file, name.to_string());
                    self.include_depth += 1;
                    self.parse_text(&content, load);
                    self.include_depth -= 1;
                    self.file = saved_file;
                }
            }
        }
    }

    fn parse_set_line(&mut self, rest: &str, number: usize) {
        let rest = rest.trim_start();
        let mut parts = rest.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or_default().trim();
        let value = parts.next().unwrap_or_default().trim();
        if name.is_empty() {
            return;
        }
        // Validate against the variable table now (the diagnostics carry
        // the file:line position GNU reports), store the normalized pair.
        let mut scratch: Vec<(String, String)> = Vec::new();
        let (outcome, editing_mode) = apply_readline_variable(&mut scratch, name, value);
        match outcome {
            SetVariableOutcome::Applied => {
                for (stored, normalized) in &scratch {
                    store_variable(&mut self.result.variables, stored, normalized);
                    if stored == "keymap" {
                        // The `editing-mode` and `keymap` setters both
                        // store a `keymap` row, and both move the live
                        // keymap at this point in the file (sv_editmode
                        // / the keymap setter, lib/readline/bind.c:
                        // 2092-2110): later bindings belong to it.
                        self.keymap = Some(normalized.clone());
                    }
                }
                if let Some((mode_name, mode_value)) = editing_mode {
                    // Later `mode=` conditionals in this file see the new
                    // mode (GNU probe).
                    if mode_name == "editing-mode" {
                        self.env.editing_mode = Some(mode_value);
                    }
                }
            }
            SetVariableOutcome::UnknownVariable => {
                self.diagnostic(number, format!("{name}: unknown variable name"))
            }
            SetVariableOutcome::CouldNotSetValue => {
                self.diagnostic(number, format!("{name}: could not set value to `{value}'"))
            }
        }
    }
}

/// Parse an inputrc file body (`bind -f`): returns the keyseq bindings
/// and the `set editing-mode` value. Compatibility wrapper over
/// [`parse_inputrc_with_env`] with no term and no include loading.
pub fn parse_inputrc(text: &str) -> (Vec<(String, BindingSpec)>, Option<String>) {
    let parsed = parse_inputrc_with_env(text, "", &InputrcEnv::default(), &mut |_| None);
    (
        parsed.bindings,
        parsed
            .variables
            .iter()
            .find(|(name, _)| name == "editing-mode")
            .map(|(_, value)| value.clone()),
    )
}
