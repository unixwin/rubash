use super::*;

#[test]
fn keyseq_bytes_orders_like_the_readline_scan() {
    // rubash#2338: byte order of the translated sequence is the
    // rl_invoking_keyseqs_in_map listing order.
    assert_eq!(keyseq_bytes(r"\C-b"), vec![0x02]);
    assert_eq!(keyseq_bytes(r"\eOD"), vec![0x1b, b'O', b'D']);
    assert_eq!(keyseq_bytes(r"\e[D"), vec![0x1b, b'[', b'D']);
    assert!(keyseq_bytes(r"\C-b") < keyseq_bytes(r"\eOD"));
    assert!(keyseq_bytes(r"\eOD") < keyseq_bytes(r"\e[D"));
    assert_eq!(keyseq_bytes(r"\C-@"), vec![0x00]);
    assert_eq!(keyseq_bytes(r"\C-?"), vec![0x7f]);
    assert_eq!(keyseq_bytes(r"\C-\\"), vec![0x1c]);
    assert_eq!(keyseq_bytes(r"\e "), vec![0x1b, b' ']);
    assert_eq!(keyseq_bytes("\\\\"), vec![0x5c]);
    assert_eq!(keyseq_bytes("\\\""), vec![0x22]);
    assert_eq!(keyseq_bytes(r"\200"), vec![0x80]);
    assert_eq!(keyseq_bytes("h"), vec![b'h']);
}

#[test]
fn function_tables_match_gnu_counts() {
    // GNU 5.3.20 oracle: `bind -l` = 176 names; the per-keymap
    // dumps carry 403/109/44/273/104 bound rows (rubash#2338).
    assert_eq!(READLINE_FUNCTIONS.len(), 176);
    assert_eq!(DEFAULT_FUNCTION_BINDINGS.len(), 403);
    assert_eq!(DEFAULT_BINDINGS_EMACS_META.len(), 109);
    assert_eq!(DEFAULT_BINDINGS_EMACS_CTLX.len(), 44);
    assert_eq!(DEFAULT_BINDINGS_VI_INSERT.len(), 273);
    assert_eq!(DEFAULT_BINDINGS_VI_MOVEMENT.len(), 104);
    assert!(is_known_function("complete"));
    assert!(is_known_function("history-search-backward"));
}

#[test]
fn old_style_prefix_meta_binds_the_emacs_meta_keymap() {
    // rubash#2923 (bind.c:1845-1855): the value names a keymap,
    // the sequence is the raw key byte, and the name match is
    // case-insensitive (_rl_stricmp).
    assert_eq!(
        parse_old_style_binding("Control-t: prefix-meta"),
        OldStyleSpec::Bind(ParsedBinding {
            keyseq: "\\C-t".to_string(),
            spec: BindingSpec::Keymap {
                name: "emacs-meta".to_string(),
            },
        })
    );
    assert_eq!(
        parse_old_style_binding("Control-t: PREFIX-META"),
        OldStyleSpec::Bind(ParsedBinding {
            keyseq: "\\C-t".to_string(),
            spec: BindingSpec::Keymap {
                name: "emacs-meta".to_string(),
            },
        })
    );
    // A META key keeps its raw byte (\364), never an ESC prefix.
    assert_eq!(
        parse_old_style_binding("Meta-t: prefix-meta"),
        OldStyleSpec::Bind(ParsedBinding {
            keyseq: "\\364".to_string(),
            spec: BindingSpec::Keymap {
                name: "emacs-meta".to_string(),
            },
        })
    );
    // A QUOTED "prefix-meta" value is a macro, not the hack
    // (the C's quoted arm runs first, bind.c:1834).
    assert_eq!(
        parse_old_style_binding("Control-t: \"prefix-meta\""),
        OldStyleSpec::Bind(ParsedBinding {
            keyseq: "\\C-t".to_string(),
            spec: BindingSpec::Macro {
                text: "prefix-meta".to_string(),
            },
        })
    );
}

