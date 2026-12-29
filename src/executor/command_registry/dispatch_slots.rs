//! Typed dispatch slot enums and sorted lookup tables projected from the registry.

// ------------------------------------------------------------ S3: dispatch
//
// The four dispatch tables (audit M3–M6) project from the registry
// in S3: each table below is the entry's claim set in typed form —
// one (name, slot) pair per claimed name, sorted by name for binary
// search — and the four executor dispatch functions match on the
// slot instead of on string literals, carrying their historical
// per-name bodies verbatim. The consistency tests pin each table
// against the registry rows' claims for its entry, both directions,
// so the tables and the rows cannot drift apart.
//
// Performance contract (audit §5 C1/C2): the tables are `const`
// slices of plain data, lookups are one binary search over at most
// 43 short strings (the same shape as `builtin_names`'
// binary_search) — no runtime registration, no hash maps, no locks,
// no syscalls, and the stand-down judgment is untouched.
//
// Two names are deliberately NOT in any table:
// * `sudo` — not a registry claim at all: it is the embedding
//   host's elevation capability (issue #759 item 4), gated on a
//   registered handler. The primary and `command` dispatch
//   functions keep their historical cfg(windows) pre-check for it
//   ahead of the table lookup.
// * Conversely, one table entry has no registry row: `((` in
//   LATE_DISPATCH. The word is a parser-produced pseudo-word (an
//   arithmetic command node), never a claimable command name — it
//   has no BUILTIN_NAMES entry and no keyword row — but the late
//   table is where its execution arm lives. The consistency tests
//   carry it as the tables' single listed exception.

/// A primary-dispatch arm (command_dispatch_primary.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimarySlot {
    Alias,
    Break,
    Builtin,
    Cd,
    Colon,
    Command,
    Continue,
    Declare,
    Dirs,
    Echo,
    Enable,
    Env,
    Eval,
    Exec,
    Exit,
    Export,
    False,
    Getopts,
    Hash,
    Help,
    Kill,
    Local,
    Logout,
    Popd,
    Printf,
    Pushd,
    Pwd,
    Readonly,
    Return,
    Set,
    Shopt,
    Sleep,
    Source,
    True,
    Unalias,
}

/// The SimpPrimary claim set, sorted by name.
pub(crate) const PRIMARY_DISPATCH: &[(&str, PrimarySlot)] = &[
    (".", PrimarySlot::Source),
    (":", PrimarySlot::Colon),
    ("alias", PrimarySlot::Alias),
    ("break", PrimarySlot::Break),
    ("builtin", PrimarySlot::Builtin),
    ("cd", PrimarySlot::Cd),
    ("command", PrimarySlot::Command),
    ("continue", PrimarySlot::Continue),
    ("declare", PrimarySlot::Declare),
    ("dirs", PrimarySlot::Dirs),
    ("echo", PrimarySlot::Echo),
    ("enable", PrimarySlot::Enable),
    ("env", PrimarySlot::Env),
    ("eval", PrimarySlot::Eval),
    ("exec", PrimarySlot::Exec),
    ("exit", PrimarySlot::Exit),
    ("export", PrimarySlot::Export),
    ("false", PrimarySlot::False),
    ("getopts", PrimarySlot::Getopts),
    ("hash", PrimarySlot::Hash),
    ("help", PrimarySlot::Help),
    ("kill", PrimarySlot::Kill),
    ("local", PrimarySlot::Local),
    ("logout", PrimarySlot::Logout),
    ("popd", PrimarySlot::Popd),
    ("printf", PrimarySlot::Printf),
    ("pushd", PrimarySlot::Pushd),
    ("pwd", PrimarySlot::Pwd),
    ("readonly", PrimarySlot::Readonly),
    ("return", PrimarySlot::Return),
    ("set", PrimarySlot::Set),
    ("shopt", PrimarySlot::Shopt),
    ("sleep", PrimarySlot::Sleep),
    ("source", PrimarySlot::Source),
    ("true", PrimarySlot::True),
    ("typeset", PrimarySlot::Declare),
    ("unalias", PrimarySlot::Unalias),
];

/// A late-dispatch arm (command_dispatch_late.rs). The arm ORDER
/// inside `execute_late_builtin_command` is semantic (the function
/// guard sits between the ordinary slots and the hidden ones,
/// rubash#154); this table only names the slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LateSlot {
    Arch,
    Arithmetic,
    Basename,
    Bg,
    Bind,
    Caller,
    Compgen,
    Complete,
    Compopt,
    Conditional,
    Dirname,
    Disown,
    Fc,
    Fg,
    History,
    Jobs,
    Let,
    Mapfile,
    Read,
    Shift,
    Stty,
    Suspend,
    Test,
    TestBracket,
    Time,
    Times,
    Trap,
    Type,
    Ulimit,
    Umask,
    Uname,
    Unset,
    Wait,
}

