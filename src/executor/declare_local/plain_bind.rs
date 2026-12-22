//! One-pass bind for the ordinary declare/typeset/local shapes.
//!
//! The general path rebuilds the operand list for every concern GNU's
//! declare_internal can meet (subscripts, compounds, namerefs, dynamic
//! variables, frame saves, listings). A plain `declare x=1` meets none of
//! them. This module proves that in one scan and binds both stores
//! directly. Whatever it cannot prove returns `false` BEFORE the first
//! write, so the general path always starts from untouched state.

use super::*;
use crate::executor::local_helpers::unset_session_env;
use crate::executor::types::{ASSOC_128_VARS, CAPCASE_VARS};
use crate::shell::var_table::VarTable;
use crate::shell::{ShellValue, Variable};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
struct BindFlags {
    export: bool,
    readonly: bool,
    integer: bool,
    lower: bool,
    upper: bool,
    trace: bool,
    global: bool,
    nameref: bool,
    array: bool,
    assoc: bool,
}

impl BindFlags {
    /// The option region and the index of the first operand, or `None` for
    /// any spelling outside the whitelist: `+x`, `--`, `-p`, `-f`, `-c`,
    /// `-I`, and letters that conflict or shape array elements.
    fn parse(words: &[String]) -> Option<(Self, usize)> {
        let mut flags = Self::default();
        for (index, word) in words.iter().enumerate() {
            let bytes = word.as_bytes();
            if bytes.first() != Some(&b'-') {
                let shapes_value = flags.integer || flags.lower || flags.upper;
                let array = flags.array || flags.assoc;
                let conflict = (flags.lower && flags.upper)
                    || (flags.array && flags.assoc)
                    || (shapes_value && (flags.nameref || array))
                    || (flags.nameref && array);
                return (!conflict).then_some((flags, index));
            }
            if bytes.len() < 2 {
                return None;
            }
            for &letter in &bytes[1..] {
                match letter {
                    b'x' => flags.export = true,
                    b'r' => flags.readonly = true,
                    b'i' => flags.integer = true,
                    b'l' => flags.lower = true,
                    b'u' => flags.upper = true,
                    b't' => flags.trace = true,
                    b'g' => flags.global = true,
                    b'n' => flags.nameref = true,
                    b'a' => flags.array = true,
                    b'A' => flags.assoc = true,
                    _ => return None,
                }
            }
        }
        // No operand: a listing.
        None
    }

    fn apply(self, attrs: &mut VarAttrs) {
        attrs.exported |= self.export;
        attrs.readonly |= self.readonly;
        attrs.integer |= self.integer;
        attrs.trace |= self.trace;
        if self.lower || self.upper {
            attrs.lowercase = self.lower;
            attrs.uppercase = self.upper;
        }
        if self.array || self.assoc {
            attrs.array = self.array;
            attrs.assoc = self.assoc;
        }
        if self.nameref {
            // -n clears the value-shaping attributes (declare.def).
            attrs.nameref = true;
            attrs.integer = false;
            attrs.lowercase = false;
            attrs.uppercase = false;
        }
    }
}

/// An identifier no part of the shell attaches behaviour to. Every special
/// variable is spelled in capitals except `_`, `auto_resume` and
/// `histchars`, so one lowercase letter settles the common case. A name
/// denied without need only costs the general path.
pub(in crate::executor) fn is_ordinary_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first.is_ascii_digit() {
        return false;
    }
    let mut lowercase = false;
    for &byte in bytes {
        if byte.is_ascii_lowercase() {
            lowercase = true;
        } else if !(byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_') {
            return false;
        }
    }
    if first == b'_' {
        return bytes.len() > 1 && !name.starts_with("__RUBASH");
    }
    if lowercase {
        return !matches!(name, "auto_resume" | "histchars");
    }
    const SPECIAL_PREFIXES: [&str; 14] = [
        "BASH",
        "COMP",
        "EPOCH",
        "GLOB",
        "HIST",
        "HOST",
        "LC_",
        "OPT",
        "PATH",
        "POSIX",
        "PROMPT",
        "READLINE",
        "RUBASH",
        "TEXTDOMAIN",
    ];
    !matches!(
        name,
        "CDPATH"
            | "CHILD_MAX"
            | "COLUMNS"
            | "COPROC"
            | "DIRSTACK"
            | "EMACS"
            | "ENV"
            | "EUID"
            | "EXECIGNORE"
            | "FCEDIT"
            | "FIGNORE"
            | "FUNCNAME"
            | "FUNCNEST"
            | "GROUPS"
            | "HOME"
            | "IFS"
            | "IGNOREEOF"
            | "INPUTRC"
            | "INSIDE_EMACS"
            | "LANG"
            | "LANGUAGE"
            | "LINENO"
            | "LINES"
            | "MACHTYPE"
            | "MAIL"
            | "MAILCHECK"
            | "MAILPATH"
            | "MAPFILE"
            | "OLDPWD"
            | "OSTYPE"
            | "PIPESTATUS"
            | "PPID"
            | "PS0"
            | "PS1"
            | "PS2"
            | "PS3"
            | "PS4"
            | "PWD"
            | "RANDOM"
            | "REPLY"
            | "SECONDS"
            | "SHELL"
            | "SHELLOPTS"
            | "SHLVL"
            | "SRANDOM"
            | "TEMP"
            | "TERM"
            | "TIMEFORMAT"
            | "TMOUT"
            | "TMP"
            | "TMPDIR"
            | "TZ"
            | "TZDIR"
            | "UID"
            | "USERPROFILE"
    ) && !SPECIAL_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// A canonical decimal literal at `*index`, advancing past it. A leading
