//! The single command-name registry (rubash#2036, slice S1: data only).
//!
//! Every place the engine claims a command name — the four dispatch
//! tables, the hidden fast paths, the whole-command emulation layer,
//! the pipeline stage arms and timed models, the three command-
//! substitution evaluators, the external shortcuts and the Windows
//! display bridge — is recorded here, one row per name, with the field
//! set designed by the #2036 audit (REPORT §6.2): class, per-entry
//! implementations, admission predicate, the two-axis stand-down
//! policy, function-shadow rule, `enable -n` handling, introspection
//! reporting, cfg gating, hash recording, slash forms, and the
//! synchronization reference (the WinuxCmd OPTION table row or GNU
//! manual section the row must stay in sync with).
//!
//! **S1 was data-first and changed no behavior.** S2 lands the
//! first consumers: the introspection faces (the `type`/`command -v`
//! describe path, `compgen -b`, the `enable` lists and validation,
//! the completion builtin/keyword/helptopic candidates, and the
//! fallback describe lists in builtins/type.rs and builtins/command.rs)
//! project their name lists from this table, and the describe path
//! reads the per-row `introspection` projection — including the S2
//! disclosure ruling for claimed names (`Introspection::Emulated`).
//! S3 projects the four simple-command dispatch tables (audit
//! M3–M6) onto the registry: the typed slot tables at the bottom of
//! this module are each entry's claim set, pinned against the rows
//! by the consistency tests, and the four dispatch functions match
//! on slots with their historical bodies and arm order (including
//! the late table's function-guard position) unchanged.
//! S4 projects the pipeline and comsub faces the same way —
//! PIPELINE_STAGE / PIPELINE_PRECHECK / PIPELINE_STANDIN /
//! TIMED_PRODUCER / TIMED_CONSUMER / TIMED_FOLLOWUP for
//! pipeline_exec, COMSUB_WORD for command_substitution,
//! COMSUB_TIMED / COMSUB_HEREDOC for
//! command_substitution_pipelines, COMSUB_FRONT for
//! command_substitution_values — and sinks the stand-down field per
//! face: an ImplRef may now carry its own StandDown when the face's
//! measured rule diverges from the row's (the four adjudicated
//! cells: pipeline cat, comsub basename, timed-consumer sleep, the
//! mktemp word arm). No stand_down value changes anywhere in S4;
//! the per-face records state the rules the code already follows.
//! KD-5 (tput's HashRecord::Separate) is dispositioned on that
//! variant below: Separate stays.
//! The consistency tests at the bottom of this file pin the table
//! against the live code (the name predicates, the projected lists,
//! and literal scans of the scattered claim sites), so a claim added
//! or dropped anywhere in the engine fails here until the registry
//! is updated — the registry is the ledger, the code is still the
//! truth it describes.
//!
//! Performance contract (audit §5, C1/C2): the table is a `const`
//! slice of plain data — no runtime registration, no locks, no hash
//! maps. When consumers land, a lookup stays a single static table
//! scan at most; the read-only accessor below is not on any hot path
//! in this slice.
//!
//! Stand-down two-axis policy (audit §1.9/§4): `resolvable` records
//! what the face does when the name resolves on PATH — the measured
//! headline of the audit is that almost every face *replaces* the
//! resolved body instead of yielding to it; `unresolvable` records
//! what happens when it does not resolve — the standard predicate
//! (`emulated_external_stands_down`) fails closed to a real spawn and
//! its 127. The policy value `Yield` (real body wins when resolvable)
//! is used by exactly one row — `sleep`, since the user ruling of
//! 2026-11-14 (rubash#3488, decision (a)): on unix its
//! simple-command face stands down, so a parseable sleep runs as a
//! real spawned child instead of an in-process simulation. Since S4
//! it is also used by exactly one face — the pipeline cat face,
//! whose net policy is set by the concurrent direct-spawn planner
//! ahead of the arm (see the cat row).
//! `ScriptYield` (real body wins when the resolution is a script)
//! is used by exactly two rows — the identity tools `uname`/`arch`,
//! adjudicated by rubash#2104 and consumed through
//! `Executor::registered_stand_down`. The non-standard cells are
//! flagged on their rows and, since S4, in the per-face StandDown
//! records: the pipeline sed arm's inverted recheck (row level),
//! the comsub basename arm's unchecked cell (audit B1), the
//! timed-consumer sleep model's unchecked cell (KD-4), and the
//! mktemp word arm's shape-only admission (S3 §3.1/§5.4).

