//! Interactive line-editing state, key dispatch, and completion helpers.
//!
//! Extracted verbatim from `src/script_driver/mod.rs` (`rubash#4208`).

use super::*;
use std::hash::BuildHasher;

/// The readline edit state of the interactive reader: the line being
/// edited, the cursor (byte offset), where the buffer came from in the
/// history list, and the transient modes (reverse-i-search, quoted insert,
/// the ESC-sequence introducer stages).
#[derive(Default)]
pub(super) struct EditState {
    pub(super) buffer: String,
    pub(super) cursor: usize,
    pub(super) history_index: Option<usize>,
    pub(super) saved_line: String,
    pub(super) isearch: Option<ISearchState>,
    pub(super) quoted_insert: bool,
    /// 0 = none, 1 = ESC seen, 2 = CSI (\x1b[) or SS3 (\x1bO) introducer
    /// seen — the next char carries the final byte of the sequence. A
    /// state machine rather than stream lookahead because the raw console
    /// path feeds one key event at a time.
    pub(super) esc_stage: u8,
    /// rubash#1722: chars accumulated toward a multi-char key sequence
    /// registered through `bind` (readline's sub-sequence walk in
    /// _rl_dispatch, lib/readline/readline.c:873 _rl_dispatch). Empty
    /// whenever no partial sequence is in flight.
    pub(super) pending_keyseq: String,
    /// rubash#1722: the region mark (readline's rl_mark), set by the
    /// set-mark function binding; `None` until first set. Byte offset.
    pub(super) mark: Option<usize>,
    /// rubash#1722: decoded bind-registry table for the active keymap
    /// family, cached against the registry generation
    /// (Executor::bind_registry_generation) so per-keystroke dispatch
    /// does not re-decode every written keyseq.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(super) bind_cache: Option<(u64, Vec<(Vec<char>, crate::shell::bind_registry::BindKind)>)>,
    /// rubash#2905: a completion attempt's match-list display, staged
    /// for the reader loop: the loops write it (ahead of the repaint
    /// of the edited line) on the key that produced it, then it is
    /// gone. The text is pre-formatted: match lines joined by the
    /// [`completion_list_eol`] terminator (bare `\n` on POSIX, where
    /// the tty's ONLCR supplies the CR; `\r\n` on the Windows
    /// console), no leading or trailing newline.
    pub(super) completion_display: Option<String>,
    /// rubash#2905: the previous key was a completion attempt
    /// (readline's "list on the second consecutive TAB" state —
    /// complete.c's completion state across rl_complete calls).
    /// Cleared by any non-completion key.
    pub(super) completion_tabbed: bool,
}

/// What one edit character did to the [`EditState`] (readline's
/// dispatch model, factored out of the reader loop so the cooked-stream
/// path and the raw console path share it).
pub(super) enum EditOutcome {
    /// Editing continued; the caller repaints on the console path.
    None,
    /// The line was accepted: `line` is the buffer content (the state was
    /// reset). `operate_and_get_next` is `Some(target)` for C-o — the
    /// absolute history number identifying the entry AFTER the accepted
    /// line, `None` when the accepted line was not a history line.
    Accept {
        line: String,
        operate_and_get_next: Option<Option<usize>>,
    },
    /// C-d on an empty buffer: end the session.
    Eof,
}

/// rl_operate_and_get_next's post-acceptance preload (readline/misc.c):
/// put the entry AFTER the accepted line — identified by its absolute
/// history number (where_history()+history_base+1), so a HISTSIZE stifle
/// dropping entries during the accepted command's own add_history cannot
/// shift the target — into the next readline buffer.
pub(super) fn preload_operate_and_get_next(
    executor: &Executor,
    st: &mut EditState,
    src_abs: Option<usize>,
) {
    match src_abs {
        Some(abs) => {
            let base = session_history_base(executor);
            let idx = abs.saturating_sub(base);
            let len = session_entries_len(executor);
            if idx < len {
                st.history_index = Some(idx);
                if let Some(session) = executor.get_session_history() {
                    st.buffer = session.borrow().entries[idx].clone();
                }
                st.cursor = st.buffer.len();
            } else {
                st.history_index = None;
                st.buffer.clear();
            }
        }
        None => {
            st.history_index = None;
            st.buffer.clear();
        }
    }
}

pub(super) fn history_step_previous(executor: &Executor, st: &mut EditState) {
    let len = session_entries_len(executor);
    if len == 0 {
        return;
    }
    let idx = match st.history_index {
        None => {
            st.saved_line = st.buffer.clone();
            len - 1
        }
        Some(i0) => i0.saturating_sub(1),
    };
    st.history_index = Some(idx);
    if let Some(session) = executor.get_session_history() {
        st.buffer = session.borrow().entries[idx].clone();
    }
    st.cursor = st.buffer.len();
}

pub(super) fn history_step_next(executor: &Executor, st: &mut EditState) {
    let len = session_entries_len(executor);
    if let Some(i0) = st.history_index {
        if i0 + 1 < len {
            st.history_index = Some(i0 + 1);
            if let Some(session) = executor.get_session_history() {
                st.buffer = session.borrow().entries[i0 + 1].clone();
            }
        } else {
            st.history_index = None;
            st.buffer = st.saved_line.clone();
        }
        st.cursor = st.buffer.len();
    }
}

pub(super) fn delete_char_at(st: &mut EditState) {
    if st.cursor < st.buffer.len() {
        let mut end = st.cursor + 1;
        while !st.buffer.is_char_boundary(end) && end <= st.buffer.len() {
            end += 1;
        }
        st.buffer.drain(st.cursor..end.min(st.buffer.len()));
    }
}

/// Move the cursor one character backward (rl_backward_char).
/// The cursor is a byte offset, but movement is by code point:
/// landing inside a multibyte character makes every later slice
/// of the buffer panic (redraw_line's buffer[..cursor],
/// perform_completion's word slices, String::insert). The
/// backward walk mirrors rubout_previous_char.
pub(super) fn move_cursor_backward(st: &mut EditState) {
    if st.cursor > 0 {
        st.cursor -= 1;
        while !st.buffer.is_char_boundary(st.cursor) {
            st.cursor -= 1;
        }
    }
}

/// Move the cursor one character forward (rl_forward_char);
/// see move_cursor_backward for the boundary invariant.
pub(super) fn move_cursor_forward(st: &mut EditState) {
    if st.cursor < st.buffer.len() {
        st.cursor += 1;
        while st.cursor < st.buffer.len() && !st.buffer.is_char_boundary(st.cursor) {
            st.cursor += 1;
        }
    }
}

pub(super) fn rubout_previous_char(st: &mut EditState) {
    if st.cursor > 0 {
        st.cursor -= 1;
        while !st.buffer.is_char_boundary(st.cursor) {
            st.cursor -= 1;
        }
        delete_char_at(st);
    }
}

