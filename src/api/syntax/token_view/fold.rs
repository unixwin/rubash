//! Role-folding state machine for [`super::TokenView`].

use super::{TokenKindView, TokenRole};
use crate::lexer::Token;

/// Whether the engine's builtin table names `name`.
fn is_builtin_name(name: &str) -> bool {
    crate::executor::Executor::builtin_command_names()
        .binary_search(&name)
        .is_ok()
}

/// The folded position/role state over one projection. See
/// [`TokenRole`] for the sources; the transitions mirror the
/// grammar the lexer itself stamps (a structural keyword is one
/// whose stamp says so — the same stamp the parser consumes).
pub(super) struct Fold {
    /// The next word may be a command word (segment start, after
    /// a separator or an opening keyword). True at the start of
    /// the text.
    expect_command: bool,
    /// The next word-shaped span is a redirection target.
    redirect_target: bool,
    /// The next word-shaped span is a function name (after the
    /// `function` keyword).
    function_name_next: bool,
    /// After a structural `time`: its dash-options ride before
    /// the command word.
    time_prefix: bool,
    /// The `for` / `select` variable-and-list walk.
    for_phase: ForPhase,
    /// Open `case` clauses, innermost last.
    case_stack: Vec<CaseFrame>,
}

impl Default for Fold {
    fn default() -> Self {
        Fold {
            expect_command: true,
            redirect_target: false,
            function_name_next: false,
            time_prefix: false,
            for_phase: ForPhase::None,
            case_stack: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ForPhase {
    #[default]
    None,
    /// The loop variable is next.
    Variable,
    /// The word list (including the demoted `in`) runs to `do`
    /// or a separator.
    List,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CasePhase {
    /// The subject word, then the structural `in`.
    Head,
    /// Pattern words and `|` alternation, to the close stamp.
    Patterns,
    /// The clause body, to its `;;`-family terminator or `esac`.
    Body,
}

struct CaseFrame {
    phase: CasePhase,
    subject_seen: bool,
}

/// A `case` clause terminator as the lexer emits it: a plain word
/// (the terminators are not operators in the token stream).
fn is_case_terminator(raw: &str) -> bool {
    matches!(raw, ";;" | ";&" | ";;&")
}

impl Fold {
    /// Fold one token into the state; returns its
    /// `(command_position, role)`.
    pub(super) fn apply(
        &mut self,
        token: &Token,
        kind: TokenKindView,
        value: &str,
    ) -> (bool, TokenRole) {
        // Redirection operators: the next word-shaped span is the
        // target, whatever position the command is in.
        if matches!(
            kind,
            TokenKindView::RedirectOut
                | TokenKindView::RedirectIn
                | TokenKindView::Append
                | TokenKindView::RedirectErr
                | TokenKindView::RedirectErrAppend
                | TokenKindView::HereDoc
                | TokenKindView::HereString
        ) {
            self.redirect_target = true;
            return (false, TokenRole::Plain);
        }
        // Here-doc bodies are inert data.
        if kind == TokenKindView::HereDocBody {
            return (false, TokenRole::Plain);
        }
        let word_shaped = kind.is_word_shaped();
        if self.redirect_target {
            self.redirect_target = false;
            if word_shaped {
                return (false, TokenRole::RedirectTarget);
            }
            // A non-word after a redirect operator is malformed
            // input; fall through and classify it on its own feet.
        }
        // `case` phases intercept before the general fold.
        if !self.case_stack.is_empty() {
            let top = self.case_stack.len() - 1;
            match self.case_stack[top].phase {
                CasePhase::Head => {
                    if word_shaped && !self.case_stack[top].subject_seen {
                        self.case_stack[top].subject_seen = true;
                        return (false, TokenRole::Plain);
                    }
                    if kind == TokenKindView::Keyword
                        && token.structural_keyword()
                        && token.raw == "in"
                    {
                        self.case_stack[top].phase = CasePhase::Patterns;
                        return (false, TokenRole::Reserved);
                    }
                }
                CasePhase::Patterns => {
                    if token.case_pattern_close {
                        self.case_stack[top].phase = CasePhase::Body;
                        self.expect_command = true;
                        return (false, TokenRole::Plain);
                    }
                    if kind == TokenKindView::Keyword && token.structural_keyword() {
                        if token.raw == "(" {
                            return (false, TokenRole::Reserved);
                        }
                        // A structural keyword is not a pattern:
                        // `esac` (which pops the frame) and a
                        // nested `case` fall through to the
                        // general fold below.
                    } else if kind == TokenKindView::Pipe || word_shaped {
                        return (false, TokenRole::Plain);
                    }
                }
                CasePhase::Body => {
                    if word_shaped && is_case_terminator(&token.raw) {
                        self.case_stack[top].phase = CasePhase::Patterns;
                        return (false, TokenRole::Plain);
                    }
                    // `esac` and nested constructs fall through.
                }
            }
        }
        match kind {
            TokenKindView::Semicolon
            | TokenKindView::Background
            | TokenKindView::And
            | TokenKindView::Or
            | TokenKindView::Pipe
            | TokenKindView::PipeErr => {
                self.expect_command = true;
                self.for_phase = ForPhase::None;
                self.time_prefix = false;
                self.function_name_next = false;
                (false, TokenRole::Plain)
            }
            TokenKindView::Keyword if token.structural_keyword() => {
                self.structural_keyword(&token.raw)
            }
            _ if word_shaped => self.word(value, kind, &token.raw),
            _ => (false, TokenRole::Plain),
        }
    }

    /// The structural-keyword arm: `role` is `Reserved`, command
    /// position is the position the keyword itself stands in, and
    /// the state transition is the grammar's.
    fn structural_keyword(&mut self, raw: &str) -> (bool, TokenRole) {
        let command_position = self.expect_command;
        match raw {
            "if" | "while" | "until" => {
                self.expect_command = true;
            }
            "then" | "do" | "else" | "elif" => {
                self.expect_command = true;
                self.for_phase = ForPhase::None;
            }
            "fi" | "done" => {
                self.expect_command = false;
            }
            "for" | "select" => {
                self.expect_command = false;
                self.for_phase = ForPhase::Variable;
            }
            "case" => {
                self.case_stack.push(CaseFrame {
                    phase: CasePhase::Head,
                    subject_seen: false,
                });
                self.expect_command = false;
            }
            "esac" => {
                self.case_stack.pop();
                self.expect_command = false;
            }
            "function" => {
                self.function_name_next = true;
                self.expect_command = false;
            }
            "time" => {
                self.time_prefix = true;
                self.expect_command = true;
            }
            "coproc" => {
                self.expect_command = true;
            }
            "{" if raw.len() > 1 => {
                // A folded brace group is one complete command.
                self.expect_command = false;
            }
            "(" => {
                // A subshell `(` stands at command position
                // itself (the state already expects a command, so
                // nothing changes); a `(` after a command word is
                // a function definition's parameter list and opens
                // no command position.
            }
            "{" | "!" => {
                self.expect_command = true;
            }
            "}" | ")" => {
                self.expect_command = false;
            }
            _ => {}
        }
        (command_position, TokenRole::Reserved)
    }

    /// The word arm (word-shaped kinds, demoted keywords
    /// included).
    fn word(&mut self, value: &str, kind: TokenKindView, raw: &str) -> (bool, TokenRole) {
        if self.function_name_next {
            self.function_name_next = false;
            return (false, TokenRole::Plain);
        }
        match self.for_phase {
            ForPhase::Variable => {
                self.for_phase = ForPhase::List;
                return (false, TokenRole::Plain);
            }
            ForPhase::List => return (false, TokenRole::Plain),
            ForPhase::None => {}
        }
        if self.time_prefix && raw.starts_with('-') {
            // `time`'s own options ride before the command word.
            return (false, TokenRole::Plain);
        }
        self.time_prefix = false;
        if self.expect_command {
            if kind == TokenKindView::Assignment {
                // A prefix assignment: the command word is still
                // to come, so command position stays open.
                return (true, TokenRole::Assignment);
            }
            self.expect_command = false;
            let role = if is_builtin_name(value) {
                TokenRole::Builtin
            } else {
                TokenRole::Plain
            };
            (true, role)
        } else {
            (false, TokenRole::Plain)
        }
    }
}
