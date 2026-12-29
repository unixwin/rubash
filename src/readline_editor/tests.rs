use super::*;

fn editor(initial: &str) -> LineEditor {
    LineEditor::new(initial, Vec::new(), None, None)
}

/// Feed a whole string; returns the end once the session finishes.
fn feed_str(ed: &mut LineEditor, ring: &mut Vec<String>, input: &str) -> Option<EditEnd> {
    for c in input.chars() {
        if let Feed::End(end) = ed.feed(c, ring) {
            return Some(end);
        }
    }
    None
}

#[test]
fn beginning_of_line_insert() {
    // Hunt rs03: `hello world` + C-a + typing lands at the front.
    let mut ring = Vec::new();
    let mut ed = editor("");
    assert_eq!(feed_str(&mut ed, &mut ring, "hello world\x01"), None);
    ed.feed('X', &mut ring);
    assert_eq!(ed.buffer(), "Xhello world");
}

#[test]
fn kill_and_yank_round_trip() {
    // Hunt rs07/rs25: C-u kills the line into the ring, C-y yanks
    // it back; text typed after the yank appends.
    let mut ring = Vec::new();
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "junk\x15\x19real");
    assert_eq!(ed.buffer(), "junkreal");
    assert_eq!(ring, vec!["junk".to_string()]);
}

#[test]
fn kill_line_then_yank_restores_tail() {
    // Hunt rs05 shape: C-k on "abc" at the start leaves "" and
    // the ring holds "abc".
    let mut ring = Vec::new();
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "abc\x01\x0b\x19");
    assert_eq!(ed.buffer(), "abc");
}

#[test]
fn meta_word_motions_and_kill() {
    // Hunt rs10/rs11: ESC-b moves to the word start, ESC-d kills
    // the word after the point.
    let mut ring = Vec::new();
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "foo bar\x1bb");
    assert_eq!(ed.cursor(), 4);
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "foo bar\x01\x1bd");
    assert_eq!(ed.buffer(), " bar");
}

#[test]
fn transpose_chars_at_end() {
    // Hunt rs12: "ab" + C-t -> "ba".
    let mut ring = Vec::new();
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "ab\x14");
    assert_eq!(ed.buffer(), "ba");
}

#[test]
fn initial_text_is_preloaded_with_cursor_after_it() {
    // Hunt rs13/rs14: -i text is in the buffer; DELs eat it.
    let mut ring = Vec::new();
    let mut ed = editor("INIT");
    assert_eq!(ed.buffer(), "INIT");
    feed_str(&mut ed, &mut ring, "\x7f\x7fOK");
    assert_eq!(ed.buffer(), "INOK");
}

#[test]
fn ctrl_d_empty_is_eof_nonempty_deletes() {
    // Hunt rs24: C-d on an empty buffer ends the read as EOF;
    // with text it deletes the char at the point.
    let mut ring = Vec::new();
    let mut ed = editor("");
    assert_eq!(ed.feed('\x04', &mut ring), Feed::End(EditEnd::Eof));
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "ab\x01\x04");
    assert_eq!(ed.buffer(), "b");
}

#[test]
fn char_limit_accepts() {
    // Hunt rs19: -n 3 accepts after the third character.
    let mut ring = Vec::new();
    let mut ed = LineEditor::new("", Vec::new(), Some(3), None);
    assert_eq!(
        feed_str(&mut ed, &mut ring, "abcdef"),
        Some(EditEnd::Accepted("abc".to_string()))
    );
}

#[test]
fn eol_delim_accepts_without_inserting() {
    // Hunt rs20: with -d ':', typing ':' ends the line.
    let mut ring = Vec::new();
    let mut ed = LineEditor::new("", Vec::new(), None, Some(':'));
    assert_eq!(
        feed_str(&mut ed, &mut ring, "ab:cd"),
        Some(EditEnd::Accepted("ab".to_string()))
    );
}

#[test]
fn history_recall_and_empty_history() {
    // Hunt rs26: Up recalls session history; with an empty
    // history (read lines are not added) nothing changes.
    let mut ring = Vec::new();
    let mut ed = LineEditor::new("", vec!["one".to_string()], None, None);
    feed_str(&mut ed, &mut ring, "\x10");
    assert_eq!(ed.buffer(), "one");
    feed_str(&mut ed, &mut ring, "\x0e");
    assert_eq!(ed.buffer(), "");
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "\x1b[A");
    assert_eq!(ed.buffer(), "");
}

#[test]
fn arrow_keys_move_and_delete() {
    let mut ring = Vec::new();
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "ab\x1b[D");
    assert_eq!(ed.cursor(), 1);
    feed_str(&mut ed, &mut ring, "\x1b[3~");
    assert_eq!(ed.buffer(), "a");
    feed_str(&mut ed, &mut ring, "\x1bOH");
    assert_eq!(ed.cursor(), 0);
}

#[test]
fn yank_pop_cycles_the_ring() {
    let mut ring = vec!["first".to_string(), "second".to_string()];
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "\x19");
    assert_eq!(ed.buffer(), "second");
    feed_str(&mut ed, &mut ring, "\x1by");
    assert_eq!(ed.buffer(), "first");
}

#[test]
fn word_rubout_keeps_the_separator() {
    // GNU rl_unix_word_rubout on "foo bar" leaves "foo ".
    let mut ring = Vec::new();
    let mut ed = editor("");
    feed_str(&mut ed, &mut ring, "foo bar\x17");
    assert_eq!(ed.buffer(), "foo ");
    assert_eq!(ring, vec!["bar".to_string()]);
}