/// Apply one edit character to the readline state (the dispatcher the
/// cooked byte-stream path and the raw console path share — see the
/// per-arm GNU references inside).
pub(super) fn apply_edit_char(executor: &mut Executor, st: &mut EditState, c: char) -> EditOutcome {
    if st.quoted_insert {
        // A quoted-insert char is an edit: it breaks the
        // consecutive-completion chain.
        st.completion_tabbed = false;
        st.buffer.insert(st.cursor, c);
        st.cursor += c.len_utf8();
        st.quoted_insert = false;
        return EditOutcome::None;
    }

    // readline/isearch.c rl_isearch_dispatch: printable bytes extend the
    // search string; editing keys accept the current match and are then
    // re-processed in normal mode; C-g (ESC/0x07) aborts.
    if let Some(mut search) = st.isearch.take() {
        let entries_len = session_entries_len(executor);
        match c {
            '\x07' | '\x1b' => {
                // abort: restore the pre-search line
                st.buffer = search.orig_buffer.clone();
                st.cursor = st.buffer.len();
                st.history_index = search.orig_index;
                return EditOutcome::None;
            }
            '\x12' => {
                // repeat search further back
                let search_str = search.search.clone();
                if !search_str.is_empty() {
                    if let Some(session) = executor.get_session_history() {
                        let shell = session.borrow();
                        let upper = search.match_index.unwrap_or(entries_len);
                        if let Some(found) = shell.entries[..upper]
                            .iter()
                            .rposition(|e| e.contains(&search_str))
                        {
                            search.match_index = Some(found);
                            st.buffer = shell.entries[found].clone();
                            st.cursor = st.buffer.len();
                            st.history_index = Some(found);
                        }
                    }
                }
                st.isearch = Some(search);
                return EditOutcome::None;
            }
            '\x7f' | '\x08' => {
                search.search.pop();
                let search_str = search.search.clone();
                if let Some(session) = executor.get_session_history() {
                    let shell = session.borrow();
                    let upper = search.match_index.map(|m| m + 1).unwrap_or(entries_len);
                    if let Some(found) = shell.entries[..upper]
                        .iter()
                        .rposition(|e| e.contains(&search_str))
                    {
                        search.match_index = Some(found);
                        st.buffer = shell.entries[found].clone();
                        st.cursor = st.buffer.len();
                        st.history_index = Some(found);
                    }
                }
                st.isearch = Some(search);
                return EditOutcome::None;
            }
            c if c >= ' '
                || c == '\n'
                || c == '\r'
                || c == '\x0f'
                || c == '\x10'
                || c == '\x0e' =>
            {
                if c == '\n' || c == '\r' || c == '\x0f' || c == '\x10' || c == '\x0e' {
                    // Accept the match (if any) and reprocess the
                    // terminating key in normal mode below.
                    if let Some(m) = search.match_index {
                        if let Some(session) = executor.get_session_history() {
                            if let Some(entry) = session.borrow().entries.get(m).cloned() {
                                st.buffer = entry;
                                st.cursor = st.buffer.len();
                                st.history_index = Some(m);
                            }
                        }
                    }
                    // fall through to normal dispatch
                } else {
                    // extend the search string and re-search
                    search.search.push(c);
                    let search_str = search.search.clone();
                    if let Some(session) = executor.get_session_history() {
                        let shell = session.borrow();
                        let upper = search.match_index.map(|m| m + 1).unwrap_or(entries_len);
                        if let Some(found) = shell.entries[..upper]
                            .iter()
                            .rposition(|e| e.contains(&search_str))
                        {
                            search.match_index = Some(found);
                            st.buffer = shell.entries[found].clone();
                            st.cursor = st.buffer.len();
                            st.history_index = Some(found);
                        }
                    }
                    st.isearch = Some(search);
                    return EditOutcome::None;
                }
            }
            _ => {
                // other control chars end the search and reprocess
                if let Some(m) = search.match_index {
                    if let Some(session) = executor.get_session_history() {
                        if let Some(entry) = session.borrow().entries.get(m).cloned() {
                            st.buffer = entry;
                            st.cursor = st.buffer.len();
                            st.history_index = Some(m);
                        }
                    }
                }
                // fall through to normal dispatch
            }
        }
    }

    dispatch_edit_key(executor, st, c)
}

/// rubash#1722: decode one registry keyseq from its written form
/// (`\C-x\C-f`, `\e[A`, `\M-b`, a literal char run) into the character
/// sequence the terminal delivers (lib/readline/bind.c
/// rl_parse_and_bind's keyseq grammar: \C- control, \M- meta as ESC
/// prefix, \e, \d DEL, \s space, the C escapes, \nnn octal, \xHH hex;
/// any other escaped char stands for itself).
pub(super) fn decode_bind_keyseq(written: &str) -> Vec<char> {
    fn control_of(c: char) -> char {
        if c == '?' {
            return '\x7f';
        }
        char::from_u32((c as u32) & 0x1f).unwrap_or(c)
    }
    fn one_unit(chars: &[char], i: &mut usize) -> Option<char> {
        let c = *chars.get(*i)?;
        *i += 1;
        if c != '\\' {
            return Some(c);
        }
        let esc = *chars.get(*i)?;
        *i += 1;
        match esc {
            'C' | 'c' if chars.get(*i) == Some(&'-') => {
                *i += 1;
                let inner = *chars.get(*i)?;
                *i += 1;
                Some(control_of(inner))
            }
            'M' | 'm' if chars.get(*i) == Some(&'-') => {
                // Meta is a prefix, not a unit: decode_bind_keyseq's
                // caller loop handles it; surface ESC so a nested call
                // still yields the introducer.
                Some('\x1b')
            }
            'e' => Some('\x1b'),
            'd' => Some('\x7f'),
            's' => Some(' '),
            'a' => Some('\x07'),
            'b' => Some('\x08'),
            'f' => Some('\x0c'),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'v' => Some('\x0b'),
            '\\' => Some('\\'),
            'x' => {
                let mut value: u32 = 0;
                let mut digits = 0;
                while digits < 2 {
                    match chars.get(*i).and_then(|d| d.to_digit(16)) {
                        Some(d) => {
                            value = value * 16 + d;
                            *i += 1;
                            digits += 1;
                        }
                        None => break,
                    }
                }
                char::from_u32(value)
            }
            '0'..='7' => {
                let mut value: u32 = esc as u32 - '0' as u32;
                let mut digits = 1;
                while digits < 3 {
                    match chars.get(*i) {
                        Some(d @ '0'..='7') => {
                            value = value * 8 + (*d as u32 - '0' as u32);
                            *i += 1;
                            digits += 1;
                        }
                        _ => break,
                    }
                }
                char::from_u32(value)
            }
            other => Some(other),
        }
    }
    let chars: Vec<char> = written.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        // \M- is the one prefix form: ESC, then the following unit
        // decoded in place (which may itself be \C-x).
        if chars[i] == '\\'
            && matches!(chars.get(i + 1), Some('M') | Some('m'))
            && chars.get(i + 2) == Some(&'-')
        {
            out.push('\x1b');
            i += 3;
            // A nested \C- after \M- decodes through one_unit's control
            // arm; a plain char passes through.
            if let Some(unit) = one_unit(&chars, &mut i) {
                out.push(unit);
            }
            continue;
        }
        match one_unit(&chars, &mut i) {
            Some(unit) => out.push(unit),
            None => break,
        }
    }
    out
}