mod dispatch_slots;
mod entries;
pub(crate) use entries::COMMAND_REGISTRY;

pub(crate) use dispatch_slots::{
    cmd_late_dispatch_slot, cmd_primary_dispatch_slot, comsub_front_slot, comsub_heredoc_slot,
    comsub_timed_slot, comsub_word_slot, late_dispatch_slot, pipeline_precheck_claims,
    pipeline_stage_slot, pipeline_standin_claims, primary_dispatch_slot, timed_consumer_slot,
    timed_followup_claims, timed_producer_slot, CmdPrimarySlot, ComsubFrontSlot, ComsubHeredocSlot,
    ComsubTimedSlot, ComsubWordSlot, LateSlot, PipelineSlot, PrimarySlot, TimedConsumerSlot,
    TimedProducerSlot,
};
#[cfg(test)]
pub(crate) use dispatch_slots::{
    CMD_LATE_DISPATCH, CMD_PRIMARY_DISPATCH, COMSUB_FRONT, COMSUB_HEREDOC, COMSUB_TIMED,
    COMSUB_WORD, LATE_DISPATCH, PIPELINE_PRECHECK, PIPELINE_STAGE, PIPELINE_STANDIN,
    PRIMARY_DISPATCH, TIMED_CONSUMER, TIMED_FOLLOWUP, TIMED_PRODUCER,
};

/// Which family claims the name (audit §6.2 `class`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimClass {
    /// A real shell builtin (BUILTIN_NAMES).
    Builtin,
    /// Hidden late builtin: identity/console tools claimed after the
    /// function guard, introspected as external (#154).
    HiddenFastpath,
    /// Fast path in the primary/late dispatch (sleep, dirname,
    /// basename).
    Fastpath,
    /// Whole-command emulation of an external program
    /// (external_file_builtins layer and friends).
    EmulatedExternal,
    /// Claimed only as a pipeline stage / stand-in.
    PipelineOnly,
    /// Claimed only inside command substitution.
    ComsubOnly,
    /// A grammar keyword.
    Keyword,
    /// An external-command shortcut that is not table-driven
    /// (external_inner::handle_external_shortcuts).
    Shortcut,
    /// The Windows display bridge: answers `type`/`command -v`,
    /// never executes.
    DisplayBridge,
}

/// An entry point that can claim a name (audit §6.2 `impl` keys, plus
/// the timed-model and follow-up faces the audit maps at M13/M14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Simple-command dispatch, primary table.
    SimpPrimary,
    /// Simple-command dispatch, late table.
    SimpLate,
    /// `command`-prefix dispatch, primary table.
    CmdPrimary,
    /// `command`-prefix dispatch, late table.
    CmdLate,
    /// The whole-command emulation layer (external_file_builtins).
    ExternalFile,
    /// Pipeline stage arm (execute_pipeline_stage_inner).
    PipelineStage,
    /// Concurrent-pipeline spawn stand-in (sentinel program name).
    PipelineStandIn,
    /// Timed pipeline producer model ((sleep N; echo x) | ...).
    TimedProducer,
    /// Timed pipeline consumer model (... | read -t).
    TimedConsumer,
    /// Timed follow-up stream classification (timed_followup_keeps_stream).
    TimedFollowup,
    /// Word-level trivial command-substitution evaluator.
    ComsubWord,
    /// Timed command-substitution evaluator.
    ComsubTimed,
    /// Heredoc command-substitution producer.
    ComsubHeredoc,
    /// External command-substitution front face (values evaluator:
    /// stdio special cases, whitelist arms, decline markers).
    ComsubFront,
    /// external_inner::handle_external_shortcuts.
    ExternalShortcut,
    /// Windows display bridge in lookup_paths.
    DisplayBridge,
}

