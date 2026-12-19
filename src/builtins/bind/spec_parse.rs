use super::*;

/// Grammar failure of a `-x` or inputrc-form binding argument. `message`
/// is the GNU text without the `bind: ` prefix and without the shell's
/// `name: line N: ` diagnostic prefix.
///
/// The two argument channels report failures differently in GNU:
/// - `-x` (bind_keyseq_to_unix_command, bashline.c:4850) fails the
///   builtin with rc 1 under the shell's `bind: ` prefix (GNU probe:
///   `bind -x '"\C-g'` → `bash: bind: no closing `"' in "\C-g`, rc 1).
///   That is `message` alone.
/// - a plain positional goes through rl_parse_and_bind, whose errors
///   print as `readline: …` WITHOUT the shell prefix and do NOT fail the
///   builtin — bind.def:304-333 ignores the return value (GNU probes:
///   `bind '"\C-t'` → ``readline: "\C-t: no closing `"' in key binding``
///   rc 0; `bind '"\C-t"'` → ``readline: "\C-t": no key sequence
///   terminator`` rc 0). `readline_message` carries that text; the
///   caller prints it and leaves the status alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindSpecError {
    pub message: String,
    /// The quote character that never closed (no-closing errors).
    pub delimiter: Option<char>,
    /// The `readline: …` text for the plain-positional channel, when this
    /// error class reports there.
    pub readline_message: Option<String>,
}

impl BindSpecError {
    pub fn message(message: impl Into<String>) -> Self {
        BindSpecError {
            message: message.into(),
            delimiter: None,
            readline_message: None,
        }
    }
}

/// The inputrc-form binding value: an unquoted value names a readline
/// function, a quoted value is a macro (bind.def SHORT_DOC "keyseq:
/// readline-function or readline-command"; the wt100 GNU probe shows
/// `bind '"\C-t": ins-macro'` binds nothing — unknown function name,
/// silently ignored by rl_parse_and_bind — while the quoted form
/// `bind '"\C-t": "ins-macro"'` binds a macro `bind -s` lists).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingSpec {
    Function {
        name: String,
    },
    Macro {
        text: String,
    },
    /// The old-style arm's `prefix-meta` value (lib/readline/
    /// bind.c:1845): the key is bound to a whole keymap (ISKMAP),
    /// not to a function. `name` is the target keymap — the C's
    /// only producer names emacs_meta_keymap.
    Keymap {
        name: String,
    },
}

/// One parsed plain binding argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBinding {
    pub keyseq: String,
    pub spec: BindingSpec,
}

/// Port of bashline.c:4814 isolate_sequence: skip leading whitespace,
/// require `need_dquote` when told, find the closing unescaped delimiter
/// (`"`, `'`, or none), return the RAW interior plus the index just past
/// the closing quote. Callers decide which escape translation applies
/// (key sequences keep the written `\C-g` form for the host key parser;
/// macro text and whitespace-separated commands go through
/// [`unescape_macro_text`], matching rl_macro_bind's translate path at
/// bashline.c:4893-4896).
fn isolate_sequence(
    line: &str,
    start: usize,
    need_dquote: bool,
) -> Result<(String, usize), BindSpecError> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i >= bytes.len() {
        if need_dquote {
            return Err(BindSpecError {
                message: format!("{line}: first non-whitespace character is not `\"'"),
                delimiter: None,
                readline_message: None,
            });
        }
        return Err(BindSpecError {
            message: format!("{line}: missing separator"),
            delimiter: None,
            readline_message: None,
        });
    }
    let delim = matches!(bytes[i], b'"' | b'\'').then(|| bytes[i]);
    if need_dquote && delim != Some(b'"') {
        return Err(BindSpecError {
            message: format!("{line}: first non-whitespace character is not `\"'"),
            delimiter: None,
            readline_message: None,
        });
    }
    let content_start;
    if let Some(d) = delim {
        i += 1;
        content_start = i;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == d {
                break;
            }
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != d {
            return Err(BindSpecError {
                message: format!("no closing `{}' in {line}", d as char),
                delimiter: Some(d as char),
                readline_message: None,
            });
        }
        Ok((line[content_start..i].to_string(), i + 1))
    } else {
        content_start = i;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            i += 1;
        }
        Ok((line[content_start..].to_string(), i))
    }
}