/// rubash#1722: the decoded binding table for the editor's active
/// keymap family, rebuilt when the bind registry's generation moves.
/// Emacs mode (the default) matches the emacs-standard map plus the
/// emacs-meta / emacs-ctlx submaps — in GNU those are reached through
/// the ESC / C-x prefixes, which the flat sequence match subsumes.
/// `set editing-mode vi` (registry state) switches to the vi-insert
/// family. Registered entries carry the concrete keymap they were
/// bound in — the registry resolves a keymap-less registration to
/// its then-current keymap (rubash#2386) — and match by it; a
/// keymap-less entry constructed outside the registry still counts
/// for either family.
pub(super) fn bind_table_for<'a>(
    executor: &Executor,
    st: &'a mut EditState,
) -> &'a [(Vec<char>, crate::shell::bind_registry::BindKind)] {
    use crate::shell::bind_registry::normalize_keymap_name;
    let generation = executor.bind_registry_generation();
    let stale = !matches!(&st.bind_cache, Some((gen, _)) if *gen == generation);
    if stale {
        let vi = executor.bind_editing_mode().as_deref() == Some("vi");
        let in_family = |entry: &crate::shell::bind_registry::BindEntry| {
            let keymap = entry.keymap.as_deref().map(normalize_keymap_name);
            matches!(
                (vi, keymap),
                (_, None)
                    | (false, Some("emacs-standard" | "emacs-meta" | "emacs-ctlx"))
                    | (true, Some("vi-insert"))
            )
        };
        let snapshot = executor.bind_registry_snapshot();
        let mut table: Vec<(Vec<char>, crate::shell::bind_registry::BindKind)> = snapshot
            .iter()
            .filter(|entry| {
                in_family(entry)
                    && !matches!(
                        entry.kind,
                        crate::shell::bind_registry::BindKind::Keymap { .. }
                    )
            })
            .map(|entry| (decode_bind_keyseq(&entry.keyseq), entry.kind.clone()))
            .filter(|(seq, _)| !seq.is_empty())
            .collect();
        // A keymap-valued entry (rubash#2923) is a prefix to the
        // editor: the target map's own session bindings compose
        // under it, and the target's ANYOTHERKEY fallback fires at
        // the bare prefix. One level only — this flat dispatch has
        // no deeper keymap nesting to mirror, and the engine's own
        // DEFAULT submap rows are the default dispatch's business,
        // not this table's.
        let registry = executor.bind_registry();
        let registry = registry.borrow();
        for entry in snapshot.iter().filter(|entry| in_family(entry)) {
            let crate::shell::bind_registry::BindKind::Keymap { name } = &entry.kind else {
                continue;
            };
            let target = normalize_keymap_name(name);
            let prefix = decode_bind_keyseq(&entry.keyseq);
            if prefix.is_empty() {
                continue;
            }
            for inner in snapshot.iter().filter(|inner| {
                !matches!(
                    inner.kind,
                    crate::shell::bind_registry::BindKind::Keymap { .. }
                ) && inner.keymap.as_deref().map(normalize_keymap_name) == Some(target)
            }) {
                let mut seq = prefix.clone();
                seq.extend(decode_bind_keyseq(&inner.keyseq));
                if !seq.is_empty() {
                    table.push((seq, inner.kind.clone()));
                }
            }
            if let Some(fallback) = registry.keymap_fallback(target) {
                table.push((prefix, fallback.clone()));
            }
        }
        st.bind_cache = Some((generation, table));
    }
    match &st.bind_cache {
        Some((_, table)) => table,
        None => &[],
    }
}

/// rubash#1722: readline's keymap dispatch (_rl_dispatch,
/// lib/readline/readline.c:873 _rl_dispatch, driven per key from
/// readline.c:690): a key sequence registered through `bind` fires
/// before the built-in default bindings. An exact match runs its
/// binding — a `bind -x` shell command through the READLINE_LINE /
/// READLINE_POINT / READLINE_MARK protocol (bashline.c:4593
/// bash_execute_unix_command, via Executor::run_bind_x_command), a
/// readline function, or a macro (whose text re-enters the dispatch as
/// if typed). A strict prefix of a longer binding parks the char
/// until the sequence resolves; a sequence that matches nothing
/// replays its parked chars through the default dispatch (an unbound
/// ESC [ A still walks history) and re-dispatches the current char.
pub(super) fn dispatch_edit_key(
    executor: &mut Executor,
    st: &mut EditState,
    c: char,
) -> EditOutcome {
    if st.pending_keyseq.is_empty() && bind_table_for(executor, st).is_empty() {
        return apply_default_edit_char(executor, st, c);
    }
    let mut candidate: Vec<char> = st.pending_keyseq.chars().collect();
    candidate.push(c);
    let (exact, is_prefix) = {
        let table = bind_table_for(executor, st);
        let exact = table
            .iter()
            .find(|(seq, _)| *seq == candidate)
            .map(|(_, kind)| kind.clone());
        let is_prefix = table
            .iter()
            .any(|(seq, _)| seq.len() > candidate.len() && seq[..candidate.len()] == candidate[..]);
        (exact, is_prefix)
    };
    match exact {
        Some(kind) if !is_prefix => {
            st.pending_keyseq.clear();
            run_bound_kind(executor, st, &kind, c)
        }
        Some(_) => {
            // Bound, but also the prefix of a longer binding: GNU
            // waits for the disambiguating key.
            st.pending_keyseq = candidate.iter().collect();
            EditOutcome::None
        }
        None if is_prefix => {
            st.pending_keyseq = candidate.iter().collect();
            EditOutcome::None
        }
        None => {
            if st.pending_keyseq.is_empty() {
                return apply_default_edit_char(executor, st, c);
            }
            let parked: Vec<char> = std::mem::take(&mut st.pending_keyseq).chars().collect();
            for parked_char in parked {
                let outcome = apply_default_edit_char(executor, st, parked_char);
                if !matches!(outcome, EditOutcome::None) {
                    return outcome;
                }
            }
            apply_edit_char(executor, st, c)
        }
    }
}