impl LateSlot {
    /// The hidden fast-path slots (the registry's HiddenFastpath
    /// rows): in the late table they sit AFTER the function guard,
    /// so a shell function with one of these names wins over the
    /// engine claim (rubash#154). The consistency tests pin this
    /// set against the HiddenFastpath rows.
    pub(crate) fn is_hidden(self) -> bool {
        matches!(self, LateSlot::Uname | LateSlot::Arch | LateSlot::Stty)
    }
}

/// The SimpLate claim set, sorted by name.
pub(crate) const LATE_DISPATCH: &[(&str, LateSlot)] = &[
    ("((", LateSlot::Arithmetic),
    ("[", LateSlot::TestBracket),
    ("[[", LateSlot::Conditional),
    ("arch", LateSlot::Arch),
    ("basename", LateSlot::Basename),
    ("bg", LateSlot::Bg),
    ("bind", LateSlot::Bind),
    ("caller", LateSlot::Caller),
    ("compgen", LateSlot::Compgen),
    ("complete", LateSlot::Complete),
    ("compopt", LateSlot::Compopt),
    ("dirname", LateSlot::Dirname),
    ("disown", LateSlot::Disown),
    ("fc", LateSlot::Fc),
    ("fg", LateSlot::Fg),
    ("history", LateSlot::History),
    ("jobs", LateSlot::Jobs),
    ("let", LateSlot::Let),
    ("mapfile", LateSlot::Mapfile),
    ("read", LateSlot::Read),
    ("readarray", LateSlot::Mapfile),
    ("shift", LateSlot::Shift),
    ("stty", LateSlot::Stty),
    ("suspend", LateSlot::Suspend),
    ("test", LateSlot::Test),
    ("time", LateSlot::Time),
    ("times", LateSlot::Times),
    ("trap", LateSlot::Trap),
    ("type", LateSlot::Type),
    ("ulimit", LateSlot::Ulimit),
    ("umask", LateSlot::Umask),
    ("uname", LateSlot::Uname),
    ("unset", LateSlot::Unset),
    ("wait", LateSlot::Wait),
];

/// A `command`-prefix primary-dispatch arm (command_no_alias.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CmdPrimarySlot {
    Alias,
    Break,
    Builtin,
    Cd,
    Colon,
    Command,
    Continue,
    Declare,
    Dirs,
    Echo,
    Enable,
    Eval,
    Exec,
    Exit,
    Export,
    False,
    Getopts,
    Hash,
    Help,
    Kill,
    Let,
    Local,
    Logout,
    Mapfile,
    Popd,
    Printf,
    Pushd,
    Pwd,
    Read,
    Readonly,
    Return,
    Set,
    Shift,
    Shopt,
    Source,
    True,
    Ulimit,
    Umask,
    Unalias,
    Unset,
}

/// The CmdPrimary claim set, sorted by name.
pub(crate) const CMD_PRIMARY_DISPATCH: &[(&str, CmdPrimarySlot)] = &[
    (".", CmdPrimarySlot::Source),
    (":", CmdPrimarySlot::Colon),
    ("alias", CmdPrimarySlot::Alias),
    ("break", CmdPrimarySlot::Break),
    ("builtin", CmdPrimarySlot::Builtin),
    ("cd", CmdPrimarySlot::Cd),
    ("command", CmdPrimarySlot::Command),
    ("continue", CmdPrimarySlot::Continue),
    ("declare", CmdPrimarySlot::Declare),
    ("dirs", CmdPrimarySlot::Dirs),
    ("echo", CmdPrimarySlot::Echo),
    ("enable", CmdPrimarySlot::Enable),
    ("eval", CmdPrimarySlot::Eval),
    ("exec", CmdPrimarySlot::Exec),
    ("exit", CmdPrimarySlot::Exit),
    ("export", CmdPrimarySlot::Export),
    ("false", CmdPrimarySlot::False),
    ("getopts", CmdPrimarySlot::Getopts),
    ("hash", CmdPrimarySlot::Hash),
    ("help", CmdPrimarySlot::Help),
    ("kill", CmdPrimarySlot::Kill),
    ("let", CmdPrimarySlot::Let),
    ("local", CmdPrimarySlot::Local),
    ("logout", CmdPrimarySlot::Logout),
    ("mapfile", CmdPrimarySlot::Mapfile),
    ("popd", CmdPrimarySlot::Popd),
    ("printf", CmdPrimarySlot::Printf),
    ("pushd", CmdPrimarySlot::Pushd),
    ("pwd", CmdPrimarySlot::Pwd),
    ("read", CmdPrimarySlot::Read),
    ("readarray", CmdPrimarySlot::Mapfile),
    ("readonly", CmdPrimarySlot::Readonly),
    ("return", CmdPrimarySlot::Return),
    ("set", CmdPrimarySlot::Set),
    ("shift", CmdPrimarySlot::Shift),
    ("shopt", CmdPrimarySlot::Shopt),
    ("source", CmdPrimarySlot::Source),
    ("true", CmdPrimarySlot::True),
    ("typeset", CmdPrimarySlot::Declare),
    ("ulimit", CmdPrimarySlot::Ulimit),
    ("umask", CmdPrimarySlot::Umask),
    ("unalias", CmdPrimarySlot::Unalias),
    ("unset", CmdPrimarySlot::Unset),
];