/// zero is octal and 19 digits can overflow, so both decline.
fn decimal_literal(bytes: &[u8], index: &mut usize) -> Option<i64> {
    let start = *index;
    while bytes.get(*index).is_some_and(u8::is_ascii_digit) {
        *index += 1;
    }
    let digits = &bytes[start..*index];
    if digits.is_empty() || digits.len() > 18 || (digits.len() > 1 && digits[0] == b'0') {
        return None;
    }
    Some(
        digits
            .iter()
            .fold(0, |total, digit| total * 10 + i64::from(digit - b'0')),
    )
}

/// Decimal literals and names joined by `+ - * / %`. `lookup` answers only
/// for a name whose value is itself a number, so there is no recursion, side
/// effect or error to reproduce. A zero divisor or an overflowing division
/// declines; `+ - *` wrap as the evaluator does unless `checked`.
fn pure_arithmetic(text: &str, checked: bool, lookup: impl Fn(&str) -> Option<i64>) -> Option<i64> {
    let bytes = text.as_bytes();
    let factor = |index: &mut usize| {
        let start = *index;
        if !bytes
            .get(start)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        {
            return decimal_literal(bytes, index);
        }
        while bytes
            .get(*index)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            *index += 1;
        }
        lookup(&text[start..*index])
    };
    let mut negate = bytes.first() == Some(&b'-');
    let mut index = usize::from(negate);
    let mut subtract = false;
    let mut total = 0i64;
    let fits = |(value, wrapped): (i64, bool)| (!(checked && wrapped)).then_some(value);
    loop {
        let mut term = factor(&mut index)?;
        if std::mem::take(&mut negate) {
            term = fits(term.overflowing_neg())?;
        }
        while let Some(&operator @ (b'*' | b'/' | b'%')) = bytes.get(index) {
            index += 1;
            let right = factor(&mut index)?;
            term = match operator {
                b'*' => fits(term.overflowing_mul(right))?,
                b'/' => term.checked_div(right)?,
                _ => term.checked_rem(right)?,
            };
        }
        total = fits(if subtract {
            total.overflowing_sub(term)
        } else {
            total.overflowing_add(term)
        })?;
        subtract = match bytes.get(index) {
            None => return Some(total),
            Some(b'+') => false,
            Some(b'-') => true,
            Some(_) => return None,
        };
        index += 1;
    }
}

/// The value of plain decimal literals alone.
#[cfg(test)]
fn literal_arithmetic(text: &str) -> Option<i64> {
    pure_arithmetic(text, true, |_| None)
}

/// The number a variable holds, when reading it is all an evaluator would do:
/// an ordinary scalar, not a reference, spelled as a canonical decimal.
fn live_number(vars: &VarTable, name: &str) -> Option<i64> {
    if !is_ordinary_name(name) {
        return None;
    }
    let attrs = vars.attr_of(name);
    if attrs.nameref || attrs.array || attrs.assoc {
        return None;
    }
    let value = vars.get(name)?;
    let digits = value.strip_prefix('-').unwrap_or(value);
    // A leading zero is octal and a `+` or space is for the evaluator.
    let canonical = digits.bytes().all(|byte| byte.is_ascii_digit())
        && (digits.len() == 1 || !digits.starts_with('0'));
    canonical.then(|| value.parse().ok())?
}

