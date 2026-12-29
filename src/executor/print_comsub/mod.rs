//! GNU print_cmd.c canonical serializer for command-substitution bodies
//! (rubash#274).
//!
//! GNU never keeps the raw `$()` body text in the word: parse.y:4451
//! `parse_comsub` yyparse()s the body and REPLACES it with `print_comsub`'s
//! serialization (parse.y:4632 -> print_cmd.c:152 `make_command_string`
//! with `printing_comsub` set), and every later text exposure —
//! `$BASH_COMMAND` for the enclosing command, `declare -f`, xtrace of the
//! word — carries that canonical form. Rubash executes the raw body (the
//! comsub line model reproduces the canonical numbering instead), so the
//! canonical text is produced here on demand for the text-exposure sites.
//!
//! The layout rules port each print_cmd.c printer verbatim:
//!
//! - `cprintf`/`indent(amount)`/`newline(s)`/`semicolon()` are
//!   print_cmd.c:1495-1528: `newline` prints `\n` + current indentation +
//!   `s`; `semicolon` prints `;` unless the buffer already ends in `\n`
//!   (or ` &`).
//! - A `;` list connector prints `;` + one space; a newline connector
//!   prints the newline itself in comsub mode (`s[0] = printing_comsub ?
//!   c : ';'`, print_cmd.c:290-319) and the next command starts with the
//!   current indentation. Inside a function definition every separator
//!   additionally ends with `\n` (print_cmd.c:309), so `;`-joined
//!   statements each get a line and newline separators leave a blank
//!   line. Which connector applies is the same consume-once newline-run
//!   boundary set the comsub line model uses
//!   (`canonical_newline_boundaries`): a run of physical line breaks only
//!   becomes a newline connector when the statement did not already end
//!   with an explicit `;`/`&`/`&&`/`||`/`|`.
//! - for/select (print_cmd.c:618): `for %s in words;` `\n` `do` `\n`
//!   indent+4 body `;` `\n` `done`. Arith-for (print_cmd.c:635):
//!   `for ((init; test; step))` with the same tail.
//! - while/until (print_cmd.c:812): `while test; do` `\n` indent+4 body
//!   `\n` `done`.
//! - if (print_cmd.c:836): `if test; then` `\n` body; every `elif` prints
//!   as a nested `else` + `if` (the parser has no elif node — the false
//!   case holds a nested if); `fi` per nesting level.
//! - case (print_cmd.c:750): `case word in ` + clauses; in comsub the
//!   first clause's patterns stay on the `in` line (print_cmd.c:771
//!   suppresses the newline so a later re-parse never reads a reserved
//!   word after `in`), the action at indent+4 inside the clause's own
//!   +4, `;;`/`;&`/`;;&` on their own line, `esac` at the end.
//! - function definitions (print_cmd.c:1323): `function name () ` `\n`
//!   `{ ` `\n` indent+4 body `\n` `}` — the `function` prefix is printed
//!   even for `name() { ... }` sources when not posixly_correct
//!   (print_cmd.c:1346-1351; verified against WSL GNU Bash 5.3.0,
//!   target/resid1/p274k.sh).
//! - groups (print_cmd.c:693): `{ body; }` on one line outside function
//!   definitions, braces on their own lines inside one. Subshells
//!   (print_cmd.c:348): `( body )`. Words print their raw token text
//!   (quotes intact, print_cmd.c:586 `command_print_word_list` joined with
//!   single spaces), which is also why run-together source whitespace
//!   collapses (`$(echo    a   b)` -> `$(echo a b)`).
//!
//! Verified against WSL GNU Bash 5.3.0 (2026-09-28,
//! target/resid1/p274{d..l}.sh): simple/for/while/if/elif/case/function/
//! group/subshell/pipeline/redirect shapes byte-identical through ERR- and
//! DEBUG-trap `$BASH_COMMAND` exposure.

use super::*;

mod constructs;