/// Resolve only the delimiter escapes a stored KEY SEQUENCE keeps
/// written: `\\` → `\`, `\"` → `"`; every other sequence (including
/// `\C-g`, `\e[A`, `\M-x`) stays in written form because the host key
/// parser (reedline bridge `parse_key_sequence`) reads that form. GNU
/// translates the sequence to raw bytes for matching and renders it back
/// in this same backslash form on dump (wt100 probe: `bind -X` prints
/// `"\C-g" "echo bound-c-g"`).
pub fn unescape_keyseq(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            Some('\\') => {
                out.push('\\');
                chars.next();
            }
            Some('"') => {
                out.push('"');
                chars.next();
            }
            _ => out.push('\\'),
        }
    }
    out
}

/// readline's \-escape translation for MACRO text and translated command
/// values (rl_translate_keyseq): \n \t \r \e \a \b \f \v, `\\` and quote
/// escapes, \C-x control characters, \M- ESC meta prefixes, and octal
/// \NNN. Unknown escapes keep the backslash.
pub fn unescape_macro_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let next = *chars.peek().unwrap_or(&'\\');
        match next {
            'n' => {
                out.push('\n');
                chars.next();
            }
            't' => {
                out.push('\t');
                chars.next();
            }
            'r' => {
                out.push('\r');
                chars.next();
            }
            'e' => {
                out.push('\x1b');
                chars.next();
            }
            'a' => {
                out.push('\x07');
                chars.next();
            }
            'b' => {
                out.push('\x08');
                chars.next();
            }
            'f' => {
                out.push('\x0c');
                chars.next();
            }
            'v' => {
                out.push('\x0b');
                chars.next();
            }
            '\\' => {
                out.push('\\');
                chars.next();
            }
            '"' => {
                out.push('"');
                chars.next();
            }
            '\'' => {
                out.push('\'');
                chars.next();
            }
            'C' => {
                // \C-x: control character (rl_translate_keyseq's CTL
                // handling). \C-? is DEL.
                chars.next();
                match chars.next() {
                    Some('-') => match chars.next() {
                        Some('?') => out.push('\x7f'),
                        Some(letter) => {
                            let upper = letter.to_ascii_uppercase();
                            out.push((upper as u8 & 0x1f) as char);
                        }
                        None => {}
                    },
                    other => {
                        // Not \C-x — keep written form.
                        out.push_str("\\C");
                        if let Some(ch) = other {
                            out.push(ch);
                        }
                    }
                }
            }
            'M' => {
                // \M-x: meta prefix = ESC before x.
                chars.next();
                match chars.next() {
                    Some('-') => {
                        out.push('\x1b');
                    }
                    other => {
                        out.push_str("\\M");
                        if let Some(ch) = other {
                            out.push(ch);
                        }
                    }
                }
            }
            '0'..='7' => {
                // \NNN octal.
                let mut value: u32 = 0;
                let mut digits = 0;
                while digits < 3 {
                    match chars.peek().and_then(|c| c.to_digit(8)) {
                        Some(digit) => {
                            value = value * 8 + digit;
                            chars.next();
                            digits += 1;
                        }
                        None => break,
                    }
                }
                if let Some(byte) = char::from_u32(value) {
                    out.push(byte);
                }
            }
            _ => out.push('\\'),
        }
    }
    out
}