/// Run one fired binding (see dispatch_edit_key).
pub(super) fn run_bound_kind(
    executor: &mut Executor,
    st: &mut EditState,
    kind: &crate::shell::bind_registry::BindKind,
    key: char,
) -> EditOutcome {
    use crate::shell::bind_registry::BindKind;
    match kind {
        BindKind::Execute { command } => {
            // A fired binding is an intervening action: it breaks
            // the consecutive-completion chain.
            st.completion_tabbed = false;
            // bash_execute_unix_command's protocol, in the engine's
            // character offsets: the command sees the current buffer
            // and point, and its READLINE_LINE / READLINE_POINT writes
            // replace them (Executor::run_bind_x_command owns the
            // set/run/read-back/unbind cycle).
            let point = st.buffer[..st.cursor.min(st.buffer.len())].chars().count();
            let mark = st
                .mark
                .map(|m| st.buffer[..m.min(st.buffer.len())].chars().count())
                .unwrap_or(point);
            let command = command.clone();
            let line = st.buffer.clone();
            let outcome = executor.run_bind_x_command(&command, &line, point, mark);
            if let Some(new_line) = outcome.line {
                st.buffer = new_line;
                st.history_index = None;
            }
            let line_chars = st.buffer.chars().count();
            let point_chars = outcome.point.unwrap_or(line_chars).min(line_chars);
            st.cursor = st
                .buffer
                .char_indices()
                .nth(point_chars)
                .map(|(byte, _)| byte)
                .unwrap_or(st.buffer.len());
            if let Some(mark_chars) = outcome.mark {
                let mark_chars = mark_chars.min(line_chars);
                st.mark = Some(
                    st.buffer
                        .char_indices()
                        .nth(mark_chars)
                        .map(|(byte, _)| byte)
                        .unwrap_or(st.buffer.len()),
                );
            }
            EditOutcome::None
        }
        BindKind::Function { name } => {
            // The completion functions keep the chain; every
            // other fired function breaks it.
            if !matches!(
                name.as_str(),
                "complete" | "menu-complete" | "possible-completions"
            ) {
                st.completion_tabbed = false;
            }
            run_readline_function(executor, st, name, key)
        }
        BindKind::Keymap { .. } => {
            // Unreachable: bind_table_for expands keymap-valued
            // entries into composed rows (and the target's fallback
            // at the bare prefix) and never emits the kind itself.
            // A keymap value cannot "fire" — it only prefixes.
            EditOutcome::None
        }
        BindKind::Macro { text } => {
            // readline feeds macro text back through the dispatch as
            // if it had been typed (rl_executing_macro).
            let text = text.clone();
            let mut outcome = EditOutcome::None;
            for macro_char in text.chars() {
                outcome = apply_edit_char(executor, st, macro_char);
                if !matches!(outcome, EditOutcome::None) {
                    break;
                }
            }
            outcome
        }
    }
}

