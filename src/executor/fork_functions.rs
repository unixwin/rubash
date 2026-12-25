//! How the function table reaches a respawned fork-shaped child.
//!
//! Two forms existed: definitions printed ahead of the `-c` source (`&` and
//! `>(...)`), and `BASH_FUNC_<name>%%` entries imported at startup (`<(...)`
//! and coproc). The child parsed every one of them before running anything.
//! A definition whose transfer is plain now travels in one block and is
//! parsed when first used (FunctionAst::deferred); the others still travel
//! the old way. Either way the child ends up with the same function table,
//! and the `-c` source keeps its line layout: a definition that moved into
//! the block leaves its newlines behind.

use super::function_body::{function_export_value, FunctionAst};
use super::*;
use crate::executor::compound_exec::format_line_spans;
use crate::executor::function_env::{exported_function_env_name, is_exportable_function_name};
use crate::shell::state::FunctionTable;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;

/// Transport key of the block. A `__RUBASH_FORK_*` key: a shell that is not
/// a validated respawn strips it, and the child consumes it at birth.
pub(in crate::executor) const FORK_FN_BLOCK_TRANSPORT: &str = "__RUBASH_FORK_FN_BLOCK";

const DEFINITION: char = 'd';
const DEFINITION_HEREDOC: char = 'h';
const EXPORTED: char = 'i';

/// The `name() { ...; }` definitions of the block, which the `-c` source
/// would have run at its head: their definition sites are recorded when that
/// source starts, and the source string gets their text back.
#[derive(Debug, Clone, Default)]
pub(crate) struct PendingForkDefinitions(Option<Rc<ReceivedBlock>>);

/// The block as received, and where each entry lies in it.
#[derive(Debug)]
pub(crate) struct ReceivedBlock {
    block: String,
    entries: Vec<EntryRange>,
}

/// A definition taken out of the `-c` source.
#[derive(Debug)]
struct PendingDefinitionSite<S = String> {
    name: S,
    newlines_before: usize,
    /// Where in the `-c` source it was taken out, and what it read.
    at: usize,
    text: S,
}

#[derive(Debug)]
struct EntryRange {
    kind: char,
    name: Range<usize>,
    text: Range<usize>,
    spans: Range<usize>,
    newlines_before: usize,
    at: usize,
}

impl ReceivedBlock {
    fn new(block: String) -> Self {
        let base = block.as_ptr() as usize;
        let range = |part: &str| {
            let start = part.as_ptr() as usize - base;
            start..start + part.len()
        };
        let entries = decode_block(&block)
            .iter()
            .map(|entry| EntryRange {
                kind: entry.kind,
                name: range(entry.name),
                text: range(entry.text),
                spans: range(entry.spans),
                newlines_before: entry.newlines_before,
                at: entry.at,
            })
            .collect();
        Self { block, entries }
    }

    fn part(&self, range: &Range<usize>) -> &str {
        &self.block[range.clone()]
    }

    fn body(&self, index: usize) -> FunctionBody {
        let entry = &self.entries[index];
        let (name, text) = (self.part(&entry.name), self.part(&entry.text));
        let spans = self.part(&entry.spans).to_string();
        let body = if entry.kind == EXPORTED {
            let body = FunctionAst::deferred(name.to_string(), format!("{name} {text}"), spans);
            body.seed_export_text(text.to_string());
            body
        } else {
            let body = FunctionAst::deferred(name.to_string(), text.to_string(), spans);
            body.seed_prelude_text(format!("{text}; "), entry.kind == DEFINITION_HEREDOC);
            body
        };
        Rc::new(body)
    }

    /// The function table and definition shapes: the block's definitions
    /// over those already imported.
    pub(in crate::executor) fn tables(
        self: &Rc<Self>,
        imported: HashMap<String, FunctionBody>,
        imported_def_infos: HashMap<String, FunctionDefInfo>,
    ) -> (FunctionTable<FunctionBody>, FunctionTable<FunctionDefInfo>) {
        let bodies = self.clone();
        (
            FunctionTable::lazy(self.names(), move |index| bodies.body(index), imported),
            FunctionTable::lazy(
                self.names(),
                |_| FunctionDefInfo {
                    body_kind: Some(crate::parser::FunctionBodyKind::BraceGroup),
                    def_redirects: Vec::new(),
                },
                imported_def_infos,
            ),
        )
    }