/// The listing form of a stored macro / `bind -x` command value:
/// _rl_untranslate_macro_value (lib/readline/bind.c:722) with
/// use_escapes = 0, which is how rl_macro_dumper (bind.c:2842) and
/// print_unix_command_map (bashline.c:4729, through the same dumper)
/// print values. Meta bytes become `\M-` + the unmeta'd character,
/// ESC becomes `\e`, other control characters become `\C-x` (the
/// lowercased UNCTRL character), DEL becomes `\C-?`, and `\` / `"`
/// are backslash-escaped — a listing line never carries a raw
/// control byte and re-parses to the stored value (rubash#2872,
/// rubash#2874). Stored text is char-oriented in rubash; characters
/// above U+00FF (only reachable as literal text, never from escape
/// translation) pass through untouched.
pub fn untranslate_macro_value(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        let mut c = ch as u32;
        if c > 0xff {
            out.push(ch);
            continue;
        }
        // META_CHAR: print \M- and continue with the unmeta'd char.
        if c & 0x80 != 0 {
            out.push_str("\\M-");
            c &= 0x7f;
        }
        if c == 0x1b {
            // ESC prints as \e, ahead of the generic control arm.
            out.push('\\');
            c = 'e' as u32;
        } else if c < 0x20 {
            // CTRL_CHAR: \C- + _rl_to_lower (UNCTRL (c)).
            out.push_str("\\C-");
            c = char::from((c + 0x40) as u8).to_ascii_lowercase() as u32;
        } else if c == 0x7f {
            // RUBOUT prints as \C-?.
            out.push_str("\\C-");
            c = '?' as u32;
        }
        if c == '\\' as u32 || c == '"' as u32 {
            out.push('\\');
        }
        out.push(char::from_u32(c).unwrap_or(ch));
    }
    out
}

/// Parse a `bind -x` argument: `"keyseq"[:|ws]["']command["']`
/// (bashline.c:4850 bind_keyseq_to_unix_command). The keyseq MUST be
/// double-quoted; colon or whitespace separates it from the command.
/// Colon separator stores the command verbatim (rl_generic_bind);
/// whitespace separator requires the command to be quoted and gets the
/// readline escape translation (rl_macro_bind path, translate=true at
/// bashline.c:4893-4896).
pub fn parse_unix_command_spec(line: &str) -> Result<(String, String), BindSpecError> {
    let (keyseq_raw, mut i) = isolate_sequence(line, 0, true)?;
    let keyseq = unescape_keyseq(&keyseq_raw);
    // Scan forward to the separator: colon or whitespace
    // (bashline.c:4877-4879).
    let bytes = line.as_bytes();
    while i < bytes.len() && bytes[i] != b':' && bytes[i] != b' ' && bytes[i] != b'\t' {
        i += 1;
    }
    if i >= bytes.len() {
        return Err(BindSpecError {
            message: format!("{line}: missing separator"),
            delimiter: None,
            readline_message: None,
        });
    }
    if bytes[i] == b':' {
        // Colon separator: the command is stored verbatim
        // (rl_generic_bind, bashline.c:4898-4900).
        let (command, _) = isolate_sequence(line, i + 1, false)?;
        Ok((keyseq, command))
    } else {
        // Whitespace separator: command must be quoted and gets the
        // readline escape translation (rl_macro_bind path,
        // bashline.c:4893-4896).
        let (command_raw, _) = isolate_sequence(line, i, true)?;
        Ok((keyseq, unescape_macro_text(&command_raw)))
    }
}

