#[cfg(test)]
mod stray_close_tests {
    use super::super::*;

    fn marker_source(ast: &Ast) -> String {
        ast.commands
            .iter()
            .find_map(|command| {
                command
                    .get_assignment("__RUBASH_PARSE_SOURCE__")
                    .map(|value| value.clone())
            })
            .unwrap_or_default()
    }

    #[test]
    fn eval_style_verbatim_line_echo_preserves_original_spacing() {
        // The eval string: one line, caller at script line 199 -> offset 198.
        let source_text = String::from("case esac in esac) ;; *) echo \"x\";; esac");
        let tokens = crate::lexer::tokenize(&source_text);
        let mut tokens = tokens;
        for token in tokens.iter_mut() {
            token.position += 198;
        }
        let ast = parse_with_options(
            &tokens,
            ParseLoopOptions {
                stray_close_is_error: true,
                source_text: Some(source_text.clone().into()),
                source_line_offset: 198,
                ..ParseLoopOptions::default()
            },
        );
        assert_eq!(marker_source(&ast), source_text);
    }

    #[test]
    fn without_source_text_falls_back_to_token_join() {
        let source_text = ") echo never ;; esac";
        let tokens = crate::lexer::tokenize(source_text);
        let ast = parse_with_options(
            &tokens,
            ParseLoopOptions {
                stray_close_is_error: true,
                ..ParseLoopOptions::default()
            },
        );
        assert_eq!(marker_source(&ast), ") echo never ;; esac");
    }
}