    /// The definitions taken out of the `-c` source, in source order.
    fn sites(&self) -> Vec<PendingDefinitionSite<&str>> {
        self.entries
            .iter()
            .filter(|entry| entry.kind != EXPORTED)
            .map(|entry| PendingDefinitionSite {
                name: self.part(&entry.name),
                newlines_before: entry.newlines_before,
                at: entry.at,
                text: self.part(&entry.text),
            })
            .collect()
    }

    fn names(&self) -> impl ExactSizeIterator<Item = String> + '_ {
        self.entries
            .iter()
            .map(|entry| self.part(&entry.name).to_string())
    }
}

/// Everything the two forms of the function table are built from, given that
/// the block is allowed: the tables (by stamp), the parse gate the printed
/// text was made under, and the definitions the environment already carries.
#[derive(Debug, PartialEq)]
struct ForkKey {
    functions: u64,
    def_infos: u64,
    extglob: bool,
    env_carried: Vec<String>,
}

type ForkCache<T> = RefCell<Option<(ForkKey, Rc<T>)>>;

thread_local! {
    static PRELUDE_CACHE: ForkCache<ForkPrelude> = const { RefCell::new(None) };
    static EXPORTS_CACHE: ForkCache<ForkExports> = const { RefCell::new(None) };
}

/// The value built for `key`, building it when the last one was for another.
fn fork_cached<T: PartialEq + std::fmt::Debug>(
    cache: &'static std::thread::LocalKey<ForkCache<T>>,
    key: ForkKey,
    build: impl Fn() -> T,
) -> Rc<T> {
    let held = cache.with_borrow(|slot| {
        slot.as_ref()
            .filter(|(held, _)| *held == key)
            .map(|(_, value)| value.clone())
    });
    if let Some(value) = held {
        debug_assert_eq!(*value, build(), "stale function transport");
        return value;
    }
    let value = Rc::new(build());
    cache.with_borrow_mut(|slot| *slot = Some((key, value.clone())));
    value
}

/// The textual part of the prelude plus the block.
#[derive(Debug, PartialEq)]
pub(in crate::executor) struct ForkPrelude {
    pub source: String,
    pub block: String,
    /// Names of the definitions still spelled out in `source`.
    pub textual: Vec<String>,
}

/// The block plus the definitions that stay `BASH_FUNC_` entries.
#[derive(Debug, PartialEq)]
pub(in crate::executor) struct ForkExports {
    pub block: String,
    pub entries: Vec<(String, String)>,
    pub textual: Vec<String>,
}

/// Names whose definition cannot fail or be refused when the child defines
/// it, so the child need not look at it until it is used.
fn is_plain_function_name(name: &str) -> bool {
    !name.is_empty()
        && is_exportable_function_name(name)
        && name
            .chars()
            .all(|ch| ch.is_alphanumeric() || "_-:.+@,%^?".contains(ch))
        && !crate::executor::support_names::is_reserved_word(name)
}

fn push_entry(
    out: &mut String,
    kind: char,
    name: &str,
    text: &str,
    spans: &str,
    newlines_before: usize,
    at: usize,
) {
    let _ = write!(
        out,
        "{kind}{},{},{},{newlines_before},{at}:",
        name.len(),
        text.len(),
        spans.len()
    );
    out.push_str(name);
    out.push_str(text);
    out.push_str(spans);
}

struct BlockEntry<'a> {
    kind: char,
    name: &'a str,
    text: &'a str,
    spans: &'a str,
    newlines_before: usize,
    at: usize,
}