/// `pure_arithmetic` read straight from the live table, for evaluators that
/// would otherwise copy the reachable variables into a scratch table.
pub(crate) fn live_arithmetic(text: &str, vars: &VarTable) -> Option<i64> {
    pure_arithmetic(text, false, |name| live_number(vars, name))
}

/// The text of a compound element that is only itself: a run of characters
/// no expansion, glob or quote pass reacts to, or a quoted run of printable
/// ASCII without brackets (a quoted `[0]=x` still reads as a subscript) or
/// anything the storage form would have to escape. Returns the element and
/// the index after it.
fn literal_element(body: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = body.as_bytes();
    if let Some(&quote @ (b'"' | b'\'')) = bytes.get(start) {
        let mut end = start + 1;
        loop {
            match *bytes.get(end)? {
                byte if byte == quote => return Some((&body[start + 1..end], end + 1)),
                b'\\' | b'$' | b'`' | b'\'' | b'"' | b'[' | b']' => return None,
                b' '..=b'~' => end += 1,
                _ => return None,
            }
        }
    }
    let mut end = start;
    while bytes.get(end).is_some_and(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'.' | b'/' | b',' | b':' | b'%' | b'@' | b'-' | b'+'
            )
    }) {
        end += 1;
    }
    Some((&body[start..end], end))
}

/// The `[key]=` head of a compound element, when the key is literal.
fn literal_subscript(body: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = body.as_bytes();
    let mut end = start + 1;
    while bytes.get(end).is_some_and(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b':' | b'-')
    }) {
        end += 1;
    }
    let closed = bytes.get(end) == Some(&b']') && bytes.get(end + 1) == Some(&b'=');
    (closed && end > start + 1).then(|| (&body[start + 1..end], end + 2))
}

/// The elements of a compound list whose every word is literal, as
/// `(subscript, text)` pairs.
fn literal_elements(value: &str) -> Option<Vec<(Option<&str>, &str)>> {
    let body = value.strip_prefix('(')?.strip_suffix(')')?;
    let bytes = body.as_bytes();
    let mut elements = Vec::with_capacity(bytes.len() / 4 + 1);
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b' ' {
            index += 1;
            continue;
        }
        let word = index;
        let subscript = if bytes[index] == b'[' {
            let (key, after) = literal_subscript(body, index)?;
            index = after;
            Some(key)
        } else {
            None
        };
        let (text, after) = literal_element(body, index)?;
        // A word ends at a space: `a"b"` and `x$y` do not.
        if after == word || !matches!(bytes.get(after), None | Some(b' ')) {
            return None;
        }
        elements.push((subscript, text));
        index = after;
    }
    Some(elements)
}

/// An indexed list in ascending order. A canonical decimal subscript is its
/// own value; anything else needs the evaluator.
fn indexed_elements(value: &str) -> Option<Vec<(i64, &str)>> {
    let mut next = 0i64;
    literal_elements(value)?
        .into_iter()
        .map(|(subscript, text)| {
            let index = match subscript {
                None => next,
                Some(digits) if digits.len() <= 9 => {
                    let mut end = 0;
                    let index = decimal_literal(digits.as_bytes(), &mut end)?;
                    (end == digits.len() && index >= next).then_some(index)?
                }
                Some(_) => return None,
            };
            next = index + 1;
            Some((index, text))
        })
        .collect()
}

/// An associative list of distinct `[key]=value` words.
fn assoc_elements(value: &str) -> Option<Vec<(&str, &str)>> {
    let elements = literal_elements(value)?
        .into_iter()
        .map(|(subscript, text)| subscript.map(|key| (key, text)))
        .collect::<Option<Vec<_>>>()?;
    // A repeated key keeps its first slot; leave that to the general path.
    let distinct = if elements.len() <= 8 {
        elements
            .iter()
            .enumerate()
            .all(|(slot, (key, _))| elements[..slot].iter().all(|(seen, _)| seen != key))
    } else {
        let mut seen = HashSet::new();
        elements.iter().all(|(key, _)| seen.insert(*key))
    };
    distinct.then_some(elements)
}