/// The CmdLate claim set, sorted by name (rubash#4204 slice 1: the
/// face's private enum retired — the rows reuse the funnel's
/// `LateSlot` so the per-name bodies are `command_dispatch_late`'s
/// own `execute_shared_late_slot` arms, not a duplicate switch).
pub(crate) const CMD_LATE_DISPATCH: &[(&str, LateSlot)] = &[
    ("[", LateSlot::TestBracket),
    ("arch", LateSlot::Arch),
    ("basename", LateSlot::Basename),
    ("bg", LateSlot::Bg),
    ("bind", LateSlot::Bind),
    ("caller", LateSlot::Caller),
    ("compgen", LateSlot::Compgen),
    ("complete", LateSlot::Complete),
    ("compopt", LateSlot::Compopt),
    ("dirname", LateSlot::Dirname),
    ("disown", LateSlot::Disown),
    ("fc", LateSlot::Fc),
    ("fg", LateSlot::Fg),
    ("history", LateSlot::History),
    ("jobs", LateSlot::Jobs),
    ("stty", LateSlot::Stty),
    ("suspend", LateSlot::Suspend),
    ("test", LateSlot::Test),
    ("times", LateSlot::Times),
    ("trap", LateSlot::Trap),
    ("type", LateSlot::Type),
    ("uname", LateSlot::Uname),
    ("wait", LateSlot::Wait),
];

fn dispatch_slot<S: Copy>(table: &'static [(&'static str, S)], word: &str) -> Option<S> {
    table
        .binary_search_by(|(name, _)| (*name).cmp(word))
        .ok()
        .map(|index| table[index].1)
}

/// The primary-table slot for `word`, if the primary dispatch
/// claims it (registry SimpPrimary projection).
pub(crate) fn primary_dispatch_slot(word: &str) -> Option<PrimarySlot> {
    dispatch_slot(PRIMARY_DISPATCH, word)
}

/// The late-table slot for `word`, if the late dispatch claims it
/// (registry SimpLate projection).
pub(crate) fn late_dispatch_slot(word: &str) -> Option<LateSlot> {
    dispatch_slot(LATE_DISPATCH, word)
}

/// The `command`-prefix primary-table slot for `word` (registry
/// CmdPrimary projection).
pub(crate) fn cmd_primary_dispatch_slot(word: &str) -> Option<CmdPrimarySlot> {
    dispatch_slot(CMD_PRIMARY_DISPATCH, word)
}

/// The `command`-prefix late-table slot for `word` (registry
/// CmdLate projection, in the funnel's `LateSlot` shape).
pub(crate) fn cmd_late_dispatch_slot(word: &str) -> Option<LateSlot> {
    dispatch_slot(CMD_LATE_DISPATCH, word)
}

// ------------------------------------------------------------ S4: pipeline
// + comsub
//
// The pipeline and command-substitution faces (audit M10–M18)
// project from the registry in S4, in the S3 shape: each table is
// an entry's claim set in typed form, sorted by name, and the
// consumer matches on the slot with its historical bodies verbatim.
// The PipelineStage claim set is larger than the stage table: five
// of its names (`.`, cd, command, exec, source) are claimed by the
// restricted-command guard `restricted_command_error`, which the
// stage executor consults ahead of the match — the stage table
// carries the thirteen names the match itself answers, and the
// consistency tests pin the guard five as the table's listed
// exception. COMSUB_WORD likewise omits one claim: `cd`, whose
// ComsubWord face is the source-shape idiom
// (command_substitution_cd_pwd_shape), not a first-word chain arm.
// The timed and front tables include the tty/tput rows' registered
// slash forms as entries mapping to the same slot, since those
// evaluators key on the expanded word, slashes included.
//
// Performance contract unchanged (audit §5 C1/C2): const slices,
// one binary search per lookup, nothing mutable at runtime — the
// pipe 0.05x / comsub 0.11x leads are these arms, so a lookup must
// stay cheaper than the work it gates.

