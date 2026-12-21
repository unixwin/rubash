//! Typed, read-only view over the `__RUBASH_PARSE_ERROR_*` pseudo-assignment
//! family (rubash#4209 acceptance (1), first slice: storage unchanged).
//!
//! A `CommandNode` carries its parse-time diagnostic in a set of
//! pseudo-assignments (`__RUBASH_PARSE_ERROR__`, `_NEAR__`, `_COND__`,
//! `_EOF__`, `_EOF_COMPOUND__`, `_EOF_SUBSHELL__`, `_EOF_PAREN__`,
//! `__RUBASH_PARSE_ERROR_HD_WARN_{n}__`, `__RUBASH_PARSE_SOURCE__`,
//! `__RUBASH_PARSE_SOURCE_SPAN__`, `__RUBASH_COMPOUND_SYNTAX_ERROR__`). This
//! module decodes that wire encoding into a typed [`ParseErrorView`] for the
//! readers that consume it, and performs the trap-action line rebase
//! (`shift_parse_error_assignments`) over the typed field map instead of
//! ad-hoc string surgery at the call site.
//!
//! **Storage does not change in this slice.** The legacy pseudo-assignments
//! remain the single source of truth: the view is derived on read and never
//! cached on the node, so there is no second copy to fall out of sync. The
//! rebase decodes the view, shifts its typed line fields
//! ([`ParseErrorView::shift_lines`]), and writes back only the fields that
//! moved, leaving every other byte of the assignment value untouched.
//!
//! Decoding mirrors the executor's readers exactly so a decoded view renders
//! the same diagnostic the legacy decode does: missing or non-numeric line
//! fields degrade to the reader defaults, a message-only shape carries no
//! line, and a `COND` follow-on diagnostic field is `{line}\u{1}{message}`
//! (the domain-local 0x01 separator, registered as
//! [`PARSE_ERROR_DIAG_SEP`](crate::executor::markers::PARSE_ERROR_DIAG_SEP)).
//!
//! The line rebase covers the same shapes the trap rebase always covered
//! (rubash#3327): NEAR, EOF_COMPOUND, EOF_SUBSHELL and the indexed heredoc
//! warnings. `COND` line fields are not part of the trap rebase and are left
//! untouched, matching the legacy behavior byte for byte.

use crate::executor::markers::{PARSE_ERROR_DIAG_SEP, PARSE_ERROR_FIELD_SEP};

/// Key of the plain message body: "unexpected token `X'" (possibly
/// re-worded by the renderer), "unexpected end of file", or a verbatim
/// `syntax error:`-prefixed diagnostic.
pub(crate) const KEY_PARSE_ERROR: &str = "__RUBASH_PARSE_ERROR__";
/// Key of the near-token report: payload `{token}{SEP}{line}`.
pub(crate) const KEY_PARSE_ERROR_NEAR: &str = "__RUBASH_PARSE_ERROR_NEAR__";
/// Key of the `[[ ]]` conditional syntax error: payload
/// `{shape}{SEP}{aux_a}{SEP}{aux_b}` followed by `{line}\u{1}{message}` fields.
pub(crate) const KEY_PARSE_ERROR_COND: &str = "__RUBASH_PARSE_ERROR_COND__";
/// Key of the bare end-of-file report: value `"1"`, no payload.
pub(crate) const KEY_PARSE_ERROR_EOF: &str = "__RUBASH_PARSE_ERROR_EOF__";
/// Key of the unclosed-compound EOF report: payload
/// `{name}{SEP}{open_line}{SEP}{eof_line}`.
pub(crate) const KEY_PARSE_ERROR_EOF_COMPOUND: &str = "__RUBASH_PARSE_ERROR_EOF_COMPOUND__";
/// Key of the unclosed-`(` EOF report: payload `{open_line}{SEP}{eof_line}`.
pub(crate) const KEY_PARSE_ERROR_EOF_SUBSHELL: &str = "__RUBASH_PARSE_ERROR_EOF_SUBSHELL__";
/// Key of the matched-pair EOF message: the message verbatim.
pub(crate) const KEY_PARSE_ERROR_EOF_PAREN: &str = "__RUBASH_PARSE_ERROR_EOF_PAREN__";
/// Key prefix of the indexed here-document gather warnings:
/// `__RUBASH_PARSE_ERROR_HD_WARN_{n}__`, payload
/// `{delimiter}{SEP}{gather_line}{SEP}{warn_line}`.
pub(crate) const KEY_PARSE_ERROR_HD_WARN_PREFIX: &str = "__RUBASH_PARSE_ERROR_HD_WARN_";
/// Key of the offending input line echo.
pub(crate) const KEY_PARSE_SOURCE: &str = "__RUBASH_PARSE_SOURCE__";
/// Key of the parked original token stream used by the alias-aware retry.
pub(crate) const KEY_PARSE_SOURCE_SPAN: &str = "__RUBASH_PARSE_SOURCE_SPAN__";
/// Sibling key for compound-token syntax errors (`{`/`(`/`;;` heads).
pub(crate) const KEY_COMPOUND_SYNTAX_ERROR: &str = "__RUBASH_COMPOUND_SYNTAX_ERROR__";

