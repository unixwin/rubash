use super::*;

fn node_with(assignments: &[(&str, &str)]) -> Vec<(String, String)> {
    assignments
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

/// All eleven marker keys decode into the typed view: each field of the
/// view is exercised, including the `\u{1e}`-joined payloads and the
/// `\u{1}` COND diagnostic separator.
#[test]
fn decodes_all_eleven_marker_keys() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let cond_diag = format!("1{PARSE_ERROR_DIAG_SEP}unexpected token `]'");
    let assignments = node_with(&[
        (KEY_PARSE_ERROR, "unexpected token `('"),
        (KEY_PARSE_ERROR_NEAR, &format!("done{sep}4")),
        (KEY_PARSE_ERROR_EOF, "1"),
        (KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}1{sep}12")),
        (KEY_PARSE_ERROR_EOF_SUBSHELL, &format!("2{sep}5")),
        (
            KEY_PARSE_ERROR_EOF_PAREN,
            "unexpected EOF while looking for matching `)'",
        ),
        (
            KEY_PARSE_ERROR_COND,
            &format!("near{sep}]{sep}2{sep}{cond_diag}"),
        ),
        (KEY_COMPOUND_SYNTAX_ERROR, "unexpected token `;;'"),
        (
            "__RUBASH_PARSE_ERROR_HD_WARN_0__",
            &format!("EOF{sep}4{sep}8"),
        ),
        (KEY_PARSE_SOURCE, "echo hi |"),
        (KEY_PARSE_SOURCE_SPAN, "if x; then y; fi"),
    ]);
    let view = ParseErrorView::decode_from_assignments(&assignments).expect("error node");
    assert_eq!(view.message.as_deref(), Some("unexpected token `('"));
    assert_eq!(
        view.near,
        Some(ParseErrorNear {
            token: "done".to_string(),
            line: Some(4),
        })
    );
    assert!(view.bare_eof);
    assert_eq!(
        view.eof_compound,
        Some(ParseEofCompound {
            name: "if".to_string(),
            open_line: 1,
            eof_line: 12,
        })
    );
    assert_eq!(
        view.eof_subshell,
        Some(ParseEofSubshell {
            open_line: 2,
            eof_line: 5,
        })
    );
    assert_eq!(
        view.eof_paren_message.as_deref(),
        Some("unexpected EOF while looking for matching `)'")
    );
    assert_eq!(
        view.conditional,
        Some(ParseErrorConditional {
            shape: ParseErrorCondShape::Near,
            aux_a: "]".to_string(),
            aux_b: 2,
            diagnostics: vec![ParseErrorDiagnostic {
                line: 1,
                message: "unexpected token `]'".to_string(),
            }],
        })
    );
    assert_eq!(
        view.compound_syntax_error.as_deref(),
        Some("unexpected token `;;'")
    );
    assert_eq!(
        view.heredoc_warnings,
        vec![ParseHeredocWarning {
            delimiter: "EOF".to_string(),
            gather_line: 4,
            warn_line: 8,
        }]
    );
    assert_eq!(view.source_line.as_deref(), Some("echo hi |"));
    assert_eq!(view.source_span.as_deref(), Some("if x; then y; fi"));
    assert!(view.is_error_node());
}

/// A lone source echo or span is not an error node; every error key on
/// its own makes one.
#[test]
fn presence_mirrors_the_legacy_keys() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let lone_source = node_with(&[(KEY_PARSE_SOURCE, "echo hi")]);
    assert_eq!(ParseErrorView::decode_from_assignments(&lone_source), None);
    let lone_span = node_with(&[(KEY_PARSE_SOURCE_SPAN, "if x; then y; fi")]);
    assert_eq!(ParseErrorView::decode_from_assignments(&lone_span), None);
    let each: [(&str, String); 9] = [
        (KEY_PARSE_ERROR, "msg".to_string()),
        (KEY_PARSE_ERROR_NEAR, format!("done{sep}1")),
        (KEY_PARSE_ERROR_COND, "bare".to_string()),
        (KEY_PARSE_ERROR_EOF, "1".to_string()),
        (KEY_PARSE_ERROR_EOF_COMPOUND, format!("if{sep}1{sep}2")),
        (KEY_PARSE_ERROR_EOF_SUBSHELL, format!("1{sep}2")),
        (KEY_PARSE_ERROR_EOF_PAREN, "msg".to_string()),
        (
            KEY_COMPOUND_SYNTAX_ERROR,
            "unexpected token `;;'".to_string(),
        ),
        (
            "__RUBASH_PARSE_ERROR_HD_WARN_0__",
            format!("EOF{sep}1{sep}2"),
        ),
    ];
    for (key, value) in &each {
        let assignments = node_with(&[(key, value.as_str())]);
        let view = ParseErrorView::decode_from_assignments(&assignments)
            .unwrap_or_else(|| panic!("{key} must decode to an error view"));
        assert!(view.is_error_node(), "{key}");
    }
}