/// Parse a plain inputrc-form binding argument `"keyseq": value`
/// (rl_parse_and_bind). Quoted value → macro; unquoted value → function
/// name (GNU: `bind '"\C-t": ins-macro'` binds nothing — an unknown
/// function name is silently dropped; see wt100 probe). Returns None
/// when the argument is not this form (non-quote, non-`set` text —
/// rl_parse_and_bind ignores it silently, GNU probe `bind 'ls -l'` rc 0).
///
/// Failures carry `readline_message` (see [`BindSpecError`]): GNU shapes
/// from the wt100-era probes — ``"\C-t: no closing `"' in key binding``,
/// `"\C-t": no key sequence terminator`, `` `'ins': missing closing
/// quote for macro `` — printed after `readline: ` with no effect on
/// status.
pub fn parse_binding_line(line: &str) -> Option<Result<ParsedBinding, BindSpecError>> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('"') {
        return None;
    }
    let (keyseq_raw, mut i) = match isolate_sequence(line, 0, true) {
        Ok(parsed) => parsed,
        Err(err) => {
            let readline_message = err
                .delimiter
                .map(|delimiter| format!("{line}: no closing `{delimiter}' in key binding"));
            return Some(Err(BindSpecError {
                message: err.message,
                delimiter: err.delimiter,
                readline_message,
            }));
        }
    };
    let keyseq = unescape_keyseq(&keyseq_raw);
    let bytes = line.as_bytes();
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b':' {
        i += 1;
    }
    // Quoted value → macro (rl_parse_and_bind's ISMACR path); anything
    // else is a function name, taken verbatim to end of line.
    let mut probe = i;
    while probe < bytes.len() && (bytes[probe] == b' ' || bytes[probe] == b'\t') {
        probe += 1;
    }
    if probe < bytes.len() && (bytes[probe] == b'"' || bytes[probe] == b'\'') {
        let macro_text_start = probe;
        // isolate_sequence auto-detects the quote character (GNU passes
        // need_dquote=0 here; either quote works as the macro delimiter).
        let (text_raw, _) = match isolate_sequence(line, i, false) {
            Ok(parsed) => parsed,
            Err(err) => {
                let readline_message = if err.delimiter.is_some() {
                    // bind.c:1731: `` `%s': missing closing quote for
                    // macro `` — %s is the function text from its
                    // opening quote (rubash#2873: the backtick /
                    // apostrophe frame was missing here).
                    Some(format!(
                        "`{}': missing closing quote for macro",
                        line[macro_text_start..].trim_end()
                    ))
                } else {
                    None
                };
                return Some(Err(BindSpecError {
                    message: err.message,
                    delimiter: err.delimiter,
                    readline_message,
                }));
            }
        };
        Some(Ok(ParsedBinding {
            keyseq,
            spec: BindingSpec::Macro {
                text: unescape_macro_text(&text_raw),
            },
        }))
    } else {
        let (name, _) = match isolate_sequence(line, i, false) {
            Ok(parsed) => parsed,
            Err(err) => {
                // The keyseq closed but no `: value` followed — GNU
                // readline: `"\C-t": no key sequence terminator`.
                let readline_message = (err.message.ends_with("missing separator"))
                    .then(|| format!("{line}: no key sequence terminator"));
                return Some(Err(BindSpecError {
                    message: err.message,
                    delimiter: None,
                    readline_message,
                }));
            }
        };
        Some(Ok(ParsedBinding {
            keyseq,
            spec: BindingSpec::Function { name },
        }))
    }
}

/// True when `name` is in the supported function table.
pub fn is_known_function(name: &str) -> bool {
    READLINE_FUNCTIONS.contains(&name)
}

/// `bind` usage text (builtins/bind.def SHORT_DOC).
pub fn usage_line() -> &'static str {
    "bind: usage: bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]"
}

/// Write the usage line (bind.def default: builtin_usage → EX_USAGE).
pub fn write_usage<E>(stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    writeln!(stderr, "{}", usage_line())
}

/// `bind -X` line: `"\C-g" "command"` (print_unix_command,
/// bashline.c:4720-4727, readable form). The command value is
/// untranslated first — print_unix_command_map prints through
/// rl_macro_dumper, whose values pass _rl_untranslate_macro_value
/// (rubash#2874).
pub fn format_unix_command_readable(keyseq: &str, command: &str) -> String {
    format!("\"{keyseq}\" \"{}\"", untranslate_macro_value(command))
}