/// The `syntax error near unexpected token `X'' report: the offender and
/// the line it was reported at (a missing or non-numeric line degrades to
/// `None`; the reader then falls back to the node's own line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseErrorNear {
    pub token: String,
    pub line: Option<usize>,
}

/// `__RUBASH_PARSE_ERROR_EOF_COMPOUND__`: "unexpected end of file from
/// `X' command on line N" (parse.y:6890-6901).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseEofCompound {
    pub name: String,
    pub open_line: usize,
    pub eof_line: usize,
}

/// `__RUBASH_PARSE_ERROR_EOF_SUBSHELL__`: the unclosed command-position
/// `(` EOF report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseEofSubshell {
    pub open_line: usize,
    pub eof_line: usize,
}

/// `__RUBASH_PARSE_ERROR_COND__` shape tag. `Near` renders the
/// `syntax error near `X'' tail, `Eof` the compound-EOF tail naming the
/// `[[` opener, `Bare` no tail at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParseErrorCondShape {
    Near,
    Eof,
    Bare,
}

/// One follow-on `parser_error` line of a conditional error
/// (`{line}\u{1}{message}` payload field).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseErrorDiagnostic {
    pub line: usize,
    pub message: String,
}

/// The decoded `[[ ]]` conditional syntax error. `aux_a`/`aux_b` keep the
/// shape's two auxiliary payload fields (for `Near`: the near token and its
/// report line; for `Eof`: the opener line and the EOF report line — the
/// same fields the executor's COND arm reads).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseErrorConditional {
    pub shape: ParseErrorCondShape,
    pub aux_a: String,
    pub aux_b: usize,
    pub diagnostics: Vec<ParseErrorDiagnostic>,
}

/// A pending here-document gather that hit EOF while a syntax error was
/// being reported (`__RUBASH_PARSE_ERROR_HD_WARN_{n}__`; the warning itself
/// printed during the parse, make_cmd.c:626).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseHeredocWarning {
    pub delimiter: String,
    /// The `<<` gather line (the warning's "here-document at line N").
    pub gather_line: usize,
    /// The physical line the EOF-terminated gather ended on (the warning's
    /// prefix line).
    pub warn_line: usize,
}