/// Missing or non-numeric line fields degrade to the reader defaults
/// (`None` for NEAR, `1` for compound/subshell/warn, `1` for COND).
#[test]
fn missing_or_non_numeric_fields_degrade_like_the_readers() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let assignments = node_with(&[
        (KEY_PARSE_ERROR_NEAR, "done"),
        (KEY_PARSE_ERROR_EOF_COMPOUND, "if"),
        (KEY_PARSE_ERROR_EOF_SUBSHELL, "x"),
        ("__RUBASH_PARSE_ERROR_HD_WARN_0__", "EOF"),
        (KEY_PARSE_ERROR_COND, "near"),
    ]);
    let view = ParseErrorView::decode_from_assignments(&assignments).expect("error node");
    assert_eq!(
        view.near,
        Some(ParseErrorNear {
            token: "done".to_string(),
            line: None,
        })
    );
    assert_eq!(
        view.eof_compound,
        Some(ParseEofCompound {
            name: "if".to_string(),
            open_line: 1,
            eof_line: 1,
        })
    );
    assert_eq!(
        view.eof_subshell,
        Some(ParseEofSubshell {
            open_line: 1,
            eof_line: 1,
        })
    );
    assert_eq!(
        view.heredoc_warnings,
        vec![ParseHeredocWarning {
            delimiter: "EOF".to_string(),
            gather_line: 1,
            warn_line: 1,
        }]
    );
    assert_eq!(
        view.conditional,
        Some(ParseErrorConditional {
            shape: ParseErrorCondShape::Near,
            aux_a: String::new(),
            aux_b: 1,
            diagnostics: Vec::new(),
        })
    );
    let bad = node_with(&[
        (KEY_PARSE_ERROR_NEAR, &format!("tok{sep}abc")),
        (KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}x{sep}y")),
    ]);
    let view = ParseErrorView::decode_from_assignments(&bad).expect("error node");
    assert_eq!(view.near.unwrap().line, None);
    let c = view.eof_compound.unwrap();
    assert_eq!((c.open_line, c.eof_line), (1, 1));
}

/// A repeated key: the first assignment wins (the legacy `get_assignment`
/// reader's rule), and the COND empty-field / missing-separator shapes
/// decode with the reader's defaults.
#[test]
fn repeated_keys_first_wins_and_cond_edge_shapes() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let dup = node_with(&[
        (KEY_PARSE_ERROR, "first"),
        (KEY_PARSE_ERROR, "second"),
        (KEY_PARSE_ERROR_NEAR, &format!("a{sep}1")),
        (KEY_PARSE_ERROR_NEAR, &format!("b{sep}2")),
        (KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}1{sep}2")),
        (KEY_PARSE_ERROR_EOF_COMPOUND, &format!("for{sep}3{sep}4")),
    ]);
    let view = ParseErrorView::decode_from_assignments(&dup).expect("error node");
    assert_eq!(view.message.as_deref(), Some("first"));
    assert_eq!(view.near.as_ref().unwrap().token, "a");
    assert_eq!(view.eof_compound.as_ref().unwrap().name, "if");

    let cond_empty = node_with(&[(KEY_PARSE_ERROR_COND, &format!("near{sep}a{sep}2{sep}"))]);
    let view = ParseErrorView::decode_from_assignments(&cond_empty).expect("error node");
    let cond = view.conditional.unwrap();
    assert_eq!(
        cond.diagnostics,
        vec![ParseErrorDiagnostic {
            line: 1,
            message: String::new(),
        }]
    );
    let cond_nosep = node_with(&[(KEY_PARSE_ERROR_COND, &format!("near{sep}a{sep}2{sep}plain"))]);
    let view = ParseErrorView::decode_from_assignments(&cond_nosep).expect("error node");
    assert_eq!(
        view.conditional.unwrap().diagnostics,
        vec![ParseErrorDiagnostic {
            line: 1,
            message: "plain".to_string(),
        }]
    );
    let cond_bare = node_with(&[(KEY_PARSE_ERROR_COND, "bare")]);
    let view = ParseErrorView::decode_from_assignments(&cond_bare).expect("error node");
    assert_eq!(
        view.conditional,
        Some(ParseErrorConditional {
            shape: ParseErrorCondShape::Bare,
            aux_a: String::new(),
            aux_b: 1,
            diagnostics: Vec::new(),
        })
    );
    let cond_eof = node_with(&[(KEY_PARSE_ERROR_COND, &format!("eof{sep}({sep}6"))]);
    let view = ParseErrorView::decode_from_assignments(&cond_eof).expect("error node");
    let cond = view.conditional.unwrap();
    assert_eq!(cond.shape, ParseErrorCondShape::Eof);
    assert_eq!((cond.aux_a.as_str(), cond.aux_b), ("(", 6));
}

