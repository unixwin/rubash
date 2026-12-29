use super::{CommandKind, CommandNode};

fn parse_commands(script: &str) -> Vec<CommandNode> {
    let tokens = crate::lexer::tokenize(script);
    crate::parser::parse(&tokens).commands
}

fn assert_tree_single_kind_invariant(nodes: &[CommandNode], script: &str) {
    for node in nodes {
        let count = node.structured_payload_count();
        assert!(
            count <= 1,
            "node in `{script}` violated single-kind exclusivity (count={count}): {node:?}"
        );
        for ps in &node.process_substitutions {
            assert_tree_single_kind_invariant(&ps.commands, script);
        }
        if let Some(p) = &node.pipeline_command {
            assert_tree_single_kind_invariant(&p.stages, script);
        }
        if let Some(l) = &node.and_or_list {
            assert_tree_single_kind_invariant(&l.commands, script);
        }
        if let Some(b) = &node.background_command {
            assert_tree_single_kind_invariant(std::slice::from_ref(&*b.command), script);
        }
        if let Some(t) = &node.time_command {
            assert_tree_single_kind_invariant(std::slice::from_ref(&*t.command), script);
        }
        if let Some(inv) = &node.inverted_command {
            assert_tree_single_kind_invariant(std::slice::from_ref(&*inv.command), script);
        }
        if let Some(sub) = &node.subshell_command {
            assert_tree_single_kind_invariant(&sub.body, script);
        }
        if let Some(grp) = &node.brace_group {
            assert_tree_single_kind_invariant(&grp.body, script);
        }
        if let Some(if_cmd) = &node.if_command {
            assert_tree_single_kind_invariant(&if_cmd.condition, script);
            assert_tree_single_kind_invariant(&if_cmd.then_body, script);
            for br in &if_cmd.elif_branches {
                assert_tree_single_kind_invariant(&br.condition, script);
                assert_tree_single_kind_invariant(&br.body, script);
            }
            if let Some(else_body) = &if_cmd.else_body {
                assert_tree_single_kind_invariant(else_body, script);
            }
        }
        if let Some(lp) = &node.loop_command {
            assert_tree_single_kind_invariant(&lp.condition, script);
            assert_tree_single_kind_invariant(&lp.body, script);
        }
        if let Some(fc) = &node.for_command {
            assert_tree_single_kind_invariant(&fc.body, script);
        }
        if let Some(sc) = &node.select_command {
            assert_tree_single_kind_invariant(&sc.body, script);
        }
        if let Some(cc) = &node.case_command {
            for cl in &cc.clauses {
                assert_tree_single_kind_invariant(&cl.body, script);
            }
        }
        if let Some(fn_cmd) = &node.function_command {
            assert_tree_single_kind_invariant(&fn_cmd.body, script);
        }
        if let Some(cp) = &node.coproc_command {
            if let Some(body) = &cp.body {
                assert_tree_single_kind_invariant(body, script);
            }
        }
    }
}

#[test]
fn kind_view_classifies_all_structured_command_variants() {
    type KindPredicate = fn(&CommandKind<'_>) -> bool;
    let cases: &[(&str, KindPredicate)] = &[
        ("echo hello", |k| matches!(k, CommandKind::Simple)),
        ("a=1 b=2", |k| matches!(k, CommandKind::Simple)),
        ("! true", |k| matches!(k, CommandKind::Inverted(_))),
        ("time echo hi", |k| matches!(k, CommandKind::Time(_))),
        ("echo bg &", |k| matches!(k, CommandKind::Background(_))),
        ("true && echo ok || echo no", |k| {
            matches!(k, CommandKind::AndOrList(_))
        }),
        ("echo a | cat", |k| matches!(k, CommandKind::Pipeline(_))),
        ("for x in 1 2; do echo $x; done", |k| {
            matches!(k, CommandKind::For(_))
        }),
        ("for ((i=0;i<3;i++)); do echo $i; done", |k| {
            matches!(k, CommandKind::For(_))
        }),
        ("(( x = 1 + 2 ))", |k| {
            matches!(k, CommandKind::Arithmetic(_))
        }),
        ("if true; then echo yes; else echo no; fi", |k| {
            matches!(k, CommandKind::If(_))
        }),
        ("while false; do echo x; done", |k| {
            matches!(k, CommandKind::Loop(_))
        }),
        ("until true; do echo x; done", |k| {
            matches!(k, CommandKind::Loop(_))
        }),
        ("[[ -n foo ]]", |k| matches!(k, CommandKind::Conditional(_))),
        ("( echo sub )", |k| matches!(k, CommandKind::Subshell(_))),
        ("case x in a) echo a ;; esac", |k| {
            matches!(k, CommandKind::Case(_))
        }),
        ("select x in a b; do break; done", |k| {
            matches!(k, CommandKind::Select(_))
        }),
        ("f() { echo hi; }", |k| {
            matches!(k, CommandKind::Function(_))
        }),
        ("{ echo grp; }", |k| matches!(k, CommandKind::BraceGroup(_))),
        ("coproc cat", |k| matches!(k, CommandKind::Coproc(_))),
    ];

    for (script, predicate) in cases {
        let cmds = parse_commands(script);
        assert!(
            !cmds.is_empty(),
            "expected at least one command for `{script}`"
        );
        assert_tree_single_kind_invariant(&cmds, script);
        let kind = cmds[0].kind_view();
        assert!(
            predicate(&kind),
            "unexpected CommandKind for `{script}`: {kind:?}"
        );
    }
}

#[test]
fn kind_view_classifies_parse_error_shapes() {
    for script in [
        "if then",
        "if true; then echo hi",
        "[[ a == ]]",
        "for x in; do",
        "( echo unclosed",
    ] {
        let cmds = parse_commands(script);
        assert!(!cmds.is_empty(), "expected error node for `{script}`");
        let has_parse_error = cmds
            .iter()
            .any(|c| matches!(c.kind_view(), CommandKind::ParseError(_)));
        assert!(
            has_parse_error,
            "expected CommandKind::ParseError for `{script}`, got: {:?}",
            cmds.iter().map(CommandNode::kind_view).collect::<Vec<_>>()
        );
    }
}

#[test]
fn kind_view_preserves_nested_exclusivity_across_wrappers() {
    for script in [
        "! time echo a | cat && { for x in 1 2; do if [[ $x == 1 ]]; then ((y=x+1)); fi; done; }",
        "f() { ( case $1 in *) while false; do echo nope; done ;; esac ) & }",
    ] {
        let cmds = parse_commands(script);
        assert!(!cmds.is_empty());
        assert_tree_single_kind_invariant(&cmds, script);
    }
}

#[test]
fn simple_command_kind_helper_agrees_with_kind_view() {
    let simple = parse_commands("echo ok");
    assert!(simple[0].is_simple_command_kind());
    assert_eq!(simple[0].structured_payload_count(), 0);
    assert!(simple[0].parse_error_view().is_none());

    let compound = parse_commands("if true; then echo ok; fi");
    assert!(!compound[0].is_simple_command_kind());
    assert_eq!(compound[0].structured_payload_count(), 1);
    assert!(compound[0].parse_error_view().is_none());
}