/// A pipeline stage arm (execute_pipeline_stage_inner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PipelineSlot {
    TrueColon,
    False,
    Echo,
    Printf,
    Trap,
    Head,
    Cat,
    Sed,
    Grep,
    Wc,
    Tr,
    Tput,
}

/// The PipelineStage claims the stage match answers, sorted by
/// name (the restricted-guard five are the listed exception — see
/// the section header).
pub(crate) const PIPELINE_STAGE: &[(&str, PipelineSlot)] = &[
    (":", PipelineSlot::TrueColon),
    ("cat", PipelineSlot::Cat),
    ("echo", PipelineSlot::Echo),
    ("false", PipelineSlot::False),
    ("grep", PipelineSlot::Grep),
    ("head", PipelineSlot::Head),
    ("printf", PipelineSlot::Printf),
    ("sed", PipelineSlot::Sed),
    ("tput", PipelineSlot::Tput),
    ("tr", PipelineSlot::Tr),
    ("trap", PipelineSlot::Trap),
    ("true", PipelineSlot::TrueColon),
    ("wc", PipelineSlot::Wc),
];

/// The stage-table slot for `word`, if the stage match claims it
/// (registry PipelineStage projection, guard five excluded).
pub(crate) fn pipeline_stage_slot(word: &str) -> Option<PipelineSlot> {
    dispatch_slot(PIPELINE_STAGE, word)
}

/// The stage pre-check set: the non-builtin PipelineStage claims,
/// whose stages decline to a real spawn when the name stands down
/// (execute_pipeline_stage_inner's fail-closed gate), sorted.
pub(crate) const PIPELINE_PRECHECK: &[&str] = &["cat", "grep", "head", "sed", "tput", "tr", "wc"];

/// Whether the stage pre-check claims `word`.
pub(crate) fn pipeline_precheck_claims(word: &str) -> bool {
    PIPELINE_PRECHECK.binary_search(&word).is_ok()
}

/// The spawn stand-in set (registry PipelineStandIn claims),
/// sorted: names the concurrent planner may replace with the
/// internal sentinel program when only the hash table resolves
/// them.
pub(crate) const PIPELINE_STANDIN: &[&str] = &["head", "wc", "yes"];

/// Whether the spawn stand-in claims `word`.
pub(crate) fn pipeline_standin_claims(word: &str) -> bool {
    PIPELINE_STANDIN.binary_search(&word).is_ok()
}

/// A timed-producer arm (pipeline_exec::timed_pipeline_step).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimedProducerSlot {
    TrueColon,
    Sleep,
    Echo,
}

/// The TimedProducer claim set, sorted by name.
pub(crate) const TIMED_PRODUCER: &[(&str, TimedProducerSlot)] = &[
    (":", TimedProducerSlot::TrueColon),
    ("echo", TimedProducerSlot::Echo),
    ("sleep", TimedProducerSlot::Sleep),
    ("true", TimedProducerSlot::TrueColon),
];

/// The timed-producer slot for `word` (registry TimedProducer
/// projection).
pub(crate) fn timed_producer_slot(word: &str) -> Option<TimedProducerSlot> {
    dispatch_slot(TIMED_PRODUCER, word)
}

/// A timed-consumer body command (timed_read_consumer_output).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimedConsumerSlot {
    Sleep,
    Read,
}

/// The TimedConsumer claim set, sorted by name.
pub(crate) const TIMED_CONSUMER: &[(&str, TimedConsumerSlot)] = &[
    ("read", TimedConsumerSlot::Read),
    ("sleep", TimedConsumerSlot::Sleep),
];

/// The timed-consumer slot for `word` (registry TimedConsumer
/// projection).
pub(crate) fn timed_consumer_slot(word: &str) -> Option<TimedConsumerSlot> {
    dispatch_slot(TIMED_CONSUMER, word)
}

/// The TimedFollowup claim set, sorted by name: body commands
/// after a timed `read` that keep the modeled stream.
pub(crate) const TIMED_FOLLOWUP: &[&str] = &[":", "echo", "false", "printf", "sleep", "true"];

/// Whether the timed follow-up classification claims `word`.
pub(crate) fn timed_followup_claims(word: &str) -> bool {
    TIMED_FOLLOWUP.binary_search(&word).is_ok()
}