/// Typed, read-only view of a node's parse-error marker family. Every field
/// is the decoded form of one legacy key (see the module docs for the
/// one-to-one map). `None`/default on a field means its key is absent or its
/// payload degraded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParseErrorView {
    /// `__RUBASH_PARSE_ERROR__`: the plain message body.
    pub message: Option<String>,
    /// `__RUBASH_PARSE_ERROR_NEAR__`.
    pub near: Option<ParseErrorNear>,
    /// `__RUBASH_PARSE_ERROR_EOF__` (value "1"): input ran out mid-list.
    pub bare_eof: bool,
    /// `__RUBASH_PARSE_ERROR_EOF_COMPOUND__`.
    pub eof_compound: Option<ParseEofCompound>,
    /// `__RUBASH_PARSE_ERROR_EOF_SUBSHELL__`.
    pub eof_subshell: Option<ParseEofSubshell>,
    /// `__RUBASH_PARSE_ERROR_EOF_PAREN__`: rendered verbatim.
    pub eof_paren_message: Option<String>,
    /// `__RUBASH_PARSE_ERROR_COND__`.
    pub conditional: Option<ParseErrorConditional>,
    /// `__RUBASH_COMPOUND_SYNTAX_ERROR__` (a sibling encoding the trap and
    /// transport readers group with this family).
    pub compound_syntax_error: Option<String>,
    /// `__RUBASH_PARSE_ERROR_HD_WARN_{n}__` in index order.
    pub heredoc_warnings: Vec<ParseHeredocWarning>,
    /// `__RUBASH_PARSE_SOURCE__`: the offending input line echo.
    pub source_line: Option<String>,
    /// `__RUBASH_PARSE_SOURCE_SPAN__`: the parked original token stream.
    pub source_span: Option<String>,
}

impl ParseErrorView {
    /// Decode the legacy marker assignments into the typed view. Returns
    /// `None` when the node carries no member of the family (a lone
    /// `PARSE_SOURCE` / `PARSE_SOURCE_SPAN` echo without an error key does
    /// not count — the coproc replay path tests marker and source
    /// separately).
    ///
    /// First-match semantics mirror the legacy readers: when a key repeats,
    /// the first assignment wins (a later duplicate is ignored), and a
    /// non-numeric line field degrades to the same default the reader uses
    /// (`None` for NEAR, `1` for the compound/subshell/warn line fields,
    /// `1` for a COND diagnostic line).
    pub(crate) fn decode_from_assignments(assignments: &[(String, String)]) -> Option<Self> {
        if !Self::family_present(assignments) {
            return None;
        }
        let mut view = Self::default();
        for (name, value) in assignments {
            match name.as_str() {
                // First-match semantics: once a field is recorded, a later
                // duplicate of the same key falls through to `_`.
                KEY_PARSE_ERROR if view.message.is_none() => {
                    view.message = Some(value.clone());
                }
                KEY_PARSE_ERROR_NEAR if view.near.is_none() => {
                    let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
                    view.near = Some(ParseErrorNear {
                        token: fields.next().unwrap_or_default().to_string(),
                        line: fields.next().and_then(|field| field.parse::<usize>().ok()),
                    });
                }
                KEY_PARSE_ERROR_EOF => view.bare_eof = true,
                KEY_PARSE_ERROR_EOF_COMPOUND if view.eof_compound.is_none() => {
                    let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
                    view.eof_compound = Some(ParseEofCompound {
                        name: fields.next().unwrap_or("(").to_string(),
                        open_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
                        eof_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
                    });
                }
                KEY_PARSE_ERROR_EOF_SUBSHELL if view.eof_subshell.is_none() => {
                    let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
                    view.eof_subshell = Some(ParseEofSubshell {
                        open_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
                        eof_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
                    });
                }
                KEY_PARSE_ERROR_EOF_PAREN if view.eof_paren_message.is_none() => {
                    view.eof_paren_message = Some(value.clone());
                }
                KEY_PARSE_ERROR_COND if view.conditional.is_none() => {
                    view.conditional = Some(decode_cond_spec(value));
                }
                KEY_COMPOUND_SYNTAX_ERROR if view.compound_syntax_error.is_none() => {
                    view.compound_syntax_error = Some(value.clone());
                }
                KEY_PARSE_SOURCE if view.source_line.is_none() => {
                    view.source_line = Some(value.clone());
                }
                KEY_PARSE_SOURCE_SPAN if view.source_span.is_none() => {
                    view.source_span = Some(value.clone());
                }
                _ => {}
            }
        }
        // Indexed heredoc warnings are collected from the numeric-indexed
        // keys in index order; the readers walk them from 0 and stop at the
        // first gap, which for the dense 0..n sequences the producers emit
        // is the same list.
        view.heredoc_warnings = indexed_heredoc_warnings(assignments);
        Some(view)
    }

