use super::*;
use crate::executor::command_substitution_value_needs_payload_protection;

#[test]
fn payload_protection_boundary_rejects_lexical_backticks_and_existing_tokens() {
    assert!(command_substitution_value_needs_payload_protection(
        "$x",
        &format!("{}{}", "a", crate::executor::markers::DATA_BACKTICK_STR)
    ));
    assert!(!command_substitution_value_needs_payload_protection(
        "`$x`",
        &format!("{}{}", "a", crate::executor::markers::DATA_BACKTICK_STR)
    ));
    assert!(!command_substitution_value_needs_payload_protection(
        "$x",
        &format!("{}1a;", crate::executor::markers::COMSUB_PAYLOAD_SENTINEL),
    ));
    assert!(!command_substitution_value_needs_payload_protection(
        "literal",
        &format!("{}{}", "a", crate::executor::markers::DATA_BACKTICK_STR)
    ));
}

#[test]
fn span_scanner_tracks_mixed_quote_contexts() {
    let spans = scan_substitution_spans(r#"pre$(u)"$(q)"post"#);
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].context, SubstitutionQuoteContext::Unquoted);
    assert_eq!(spans[1].context, SubstitutionQuoteContext::DoubleQuoted);
}

#[test]
fn span_scanner_ignores_arithmetic_expansions() {
    assert!(scan_substitution_spans("A:$(( )); B:$(printf x)").len() == 1);
    assert_eq!(scan_substitution_spans("A:$(( ))"), Vec::new());
}