fn decode_block(mut block: &str) -> Vec<BlockEntry<'_>> {
    fn entry(block: &str) -> Option<(BlockEntry<'_>, &str)> {
        let mut chars = block.chars();
        let kind = chars.next()?;
        let (header, rest) = chars.as_str().split_once(':')?;
        let mut lengths = header.split(',').map(|field| field.parse::<usize>().ok());
        let name_len = lengths.next()??;
        let text_len = lengths.next()??;
        let spans_len = lengths.next()??;
        let newlines_before = lengths.next()??;
        let at = lengths.next()??;
        let name = rest.get(..name_len)?;
        let rest = rest.get(name_len..)?;
        let text = rest.get(..text_len)?;
        let rest = rest.get(text_len..)?;
        let spans = rest.get(..spans_len)?;
        let rest = rest.get(spans_len..)?;
        Some((
            BlockEntry {
                kind,
                name,
                text,
                spans,
                newlines_before,
                at,
            },
            rest,
        ))
    }
    let mut entries = Vec::new();
    while let Some((decoded, rest)) = entry(block) {
        entries.push(decoded);
        block = rest;
    }
    entries
}

fn body_spans(body: &FunctionAst) -> &str {
    body.line_spans(|ast| {
        let mut spans = Vec::new();
        crate::parser::collect_command_line_spans(&ast.commands, &mut spans);
        format_line_spans(&spans)
    })
}

impl Executor {
    /// Settings under which the child's definition step has effects of its
    /// own (refusals in posix mode, echo under `set -v`, a `BASH_ENV` file
    /// that runs before the definitions): keep every definition textual.
    fn fork_block_allowed(&self) -> bool {
        !self.posix_mode_enabled()
            && !self.shell_state.env_vars.shell_option_enabled("verbose")
            && !self.shell_state.env_vars.contains_key("BASH_ENV")
    }

    /// Whether the definition of `name` may travel in the block, given
    /// fork_block_allowed.
    fn function_travels_in_block(&self, name: &str) -> bool {
        is_plain_function_name(name)
            && self
                .shell_state
                .function_def_infos
                .get(name)
                .is_none_or(|info| info.def_redirects.is_empty())
    }

    fn fork_key(&self) -> ForkKey {
        let mut env_carried: Vec<String> =
            self.env_carried_function_exports().into_iter().collect();
        env_carried.sort_unstable();
        ForkKey {
            functions: self.shell_state.functions.stamp(),
            def_infos: self.shell_state.function_def_infos.stamp(),
            extglob: crate::lexer::parse_extended_glob(),
            env_carried,
        }
    }

    /// The definitions background_function_prelude spells out, split into
    /// the text the child still has to read and the block. Built once per
    /// state of the table.
    pub(in crate::executor) fn fork_prelude(&self) -> Rc<ForkPrelude> {
        if !self.fork_block_allowed() {
            return Rc::new(self.build_fork_prelude(false));
        }
        fork_cached(&PRELUDE_CACHE, self.fork_key(), || {
            self.build_fork_prelude(true)
        })
    }

    fn build_fork_prelude(&self, allowed: bool) -> ForkPrelude {
        let mut prelude = ForkPrelude {
            source: String::new(),
            block: String::new(),
            textual: Vec::new(),
        };
        let mut newlines = 0usize;
        for (name, body) in self.background_prelude_function_entries() {
            let (chunk, heredoc) = self.function_prelude_chunk(name, body);
            let lines = chunk.matches('\n').count();
            let definition = chunk.strip_suffix("; ");
            match definition {
                Some(definition)
                    if allowed
                        && self.function_travels_in_block(name)
                        && body.prelude_reparses(name, definition) =>
                {
                    push_entry(
                        &mut prelude.block,
                        if heredoc {
                            DEFINITION_HEREDOC
                        } else {
                            DEFINITION
                        },
                        name,
                        definition,
                        body_spans(body),
                        newlines,
                        prelude.source.len(),
                    );
                    prelude.source.extend(std::iter::repeat_n('\n', lines));
                }
                _ => {
                    prelude.source.push_str(&chunk);
                    prelude.textual.push(name.clone());
                }
            }
            newlines += lines;
        }
        prelude
    }