    /// Whether `assignments` carries any member of the parse-error marker
    /// family. Mirrors `CommandNode::has_parse_error_marker`'s legacy keys
    /// plus the sibling compound-syntax-error key; a lone `PARSE_SOURCE` /
    /// `PARSE_SOURCE_SPAN` echo does not count.
    fn family_present(assignments: &[(String, String)]) -> bool {
        assignments.iter().any(|(name, _)| {
            name == KEY_PARSE_ERROR
                || name == KEY_PARSE_ERROR_NEAR
                || name == KEY_PARSE_ERROR_COND
                || name == KEY_PARSE_ERROR_EOF
                || name == KEY_PARSE_ERROR_EOF_COMPOUND
                || name == KEY_PARSE_ERROR_EOF_SUBSHELL
                || name == KEY_PARSE_ERROR_EOF_PAREN
                || hd_warn_index(name).is_some()
                || name == KEY_COMPOUND_SYNTAX_ERROR
        })
    }

    /// Whether the view carries at least one parse-error marker (the
    /// presence invariant the tests pin: a decoded view always does, and a
    /// lone source echo/span never decodes to a view at all).
    #[cfg(test)]
    pub(crate) fn is_error_node(&self) -> bool {
        self.message.is_some()
            || self.near.is_some()
            || self.bare_eof
            || self.eof_compound.is_some()
            || self.eof_subshell.is_some()
            || self.eof_paren_message.is_some()
            || self.conditional.is_some()
            || self.compound_syntax_error.is_some()
            || !self.heredoc_warnings.is_empty()
    }

    /// Shift every line field the trap rebase owns by `delta`, clamped at
    /// 1 — the typed form of the trap action rebase (rubash#3327: NEAR,
    /// EOF_COMPOUND, EOF_SUBSHELL, indexed heredoc warnings; the COND
    /// payload is not part of the trap rebase and is left alone). Returns a
    /// new view; the assignment text is not touched (call
    /// [`shift_parse_error_assignments`] for that).
    #[cfg(test)]
    pub(crate) fn shift_lines(&self, delta: i64) -> Self {
        if delta == 0 {
            return self.clone();
        }
        fn shift(line: usize, delta: i64) -> usize {
            (line as i64 + delta).max(1) as usize
        }
        let mut out = self.clone();
        if let Some(near) = &mut out.near {
            if let Some(line) = &mut near.line {
                *line = shift(*line, delta);
            }
        }
        if let Some(compound) = &mut out.eof_compound {
            compound.open_line = shift(compound.open_line, delta);
            compound.eof_line = shift(compound.eof_line, delta);
        }
        if let Some(subshell) = &mut out.eof_subshell {
            subshell.open_line = shift(subshell.open_line, delta);
            subshell.eof_line = shift(subshell.eof_line, delta);
        }
        for warning in &mut out.heredoc_warnings {
            warning.gather_line = shift(warning.gather_line, delta);
            warning.warn_line = shift(warning.warn_line, delta);
        }
        out
    }
}