/// One implementation of a name at one entry point: the entry plus a
/// source pointer naming the owning code (file/function level), so a
/// reader can find the implementation from the registry alone.
///
/// `stand_down` is the S4 per-face sink (audit §6.2's field set, S3
/// REPORT §3.2/§5.4): `None` means the face follows the row's
/// StandDown; `Some` records the face's own measured two-axis rule
/// for the adjudicated cells where it diverges from the row. The
/// consistency tests pin the exact set of faces carrying an override
/// so a new per-face divergence cannot land silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImplRef {
    pub entry: Entry,
    pub impl_id: &'static str,
    pub stand_down: Option<StandDown>,
}

impl ImplRef {
    pub(crate) const fn new(entry: Entry, impl_id: &'static str) -> Self {
        Self {
            entry,
            impl_id,
            stand_down: None,
        }
    }

    /// Attach this face's own stand-down record (see the field doc).
    pub(crate) const fn with_stand_down(self, stand_down: StandDown) -> Self {
        Self {
            entry: self.entry,
            impl_id: self.impl_id,
            stand_down: Some(stand_down),
        }
    }
}

/// Admission predicate id (audit §6.2 `admission`): which shapes the
/// face agrees to answer before it declines to the next layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    /// No admission restriction of its own (the builtin itself, or an
    /// emulation whose per-shape declines live inside the impl).
    Full,
    /// Never admitted (display bridge rows).
    None,
    /// `simple_path_tool_operands`: any `-x` shaped operand declines.
    SimplePathOperands,
    /// The shared `parse_cat_argv` option face.
    CatArgv,
    /// `apply_simple_sed_args`-answerable shapes only.
    SedSimple,
    /// The two tty shapes (-s / bare non-tty run).
    TtyTwoShape,
    /// Only the -p family (rubash#1636 narrowing).
    MkdirPOnly,
    /// The (TERM, capability) whitelist in tput_emulation.
    TputWhitelist,
    /// A parseable total duration (builtins/sleep.rs can_execute_fast_path).
    SleepDuration,
    /// `parse_head_line_count` line-count shapes only.
    HeadLineCount,
    /// `[-cinvq] [--] PATTERN`, stdin only, no regex metacharacters.
    GrepSimpleFlags,
    /// Exactly one of -c/-l/-w, or no operands.
    WcSingleFlag,
    /// Two pure set operands (or the newline special shape).
    TrTwoSets,
}

/// What a face does when the name RESOLVES on PATH (audit §4: the
/// measured default is replacement, not yielding).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvablePolicy {
    /// The emulation answers, replacing the resolved body.
    Replace,
    /// The real body wins. Exactly one row uses this — `sleep`,
    /// since the user ruling of 2026-11-14 (rubash#3488, decision
    /// (a)); since S4 exactly one face also carries it as a per-face
    /// record: the pipeline cat face (the concurrent planner, not
    /// the arm, yields). The consistency tests pin the exact row
    /// set and the exact per-face set so either can only change
    /// deliberately.
    Yield,
    /// The real body wins when the resolution is a script (a `#!`
    /// file); a native-image resolution is still replaced. Ruled for
    /// the identity tools by rubash#2104: GNU has no `uname`/`arch`
    /// builtin, so a PATH-placed script (nvm's mock `uname` is the
    /// field case) is the user's program and must run, while the
    /// synced native body the persona stands in for keeps the
    /// in-process answer (the #154 identity design and the #130
    /// spawn-cost rationale are untouched). The consistency tests
    /// pin the row set carrying this value.
    ScriptYield,
    /// The pipeline sed arm: answers only when the name is
    /// hash-resolved but the PATH walk misses (an inverted recheck
    /// layered on the fail-closed pre-check).
    InvertedSed,
    /// The spawn stand-in: answers only for a hash-resolved name the
    /// PATH walk cannot see, via a sentinel program name.
    HashStandin,
    /// The face never consults resolution (builtins, keywords,
    /// content shortcuts, the display bridge).
    NotApplicable,
}