    /// The function table for the spawns that hand it over as exported
    /// definitions: the block, and the `BASH_FUNC_` entries for the rest.
    /// Built once per state of the table.
    pub(in crate::executor) fn fork_exported_functions(&self) -> Rc<ForkExports> {
        if !self.fork_block_allowed() {
            return Rc::new(self.build_fork_exports(false));
        }
        fork_cached(&EXPORTS_CACHE, self.fork_key(), || {
            self.build_fork_exports(true)
        })
    }

    fn build_fork_exports(&self, allowed: bool) -> ForkExports {
        let mut block = String::new();
        let mut entries = Vec::new();
        let mut textual = Vec::new();
        let spanned: std::collections::HashSet<&str> = self
            .background_prelude_function_entries()
            .into_iter()
            .map(|(name, _)| name.as_str())
            .collect();
        for (name, body) in self.shell_state.functions.iter() {
            if !is_exportable_function_name(name) {
                continue;
            }
            let def_redirects = self
                .shell_state
                .function_def_infos
                .get(name)
                .map(|info| info.def_redirects.as_slice())
                .unwrap_or(&[]);
            let value = function_export_value(body, def_redirects);
            if allowed
                && self.function_travels_in_block(name)
                && value.starts_with("() {")
                && body.export_reparses(name, &value)
            {
                // A definition whose environment carrier already holds it
                // keeps no line spans, exactly as its stamp did.
                let spans = if spanned.contains(name.as_str()) {
                    body_spans(body)
                } else {
                    ""
                };
                push_entry(&mut block, EXPORTED, name, &value, spans, 0, 0);
            } else {
                entries.push((exported_function_env_name(name), value));
                textual.push(name.clone());
            }
        }
        ForkExports {
            block,
            entries,
            textual,
        }
    }

    /// Child side: take in the block. Returns it for `received_tables`, and
    /// the `BASH_FUNC_` carriers its exported definitions replace.
    pub(in crate::executor) fn receive_fork_function_block(
        block: String,
        env_vars: &mut crate::shell::var_table::VarTable,
        pending: &mut PendingForkDefinitions,
    ) -> (Rc<ReceivedBlock>, Vec<(String, String)>) {
        let received = Rc::new(ReceivedBlock::new(block));
        let mut carriers = Vec::new();
        let mut exported = Vec::new();
        let mut defined = std::collections::HashSet::new();
        for entry in &received.entries {
            let name = received.part(&entry.name);
            if entry.kind == EXPORTED {
                carriers.push((
                    exported_function_env_name(name),
                    received.part(&entry.text).to_string(),
                ));
                exported.push(name);
            } else {
                defined.insert(name);
            }
        }
        // One rewrite of each name list: a mark per definition re-scans the
        // list every time.
        if !exported.is_empty() {
            add_listed_names(env_vars, EXPORTED_FUNCTIONS, &exported);
        }
        // A definition the child reads from `-c` is alias-expanded reader
        // input (define_function unmarks it).
        if !defined.is_empty() {
            remove_listed_names(env_vars, UNSTREAMED_FUNCTION_BODIES, &defined);
            pending.0 = Some(received.clone());
        }
        (received, carriers)
    }

    /// What running the block's `name() {` definitions at the head of the
    /// `-c` source would have left behind: their definition sites, their
    /// text in BASH_EXECUTION_STRING, and status 0.
    pub(crate) fn place_fork_function_definitions(&mut self, line_offset: usize) {
        let Some(received) = self.pending_fork_definitions.0.take() else {
            return;
        };
        let source = self.definition_source();
        let pending = received.sites();
        if let Some(stripped) = self.shell_state.env_vars.get("BASH_EXECUTION_STRING") {
            let whole = restore_definitions(stripped, &pending);
            self.shell_state
                .env_vars
                .insert("BASH_EXECUTION_STRING".to_string(), whole);
        }
        let lines: Vec<usize> = pending
            .iter()
            .map(|site| line_offset + 1 + site.newlines_before)
            .collect();
        let location = move |line: usize| FunctionDefinitionLocation {
            line,
            source: source.clone(),
            body_open_line: Some(line),
        };
        let names = pending.iter().map(|site| site.name.to_string());
        if self.shell_state.function_definition_locations.is_empty() {
            self.shell_state.function_definition_locations = FunctionTable::lazy(
                names,
                move |position| location(lines[position]),
                HashMap::new(),
            );
        } else {
            for (name, line) in names.zip(lines) {
                self.shell_state
                    .function_definition_locations
                    .insert(name, location(line));
            }
        }
        self.exit_code = 0;
    }
}

