//! Regression pins for rubash#4729:
//! - Starting a `&`, `<(...)`, `>(...)`, or `coproc` child must NOT
//!   consume the parent's here-string / heredoc open on fd >= 3 when
//!   the child never reads that fd. GNU shares the open file
//!   description's offset, so the cursor only moves when a process
//!   actually reads (bash redir.c here_document_to_fd + fork share).
//! - rubash#4720 item 4 drained the parent's cursor unconditionally
//!   at hand-out (`materialize_ambient_text_fd` -> drain_input_to_eof),
//!   so the parent read EOF after any child start. Consumption must
//!   instead be written back from the carrier's shared position:
//!   a child that really reads still consumes (rubash#4598 item 4,
//!   see issue4518), a child that does not read consumes nothing.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash")
}

fn assert_parent_keeps_stream(script: &str, expected_stdout: &str) {
    let out = run_rubash(script);
    assert!(
        out.status.success(),
        "script={script:?} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        expected_stdout,
        "script={script:?} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).is_empty(),
        "script={script:?} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn issue4729_background_plain_child_does_not_drain_here_string() {
    assert_parent_keeps_stream(
        "exec 4<<< r\n: & wait\nread -r z <&4\necho \"1[$z]\"",
        "1[r]\n",
    );
}

#[test]
fn issue4729_background_subshell_child_does_not_drain_here_string() {
    assert_parent_keeps_stream(
        "exec 4<<< r\n( : ) & wait\nread -r z <&4\necho \"2[$z]\"",
        "2[r]\n",
    );
}

#[test]
fn issue4729_input_procsub_child_does_not_drain_here_string() {
    assert_parent_keeps_stream(
        "exec 4<<< r\n: <(:)\nread -r z <&4\necho \"3[$z]\"",
        "3[r]\n",
    );
}

#[test]
fn issue4729_output_procsub_child_does_not_drain_here_string() {
    assert_parent_keeps_stream(
        "exec 4<<< r\ntrue >(:)\nread -r z <&4\necho \"4[$z]\"",
        "4[r]\n",
    );
}

#[test]
fn issue4729_coproc_child_does_not_drain_here_string() {
    assert_parent_keeps_stream(
        "exec 4<<< r\ncoproc { :; }\nwait\nread -r z <&4\necho \"5[$z]\"",
        "5[r]\n",
    );
}

#[test]
fn issue4729_issue_repro_verbatim_all_five_faces() {
    // The reporter's exact script (rubash#4729): five faces in one
    // shell, each re-opening fd 4 on a fresh here-string.
    assert_parent_keeps_stream(
        "exec 4<<< r; : & wait; read -r z <&4; echo \"1[$z]\"\n\
         exec 4<<< r; ( : ) & wait; read -r z <&4; echo \"2[$z]\"\n\
         exec 4<<< r; : <(:); read -r z <&4; echo \"3[$z]\"\n\
         exec 4<<< r; true >(:); read -r z <&4; echo \"4[$z]\"\n\
         exec 4<<< r; coproc { :; }; wait; read -r z <&4; echo \"5[$z]\"",
        "1[r]\n2[r]\n3[r]\n4[r]\n5[r]\n",
    );
}

#[test]
fn issue4729_background_child_does_not_drain_heredoc() {
    assert_parent_keeps_stream(
        "exec 4<<'RUBASH_EOF'\nheredoc_body\nRUBASH_EOF\n: & wait\nread -r z <&4\necho \"H1[$z]\"",
        "H1[heredoc_body]\n",
    );
}

#[test]
fn issue4729_procsub_child_does_not_drain_heredoc() {
    assert_parent_keeps_stream(
        "exec 4<<'RUBASH_EOF'\nheredoc_body\nRUBASH_EOF\n: <(:)\nread -r z <&4\necho \"H2[$z]\"",
        "H2[heredoc_body]\n",
    );
}

#[test]
fn issue4729_background_child_does_not_drain_fd3_here_string() {
    assert_parent_keeps_stream(
        "exec 3<<< r\n: & wait\nread -r z <&3\necho \"F3[$z]\"",
        "F3[r]\n",
    );
}

#[test]
fn issue4729_partial_consumption_parent_reads_next_line() {
    // The background child really reads one line off the shared
    // description; the parent's next read must continue from the
    // line after it — consumption follows actual reads, neither
    // zero (child invisible) nor total (hand-out drain).
    assert_parent_keeps_stream(
        "exec 4<<'RUBASH_EOF'\nline1\nline2\nRUBASH_EOF\n\
         { read -r a <&4; echo \"child[$a]\"; } & wait\n\
         read -r b <&4\necho \"parent[$b]\"",
        "child[line1]\nparent[line2]\n",
    );
}

#[test]
fn issue4729_parent_read_first_line_then_handout_keeps_second() {
    // The parent consumes line1 itself, then hands the stream out
    // to a child that reads nothing; the parent must still own
    // line2 afterwards (hand-out base is the live cursor, and a
    // non-reading child moves nothing).
    assert_parent_keeps_stream(
        "exec 4<<'RUBASH_EOF'\nline1\nline2\nRUBASH_EOF\n\
         read -r a <&4\n: & wait\nread -r b <&4\necho \"[$a][$b]\"",
        "[line1][line2]\n",
    );
}
