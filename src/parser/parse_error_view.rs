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
mod tests {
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
        let cond_nosep =
            node_with(&[(KEY_PARSE_ERROR_COND, &format!("near{sep}a{sep}2{sep}plain"))]);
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
}
