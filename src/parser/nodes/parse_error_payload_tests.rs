//! rubash#4209 slice 1: typed parse-error payload and `CommandKind`
//! scaffolding tests. The oracle throughout is the LEGACY assignment
//! encoding every executor/api consumer still decodes: the typed
//! helpers must reproduce it byte-for-byte, and the legacy fixtures
//! must decode to the same typed payload the helpers record.

use super::*;

/// The legacy assignment sequence the message producers used to spell
/// by hand, kept verbatim as the byte-green oracle.
fn legacy_message_node(message: &str) -> CommandNode {
    let mut command = CommandNode::new();
    command.insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), message.to_string());
    command
}

#[test]
fn typed_helpers_reproduce_the_legacy_encoding() {
    let sep = PARSE_ERROR_FIELD_SEP;
    // message
    assert_eq!(
        typed_message_node("unexpected token `('").assignments,
        legacy_message_node("unexpected token `('").assignments
    );
    // near + source echo
    let mut legacy = CommandNode::new();
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!("newline{sep}7"),
    );
    legacy.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        "echo hi |".to_string(),
    );
    let mut typed = CommandNode::new();
    typed.set_parse_error_near("newline", 7);
    typed.set_parse_error_source("echo hi |");
    assert_eq!(typed.assignments, legacy.assignments);
    // bare EOF
    let mut legacy = CommandNode::new();
    legacy.insert_assignment("__RUBASH_PARSE_ERROR_EOF__".to_string(), "1".to_string());
    let mut typed = CommandNode::new();
    typed.mark_parse_error_eof();
    assert_eq!(typed.assignments, legacy.assignments);
    // compound-EOF family + heredoc warning
    let mut legacy = CommandNode::new();
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        "unexpected end of file".to_string(),
    );
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR_EOF_COMPOUND__".to_string(),
        format!("if{sep}3{sep}9"),
    );
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR_HD_WARN_0__".to_string(),
        format!("EOF{sep}4{sep}8"),
    );
    let mut typed = CommandNode::new();
    typed.set_parse_error_message("unexpected end of file".to_string());
    typed.set_parse_error_eof_compound("if", 3, 9);
    typed.push_parse_error_heredoc_warning("EOF", 4, 8);
    assert_eq!(typed.assignments, legacy.assignments);
    // subshell-EOF
    let mut legacy = CommandNode::new();
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR_EOF_SUBSHELL__".to_string(),
        format!("2{sep}5"),
    );
    let mut typed = CommandNode::new();
    typed.set_parse_error_eof_subshell(2, 5);
    assert_eq!(typed.assignments, legacy.assignments);
    // matched-pair EOF message
    let mut legacy = CommandNode::new();
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR_EOF_PAREN__".to_string(),
        "unexpected EOF while looking for matching `)'".to_string(),
    );
    let mut typed = CommandNode::new();
    typed.set_parse_error_eof_paren("unexpected EOF while looking for matching `)'");
    assert_eq!(typed.assignments, legacy.assignments);
    // compound-syntax-error sibling key
    let mut legacy = CommandNode::new();
    legacy.insert_assignment(
        "__RUBASH_COMPOUND_SYNTAX_ERROR__".to_string(),
        "unexpected token `;;'".to_string(),
    );
    let mut typed = CommandNode::new();
    typed.set_compound_syntax_error("unexpected token `;;'".to_string());
    assert_eq!(typed.assignments, legacy.assignments);
}

fn typed_message_node(message: &str) -> CommandNode {
    let mut command = CommandNode::new();
    command.set_parse_error_message(message.to_string());
    command
}

#[test]
fn decode_prefers_structured_and_falls_back_to_legacy() {
    let mut typed = CommandNode::new();
    typed.set_parse_error_near("done", 4);
    typed.set_parse_error_source("if x; then y; done");
    let structured = typed.parse_error.clone().expect("payload recorded");
    assert_eq!(typed.decode_parse_error().as_ref(), Some(&*structured));

    // A legacy-only node (test fixture / pre-migration producer) decodes
    // to the same typed payload the helpers would have recorded.
    let mut legacy = CommandNode::new();
    legacy.insert_assignment(
        "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
        format!("done{PARSE_ERROR_FIELD_SEP}4"),
    );
    legacy.insert_assignment(
        "__RUBASH_PARSE_SOURCE__".to_string(),
        "if x; then y; done".to_string(),
    );
    assert_eq!(legacy.decode_parse_error(), typed.decode_parse_error());
    assert!(
        legacy.parse_error.is_none(),
        "no dual write on the legacy fixture"
    );

    // A plain source echo without an error key is not an error node.
    let mut plain = CommandNode::new();
    plain.set_parse_error_source("echo hi");
    assert_eq!(plain.decode_parse_error(), None);
}

