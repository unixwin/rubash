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

/// Constructor for the uniform true-builtin row: only the name, the
/// dispatch/comsub impl claims and the function-shadow rule vary.
const fn builtin(
    name: &'static str,
    impls: &'static [ImplRef],
    function_shadow: FunctionShadow,
) -> CommandRow {
    CommandRow {
        name,
        class: ClaimClass::Builtin,
        impls,
        admission: Admission::Full,
        stand_down: StandDown::new(
            ResolvablePolicy::NotApplicable,
            UnresolvablePolicy::NotApplicable,
        ),
        function_shadow,
        enable_n: EnableN::Respected,
        introspection: Introspection::Builtin,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU bash 5.3 builtins (builtins/*.def)",
        doc_id: "builtins.md#builtins-list",
    }
}

/// A true builtin whose slash forms redirect back to the builtin
/// (echo/printf/pwd, audit §2.1): same row as `builtin`, plus the
/// registered slash forms.
const fn builtin_redirect(
    name: &'static str,
    impls: &'static [ImplRef],
    function_shadow: FunctionShadow,
    slash_forms: &'static [SlashForm],
) -> CommandRow {
    CommandRow {
        slash_forms,
        ..builtin(name, impls, function_shadow)
    }
}

/// Constructor for the uniform keyword row.
const fn keyword(name: &'static str, impls: &'static [ImplRef]) -> CommandRow {
    CommandRow {
        name,
        class: ClaimClass::Keyword,
        impls,
        admission: Admission::None,
        stand_down: StandDown::new(
            ResolvablePolicy::NotApplicable,
            UnresolvablePolicy::NotApplicable,
        ),
        function_shadow: FunctionShadow::NotApplicable,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Keyword,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU bash 5.3 grammar reserved words (parse.y)",
        doc_id: "n/a",
    }
}

/// The registry. Sorted within each class group; the class groups
/// follow the audit's §1/§2 presentation order. Data provenance: the
/// #2036 audit ledger (measured on master 5ec322cb) re-extracted and
/// adjudicated against master 1a6f9c9a sources by the consistency
/// tests below — where the audit's counts and the code disagreed
/// (keyword count, the second reserved-word table), the code won and
/// the difference is recorded in the S1 report.
pub(crate) const COMMAND_REGISTRY: &[CommandRow] = &[
    // -- true builtins (BUILTIN_NAMES, 61) --
    builtin(".", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage restricted-shell refusal guard")], FunctionShadow::PosixSpecialBlock),
    builtin(":", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm"), ImplRef::new(Entry::TimedProducer, "pipeline_exec::timed_pipeline_step"), ImplRef::new(Entry::TimedFollowup, "pipeline_exec::timed_followup_keeps_stream"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm")], FunctionShadow::PosixSpecialBlock),
    builtin("[", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("alias", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("bg", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("bind", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("break", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("builtin", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("caller", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("cd", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::ComsubWord, "command_substitution cd ...; pwd idiom arm (pair claim with pwd)"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage restricted-shell refusal guard")], FunctionShadow::Allow),
    builtin("command", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage restricted-shell refusal guard (operand slash scan, #804)")], FunctionShadow::Allow),
    builtin("compgen", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("complete", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("compopt", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("continue", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("declare", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("dirs", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("disown", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin_redirect("echo", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm"), ImplRef::new(Entry::TimedProducer, "pipeline_exec::timed_pipeline_step"), ImplRef::new(Entry::TimedFollowup, "pipeline_exec::timed_followup_keeps_stream"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm")], FunctionShadow::Allow, &[SlashForm::new("/bin/echo", SlashKind::RedirectToBuiltin), SlashForm::new("/usr/bin/echo", SlashKind::RedirectToBuiltin)]),
    builtin("enable", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("eval", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("exec", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage restricted-shell refusal guard")], FunctionShadow::PosixSpecialBlock),
    builtin("exit", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("export", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("false", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm"), ImplRef::new(Entry::TimedFollowup, "pipeline_exec::timed_followup_keeps_stream"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm")], FunctionShadow::Allow),
    builtin("fc", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("fg", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("getopts", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("hash", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("help", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("history", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("jobs", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("kill", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::ComsubWord, "command_substitution kill -l arm")], FunctionShadow::Allow),
    builtin("let", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("local", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("logout", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("mapfile", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("popd", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin_redirect("printf", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm"), ImplRef::new(Entry::TimedFollowup, "pipeline_exec::timed_followup_keeps_stream"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm")], FunctionShadow::Allow, &[SlashForm::new("/bin/printf", SlashKind::RedirectToBuiltin), SlashForm::new("/usr/bin/printf", SlashKind::RedirectToBuiltin)]),
    builtin("pushd", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin_redirect("pwd", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm (+ cd ...; pwd idiom)")], FunctionShadow::Allow, &[SlashForm::new("/bin/pwd", SlashKind::RedirectToBuiltin), SlashForm::new("/usr/bin/pwd", SlashKind::RedirectToBuiltin)]),
    builtin("read", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::TimedConsumer, "pipeline_exec::timed_read_consumer_output (the modeled command)")], FunctionShadow::Allow),
    builtin("readarray", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("readonly", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("return", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("set", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("shift", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("shopt", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("source", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage restricted-shell refusal guard")], FunctionShadow::PosixSpecialBlock),
    builtin("suspend", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("test", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    builtin("times", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::PosixSpecialBlock),
    builtin("trap", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm (EXIT-install shapes decline to a subshell stage)")], FunctionShadow::PosixSpecialBlock),
    builtin("true", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm"), ImplRef::new(Entry::TimedProducer, "pipeline_exec::timed_pipeline_step"), ImplRef::new(Entry::TimedFollowup, "pipeline_exec::timed_followup_keeps_stream"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm")], FunctionShadow::Allow),
    builtin("type", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late"), ImplRef::new(Entry::ComsubWord, "command_substitution type -t arm")], FunctionShadow::Allow),
    builtin("typeset", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("ulimit", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm (real builtin impl)")], FunctionShadow::Allow),
    builtin("umask", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm (real builtin impl)")], FunctionShadow::Allow),
    builtin("unalias", &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::Allow),
    builtin("unset", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdPrimary, "command_no_alias")], FunctionShadow::PosixSpecialBlock),
    builtin("wait", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late"), ImplRef::new(Entry::CmdLate, "command_no_alias_late")], FunctionShadow::Allow),
    // -- grammar keywords (is_shell_keyword, 23) --
    keyword("if", &[]),
    keyword("then", &[]),
    keyword("else", &[]),
    keyword("elif", &[]),
    keyword("fi", &[]),
    keyword("case", &[]),
    keyword("esac", &[]),
    keyword("for", &[]),
    keyword("select", &[]),
    keyword("while", &[]),
    keyword("until", &[]),
    keyword("do", &[]),
    keyword("done", &[]),
    keyword("in", &[]),
    keyword("function", &[]),
    keyword("time", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late (time-prefix pipeline arm)")]),
    keyword("{", &[]),
    keyword("}", &[]),
    keyword("!", &[]),
    keyword("[[", &[ImplRef::new(Entry::SimpLate, "command_dispatch_late (conditional command)")]),
    keyword("]]", &[]),
    keyword("coproc", &[]),
    // -- hidden fast-path: identity / console tools (#154) --
    // rubash#2104 adjudication: the identity rows' resolvable axis is
    // ScriptYield — a PATH resolution landing on a script runs that
    // script (GNU has no uname/arch builtin; nvm's mock `uname` is
    // the field case), a native-image resolution keeps the persona
    // answer, and the unresolvable axis stays FailClosed (#1545).
    // The dispatch arms consult this row through
    // Executor::registered_stand_down, never a per-name check.
    CommandRow {
        name: "uname",
        class: ClaimClass::HiddenFastpath,
        impls: &[ImplRef::new(Entry::SimpLate, "command_dispatch_late -> printf_path_builtins::execute_identity_tool (builtins/uname.rs)"), ImplRef::new(Entry::CmdLate, "command_no_alias_late -> printf_path_builtins::execute_identity_tool")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::ScriptYield, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "WinuxCmd uname OPTION table; GNU coreutils 9.4 uname",
        doc_id: "builtins.md#fastpath-list",
    },
    CommandRow {
        name: "arch",
        class: ClaimClass::HiddenFastpath,
        impls: &[ImplRef::new(Entry::SimpLate, "command_dispatch_late -> printf_path_builtins::execute_identity_tool (builtins/uname.rs)"), ImplRef::new(Entry::CmdLate, "command_no_alias_late -> printf_path_builtins::execute_identity_tool")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::ScriptYield, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "WinuxCmd arch OPTION table; GNU coreutils 9.4 arch",
        doc_id: "builtins.md#fastpath-list",
    },
    CommandRow {
        name: "stty",
        class: ClaimClass::HiddenFastpath,
        impls: &[ImplRef::new(Entry::SimpLate, "command_dispatch_late -> printf_path_builtins::execute_console_mode_tool (builtins/stty.rs)"), ImplRef::new(Entry::CmdLate, "command_no_alias_late -> printf_path_builtins::execute_console_mode_tool")],
        admission: Admission::Full,
        // The Yield evaluation cell (S3) is CLOSED as keep-Replace:
        // user ruling 2026-10-29 — stty stays the engine builtin for
        // now; re-evaluate only if real problems surface. The S6
        // registration of that decision lives here and in
        // docs/builtins.md's fastpath table.
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "WinuxCmd stty OPTION table; GNU coreutils 9.4 stty",
        doc_id: "builtins.md#fastpath-list",
    },
    // -- fast paths: sleep / dirname / basename --
    CommandRow {
        name: "sleep",
        class: ClaimClass::Fastpath,
        impls: &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary -> builtins/sleep.rs (interruptible virtual-child wait)"), ImplRef::new(Entry::TimedProducer, "pipeline_exec::timed_pipeline_step (stand-down checked)").with_stand_down(StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed)), ImplRef::new(Entry::TimedConsumer, "pipeline_exec::timed_read_consumer_output. Per-face stand_down (KD-4, S3 §3.2-c, S4 sink): the consumer model NEVER consults the stand-down predicate — its sleep is a modeled delay inside the read -t consumer body, not a resolution claim — so it answers for an unresolvable sleep exactly as for a resolvable one (Unchecked). The producer face (TimedProducer) checks the predicate and declines (per-face record (Replace, FailClosed) on its ImplRef, registered by rubash#3488 when the row flipped to Yield). This producer-checks/consumer-doesn't split is a model-only divergence, KEPT deliberately: the timed entries are semantic models, not dispatch (audit R6), and making the consumer consult resolution would mistranslate 'unresolvable' into a timing verdict").with_stand_down(StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::Unchecked)), ImplRef::new(Entry::TimedFollowup, "pipeline_exec::timed_followup_keeps_stream")],
        admission: Admission::SleepDuration,
        // Row policy = the simple-command face. FLIPPED from
        // Replace to Yield by user ruling 2026-11-14 (rubash#3488,
        // decision (a)): on unix the face stands down for every
        // parseable form, so sleep runs as a real spawned child —
        // the in-process simulation has no process identity
        // (rubash#2995), so a process-tree supervisor (the bats
        // timeout killer is the field case) finds no child to kill
        // and the run lasts the whole sleep. This overturns the
        // #2036 fastpath axis for sleep. The Yield value is
        // consumed by the simple-command face only under cfg!(unix);
        // the non-unix face keeps the in-process body, and the
        // unresolvable axis is unchanged (FailClosed). The timed
        // faces are semantic models, not dispatch (audit R6), and
        // keep their measured rules: the consumer model diverges
        // (it never consults the predicate, audit §1.5) and the
        // producer model consults only the fail-closed predicate —
        // both carry their own per-face records on their ImplRefs
        // above (KD-4 for the consumer, adjudicated in S4:
        // model-only divergence, kept; #3488 for the producer,
        // registered so the ledger stays truthful now that the row
        // policy no longer describes it).
        stand_down: StandDown::new(ResolvablePolicy::Yield, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::Fastpath,
        slash_forms: &[],
        sync_ref: "WinuxCmd sleep NUMBER[SUFFIX]...; GNU coreutils 9.4 sleep",
        doc_id: "builtins.md#fastpath-list",
    },
    CommandRow {
        name: "dirname",
        class: ClaimClass::Fastpath,
        impls: &[ImplRef::new(Entry::SimpLate, "command_dispatch_late -> printf_path_builtins (simple_path_tool_operands)"), ImplRef::new(Entry::CmdLate, "command_no_alias_late -> printf_path_builtins (simple_path_tool_operands)")],
        admission: Admission::SimplePathOperands,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::Fastpath,
        slash_forms: &[],
        sync_ref: "WinuxCmd dirname OPTION table; GNU coreutils 9.4 dirname",
        doc_id: "builtins.md#fastpath-list",
    },
    CommandRow {
        name: "basename",
        class: ClaimClass::Fastpath,
        impls: &[ImplRef::new(Entry::SimpLate, "command_dispatch_late -> printf_path_builtins (simple_path_tool_operands, <=2 operands)"), ImplRef::new(Entry::CmdLate, "command_no_alias_late -> printf_path_builtins (simple_path_tool_operands)"), ImplRef::new(Entry::ComsubWord, "command_substitution word arm (independent impl; no operand cap; stand-down NOT checked). Per-face stand_down (KD-3, audit B1, S4 sink): Replace/Unchecked — the arm answers on word shape alone. Registration only: the ruled change of the unresolvable axis to FailClosed lands in S5 with #2043/#2046, NOT in this projection slice").with_stand_down(StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::Unchecked))],
        admission: Admission::SimplePathOperands,
        // Row policy = the simple/command faces. The comsub word arm's
        // own rule (Replace/Unchecked, audit B1) is recorded per-face
        // on its ImplRef (S4 sink); its FailClosed change is S5's.
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::Fastpath,
        slash_forms: &[],
        sync_ref: "WinuxCmd basename OPTION table; GNU coreutils 9.4 basename",
        doc_id: "builtins.md#fastpath-list",
    },
    // -- whole-command emulation: external_file_builtins layer --
    CommandRow {
        name: "cat",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins (parse_cat_argv, shared with the pipeline arm)"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm (shared parse_cat_argv). Per-face stand_down is the FACE's net rule (S3 §3.2-a, S4 sink): ahead of the sequential stage executor, the concurrent direct-spawn planner (concurrent_external_stage_spec) claims any member whose head resolves via find_user_command and spawns the candidate directly, format-blind — a resolvable candidate therefore RUNS at this face, whether it is an ELF image or a #! script (Yield); the arm below is Replace and governs only planner-declined members (measured on master 03ae580d: forced-sequential shapes answer in-process for both candidate shapes). The simple-command face has no planner: it replaces both shapes (row policy). Unresolvable declines through the pre-check to a real spawn (FailClosed)").with_stand_down(StandDown::new(ResolvablePolicy::Yield, UnresolvablePolicy::FailClosed)), ImplRef::new(Entry::ComsubWord, "command_substitution word arm (file operands only, stand-down checked)"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm (stand-down checked)"), ImplRef::new(Entry::ComsubHeredoc, "command_substitution_pipelines heredoc producer (stand-down checked)"), ImplRef::new(Entry::ExternalShortcut, "external_inner::handle_external_shortcuts (hash/checkhash special case)"), ImplRef::new(Entry::DisplayBridge, "lookup_paths display bridge (windows; type/command -v only, never executes)")],
        admission: Admission::CatArgv,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        // The host flag gates the simple-command face and, since
        // rubash#2066, the pipeline stage arm; the comsub faces are
        // not flag-gated (audit §1.4/§1.5/§1.6).
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[SlashForm::new("/bin/cat", SlashKind::Emulated), SlashForm::new("/usr/bin/cat", SlashKind::Emulated)],
        sync_ref: "WinuxCmd cat getopt table; GNU coreutils 9.4 cat",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "chmod",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_chmod")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd chmod OPTION table; GNU coreutils 9.4 chmod",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "cp",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_cp")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd cp OPTION table; GNU coreutils 9.4 cp",
        doc_id: "builtins.md §4.1",
    },
    // rubash#3951: `env` is NOT a builtin — GNU bash has no `env`
    // builtin (no builtins/env.def; env is a coreutils program).
    // The row was `builtin(...)` until #3951 (the #2036 S2/KD-1
    // unified projection, completed by the #2581 dispatch arm);
    // the issue showed the registration leaking into every builtin
    // face (`compgen -A builtin` / `-A enabled`, `enable -n`,
    // `builtin env`, `hash -t`) while execution already treated
    // env as external. The in-process coreutils-env implementation
    // (external_inner::execute_env_command) stays: it is the only
    // env on platforms without /usr/bin/env, and the simple-command
    // face answers with it unconditionally — resolvable axis
    // Replace (the emulation replaces the resolved /usr/bin/env),
    // unresolvable axis NotApplicable (the face never consults
    // resolution). Unlike its neighbours here it is NOT gated by
    // the external-file-builtins host flag and records no hash
    // entry: the emulation lives in external_inner, not the layer.
    CommandRow {
        name: "env",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::SimpPrimary, "command_dispatch_primary -> external_inner::execute_env_command")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::NotApplicable),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 env; WinuxCmd env OPTION table",
        doc_id: "builtins.md §3",
    },
    CommandRow {
        name: "mkdir",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_mkdir")],
        admission: Admission::MkdirPOnly,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd mkdir OPTION table; GNU coreutils 9.4 mkdir",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "mkfifo",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_mkfifo")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd mkfifo OPTION table; GNU coreutils 9.4 mkfifo",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "rm",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_rm")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd rm OPTION table; GNU coreutils 9.4 rm",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "rmdir",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_rmdir")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd rmdir OPTION table; GNU coreutils 9.4 rmdir",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "sed",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_sed (stdin shapes only)"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm (inverted recheck: yields when find_user_command hits)")],
        admission: Admission::SedSimple,
        // Two-layer policy (audit §1.5): the stage pre-check is the
        // ordinary fail-closed gate; the arm then INVERTS — it answers
        // only when the name is hash-resolved but the PATH walk misses.
        // S4 must adjudicate this cell explicitly.
        stand_down: StandDown::new(ResolvablePolicy::InvertedSed, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd sed [OPTION]...; GNU sed (coreutils 9.4 differential set)",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "touch",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_touch (gnulib getopt emulation)")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[],
        sync_ref: "WinuxCmd touch OPTION table; GNU coreutils 9.4 touch",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "tty",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_tty"), ImplRef::new(Entry::ComsubTimed, "command_substitution_pipelines timed arm (stand-down checked)"), ImplRef::new(Entry::ComsubFront, "command_substitution_values stdio special case (records no hash entry)")],
        admission: Admission::TtyTwoShape,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::HostFlagExternalFileBuiltins,
        hash_record: HashRecord::Yes,
        slash_forms: &[SlashForm::new("/bin/tty", SlashKind::Emulated), SlashForm::new("/usr/bin/tty", SlashKind::Emulated)],
        sync_ref: "WinuxCmd tty [OPTION]...; GNU coreutils 9.4 tty",
        doc_id: "builtins.md §4.1",
    },
    CommandRow {
        name: "tput",
        class: ClaimClass::EmulatedExternal,
        impls: &[ImplRef::new(Entry::ExternalFile, "external_file_builtins::external_tput (windows)"), ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm + tput_inline_stage routing (windows)"), ImplRef::new(Entry::ComsubFront, "command_substitution_values whitelist arm (windows; stand-down NOT checked, admission is the whitelist)")],
        admission: Admission::TputWhitelist,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::Emulated,
        cfg: CfgGate::WindowsOnly,
        // tput records through its own record_tput_resolution, not the
        // layer's hash set (audit §1.4 — the two lists in the layer have
        // already diverged on exactly this name). KD-5 dispositioned in
        // S4: Separate stays (see HashRecord::Separate's doc).
        hash_record: HashRecord::Separate,
        slash_forms: &[SlashForm::new("/bin/tput", SlashKind::Emulated), SlashForm::new("/usr/bin/tput", SlashKind::Emulated)],
        sync_ref: "WinuxCmd tput OPTION table (registration synopsis underreports: -T exists); ncurses tput",
        doc_id: "builtins.md §4.1",
    },
    // -- pipeline-only arms --
    CommandRow {
        name: "grep",
        class: ClaimClass::PipelineOnly,
        impls: &[ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm ([-cinvq] [--] PATTERN, stdin only, no regex metachars)")],
        admission: Admission::GrepSimpleFlags,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 grep (pipeline arm; the WinuxCmd applet is escape-face only)",
        doc_id: "builtins.md#pipeline-fastpath-list",
    },
    CommandRow {
        name: "head",
        class: ClaimClass::PipelineOnly,
        impls: &[ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm (parse_head_line_count shapes)"), ImplRef::new(Entry::PipelineStandIn, "pipeline_exec spawn stand-in (sentinel program name)")],
        admission: Admission::HeadLineCount,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 head (pipeline faces; the WinuxCmd applet is escape-face only)",
        doc_id: "builtins.md#pipeline-fastpath-list",
    },
    CommandRow {
        name: "tr",
        class: ClaimClass::PipelineOnly,
        impls: &[ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm (two pure set operands; carrier-byte face — registration only, impl stays put per audit R3)")],
        admission: Admission::TrTwoSets,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 tr (pipeline arm; the WinuxCmd applet is escape-face only)",
        doc_id: "builtins.md#pipeline-fastpath-list",
    },
    CommandRow {
        name: "wc",
        class: ClaimClass::PipelineOnly,
        impls: &[ImplRef::new(Entry::PipelineStage, "pipeline_exec stage arm (single -c/-l/-w flag or bare; carrier-byte face — registration only per audit R3)"), ImplRef::new(Entry::PipelineStandIn, "pipeline_exec spawn stand-in (sentinel program name)")],
        admission: Admission::WcSingleFlag,
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 wc (pipeline faces; the WinuxCmd applet is escape-face only)",
        doc_id: "builtins.md#pipeline-fastpath-list",
    },
    CommandRow {
        name: "yes",
        class: ClaimClass::PipelineOnly,
        impls: &[ImplRef::new(Entry::PipelineStandIn, "pipeline_exec spawn stand-in (sentinel program name; the only face that claims yes)")],
        admission: Admission::Full,
        // Hash-standin policy (audit §1.5): the stand-in answers only
        // for a name find_user_command's PATH walk cannot see but the
        // hash table resolves — stand_down must be false via the hash
        // leg, never via the walk.
        stand_down: StandDown::new(ResolvablePolicy::HashStandin, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 yes (stand-in face only)",
        doc_id: "builtins.md#pipeline-fastpath-list (stand-in set undocumented — audit gap)",
    },
    // -- comsub-only claims --
    CommandRow {
        name: "mktemp",
        class: ClaimClass::ComsubOnly,
        impls: &[ImplRef::new(Entry::ComsubWord, "command_substitution word arm (in-process file creation). Per-face stand_down (S3 §3.1/§5.4 unexamined cell, S4 sink): the word arm admits on CALL SHAPE alone (-d/-t/template parse + TMPDIR creation) and consults neither emulated_external_stands_down nor the host flag — a resolvable real mktemp does not win inside $() (Replace), and an unresolvable one still gets the in-process answer (Unchecked). The ComsubFront face is the complementary half: it refuses mktemp (two decline markers in command_substitution_values) so this arm, or full execution, owns the body").with_stand_down(StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::Unchecked))],
        admission: Admission::Full,
        // Row policy stays NotApplicable: there is no row-level face —
        // simple commands spawn the real binary, and the one in-process
        // face carries its actual rule per-face on its ImplRef above.
        stand_down: StandDown::new(ResolvablePolicy::NotApplicable, UnresolvablePolicy::NotApplicable),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 mktemp (comsub face only; simple commands spawn the real binary)",
        doc_id: "n/a",
    },
    CommandRow {
        name: "sort",
        class: ClaimClass::ComsubOnly,
        impls: &[ImplRef::new(Entry::ComsubHeredoc, "command_substitution_pipelines heredoc producer [sort, -u] arm (rides the cat gate)")],
        admission: Admission::Full,
        // The arm sits behind the heredoc producer's cat stand-down
        // check, so its effective policy is the cat row's.
        stand_down: StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "GNU coreutils 9.4 sort (-u heredoc face only)",
        doc_id: "n/a",
    },
    // -- external shortcut (not table-driven; registered so the set is enumerable) --
    CommandRow {
        name: "diff",
        class: ClaimClass::Shortcut,
        impls: &[ImplRef::new(Entry::ExternalShortcut, "external_inner::handle_external_shortcuts (two-file, shebang-only difference shortcut)")],
        admission: Admission::Full,
        stand_down: StandDown::new(ResolvablePolicy::NotApplicable, UnresolvablePolicy::NotApplicable),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::AllPlatforms,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "WinuxCmd diff; GNU coreutils 9.4 diff (shortcut face; audit A4)",
        doc_id: "n/a (test-suite compat shortcut)",
    },
    // -- Windows display bridge (never executes; registered for enumerability) --
    CommandRow {
        name: "ls",
        class: ClaimClass::DisplayBridge,
        impls: &[ImplRef::new(Entry::DisplayBridge, "lookup_paths display bridge (windows; type/command -v answer /bin/ls, never executes)")],
        admission: Admission::None,
        stand_down: StandDown::new(ResolvablePolicy::NotApplicable, UnresolvablePolicy::NotApplicable),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::WindowsOnly,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "display bridge only — no execution claim",
        doc_id: "n/a (source-only, lookup_paths.rs)",
    },
    CommandRow {
        name: "mv",
        class: ClaimClass::DisplayBridge,
        impls: &[ImplRef::new(Entry::DisplayBridge, "lookup_paths display bridge (windows; type/command -v answer /usr/bin/mv, never executes)")],
        admission: Admission::None,
        stand_down: StandDown::new(ResolvablePolicy::NotApplicable, UnresolvablePolicy::NotApplicable),
        function_shadow: FunctionShadow::Allow,
        enable_n: EnableN::NotApplicable,
        introspection: Introspection::External,
        cfg: CfgGate::WindowsOnly,
        hash_record: HashRecord::No,
        slash_forms: &[],
        sync_ref: "display bridge only — no execution claim",
        doc_id: "n/a (source-only, lookup_paths.rs)",
    },
];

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

#[cfg(test)]
mod registry_consistency;