/// `bind -s` line: `"\C-t": "ins-macro"` (rl_macro_dumper readable;
/// the value is untranslated, rubash#2872).
pub fn format_macro_readable(keyseq: &str, text: &str) -> String {
    format!("\"{keyseq}\": \"{}\"", untranslate_macro_value(text))
}

/// `bind -S` line: `\C-t outputs ins-macro` (GNU probe; rl_macro_dumper
/// plain form; the value is untranslated, rubash#2872).
pub fn format_macro_plain(keyseq: &str, text: &str) -> String {
    format!("{keyseq} outputs {}", untranslate_macro_value(text))
}

/// `bind -p` line: `"\C-a": beginning-of-line` (rl_function_dumper(1)).
pub fn format_function_readable(keyseq: &str, name: &str) -> String {
    format!("\"{keyseq}\": {name}")
}

/// `bind -v` line: `set completion-ignore-case on`
/// (rl_variable_dumper(1) readable form; WSL GNU 5.3 probe).
pub fn format_variable_readable(name: &str, value: &str) -> String {
    format!("set {name} {value}")
}

/// `bind -V` line: ``completion-ignore-case is set to `off'``
/// (rl_variable_dumper(0) plain form; WSL GNU 5.3 probe).
pub fn format_variable_plain(name: &str, value: &str) -> String {
    format!("{name} is set to `{value}'")
}

/// `bind -P` line (rl_print_keybinding, print_readably = 0): at most
/// five sequences, `, ...` when truncated, `.` only when the list is
/// complete: `abort can be found on "\C-g", "\C-x\C-g".`
pub fn format_function_plain(name: &str, keyseqs: &[String]) -> String {
    let quoted: Vec<String> = keyseqs
        .iter()
        .take(5)
        .map(|seq| format!("\"{seq}\""))
        .collect();
    if keyseqs.len() > 5 {
        format!("{name} can be found on {}, ...", quoted.join(", "))
    } else {
        format!("{name} can be found on {}.", quoted.join(", "))
    }
}

/// `bind -P` line for a function with no bindings in the dumped keymap
/// (rl_print_keybinding, print_readably = 0, no invokers): NO trailing
/// period, unlike the `-q` form.
pub fn format_function_plain_unbound(name: &str) -> String {
    format!("{name} is not bound to any keys")
}

/// `bind -p` comment line for a function with no bindings in the dumped
/// keymap (rl_print_keybinding, print_readably = 1, no invokers).
pub fn format_function_readable_unbound(name: &str) -> String {
    format!("# {name} (not bound)")
}

/// `bind -q` positive answer (query_bindings, bind.def:344-367): at most
/// five key sequences, `...` when truncated.
pub fn format_query(name: &str, keyseqs: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let shown = keyseqs.len().min(5);
    for seq in keyseqs.iter().take(shown) {
        parts.push(format!("\"{seq}\""));
    }
    let mut out = format!("{name} can be invoked via ");
    if keyseqs.len() > shown {
        out.push_str(&parts.join(", "));
        out.push_str(", ...");
    } else {
        out.push_str(&parts.join(", "));
        out.push('.');
    }
    out
}

/// `bind -q` negative answer: `NAME is not bound to any keys.`
pub fn format_query_unbound(name: &str) -> String {
    format!("{name} is not bound to any keys.")
}

/// ``bind: `NAME': unknown function name`` (bind.def:351).
pub fn format_unknown_function(name: &str) -> String {
    format!("`{name}': unknown function name")
}

/// ``bind: `NAME': invalid keymap name`` (bind.def:255).
pub fn format_invalid_keymap(name: &str) -> String {
    format!("`{name}': invalid keymap name")
}

/// `bind: FILE: cannot read: ERRNO` (bind.def:274-276).
pub fn format_cannot_read(file: &str, reason: &str) -> String {
    format!("{file}: cannot read: {reason}")
}

