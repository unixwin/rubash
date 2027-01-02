use super::*;

impl LineEditor {
    pub(super) fn note_other(&mut self) {
        self.last_action = LastAction::Other;
    }

    pub(super) fn insert_char(&mut self, c: char) {
        self.buffer.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.note_other();
    }

    pub(super) fn rubout(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = prev_char_boundary(&self.buffer, self.cursor);
        self.buffer.drain(start..self.cursor);
        self.cursor = start;
        self.note_other();
    }

    pub(super) fn delete_char_at_cursor(&mut self) {
        if self.cursor < self.buffer.len() {
            let end = next_char_boundary(&self.buffer, self.cursor);
            self.buffer.drain(self.cursor..end);
        }
        self.note_other();
    }

    /// Record one kill (kill.c): an empty kill touches nothing; a kill
    /// immediately following another kill merges into the newest ring
    /// entry (appended for a forward kill, prepended for a backward
    /// one); anything else pushes a new entry.
    pub(super) fn kill(&mut self, ring: &mut Vec<String>, killed: String, forward: bool) {
        if killed.is_empty() {
            self.last_action = LastAction::Kill;
            return;
        }
        if self.last_action == LastAction::Kill {
            if let Some(top) = ring.last_mut() {
                if forward {
                    top.push_str(&killed);
                } else {
                    top.insert_str(0, &killed);
                }
                self.last_action = LastAction::Kill;
                return;
            }
        }
        ring.push(killed);
        if ring.len() > 60 {
            // rl_kill_ring_max is unbounded by default in GNU; the cap
            // only keeps a pathological session bounded — 60 is far
            // past anything the read face can observe.
            ring.remove(0);
        }
        self.last_action = LastAction::Kill;
    }

    pub(super) fn yank(&mut self, ring: &[String]) {
        let Some(top) = ring.last() else {
            self.note_other();
            return;
        };
        let text = top.clone();
        self.yank_start = self.cursor;
        self.yank_len = text.len();
        self.buffer.insert_str(self.cursor, &text);
        self.cursor += text.len();
        self.last_action = LastAction::Yank {
            ring_index: ring.len() - 1,
        };
    }

    pub(super) fn yank_pop(&mut self, ring: &[String]) {
        let LastAction::Yank { ring_index } = self.last_action else {
            return;
        };
        if ring.is_empty() {
            return;
        }
        let next = if ring_index == 0 {
            ring.len() - 1
        } else {
            ring_index - 1
        };
        let text = ring[next].clone();
        self.buffer
            .drain(self.yank_start..self.yank_start + self.yank_len);
        self.buffer.insert_str(self.yank_start, &text);
        self.cursor = self.yank_start + text.len();
        self.yank_len = text.len();
        self.last_action = LastAction::Yank { ring_index: next };
    }

    pub(super) fn transpose_chars(&mut self) {
        // rl_transpose_chars (text.c): at the end of the line swap the
        // last two chars; in the middle swap the char before the point
        // with the char at it and advance one.
        let len = self.buffer.len();
        if self.cursor == 0 || len < 2 {
            return;
        }
        let (first, second) = if self.cursor >= len {
            let second = prev_char_boundary(&self.buffer, len);
            let first = prev_char_boundary(&self.buffer, second);
            (first, second)
        } else {
            let first = prev_char_boundary(&self.buffer, self.cursor);
            (first, self.cursor)
        };
        let second_end = next_char_boundary(&self.buffer, second);
        let ch_first: String = self.buffer[first..second].to_string();
        let ch_second: String = self.buffer[second..second_end].to_string();
        self.buffer
            .replace_range(first..second_end, &format!("{ch_second}{ch_first}"));
        if self.cursor < len {
            self.cursor = second_end;
        }
        self.note_other();
    }