/// What an operand binds.
enum PlainValue<'a> {
    /// `name`: attributes only.
    Bare,
    Text(Cow<'a, str>),
    Indexed(Vec<(i64, &'a str)>),
    Assoc(Vec<(&'a str, &'a str)>),
}

struct PlainOperand<'a> {
    name: &'a str,
    value: PlainValue<'a>,
}

/// What one command's operands share.
#[derive(Clone, Copy)]
struct BindContext {
    flags: BindFlags,
    /// `local`, whose typed-store mirroring differs from declare's.
    is_local: bool,
    in_function: bool,
    /// The bind creates or reuses a local of the current frame.
    frame: bool,
    /// No other operand can change what this one reads.
    single: bool,
}

impl Executor {
    /// Bind the whole command here when every operand is provably plain.
    /// `false` means nothing was touched.
    pub(super) fn try_plain_bind(&mut self, cmd: &CommandNode, is_local: bool) -> bool {
        let words = &cmd.words[1..];
        let Some((flags, first_operand)) = BindFlags::parse(words) else {
            return false;
        };
        let operands = &words[first_operand..];
        let in_function = self.shell_state.function_depth > 0;
        let context = BindContext {
            flags,
            is_local,
            in_function,
            frame: in_function && !flags.global,
            single: operands.len() == 1,
        };
        if (flags.nameref && operands.len() != 1)
            || (is_local && !context.frame)
            // A redirect must open its target, and a live temporary
            // environment changes which binding a name reaches.
            || !cmd.assignments.is_empty()
            || !self.tempenv_names.is_empty()
            || !command_has_no_redirects(cmd)
            || !self.plain_bind_state(context.frame)
        {
            return false;
        }
        // Like the general path, an operand command republishes the
        // BASH_ALIASES/BASH_CMDS mirrors only for a nameref operand.
        let republish = !is_local
            && operands.iter().any(|word| {
                let name = word.split('=').next().unwrap_or(word);
                is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name)
            });
        // Every operand is proven before the first one binds.
        if let [word] = operands {
            let Some(operand) = self.plain_operand(word, context) else {
                return false;
            };
            self.bind_plain_operand(operand, context);
        } else {
            let Some(plan) = operands
                .iter()
                .map(|word| self.plain_operand(word, context))
                .collect::<Option<Vec<_>>>()
            else {
                return false;
            };
            // Each proof reads the state before the command, which a second
            // operand of the same name no longer sees.
            if plan
                .iter()
                .enumerate()
                .any(|(slot, operand)| plan[..slot].iter().any(|seen| seen.name == operand.name))
            {
                return false;
            }
            for operand in plan {
                self.bind_plain_operand(operand, context);
            }
        }
        if republish {
            self.refresh_dynamic_assoc_mirrors();
        }
        self.last_builtin_write_failed.set(false);
        true
    }

    /// Shell-wide modes that change what a bind does.
    fn plain_bind_state(&self, frame: bool) -> bool {
        let state = &self.shell_state;
        !state.env_vars.shell_option_enabled("allexport")
            && !state.env_vars.contains_key(CAPCASE_VARS)
            && (!frame
                || (!state.local_var_scopes.is_empty()
                    && state.local_attr_scopes.len() == state.local_var_scopes.len()
                    && state.local_typed_scopes.len() == state.local_var_scopes.len()
                    && !crate::builtins::shopt::option_enabled(
                        &state.env_vars,
                        "localvar_inherit",
                    )))
    }

    /// The bind this operand reduces to, or `None` when
    /// `bind_plain_operand` is not provably equal to the general path.
    fn plain_operand<'a>(&self, word: &'a str, context: BindContext) -> Option<PlainOperand<'a>> {
        let BindContext { flags, .. } = context;
        let (name, raw) = match word.split_once('=') {
            Some((name, raw)) => (name, Some(raw)),
            None => (word, None),
        };
        if !is_ordinary_name(name) {
            return None;
        }
        let state = &self.shell_state;
        let live = state.env_vars.attr_of(name);
        let cell = state.variables.get(name);
        // A readonly target reports.
        if live.readonly || cell.is_some_and(|variable| variable.readonly) {
            return None;
        }
        // `-g` reaches under a local of any live frame.
        if context.in_function && !context.frame && self.visible_local_scope_index(name).is_some() {
            return None;
        }
        let refers_to_ordinary_name = || {
            state
                .env_vars
                .get(name)
                .is_some_and(|target| is_ordinary_name(target))
        };
        let fresh_local = context.frame
            && !state
                .local_var_scopes
                .last()
                .is_some_and(|locals| locals.contains_key(name));
        // A fresh local starts bare, but three outer states still matter: an
        // exported value is stashed for children, a nameref chain may end at
        // a special array that refuses the local, and the general path can
        // still see a shadowed associative value.
        let (attrs, cell, has_value) = if fresh_local {
            if live.exported || live.nameref || live.assoc {
                return None;
            }
            (VarAttrs::default(), None, false)
        } else {
            (live, cell, state.env_vars.contains_key(name))
        };
        let shapes_value = attrs.integer || attrs.lowercase || attrs.uppercase;
        let scalar_target = !attrs.array
            && !attrs.assoc
            && cell.is_none_or(|variable| matches!(variable.value, ShellValue::Scalar(_)))
            // Storage-shaped text reads back as an array whatever the marks.
            && !(has_value
                && state
                    .env_vars
                    .get(name)
                    .is_some_and(|value| value.starts_with(STORAGE_WORD_PREFIX)));

        let Some(raw) = raw else {
            // -x and -r on a valueless name consult the inherited
            // environment; -n validates the current value.
            let provable = !flags.nameref
                && !attrs.nameref
                && (has_value || !(flags.export || flags.readonly))
                && if flags.array || flags.assoc {
                    // A scalar would convert; an array declared again is
                    // left to the general path.
                    !has_value && cell.is_none() && attrs == VarAttrs::default()
                } else {
                    scalar_target
                };
            return provable.then_some(PlainOperand {
                name,
                value: PlainValue::Bare,
            });
        };
        if let Some(list) = raw.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) {
            if flags.integer
                || flags.lower
                || flags.upper
                || flags.nameref
                || shapes_value
                || attrs.nameref
            {
                return None;
            }
            // Converting between the two array kinds reports, and a
            // flagless list on an associative target keeps its kind.
            let value = if flags.assoc {
                if attrs.array {
                    return None;
                }
                PlainValue::Assoc(assoc_elements(list)?)
            } else {
                if attrs.assoc {
                    return None;
                }
                PlainValue::Indexed(indexed_elements(list)?)
            };
            return Some(PlainOperand { name, value });
        }
        let text = crate::expand::tilde::tilde::strip_assignment_quote_marker(raw);
        // Array-shaped text on a scalar has rules of its own downstream.
        if flags.array
            || flags.assoc
            || !scalar_target
            || text.starts_with(['(', STORAGE_WORD_PREFIX])
            || text.starts_with(COMPOUND_ASSIGNMENT_MARKER)
        {
            return None;
        }
        let text = if flags.nameref {
            // A self, special or malformed target reports, and an array
            // target re-syncs its typed cell. Rebinding a nameref needs a
            // usable old cell. The general path still shapes the target
            // name through an old -l/-u/-i attribute.
            let target = state.env_vars.attr_of(text);
            if text == name
                || shapes_value
                || !is_ordinary_name(text)
                || target.array
                || target.assoc
                || target.nameref
                || (attrs.nameref && !refers_to_ordinary_name())
                || (context.is_local && !fresh_local)
            {
                return None;
            }
            Cow::Borrowed(text)
        } else if attrs.nameref {
            return None;
        } else if (attrs.lowercase && flags.upper) || (attrs.uppercase && flags.lower) {
            // The general path folds through the old case attribute first.
            return None;
        } else if flags.integer || attrs.integer {
            let value = pure_arithmetic(text, false, |read| {
                // A fresh local hides its own name before the value is read.
                if !context.single || (fresh_local && read == name) {
                    return None;
                }
                live_number(&state.env_vars, read)
            });
            Cow::Owned(value?.to_string())
        } else if flags.upper || attrs.uppercase {
            Cow::Owned(crate::locale::simple_uppercase(text))
        } else if flags.lower || attrs.lowercase {
            Cow::Owned(crate::locale::simple_lowercase(text))
        } else {
            Cow::Borrowed(text)
        };
        Some(PlainOperand {
            name,
            value: PlainValue::Text(text),
        })
    }

    fn bind_plain_operand(&mut self, operand: PlainOperand<'_>, context: BindContext) {
        let BindContext {
            flags, is_local, ..
        } = context;
        let PlainOperand { name, value } = operand;
        if context.frame {
            self.open_plain_local(name);
        }
        let vars = &mut self.shell_state.env_vars;
        let mut attrs = vars.attr_of(name);
        let bound = vars.contains_key(name);
        let existed = bound || attrs.declared_unset;
        let was_assoc = attrs.assoc;
        flags.apply(&mut attrs);
        match &value {
            PlainValue::Bare => attrs.declared_unset |= !bound,
            PlainValue::Text(_) => attrs.declared_unset = false,
            PlainValue::Indexed(_) => {
                attrs.declared_unset = false;
                attrs.array = true;
            }
            PlainValue::Assoc(_) => attrs.declared_unset = false,
        }
        // The bucket count decides iteration order: a global name that
        // already existed converts into the small table.
        if attrs.assoc && !was_assoc {
            if existed && !context.frame {
                vars.mark_name(ASSOC_128_VARS, name);
            } else {
                vars.unmark_name(ASSOC_128_VARS, name);
            }
        } else if flags.array {
            vars.unmark_name(ASSOC_128_VARS, name);
        }
        let store_text = |slot: &mut String| {
            slot.clear();
            match &value {
                PlainValue::Bare => {}
                PlainValue::Text(text) => slot.push_str(text),
                PlainValue::Indexed(elements) => push_indexed_storage(slot, elements),
                PlainValue::Assoc(elements) => push_assoc_storage(slot, elements),
            }
        };
        let bare = matches!(value, PlainValue::Bare);
        // A valueless array still gets its empty mirror entry.
        if !bare || flags.array || flags.assoc {
            if let Some(slot) = bound.then(|| vars.get_mut(name)).flatten() {
                store_text(slot);
            } else {
                let mut slot = String::new();
                store_text(&mut slot);
                vars.insert(name.to_string(), slot);
            }
        }
        vars.set_attrs(name, attrs);

        // `local` mirrors a value only; declare also mirrors attributes and
        // gives a valueless name its cell.
        if is_local && (bare || flags.nameref) {
            return;
        }
        let nameref = match &value {
            PlainValue::Text(text) if flags.nameref => Some(text.to_string()),
            _ => None,
        };
        let (vars, store) = (&self.shell_state.env_vars, &mut self.shell_state.variables);
        let mirror = |variable: &mut Variable| {
            if !is_local {
                variable.exported = attrs.exported;
                variable.readonly = attrs.readonly;
                variable.integer = attrs.integer;
                variable.uppercase = attrs.uppercase;
                variable.lowercase = attrs.lowercase;
                variable.nameref = nameref;
            }
        };
        let typed = match value {
            PlainValue::Bare if flags.array => ShellValue::IndexedArray(BTreeMap::new()),
            PlainValue::Bare if flags.assoc => ShellValue::AssociativeArray(HashMap::new()),
            PlainValue::Bare => {
                if let Some(variable) = store.get_mut(name) {
                    // A case option re-reads the scalar cell from the table.
                    if flags.lower || flags.upper {
                        if let Some(value) = vars.get(name) {
                            variable.value = ShellValue::Scalar(value.clone());
                        }
                    }
                    mirror(variable);
                    return;
                }
                ShellValue::Scalar(vars.get(name).cloned().unwrap_or_default())
            }
            PlainValue::Text(text) => ShellValue::Scalar(text.into_owned()),
            PlainValue::Indexed(elements) => ShellValue::IndexedArray(
                elements
                    .into_iter()
                    .map(|(index, text)| (index, text.to_string()))
                    .collect(),
            ),
            PlainValue::Assoc(elements) => ShellValue::AssociativeArray(
                elements
                    .into_iter()
                    .map(|(key, text)| (key.to_string(), text.to_string()))
                    .collect(),
            ),
        };
        if let Some(variable) = store.get_mut(name) {
            variable.value = typed;
            mirror(variable);
            return;
        }
        let mut variable = Variable {
            value: typed,
            ..Variable::scalar("")
        };
        mirror(&mut variable);
        let _ = store.set(name, variable);
    }

    /// make_local_variable for a name the frame does not hold yet: the
    /// outer binding moves whole into the frame's snapshot, leaving the
    /// name bare. A name already local to the frame keeps its binding.
    fn open_plain_local(&mut self, name: &str) {
        let state = &mut self.shell_state;
        let (Some(values), Some(attrs), Some(cells)) = (
            state.local_var_scopes.last_mut(),
            state.local_attr_scopes.last_mut(),
            state.local_typed_scopes.last_mut(),
        ) else {
            return;
        };
        if values.contains_key(name) {
            return;
        }
        values.insert(name.to_string(), state.env_vars.remove(name));
        attrs.insert(name.to_string(), state.env_vars.attr_of(name));
        state.env_vars.set_attrs(name, VarAttrs::default());
        cells.insert(name.to_string(), state.variables.remove(name));
        // An inherited copy would answer for the name while the local has
        // no value.
        unset_session_env(name);
    }

    /// Republish the BASH_ALIASES and BASH_CMDS mirrors, which subscript
    /// readers outside this module take from the variable table. Rendering
    /// both owners is linear in their size, so it is skipped while neither
    /// the owners nor the mirrors moved since the last publish.
    pub(super) fn refresh_dynamic_assoc_mirrors(&mut self) {
        #[cfg(unix)]
        {
            let state = &self.shell_state;
            let current = PUBLISHED
                .try_with(|published| {
                    published
                        .borrow()
                        .as_ref()
                        .is_some_and(|published| published.is_current(state))
                })
                .unwrap_or(false);
            if current {
                return;
            }
        }
        self.sync_dynamic_assoc_vars();
        #[cfg(unix)]
        {
            let published = PublishedMirrors::capture(&self.shell_state);
            let _ = PUBLISHED.try_with(|slot| *slot.borrow_mut() = Some(published));
        }
    }
}