/// The source with each taken-out definition back in place of the newlines
/// left for it.
fn restore_definitions<S: AsRef<str>>(
    stripped: &str,
    pending: &[PendingDefinitionSite<S>],
) -> String {
    let extra: usize = pending
        .iter()
        .map(|site| site.text.as_ref().len() + 2)
        .sum();
    let mut whole = String::with_capacity(stripped.len() + extra);
    let mut copied = 0;
    for site in pending {
        let Some(before) = stripped.get(copied..site.at) else {
            return stripped.to_string();
        };
        let text = site.text.as_ref();
        whole.push_str(before);
        whole.push_str(text);
        whole.push_str("; ");
        copied = site.at + text.matches('\n').count();
    }
    whole.push_str(stripped.get(copied..).unwrap_or_default());
    whole
}

fn add_listed_names(env_vars: &mut crate::shell::var_table::VarTable, key: &str, names: &[&str]) {
    let present: std::collections::HashSet<String> =
        marked_env_names(env_vars, key).into_iter().collect();
    let mut list = marked_env_names(env_vars, key);
    let mut fresh: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| !present.contains(*name))
        .collect();
    if fresh.is_empty() {
        return;
    }
    fresh.sort_unstable();
    list.extend(fresh.into_iter().map(str::to_string));
    env_vars.insert(
        key.to_string(),
        list.join(crate::executor::markers::DATA_DOLLAR_STR),
    );
}

fn remove_listed_names(
    env_vars: &mut crate::shell::var_table::VarTable,
    key: &str,
    names: &std::collections::HashSet<&str>,
) {
    let list = marked_env_names(env_vars, key);
    let kept: Vec<&str> = list
        .iter()
        .map(String::as_str)
        .filter(|name| !names.contains(name))
        .collect();
    if kept.len() == list.len() {
        return;
    }
    env_vars.insert(
        key.to_string(),
        kept.join(crate::executor::markers::DATA_DOLLAR_STR),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_entries_round_trip() {
        let mut block = String::new();
        push_entry(
            &mut block,
            DEFINITION,
            "a:b",
            "a:b() { :; }",
            "1.1.1.1",
            0,
            0,
        );
        push_entry(&mut block, EXPORTED, "g", "() {  echo 'é,:'\n}", "", 7, 3);
        let entries = decode_block(&block);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[0].kind, entries[0].name, entries[0].text),
            (DEFINITION, "a:b", "a:b() { :; }")
        );
        assert_eq!(entries[0].spans, "1.1.1.1");
        assert_eq!(entries[1].text, "() {  echo 'é,:'\n}");
        assert_eq!((entries[1].newlines_before, entries[1].at), (7, 3));
    }

    #[test]
    fn taken_out_definitions_are_restored_in_place() {
        let site = |at, text: &str| PendingDefinitionSite {
            name: String::new(),
            newlines_before: 0,
            at,
            text: text.to_string(),
        };
        assert_eq!(
            restore_definitions("\nx; :", &[site(0, "a() { b\nc; }"), site(1, "d() { :; }")]),
            "a() { b\nc; }; d() { :; }; x; :"
        );
    }

    #[test]
    fn deferred_definition_parses_like_the_text_it_came_from() {
        let text = "f() { local x=$1; [[ -n $x ]] && echo \"$x\"; }";
        let body = FunctionAst::deferred("f".to_string(), text.to_string(), String::new());
        let eager = crate::parser::parse(&crate::lexer::tokenize(text));
        let function = eager.commands[0].function_command.as_ref().unwrap();
        assert_eq!(
            format!("{:?}", body.commands),
            format!("{:?}", function.body)
        );
    }
}