/// rl_parse_and_bind's diagnostics for a NON-quoted, non-`set`
/// positional spec (lib/readline/bind.c:1594): the core text after
/// `readline: ` when GNU reports the spec instead of silently
/// dropping it, `None` for the shapes GNU absorbs without a word
/// (rubash#2873).
///
/// GNU scans the spec for a `:`, space or tab separator (bind.c:1632):
/// - a spec whose first character IS the separator has no key
///   sequence at all (the scan stops at index 0):
///   `` `<spec>': invalid key binding: missing key sequence ``
///   (bind.c:1637);
/// - a spec with no separator anywhere never reaches a value
///   (foundsep == 0): `<spec>: no key sequence terminator`
///   (bind.c:1754).
///
/// Anything else — empty text, a `#` comment, or a separator-carrying
/// old-style spec (`bind 'ls -l'`) — parses on without a diagnostic.
/// Leading whitespace is skipped before all of this (bind.c:1599),
/// so the diagnostic names the stripped spec.
pub fn unquoted_spec_diagnostic(arg: &str) -> Option<String> {
    let stripped = arg.trim_start();
    if stripped.is_empty() || stripped.starts_with('#') {
        return None;
    }
    if stripped.starts_with(':') {
        return Some(format!(
            "`{stripped}': invalid key binding: missing key sequence"
        ));
    }
    if !stripped.contains([':', ' ', '\t']) {
        return Some(format!("{stripped}: no key sequence terminator"));
    }
    None
}

/// Parse one positional binding argument. `bind -x` values arrive through
/// [`parse_unix_command_spec`]; this handles the plain inputrc form.
pub fn parse_positional_binding(arg: &str) -> Result<ParsedBinding, BindSpecError> {
    match parse_binding_line(arg) {
        Some(Ok(parsed)) => Ok(parsed),
        Some(Err(err)) => Err(err),
        None => Err(BindSpecError::message(format!("{arg}: missing separator"))),
    }
}

/// What rl_parse_and_bind does with one non-quoted, non-`set`
/// positional spec — the old-style keyname arm (lib/readline/
/// bind.c:1594). The quoted form is [`parse_binding_line`]'s; this
/// covers everything else that reaches the arm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OldStyleSpec {
    /// Absorbed without a word: empty text, a `#` comment, or an
    /// equivalency (`key:=value` — bind.c:1759 returns at once).
    Silent,
    /// The core text GNU reports after `readline: `; the builtin
    /// still succeeds (bind.def:308-312 ignores the return value).
    Diagnostic(String),
    /// A binding to register in the current keymap.
    Bind(ParsedBinding),
}

/// glean_key_from_name (lib/readline/bind.c:2387): the name_key_alist
/// names (bind.c:2371) match case-insensitively; anything else
/// gleans as its first byte (an empty name gleans as NUL).
fn glean_key_from_name(kname: &str) -> u32 {
    const NAME_KEY_ALIST: [(&str, u32); 11] = [
        ("DEL", 0x7f),
        ("ESC", 0x1b),
        ("Escape", 0x1b),
        ("LFD", 0x0a),
        ("Newline", 0x0a),
        ("RET", 0x0d),
        ("Return", 0x0d),
        ("Rubout", 0x7f),
        ("SPC", 0x20),
        ("Space", 0x20),
        ("Tab", 0x09),
    ];
    for (name, value) in NAME_KEY_ALIST {
        if kname.eq_ignore_ascii_case(name) {
            return value;
        }
    }
    kname.as_bytes().first().map_or(0, |byte| u32::from(*byte))
}

/// substring_member_of_array (lib/readline/bind.c:3087): any member
/// found in the string by _rl_strindex, which compares
/// case-insensitively (lib/readline/util.c:274).
fn substring_member_of_array(string: &str, array: &[&str]) -> bool {
    let haystack = string.to_ascii_lowercase();
    array
        .iter()
        .any(|member| haystack.contains(&member.to_ascii_lowercase()))
}