/// The owners the two dynamic mirrors were last rendered from, and the
/// renders. The table identity keeps a forked shell, whose counters start
/// equal to its parent's, from matching; it exists on unix only, so other
/// platforms publish every time.
#[cfg(unix)]
struct PublishedMirrors {
    table: u64,
    alias_generation: u64,
    sources: [Option<String>; 3],
}

#[cfg(unix)]
thread_local! {
    static PUBLISHED: std::cell::RefCell<Option<PublishedMirrors>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(unix)]
impl PublishedMirrors {
    const SOURCES: [&'static str; 3] = ["__RUBASH_HASH_TABLE", "BASH_ALIASES", "BASH_CMDS"];

    fn capture(state: &crate::shell::ShellState) -> Self {
        Self {
            table: state.env_vars.instance_id(),
            alias_generation: state.alias_generation,
            sources: Self::SOURCES.map(|name| state.env_vars.get(name).cloned()),
        }
    }

    fn is_current(&self, state: &crate::shell::ShellState) -> bool {
        self.table == state.env_vars.instance_id()
            && self.alias_generation == state.alias_generation
            && Self::SOURCES
                .iter()
                .zip(&self.sources)
                .all(|(name, source)| state.env_vars.get(*name) == source.as_ref())
    }
}

/// The mirror text of an indexed array (`builtins/declare/storage`), for
/// elements that need no escaping.
fn push_indexed_storage(slot: &mut String, elements: &[(i64, &str)]) {
    use std::fmt::Write as _;
    slot.reserve(
        3 + elements
            .iter()
            .map(|(_, text)| text.len() + 9)
            .sum::<usize>(),
    );
    slot.push(STORAGE_WORD_PREFIX);
    slot.push('(');
    for (ordinal, (index, text)) in elements.iter().enumerate() {
        if ordinal > 0 {
            slot.push(' ');
        }
        let _ = write!(slot, "[{index}]=\"{text}\"");
    }
    slot.push(')');
}

/// The mirror text of an associative array (`builtins/declare/storage`):
/// of the text a literal element can hold, only an empty value and one
/// with spaces are quoted.
fn push_assoc_storage(slot: &mut String, elements: &[(&str, &str)]) {
    slot.push('(');
    for (ordinal, (key, text)) in elements.iter().enumerate() {
        if ordinal > 0 {
            slot.push(' ');
        }
        let quote = if text.is_empty() || text.contains(' ') {
            "\""
        } else {
            ""
        };
        for part in ["[", key, "]=", quote, text, quote] {
            slot.push_str(part);
        }
    }
    slot.push(')');
}

fn command_has_no_redirects(cmd: &CommandNode) -> bool {
    cmd.redirects.is_empty()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.heredoc.is_none()
        && cmd.heredoc_body.is_none()
        && cmd.here_string.is_none()
        && cmd.here_string_carrier.is_none()
        && cmd.heredoc_redirects.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_arithmetic_declines_what_it_cannot_prove() {
        for (text, expected) in [
            ("0", Some(0)),
            ("5", Some(5)),
            ("-5", Some(-5)),
            ("-0", Some(0)),
            ("1+2", Some(3)),
            ("2+3*4-1", Some(13)),
            ("-2*3+10", Some(4)),
            ("010", None),
            ("0x10", None),
            ("1+", None),
            ("*2", None),
            ("1 + 2", None),
            ("1++2", None),
            ("1+-2", None),
            ("--1", None),
            ("n", None),
            ("2**3", None),
            ("", None),
            ("-", None),
            ("9999999999999999999", None),
            ("999999999999999999*999999999999999999", None),
        ] {
            assert_eq!(literal_arithmetic(text), expected, "{text:?}");
        }
    }

    #[test]
    fn literal_lists_split_only_when_every_word_is_literal() {
        assert_eq!(
            indexed_elements("(a \"b c\" [5]=d e-f \"\")"),
            Some(vec![(0, "a"), (1, "b c"), (5, "d"), (6, "e-f"), (7, "")])
        );
        assert_eq!(
            indexed_elements("('b c' '*' '~' '')"),
            Some(vec![(0, "b c"), (1, "*"), (2, "~"), (3, "")])
        );
        assert_eq!(indexed_elements("()"), Some(vec![]));
        assert_eq!(
            assoc_elements("([k]=v [a-b]=\"c d\" [e]=)"),
            Some(vec![("k", "v"), ("a-b", "c d"), ("e", "")])
        );
        for list in [
            "(a*)",
            "($x)",
            "(a\"b\")",
            "(\"a\"b)",
            "(a=b)",
            "([1+1]=x)",
            "([-1]=x)",
            "([08]=x)",
            "([2]=x [1]=y)",
            "({1..3})",
            "(~)",
            "(\"$x\")",
            "(\"[0]=x\")",
            "('[0]=x')",
            "('$x')",
            "('a\\b')",
            "('a\"b')",
            "('a'b)",
            "('a)",
            "(\\a)",
            "([k]=v)",
            "(\"a)",
            "(\u{e9})",
            "([0]x)",
            "([]=x)",
            "([0]+=x)",
            "(a\tb)",
        ] {
            assert_eq!(indexed_elements(list), None, "{list:?}");
        }
        let carrier = crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER;
        assert_eq!(indexed_elements(&format!("({carrier}\"p\")")), None);
        for list in [
            "(a b)",
            "([a]=1 [a]=2)",
            "([a b]=c)",
            "([\"a\"]=c)",
            "([k]+=v)",
            "([a]=1 b)",
        ] {
            assert_eq!(assoc_elements(list), None, "{list:?}");
        }
    }

    #[test]
    fn mirror_text_reads_back_through_the_storage_parsers() {
        fn run(script: &str) -> Executor {
            let mut executor = Executor::new();
            let ast = crate::parser::parse(&crate::lexer::tokenize(script));
            executor.execute_ast(&ast).expect("script runs");
            executor
        }
        // `+=` forces the general path, so the two mirrors have different
        // authors.
        for (plain, general, name) in [
            (
                "declare -a a=(x \"y z\" [7]=\"\" q/r)",
                "declare -a a+=(x \"y z\" [7]=\"\" q/r)",
                "a",
            ),
            (
                "declare -A m=([k]=v [a-b]=\"c d\" [e]=)",
                "declare -A m+=([k]=v [a-b]=\"c d\" [e]=)",
                "m",
            ),
            (
                "declare -a a=('b c' '*' '~' '{1,2}' '')",
                "declare -a a+=('b c' '*' '~' '{1,2}' '')",
                "a",
            ),
            (
                "declare -A m=([k]='v 2' [j]='*')",
                "declare -A m+=([k]='v 2' [j]='*')",
                "m",
            ),
            ("declare -a a=()", "declare -a a+=()", "a"),
        ] {
            let (plain, general) = (run(plain), run(general));
            let (left, right) = (&plain.shell_state, &general.shell_state);
            assert_eq!(left.env_vars.get(name), right.env_vars.get(name));
            assert_eq!(left.env_vars.attr_of(name), right.env_vars.attr_of(name));
            assert_eq!(left.variables.get(name), right.variables.get(name));
        }
    }

    #[test]
    fn special_names_never_take_the_plain_bind() {
        for name in [
            "",
            "_",
            "1a",
            "a-b",
            "a[0]",
            "a+",
            "PATH",
            "PATHEXT",
            "IFS",
            "HOME",
            "PWD",
            "OLDPWD",
            "TMPDIR",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "RANDOM",
            "SRANDOM",
            "SECONDS",
            "EPOCHREALTIME",
            "EPOCHSECONDS",
            "LINENO",
            "PIPESTATUS",
            "DIRSTACK",
            "GROUPS",
            "FUNCNAME",
            "BASHPID",
            "BASH_ALIASES",
            "BASH_CMDS",
            "BASH_COMPAT",
            "HISTCMD",
            "HISTTIMEFORMAT",
            "POSIXLY_CORRECT",
            "LANG",
            "LC_ALL",
            "OPTIND",
            "SHELLOPTS",
            "auto_resume",
            "histchars",
            "__RUBASH_SETOPT_allexport",
        ] {
            assert!(!is_ordinary_name(name), "{name:?}");
        }
        for name in ["x", "X", "foo", "_x", "__bs_i", "Foo_1", "PORT", "RESULT"] {
            assert!(is_ordinary_name(name), "{name:?}");
        }
    }
}