/// The indexed heredoc warnings decode in index order, independent of
/// their assignment order.
#[test]
fn heredoc_warnings_decode_in_index_order() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let assignments = node_with(&[
        (KEY_PARSE_ERROR, "unexpected end of file"),
        (
            "__RUBASH_PARSE_ERROR_HD_WARN_0__",
            &format!("EOF{sep}2{sep}3"),
        ),
        (
            "__RUBASH_PARSE_ERROR_HD_WARN_2__",
            &format!("LATER{sep}9{sep}10"),
        ),
        (
            "__RUBASH_PARSE_ERROR_HD_WARN_1__",
            &format!("EOF2{sep}4{sep}6"),
        ),
    ]);
    let view = ParseErrorView::decode_from_assignments(&assignments).expect("error node");
    let delims: Vec<_> = view
        .heredoc_warnings
        .iter()
        .map(|w| w.delimiter.as_str())
        .collect();
    assert_eq!(delims, vec!["EOF", "EOF2", "LATER"]);
    // A malformed suffix is not an HD_WARN key at all.
    let malformed = node_with(&[
        (KEY_PARSE_ERROR, "x"),
        ("__RUBASH_PARSE_ERROR_HD_WARN_x__", "y"),
    ]);
    let view = ParseErrorView::decode_from_assignments(&malformed).expect("error node");
    assert!(view.heredoc_warnings.is_empty());
}

/// `shift_lines` shifts the four trap-rebased shapes with clamp-at-1,
/// leaves the COND/echo/message fields alone, and delta 0 is a no-op.
#[test]
fn shift_lines_moves_the_trap_rebased_fields() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let cond_diag = format!("2{PARSE_ERROR_DIAG_SEP}unexpected token `]'");
    let assignments = node_with(&[
        (KEY_PARSE_ERROR, "unexpected token `('"),
        (KEY_PARSE_ERROR_NEAR, &format!("done{sep}4")),
        (KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}1{sep}12")),
        (KEY_PARSE_ERROR_EOF_SUBSHELL, &format!("2{sep}5")),
        (
            KEY_PARSE_ERROR_COND,
            &format!("near{sep}]{sep}3{sep}{cond_diag}"),
        ),
        (
            "__RUBASH_PARSE_ERROR_HD_WARN_0__",
            &format!("EOF{sep}4{sep}8"),
        ),
        (KEY_PARSE_SOURCE, "echo hi |"),
    ]);
    let view = ParseErrorView::decode_from_assignments(&assignments).expect("error node");
    let shifted = view.shift_lines(10);
    assert_eq!(shifted.message.as_deref(), Some("unexpected token `('"));
    assert_eq!(shifted.near.as_ref().unwrap().line, Some(14));
    let c = shifted.eof_compound.as_ref().unwrap();
    assert_eq!((c.open_line, c.eof_line), (11, 22));
    let s = shifted.eof_subshell.as_ref().unwrap();
    assert_eq!((s.open_line, s.eof_line), (12, 15));
    let w = &shifted.heredoc_warnings[0];
    assert_eq!((w.gather_line, w.warn_line), (14, 18));
    // COND is not part of the trap rebase.
    assert_eq!(shifted.conditional, view.conditional);
    assert_eq!(shifted.source_line.as_deref(), Some("echo hi |"));
    // Negative delta clamps at 1.
    let clamped = view.shift_lines(-100);
    assert_eq!(clamped.near.as_ref().unwrap().line, Some(1));
    let c = clamped.eof_compound.as_ref().unwrap();
    assert_eq!((c.open_line, c.eof_line), (1, 1));
    assert_eq!(clamped.heredoc_warnings[0].gather_line, 1);
    // delta == 0 is a no-op.
    assert_eq!(view.shift_lines(0), view);
    // A non-numeric NEAR line is None and stays None.
    let bad = node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("tok{sep}abc"))]);
    let view = ParseErrorView::decode_from_assignments(&bad).expect("error node");
    assert_eq!(view.shift_lines(5), view);
}

