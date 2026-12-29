// Cut #1 (#4209): additive read-only view introduced ahead of Cut #2 consumer migration.
#![allow(dead_code)]

//! Read-only tagged-union view over [`CommandNode`] (rubash#4209, Cut #1).
//!
//! `CommandNode` currently stores 16 mutually-exclusive compound/wrapper
//! `Option` payloads alongside the `__RUBASH_PARSE_ERROR_*` pseudo-assignment
//! family (already viewed via [`crate::parser::parse_error_view::ParseErrorView`]).
//!
//! This module introduces [`CommandKind`], a borrowed, exhaustive tagged-union
//! view derived on read without changing `CommandNode`'s storage layout or
//! `size_of::<CommandNode>()`. Subsequent `#4209` cuts can migrate consumers
//! onto `node.kind_view()` first, verify the `structured_payload_count() <= 1`
//! exclusivity invariant across the full parser suite, and only then replace
//! the flat `Option` slots with an owned `CommandPayload` enum.

use crate::parser::parse_error_view::ParseErrorView;

use super::{
    AndOrListCommand, ArithmeticCommand, BackgroundCommand, BraceGroupCommand, CaseCommand,
    CommandNode, ConditionalCommand, CoprocCommand, ForCommand, FunctionCommand, IfCommand,
    InvertedCommand, LoopCommand, PipelineCommand, SelectCommand, SubshellCommand, TimeCommand,
};

/// Exhaustive read-only classification of a [`CommandNode`].
///
/// Dispatch precedence mirrors `Executor`'s AST execution order:
/// parse-error carrier first, then wrapper nodes (`Inverted`, `Time`,
/// `Background`), list/pipeline connectors (`AndOrList`, `Pipeline`),
/// compound commands, and finally `Simple`.
#[derive(Debug, Clone)]
pub(crate) enum CommandKind<'a> {
    ParseError(Box<ParseErrorView>),
    Inverted(&'a InvertedCommand),
    Time(&'a TimeCommand),
    Background(&'a BackgroundCommand),
    AndOrList(&'a AndOrListCommand),
    Pipeline(&'a PipelineCommand),
    For(&'a ForCommand),
    Arithmetic(&'a ArithmeticCommand),
    If(&'a IfCommand),
    Loop(&'a LoopCommand),
    Conditional(&'a ConditionalCommand),
    Subshell(&'a SubshellCommand),
    Case(&'a CaseCommand),
    Select(&'a SelectCommand),
    Function(&'a FunctionCommand),
    BraceGroup(&'a BraceGroupCommand),
    Coproc(&'a CoprocCommand),
    Simple,
}

impl CommandNode {
    /// Decode this node's `__RUBASH_PARSE_ERROR_*` pseudo-assignment family
    /// into a typed [`ParseErrorView`], if present.
    #[inline]
    pub(crate) fn parse_error_view(&self) -> Option<ParseErrorView> {
        ParseErrorView::decode_from_assignments(&self.assignments)
    }

    /// Borrowed tagged-union view over this node's active payload.
    pub(crate) fn kind_view(&self) -> CommandKind<'_> {
        if let Some(err) = self.parse_error_view() {
            return CommandKind::ParseError(Box::new(err));
        }
        if let Some(inverted) = &self.inverted_command {
            return CommandKind::Inverted(inverted);
        }
        if let Some(time) = &self.time_command {
            return CommandKind::Time(time);
        }
        if let Some(bg) = &self.background_command {
            return CommandKind::Background(bg);
        }
        if let Some(list) = &self.and_or_list {
            return CommandKind::AndOrList(list);
        }
        if let Some(pipeline) = &self.pipeline_command {
            return CommandKind::Pipeline(pipeline);
        }
        if let Some(for_cmd) = self.for_command.as_deref() {
            return CommandKind::For(for_cmd);
        }
        if let Some(arith) = self.arithmetic_command.as_deref() {
            return CommandKind::Arithmetic(arith);
        }
        if let Some(if_cmd) = self.if_command.as_deref() {
            return CommandKind::If(if_cmd);
        }
        if let Some(loop_cmd) = self.loop_command.as_deref() {
            return CommandKind::Loop(loop_cmd);
        }
        if let Some(cond) = self.conditional_command.as_deref() {
            return CommandKind::Conditional(cond);
        }
        if let Some(subshell) = self.subshell_command.as_deref() {
            return CommandKind::Subshell(subshell);
        }
        if let Some(case_cmd) = self.case_command.as_deref() {
            return CommandKind::Case(case_cmd);
        }
        if let Some(select_cmd) = self.select_command.as_deref() {
            return CommandKind::Select(select_cmd);
        }
        if let Some(func) = self.function_command.as_deref() {
            return CommandKind::Function(func);
        }
        if let Some(group) = self.brace_group.as_deref() {
            return CommandKind::BraceGroup(group);
        }
        if let Some(coproc) = self.coproc_command.as_deref() {
            return CommandKind::Coproc(coproc);
        }
        CommandKind::Simple
    }

    /// Count how many of the 16 mutually-exclusive structured payload slots
    /// are populated on this node. A well-formed parser output must satisfy
    /// `structured_payload_count() <= 1` (prerequisite for Cut #2's owned
    /// tagged union replacement).
    pub(crate) fn structured_payload_count(&self) -> usize {
        usize::from(self.inverted_command.is_some())
            + usize::from(self.time_command.is_some())
            + usize::from(self.background_command.is_some())
            + usize::from(self.and_or_list.is_some())
            + usize::from(self.pipeline_command.is_some())
            + usize::from(self.for_command.is_some())
            + usize::from(self.arithmetic_command.is_some())
            + usize::from(self.if_command.is_some())
            + usize::from(self.loop_command.is_some())
            + usize::from(self.conditional_command.is_some())
            + usize::from(self.subshell_command.is_some())
            + usize::from(self.case_command.is_some())
            + usize::from(self.select_command.is_some())
            + usize::from(self.function_command.is_some())
            + usize::from(self.brace_group.is_some())
            + usize::from(self.coproc_command.is_some())
    }

    /// True when no structured payload or parse-error carrier is attached.
    #[inline]
    pub(crate) fn is_simple_command_kind(&self) -> bool {
        matches!(self.kind_view(), CommandKind::Simple)
    }
}

#[cfg(test)]
#[path = "kind_view_tests.rs"]
mod tests;
