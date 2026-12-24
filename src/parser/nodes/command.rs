use super::*;

/// Lazily cached rendered source text for `CommandNode` (used by
/// `Executor::set_current_command` for `$BASH_COMMAND`). Resets on `Clone`
/// so a cloned and mutated node never serves stale text.
// clippy::box_collection: the indirection keeps CommandNode inside its
// size budget (parser::nodes::node_size_budget_tests::command_node_size_budget).
#[derive(Default)]
pub(crate) struct CachedCommandText(std::sync::OnceLock<Box<NodeRunCache>>);

/// What repeated runs of one node reuse (behind the one pointer above).
#[derive(Default)]
struct NodeRunCache {
    text: std::sync::OnceLock<String>,
    ran_before: std::sync::atomic::AtomicBool,
    plan: std::sync::OnceLock<Option<Box<SimpleCommandPlan>>>,
}

/// What `Executor::simple_command_plan` proved about a simple command.
pub(crate) struct SimpleCommandPlan {
    /// The command word names a builtin the short dispatch may run.
    pub(crate) builtin: bool,
    /// The expansion, when it is the same in every shell state. Boxed so a
    /// plan without one stays two words.
    pub(crate) expanded: Option<Box<CommandNode>>,
    /// The node's redirect list, when the short path can realize it;
    /// `expanded` then carries no redirect.
    pub(crate) files: Option<PlannedFiles>,
}

/// `>f`, `>>f`, `>|f` or `2>f` with a literal target, optionally followed
/// by `2>&1` when the file is on fd 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlannedFiles {
    pub(crate) fd: u32,
    pub(crate) dup_stderr: bool,
}

impl CachedCommandText {
    fn cache(&self) -> &NodeRunCache {
        self.0.get_or_init(Box::default)
    }

    pub(crate) fn get_or_init(&self, init: impl FnOnce() -> String) -> &str {
        self.cache().text.get_or_init(init).as_str()
    }

    pub(crate) fn plan(&self) -> Option<&SimpleCommandPlan> {
        self.0.get()?.plan.get()?.as_deref()
    }