/// Differential: for every one of the eleven keys and a set of deltas,
/// the typed rebase (`decode` -> `shift_lines` -> write-back, through
/// `shift_parse_error_assignments`) equals the legacy per-field surgery
/// verbatim, byte for byte.
#[test]
fn shift_parse_error_assignments_equals_the_legacy_surgery() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let cond_diag = format!("2{PARSE_ERROR_DIAG_SEP}unexpected token `]'");
    let originals: Vec<Vec<(String, String)>> = vec![
        node_with(&[(KEY_PARSE_ERROR, "msg")]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("done{sep}4"))]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("done{sep}04"))]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, "done")]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("tok with spaces{sep}7"))]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("tok{sep}abc"))]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("tok{sep}0"))]),
        node_with(&[(KEY_PARSE_ERROR_COND, "bare")]),
        node_with(&[(
            KEY_PARSE_ERROR_COND,
            &format!("near{sep}]{sep}2{sep}{cond_diag}"),
        )]),
        node_with(&[(
            KEY_PARSE_ERROR_COND,
            &format!(
                "eof{sep}({sep}5{sep}{cond_diag}{sep}4{}second",
                PARSE_ERROR_DIAG_SEP
            ),
        )]),
        node_with(&[(KEY_PARSE_ERROR_COND, &format!("near{sep}a{sep}2{sep}plain"))]),
        node_with(&[(KEY_PARSE_ERROR_EOF, "1")]),
        node_with(&[(KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}1{sep}12"))]),
        node_with(&[(KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}01{sep}012"))]),
        node_with(&[(KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}x{sep}y"))]),
        node_with(&[(KEY_PARSE_ERROR_EOF_SUBSHELL, &format!("2{sep}5"))]),
        node_with(&[(KEY_PARSE_ERROR_EOF_SUBSHELL, &format!("x{sep}y"))]),
        node_with(&[(KEY_PARSE_ERROR_EOF_PAREN, "msg")]),
        node_with(&[(KEY_COMPOUND_SYNTAX_ERROR, "unexpected token `;;'")]),
        node_with(&[(
            "__RUBASH_PARSE_ERROR_HD_WARN_0__",
            &format!("EOF{sep}4{sep}8"),
        )]),
        node_with(&[
            (
                "__RUBASH_PARSE_ERROR_HD_WARN_0__",
                &format!("A{sep}1{sep}2"),
            ),
            (
                "__RUBASH_PARSE_ERROR_HD_WARN_1__",
                &format!("B{sep}3{sep}4"),
            ),
        ]),
        node_with(&[(KEY_PARSE_SOURCE, "echo hi |")]),
        node_with(&[(KEY_PARSE_SOURCE_SPAN, "if x; then y; fi")]),
        node_with(&[
            (KEY_PARSE_ERROR, "unexpected end of file"),
            (KEY_PARSE_ERROR_EOF_COMPOUND, &format!("if{sep}1{sep}12")),
            (
                "__RUBASH_PARSE_ERROR_HD_WARN_0__",
                &format!("EOF{sep}4{sep}8"),
            ),
        ]),
    ];
    // The legacy implementation, kept here verbatim as the oracle.
    fn legacy_shift_field(value: &mut String, index: usize, delta: i64) {
        let sep = PARSE_ERROR_FIELD_SEP;
        let parts: Vec<&str> = value.split(sep).collect();
        let Some(field) = parts.get(index) else {
            return;
        };
        let Ok(line) = field.parse::<usize>() else {
            return;
        };
        let shifted = (line as i64 + delta).max(1) as usize;
        if shifted == line {
            return;
        }
        let mut out = String::with_capacity(value.len());
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                out.push(sep);
            }
            if i == index {
                out.push_str(&shifted.to_string());
            } else {
                out.push_str(part);
            }
        }
        *value = out;
    }
    fn legacy_shift_node(assignments: &mut [(String, String)], delta: i64) {
        // Production call site guard: `shift_trap_action_lines` returns
        // early on delta == 0 (trap_exec/mod.rs), so the per-field
        // rebase below never runs with a zero delta.
        if delta == 0 {
            return;
        }
        for (name, value) in assignments.iter_mut() {
            if name == KEY_PARSE_ERROR_EOF_COMPOUND {
                legacy_shift_field(value, 1, delta);
                legacy_shift_field(value, 2, delta);
            } else if name == KEY_PARSE_ERROR_EOF_SUBSHELL {
                legacy_shift_field(value, 0, delta);
                legacy_shift_field(value, 1, delta);
            } else if name == KEY_PARSE_ERROR_NEAR {
                legacy_shift_field(value, 1, delta);
            } else if name.starts_with(KEY_PARSE_ERROR_HD_WARN_PREFIX) && name.ends_with("__") {
                legacy_shift_field(value, 1, delta);
                legacy_shift_field(value, 2, delta);
            }
        }
    }
    for delta in [1i64, 5, 37, -1, -3, 0] {
        for original in &originals {
            let mut legacy = original.clone();
            legacy_shift_node(&mut legacy, delta);

            let mut typed = original.clone();
            shift_parse_error_assignments(&mut typed, delta);

            assert_eq!(typed, legacy, "delta {delta} original {original:?}");
        }
    }
}

/// The typed rebase is byte-identical when no line moves (message-only
/// shapes, non-numeric fields, and delta 0).
#[test]
fn shift_parse_error_assignments_is_byte_identical_when_nothing_moves() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let originals = [
        node_with(&[(KEY_PARSE_ERROR, "msg")]),
        node_with(&[(KEY_PARSE_ERROR_EOF, "1")]),
        node_with(&[(KEY_PARSE_SOURCE, "echo")]),
        node_with(&[(KEY_PARSE_ERROR_COND, "bare")]),
        node_with(&[(KEY_COMPOUND_SYNTAX_ERROR, "unexpected token `;;'")]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("done{sep}vec"))]),
        node_with(&[(KEY_PARSE_ERROR_NEAR, "done")]),
    ];
    for original in &originals {
        let mut copy = original.clone();
        shift_parse_error_assignments(&mut copy, 7);
        assert_eq!(copy, *original);
    }
    // delta 0 never touches anything.
    let mut copy = node_with(&[(KEY_PARSE_ERROR_NEAR, &format!("done{sep}4"))]);
    let before = copy.clone();
    shift_parse_error_assignments(&mut copy, 0);
    assert_eq!(copy, before);
    // A non-family node is untouched.
    let mut other = node_with(&[("X", "1"), ("Y", "2")]);
    let before = other.clone();
    shift_parse_error_assignments(&mut other, 9);
    assert_eq!(other, before);
}