#[test]
fn plain_dump_formats_match_rl_print_keybinding() {
    let seqs: Vec<String> = ["a", "b", "c", "d", "e", "f"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        format_function_plain("fn", &seqs),
        "fn can be found on \"a\", \"b\", \"c\", \"d\", \"e\", ..."
    );
    assert_eq!(
        format_function_plain("fn", &seqs[..2]),
        "fn can be found on \"a\", \"b\"."
    );
    // The unbound plain form has NO trailing period (unlike -q's).
    assert_eq!(
        format_function_plain_unbound("fn"),
        "fn is not bound to any keys"
    );
    assert_eq!(format_function_readable_unbound("fn"), "# fn (not bound)");
}

#[test]
fn parse_unix_command_spec_colon_form() {
    let (keyseq, command) = parse_unix_command_spec(r#""\C-g": echo bound-c-g"#).expect("parses");
    assert_eq!(keyseq, "\\C-g");
    assert_eq!(command, "echo bound-c-g");
}

#[test]
fn parse_unix_command_spec_space_form_with_quotes() {
    let (keyseq, command) =
        parse_unix_command_spec(r#""\C-r" "fzf --query $READLINE_LINE""#).expect("parses");
    assert_eq!(keyseq, "\\C-r");
    assert_eq!(command, "fzf --query $READLINE_LINE");
}

#[test]
fn parse_unix_command_spec_keeps_nested_quotes() {
    let (_keyseq, command) =
        parse_unix_command_spec(r#""\C-g": sh -c "echo inner""#).expect("parses");
    assert_eq!(command, r#"sh -c "echo inner""#);
}

#[test]
fn parse_unix_command_spec_errors_match_gnu() {
    let err = parse_unix_command_spec("noquotes").expect_err("rejected");
    assert_eq!(
        err.message,
        "noquotes: first non-whitespace character is not `\"'"
    );
    let err = parse_unix_command_spec(r#""\C-g"#).expect_err("rejected");
    assert!(err.message.contains("no closing"));
}

#[test]
fn parse_binding_line_macro_and_function() {
    let parsed = parse_binding_line(r#""\C-t": "ins-macro""#)
        .expect("this form")
        .expect("parses");
    assert_eq!(parsed.keyseq, "\\C-t");
    assert_eq!(
        parsed.spec,
        BindingSpec::Macro {
            text: "ins-macro".to_string()
        }
    );
    let parsed = parse_binding_line(r#""\C-o": accept-line"#)
        .expect("this form")
        .expect("parses");
    assert_eq!(
        parsed.spec,
        BindingSpec::Function {
            name: "accept-line".to_string()
        }
    );
}

#[test]
fn formats_match_gnu_probe_shapes() {
    assert_eq!(
        format_unix_command_readable("\\C-g", "echo bound-c-g"),
        "\"\\C-g\" \"echo bound-c-g\""
    );
    assert_eq!(
        format_macro_readable("\\C-t", "ins-macro"),
        "\"\\C-t\": \"ins-macro\""
    );
    assert_eq!(
        format_macro_plain("\\C-t", "ins-macro"),
        "\\C-t outputs ins-macro"
    );
    assert_eq!(
        format_function_plain("abort", &["\\C-g".to_string(), "\\C-x\\C-g".to_string()]),
        "abort can be found on \"\\C-g\", \"\\C-x\\C-g\"."
    );
    assert_eq!(
        format_query("self-insert", &[" ".to_string()]),
        "self-insert can be invoked via \" \"."
    );
    assert_eq!(
        format_query("self-insert", &[" ".to_string(), "!".to_string()]),
        "self-insert can be invoked via \" \", \"!\"."
    );
    assert_eq!(
        format_query(
            "self-insert",
            &[" ".to_string(), "!".to_string(), "?".to_string()]
        ),
        "self-insert can be invoked via \" \", \"!\", \"?\"."
    );
    assert_eq!(
        format_query_unbound("vi-editing-mode"),
        "vi-editing-mode is not bound to any keys."
    );
}

#[test]
fn untranslate_macro_value_matches_rl_untranslate() {
    // _rl_untranslate_macro_value (bind.c:722), use_escapes = 0,
    // byte shapes from the GNU 5.3.20 probes (rubash#2872/#2874).
    assert_eq!(untranslate_macro_value("echo hi\n"), "echo hi\\C-j");
    assert_eq!(untranslate_macro_value("a\tb"), "a\\C-ib");
    assert_eq!(untranslate_macro_value("a\x1bb"), "a\\eb");
    assert_eq!(untranslate_macro_value("a\x18b"), "a\\C-xb");
    assert_eq!(untranslate_macro_value("a\x7fb"), "a\\C-?b");
    assert_eq!(untranslate_macro_value("a\\b\"c"), "a\\\\b\\\"c");
    assert_eq!(untranslate_macro_value("plain"), "plain");
    // A meta byte prints \M- plus the unmeta'd character's own
    // rendering (0x9b = meta + ESC → \M-\e).
    assert_eq!(untranslate_macro_value("\u{9b}"), "\\M-\\e");
}

#[test]
fn query_truncates_at_five_with_ellipsis() {
    let seqs: Vec<String> = (0..7).map(|i| format!("\\C-{i}")).collect();
    let out = format_query("self-insert", &seqs);
    assert!(out.ends_with(", ..."), "got: {out}");
    assert!(out.contains("\\C-4"));
    assert!(!out.contains("\\C-5"), "only five shown: {out}");
}

#[test]
fn inputrc_parsing_extracts_bindings_and_editing_mode() {
    let text = "\n# comment\n\"\\C-k\": kill-whole-line\n\"\\C-t\": \"macro text\"\nset editing-mode vi\nset blink-matching-paren off\n$if term=xterm\n\"\\C-x\": beginning-of-line\n$endif\n";
    let (bindings, mode) = parse_inputrc(text);
    // `$if term=xterm` with no TERM in the wrapper env: the block is
    // skipped (GNU probe: term conditions compare $TERM verbatim).
    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings[0].0, "\\C-k");
    assert_eq!(mode, Some("vi".to_string()));
}

#[test]
fn inputrc_old_style_lines_bind_and_diagnose() {
    // rubash#2924: _rl_read_init_file feeds every line to
    // rl_parse_and_bind, so old-style keyname lines bind (with
    // the keymap stamp of the file's position) and their
    // diagnostics surface with file/line position.
    let text =
        "Control-t: undo\nset editing-mode vi\nControl-y: \"echo hi\"\nControl-x: prefix-meta\n";
    let parsed = parse_inputrc_with_env(text, "rc", &InputrcEnv::default(), &mut |_| None);
    assert_eq!(parsed.bindings.len(), 3);
    assert_eq!(
        parsed.bindings[0],
        (
            "\\C-t".to_string(),
            BindingSpec::Function {
                name: "undo".to_string()
            }
        )
    );
    assert_eq!(parsed.binding_keymaps[0], None);
    assert_eq!(
        parsed.bindings[1],
        (
            "\\C-y".to_string(),
            BindingSpec::Macro {
                text: "echo hi".to_string()
            }
        )
    );
    assert_eq!(parsed.binding_keymaps[1], Some("vi-insert".to_string()));
    assert_eq!(
        parsed.bindings[2].1,
        BindingSpec::Keymap {
            name: "emacs-meta".to_string()
        }
    );
    let parsed = parse_inputrc_with_env(
        "# c\nFoo-t: undo\n",
        "rc",
        &InputrcEnv::default(),
        &mut |_| None,
    );
    assert!(parsed.bindings.is_empty());
    assert_eq!(parsed.diagnostics.len(), 1);
    assert_eq!(parsed.diagnostics[0].line, 2);
    assert_eq!(parsed.diagnostics[0].core, "Foo-t: unknown key modifier");
}

#[test]
fn inputrc_term_condition_applies_when_term_matches() {
    let text = "$if term=xterm\n\"\\C-x\": beginning-of-line\n$else\n\"\\C-y\": yank\n$endif\n";
    let env = InputrcEnv {
        term: Some("xterm"),
        editing_mode: None,
    };
    let parsed = parse_inputrc_with_env(text, "", &env, &mut |_| None);
    assert_eq!(parsed.bindings.len(), 1);
    assert_eq!(parsed.bindings[0].0, "\\C-x");
    // $else branch when the term does not match (case-sensitive: GNU
    // probe `term=XTERM` does not match TERM=xterm).
    let env = InputrcEnv {
        term: Some("XTERM"),
        editing_mode: None,
    };
    let parsed = parse_inputrc_with_env(text, "", &env, &mut |_| None);
    assert_eq!(parsed.bindings.len(), 1);
    assert_eq!(parsed.bindings[0].0, "\\C-y");
}

#[test]
fn inputrc_mode_condition_defaults_to_emacs() {
    // rubash#2924: with no `set editing-mode` anywhere, the
    // current editing mode is emacs — a bare `$if mode=emacs`
    // block applies, `$if mode=vi` does not (GNU probe).
    let text = "$if mode=emacs\n\"\\C-x\": beginning-of-line\n$endif\n$if mode=vi\n\"\\C-y\": yank\n$endif\n";
    let parsed = parse_inputrc_with_env(text, "", &InputrcEnv::default(), &mut |_| None);
    assert_eq!(parsed.bindings.len(), 1);
    assert_eq!(parsed.bindings[0].0, "\\C-x");
}

#[test]
fn inputrc_mode_condition_follows_in_file_set() {
    let text = "set editing-mode vi\n$if mode=vi\n\"\\C-m\": vi-editing-mode\n$endif\n";
    let parsed = parse_inputrc_with_env(text, "", &InputrcEnv::default(), &mut |_| None);
    // The `set editing-mode vi` earlier in the file arms the later
    // mode= conditional (GNU probe).
    assert_eq!(parsed.bindings.len(), 1);
    assert_eq!(parsed.variables[0].0, "editing-mode");
    assert_eq!(parsed.variables[0].1, "vi");
    assert_eq!(parsed.variables[1].0, "keymap");
    assert_eq!(parsed.variables[1].1, "vi-insert");
    // The binding was parsed after the in-file set moved the
    // keymap, so it carries the vi-insert stamp (rubash#2447).
    assert_eq!(parsed.binding_keymaps, vec![Some("vi-insert".to_string())]);
}

#[test]
fn inputrc_binding_keymap_stamp_follows_in_file_sets() {
    let text = "\"\\C-g\": abort\nset keymap vi-command\n\"\\C-m\": vi-editing-mode\n";
    let parsed = parse_inputrc_with_env(text, "", &InputrcEnv::default(), &mut |_| None);
    assert_eq!(parsed.bindings.len(), 2);
    // Before the file moves the keymap the stamp stays open: the
    // binding belongs to the caller's starting keymap.
    assert_eq!(parsed.binding_keymaps[0], None);
    // `set keymap vi-command` stores the canonical `vi` keymap row
    // (rl_get_keymap_name spelling), and the next binding is
    // stamped with it.
    assert_eq!(parsed.binding_keymaps[1], Some("vi".to_string()));
}

#[test]
fn inputrc_set_variables_validate_and_normalize() {
    let text = "set completion-ignore-case on\nset completion-ignore-case maybe\nset keyseq-timeout abc\nset no-such-var on\nset editing-mode bogus\nset editing-mode VI\n";
    let parsed = parse_inputrc_with_env(text, "rc", &InputrcEnv::default(), &mut |_| None);
    // Non-`on` booleans normalize to `off`, garbage numbers to 0
    // (GNU probes: silent). `editing-mode VI` lowercases.
    let value = |name: &str| {
        parsed
            .variables
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    assert_eq!(value("completion-ignore-case"), "off");
    assert_eq!(value("keyseq-timeout"), "0");
    assert_eq!(value("editing-mode"), "vi");
    // Diagnostics: the unknown name and the bad editing-mode value
    // (`readline: rc: line N: …` shaped by the caller).
    assert_eq!(parsed.diagnostics.len(), 2);
    assert_eq!(parsed.diagnostics[0].line, 4);
    assert_eq!(
        parsed.diagnostics[0].core,
        "no-such-var: unknown variable name"
    );
    assert_eq!(parsed.diagnostics[1].line, 5);
    assert_eq!(
        parsed.diagnostics[1].core,
        "editing-mode: could not set value to `bogus'"
    );
}

#[test]
fn inputrc_include_and_nesting() {
    let text = "$if term=vt100\n$if term=vt100\n\"\\C-a\": beginning-of-line\n$endif\n$endif\n\"\\C-b\": backward-char\n";
    let parsed = parse_inputrc_with_env(text, "", &InputrcEnv::default(), &mut |_| None);
    // Nested $if with no TERM: inactive; the outer binding applies.
    assert_eq!(
        parsed
            .bindings
            .iter()
            .map(|(seq, _)| seq.as_str())
            .collect::<Vec<_>>(),
        vec!["\\C-b"]
    );
}

#[test]
fn variable_table_defaults_match_gnu_dump() {
    // `bind -v` order and defaults pinned against WSL GNU bash 5.3.0
    // (48 lines).
    assert_eq!(READLINE_VARIABLE_DEFAULTS.len(), 48);
    // bind.c:1874/1883: both variables sit on C ints initialized
    // to 1 (readline.c) — the 5.3.20 oracle prints them `on`
    // (rubash#2418; the WT 5.3.0 probe behind the original table
    // recorded them off, contradicted by source + oracle).
    assert_eq!(
        READLINE_VARIABLE_DEFAULTS[0],
        ("bind-tty-special-chars", "on")
    );
    assert_eq!(READLINE_VARIABLE_DEFAULTS[7], ("convert-meta", "on"));
    assert_eq!(READLINE_VARIABLE_DEFAULTS[35], ("visible-stats", "off"));
    assert_eq!(READLINE_VARIABLE_DEFAULTS[36], ("bell-style", "audible"));
    assert_eq!(
        READLINE_VARIABLE_DEFAULTS[47],
        ("vi-ins-mode-string", "(ins)")
    );
    let registry = crate::shell::bind_registry::BindRegistry::default();
    assert_eq!(registry.variable_value("editing-mode"), Some("emacs"));
    assert_eq!(registry.variable_value("keymap"), Some("emacs"));
}

#[test]
fn set_variable_outcomes_match_gnu_probes() {
    let mut registry = crate::shell::bind_registry::BindRegistry::default();
    // `bind 'set completion-ignore-case on'` → visible in `bind -v`.
    assert_eq!(
        registry.set_readline_variable("completion-ignore-case", "on"),
        SetVariableOutcome::Applied
    );
    assert_eq!(
        registry.variable_value("completion-ignore-case"),
        Some("on")
    );
    // Unknown name: ``readline: no-such-var: unknown variable name``,
    // command keeps running.
    assert_eq!(
        registry.set_readline_variable("no-such-var", "on"),
        SetVariableOutcome::UnknownVariable
    );
    // Bad editing-mode value: loud, variable unchanged.
    assert_eq!(
        registry.set_readline_variable("editing-mode", "bogus"),
        SetVariableOutcome::CouldNotSetValue
    );
    assert_eq!(registry.variable_value("editing-mode"), Some("emacs"));
    // Valid vi switches editing-mode AND keymap (GNU probe).
    assert_eq!(
        registry.set_readline_variable("editing-mode", "vi"),
        SetVariableOutcome::Applied
    );
    assert_eq!(registry.variable_value("editing-mode"), Some("vi"));
    assert_eq!(registry.variable_value("keymap"), Some("vi-insert"));
    assert_eq!(registry.editing_mode.as_deref(), Some("vi"));
    // Bad keymap is rejected loudly (sv_keymap returns 1 →
    // rl_variable_bind reports it, bind.c:2073), value unchanged
    // (rubash#2871; the earlier "silent" pin came from a probe
    // that never captured stderr).
    assert_eq!(
        registry.set_readline_variable("keymap", "bogus"),
        SetVariableOutcome::CouldNotSetValue
    );
    assert_eq!(registry.variable_value("keymap"), Some("vi-insert"));
    // Keymap names match case-insensitively and read back
    // canonically (bind.c:2424, rl_get_keymap_name).
    assert_eq!(
        registry.set_readline_variable("keymap", "VI"),
        SetVariableOutcome::Applied
    );
    assert_eq!(registry.variable_value("keymap"), Some("vi"));
    // sv_bell_style (bind.c:2227): bogus is rejected loudly, the
    // synonyms collapse to the preference's name, empty resets
    // to audible (rubash#2871).
    assert_eq!(
        registry.set_readline_variable("bell-style", "bogus"),
        SetVariableOutcome::CouldNotSetValue
    );
    assert_eq!(registry.variable_value("bell-style"), Some("audible"));
    assert_eq!(
        registry.set_readline_variable("bell-style", "on"),
        SetVariableOutcome::Applied
    );
    assert_eq!(registry.variable_value("bell-style"), Some("audible"));
    assert_eq!(
        registry.set_readline_variable("bell-style", "OFF"),
        SetVariableOutcome::Applied
    );
    assert_eq!(registry.variable_value("bell-style"), Some("none"));
    // Variable names match case-insensitively (find_string_var's
    // _rl_stricmp) and store under the canonical name.
    assert_eq!(
        registry.set_readline_variable("BELL-STYLE", "visible"),
        SetVariableOutcome::Applied
    );
    assert_eq!(registry.variable_value("bell-style"), Some("visible"));
}

#[test]
fn positional_errors_carry_readline_channel() {
    // Unclosed keyseq quote: `readline: …` text, no status effect.
    let err = parse_binding_line(r#""\C-t"#)
        .expect("this form")
        .expect_err("rejected");
    assert_eq!(
        err.readline_message.as_deref(),
        Some("\"\\C-t: no closing `\"' in key binding")
    );
    // Keyseq with no `: value`: no key sequence terminator.
    let err = parse_binding_line(r#""\C-t""#)
        .expect("this form")
        .expect_err("rejected");
    assert_eq!(
        err.readline_message.as_deref(),
        Some("\"\\C-t\": no key sequence terminator")
    );
    // Unclosed macro quote: bind.c:1731 frames the function text
    // in backtick/apostrophe (rubash#2873).
    let err = parse_binding_line(r#""\C-t": 'ins"#)
        .expect("this form")
        .expect_err("rejected");
    assert_eq!(
        err.readline_message.as_deref(),
        Some("`'ins': missing closing quote for macro")
    );
    // -x errors stay in the `bind:` channel (rc 1 there).
    let err = parse_unix_command_spec("noquotes").expect_err("rejected");
    assert!(err.readline_message.is_none());
    // Non-quote non-set text: not this form at all.
    assert!(parse_binding_line("ls -l").is_none());
}

#[test]
fn known_function_table_covers_common_names() {
    for name in [
        "self-insert",
        "accept-line",
        "beginning-of-line",
        // GNU's incremental search (C-r): funmap.c:131 registers
        // it as reverse-search-history.
        "reverse-search-history",
    ] {
        assert!(is_known_function(name), "{name} should be known");
    }
    assert!(!is_known_function("no-such-fn"));
    // `history-incremental-search-backward` is a zsh/zle widget
    // name, not a readline function: funmap.c carries only the
    // non-incremental-* family (funmap.c:114-117), the name
    // appears nowhere in the GNU tree, and the 5.3.20 oracle's
    // own `bind -q history-incremental-search-backward` answers
    // "unknown function name" (rc 1). Do not re-add it by
    // symmetry with history-search-backward /
    // history-substring-search-backward.
    assert!(!is_known_function("history-incremental-search-backward"));
}