/// Word span helpers for the readline function bindings: a word is a
/// run of alphanumeric-or-underscore chars (readline's rl_backward_word
/// word definition, misc.c/word boundaries over rl_alphabetic plus the
/// shell's `_`).
pub(super) fn edit_prev_boundary(buffer: &str, mut i: usize) -> usize {
    i = i.saturating_sub(1).min(buffer.len());
    while i > 0 && !buffer.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub(super) fn edit_is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Start of the word rl_backward_word would move to: skip any non-word
/// run backwards, then the word run itself.
pub(super) fn edit_word_start(buffer: &str, cursor: usize) -> usize {
    let mut start = cursor.min(buffer.len());
    while start > 0 {
        let prev = edit_prev_boundary(buffer, start);
        let ch = buffer[prev..].chars().next().unwrap_or(' ');
        if edit_is_word_char(ch) {
            break;
        }
        start = prev;
    }
    while start > 0 {
        let prev = edit_prev_boundary(buffer, start);
        let ch = buffer[prev..].chars().next().unwrap_or(' ');
        if !edit_is_word_char(ch) {
            break;
        }
        start = prev;
    }
    start
}

pub(super) fn edit_word_end(buffer: &str, cursor: usize) -> usize {
    let mut end = cursor.min(buffer.len());
    // skip the non-word run, then the word run (rl_forward_word).
    while end < buffer.len() {
        let ch = buffer[end..].chars().next().unwrap_or(' ');
        if ch.is_alphanumeric() || ch == '_' {
            break;
        }
        end += ch.len_utf8();
    }
    while end < buffer.len() {
        let ch = buffer[end..].chars().next().unwrap_or(' ');
        if ch.is_alphanumeric() || ch == '_' {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    end
}

/// The longest common prefix of `items`, char-wise (complete.c's
/// match insertion computes the same over the match list).
pub(super) fn common_prefix(items: &[String]) -> String {
    let mut iter = items.iter();
    let first = match iter.next() {
        Some(first) => first,
        None => return String::new(),
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in iter {
        let chars: Vec<char> = item.chars().collect();
        let mut n = 0;
        while n < prefix.len() && n < chars.len() && prefix[n] == chars[n] {
            n += 1;
        }
        prefix.truncate(n);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

/// Whether a candidate names a directory for the append and
/// display decisions: the engine's own classification when it
/// marked one, else GNU's display-time stat (complete.c's
/// path_isdir, following links) — the stat is only meaningful for
/// filename-flavored attempts, whose candidates' text is a path
/// relative to the shell's working directory.
pub(super) fn candidate_is_directory<S: BuildHasher>(
    candidate: &crate::api::capabilities::Candidate,
    policy: &crate::api::capabilities::CompletionPolicy,
    env_vars: &std::collections::HashMap<String, String, S>,
) -> bool {
    use crate::api::capabilities::CandidateKind;
    if candidate.kind == Some(CandidateKind::Directory) {
        return true;
    }
    if policy.filename_completion_desired {
        // The stat resolves against the shell's cwd, which in
        // this engine is the session cwd (a state field), not
        // the process cwd — anchor the candidate explicitly,
        // the G-02 discipline the generators already follow.
        let anchored = crate::executor::path::anchor_at_session_cwd(
            crate::executor::path::shell_path_to_windows(&candidate.text, env_vars),
            env_vars,
        );
        return std::fs::metadata(anchored)
            .map(|m| m.is_dir())
            .unwrap_or(false);
    }
    false
}

/// Quote one completion insertion the way readline does
/// (complete.c's filename quoting under rl_filename_quoting_desired
/// / rl_full_quoting_desired): only filename-flavored attempts
/// quote at all, and the quoting follows the quote context the
/// completed word sits in — inside single quotes only the quote
/// itself is special, inside double quotes the dollar set is,
/// unquoted matches use Bash's default backslash table.
pub(super) fn quote_completion_insertion(
    text: &str,
    policy: &crate::api::capabilities::CompletionPolicy,
    line: &str,
    word_start: usize,
) -> String {
    if !completion_quoting_desired(policy) {
        return text.to_string();
    }
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = line[..word_start.min(line.len())].chars();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            }
        } else if in_double {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => in_double = false,
                _ => {}
            }
        } else {
            match c {
                '\\' => {
                    chars.next();
                }
                '\'' => in_single = true,
                '"' => in_double = true,
                _ => {}
            }
        }
    }
    let mut out = String::with_capacity(text.len());
    if in_single {
        for c in text.chars() {
            if c == '\'' {
                out.push_str("'\\''");
            } else {
                out.push(c);
            }
        }
    } else if in_double {
        for c in text.chars() {
            if matches!(c, '"' | '$' | '`' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
    } else {
        // complete.c:1836 make_quoted_replacement selects whether
        // to quote. bashline.c:4480 bash_quote_filename then uses
        // sh_backslash_quote's default table for the entire match.
        if !text.chars().any(|c| FILENAME_QUOTE_CHARACTERS.contains(c))
            && !crate::builtins::complete::completion_quote_context(
                line,
                line.len(),
                &line[word_start..],
            )
            .found_quote
        {
            return text.to_owned();
        }
        for (i, c) in text.chars().enumerate() {
            if crate::builtins::quoting::bstab_needs_quote(c) || (i == 0 && c == '#') {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

/// Whether readline quotes a completed match at all (complete.c:364-365
/// `QUOTING_DESIRED`, :1836 `make_quoted_replacement`): full quoting, or
/// filename completion with filename quoting on — read here through the
/// engine's policy, whose filenames-intent bit is the widened form of
/// `rl_filename_completion_desired` (niubash#863 GAP-11). `-o noquote`
/// turns it off.
pub(super) fn completion_quoting_desired(
    policy: &crate::api::capabilities::CompletionPolicy,
) -> bool {
    (policy.filename_quoting_desired || policy.full_quoting_desired)
        && (policy.filenames_intent
            || policy.filename_completion_desired
            || policy.full_quoting_desired)
}

/// bashline.c:317 `default_filename_quote_characters`: a match holding
/// one of these is quoted on insertion (complete.c:1848-1851).
pub(super) const FILENAME_QUOTE_CHARACTERS: &str = " \t\n\\\"'@<>=;|&()#$`?*[!:{~";

/// lib/sh/shquote.c:95 `sh_single_quote`.
pub(super) fn sh_single_quote(text: &str) -> String {
    if text == "'" {
        return "\\'".to_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        out.push(c);
        if c == '\'' {
            out.push_str("\\''");
        }
    }
    out.push('\'');
    out
}

/// lib/sh/shquote.c:134 `sh_double_quote`: backslash the characters the
/// shell escapes inside double quotes (syntax.c:23-109 CBSDQUOTE) — but
/// not a newline, since `sh_double_quote` skips it (a backslash-newline
/// pair disappears inside double quotes).
pub(super) fn sh_double_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if matches!(c, '$' | '`' | '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// lib/sh/shquote.c:181 `sh_mkdoublequoted`: only the double quote
/// character is escaped; an expansion character stays live.
pub(super) fn sh_mkdoublequoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if c == '"' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// bashline.c `bash_quote_filename`, the arms a match completed inside an
/// unclosed quote takes (complete.c:1821 `make_quoted_replacement` quotes
/// only when the match holds a filename quote character; the user's
/// opening quote selects the style): `'` single-quotes, `"` double-quotes
/// — leaving `$` or a backquote unescaped when the match holds one
/// (`COMPLETE_DQUOTE2`, bashline.c `bash_check_expchar`). With several
/// matches the closing quote is cut off: the common denominator is
/// inserted into the still-open quote.
pub(super) fn quote_quoted_completion(
    text: &str,
    policy: &crate::api::capabilities::CompletionPolicy,
    quote_char: char,
    multiple: bool,
) -> String {
    if !completion_quoting_desired(policy)
        || !text.chars().any(|c| FILENAME_QUOTE_CHARACTERS.contains(c))
    {
        return text.to_string();
    }
    let dquote2 = text.contains('$') || (!text.starts_with('~') && text.contains('`'));
    let mut out = match quote_char {
        '\'' => sh_single_quote(text),
        '"' if dquote2 => sh_mkdoublequoted(text),
        _ => sh_double_quote(text),
    };
    if multiple {
        out.pop();
    }
    out
}

/// Insert a match into a word that sits inside an unclosed quote —
/// readline's own insertion for that word, complete.c:1867 `insert_match`
/// and :1924 `append_to_match`. The match is quoted in the typed quote's
/// style (so the typed opening quote is kept, never doubled), a closing
/// quote already on the line is not doubled either, and a single match
/// gets the closing quote it lacks plus the append character — except a
/// directory, which gets `/` and nothing else. `open_quote` is what
/// `completion_open_quote` found: the start of the completed text and the
/// quote character. Returns whether the line changed.
pub(super) fn insert_quoted_completion(
    mark_directory: Option<bool>,
    st: &mut EditState,
    candidates: &[crate::api::capabilities::Candidate],
    policy: &crate::api::capabilities::CompletionPolicy,
    line: &str,
    point: usize,
    open_quote: (usize, char),
) -> bool {
    let (start, quote_char) = open_quote;
    let single = candidates.len() == 1;
    let insertion = if single {
        candidates[0].text.clone()
    } else {
        let texts: Vec<String> = candidates.iter().map(|c| c.text.clone()).collect();
        common_prefix(&texts)
    };
    // rl_complete_internal inserts only a non-empty denominator
    // (complete.c:2169 `if (*matches[0])`); the typed word is never
    // deleted.
    if insertion.is_empty() {
        return false;
    }
    let replacement = quote_quoted_completion(&insertion, policy, quote_char, !single);
    // Don't double an opening quote character.
    let start = if replacement.starts_with(quote_char) && line[..start].ends_with(quote_char) {
        start - quote_char.len_utf8()
    } else {
        start
    };
    // Don't double a closing quote character.
    let mut end = point;
    if line[end..].starts_with(quote_char) && replacement.ends_with(quote_char) {
        end += quote_char.len_utf8();
    }
    // complete.c:1976,1983 `rl_point == rl_end` once the match is in:
    // nothing follows the replaced range.
    let at_end = line[end..].is_empty();
    let mut buffer = String::with_capacity(line.len() + replacement.len() + 2);
    buffer.push_str(&line[..start]);
    buffer.push_str(&replacement);
    let mut cursor = start + replacement.len();
    if single {
        let mut tail = String::new();
        if !buffer.ends_with(quote_char) {
            tail.push(quote_char);
        }
        if !policy.suppress_append {
            tail.push(' ');
        }
        if let Some(mark) = mark_directory {
            // No double slash at the end of the line, none before a `/`
            // the line already holds after the match.
            if mark && !(at_end && buffer.ends_with('/')) && !line[end..].starts_with('/') {
                buffer.push('/');
                cursor += 1;
            }
        } else if at_end && !tail.is_empty() {
            buffer.push_str(&tail);
            cursor += tail.len();
        }
    }
    buffer.push_str(&line[end..]);
    if buffer == line {
        return false;
    }
    st.buffer = buffer;
    st.cursor = cursor;
    st.history_index = None;
    true
}

/// The display form of one match (display.c's fnprint): control
/// characters print in caret notation (^G, ^J, ^?) instead of
/// reaching the terminal raw, where they would ring bells, move
/// the cursor, or inject line breaks into the repainted prompt.
pub(super) fn completion_display_form(text: &str) -> String {
    if !text.chars().any(char::is_control) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        if c.is_control() {
            out.push('^');
            out.push(char::from_u32((c as u32) ^ 0x40).unwrap_or('?'));
        } else {
            out.push(c);
        }
    }
    out
}

/// The line terminator the match-list display is joined and wrapped
/// with: the bytes GNU readline puts on the wire. Every listed line
/// ends in `rl_crlf()` (lib/readline/complete.c:1594
/// rl_display_match_list; terminal.c:845 rl_crlf is a bare `\n` on a
/// termios system) and `prepare_terminal_settings` (rltty.c:515)
/// leaves `c_oflag` alone — as [`TtyRawGuard`] does — so a POSIX
/// tty's ONLCR turns each `\n` into CR LF. Writing a literal `\r\n`
/// there doubles the carriage return (`\r\r\n` on the wire): the
/// #2905 bash-completion battery read an empty line between every
/// pair of listed candidates (rubash#4685). A non-tty receiver gets
/// the same bare `\n` GNU writes (no output processing). The Windows
/// console has no output post-processing translation, so the explicit
/// `\r\n` stays there.
pub(super) fn completion_list_eol() -> &'static str {
    if cfg!(windows) {
        "\r\n"
    } else {
        "\n"
    }
}

/// Format the match list for the reader loops (display.c's
/// rl_display_match_list): matches sorted unless the governing
/// policy says nosort, exact duplicates removed, directory matches
/// carrying a trailing slash while mark-directories is in force.
/// Layout is one match per line when completion-display-width is
/// 0, else column-major columns within the display width (the
/// variable's value when positive, else COLUMNS, else 80).
/// Return the printable portion of a filename completion candidate
/// (GNU readline `lib/readline/complete.c:printable_part`).
/// For filename-flavored completions, only the basename after the last
/// `/` is displayed; if the candidate ends with `/` (and is not `"/"`
/// itself), return the component after the previous `/` if one exists.
pub(super) fn completion_printable_part(pathname: &str) -> &str {
    let Some(last_slash) = pathname.rfind('/') else {
        return pathname;
    };
    if last_slash + 1 == pathname.len() {
        if last_slash == 0 {
            return pathname;
        }
        return pathname[..last_slash]
            .rfind('/')
            .map(|prev| &pathname[prev + 1..])
            .unwrap_or(pathname);
    }
    &pathname[last_slash + 1..]
}

pub(super) fn format_completion_display(
    candidates: &[crate::api::capabilities::Candidate],
    policy: &crate::api::capabilities::CompletionPolicy,
    display_width: Option<i64>,
    mark_directories: bool,
    executor: &Executor,
) -> String {
    let filename_display = policy.filenames_intent || policy.filename_completion_desired;
    let mut entries: Vec<(String, bool)> = candidates
        .iter()
        .map(|candidate| {
            let is_dir =
                mark_directories && candidate_is_directory(candidate, policy, executor.env_vars());
            (candidate.text.clone(), is_dir)
        })
        .collect();
    if policy.sort_matches {
        entries.sort_by(|a, b| a.0.cmp(&b.0));
    }
    entries.dedup_by(|a, b| a.0 == b.0);
    let items: Vec<String> = entries
        .into_iter()
        .map(|(text, is_dir)| {
            let display = if filename_display {
                completion_printable_part(&text)
            } else {
                text.as_str()
            };
            let mut rendered = display.to_string();
            if is_dir && !rendered.ends_with('/') {
                rendered.push('/');
            }
            completion_display_form(&rendered)
        })
        .collect();
    let width = match display_width {
        Some(0) => return items.join(completion_list_eol()),
        Some(w) if w > 0 => w as usize,
        _ => executor
            .get_env("COLUMNS")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(80),
    };
    let maxlen = items.iter().map(|i| i.chars().count()).max().unwrap_or(0);
    let colwidth = maxlen + 2;
    let ncols = (width / colwidth).max(1);
    if ncols <= 1 {
        return items.join(completion_list_eol());
    }
    let nrows = items.len().div_ceil(ncols);
    let mut lines = Vec::with_capacity(nrows);
    for row in 0..nrows {
        let mut line = String::new();
        for col in 0..ncols {
            let idx = col * nrows + row;
            if idx >= items.len() {
                break;
            }
            let item = &items[idx];
            line.push_str(item);
            if (col + 1) * nrows + row < items.len() {
                for _ in item.chars().count()..colwidth {
                    line.push(' ');
                }
            }
        }
        lines.push(line);
    }
    lines.join(completion_list_eol())
}

/// Drive one completion attempt for the standalone editor
/// (lib/readline/complete.c's rl_complete_internal, in the
/// editor's terms): ask the Executor for the candidates at the
/// point, apply the insertion policy to the edit line, and stage
/// the match-list display when the attempt calls for one.
/// `insert` is false for rl_possible_completions, which never
/// edits the line and always lists.
///
/// The attempt itself — compspec resolution, COMP_* binding, the
/// -F/-C hooks, static generation, candidate filtering — is the
/// Executor's (complete_line_detailed, the same face the host
/// completer consumes). What lives here is only the editor's half
/// of readline: word-span replacement, quoting on insertion, the
/// append decision, and the list display.
pub(super) fn perform_completion(executor: &mut Executor, st: &mut EditState, insert: bool) {
    // Snapshot the registry variables the attempt consults, then
    // drop the borrow before the attempt runs shell code.
    let (disable, show_all, show_unmodified, query_items, display_width, mark_directories) = {
        let registry = executor.shell_state.bind_registry.borrow();
        let var = |name: &str| registry.variable_value(name).map(str::to_string);
        (
            var("disable-completion").as_deref() == Some("on"),
            var("show-all-if-ambiguous").as_deref() == Some("on"),
            var("show-all-if-unmodified").as_deref() == Some("on"),
            var("completion-query-items")
                .and_then(|v| v.trim().parse::<i64>().ok())
                .unwrap_or(100),
            var("completion-display-width").and_then(|v| v.trim().parse::<i64>().ok()),
            var("mark-directories").as_deref() != Some("off"),
        )
    };
    if disable {
        return;
    }
    let was_tabbed = st.completion_tabbed;
    st.completion_tabbed = true;
    let line = st.buffer.clone();
    let point = st.cursor.min(line.len());
    let (mut candidates, policy) = executor.complete_line_detailed(&line, point);
    if candidates.is_empty() {
        return;
    }
    let mut extended = false;
    // lib/readline/complete.c:1137 `_rl_find_completion_word`: a word
    // inside an unclosed quote is completed from the character after the
    // opening quote and inserted by readline's quoted-word rules
    // (rubash#4686).
    let open_quote = if insert {
        crate::builtins::complete::completion_open_quote(&line, point)
    } else {
        None
    };
    // complete.c:1924 append_to_match: a directory with marking off
    // still takes the directory branch (no space or closing quote).
    let mark_directory = (insert
        && candidates.len() == 1
        && candidate_is_directory(&candidates[0], &policy, executor.env_vars()))
    .then_some(mark_directories);
    if mark_directory.is_some() {
        // The engine marks directory candidates for host editors. Remove
        // that mark before quoting and applying readline's append rules.
        let text = &mut candidates[0].text;
        if text.len() > 1 && text.ends_with('/') {
            text.pop();
        }
    }
    if let Some(open_quote) = open_quote {
        extended = insert_quoted_completion(
            mark_directory,
            st,
            &candidates,
            &policy,
            &line,
            point,
            open_quote,
        );
    }
    if insert && open_quote.is_none() {
        let wordbreaks = crate::builtins::complete::comp_wordbreaks(&executor.shell_state.env_vars);
        let (word_start, _) =
            crate::builtins::complete::completion_word_span(&line, point, &wordbreaks);
        let typed = &line[word_start..point];
        let single = candidates.len() == 1;
        let insertion = if single {
            candidates[0].text.clone()
        } else {
            let texts: Vec<String> = candidates.iter().map(|c| c.text.clone()).collect();
            common_prefix(&texts)
        };
        // An ambiguous attempt edits the line only on readline's terms
        // (lib/readline/complete.c:2163 rl_complete_internal, the TAB, `!`
        // and `@` arms). TAB inserts the list's lowest common denominator
        // when it is non-empty — and an empty one over a non-empty typed
        // word is that word itself (complete.c:1453
        // compute_lcd_of_matches) — so the typed word is never deleted.
        // When the list shows at once (`!` = show-all-if-ambiguous, `@` =
        // show-all-if-unmodified) the denominator is inserted only when it
        // is at least as long as the typed text (`mlen >= tlen`).
        // Replacing the word with anything that merely differed from it
        // deleted it outright: `f 42,` + TAB with `0 1 2` gave `f ` where
        // GNU repaints `f 42,` and lists (bash 5.3.20, raw pty), and the
        // rubash#2905 battery's re-prompt regex timed out on the repaint
        // (`kcov -l 42,`).
        let inserts = single
            || if show_all || show_unmodified {
                insertion.len() >= typed.len()
            } else {
                !insertion.is_empty() || typed.is_empty()
            };
        let insertion = quote_completion_insertion(&insertion, &policy, &line[..point], word_start);
        extended = inserts && insertion != typed;
        if extended || single {
            let mut buffer = String::with_capacity(line.len() + insertion.len() + 1);
            buffer.push_str(&line[..word_start]);
            buffer.push_str(&insertion);
            let mut cursor = word_start + insertion.len();
            if let Some(mark) = mark_directory {
                if mark && !insertion.ends_with('/') && !line[point..].starts_with('/') {
                    buffer.push('/');
                    cursor += 1;
                }
            } else if single && !policy.suppress_append && point == line.len() {
                buffer.push(' ');
                cursor += 1;
            }
            buffer.push_str(&line[point..]);
            st.buffer = buffer;
            st.cursor = cursor;
            st.history_index = None;
        }
    }
    // The list display: shown for an ambiguous attempt when
    // show-all-if-ambiguous is set, when nothing was inserted and
    // the attempt is the second consecutive one, or when
    // show-all-if-unmodified applies; possible-completions always
    // lists. Past completion-query-items GNU asks "Display all N
    // possibilities?" first — this editor has no y/n sub-read at
    // the point, so it lists nothing rather than flooding (the
    // variable's -1 form, "never ask", always lists).
    let list = if !insert {
        true
    } else if candidates.len() <= 1 || (query_items >= 0 && candidates.len() as i64 > query_items) {
        false
    } else {
        show_all || (show_unmodified && !extended) || (!extended && was_tabbed)
    };
    if list {
        st.completion_display = Some(format_completion_display(
            &candidates,
            &policy,
            display_width,
            mark_directories,
            executor,
        ));
    }
}

/// The readline function bindings this editor can perform, by name
/// (bind.c's function table). Functions that only restyle the display
/// (clear-screen, redraw-current-line) are no-ops here — the console
/// path repaints after every key regardless, and the cooked path has
/// no repaint channel, exactly like the default dispatch's treatment.
/// Functions needing machinery this editor does not own (the kill
/// ring: yank/yank-pop; undo) consume the key without acting — the
/// bounded residual, recorded in the #1722 finisher report.
/// Completion (complete/menu-complete/possible-completions) left
/// that residual class with rubash#2905: the Executor owns the
/// attempt machinery, and perform_completion drives it.
pub(super) fn run_readline_function(
    executor: &mut Executor,
    st: &mut EditState,
    name: &str,
    key: char,
) -> EditOutcome {
    // One-char equivalents reuse the default dispatch arms verbatim.
    match name {
        "accept-line" | "newline" => apply_default_edit_char(executor, st, '\n'),
        "beginning-of-line" => apply_default_edit_char(executor, st, '\x01'),
        "end-of-line" => apply_default_edit_char(executor, st, '\x05'),
        "backward-char" => apply_default_edit_char(executor, st, '\x02'),
        "forward-char" => apply_default_edit_char(executor, st, '\x06'),
        "delete-char" => apply_default_edit_char(executor, st, '\x04'),
        "backward-delete-char" | "backward-rubout" => apply_default_edit_char(executor, st, '\x7f'),
        "kill-line" => apply_default_edit_char(executor, st, '\x0b'),
        "unix-line-discard" => apply_default_edit_char(executor, st, '\x15'),
        "previous-history" => apply_default_edit_char(executor, st, '\x10'),
        "next-history" => apply_default_edit_char(executor, st, '\x0e'),
        "operate-and-get-next" => apply_default_edit_char(executor, st, '\x0f'),
        "quoted-insert" => {
            st.quoted_insert = true;
            EditOutcome::None
        }
        "self-insert-command" | "self-insert" => {
            st.buffer.insert(st.cursor, key);
            st.cursor += key.len_utf8();
            EditOutcome::None
        }
        "abort" => {
            st.pending_keyseq.clear();
            EditOutcome::None
        }
        "backward-word" => {
            st.cursor = edit_word_start(&st.buffer, st.cursor);
            EditOutcome::None
        }
        "forward-word" => {
            st.cursor = edit_word_end(&st.buffer, st.cursor);
            EditOutcome::None
        }
        "backward-kill-word" | "unix-word-rubout" => {
            let start = edit_word_start(&st.buffer, st.cursor);
            st.buffer.drain(start..st.cursor);
            st.cursor = start;
            EditOutcome::None
        }
        "kill-word" => {
            let end = edit_word_end(&st.buffer, st.cursor);
            st.buffer.drain(st.cursor..end);
            EditOutcome::None
        }
        "transpose-chars" => {
            // rl_transpose_chars (misc.c): at end of line swap the two
            // chars before point (point stays); mid-line swap the
            // chars around point and advance past both.
            let chars: Vec<(usize, char)> = st.buffer.char_indices().collect();
            if chars.len() >= 2 {
                let idx_after = chars
                    .iter()
                    .position(|(byte, _)| *byte >= st.cursor)
                    .unwrap_or(chars.len());
                let (i, j, new_cursor) = if idx_after >= chars.len() {
                    (chars.len() - 2, chars.len() - 1, st.cursor)
                } else if idx_after == 0 {
                    (0, 1, chars[1].0 + chars[1].1.len_utf8())
                } else {
                    (
                        idx_after - 1,
                        idx_after,
                        chars[idx_after].0 + chars[idx_after].1.len_utf8(),
                    )
                };
                let (byte_i, ch_i) = chars[i];
                let (byte_j, ch_j) = chars[j];
                let mut rebuilt = String::with_capacity(st.buffer.len());
                rebuilt.push_str(&st.buffer[..byte_i]);
                rebuilt.push(ch_j);
                rebuilt.push_str(&st.buffer[byte_i + ch_i.len_utf8()..byte_j]);
                rebuilt.push(ch_i);
                rebuilt.push_str(&st.buffer[byte_j + ch_j.len_utf8()..]);
                st.buffer = rebuilt;
                st.cursor = new_cursor.min(st.buffer.len());
            }
            EditOutcome::None
        }
        "upcase-word" | "downcase-word" | "capitalize-word" => {
            let end = edit_word_end(&st.buffer, st.cursor);
            let word = st.buffer[st.cursor..end].to_string();
            let transformed = match name {
                "upcase-word" => word.to_uppercase(),
                "downcase-word" => word.to_lowercase(),
                _ => {
                    // rl_capitalize_word: upcase the word's first
                    // character, downcase the rest.
                    let mut chars = word.chars();
                    match chars.next() {
                        Some(first) => {
                            let mut out: String = first.to_uppercase().collect();
                            out.push_str(&chars.as_str().to_lowercase());
                            out
                        }
                        None => word,
                    }
                }
            };
            st.buffer.replace_range(st.cursor..end, &transformed);
            st.cursor += transformed.len();
            EditOutcome::None
        }
        "set-mark" => {
            st.mark = Some(st.cursor);
            EditOutcome::None
        }
        "exchange-point-and-mark" => {
            if let Some(mark) = st.mark {
                st.mark = Some(st.cursor);
                st.cursor = mark.min(st.buffer.len());
            }
            EditOutcome::None
        }
        "beginning-of-history" => {
            if session_entries_len(executor) > 0 {
                if st.history_index.is_none() {
                    st.saved_line = st.buffer.clone();
                }
                st.history_index = Some(0);
                if let Some(session) = executor.get_session_history() {
                    st.buffer = session.borrow().entries[0].clone();
                }
                st.cursor = st.buffer.len();
            }
            EditOutcome::None
        }
        "end-of-history" => {
            if st.history_index.is_some() {
                st.history_index = None;
                st.buffer = st.saved_line.clone();
                st.cursor = st.buffer.len();
            }
            EditOutcome::None
        }
        "reverse-search-history" => apply_edit_char(executor, st, '\x12'),
        "complete" => {
            perform_completion(executor, st, true);
            EditOutcome::None
        }
        "menu-complete" => {
            // GNU cycles the point through the matches; this editor
            // performs the shared completion attempt instead (the
            // insertion/list behavior of rl_complete). The cycling
            // refinement stays a noted residual.
            perform_completion(executor, st, true);
            EditOutcome::None
        }
        "possible-completions" => {
            perform_completion(executor, st, false);
            EditOutcome::None
        }
        // Display-only and not-yet-owned machinery: consume the key.
        _ => EditOutcome::None,
    }
}

/// The built-in default dispatch (readline's factory keymap): the
/// ESC-sequence stages and the control-char edit arms. Registered
/// bindings are consulted first (dispatch_edit_key); this is the
/// fallback every unbound or unresolvable key reaches.
pub(super) fn apply_default_edit_char(
    executor: &mut Executor,
    st: &mut EditState,
    c: char,
) -> EditOutcome {
    if c != '\t' {
        // Any default-dispatched key other than the completion
        // key breaks the consecutive-completion chain (see
        // EditState::completion_tabbed). The reset lives here,
        // not in apply_edit_char: chars parked toward a bound
        // key sequence have not edited anything yet, and a
        // `complete` bound to a non-TAB key must still see the
        // chain intact on its second consecutive press.
        st.completion_tabbed = false;
    }
    // ESC-sequence stages (see EditState::esc_stage).
    match st.esc_stage {
        1 => {
            st.esc_stage = if c == '[' || c == 'O' { 2 } else { 0 };
            return EditOutcome::None;
        }
        2 => {
            st.esc_stage = 0;
            match c {
                'A' => history_step_previous(executor, st),
                'B' => history_step_next(executor, st),
                'C' => move_cursor_forward(st),
                'D' => move_cursor_backward(st),
                _ => {}
            }
            return EditOutcome::None;
        }
        _ => {}
    }

    match c {
        '\n' | '\r' => {
            let line = std::mem::take(&mut st.buffer);
            st.cursor = 0;
            st.history_index = None;
            st.saved_line.clear();
            st.esc_stage = 0;
            EditOutcome::Accept {
                line,
                operate_and_get_next: None,
            }
        }
        '\x12' => {
            st.isearch = Some(ISearchState {
                search: String::new(),
                orig_buffer: st.buffer.clone(),
                orig_index: st.history_index,
                match_index: None,
            });
            EditOutcome::None
        }
        '\x0f' => {
            // rl_operate_and_get_next (readline/misc.c): accept the line
            // for execution, then preload the next readline with the entry
            // AFTER the accepted line (the caller preloads after the
            // command ran, when the history may have grown).
            let src_abs = st
                .history_index
                .map(|p| session_history_base(executor) + p + 1);
            let line = std::mem::take(&mut st.buffer);
            st.cursor = 0;
            st.esc_stage = 0;
            EditOutcome::Accept {
                line,
                operate_and_get_next: Some(src_abs),
            }
        }
        '\x10' => {
            // previous-history-line
            history_step_previous(executor, st);
            EditOutcome::None
        }
        '\x0e' => {
            // next-history-line
            history_step_next(executor, st);
            EditOutcome::None
        }
        '\x01' => {
            st.cursor = 0;
            EditOutcome::None
        }
        '\x05' => {
            st.cursor = st.buffer.len();
            EditOutcome::None
        }
        '\x02' => {
            move_cursor_backward(st);
            EditOutcome::None
        }
        '\x06' => {
            move_cursor_forward(st);
            EditOutcome::None
        }
        '\x0b' => {
            st.buffer.truncate(st.cursor);
            EditOutcome::None
        }
        '\x15' => {
            st.buffer.drain(..st.cursor);
            st.cursor = 0;
            EditOutcome::None
        }
        '\x7f' | '\x08' => {
            rubout_previous_char(st);
            EditOutcome::None
        }
        '\x04' => {
            // C-d: EOF on an empty buffer, delete-char otherwise.
            if st.buffer.is_empty() && st.history_index.is_none() {
                EditOutcome::Eof
            } else {
                delete_char_at(st);
                EditOutcome::None
            }
        }
        '\x03' => {
            // SIGINT-style abort: discard the edit line.
            st.buffer.clear();
            st.cursor = 0;
            st.history_index = None;
            st.saved_line.clear();
            EditOutcome::None
        }
        '\x16' => {
            st.quoted_insert = true;
            EditOutcome::None
        }
        '\x1b' => {
            // Escape sequences: stage the introducer; the final byte is
            // dispatched when it arrives (only arrows bind here).
            st.esc_stage = 1;
            EditOutcome::None
        }
        '\t' => {
            // rl_complete (lib/readline/complete.c): attempt
            // completion of the word at the point. This arm used to
            // fall through to the inert catch-all — the #1722
            // finisher recorded completion as machinery this editor
            // does not own, but the Executor owns the full attempt
            // (complete_line_detailed, the same face the host
            // completer consumes); rubash#2905 is the wiring.
            perform_completion(executor, st, true);
            EditOutcome::None
        }
        c if c >= ' ' => {
            st.buffer.insert(st.cursor, c);
            st.cursor += c.len_utf8();
            EditOutcome::None
        }
        _ => EditOutcome::None,
    }
}
