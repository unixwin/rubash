use super::READLINE_VARIABLE_DEFAULTS;

/// How one `set NAME VALUE` resolved against the readline variable table
/// (readline bind.c rl_variable_bind):
/// - [`SetVariableOutcome::Applied`] — stored (booleans normalize
///   non-`on` values to `off` and numbers non-numeric text to `0`
///   silently, GNU probes: `set completion-ignore-case maybe` → `off`,
///   `set keyseq-timeout abc` → `0`).
/// - [`SetVariableOutcome::UnknownVariable`] — GNU prints
///   ``readline: NAME: unknown variable name`` (probe) and continues.
/// - [`SetVariableOutcome::CouldNotSetValue`] — the variables whose
///   readline setter validates the value reject loudly:
///   ``readline: NAME: could not set value to `bogus'`` (bind.c:2073),
///   variable unchanged. Those are `editing-mode` (sv_editmode),
///   `bell-style` (sv_bell_style, bind.c:2227) and `keymap`
///   (sv_keymap, bind.c:2185) — rubash#2871.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetVariableOutcome {
    Applied,
    UnknownVariable,
    CouldNotSetValue,
}

/// Apply `set NAME VALUE` to a `bind -v` variable table (name → value, in
/// [`READLINE_VARIABLE_DEFAULTS`] order). Returns the outcome plus the
/// normalized value/keymap a caller may need to mirror (editing-mode
/// lowercases and switches `keymap`; GNU probe: `set editing-mode VI`
/// stores `vi` and `set editing-mode vi` stores `keymap vi-insert`).
pub fn apply_readline_variable(
    variables: &mut Vec<(String, String)>,
    name: &str,
    value: &str,
) -> (SetVariableOutcome, Option<(&'static str, &'static str)>) {
    let Some((canonical, kind)) = variable_kind(name) else {
        return (SetVariableOutcome::UnknownVariable, None);
    };
    match kind {
        VariableKind::EditingMode => {
            let lowered = value.to_ascii_lowercase();
            let mode = match lowered.as_str() {
                "emacs" => "emacs",
                "vi" => "vi",
                _ => {
                    return (SetVariableOutcome::CouldNotSetValue, None);
                }
            };
            let keymap = if mode == "vi" { "vi-insert" } else { "emacs" };
            store_variable(variables, canonical, mode);
            store_variable(variables, "keymap", keymap);
            (
                SetVariableOutcome::Applied,
                Some(("editing-mode", if mode == "vi" { "vi" } else { "emacs" })),
            )
        }
        VariableKind::Keymap => {
            // sv_keymap (lib/readline/bind.c:2185): the value must
            // resolve through rl_get_keymap_by_name over the names at
            // bind.c:2404, matched case-insensitively
            // (_rl_get_keymap_by_name, bind.c:2424). An unknown name
            // makes the setter return 1, so rl_variable_bind reports
            // the value (bind.c:2073) and the current map stays
            // (rubash#2871). A good name stores the map's canonical
            // name: the variable reads back as
            // rl_get_keymap_name(_rl_keymap), the first name
            // registered for the map (see
            // [`canonical_keymap_variable_value`]).
            let lowered = value.to_ascii_lowercase();
            if !crate::shell::bind_registry::KEYMAP_NAMES.contains(&lowered.as_str()) {
                return (SetVariableOutcome::CouldNotSetValue, None);
            }
            store_variable(
                variables,
                canonical,
                canonical_keymap_variable_value(&lowered),
            );
            (SetVariableOutcome::Applied, None)
        }
        VariableKind::BellStyle => {
            // sv_bell_style (lib/readline/bind.c:2227-2240): the value
            // names a bell preference — none/off, audible/on, visible,
            // empty resets to audible — matched case-insensitively
            // (_rl_stricmp). Anything else returns 1 and
            // rl_variable_bind reports the value (rubash#2871). The
            // variable reads back as the preference's own name, so
            // the synonyms collapse (`on` → audible, `off` → none).
            let canonical_value = if value.is_empty()
                || value.eq_ignore_ascii_case("audible")
                || value.eq_ignore_ascii_case("on")
            {
                "audible"
            } else if value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("off") {
                "none"
            } else if value.eq_ignore_ascii_case("visible") {
                "visible"
            } else {
                return (SetVariableOutcome::CouldNotSetValue, None);
            };
            store_variable(variables, canonical, canonical_value);
            (SetVariableOutcome::Applied, None)
        }
        VariableKind::Boolean => {
            let normalized = if value.eq_ignore_ascii_case("on") {
                "on"
            } else {
                "off"
            };
            store_variable(variables, canonical, normalized);
            (SetVariableOutcome::Applied, None)
        }
        VariableKind::Number => {
            let normalized = strtol_i64(value);
            store_variable(variables, canonical, &normalized.to_string());
            (SetVariableOutcome::Applied, None)
        }
        VariableKind::String => {
            store_variable(variables, canonical, value);
            (SetVariableOutcome::Applied, None)
        }
    }
}