/// What a face does when the name does NOT resolve on PATH.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnresolvablePolicy {
    /// Consults `emulated_external_stands_down` and falls through to
    /// a real spawn (which reports 127) — the standard predicate.
    FailClosed,
    /// Never consults the predicate: the face answers even when the
    /// name is unresolvable. No row uses this; since S4 exactly
    /// three faces carry it as per-face records (comsub basename —
    /// audit B1, the timed-consumer sleep model — KD-4, and the
    /// mktemp word arm), pinned by the consistency tests.
    Unchecked,
    /// The face never consults resolution.
    NotApplicable,
}

/// The two-axis stand-down policy (audit §6.2 `stand_down`). A row
/// carries the policy of its principal face; a face whose measured
/// rule diverges carries its own value on its ImplRef (S4 per-face
/// sink — see ImplRef::stand_down).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StandDown {
    pub resolvable: ResolvablePolicy,
    pub unresolvable: UnresolvablePolicy,
}

impl StandDown {
    pub(crate) const fn new(
        resolvable: ResolvablePolicy,
        unresolvable: UnresolvablePolicy,
    ) -> Self {
        Self {
            resolvable,
            unresolvable,
        }
    }
}

/// Whether a shell function may shadow the name (audit §6.2
/// `function_shadow`, §6.3 R1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FunctionShadow {
    /// Functions win over this face (the GNU shape for non-special
    /// builtins and for every external face).
    Allow,
    /// POSIX special builtins block function shadowing in POSIX mode
    /// (is_posix_special_builtin, M7).
    PosixSpecialBlock,
    /// Keywords cannot be function names at all.
    NotApplicable,
}

/// How `enable -n` interacts with the name (audit §6.2 `enable_n`,
/// §6.3 R4: the checks are hand-written per dispatch arm today; the
/// per-arm equivalence pins are S3 work).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnableN {
    /// A true builtin: `enable -n` disables it and dispatch honors
    /// the disabled set.
    Respected,
    /// Not a builtin: `enable` refuses the name outright.
    NotApplicable,
}

/// What introspection reports for the name (audit §6.2
/// `introspection`, §1.8): `type`, `command -v`/`-V`, `compgen -b`,
/// `enable -a`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Introspection {
    /// Reported as a shell builtin.
    Builtin,
    /// Disclosed as an in-process emulation of the resolved PATH body
    /// (#2036 S2 ruling, reversing the S1-era zero-disclosure
    /// contract): while the row's simple-command claim is live — the
    /// name resolves and the face's gates are on — `type` prints
    /// "X is a shell emulation of <path>", `type -t` prints
    /// `emulation`, `command -V` prints the same sentence and
    /// `command -v` the bare name. When the claim stands down, the
    /// plain file answer (or not-found) returns, exactly as dispatch
    /// behaves. Whether an emulated execution also writes a hash-table
    /// resolution record is the separate `hash_record` field.
    ///
    /// #2514 adjudication (2026-11-02): the describe-face disclosure
    /// above is the Windows product face only. Off Windows the
    /// describe faces follow GNU `describe_command`
    /// (builtins/type.def:211) exactly — a resolved name is reported
    /// as its PATH file, an unresolvable one as not found — because
    /// off Windows a resolution is a genuine OS file, not the
    /// product's own applet bundle. The projection value itself (and
    /// this row set) is unchanged; only the describe consumer gates
    /// the disclosure by platform (type_describe.rs).
    Emulated,
    /// Reported as the PATH file (or not found): the row's claims are
    /// shape-scoped (pipeline stage / command substitution only) or
    /// display-only, so the simple-command question honestly gets the
    /// file answer.
    External,
    /// Reported as a shell keyword.
    Keyword,
}

/// Platform / host gating of the row's claims (audit §6.2 `cfg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CfgGate {
    /// Claimed on every platform.
    AllPlatforms,
    /// `#[cfg(windows)]` faces only.
    WindowsOnly,
    /// The simple-command face is gated by the host flag
    /// `external_file_builtins_enabled` (Executor::set_external_file_builtins_enabled);
    /// since rubash#2066 the pipeline stage arms of the same names are
    /// gated by it too (the comsub faces are not).
    HostFlagExternalFileBuiltins,
}

