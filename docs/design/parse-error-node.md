# Typed parse-error payload on `CommandNode` (rubash#4209, milestone 1)

## Problem

GNU's reader never builds a COMMAND for input it cannot parse: yyparse
fails, `yyerror` runs `report_syntax_error` (parse.y:6833) and the reader
jumps back to top level. Rubash parses a whole reader unit up front, so it
*parks* each failure on a node of the AST and reports it in program order
(`script_driver::apply_parse_error_unit_voiding` drops the unit's other
commands first, which is GNU's net effect).

Until this milestone the parked failure rode the node's real
`assignments` vector as string-keyed pseudo-assignments
(`__RUBASH_PARSE_ERROR__`, `…_NEAR__`, `…_COND__`, `…_EOF__`,
`…_EOF_COMPOUND__`, `…_EOF_SUBSHELL__`, `…_EOF_PAREN__`,
`…_HD_WARN_<n>__`, `__RUBASH_PARSE_SOURCE__`, `…_SOURCE_SPAN__`,
`__RUBASH_COMPOUND_SYNTAX_ERROR__`), their fields joined by
`PARSE_ERROR_FIELD_SEP` (U+001E) and `\x01`, re-split by ~15 consumers.
Every predicate that asked "does this node have assignments?" silently
also asked "does it have a parse error?", and several consumers had
drifted (a misspelled key in the pretty-printer, a mis-paired split in the
exported-function import diagnostics).

## Design

`src/parser/parse_error.rs` defines `ParseError`, stored as
`CommandNode::parse_error: Option<Box<ParseError>>` (8 bytes on the
size-budgeted node; `None` on every well-formed command). One facet per
retired key, same meaning:

| Facet | Retired key |
| --- | --- |
| `message: Option<String>` | `PARSE_ERROR__` |
| `near: Option<NearToken { token, line }>` | `PARSE_ERROR_NEAR__` |
| `cond: Option<CondDiagnostic { tail: CondTail, messages }>` | `PARSE_ERROR_COND__` (`near`/`eof`/`bare` shapes → `CondTail::{Near, Eof, Bare}`) |
| `eof: bool` | `PARSE_ERROR_EOF__` |
| `unclosed_compound: Option<UnclosedCompound { name, open_line, eof_line }>` | `PARSE_ERROR_EOF_COMPOUND__` |
| `unclosed_subshell: Option<UnclosedSubshell { open_line, eof_line }>` | `PARSE_ERROR_EOF_SUBSHELL__` |
| `unclosed_compound_assignment: Option<String>` | `PARSE_ERROR_EOF_PAREN__` |
| `heredoc_warnings: Vec<HeredocEofWarning>` | `PARSE_ERROR_HD_WARN_<n>__` |
| `compound_assignment_syntax: Option<String>` | `COMPOUND_SYNTAX_ERROR__` |
| `offending_line: Option<String>` | `PARSE_SOURCE__` |
| `source_span: Option<String>` | `PARSE_SOURCE_SPAN__` |

The facets stay separate (rather than one `kind` enum) because producers
legitimately park several at once (`message` + `unclosed_compound` +
`heredoc_warnings`; a near token + its offending line) and the executor's
dispatch order in `command_parse_diagnostics` is the precedence. A
single-valued facet keeps its first recording (`record_first`): the string
carrier appended duplicates but every reader took the first entry.

Consumer predicates keep their exact facet sets, now named:

* `ParseError::has_error` — the old `starts_with("…PARSE_ERROR")` set
  (subtree walkers, unit voiding, function-body rejection, propagation).
* `ParseError::has_primary_diagnostic` / `CommandNode::has_parse_error_marker`
  — message / near / cond / eof / compound-EOF (rubash#2750 attribution,
  comsub body screens).
* `ParseError::has_eof_shortfall` — the four end-of-input facets
  (interactive gathering, rubash#3641 trap prefix screening).

## Invariants the old encoding provided implicitly

* A node carrying a parse error is never an *empty* command
  (`parser::support::command_is_empty`, `command_text::command_has_no_effect`)
  — flushing it as empty would drop the diagnostic.
* Exhaustive fast-path admission whitelists (if-condition `:`/`true`,
  arith-for `:` body, bare `(( ))`, background direct spawn and paren
  absorption, pipeline streaming stages and trivial-group unwrapping, the
  `$(< file)` quick-read) refuse a node with a parked error, exactly as
  they refused one with assignments. They are whitelists: a refusal only
  costs speed.
* The `time` prefix fold never folds a node with a parked error (the fold
  would move the error below the body walkers' reach).
* The read-time comsub screen still walks the parked texts: a token error
  discards the commands on its line, so the offending line is the only
  record of words GNU's reader had already lexed (parse.y:4451
  parse_comsub runs during that lexing).

## Retired protocol

`PARSE_ERROR_FIELD_SEP` and its `MARKERS` row, the env-census FAMILY/EXACT
entries for the parse keys, the fork-transport filter prefixes for them,
and four marker-lint `\u{1}` allowlist entries are gone. A user-typed word
or variable spelled like a retired key is now plain user data everywhere
(the literal-word check in `builtins/source/if_alias.rs` and the
`__RUBASH_*` strip in `lone_word_function_head_candidate` are removed).

## Intentional, unverified deltas

These are typo/mis-pairing fixes the typed port made visible; none is
GNU-oracle verified in this milestone:

* `--pretty-print` treats the compound-assignment syntax facet as a parse
  error (the string check compared against a misspelled key and printed
  the marker assignments to stdout).
* Exported-function import diagnostics (`function_env.rs`) read a `[[ ]]`
  error's `(line, message)` pairs as recorded; the string reader paired
  the fields wrongly and could print a raw `\x01`.
* The debugger's implicit-evaluation whitelist rejects an unparseable
  fragment whose error is not a message facet as `NotOneExpansion`
  instead of the accidental `AssignmentForm`.

## Next milestones (not in this change)

1. Split `CommandNode`'s ~16 mutually exclusive compound payload slots
   (`for_command`, `if_command`, …, `coproc_command`, `pipeline_command`,
   `and_or_list`, …) into one tagged `CommandKind` enum; ~1,500 use
   sites, best staged behind a borrowed `kind()` view first.
2. Converge the five hand-written child-list walkers (`command_child_lists`,
   `subtree_parse_error_node`, `command_tree_walk_nested`,
   `first_parse_error_node`, `read_time_body_error_in_command`) — they
   differ in coverage today, so this needs a per-walker audit.
3. VariableStore / VarTable convergence (the issue's third axis).