#[test]
fn heredoc_warnings_preserve_first_match_and_stop_at_gap() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let assignments = vec![
        (
            format!("{KEY_PARSE_ERROR_HD_WARN_PREFIX}0__"),
            format!("FIRST{sep}2{sep}5"),
        ),
        (
            format!("{KEY_PARSE_ERROR_HD_WARN_PREFIX}0__"),
            format!("DUP{sep}9{sep}10"),
        ),
        (
            format!("{KEY_PARSE_ERROR_HD_WARN_PREFIX}2__"),
            format!("AFTER_GAP{sep}3{sep}7"),
        ),
    ];
    let warnings = indexed_heredoc_warnings(&assignments);
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].delimiter, "FIRST");
    assert_eq!(warnings[0].gather_line, 2);
    assert_eq!(warnings[0].warn_line, 5);
}

#[test]
fn shift_parse_error_assignments_updates_duplicate_entries_when_first_is_non_numeric() {
    let sep = PARSE_ERROR_FIELD_SEP;
    let mut assignments = vec![
        (KEY_PARSE_ERROR_NEAR.to_string(), format!("a{sep}bad")),
        (KEY_PARSE_ERROR_NEAR.to_string(), format!("b{sep}5")),
    ];
    shift_parse_error_assignments(&mut assignments, 1);
    assert_eq!(assignments[0].1, format!("a{sep}bad"));
    assert_eq!(assignments[1].1, format!("b{sep}6"));
}