/// Whether an emulated execution records a hash-table resolution
/// (audit §6.2 `hash_record`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HashRecord {
    /// Recorded via the layer's hash set (external_file_builtins).
    Yes,
    /// Not recorded.
    No,
    /// Recorded through a name-specific path outside the layer's set
    /// (tput's record_tput_resolution — the two lists in the layer
    /// have already diverged on exactly this, audit §1.4).
    ///
    /// KD-5 disposition (S4): **Separate stays.** The route records
    /// find_user_command's resolution under the same guards as the
    /// layer's block (slash-free name, hashall, temp-PATH
    /// suppression) from exactly the two faces that can
    /// answer tput in-process — the ExternalFile arm and the
    /// PipelineStage arm — and only for ADMITTED invocations. Folding
    /// tput into the layer's `emulated` set would move the record to
    /// the layer's pre-dispatch point, i.e. record non-admitted
    /// invocations too: a behavior change, outside any projection
    /// slice. The ComsubFront face records nothing (its own comment
    /// notes the parity with the tty front arm). The consistency
    /// tests pin tput as the unique Separate row and pin the route's
    /// definition + both call sites.
    Separate,
    /// Recorded by the fast-path dispatch faces themselves
    /// (execution_misc::record_fastpath_command_resolution) under the
    /// same guards as the layer's block — sleep / dirname / basename
    /// answer simple commands in-process, so the resolution GNU's
    /// locate would have hashed is recorded at the answering face
    /// (rubash#2736). The timed faces of sleep are semantic models,
    /// not dispatch (KD-4), and record nothing; the basename comsub
    /// word arm likewise answers inside a substitution and records
    /// nothing.
    Fastpath,
}

/// What a slash-prefixed form of the name does (audit §6.3 R5: the
/// slash dimension must be registered per form, never assumed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlashKind {
    /// The slash form is emulated like the bare name.
    Emulated,
    /// The slash form is renamed and redirected to the true builtin
    /// (GNU would execve the real body — an escape-contract wart the
    /// audit flags at §2.1).
    ///
    /// Escape contract (measured + adjudicated in S6, 2026-10-29;
    /// existence gate landed by issue #2093; full text in
    /// docs/builtins.md §4.3): the redirect claims ONLY the six exact
    /// spellings (/bin and /usr/bin of echo, printf, pwd) — any other
    /// slash spelling execs the named file literally, exactly like GNU.
    /// The claimed spellings answer with BUILTIN semantics only while
    /// the shell path layer translates the spelling to no existing,
    /// executable literal file (path.rs `literal_executable_file`, the
    /// literal probe of find_user_command's slash branch WITHOUT the
    /// Windows basename-PATH fallbacks); when that file exists the
    /// faces decline and the file answers, like GNU findcmd.c:383-385
    /// execve'ing a slash-bearing word verbatim. On hosts where the
    /// spellings name no file (the Windows no-/bin default) the
    /// observable deltas against a would-be file are moot and the
    /// layer is what makes /bin/echo-shaped scripts run at all.
    /// Gating is asymmetric by mechanism: printf/pwd ride the
    /// external-file-builtins host flag (this layer), the echo form
    /// rides the external-shortcut face and does not.
    RedirectToBuiltin,
}

/// One slash-prefixed form of a name and its semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SlashForm {
    pub form: &'static str,
    pub kind: SlashKind,
}

impl SlashForm {
    pub(crate) const fn new(form: &'static str, kind: SlashKind) -> Self {
        Self { form, kind }
    }
}