/// Recognise an indexed `__RUBASH_PARSE_ERROR_HD_WARN_{n}__` key and return
/// `n` (decimal digits only, trailing `__` required).
fn hd_warn_index(name: &str) -> Option<usize> {
    let rest = name.strip_prefix(KEY_PARSE_ERROR_HD_WARN_PREFIX)?;
    let digits = rest.strip_suffix("__")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Collect the numeric-indexed `__RUBASH_PARSE_ERROR_HD_WARN_{n}__` payloads
/// in legacy index order (`0, 1, ...`), taking the first matching assignment
/// for each canonical key and stopping at the first missing index.
fn indexed_heredoc_warnings(assignments: &[(String, String)]) -> Vec<ParseHeredocWarning> {
    let mut warnings = Vec::new();
    let mut index = 0usize;
    loop {
        let key = format!("{KEY_PARSE_ERROR_HD_WARN_PREFIX}{index}__");
        let Some((_, value)) = assignments.iter().find(|(name, _)| name == &key) else {
            break;
        };
        let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
        warnings.push(ParseHeredocWarning {
            delimiter: fields.next().unwrap_or_default().to_string(),
            gather_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
            warn_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
        });
        index += 1;
    }
    warnings
}

/// Decode the `__RUBASH_PARSE_ERROR_COND__` payload. Total: field fallbacks
/// mirror the executor COND arm (shape "near", aux_a empty, aux_b 1,
/// diagnostic line 1).
fn decode_cond_spec(spec: &str) -> ParseErrorConditional {
    let mut fields = spec.split(PARSE_ERROR_FIELD_SEP);
    let shape = match fields.next().unwrap_or("near") {
        "eof" => ParseErrorCondShape::Eof,
        "bare" => ParseErrorCondShape::Bare,
        _ => ParseErrorCondShape::Near,
    };
    let aux_a = fields.next().unwrap_or_default().to_string();
    let aux_b = fields
        .next()
        .and_then(|field| field.parse::<usize>().ok())
        .unwrap_or(1);
    let diagnostics = fields
        .map(|field| match field.split_once(PARSE_ERROR_DIAG_SEP) {
            Some((line, message)) => ParseErrorDiagnostic {
                line: line.parse::<usize>().unwrap_or(1),
                message: message.to_string(),
            },
            None => ParseErrorDiagnostic {
                line: 1,
                message: field.to_string(),
            },
        })
        .collect();
    ParseErrorConditional {
        shape,
        aux_a,
        aux_b,
        diagnostics,
    }
}

/// Rebase the parse-error line fields carried in a node's assignment values
/// by `delta` (the trap action line shift, rubash#1166/#3327).
///
/// This is the typed-rebase entry point: it decodes the view, shifts the
/// typed line fields, and writes back only the fields that moved. The
/// byte-preserving contract (a rebase stays byte-identical to the legacy
/// per-field rebase):
/// * a field whose shifted value equals its parsed old value is left in
///   place with its original spelling (a non-canonical `04` stays `04` when
///   the shift is clamped back to the same number);
/// * a moved field is rewritten as its decimal number;
/// * a field that is absent or not a number is never created or
///   "repaired" — a diagnostic value is never corrupted by a rebase;
/// * how many fields a value has never changes;
/// * `__RUBASH_PARSE_ERROR_COND__` line fields are not part of the trap
///   rebase and are left untouched.
pub(crate) fn shift_parse_error_assignments(assignments: &mut [(String, String)], delta: i64) {
    if delta == 0 {
        return;
    }
    if ParseErrorView::decode_from_assignments(assignments).is_none() {
        return;
    }
    for (name, value) in assignments.iter_mut() {
        if name == KEY_PARSE_ERROR_EOF_COMPOUND {
            shift_field(value, 1, delta);
            shift_field(value, 2, delta);
        } else if name == KEY_PARSE_ERROR_EOF_SUBSHELL {
            shift_field(value, 0, delta);
            shift_field(value, 1, delta);
        } else if name == KEY_PARSE_ERROR_NEAR {
            shift_field(value, 1, delta);
        } else if name.starts_with(KEY_PARSE_ERROR_HD_WARN_PREFIX) && name.ends_with("__") {
            shift_field(value, 1, delta);
            shift_field(value, 2, delta);
        }
    }
}

/// Shift one SEP-separated line field of a parse-error value by `delta`
/// (clamped at 1). Silently leaves the value alone when the field is
/// absent or not a number.
fn shift_field(value: &mut String, index: usize, delta: i64) {
    let parts: Vec<&str> = value.split(PARSE_ERROR_FIELD_SEP).collect();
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
            out.push(PARSE_ERROR_FIELD_SEP);
        }
        if i == index {
            out.push_str(&shifted.to_string());
        } else {
            out.push_str(part);
        }
    }
    *value = out;
}

#[cfg(test)]
mod tests;