/// Canonical `print_comsub` serialization of a `$(...)` body. Re-parses the
/// raw body with the comsub-body tokenizer (the same parse
/// `command_substitution_node` performs) and prints it with
/// [`ComsubPrinter`]. Parse failures degrade to the trimmed raw text — the
/// caller is producing a diagnostic string, and GNU's replacement only
/// exists for bodies that parsed.
pub(in crate::executor) fn print_comsub_text(
    source: &str,
    posix: bool,
    start_line: usize,
) -> String {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let tokens = crate::lexer::tokenize_comsub_body(trimmed, posix, start_line.max(1), true);
    let ast = crate::parser::parse(&tokens);
    let boundaries = super::command_substitution::canonical_newline_boundaries(&tokens);
    let mut printer = ComsubPrinter {
        out: String::new(),
        indentation: 0,
        skip_this_indent: 0,
        inside_function_def: 0,
        boundaries,
    };
    printer.print_command_list(&ast.commands);
    printer.out
}

/// Replace every `$()` span of `text` with its canonical print_comsub form,
/// the way parse_comsub rewrites the word at parse time (parse.y:4632).
/// Backquote and `${ ... }` (funsub/valsub) spans keep their raw text — GNU
/// extracts those verbatim (parse.y:3877 parse_matched_pair), never through
/// print_comsub.
///
/// The span scan is the LIVE variant (rubash#2789): it replays the word's
/// lexical state like parse.y:5305 read_token_word, so a `$(` inside
/// single quotes or behind a backslash is literal text and stays raw —
/// GNU's parse_comsub only ever saw lexer-recognized openers
/// (`: pre'$(echo sq >&2)'${-x$(echo hi >&2)}` cites the quoted span raw,
/// rubash#3543).
pub(in crate::executor) fn canonicalize_comsub_spans(text: &str) -> String {
    if !text.contains("$(") {
        return text.to_string();
    }
    let substitutions = crate::parser::command_substitutions_in_word_live_public(text);
    if substitutions.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    for substitution in &substitutions {
        if substitution.backtick || substitution.current_shell {
            continue;
        }
        let canonical = print_comsub_text(&substitution.source, false, 1);
        if canonical.is_empty() {
            continue;
        }
        out = out.replacen(&substitution.text, &format!("$({canonical})"), 1);
    }
    out
}

struct ComsubPrinter {
    out: String,
    indentation: usize,
    skip_this_indent: usize,
    inside_function_def: usize,
    boundaries: std::collections::HashSet<usize>,
}

impl ComsubPrinter {
    fn cprintf(&mut self, text: &str) {
        self.out.push_str(text);
    }

    /// print_cmd.c:1507 `indent(amount)` — `amount` spaces.
    fn indent(&mut self) {
        let spaces = " ".repeat(self.indentation);
        self.cprintf(&spaces);
    }

    /// print_cmd.c:1495 `newline(string)` — `\n` + indentation + string.
    fn newline(&mut self, text: &str) {
        self.cprintf("\n");
        self.indent();
        self.cprintf(text);
    }

    /// print_cmd.c:1520 `semicolon()` — `;` unless the buffer already ends
    /// in `\n` or ` &`.
    fn semicolon(&mut self) {
        if self.out.ends_with('\n') || self.out.ends_with(" &") {
            return;
        }
        self.cprintf(";");
    }

    fn word_source_text(word: &str, metadata: Option<&WordMetadata>) -> String {
        metadata
            .filter(|metadata| metadata.value == *word && !metadata.raw.is_empty())
            .map(|metadata| metadata.raw.clone())
            .unwrap_or_else(|| word.to_string())
    }