/// A word-level comsub arm (expand_command_substitution_inner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComsubWordSlot {
    True,
    Colon,
    False,
    Echo,
    Printf,
    Cat,
    Basename,
    UMask,
    ULimit,
    Pwd,
    Type,
    Kill,
    Mktemp,
}

/// The ComsubWord claims the first-word chain answers, sorted by
/// name (`cd` is the listed exception — see the section header).
pub(crate) const COMSUB_WORD: &[(&str, ComsubWordSlot)] = &[
    (":", ComsubWordSlot::Colon),
    ("basename", ComsubWordSlot::Basename),
    ("cat", ComsubWordSlot::Cat),
    ("echo", ComsubWordSlot::Echo),
    ("false", ComsubWordSlot::False),
    ("kill", ComsubWordSlot::Kill),
    ("mktemp", ComsubWordSlot::Mktemp),
    ("printf", ComsubWordSlot::Printf),
    ("pwd", ComsubWordSlot::Pwd),
    ("true", ComsubWordSlot::True),
    ("type", ComsubWordSlot::Type),
    ("ulimit", ComsubWordSlot::ULimit),
    ("umask", ComsubWordSlot::UMask),
];

/// The word-chain slot for `word` (registry ComsubWord projection,
/// `cd` excluded).
pub(crate) fn comsub_word_slot(word: &str) -> Option<ComsubWordSlot> {
    dispatch_slot(COMSUB_WORD, word)
}

/// A timed comsub arm (timed_command_substitution_inner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComsubTimedSlot {
    TrueColon,
    False,
    Echo,
    Printf,
    Tty,
    Cat,
}

/// The ComsubTimed claim set, sorted by name, including the tty
/// row's registered slash forms (the evaluator keys on the
/// expanded word).
pub(crate) const COMSUB_TIMED: &[(&str, ComsubTimedSlot)] = &[
    ("/bin/tty", ComsubTimedSlot::Tty),
    ("/usr/bin/tty", ComsubTimedSlot::Tty),
    (":", ComsubTimedSlot::TrueColon),
    ("cat", ComsubTimedSlot::Cat),
    ("echo", ComsubTimedSlot::Echo),
    ("false", ComsubTimedSlot::False),
    ("printf", ComsubTimedSlot::Printf),
    ("true", ComsubTimedSlot::TrueColon),
    ("tty", ComsubTimedSlot::Tty),
];

/// The timed-comsub slot for `word` (registry ComsubTimed
/// projection).
pub(crate) fn comsub_timed_slot(word: &str) -> Option<ComsubTimedSlot> {
    dispatch_slot(COMSUB_TIMED, word)
}

/// A heredoc comsub producer arm (heredoc_comsub_produce / _plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComsubHeredocSlot {
    Cat,
    Sort,
}

/// The ComsubHeredoc claim set, sorted by name.
pub(crate) const COMSUB_HEREDOC: &[(&str, ComsubHeredocSlot)] = &[
    ("cat", ComsubHeredocSlot::Cat),
    ("sort", ComsubHeredocSlot::Sort),
];

/// The heredoc-producer slot for `word` (registry ComsubHeredoc
/// projection).
pub(crate) fn comsub_heredoc_slot(word: &str) -> Option<ComsubHeredocSlot> {
    dispatch_slot(COMSUB_HEREDOC, word)
}

/// A comsub front-face arm (command_substitution_values: the tty
/// stdio special case and the windows tput whitelist arm).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComsubFrontSlot {
    Tty,
    Tput,
}

/// The ComsubFront claim set, sorted by name, including both
/// rows' registered slash forms (the front face keys on the
/// expanded word). The pipeline tput routing predicate
/// (tput_inline_stage) reads the same registered form family
/// through this table: its set is the tput entries.
pub(crate) const COMSUB_FRONT: &[(&str, ComsubFrontSlot)] = &[
    ("/bin/tput", ComsubFrontSlot::Tput),
    ("/bin/tty", ComsubFrontSlot::Tty),
    ("/usr/bin/tput", ComsubFrontSlot::Tput),
    ("/usr/bin/tty", ComsubFrontSlot::Tty),
    ("tput", ComsubFrontSlot::Tput),
    ("tty", ComsubFrontSlot::Tty),
];

/// The front-face slot for `word` (registry ComsubFront
/// projection).
pub(crate) fn comsub_front_slot(word: &str) -> Option<ComsubFrontSlot> {
    dispatch_slot(COMSUB_FRONT, word)
}