/// _rl_skip_to_delim (lib/readline/bind.c:1562): the index of the
/// delimiter, with backslash quoting the next character; `None`
/// when the string ends first.
fn skip_to_delim(bytes: &[u8], start: usize, delim: u8) -> Option<usize> {
    let mut i = start;
    let mut passc = false;
    while i < bytes.len() {
        let c = bytes[i];
        if passc {
            passc = false;
        } else if c == b'\\' {
            passc = true;
        } else if c == delim {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The stored (written) sequence for one old-style key value.
/// rl_bind_key (lib/readline/bind.c:140) routes a META key into the
/// ESC prefix map, so a meta binding's sequence is `\e` plus the
/// unmeta'd key's spelling; a plain key spells itself. Single-key
/// spellings follow the default tables' conventions: `\C-t`,
/// `\C-?` for DEL, `\e` for ESC, `\\` and `\"` escaped.
fn old_style_keyseq(key: u32) -> String {
    if key & 0x80 != 0 {
        let mut seq = String::from("\\e");
        seq.push_str(&old_style_single_keyseq(key & 0x7f));
        seq
    } else {
        old_style_single_keyseq(key)
    }
}

/// The stored (written) sequence for the prefix-meta arm's key.
/// rl_generic_bind receives the sequence built from the RAW key
/// byte (bind.c:1850 passes the one-byte string), bypassing
/// rl_bind_key's ESC-prefix routing of META keys, so a key below
/// 0x80 spells as usual while a META key keeps its raw byte —
/// which the dumpers spell in the \ooo form (GNU probe:
/// `bind 'Meta-t: prefix-meta'` puts the meta map under "\364",
/// not under "\et").
fn old_style_keymap_keyseq(key: u32) -> String {
    if key < 0x80 {
        old_style_single_keyseq(key)
    } else {
        format!("\\{:03o}", key & 0xff)
    }
}

fn old_style_single_keyseq(key: u32) -> String {
    match key {
        0x1b => "\\e".to_string(),
        0x00..=0x1f => {
            // \C- + the UNCTRL character, lowercased — the
            // untranslate convention of bind.c:722 (rubash#2872).
            let unctrl = char::from((key + 0x40) as u8).to_ascii_lowercase();
            format!("\\C-{unctrl}")
        }
        0x7f => "\\C-?".to_string(),
        _ => match char::from_u32(key) {
            Some('\\') => "\\\\".to_string(),
            Some('"') => "\\\"".to_string(),
            Some(ch) => ch.to_string(),
            None => String::new(),
        },
    }
}

/// rl_parse_and_bind for a non-quoted, non-`set` spec: the
/// separator scan and value isolation of bind.c:1632-1752, then the
/// old-style arm of bind.c:1803-1856 (rubash#2914 — this arm was
/// missing, so `bind 'Control-t: undo'` was silently dropped and
/// `bind 'backward-char '` never diagnosed). The separator-scan
/// diagnostics (missing key sequence / no key sequence terminator)
/// are classified by [`unquoted_spec_diagnostic`]; the `set` arm is
/// the caller's ([`strip_set_keyword`]).
pub fn parse_old_style_binding(arg: &str) -> OldStyleSpec {
    if let Some(diagnostic) = unquoted_spec_diagnostic(arg) {
        return OldStyleSpec::Diagnostic(diagnostic);
    }
    let stripped = arg.trim_start();
    if stripped.is_empty() || stripped.starts_with('#') || stripped.starts_with('"') {
        // `"`-leading specs are the new-style branch's
        // (parse_binding_line); the caller routes them there.
        return OldStyleSpec::Silent;
    }
    let bytes = stripped.as_bytes();
    // Separator scan (bind.c:1637): guaranteed to stop in bounds —
    // the diagnostic stage has already reported the specs with no
    // separator and the ones starting with one.
    let mut sep = 0;
    while bytes[sep] != b':' && bytes[sep] != b' ' && bytes[sep] != b'\t' {
        sep += 1;
    }
    let token = &stripped[..sep];
    let equivalency = bytes[sep] == b':' && bytes.get(sep + 1) == Some(&b'=');
    let mut i = sep + 1;
    if equivalency {
        i += 1;
    }
    // Isolate the value (bind.c:1715-1752): skip whitespace; a
    // quoted value is a macro, skipped to its closing delimiter.
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let funname_start = i;
    let quoted_value = matches!(bytes.get(i), Some(b'\'') | Some(b'"'));
    let funname_end = if quoted_value {
        match skip_to_delim(bytes, i + 1, bytes[i]) {
            Some(close) => close + 1,
            None => {
                return OldStyleSpec::Diagnostic(format!(
                    "`{}': missing closing quote for macro",
                    stripped[funname_start..].trim_end()
                ));
            }
        }
    } else {
        let mut end = i;
        while end < bytes.len() && bytes[end] != b' ' && bytes[end] != b'\t' {
            end += 1;
        }
        end
    };
    let funname = &stripped[funname_start..funname_end];
    if equivalency {
        return OldStyleSpec::Silent;
    }
    // The old-style arm (bind.c:1803-1856): the keyname is the part
    // of the token after its last `-`.
    let kname = match token.rfind('-') {
        Some(at) => &token[at + 1..],
        None => token,
    };
    let mut key = glean_key_from_name(kname);
    let mut foundmod = false;
    if substring_member_of_array(token, &["Control-", "C-", "CTRL-"]) {
        // key = CTRL (_rl_to_upper (key)) — chardefs.h:60.
        if (b'a' as u32..=b'z' as u32).contains(&key) {
            key -= 32;
        }
        key &= 0x1f;
        foundmod = true;
    }
    if substring_member_of_array(token, &["Meta", "M-"]) {
        key |= 0x80; // META (key) — chardefs.h:61.
        foundmod = true;
    }
    if !foundmod && kname != token {
        return OldStyleSpec::Diagnostic(format!("{token}: unknown key modifier"));
    }
    let keyseq = old_style_keyseq(key);
    if quoted_value {
        // rl_macro_bind (bind.c:1834-1843): strip the delimiters —
        // the closing one only when it matches the opening — and
        // translate the text's escapes, as the new-style macro path
        // stores them.
        let delim = funname.as_bytes()[0];
        let mut interior = &funname[1..];
        if interior.as_bytes().last() == Some(&delim) {
            interior = &interior[..interior.len() - 1];
        }
        return OldStyleSpec::Bind(ParsedBinding {
            keyseq,
            spec: BindingSpec::Macro {
                text: unescape_macro_text(interior),
            },
        });
    }
    if funname.eq_ignore_ascii_case("prefix-meta") {
        // PREFIX_META_HACK (bind.c:1845-1855): the one name the C
        // intercepts before rl_named_function — the key is bound
        // to the emacs-meta KEYMAP (ISKMAP), with the raw-byte
        // sequence (old_style_keymap_keyseq), not through
        // rl_bind_key (rubash#2923).
        return OldStyleSpec::Bind(ParsedBinding {
            keyseq: old_style_keymap_keyseq(key),
            spec: BindingSpec::Keymap {
                name: "emacs-meta".to_string(),
            },
        });
    }
    // rl_bind_key (key, rl_named_function (funname)) (bind.c:1856):
    // an unknown name binds a NULL slot, which the registry
    // reproduces by storing the name verbatim — it shadows the
    // key's default binding and is never listed.
    OldStyleSpec::Bind(ParsedBinding {
        keyseq,
        spec: BindingSpec::Function {
            name: funname.to_string(),
        },
    })
}