/// The stored `keymap` variable value for a map: the variable reads
/// back as `rl_get_keymap_name (_rl_keymap)` (lib/readline/bind.c:
/// 3018-3023), the FIRST name registered for the map in
/// builtin_keymap_names (bind.c:2404-2416) — `vi-command` and
/// `vi-move` read back as `vi`, `emacs-standard` as `emacs` (GNU
/// probe: `bind 'set keymap vi-command'; bind -v` prints
/// `set keymap vi`).
pub fn canonical_keymap_variable_value(value: &str) -> &'static str {
    match crate::shell::bind_registry::normalize_keymap_name(value) {
        "emacs-meta" => "emacs-meta",
        "emacs-ctlx" => "emacs-ctlx",
        "vi-movement" => "vi",
        "vi-insert" => "vi-insert",
        _ => "emacs",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum VariableKind {
    Boolean,
    Number,
    String,
    EditingMode,
    Keymap,
    BellStyle,
}

/// Variable-name resolution (find_boolean_var / find_string_var,
/// lib/readline/bind.c): the name match is CASE-INSENSITIVE
/// (_rl_stricmp), so `set BELL-STYLE …` finds `bell-style`; the
/// caller reports the name as typed but stores under the canonical
/// table name returned here (rubash#2871).
fn variable_kind(name: &str) -> Option<(&'static str, VariableKind)> {
    READLINE_VARIABLE_DEFAULTS
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
        .map(|(candidate, _)| (*candidate, kind_of(candidate)))
}

fn kind_of(name: &str) -> VariableKind {
    match name {
        "editing-mode" => VariableKind::EditingMode,
        "keymap" => VariableKind::Keymap,
        "bell-style" => VariableKind::BellStyle,
        "comment-begin" | "emacs-mode-string" | "vi-cmd-mode-string" | "vi-ins-mode-string" => {
            VariableKind::String
        }
        "completion-display-width"
        | "completion-prefix-display-length"
        | "completion-query-items"
        | "history-size"
        | "keyseq-timeout" => VariableKind::Number,
        _ => VariableKind::Boolean,
    }
}

pub(super) fn store_variable(variables: &mut Vec<(String, String)>, name: &str, value: &str) {
    match variables
        .iter_mut()
        .find(|(candidate, _)| candidate == name)
    {
        Some(slot) => slot.1 = value.to_string(),
        None => variables.push((name.to_string(), value.to_string())),
    }
}

/// strtol semantics readline uses for numeric variables: optional
/// whitespace and sign, leading decimal digits, `500abc` → 500, garbage →
/// 0 (GNU probe: `set keyseq-timeout abc` stores 0).
fn strtol_i64(text: &str) -> i64 {
    let trimmed = text.trim_start();
    let mut chars = trimmed.chars().peekable();
    let mut sign = 1i64;
    match chars.peek() {
        Some('+') => {
            chars.next();
        }
        Some('-') => {
            sign = -1;
            chars.next();
        }
        _ => {}
    }
    let mut value: i64 = 0;
    let mut any = false;
    for ch in chars {
        match ch.to_digit(10) {
            Some(digit) => {
                any = true;
                value = value.saturating_mul(10).saturating_add(digit as i64);
            }
            None => break,
        }
    }
    if any {
        sign * value
    } else {
        0
    }
}