    /// True once, on the second run: straight-line code never pays for the
    /// plan or the retained expansion.
    pub(crate) fn wants_plan(&self) -> bool {
        let cache = self.cache();
        cache.plan.get().is_none()
            && cache
                .ran_before
                .swap(true, std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn set_plan(&self, plan: Option<SimpleCommandPlan>) {
        let _ = self.cache().plan.set(plan.map(Box::new));
    }
}

impl Clone for CachedCommandText {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for CachedCommandText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CachedCommandText")
            .field(&self.0.get().is_some_and(|cache| cache.text.get().is_some()))
            .finish()
    }
}

/// Lazily cached static parse-diagnostics clean bit for `CommandNode`.
/// Resets to `false` on `Clone` so mutated clones always re-validate.
#[derive(Default)]
pub(crate) struct StaticDiagCache(std::sync::atomic::AtomicBool);

impl StaticDiagCache {
    pub(crate) fn is_clean(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn mark_clean(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Clone for StaticDiagCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for StaticDiagCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("StaticDiagCache")
            .field(&self.is_clean())
            .finish()
    }
}

/// Represents a parsed command
#[derive(Debug, Clone)]
pub struct CommandNode {
    /// The command words (first is the command name)
    pub words: Vec<String>,
    /// rubash#4190: the PHYSICAL start line of each word token,
    /// index-aligned with `words` when populated by the parser's word
    /// intake (`push_command_word` stamps `Token::position`, the start
    /// counterpart of the #3028 end-line stamp). A word's text cannot
    /// recover this: backslash-newline continuations BETWEEN words are
    /// elided by the lexer and live in no word's text, so a comsub in a
    /// later word of a continued command has no text-derived line. The
    /// executor's comsub site frame consumes it (the heredoc warning's
    /// per-occurrence header line); consumers must treat a length
    /// mismatch with `words` (synthetic or re-assembled nodes) as
    /// "unstamped" and fall back, never index blindly.
    pub word_start_lines: Vec<usize>,
    pub word_metadata: Vec<WordMetadata>,
    /// Lexer kind for each command word, used for quote-sensitive expansion
    /// decisions while the parser still stores words as strings.
    pub word_kinds: Vec<TokenKind>,
    /// rubash#1520: parse-time-frozen #1218 verdict for a `time` head —
    /// true when the first word was recorded as a plain word (quoted, or
    /// reclassified by the lexer under a POSIX pass because a dash word
    /// followed, GNU parse.y:3286 `time_command_acceptable`), i.e. the
    /// command is an ordinary external command named `time`. Stamped by
    /// the parser when the head word is recorded; carried on the node
    /// itself because execution-time word expansion rebuilds `words` and
    /// clears `word_kinds`. Never re-derived from the live mode: a `set`
    /// earlier in the same reader unit may have flipped it after parsing.
    pub time_head_plain_word: bool,
    /// Variable assignments
    pub assignments: Vec<(String, String)>,
    /// Raw (source-text) RHS of each assignment, index-aligned with
    /// `assignments` when populated by the parser. GNU parse.y keeps each
    /// assignment token's full word text (quotes ride in word->word until
    /// expansion), and print_cmd.c print_simple_command prints that text
    /// verbatim — `declare -f` shows `X=""`, not a re-quoted `X=''`
    /// (rubash#202). Entries may be empty (synthetic / error-marker
    /// assignments), in which case printers fall back to value rendering.
    pub assignment_raws: Vec<String>,
    /// Structured compound array assignment words parsed from `name=(...)`.
    pub compound_assignments: Vec<CompoundAssignment>,
    /// Structured array element assignment words parsed from `name[index]=value`.
    pub array_element_assignments: Vec<ArrayElementAssignment>,
    /// Structured process substitutions parsed from `<(...)` and `>(...)`.
    pub process_substitutions: Vec<ProcessSubstitution>,
    // The per-node command / arithmetic / parameter / brace / tilde
    // expansion record vectors and the word-quote record vector that used
    // to live here were removed (perf F4): the wt44/parse4 pruning had
    // already stopped every scan that fed them, so all six were empty on
    // every node ever built — 144 bytes of dead weight on the hottest
    // struct in the crate. The executor re-derives those analyses from
    // the word text at their consumption points, exactly as before.
    /// Structured extglob patterns parsed from `@(a|b)`, `!(x)`, etc.
    pub extglob_patterns: Vec<ExtglobPattern>,
    /// Structured pathname expansion patterns parsed from glob words.
    pub pathname_patterns: Vec<PathnamePattern>,
    /// Redirections in parse order.
    pub redirects: Vec<Redirect>,
    /// Input redirect (boxed: a Redirect is ~104 bytes; the five mirror
    /// slots are None on the overwhelming majority of commands, and every
    /// Vec<CommandNode> in the system paid their inline size).
    pub redirect_in: Option<Box<Redirect>>,
    /// Output redirect
    pub redirect_out: Option<Box<Redirect>>,
    /// Append redirect
    pub append: Option<Box<Redirect>>,
    /// Stderr redirect
    pub redirect_err: Option<Box<Redirect>>,
    /// Stderr append redirect
    pub redirect_err_append: Option<Box<Redirect>>,
    /// Here-document stdin body
    pub heredoc: Option<String>,
    /// Here-document stdin body with preexpanded flag (typed carrier for
    /// PREEXPANDED_STDIN_BODY sentinel). Replaces the in-band \u{5} prefix
    /// with a structured enum field, eliminating M-class collision risk.
    pub heredoc_body: Option<StdinBody>,
    /// Here-document delimiter word, used when reprinting functions.
    pub heredoc_delimiter: Option<String>,
    /// All here-document redirections in parse order.
    pub heredoc_redirects: Vec<HereDocRedirect>,
    /// Here-string stdin word
    pub here_string: Option<String>,
    /// Typed carrier for here-string preexpanded state (replaces PREEXPANDED_STDIN_BODY
    /// sentinel). Here-strings are stored in the word field; the carrier captures
    /// whether expansion was already performed.
    pub here_string_carrier: Option<StdinBody>,
    /// Pipe to next command
    pub pipe: Option<usize>,
    /// Background execution (&)
    pub background: bool,
    /// Connector to the next command: Some(true) for &&, Some(false) for ||.
    pub and_or: Option<bool>,
    /// Return status is inverted by the reserved word `!`.
    pub inverted: bool,
    /// Pipeline of commands connected by `|`.
    pub pipeline_command: Option<PipelineCommand>,
    /// Commands connected by `&&` and `||`.
    pub and_or_list: Option<AndOrListCommand>,
    /// `time [-p] [!] command`.
    pub time_command: Option<TimeCommand>,
    /// `command &`.
    pub background_command: Option<BackgroundCommand>,
    /// `! command`.
    pub inverted_command: Option<InvertedCommand>,
    /// Command is executed inside a subshell grouping `( ... )`.
    pub subshell: bool,
    /// This command closes the current subshell grouping.
    pub subshell_end: bool,
    /// Closing `)` line of a flat `f() ( list )` subshell region (GNU execute_cmd.c:696).
    pub subshell_end_line: Option<usize>,
    /// `for name in words; do ...; done`
    pub for_command: Option<Box<ForCommand>>,
    /// `(( expression ))` (boxed like the other compound payloads: the
    /// inline form charged every simple command ~168 bytes for a payload
    /// it never carries — perf F4 node diet).
    pub arithmetic_command: Option<Box<ArithmeticCommand>>,
    /// `if condition; then body; fi`
    pub if_command: Option<Box<IfCommand>>,
    /// `while/until condition; do body; done`
    pub loop_command: Option<Box<LoopCommand>>,
    /// `[[ expression ]]`
    pub conditional_command: Option<Box<ConditionalCommand>>,
    /// `( compound_list )`
    pub subshell_command: Option<Box<SubshellCommand>>,
    /// `case word in pattern) ... ;; esac`
    pub case_command: Option<Box<CaseCommand>>,
    /// `select name [in words ...]; do ...; done`
    pub select_command: Option<Box<SelectCommand>>,
    /// `name() { compound_list; }`
    pub function_command: Option<Box<FunctionCommand>>,
    /// `{ compound_list; }`
    pub brace_group: Option<Box<BraceGroupCommand>>,
    pub coproc_command: Option<Box<CoprocCommand>>,
    /// Script line number where this command starts, when known.
    pub line: Option<usize>,
    /// rubash#3028: physical line where this command's FIRST element
    /// (first word, first assignment word, or first redirection
    /// including its target) finished being read — GNU's
    /// `simplecmd_lineno`, captured by read_token_word when a
    /// command-position word completes (parse.y:5849-5851; the
    /// redirection arm captures it at the element's reduction,
    /// parse.y:811) and stored as `Simple->line` (command.h:339).
    /// Execution stamps it into `line_number` (execute_cmd.c:936), so
    /// it — not `line` — is what a simple command's diagnostics and its
    /// own `$LINENO` report. A first element split by backslash-newline
    /// continuations finishes on a later physical line than it starts;
    /// the lexer carries that end line on the token
    /// (`Token::end_position`) and the parser records it here (see
    /// `note_command_line` and the redirect-target corrections).
    /// None for synthetic commands and for nodes the parser built
    /// without token provenance; the executor then falls back to
    /// counting literal newlines in the first word's text.
    pub first_word_end_line: Option<usize>,
    /// rubash#3209: this node's first element was a redirection,
    /// proven at the moment that redirection's target was consumed
    /// while it was still the node's only element (see
    /// `correct_first_word_end_for_redirect_target`). GNU plants
    /// `simplecmd_lineno` with the function name's line when a bare
    /// `name()` definition is read (parse.y:5849-5851), and the
    /// redirection element captures the stamp only when it is still
    /// unset (parse.y:810-811) — so a redirection-first first command
    /// of a function body reports the DEFINITION line, which the
    /// function parser restamps from this flag
    /// (`restamp_function_body_first_command`). A plain bool, not a
    /// line: the flag is a parse-order fact the node does not
    /// otherwise record (element order is not stored).
    pub first_element_redirect: bool,
    /// rubash#3053: while a node's recorded elements are exactly a
    /// foldable `time` prefix chain (one or more `time` heads plus
    /// their operand windows), the end line of the first element
    /// AFTER the chain — the timed command's first word, assignment
    /// word, or redirection target — recorded at that element's
    /// intake. The provisional stamp cannot be corrected in place
    /// while the head word occupies the node (`push_command_word`
    /// restamps only when no element has been recorded yet), so the
    /// fold that strips the prefix applies this candidate as the
    /// node's `first_word_end_line` (`time_prefix_from_command`).
    /// Zero means unset (physical lines start at 1); a plain usize
    /// because this struct is size-budgeted (see the budget tests
    /// below) and an Option would cost a second word.
    pub time_prefix_first_element_end_line: usize,
    /// The LOGICAL line this command starts on (the reader's command-list
    /// boundary — commands joined onto the previous line by a
    /// backslash-newline continuation share its logical line while their
    /// physical `line` differs). GNU's DISCARD-family aborts (eval.c:111,
    /// subst.c:11181 posix_variable_assignment_error) abandon the rest of
    /// the current command LIST, so the executor's skip loops compare this
    /// instead of `line` (rubash#411). None for synthetic commands; the
    /// consumers fall back to `line`.
    pub logical_line: Option<usize>,
    /// Script line number where this command's parse ENDED (the line of
    /// its last token — closing keyword or trailing redirect target).
    /// GNU tracks `line_number` at the point each top-level command
    /// finishes parsing, so a compound command's diagnostics — while,
    /// until, if, `{ }` — report the `done`/`fi`/`}` line, not the
    /// keyword line (redir.c do_redirections runs under that ambient
    /// `line_number` before the command's own ->line assignment).
    pub end_line: Option<usize>,
    /// Physical line where the primary `<<` heredoc's body scan began
    /// (mirrors the gather_line of the last fd-less heredoc redirect).
    /// GNU reports "here-document at line N" against this gather line, not
    /// the command start line (make_cmd.c:626-627, parse.y:3130).
    pub heredoc_gather_line: Option<usize>,
    /// Physical line where the primary `<<` heredoc's body scan ended: the
    /// closing-delimiter line when terminated, the last body line when EOF
    /// terminated the gather (the lexer's `heredoc_end_line`, mirroring GNU's
    /// `line_number` at internal_warning time in make_cmd.c:626). An
    /// unquoted delimiter joins `\<newline>` pairs while collecting
    /// (parse.y read_a_line), so the stored body can hold fewer newlines
    /// than the physical lines consumed — the warning prefix must use this
    /// line, not `gather_line + body.lines().count()` (rubash#1028).
    pub heredoc_end_line: Option<usize>,
    /// The list separator that terminated this command was a NEWLINE, not
    /// `;` — stamped at the separator flush (token_actions.rs Semicolon
    /// arm, the flush point every command list shares). GNU keeps the
    /// connector char on the connection node built by the list grammar
    /// (parse.y:1264-1290 `list: list ';' newline_list list1`; make_cmd.c
    /// builds cm_connection with `connector = ';'` or `'\n'`), and
    /// make_command_string_internal reprints it (print_cmd.c:288-320): in
    /// comsub mode the connector char itself is printed (`s[0] =
    /// printing_comsub ? c : ';'`), so `$(a\nb)` reprints with the newline
    /// while `$(a; b)` reprints with `; `. Outside comsubs both print
    /// `;`. Only the AST-reprint paths (exportstr / declare -f,
    /// rubash#2500) read this flag.
    pub separator_newline: bool,
    pub(crate) cached_command_text: CachedCommandText,
    pub(crate) static_diag_clean: StaticDiagCache,
}

impl CommandNode {
    /// Assignments keep source order and duplicates (GNU applies prefix
    /// assignments left-to-right, each expansion seeing the previous one).
    pub fn insert_assignment(&mut self, name: String, value: String) {
        self.assignments.push((name, value));
    }
    /// Insert an assignment keeping its raw source RHS (print_cmd.c prints
    /// the word text verbatim; see `assignment_raws`).
    pub fn insert_assignment_with_raw(&mut self, name: String, value: String, raw_rhs: String) {
        self.assignment_raws.push(raw_rhs);
        self.assignments.push((name, value));
    }
    pub fn get_assignment(&self, name: &str) -> Option<&String> {
        self.assignments
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
    pub fn has_assignment(&self, name: &str) -> bool {
        self.assignments.iter().any(|(n, _)| n == name)
    }
    /// Whether the node carries a parse error in ANY of the marker
    /// encodings (message / near / conditional / EOF / compound-EOF).
    /// Error-attribution consumers must consult every encoding: a
    /// check that sees only the message marker treats an
    /// already-failed compound as clean and lets a later token's
    /// diagnostic replace the first error (rubash#2750: a word after
    /// an errored `[[ ]]` discarded the conditional's own report).
    pub fn has_parse_error_marker(&self) -> bool {
        self.has_assignment("__RUBASH_PARSE_ERROR__")
            || self.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
            || self.has_assignment("__RUBASH_PARSE_ERROR_COND__")
            || self.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
            || self.has_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__")
    }
    pub fn assignment_values(&self) -> impl Iterator<Item = &String> {
        self.assignments.iter().map(|(_, v)| v)
    }
    pub fn assignment_keys(&self) -> impl Iterator<Item = &String> {
        self.assignments.iter().map(|(n, _)| n)
    }
}
impl CommandNode {
    pub fn new() -> Self {
        Self {
            words: Vec::new(),
            word_start_lines: Vec::new(),
            word_metadata: Vec::new(),
            word_kinds: Vec::new(),
            time_head_plain_word: false,
            assignments: Vec::new(),
            assignment_raws: Vec::new(),
            compound_assignments: Vec::new(),
            array_element_assignments: Vec::new(),
            process_substitutions: Vec::new(),
            extglob_patterns: Vec::new(),
            pathname_patterns: Vec::new(),
            redirects: Vec::new(),
            redirect_in: None,
            redirect_out: None,
            append: None,
            redirect_err: None,
            redirect_err_append: None,
            heredoc: None,
            heredoc_body: None,
            heredoc_delimiter: None,
            heredoc_redirects: Vec::new(),
            here_string: None,
            here_string_carrier: None,
            pipe: None,
            background: false,
            and_or: None,
            inverted: false,
            pipeline_command: None,
            and_or_list: None,
            time_command: None,
            background_command: None,
            inverted_command: None,
            subshell: false,
            subshell_end: false,
            subshell_end_line: None,
            for_command: None,
            arithmetic_command: None,
            if_command: None,
            loop_command: None,
            conditional_command: None,
            subshell_command: None,
            case_command: None,
            select_command: None,
            function_command: None,
            brace_group: None,
            coproc_command: None,
            line: None,
            first_word_end_line: None,
            first_element_redirect: false,
            time_prefix_first_element_end_line: 0,
            logical_line: None,
            end_line: None,
            heredoc_gather_line: None,
            heredoc_end_line: None,
            separator_newline: false,
            cached_command_text: CachedCommandText::default(),
            static_diag_clean: StaticDiagCache::default(),
        }
    }