#[test]
fn cond_spec_decode_mirrors_reader_fallbacks() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let mut command = CommandNode::new();
    let spec = format!(
        "near{sep}]{sep}2{sep}1{}unexpected token `]'",
        PARSE_ERROR_DIAG_SEP
    );
    command.set_parse_error_cond_spec(&spec);
    let decoded = command.decode_parse_error().expect("cond node");
    let cond = decoded.conditional.expect("typed conditional");
    assert_eq!(cond.shape, ParseErrorCondShape::Near);
    assert_eq!(cond.aux_a, "]");
    assert_eq!(cond.aux_b, 2);
    assert_eq!(
        cond.diagnostics,
        vec![ParseErrorDiagnostic {
            line: 1,
            message: "unexpected token `]'".to_string(),
        }]
    );

    // Missing fields degrade to the executor reader's defaults.
    let bare = decode_cond_spec("bare");
    assert_eq!(bare.shape, ParseErrorCondShape::Bare);
    assert_eq!(bare.aux_a, "");
    assert_eq!(bare.aux_b, 1);
    assert!(bare.diagnostics.is_empty());
    let eof = decode_cond_spec(&format!("eof{sep}({sep}6"));
    assert_eq!(eof.shape, ParseErrorCondShape::Eof);
    assert_eq!(eof.aux_a, "(");
    assert_eq!(eof.aux_b, 6);
}

#[test]
fn kind_classifies_error_nodes_and_payloads() {
    let mut plain = CommandNode::new();
    plain.words.push("ls".to_string());
    assert_eq!(plain.kind(), CommandKind::Simple);

    // Helper-built error node: the explicit ParseError variant.
    let mut error = CommandNode::new();
    error.set_parse_error_message("unexpected token `('".to_string());
    assert_eq!(error.kind(), CommandKind::ParseError);

    // The legacy-only (fixture) encodings classify too.
    let mut legacy = CommandNode::new();
    legacy.insert_assignment("__RUBASH_PARSE_ERROR_EOF__".to_string(), "1".to_string());
    assert_eq!(legacy.kind(), CommandKind::ParseError);
    let mut compound = CommandNode::new();
    compound.set_compound_syntax_error("unexpected token `;'".to_string());
    assert_eq!(compound.kind(), CommandKind::ParseError);
}

#[test]
fn kind_classifies_real_parser_output() {
    use crate::lexer::tokenize;
    let ast = crate::parser::parse(&tokenize("echo hi"));
    assert_eq!(ast.commands[0].kind(), CommandKind::Simple);

    let ast = crate::parser::parse(&tokenize("f() { :; }"));
    assert_eq!(ast.commands[0].kind(), CommandKind::Function);

    // The canonical mismatched-closer error routes through the
    // migrated mismatched_closer_node helpers.
    let ast = crate::parser::parse(&tokenize("if x; then y; done"));
    assert_eq!(ast.commands.len(), 1);
    assert_eq!(ast.commands[0].kind(), CommandKind::ParseError);
    let decoded = ast.commands[0].decode_parse_error().expect("error node");
    assert_eq!(
        decoded.near,
        Some(ParseErrorNear {
            token: "done".to_string(),
            line: Some(1),
        })
    );
    assert_eq!(decoded.source_line.as_deref(), Some("if x; then y; done"));
}

#[test]
fn resync_refreshes_the_structured_payload_after_legacy_restamps() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let mut command = CommandNode::new();
    command.line = Some(1);
    command.set_parse_error_message("unexpected end of file".to_string());
    command.set_parse_error_eof_compound("if", 1, 4);

    // Simulate the parse-loop EOF_COMPOUND physical-EOF restamp and the
    // trap rebase's line shifts on the legacy values.
    for (name, value) in command.assignments.iter_mut() {
        if name == "__RUBASH_PARSE_ERROR_EOF_COMPOUND__" {
            *value = format!("if{sep}1{sep}12");
        }
    }
    command.resync_parse_error_from_assignments();
    let decoded = command.decode_parse_error().expect("error node");
    assert_eq!(
        decoded.eof_compound,
        Some(ParseEofCompound {
            name: "if".to_string(),
            open_line: 1,
            eof_line: 12,
        })
    );
}

#[test]
fn heredoc_warnings_keep_their_indexed_keys() {
    let mut command = CommandNode::new();
    command.set_parse_error_message("unexpected end of file".to_string());
    command.push_parse_error_heredoc_warning("EOF", 2, 3);
    command.push_parse_error_heredoc_warning("EOF2", 4, 6);
    assert!(
        command.has_assignment(&format!("{PARSE_ERROR_HD_WARN_PREFIX}0__"))
            && command.has_assignment(&format!("{PARSE_ERROR_HD_WARN_PREFIX}1__")),
        "indexed keys HD_WARN_0__/HD_WARN_1__ are preserved"
    );
    let decoded = command.decode_parse_error().expect("error node");
    assert_eq!(
        decoded.heredoc_warnings,
        vec![
            ParseHeredocWarning {
                delimiter: "EOF".to_string(),
                gather_line: 2,
                warn_line: 3,
            },
            ParseHeredocWarning {
                delimiter: "EOF2".to_string(),
                gather_line: 4,
                warn_line: 6,
            },
        ]
    );
}