/// One registry row: everything the engine claims about one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CommandRow {
    pub name: &'static str,
    pub class: ClaimClass,
    pub impls: &'static [ImplRef],
    pub admission: Admission,
    pub stand_down: StandDown,
    pub function_shadow: FunctionShadow,
    pub enable_n: EnableN,
    pub introspection: Introspection,
    pub cfg: CfgGate,
    pub hash_record: HashRecord,
    pub slash_forms: &'static [SlashForm],
    /// The reference surface this row must stay in sync with: the
    /// WinuxCmd OPTION table row or the GNU manual/coreutils section
    /// (audit §6.2 `sync_ref`; sync itself is S5's corpus).
    pub sync_ref: &'static str,
    /// The docs/builtins.md machine block or section that documents
    /// this row, or the gap where it should (audit §6.2 `doc_id`).
    pub doc_id: &'static str,
}

/// Read-only lookup by name (linear scan over const data; not used
/// on any dispatch path in this slice — S2+ consumers call it from
/// introspection-speed contexts only, per audit §5 C1/C2).
pub(crate) fn registry_row(name: &str) -> Option<&'static CommandRow> {
    COMMAND_REGISTRY.iter().find(|row| row.name == name)
}

/// The POSIX special-builtin set, owned by the registry since S2.
///
/// GNU's table is name-based, not a flag on the `.` row: the names in
/// `special_builtins[]` (bash 5.3 `builtins/mkbuiltins.c:148-154`)
/// get the SPECIAL flag wherever they appear (`mkbuiltins.c:819-820`),
/// so `source` — the synonym spelling — is special exactly like `.`.
/// Measured on GNU bash 5.3.20: `enable -s` lists these 16 names, and
/// in POSIX mode `type` reports each as "a special shell builtin"
/// (`builtins/type.def:262-270` looks the class up in the builtin
/// table before functions).
///
/// The executor's execution-side predicate
/// (`support_names::is_posix_special_builtin`) names the same 16 —
/// KD-2 closed on the execution side in S3 (the predicate gained
/// `source`; the registry row's function-shadow rule and the
/// consistency pins below moved with it).
pub(crate) const SPECIAL_BUILTINS: &[&str] = &[
    ".", ":", "break", "continue", "eval", "exec", "exit", "export", "readonly", "return", "set",
    "shift", "source", "times", "trap", "unset",
];

/// Whether `name` is a POSIX special builtin (registry projection;
/// the introspection faces read this set, the execution side reads
/// `support_names::is_posix_special_builtin` — the same 16 names
/// since S3, pinned equal by the consistency tests).
pub(crate) fn is_special_builtin(name: &str) -> bool {
    SPECIAL_BUILTINS.contains(&name)
}

/// The builtin name list every introspection face projects (registry
/// rows whose introspection answer is Builtin), in registry order —
/// the order BUILTIN_NAMES, the old complete.rs SHELL_BUILTINS and
/// the old enable.rs ALL_BUILTINS all agreed on. Since rubash#3951
/// the projection is GNU's 61 names exactly: `env` is an emulated
/// external, not a builtin row.
pub(crate) fn introspection_builtin_names() -> Vec<&'static str> {
    COMMAND_REGISTRY
        .iter()
        .filter(|row| row.introspection == Introspection::Builtin)
        .map(|row| row.name)
        .collect()
}

/// Whether `name` belongs to the introspection builtin set — the
/// compiled registry rows plus any builtin loaded at runtime with
/// `enable -f` (GNU's `shell_builtins` table contains both,
/// `builtins/enable.def:449-466`).
pub(crate) fn is_introspection_builtin(name: &str) -> bool {
    is_static_introspection_builtin(name) || crate::builtins::dynamic::is_loaded(name)
}

/// The compiled-registry half of `is_introspection_builtin`, used by
/// the `enable` listing so a loadable builtin that shadows a static
/// name does not print the same row twice.
pub(crate) fn is_static_introspection_builtin(name: &str) -> bool {
    registry_row(name).is_some_and(|row| row.introspection == Introspection::Builtin)
}

/// The shell keyword list the completion faces project (registry
/// rows of class Keyword), in registry order.
pub(crate) fn introspection_keyword_names() -> Vec<&'static str> {
    COMMAND_REGISTRY
        .iter()
        .filter(|row| row.class == ClaimClass::Keyword)
        .map(|row| row.name)
        .collect()
}

#[cfg(test)]
mod registry_consistency;