    /// Returns Some(true) for &&, Some(false) for ||, None otherwise
    pub fn and_or(&self) -> Option<bool> {
        self.and_or
    }
}

impl Default for CommandNode {
    fn default() -> Self {
        Self::new()
    }
}

/// Represents a parsed AST
#[derive(Debug, Clone)]
pub struct Ast {
    /// List of commands
    pub commands: Vec<CommandNode>,
}

/// rubash#2202: one command node's source lines (start line, parse-end
/// line, logical line), recorded for every node of a transported
/// function body. GNU's fork copies the parsed COMMAND tree verbatim,
/// so each body command keeps the line make_cmd.c stamped at parse
/// (make_cmd.c:196 `temp->line = lineno`) and reports it when it runs
/// (execute_cmd.c:936 SET_LINE_NUMBER from the executing node's
/// ->line; variables.c:1861 binds $LINENO to that line_number via
/// get_lineno). A respawned `rubash -c` child instead re-parses the
/// prelude's re-rendered body text, whose original line structure
/// collapsed (bash_command_sequence_text), so the parent records
/// these spans in the respawn stamp (__RUBASH_FORK_FN_SPANS) and the
/// child's definition path re-seeds them onto the re-parsed body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandLineSpan {
    pub line: Option<usize>,
    pub end_line: Option<usize>,
    pub logical_line: Option<usize>,
    /// rubash#3054: the node's first-element end line (#3028's
    /// `first_word_end_line`). The #2202 span originally carried only
    /// the three reader lines, so a respawned child re-derived this
    /// stamp from its own re-parse of the collapsed body text — where
    /// a first element split across lines lands its end on the wrong
    /// line and the `stamped >= start` guard in
    /// `simple_command_first_word_end_line` degrades the report to
    /// the element's START line. Transport it with the other three;
    /// the parent's value is authoritative exactly like theirs.
    pub first_word_end_line: Option<usize>,
}

/// Append the line span of every node in `commands` to `out`, in the
/// canonical traversal order shared with `apply_command_line_spans`:
/// a node precedes its children; children are visited as
/// process-substitution bodies first, then the node's compound
/// payload's command lists in field order.
pub fn collect_command_line_spans(commands: &[CommandNode], out: &mut Vec<CommandLineSpan>) {
    for node in commands {
        out.push(CommandLineSpan {
            line: node.line,
            end_line: node.end_line,
            logical_line: node.logical_line,
            first_word_end_line: node.first_word_end_line,
        });
        let mut lists = Vec::new();
        command_child_lists(node, &mut lists);
        for list in lists {
            collect_command_line_spans(list, out);
        }
    }
}

/// Re-seed the spans recorded by `collect_command_line_spans` onto a
/// re-parse of the same body. Returns false — leaving `commands`
/// untouched — when the traversal counts differ: the text round-trip
/// was not shape-faithful for this body, so the child keeps the lines
/// its own parse produced rather than a misaligned span.
pub fn apply_command_line_spans(commands: &mut [CommandNode], spans: &[CommandLineSpan]) -> bool {
    let mut current = Vec::new();
    collect_command_line_spans(commands, &mut current);
    if current.len() != spans.len() {
        return false;
    }
    let mut iter = spans.iter();
    apply_command_line_spans_inner(commands, &mut iter);
    true
}

fn apply_command_line_spans_inner(
    commands: &mut [CommandNode],
    iter: &mut std::slice::Iter<'_, CommandLineSpan>,
) {
    for node in commands.iter_mut() {
        let Some(span) = iter.next() else {
            return;
        };
        node.line = span.line;
        node.end_line = span.end_line;
        node.logical_line = span.logical_line;
        node.first_word_end_line = span.first_word_end_line;
        let mut lists = Vec::new();
        command_child_lists_mut(node, &mut lists);
        for list in lists {
            apply_command_line_spans_inner(list, iter);
        }
    }
}

/// rubash#3209: GNU plants `simplecmd_lineno` with the function
/// name's line when a bare `name()` definition is read — the name is
/// a word at command position (parse.y:5849-5851) — and the plant
/// survives until the first simple command of the body COMPLETES
/// (the reset is `clean_simple_command`, parse.y:838). A
/// redirection element captures the stamp only when it is still
/// unset (parse.y:810-811), so when the body's first simple command
/// is redirection-first its stamp IS the definition line, not the
/// line its first element finished on. Wrapper commands in between
/// (groups, subshells, pipelines, if/loop conditions, `time`, `!`,
/// background) consume nothing; a completed `[[ ]]` or `(( ))`
/// consumes nothing either, because those commands never capture or
/// reset the stamp; a nested function definition consumes it (its
/// own name plants a fresh stamp and its completion resets), and a
/// case command's clause stamps come from the pattern tokens — a
/// distinct mechanism this walk deliberately does not enter.
///
/// Walk `commands` in parse order to the first simple command; when
/// it is redirection-first (`first_element_redirect`), restamp both
/// its `line` and its `first_word_end_line` to `definition_line`
/// (the executor's report reads the latter, guarded by the former —
/// `simple_command_first_word_end_line`). Called by the function
/// parser for bare-name definitions, and by the executor where a
/// definition's body is re-parsed at definition time (the
/// alias-aware retry), with the definition node's own line.
pub fn restamp_function_body_first_command(commands: &mut [CommandNode], definition_line: usize) {
    enum StampWalk {
        /// The walk is over: a simple command consumed the plant, or
        /// a nested definition / case command blocks it.
        Stop,
        /// No simple command in this subtree; keep looking.
        Continue,
    }

    fn search(commands: &mut [CommandNode], definition_line: usize) -> bool {
        for node in commands {
            match descend(node, definition_line) {
                StampWalk::Stop => return true,
                StampWalk::Continue => {}
            }
        }
        false
    }

    fn descend(node: &mut CommandNode, definition_line: usize) -> StampWalk {
        if node.function_command.is_some() || node.case_command.is_some() {
            return StampWalk::Stop;
        }
        if node.arithmetic_command.is_some() || node.conditional_command.is_some() {
            return StampWalk::Continue;
        }
        if let Some(pipeline) = &mut node.pipeline_command {
            return if search(&mut pipeline.stages, definition_line) {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(list) = &mut node.and_or_list {
            return if search(&mut list.commands, definition_line) {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(background) = &mut node.background_command {
            return descend(&mut background.command, definition_line);
        }
        if let Some(time) = &mut node.time_command {
            return descend(&mut time.command, definition_line);
        }
        if let Some(inverted) = &mut node.inverted_command {
            return descend(&mut inverted.command, definition_line);
        }
        if let Some(subshell) = &mut node.subshell_command {
            return if search(&mut subshell.body, definition_line) {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(group) = &mut node.brace_group {
            return if search(&mut group.body, definition_line) {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(if_command) = &mut node.if_command {
            if search(&mut if_command.condition, definition_line)
                || search(&mut if_command.then_body, definition_line)
            {
                return StampWalk::Stop;
            }
            for branch in &mut if_command.elif_branches {
                if search(&mut branch.condition, definition_line)
                    || search(&mut branch.body, definition_line)
                {
                    return StampWalk::Stop;
                }
            }
            if let Some(else_body) = &mut if_command.else_body {
                if search(else_body, definition_line) {
                    return StampWalk::Stop;
                }
            }
            return StampWalk::Continue;
        }
        if let Some(loop_command) = &mut node.loop_command {
            return if search(&mut loop_command.condition, definition_line)
                || search(&mut loop_command.body, definition_line)
            {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(for_command) = &mut node.for_command {
            return if search(&mut for_command.body, definition_line) {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(select_command) = &mut node.select_command {
            return if search(&mut select_command.body, definition_line) {
                StampWalk::Stop
            } else {
                StampWalk::Continue
            };
        }
        if let Some(coproc) = &mut node.coproc_command {
            if let Some(body) = &mut coproc.body {
                return if search(body, definition_line) {
                    StampWalk::Stop
                } else {
                    StampWalk::Continue
                };
            }
            // A simple-form coproc carries its command on this node
            // itself (CoprocCommand::words), so the node is the leaf.
        }
        if node.first_element_redirect {
            node.line = Some(definition_line);
            node.first_word_end_line = Some(definition_line);
        }
        StampWalk::Stop
    }

    search(commands, definition_line);
}

/// The sub-command lists of `node`, in the canonical traversal order
/// of `collect_command_line_spans`. A node carries at most one
/// compound payload; process substitutions (whose bodies are parsed
/// commands too) ride simple commands and come first.
fn command_child_lists<'a>(node: &'a CommandNode, out: &mut Vec<&'a [CommandNode]>) {
    for substitution in &node.process_substitutions {
        out.push(&substitution.commands);
    }
    if let Some(pipeline) = &node.pipeline_command {
        out.push(&pipeline.stages);
    }
    if let Some(list) = &node.and_or_list {
        out.push(&list.commands);
    }
    if let Some(background) = &node.background_command {
        out.push(std::slice::from_ref(&*background.command));
    }
    if let Some(time) = &node.time_command {
        out.push(std::slice::from_ref(&*time.command));
    }
    if let Some(inverted) = &node.inverted_command {
        out.push(std::slice::from_ref(&*inverted.command));
    }
    if let Some(subshell) = &node.subshell_command {
        out.push(&subshell.body);
    }
    if let Some(group) = &node.brace_group {
        out.push(&group.body);
    }
    if let Some(if_command) = &node.if_command {
        out.push(&if_command.condition);
        out.push(&if_command.then_body);
        for branch in &if_command.elif_branches {
            out.push(&branch.condition);
            out.push(&branch.body);
        }
        if let Some(else_body) = &if_command.else_body {
            out.push(else_body);
        }
    }
    if let Some(loop_command) = &node.loop_command {
        out.push(&loop_command.condition);
        out.push(&loop_command.body);
    }
    if let Some(for_command) = &node.for_command {
        out.push(&for_command.body);
    }
    if let Some(select_command) = &node.select_command {
        out.push(&select_command.body);
    }
    if let Some(case_command) = &node.case_command {
        for clause in &case_command.clauses {
            out.push(&clause.body);
        }
    }
    if let Some(function) = &node.function_command {
        out.push(&function.body);
    }
    if let Some(coproc) = &node.coproc_command {
        if let Some(body) = &coproc.body {
            out.push(body);
        }
    }
}

/// Mutable twin of `command_child_lists` (same order, disjoint field
/// borrows).
fn command_child_lists_mut<'a>(node: &'a mut CommandNode, out: &mut Vec<&'a mut [CommandNode]>) {
    for substitution in &mut node.process_substitutions {
        out.push(&mut substitution.commands);
    }
    if let Some(pipeline) = &mut node.pipeline_command {
        out.push(&mut pipeline.stages);
    }
    if let Some(list) = &mut node.and_or_list {
        out.push(&mut list.commands);
    }
    if let Some(background) = &mut node.background_command {
        out.push(std::slice::from_mut(&mut *background.command));
    }
    if let Some(time) = &mut node.time_command {
        out.push(std::slice::from_mut(&mut *time.command));
    }
    if let Some(inverted) = &mut node.inverted_command {
        out.push(std::slice::from_mut(&mut *inverted.command));
    }
    if let Some(subshell) = &mut node.subshell_command {
        out.push(&mut subshell.body);
    }
    if let Some(group) = &mut node.brace_group {
        out.push(&mut group.body);
    }
    if let Some(if_command) = &mut node.if_command {
        out.push(&mut if_command.condition);
        out.push(&mut if_command.then_body);
        for branch in &mut if_command.elif_branches {
            out.push(&mut branch.condition);
            out.push(&mut branch.body);
        }
        if let Some(else_body) = &mut if_command.else_body {
            out.push(else_body);
        }
    }
    if let Some(loop_command) = &mut node.loop_command {
        out.push(&mut loop_command.condition);
        out.push(&mut loop_command.body);
    }
    if let Some(for_command) = &mut node.for_command {
        out.push(&mut for_command.body);
    }
    if let Some(select_command) = &mut node.select_command {
        out.push(&mut select_command.body);
    }
    if let Some(case_command) = &mut node.case_command {
        for clause in &mut case_command.clauses {
            out.push(&mut clause.body);
        }
    }
    if let Some(function) = &mut node.function_command {
        out.push(&mut function.body);
    }
    if let Some(coproc) = &mut node.coproc_command {
        if let Some(body) = &mut coproc.body {
            out.push(body);
        }
    }
}

#[cfg(test)]
mod node_size_budget_tests {
    // Perf F4 (parse throughput): every Vec<CommandNode> in the system —
    // the top-level Ast, function/if/loop/case bodies, pipeline stages —
    // pays growth churn and memcpy proportional to sizeof(CommandNode),
    // and word_metadata vectors pay sizeof(WordMetadata) per word. The
    // 2026-10-28 node diet (dead wt44/parse4 record vectors removed,
    // Redirect mirror slots and the if/loop/arithmetic payloads boxed)
    // took CommandNode 2272 -> 1000 bytes and WordMetadata 296 -> 176.
    // These budgets keep the fat from silently growing back: a new
    // payload belongs behind a Box, and a new record vector needs a
    // live consumer (see the wt44/parse4 note in WordMetadata::new).
    #[test]
    fn command_node_size_budget() {
        assert!(
            std::mem::size_of::<super::CommandNode>() <= 1088,
            "CommandNode grew to {} bytes (budget 1088)",
            std::mem::size_of::<super::CommandNode>()
        );
    }

    #[test]
    fn word_metadata_size_budget() {
        assert!(
            std::mem::size_of::<super::WordMetadata>() <= 176,
            "WordMetadata grew to {} bytes (budget 176)",
            std::mem::size_of::<super::WordMetadata>()
        );
    }
}
