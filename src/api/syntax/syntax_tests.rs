use super::{LineClass, SyntaxView};

fn view_of(source: &str) -> SyntaxView {
    let tokens = crate::lexer::tokenize(source);
    let ast = crate::parser::parse(&tokens);
    SyntaxView::from_ast("fixture.sh", &ast)
}

#[test]
fn simple_commands_are_stoppable_at_their_lines() {
    let view = view_of("echo one\necho two\nX=3\n");
    assert_eq!(view.classify_line(1), LineClass::Stoppable);
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
    assert_eq!(
        view.classify_line(3),
        LineClass::Stoppable,
        "assignments-only commands carry a seam (design 4.1)"
    );
}

#[test]
fn blank_comment_and_closing_lines_have_no_command() {
    let view = view_of("# a comment\n\necho hi\n");
    assert_eq!(view.classify_line(1), LineClass::NoCommand);
    assert_eq!(view.classify_line(2), LineClass::NoCommand);
    assert_eq!(view.classify_line(3), LineClass::Stoppable);
    assert_eq!(
        view.classify_line(99),
        LineClass::NoCommand,
        "a line past the end of the file has no command either"
    );
}

#[test]
fn heredoc_body_lines_have_no_command() {
    let view = view_of("cat <<EOF\nbody one\nbody two\nEOF\necho after\n");
    assert_eq!(view.classify_line(1), LineClass::Stoppable);
    assert_eq!(view.classify_line(2), LineClass::NoCommand);
    assert_eq!(view.classify_line(3), LineClass::NoCommand);
    assert_eq!(view.classify_line(4), LineClass::NoCommand);
    assert_eq!(view.classify_line(5), LineClass::Stoppable);
}

#[test]
fn continuation_lines_have_no_command_of_their_own() {
    let view = view_of("echo one \\\n    two\necho next\n");
    assert_eq!(view.classify_line(1), LineClass::Stoppable);
    assert_eq!(view.classify_line(2), LineClass::NoCommand);
    assert_eq!(view.classify_line(3), LineClass::Stoppable);
}

#[test]
fn if_head_line_is_stoppable_only_through_its_condition() {
    // Condition on the head line: the line stops (through the
    // condition command's own seam).
    let view = view_of("if test -f x; then\n  echo yes\nfi\n");
    assert_eq!(view.classify_line(1), LineClass::Stoppable);
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
    assert_eq!(view.classify_line(3), LineClass::NoCommand);
    // Condition on the following line: the bare `if` line is a
    // command line the trap never fires at.
    let view = view_of("if\n  test -f x\nthen\n  echo yes\nfi\n");
    assert_eq!(view.classify_line(1), LineClass::CommandOnly);
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
    assert_eq!(view.classify_line(3), LineClass::NoCommand);
}

#[test]
fn do_on_its_own_line_has_no_command() {
    let view = view_of("while read -r x\ndo\n  echo \"$x\"\ndone\n");
    assert_eq!(
        view.classify_line(1),
        LineClass::Stoppable,
        "the condition command shares the head line"
    );
    assert_eq!(view.classify_line(2), LineClass::NoCommand);
    assert_eq!(view.classify_line(3), LineClass::Stoppable);
    assert_eq!(view.classify_line(4), LineClass::NoCommand);
}

#[test]
fn function_definition_registers_site_and_body_lines() {
    let view = view_of("f() {\n  echo in-f\n}\nf\n");
    let site = view.function_site("f").expect("definition recorded");
    assert_eq!(site.definition_line, 1);
    assert_eq!(view.classify_line(1), LineClass::Stoppable);
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
    assert_eq!(
        view.classify_line(3),
        LineClass::NoCommand,
        "the closing brace line carries no command node"
    );
    assert_eq!(view.classify_line(4), LineClass::Stoppable);
    assert!(view.function_site("missing").is_none());
}

#[test]
fn detached_contexts_are_command_lines_but_never_stoppable() {
    let view = view_of("sleep 1 &\necho main\n");
    assert_eq!(view.classify_line(1), LineClass::CommandOnly);
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
    let view = view_of("echo >(cat > /dev/null)\necho main\n");
    assert_eq!(
        view.classify_line(1),
        LineClass::Stoppable,
        "the owning command itself is attached; only the \
         substitution body is detached"
    );
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
}

#[test]
fn subshell_and_comsub_bodies_keep_their_context() {
    let view = view_of("(\n  echo inner\n)\n");
    assert_eq!(
        view.classify_line(1),
        LineClass::NoCommand,
        "a bare `(` line starts no command; the body does"
    );
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
    assert_eq!(view.classify_line(3), LineClass::NoCommand);
    let view = view_of("X=$(echo inner)\necho outer\n");
    assert_eq!(view.classify_line(1), LineClass::Stoppable);
    assert_eq!(view.classify_line(2), LineClass::Stoppable);
}

#[test]
fn merge_unions_units_of_one_file() {
    let mut first = view_of("f() {\n  echo a\n}\n");
    let second = view_of("f\necho done\n");
    first.merge(second);
    assert!(first.function_site("f").is_some());
    assert_eq!(first.classify_line(1), LineClass::Stoppable);
    assert_eq!(first.classify_line(2), LineClass::Stoppable);
}

#[test]
fn coverage_spans_track_parsed_units_and_completion_is_sticky() {
    let mut view = view_of("echo one\n# mid\necho three\n");
    assert!(view.covers_line(1));
    assert!(
        view.covers_line(2),
        "a line between two commands of one unit is covered"
    );
    assert!(view.covers_line(3));
    assert!(
        !view.covers_line(9),
        "a line past every parsed unit is not covered"
    );
    assert!(!view.complete);
    let other = view_of("echo late\n");
    view.merge(other);
    assert!(!view.complete, "merging units does not complete a file");
    view.mark_complete();
    assert!(view.complete);
    let mut fresh = SyntaxView {
        file: "fixture.sh".to_string(),
        ..SyntaxView::default()
    };
    fresh.merge(view);
    assert!(fresh.complete, "completeness survives a merge");
}