    fn words_source_text(words: &[String], metadata: &[WordMetadata]) -> String {
        words
            .iter()
            .enumerate()
            .map(|(index, word)| Self::word_source_text(word, metadata.get(index)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// A command list with print_cmd.c's `;`/newline connector rules (the
    /// `case ';'`/`case '\n'` arms of make_command_string_internal,
    /// print_cmd.c:288-319). The first command's connector belongs to the
    /// caller (the construct that opened the list printed its header).
    ///
    /// rubash#3662: a previous `command &` is NOT followed by a `;`
    /// connector — in GNU's tree `a & b` is a single connection whose
    /// connector IS `&` (print_cmd.c:257-272: prints ` &`, plus a space
    /// only when a second command follows), so no `;` connector node
    /// exists after it, and the list grammar admits only a newline_list
    /// after `&` (parse.y:1275/1290). The background arm below already
    /// printed the ` &`; the connector only adds the separating space
    /// (the ast_print.rs print_command_list branch does the same — that
    /// is why `declare -f` was already correct while this printer
    /// emitted `& ;`, a syntax error that killed every respawned
    /// background child whose prelude carried such a function).
    /// The boundary is still consumed (consume-once discipline) even
    /// though nothing is printed for it.
    fn print_command_list(&mut self, commands: &[CommandNode]) {
        for (index, command) in commands.iter().enumerate() {
            if index > 0 {
                // Consume-once: the boundary belongs to the first command
                // starting on that raw line; a `;`-joined follower on the
                // same line stays on the canonical line (probe g1 of the
                // comsub line model: `a <nl> b1; b2` prints `b1; b2`).
                let newline_connector = command
                    .line
                    .is_some_and(|line| self.boundaries.remove(&line));
                if commands[index - 1].background_command.is_some() {
                    // The " &" suffix was already printed by the command
                    // itself; the connector only adds the separating
                    // space (print_cmd.c:257-272 `&` case). No `;` and
                    // no newline: `& ;` is a parse error, and GNU's `&`
                    // case prints no inside_function_def newline either.
                    self.cprintf(" ");
                    self.skip_this_indent += 1;
                } else {
                    self.print_connector(newline_connector);
                }
            }
            let start = command.line;
            let end = command.end_line;
            self.print_command(command);
            // Drain every boundary inside this command's raw span, exactly
            // like the line model's span draining: a newline-run pointing at
            // the construct's own `do`/`then`/`esac` was consumed by the
            // construct's internal layout and must not become the next
            // sibling's connector (probe g3: `done; follower` stays on the
            // closer's line).
            if let (Some(start), Some(end)) = (start, end.or(start)) {
                self.boundaries.retain(|raw| *raw < start || *raw > end);
            }
        }
    }

    /// The `;` / `\n` connector between two list members (print_cmd.c:288-319):
    /// comsub printing keeps newline connectors as newlines, `;` connectors
    /// print `;` + one space, and inside a function definition every
    /// separator additionally ends with its own newline.
    fn print_connector(&mut self, newline_connector: bool) {
        if newline_connector {
            self.cprintf("\n");
        } else {
            self.cprintf(";");
        }
        if self.inside_function_def > 0 {
            self.cprintf("\n");
        } else if !newline_connector {
            self.cprintf(" ");
        }
    }

    fn print_command(&mut self, command: &CommandNode) {
        if self.skip_this_indent > 0 {
            self.skip_this_indent -= 1;
        } else {
            self.indent();
        }

        if let Some(time_command) = &command.time_command {
            self.cprintf("time ");
            if time_command.posix_format {
                self.cprintf("-p ");
            }
            if time_command.inverted {
                self.cprintf("! ");
            }
            self.skip_this_indent += 1;
            self.print_command(&time_command.command);
            self.print_redirects_of(command);
            return;
        }
        if let Some(inverted) = &command.inverted_command {
            self.cprintf("! ");
            self.skip_this_indent += 1;
            self.print_command(&inverted.command);
            self.print_redirects_of(command);
            return;
        }
        if let Some(background) = &command.background_command {
            // print_command already indented for this command; the
            // wrapped child prints at the SAME level (GNU print_cmd.c
            // indents once per command, print_cmd.c:1495/1507) — skip
            // its indent like the time/!/pipeline arms do, or `&`
            // bodies print one level too deep.
            self.skip_this_indent += 1;
            self.print_command(&background.command);
            // print_cmd.c:257-272 `&` connector case: prints ` &`, plus
            // one space only when a second command follows — the space
            // belongs to the enclosing list logic (print_command_list's
            // background branch above), never to this arm. The old ` & `
            // trailing space both fed `& ;` through print_connector and
            // defeated semicolon()'s `ends_with(" &")` guard, so a body
            // ending in a background command (loop/if/function closer)
            // printed `& ;` too (rubash#3662 family).
            self.cprintf(" &");
            self.print_redirects_of(command);
            return;
        }
        if let Some(pipeline) = &command.pipeline_command {
            for (index, stage) in pipeline.stages.iter().enumerate() {
                if index > 0 {
                    // print_cmd.c:249-272 (cm_connection, connector '|'):
                    // the stages print joined by " | " — the deferred-
                    // heredoc string carries " |" and a following
                    // cprintf(" ") separates it from the next stage.
                    // Joining with a bare space instead flattened the
                    // pipeline into one simple command's word list in
                    // every canonical re-print (rubash#1704: a comsub
                    // `$(echo abc | awk '...')` inside a respawned
                    // background function body ran as `echo abc awk
                    // '...'`; rubash#1664: a respawned background child
                    // re-parsed `$(echo hi | cat)` as `$(echo hi cat)`).
                    self.cprintf(" | ");
                    self.skip_this_indent += 1;
                }
                self.print_command(stage);
            }
            self.print_redirects_of(command);
            return;
        }
        if let Some(and_or) = &command.and_or_list {
            for (index, member) in and_or.commands.iter().enumerate() {
                if index > 0 {
                    let connector = and_or.operators.get(index - 1).map(String::as_str);
                    self.cprintf(match connector {
                        Some("||") => " || ",
                        _ => " && ",
                    });
                    self.skip_this_indent += 1;
                }
                self.print_command(member);
            }
            self.print_redirects_of(command);
            return;
        }
        if let Some(for_command) = &command.for_command {
            self.print_for_or_select(
                for_command.variable.as_str(),
                &for_command.words,
                &for_command.word_metadata,
                for_command.default_positional,
                for_command.arithmetic.as_ref(),
                &for_command.body,
            );
            self.print_redirects_of(command);
            return;
        }
        if let Some(select_command) = &command.select_command {
            self.print_for_or_select(
                select_command.variable.as_str(),
                &select_command.words,
                &select_command.word_metadata,
                select_command.default_positional,
                None,
                &select_command.body,
            );
            self.print_redirects_of(command);
            return;
        }
        if let Some(loop_command) = &command.loop_command {
            // print_cmd.c:812 print_until_or_while.
            self.cprintf(if loop_command.until {
                "until "
            } else {
                "while "
            });
            self.skip_this_indent += 1;
            self.print_command_list(&loop_command.condition);
            self.semicolon();
            self.cprintf(" do\n");
            self.indentation += 4;
            self.print_command_list(&loop_command.body);
            self.indentation -= 4;
            self.semicolon();
            self.newline("done");
            self.print_redirects_of(command);
            return;
        }
        if let Some(if_command) = &command.if_command {
            self.print_if_command(if_command);
            self.print_redirects_of(command);
            return;
        }
        if let Some(case_command) = &command.case_command {
            self.print_case_command(case_command);
            self.print_redirects_of(command);
            return;
        }
        if let Some(function_command) = &command.function_command {
            self.print_function_def(function_command);
            self.print_redirects_of(command);
            return;
        }
        if let Some(group) = &command.brace_group {
            // print_cmd.c:693 print_group_command.
            self.cprintf("{ ");
            if self.inside_function_def == 0 {
                self.skip_this_indent += 1;
            } else {
                self.cprintf("\n");
                self.indentation += 4;
            }
            self.print_command_list(&group.body);
            if self.inside_function_def > 0 {
                self.cprintf("\n");
                self.indentation -= 4;
                self.indent();
            } else {
                self.semicolon();
                self.cprintf(" ");
            }
            self.cprintf("}");
            self.print_redirects_of(command);
            return;
        }
        if let Some(subshell) = &command.subshell_command {
            // print_cmd.c:348: `( body )`.
            self.cprintf("( ");
            self.skip_this_indent += 1;
            self.print_command_list(&subshell.body);
            self.cprintf(" )");
            self.print_redirects_of(command);
            return;
        }
        if let Some(coproc) = &command.coproc_command {
            // print_cmd.c:349-356: `coproc ` + NAME (unless the body is a
            // simple command whose words carry it) + body.
            self.cprintf("coproc ");
            let body_is_simple = coproc.body.is_none();
            if !body_is_simple {
                if let Some(name) = &coproc.name {
                    self.cprintf(&format!("{name} "));
                }
            }
            self.skip_this_indent += 1;
            match &coproc.body {
                Some(body) => self.print_command_list(body),
                None => {
                    let text = Self::words_source_text(&coproc.words, &coproc.word_metadata);
                    self.cprintf(&text);
                }
            }
            self.print_redirects_of(command);
            return;
        }
        if let Some(arithmetic) = &command.arithmetic_command {
            // print_cmd.c:879 print_arith_command: `((expression))`.
            let expression = arithmetic
                .raw_expression
                .as_deref()
                .unwrap_or(&arithmetic.expression);
            self.cprintf(&format!("(({expression}))"));
            self.print_redirects_of(command);
            return;
        }
        if let Some(conditional) = &command.conditional_command {
            // print_cmd.c print_cond_command prints the [[ ]] expression
            // tree; the raw arg sequence carries the operator text.
            let text = conditional
                .arg_metadata
                .iter()
                .enumerate()
                .map(|(index, metadata)| {
                    Self::word_source_text(
                        conditional
                            .args
                            .get(index)
                            .map(String::as_str)
                            .unwrap_or(""),
                        Some(metadata),
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            // The closing `]]` is kept in the argument list; adding it again
            // printed `]] ]]`, which does not re-parse.
            if conditional.args.last().map(String::as_str) == Some("]]") {
                self.cprintf(&format!("[[ {text}"));
            } else {
                self.cprintf(&format!("[[ {text} ]]"));
            }
            self.print_redirects_of(command);
            return;
        }

        // cm_simple (print_cmd.c:578 print_simple_command): GNU's word list
        // carries the leading assignment words; emit them first, then the
        // command words, then the redirection list.
        let mut parts = Vec::new();
        for (index, (name, value)) in command.assignments.iter().enumerate() {
            let raw = command
                .assignment_raws
                .get(index)
                .filter(|raw| !raw.is_empty())
                .unwrap_or(value);
            let text = format!("{name}={raw}");
            parts.push(canonicalize_comsub_spans(&text));
        }
        for (index, word) in command.words.iter().enumerate() {
            let text = Self::word_source_text(word, command.word_metadata.get(index));
            parts.push(canonicalize_comsub_spans(&text));
        }
        self.cprintf(&parts.join(" "));
        self.print_redirects_of(command);
    }
}

#[cfg(test)]
mod tests {
    use super::print_comsub_text;

    /// rubash#3662: a background job inside `$(...)` must re-serialize as
    /// `: & put ...`, never `: & ; put ...` — `&` followed by `;` is a
    /// syntax error (parse.y:1275/1290: only newline_list may follow `&`),
    /// and the old `& ;` spelling killed every respawned background child
    /// whose function prelude carried such a comsub.
    #[test]
    fn issue_3662_comsub_background_job_keeps_ampersand_connector() {
        assert_eq!(
            print_comsub_text(": & put \"$!\"", false, 1),
            ": & put \"$!\""
        );
    }

    /// Same shape with a `;`-joined follower after the backgrounded
    /// command: the `;` between the follower and the next command stays.
    #[test]
    fn issue_3662_comsub_background_then_semicolon_follower() {
        assert_eq!(print_comsub_text("a & b; c", false, 1), "a & b; c");
    }

    /// The `[[ ]]` words keep their closing `]]`; printing added a second
    /// one, so a function holding `$([[ ... ]])` printed text that did not
    /// parse in the child that received it.
    #[test]
    fn comsub_conditional_prints_one_closing_bracket_pair() {
        assert_eq!(
            print_comsub_text("[[ -d /etc ]] && echo y", false, 1),
            "[[ -d /etc ]] && echo y"
        );
    }

    /// Control: a plain `;` list is untouched by the background branch.
    #[test]
    fn issue_3662_comsub_plain_semicolon_list_unchanged() {
        assert_eq!(
            print_comsub_text("echo a; echo b", false, 1),
            "echo a; echo b"
        );
    }

    /// rubash#3662 family: a construct body ending in a background command
    /// must not gain a `;` from its closer either — the background arm now
    /// prints ` &` with no trailing space, so semicolon() (print_cmd.c:1520)
    /// suppresses after it, exactly as GNU does.
    #[test]
    fn issue_3662_comsub_loop_body_ending_in_background() {
        assert_eq!(
            print_comsub_text("while false; do\n: &\ndone; echo ok", false, 1),
            "while false; do\n    : &\ndone; echo ok"
        );
    }
}