#[test]
fn span_scanner_ignores_nested_syntax_inside_single_quotes() {
    let spans = scan_substitution_spans(r#"'$(literal)' $(outer $(inner))"#);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].context, SubstitutionQuoteContext::Unquoted);
}

#[test]
fn span_scanner_treats_heredoc_bodies_as_literal_data() {
    // parse.y gather_here_documents reads the whole heredoc body before
    // the parser looks at the next token, so a `)` inside the body must
    // not close the command substitution (heredoc3.sub `this paren ) is
    // not a problem`).
    let raw = "$(cat <<EOF\nthis paren ) is not a problem\nEOF\n)";
    let spans = scan_substitution_spans(raw);
    assert_eq!(spans.len(), 1);
    assert_eq!(raw.get(spans[0].start..spans[0].end), Some(raw));
}

#[test]
fn span_scanner_resumes_at_paren_after_heredoc_delimiter() {
    // GNU make_cmd.c:602-611 (PST_EOFTOKEN): `EOF)` closes the heredoc
    // and the same `)` closes the substitution.
    let raw = "$(cat <<EOF\nbody\nEOF)\nrest";
    let spans = scan_substitution_spans(raw);
    assert_eq!(spans.len(), 1);
    assert_eq!(
        raw.get(spans[0].start..spans[0].end),
        Some("$(cat <<EOF\nbody\nEOF)")
    );
}

#[test]
fn raw_fragments_preserve_adjacent_literal_and_substitution_spans() {
    let fragments = split_raw_word_fragments(r#"pre$(u)"$(q)"post"#);
    assert_eq!(fragments.len(), 5);
    assert_eq!(fragments[0].text, "pre");
    assert!(!fragments[0].substitution);
    assert_eq!(fragments[1].text, "$(u)");
    assert_eq!(
        fragments[1].context,
        Some(SubstitutionQuoteContext::Unquoted)
    );
    assert_eq!(fragments[2].text, "\"");
    assert_eq!(fragments[3].text, "$(q)");
    assert_eq!(
        fragments[3].context,
        Some(SubstitutionQuoteContext::DoubleQuoted)
    );
    assert_eq!(fragments[4].text, "\"post");
}

#[test]
fn readback_removes_nuls_and_trailing_line_terminators() {
    let output = SubstitutionOutput::readback(
        b"a\0b\n\n".to_vec(),
        17,
        SubstitutionQuoteContext::HereDocument,
    );
    assert_eq!(output.bytes, b"ab");
    assert_eq!(output.status, 17);
    assert_eq!(output.context, SubstitutionQuoteContext::HereDocument);
    assert_eq!(output.text_lossy(), "ab");
}

/// Windows-native tools write "\r\n" for every "\n". The '\r' of a CRLF
/// terminator leaves with the '\n' it belongs to; an interior CRLF and a
/// lone trailing '\r' are data (niubash #120). Unix keeps the GNU
/// contract instead (E17): subst.c strips trailing <newline> bytes only,
/// so every '\r' survives as data.
#[test]
fn readback_strips_crlf_terminators_only() {
    #[cfg(windows)]
    let (terminator_want, repeated_want, interior_want): (&[u8], &[u8], &[u8]) =
        (b"a", b"a", b"a\r\nb");
    #[cfg(not(windows))]
    let (terminator_want, repeated_want, interior_want): (&[u8], &[u8], &[u8]) =
        (b"a\r", b"a\r\n\r", b"a\r\nb\r");

    let terminator =
        SubstitutionOutput::readback(b"a\r\n".to_vec(), 0, SubstitutionQuoteContext::Unquoted);
    assert_eq!(terminator.bytes, terminator_want);

    let repeated =
        SubstitutionOutput::readback(b"a\r\n\r\n".to_vec(), 0, SubstitutionQuoteContext::Unquoted);
    assert_eq!(repeated.bytes, repeated_want);

    let interior = SubstitutionOutput::readback(
        b"a\r\nb\r\n".to_vec(),
        0,
        SubstitutionQuoteContext::Unquoted,
    );
    assert_eq!(interior.bytes, interior_want);

    let lone_cr =
        SubstitutionOutput::readback(b"a\r".to_vec(), 0, SubstitutionQuoteContext::Unquoted);
    assert_eq!(lone_cr.bytes, b"a\r");
}

#[test]
fn readback_preserves_sentinels_and_invalid_utf8_until_text_conversion() {
    let output = SubstitutionOutput::readback(
        vec![0x1d, 0x1f, 0x1a, 0x15, 0xff, b'\n', b'\n'],
        23,
        SubstitutionQuoteContext::DoubleQuoted,
    );
    assert_eq!(output.bytes, vec![0x1d, 0x1f, 0x1a, 0x15, 0xff]);
    assert_eq!(output.status, 23);
    assert_eq!(output.context, SubstitutionQuoteContext::DoubleQuoted);
    // d45619ee: every carrier-range byte (0x0c/0x11/0x13 + 0x14..=0x1f)
    // and every invalid-UTF-8 byte is owner-tagged as an E000/E001+b
    // marker pair — raw passthrough would let a carrier consumer claim
    // user data. The readback bytes stay untouched; only text_lossy
    // encodes.
    assert_eq!(
        output
            .text_lossy()
            .chars()
            .map(|ch| ch as u32)
            .collect::<Vec<_>>(),
        [0x1d, 0x1f, 0x1a, 0x15, 0xff]
            .iter()
            .flat_map(|b| [RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST + *b as u32])
            .collect::<Vec<_>>(),
    );
}

#[test]
fn substitution_output_into_fragment_preserves_bytes_and_quote_policy() {
    let unquoted = SubstitutionOutput::readback(
        vec![0x1d, 0x1f, b'a'],
        0,
        SubstitutionQuoteContext::Unquoted,
    )
    .into_fragment();
    assert_eq!(unquoted.bytes, vec![0x1d, 0x1f, b'a']);
    assert!(!unquoted.quoted);
    assert!(unquoted.splittable);

    let quoted = SubstitutionOutput::readback(
        vec![0x1a, 0x15, b'b'],
        0,
        SubstitutionQuoteContext::DoubleQuoted,
    )
    .into_fragment();
    assert_eq!(quoted.bytes, vec![0x1a, 0x15, b'b']);
    assert!(quoted.quoted);
    assert!(!quoted.splittable);
}

#[test]
fn expanded_word_tracks_status_and_materializes_only_at_boundary() {
    let mut word = ExpandedWord::default();
    word.append_literal("pre", true);
    word.append_substitution(SubstitutionOutput::readback(
        vec![0x1d, b'a', b' ', b'b'],
        41,
        SubstitutionQuoteContext::Unquoted,
    ));
    assert_eq!(word.status, Some(41));
    // d45619ee carrier contract: the substitution byte 0x1d is
    // owner-tagged in materialized text (UTF-8 of U+E000 U+E01E), not
    // emitted raw — decoders restore it at the byte boundary.
    let mut expected = b"pre".to_vec();
    expected.extend_from_slice(
        format!(
            "{}{}",
            char::from_u32(RAW_BYTE_MARKER_ESCAPE).unwrap(),
            char::from_u32(RAW_BYTE_MARKER_FIRST + 0x1d).unwrap()
        )
        .as_bytes(),
    );
    expected.extend_from_slice(b"a b");
    assert_eq!(word.materialize_lossy_at_boundary().as_bytes(), &expected);
    assert_eq!(
        word.split(Some(" "), SubstitutionSplitPolicy::Split),
        vec![
            format!(
                "pre{}{}a",
                char::from_u32(RAW_BYTE_MARKER_ESCAPE).unwrap(),
                char::from_u32(RAW_BYTE_MARKER_FIRST + 0x1d).unwrap()
            ),
            "b".to_string()
        ]
    );
}

#[test]
fn unquoted_ifs_splits_but_quoted_fragment_does_not() {
    let fragments = [
        ExpandedFragment::expanded("a  b", false),
        ExpandedFragment::literal(" c d", true),
    ];
    assert_eq!(
        split_expanded_fragments(&fragments, Some(" \t\n"), SubstitutionSplitPolicy::Split),
        vec!["a", "b c d"]
    );
}

#[test]
fn non_whitespace_ifs_preserve_interior_empty_fields() {
    let fragments = [ExpandedFragment::expanded("a::b:", false)];
    assert_eq!(
        split_expanded_fragments(&fragments, Some(":"), SubstitutionSplitPolicy::Split),
        vec!["a", "", "b"]
    );
}

#[test]
fn literal_ifs_bytes_are_not_field_split() {
    let fragments = [ExpandedFragment::literal("a::b:", false)];
    assert_eq!(
        split_expanded_fragments(&fragments, Some(":"), SubstitutionSplitPolicy::Split),
        vec!["a::b:"],
    );
}

#[test]
fn split_keeps_multibyte_literal_bytes_without_mojibake() {
    // niubash#92 fragment path: `"中文$(echo h)"$(echo x)` expands a
    // quoted literal + two substitution outputs under Split policy.
    // Field materialization must UTF-8 decode bytes, not widen each
    // byte with `byte as char` (which printed ä¸­æ–‡hx).
    let fragments = [
        ExpandedFragment::literal("中文", false),
        ExpandedFragment::expanded("h", false),
        ExpandedFragment::expanded("x", false),
    ];
    assert_eq!(
        split_expanded_fragments(&fragments, Some(" \t\n"), SubstitutionSplitPolicy::Split),
        vec!["中文hx"]
    );
}

/// rubash#187: a mixed word's quoted span sits BEFORE the command
/// substitution (`pre"a*"$(echo hi)post`). The literal fragment's
/// CTLESC bytes are live glob-protection markers (GNU expand_word_
/// internal copies quoted chars with CTLESC, subst.c:11639-11673) and
/// must survive the byte splice as raw marker chars — NOT be
/// owner-tagged as payload data the way bytes captured FROM the
/// substitution are.
#[test]
fn split_keeps_literal_ctlesc_markers_as_chars_and_capture_bytes_as_data() {
    let literal = format!("a{}*", crate::executor::markers::CTLESC);
    let fragments = [
        ExpandedFragment::literal("pre", false),
        ExpandedFragment::literal(&literal, false),
        ExpandedFragment {
            bytes: vec![b'h', b'i'],
            quoted: false,
            splittable: true,
            ctlesc_markers: false,
        },
        ExpandedFragment::literal("post", false),
    ];
    let fields = split_expanded_fragments(&fragments, None, SubstitutionSplitPolicy::NoSplit);
    assert_eq!(
        fields[0].chars().collect::<Vec<_>>(),
        vec!['p', 'r', 'e', 'a', '\u{11}', '*', 'h', 'i', 'p', 'o', 's', 't']
    );
}

/// rubash#187 companion: a 0x11 byte that came OUT of a command
/// substitution is payload data — the splice owner-tags it, so the
/// globber and the final dequote never mistake it for a marker.
#[test]
fn split_owner_tags_capture_0x11_as_data() {
    let fragments = [
        ExpandedFragment::literal("x", false),
        ExpandedFragment {
            bytes: vec![0x11],
            quoted: true,
            splittable: false,
            ctlesc_markers: false,
        },
        ExpandedFragment::literal("y", false),
    ];
    let fields = split_expanded_fragments(&fragments, None, SubstitutionSplitPolicy::NoSplit);
    assert_eq!(
        fields[0].chars().map(|ch| ch as u32).collect::<Vec<_>>(),
        vec![
            'x' as u32,
            RAW_BYTE_MARKER_ESCAPE,
            RAW_BYTE_MARKER_FIRST + 0x11,
            'y' as u32,
        ]
    );
}

#[test]
fn split_preserves_ifs_whitespace_inside_literal_fragments() {
    // Literal (non-splittable) fragment text is data: the space inside
    // `"a b$(echo h)"` is quoted source text and survives field
    // splitting even though the word as a whole is split-eligible.
    let fragments = [
        ExpandedFragment::literal("a b", false),
        ExpandedFragment::expanded("h", false),
        ExpandedFragment::expanded("x", false),
    ];
    assert_eq!(
        split_expanded_fragments(&fragments, Some(" \t\n"), SubstitutionSplitPolicy::Split),
        vec!["a bhx"]
    );
}

#[test]
fn no_split_keeps_empty_and_adjacent_fragments_as_one_word() {
    let fragments = [
        ExpandedFragment::literal("pre", true),
        ExpandedFragment::literal("", true),
        ExpandedFragment::literal("post", true),
    ];
    assert_eq!(
        split_expanded_fragments(&fragments, Some(":"), SubstitutionSplitPolicy::NoSplit),
        vec!["prepost"]
    );
}

#[test]
fn no_split_materializes_invalid_bytes_as_raw_markers() {
    let fragments = [ExpandedFragment {
        bytes: vec![b'a', 0xff, b'b'],
        quoted: true,
        splittable: false,
        ctlesc_markers: false,
    }];
    let fields = split_expanded_fragments(&fragments, None, SubstitutionSplitPolicy::NoSplit);
    assert_eq!(
        fields[0].chars().map(|ch| ch as u32).collect::<Vec<_>>(),
        vec![
            b'a' as u32,
            RAW_BYTE_MARKER_ESCAPE,
            RAW_BYTE_MARKER_FIRST + 0xff,
            b'b' as u32,
        ],
    );
}

#[test]
fn readback_keeps_child_quote_bytes_as_data() {
    let output = SubstitutionOutput::readback(
        b"\"x y\"\n".to_vec(),
        0,
        SubstitutionQuoteContext::DoubleQuoted,
    );
    assert_eq!(output.text_lossy(), "\"x y\"");
}

#[test]
fn read_shell_input_file_preserves_invalid_utf8_as_raw_markers() {
    let dir = std::env::temp_dir().join(format!("rubash-read-input-bytes-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("input.bin");
    std::fs::write(&path, [b'a', b'b', 0xff, b'\n']).unwrap();

    let text = read_shell_input_file(&path).unwrap();
    assert_eq!(
        text.chars().map(|ch| ch as u32).collect::<Vec<_>>(),
        vec![
            b'a' as u32,
            b'b' as u32,
            RAW_BYTE_MARKER_ESCAPE,
            RAW_BYTE_MARKER_FIRST + 0xff,
            b'\n' as u32,
        ]
    );

    // Valid UTF-8 segments keep their exact bytes, including multibyte
    // characters adjacent to an invalid sequence.
    std::fs::write(&path, vec![0xe4, 0xbd, 0xa0, 0xff, b'o', b'k']).unwrap();
    let mixed = read_shell_input_file(&path).unwrap();
    assert_eq!(
        mixed.chars().map(|ch| ch as u32).collect::<Vec<_>>(),
        vec![
            0x4f60,
            RAW_BYTE_MARKER_ESCAPE,
            RAW_BYTE_MARKER_FIRST + 0xff,
            b'o' as u32,
            b'k' as u32
        ],
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shell_text_roundtrip_preserves_raw_bytes_and_valid_utf8() {
    let bytes = vec![b'a', 0xff, b'\n', 0xe4, 0xbd, 0xa0];
    let encoded = bytes_to_shell_text(&bytes);
    assert_eq!(shell_text_to_raw_bytes(&encoded), bytes);
    // Valid UTF-8 passes through without marker encoding.
    let text = "plain \u{4f60} text";
    assert_eq!(
        String::from_utf8(shell_text_to_raw_bytes(text)).unwrap(),
        text.to_string()
    );
}

#[test]
fn private_use_glyphs_survive_marker_decode() {
    // Prompt themes use private-use glyphs (U+E0A0 git branch,
    // U+E0B0 powerline separators). They are payload text, not markers.
    let text = "\u{e0a0}\u{e0b0} main";
    assert_eq!(
        String::from_utf8(decode_raw_byte_markers(text.as_bytes())).unwrap(),
        text
    );
    assert_eq!(shell_text_to_raw_bytes(text), text.as_bytes().to_vec());
}

#[test]
fn prompt_assignment_markers_restore_c0_but_not_pua_glyphs() {
    // Starship-style PS1: \[ ESC [1;35m \] U+E0A0 " main". The ESC byte
    // is marker-encoded for scalar storage and restored at the prompt
    // boundary; the private-use glyph passes through byte-exact.
    let mut ps1 = b"\\[\x1b[1;35m\\]".to_vec();
    ps1.extend_from_slice("\u{e0a0}".as_bytes());
    ps1.extend_from_slice(b" main");
    let stored = bytes_to_assignment_shell_text(&ps1);
    assert_eq!(
        decode_raw_byte_markers(stored.as_bytes()),
        ps1,
        "prompt boundary must restore ESC exactly and keep the glyph"
    );
}

#[test]
fn literal_sentinel_roundtrips_through_marker_encoding() {
    let text = "a\u{e000}b\u{e0a0}";
    let encoded = bytes_to_shell_text(text.as_bytes());
    assert_ne!(encoded, text, "literal sentinels must be escaped");
    assert_eq!(
        String::from_utf8(shell_text_to_raw_bytes(&encoded)).unwrap(),
        text
    );
    let invalid = vec![b'a', 0xe0, b'b'];
    assert_eq!(
        shell_text_to_raw_bytes(&bytes_to_shell_text(&invalid)),
        invalid
    );
}

#[test]
fn issue2881_byte_char_decoder_folds_typed_registry_char() {
    // #2881 (sweep F1/E1, battery c08/c09 seed): a typed U+E314 is
    // stored behind the LITERAL_CHAR_ESCAPE pair; the boundary
    // decoder must hand the child the raw char, not the pair.
    let esc = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    let stored = format!("{esc}\u{e314}");
    assert_eq!(decode_raw_byte_markers_to_byte_chars(&stored), "\u{e314}");
    assert_eq!(
        String::from_utf8(decode_raw_byte_markers(stored.as_bytes())).unwrap(),
        "\u{e314}"
    );
}

#[test]
fn issue2881_raw_byte_decoders_agree_on_registry_inputs() {
    // #2881 parity (sweep item E1): the two raw-byte decoders share
    // one unit grammar; they differ only in output domain — the
    // sibling renders raw bytes, the boundary decoder renders byte
    // chars (byte value == code point) for verbatim chars it keeps.
    // Walk each input once, render the expected decode in both
    // domains, and require both decoders to match.
    fn expected_decodes(input: &str) -> (Vec<u8>, String) {
        let esc = crate::executor::markers::LITERAL_CHAR_ESCAPE;
        let mut bytes = Vec::new();
        let mut text = String::new();
        let push_char = |bytes: &mut Vec<u8>, text: &mut String, c: char| {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            text.push(c);
        };
        let mut chars = input.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == esc {
                // E400 + c is the literal-char escape: emit c
                // verbatim; a trailing E400 stays E400.
                let emit = chars.next().unwrap_or(esc);
                push_char(&mut bytes, &mut text, emit);
            } else if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
                match chars.peek().copied() {
                    Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                        chars.next();
                        push_char(&mut bytes, &mut text, ch);
                    }
                    Some(next)
                        if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST)
                            .contains(&(next as u32)) =>
                    {
                        chars.next();
                        let byte = (next as u32 - RAW_BYTE_MARKER_FIRST) as u8;
                        bytes.push(byte);
                        // Byte-char domain by design (byte value ==
                        // code point); char::from(u8) is the explicit
                        // form — `byte as char` trips the UTF-8
                        // boundary hygiene guard.
                        text.push(char::from(byte));
                    }
                    _ => push_char(&mut bytes, &mut text, ch),
                }
            } else {
                push_char(&mut bytes, &mut text, ch);
            }
        }
        (bytes, text)
    }

    let esc = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    let raw = char::from_u32(RAW_BYTE_MARKER_ESCAPE).unwrap();
    let mut inputs: Vec<String> = vec![
        String::new(),
        "plain text".to_string(),
        esc.to_string(),
        raw.to_string(),
        format!("{raw}{raw}"),
        format!("{raw}x"),
        format!("{esc}{esc}"),
        format!("a{esc}\u{e314}b{raw}{}c", char::from_u32(0xE0CD).unwrap()),
    ];
    for info in crate::executor::markers::MARKERS {
        let Some(c) = char::from_u32(info.code) else {
            continue;
        };
        inputs.push(c.to_string());
        inputs.push(format!("{esc}{c}"));
        inputs.push(format!("x{esc}{c}y"));
    }
    for payload in RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST {
        let p = char::from_u32(payload).unwrap();
        inputs.push(format!("{raw}{p}"));
    }
    for input in &inputs {
        let (want_bytes, want_text) = expected_decodes(input);
        assert_eq!(
            decode_raw_byte_markers(input.as_bytes()),
            want_bytes,
            "sibling decoder disagrees on {input:?}"
        );
        assert_eq!(
            decode_raw_byte_markers_to_byte_chars(input),
            want_text,
            "boundary decoder disagrees on {input:?}"
        );
    }
}

/// The bulk-copy forms of the carrier escape and its decode must agree
/// with the char-by-char walk on every mix of plain text, carrier
/// controls, registry-zone characters and marker pairs.
#[test]
fn carrier_run_copies_match_the_per_char_walk() {
    use crate::executor::markers::{push_literal_char, LITERAL_CHAR_ESCAPE, MARKER_ZONE_FIRST};
    // Plain text and carrier controls, then offsets into the registry
    // zone (marker escape, payloads, literal escape) and past it.
    let zone = |offset: u32| char::from_u32(MARKER_ZONE_FIRST + offset).unwrap_or_default();
    let mut alphabet = vec![
        'a', ' ', '\n', '\u{1}', '\u{c}', '\u{11}', '\u{13}', '\u{14}', '\u{1f}', '\u{7f}', 'é',
        '€', '𝄞', '\u{d7ff}', '\u{f000}',
    ];
    alphabet.extend([0, 1, 0x42, 0x100, 0x101, 0x400, 0x401, 0x402, 0xfff].map(zone));
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % bound as u64) as usize
    };
    for _ in 0..20_000 {
        let text: String = (0..next(12))
            .map(|_| alphabet[next(alphabet.len())])
            .collect();

        let mut expected = String::new();
        for ch in text.chars() {
            if ch.is_ascii() && is_carrier_byte(u32::from(ch)) {
                push_raw_byte_marker(&mut expected, ch as u8);
            } else {
                push_literal_char(&mut expected, ch);
            }
        }
        let mut escaped = String::new();
        push_escaped_text_with_carriers(&mut escaped, &text);
        assert_eq!(escaped, expected, "escape {text:?}");

        let mut decoded = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            let mut keep = ch;
            if ch == LITERAL_CHAR_ESCAPE {
                keep = chars.next().unwrap_or(ch);
            } else if u32::from(ch) == RAW_BYTE_MARKER_ESCAPE {
                match chars.peek().map(|c| u32::from(*c)) {
                    Some(RAW_BYTE_MARKER_ESCAPE) => {
                        chars.next();
                    }
                    Some(payload @ RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST) => {
                        chars.next();
                        decoded.push((payload - RAW_BYTE_MARKER_FIRST) as u8);
                        continue;
                    }
                    _ => {}
                }
            }
            decoded.extend_from_slice(keep.encode_utf8(&mut [0; 4]).as_bytes());
        }
        assert_eq!(shell_text_to_raw_bytes(&text), decoded, "decode {text:?}");
    }
}