    pub(super) fn transpose_words(&mut self) {
        // rl_transpose_words (text.c): swap the word before the point
        // with the word after it; the point ends after both.
        let w1_end = {
            let mut e = self.cursor.min(self.buffer.len());
            while e > 0 && !is_word_char(char_at(&self.buffer, e - 1)) {
                e = prev_char_boundary(&self.buffer, e);
            }
            e
        };
        let w1_start = word_start_before(&self.buffer, w1_end);
        if w1_start == w1_end {
            return;
        }
        let mut w2_start = w1_end;
        while w2_start < self.buffer.len() && !is_word_char(char_at(&self.buffer, w2_start)) {
            w2_start = next_char_boundary(&self.buffer, w2_start);
        }
        if w2_start >= self.buffer.len() {
            return;
        }
        let w2_end = word_end_after(&self.buffer, w2_start);
        let word1 = self.buffer[w1_start..w1_end].to_string();
        let gap = self.buffer[w1_end..w2_start].to_string();
        let word2 = self.buffer[w2_start..w2_end].to_string();
        self.buffer
            .replace_range(w1_start..w2_end, &format!("{word2}{gap}{word1}"));
        self.cursor = w2_end;
        self.note_other();
    }

    pub(super) fn change_word_case(&mut self, up: bool, capitalize: bool) {
        // rl_upcase_word / rl_downcase_word / rl_capitalize_word
        // (text.c): operate on the word at/after the point; the point
        // ends after the word.
        let start = {
            let mut s = self.cursor;
            while s < self.buffer.len() && !is_word_char(char_at(&self.buffer, s)) {
                s = next_char_boundary(&self.buffer, s);
            }
            s
        };
        let end = word_end_after(&self.buffer, start);
        if start >= end {
            return;
        }
        let word = self.buffer[start..end].to_string();
        let changed: String = if capitalize {
            let mut out = String::with_capacity(word.len());
            for (i, ch) in word.chars().enumerate() {
                if i == 0 {
                    out.extend(ch.to_uppercase());
                } else {
                    out.extend(ch.to_lowercase());
                }
            }
            out
        } else if up {
            word.to_uppercase()
        } else {
            word.to_lowercase()
        };
        self.buffer.replace_range(start..end, &changed);
        self.cursor = start + changed.len();
        self.note_other();
    }

    pub(super) fn history_previous(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let idx = match self.history_index {
            None => {
                self.saved_line = self.buffer.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_index = Some(idx);
        self.buffer = self.history[idx].clone();
        self.cursor = self.buffer.len();
        self.note_other();
    }

    pub(super) fn history_next(&mut self) {
        let Some(idx) = self.history_index else {
            return;
        };
        if idx + 1 < self.history.len() {
            self.history_index = Some(idx + 1);
            self.buffer = self.history[idx + 1].clone();
        } else {
            self.history_index = None;
            self.buffer = self.saved_line.clone();
        }
        self.cursor = self.buffer.len();
        self.note_other();
    }
}

/// readline's word character for the emacs word commands
/// (rl_alphabetic: alphanumeric or `_`).
fn is_word_char(c: Option<char>) -> bool {
    matches!(c, Some(ch) if ch.is_alphanumeric() || ch == '_')
}

fn char_at(text: &str, byte: usize) -> Option<char> {
    text[byte..].chars().next()
}

pub(super) fn prev_char_boundary(text: &str, at: usize) -> usize {
    let mut i = at.min(text.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub(super) fn next_char_boundary(text: &str, at: usize) -> usize {
    let mut i = at.min(text.len());
    if i >= text.len() {
        return text.len();
    }
    i += 1;
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Start of the word ending at or before `at` (rl_backward_word:
/// skip non-word characters back, then word characters back).
pub(super) fn word_start_before(text: &str, at: usize) -> usize {
    let mut i = at.min(text.len());
    while i > 0 && !is_word_char(char_at(text, prev_char_boundary(text, i))) {
        i = prev_char_boundary(text, i);
    }
    while i > 0 && is_word_char(char_at(text, prev_char_boundary(text, i))) {
        i = prev_char_boundary(text, i);
    }
    i
}

/// End of the word starting at or after `at` (rl_forward_word: skip
/// non-word characters forward, then word characters forward; the
/// point lands at the word's end).
pub(super) fn word_end_after(text: &str, at: usize) -> usize {
    let mut i = at.min(text.len());
    while i < text.len() && !is_word_char(char_at(text, i)) {
        i = next_char_boundary(text, i);
    }
    while i < text.len() && is_word_char(char_at(text, i)) {
        i = next_char_boundary(text, i);
    }
    i
}
