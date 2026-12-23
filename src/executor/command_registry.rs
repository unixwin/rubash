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
mod registry_consistency {
    //! The registry is a ledger of claims the code makes; these tests
    //! re-derive the claim sets from the code itself (callable
    //! predicates, data tables, and literal scans of the claim sites)
    //! and diff them against the registry. The only tolerated
    //! differences are the explicitly listed known drifts, each with
    //! its adjudication slice. Anything else failing here means a
    //! claim was added, dropped, or moved without updating the
    //! registry — update the registry in the same change.

    use super::*;
    use std::collections::BTreeSet;

    const SRC_COMPLETE: &str = include_str!("../builtins/complete/mod.rs");
    const SRC_ENABLE: &str = include_str!("../builtins/enable.rs");
    const SRC_DISPATCH_PRIMARY: &str = include_str!("command_dispatch_primary.rs");
    const SRC_DISPATCH_LATE: &str = include_str!("command_dispatch_late.rs");
    const SRC_NO_ALIAS: &str = include_str!("command_no_alias.rs");
    const SRC_NO_ALIAS_LATE: &str = include_str!("command_no_alias_late.rs");
    const SRC_EXECUTION_MISC: &str = include_str!("execution_misc.rs");
    const SRC_EXTERNAL_FILE: &str = concat!(
        include_str!("external_file_builtins/mod.rs"),
        include_str!("external_file_builtins/cp_rm.rs"),
        include_str!("external_file_builtins/cat_sed_mkfifo/mod.rs"),
        include_str!("external_file_builtins/cat_sed_mkfifo/helpers_and_sed_mkfifo.rs"),
        include_str!("external_file_builtins/options_diag.rs"),
        include_str!("external_file_builtins/cp_node/mod.rs"),
        include_str!("external_file_builtins/cp_node/node_ops.rs"),
        include_str!("external_file_builtins/cp_node/copy_preserve.rs"),
    );
    const SRC_EXTERNAL_INNER: &str = concat!(
        include_str!("external_inner/mod.rs"),
        include_str!("external_inner/fd_setup/mod.rs"),
        include_str!("external_inner/fd_setup/pin_and_anchor.rs"),
        include_str!("external_inner/cwd_anchor.rs"),
        include_str!("external_inner/fd_delivery/mod.rs"),
        include_str!("external_inner/fd_delivery/ambient.rs"),
        include_str!("external_inner/fd_delivery/fd_var.rs"),
        include_str!("external_inner/guards_diag/mod.rs"),
        include_str!("external_inner/guards_diag/sigint_guards.rs"),
        include_str!("external_inner/guards_diag/spawn_diag.rs"),
        include_str!("external_inner/guards_diag/env_command.rs"),
    );
    const SRC_PIPELINE: &str = concat!(
        include_str!("pipeline_exec/mod.rs"),
        include_str!("pipeline_exec/helpers.rs"),
        include_str!("pipeline_exec/stage_exec/word_prepare.rs"),
        include_str!("pipeline_exec/stage_exec/outer.rs"),
        include_str!("pipeline_exec/stage_exec/mod.rs"),
        include_str!("pipeline_exec/stage_exec/stage0_input.rs"),
        include_str!("pipeline_exec/inline_filters.rs"),
    );
    const SRC_COMSUB: &str = concat!(
        include_str!("command_substitution/mod.rs"),
        include_str!("command_substitution/body_scan/mod.rs"),
        include_str!("command_substitution/body_scan/errors_and_helpers.rs"),
        include_str!("command_substitution/layout.rs"),
    );
    const SRC_COMSUB_PIPELINES: &str = concat!(
        include_str!("command_substitution_pipelines/mod.rs"),
        include_str!("command_substitution_pipelines/heredoc_and_timed.rs"),
    );
    const SRC_COMSUB_VALUES: &str = concat!(
        include_str!("command_substitution_values/mod.rs"),
        include_str!("command_substitution_values/segments/mod.rs"),
        include_str!("command_substitution_values/segments/body_and_expand.rs"),
    );
    const SRC_LOOKUP_PATHS: &str = include_str!("lookup_paths.rs");

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn registry_names() -> BTreeSet<String> {
        COMMAND_REGISTRY
            .iter()
            .map(|r| r.name.to_string())
            .collect()
    }

    fn class_rows(class: ClaimClass) -> BTreeSet<String> {
        COMMAND_REGISTRY
            .iter()
            .filter(|r| r.class == class)
            .map(|r| r.name.to_string())
            .collect()
    }

    fn claims(entry: Entry) -> BTreeSet<String> {
        COMMAND_REGISTRY
            .iter()
            .filter(|r| r.impls.iter().any(|i| i.entry == entry))
            .map(|r| r.name.to_string())
            .collect()
    }

    /// Name-shaped string literals in a text fragment: lowercase
    /// command-name characters only (this filters out diagnostics,
    /// format strings with spaces, and option flags).
    fn literals(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'"' {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j] != b'"' {
                    if bytes[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                let lit = &text[start..j.min(bytes.len())];
                if !lit.is_empty()
                    && lit.len() <= 24
                    && lit.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || "./:_![]{}-".contains(c)
                    })
                    && !lit.contains("..")
                    && !lit.starts_with('-')
                    && (!lit.contains('{') || lit == "{")
                    && (!lit.contains('}') || lit == "}")
                {
                    out.insert(lit.to_string());
                }
                i = j;
            }
            i += 1;
        }
        out
    }

    /// The parenthesized block of the `matches!(...)` that contains
    /// `needle`, as literal set.
    fn matches_block_containing(text: &str, needle: &str) -> BTreeSet<String> {
        let at = text.find(needle).expect("needle present");
        let start = text[..at]
            .rfind("matches!(")
            .expect("matches! before needle");
        let open = start + "matches!".len();
        let bytes = text.as_bytes();
        let mut depth = 0i32;
        let mut i = open;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return literals(&text[open..=i]);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        panic!("unbalanced matches! block");
    }

    /// Claim literals of a whole file: match-arm pattern segments
    /// (text before the first `=>` on a line), `matches!(...)` blocks,
    /// `Some("...")` comparisons, and `==`/`!=` string comparisons —
    /// the four shapes the scattered claim sites use.
    fn claim_literals(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for line in text.lines() {
            if let Some(arrow) = line.find("=>") {
                out.extend(literals(&line[..arrow]));
            }
        }
        let mut rest = text;
        while let Some(at) = rest.find("matches!(") {
            let open = at + "matches!".len();
            let bytes = rest.as_bytes();
            let mut depth = 0i32;
            let mut i = open;
            let mut closed = false;
            while i < bytes.len() {
                match bytes[i] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            out.extend(literals(&rest[open..=i]));
                            rest = &rest[i + 1..];
                            closed = true;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            if !closed {
                break;
            }
        }
        for (pat, _) in text.match_indices("Some(\"") {
            let start = pat + "Some(\"".len();
            if let Some(end) = text[start..].find('"') {
                let lit = &text[start..start + end];
                out.extend(literals(&format!("\"{lit}\"")));
            }
        }
        for op in ["== \"", "!= \""] {
            for (pat, _) in text.match_indices(op) {
                let start = pat + op.len();
                if let Some(end) = text[start..].find('"') {
                    let lit = &text[start..start + end];
                    out.extend(literals(&format!("\"{lit}\"")));
                }
            }
        }
        out
    }

    /// Match-arm pattern literals only: the quoted segments before
    /// the first `=>` on each line. Used where a window also contains
    /// arm bodies with their own string literals (renames, messages).
    fn arm_literals(text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for line in text.lines() {
            if let Some(arrow) = line.find("=>") {
                out.extend(literals(&line[..arrow]));
            }
        }
        out
    }

    /// The source window from `sig` up to (not including) the next
    /// item boundary `next`.
    fn window<'a>(text: &'a str, sig: &str, next: &str) -> &'a str {
        let start = text.find(sig).unwrap_or_else(|| panic!("sig {sig}"));
        let rest = &text[start + sig.len()..];
        let end = rest.find(next).unwrap_or(rest.len());
        &rest[..end]
    }

    /// Literals of a `const NAME: &[&str] = &[...];` block.
    fn const_block(text: &str, marker: &str) -> BTreeSet<String> {
        let start = text.find(marker).expect("const marker");
        let rest = &text[start..];
        let end = rest.find("];").expect("const terminator");
        literals(&rest[..end])
    }

    /// Map slash forms (`/bin/cat`) to their row name (`cat`) when the
    /// base is a registered name.
    fn normalized(claims_in: BTreeSet<String>) -> BTreeSet<String> {
        let names = registry_names();
        claims_in
            .into_iter()
            .map(|lit| {
                for prefix in ["/bin/", "/usr/bin/"] {
                    if let Some(base) = lit.strip_prefix(prefix) {
                        if names.contains(base) {
                            return base.to_string();
                        }
                    }
                }
                lit
            })
            .collect()
    }

    fn only_registered(claims_in: BTreeSet<String>) -> BTreeSet<String> {
        let names = registry_names();
        claims_in
            .into_iter()
            .filter(|c| names.contains(c))
            .collect()
    }

    // ------------------------------------------------------------ T0

    #[test]
    fn registry_well_formed() {
        let names = registry_names();
        assert_eq!(names.len(), COMMAND_REGISTRY.len(), "duplicate rows");
        for row in COMMAND_REGISTRY {
            assert!(
                !row.impls.is_empty() || row.class == ClaimClass::Keyword,
                "{}: non-keyword row without impls",
                row.name
            );
        }
        // The audit §2.2 conflict universe (34 names claimed by some
        // face AND shipped by WinuxCmd) must be fully registered.
        let conflict34 = set(&[
            "[", "echo", "env", "false", "kill", "printf", "pwd", "test", "true", "uname", "arch",
            "stty", "sleep", "dirname", "basename", "cat", "chmod", "cp", "mkdir", "mkfifo", "rm",
            "rmdir", "sed", "touch", "tty", "tput", "grep", "head", "tr", "wc", "yes", "sort",
            "diff", "time",
        ]);
        assert_eq!(conflict34.len(), 34);
        for name in &conflict34 {
            assert!(names.contains(name), "{name} missing from registry");
        }
        // Row-level Yield is exactly `sleep`, adjudicated by the
        // user ruling of 2026-11-14 (rubash#3488, decision (a)): on
        // unix its simple-command face stands down so a parseable
        // sleep runs as a real spawned child (the in-process
        // simulation has no process identity, rubash#2995). The one
        // per-face Yield (the pipeline cat face, whose planner
        // yields) is a face record, pinned exactly in
        // per_face_stand_down_records_are_exact below. Any further
        // row taking the value needs its own adjudication.
        let yield_rows: Vec<&str> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.stand_down.resolvable == ResolvablePolicy::Yield)
            .map(|r| r.name)
            .collect();
        assert_eq!(
            yield_rows,
            vec!["sleep"],
            "Yield rows are exactly the #3488 sleep adjudication"
        );
        // ScriptYield at row level is exactly the identity pair,
        // adjudicated by rubash#2104 (a script resolution runs; a
        // native-image resolution keeps the persona answer). Any
        // further row taking the value needs its own adjudication.
        let script_yield_rows: Vec<&str> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.stand_down.resolvable == ResolvablePolicy::ScriptYield)
            .map(|r| r.name)
            .collect();
        assert_eq!(
            script_yield_rows,
            vec!["uname", "arch"],
            "ScriptYield rows are exactly the #2104 identity pair"
        );
        // Same discipline for Unchecked: the row-level set stays
        // empty; the unchecked cells (comsub basename B1,
        // timed-consumer sleep KD-4, mktemp word arm) are per-face
        // records, pinned exactly in the same test below.
        assert!(
            COMMAND_REGISTRY
                .iter()
                .all(|r| r.stand_down.unresolvable != UnresolvablePolicy::Unchecked),
            "row-level Unchecked is reserved; per-face cells are ImplRef stand_down records (S4)"
        );
    }

    #[test]
    fn per_face_stand_down_records_are_exact() {
        // S4 per-face sink: exactly five faces carry their own
        // StandDown record — the adjudicated cells whose measured
        // rule diverges from their row's (S3 REPORT §3.2-a/b/c and
        // §3.1, plus the sleep producer cell registered by
        // rubash#3488). Every other ImplRef in the table inherits
        // its row policy (stand_down == None), so this set is the
        // complete per-face divergence ledger; adding another cell
        // requires updating this pin with its adjudication
        // reference.
        let mut recorded: Vec<(&str, Entry, StandDown)> = COMMAND_REGISTRY
            .iter()
            .flat_map(|row| {
                row.impls
                    .iter()
                    .filter_map(move |imp| imp.stand_down.map(|sd| (row.name, imp.entry, sd)))
            })
            .collect();
        recorded.sort_by_key(|(name, entry, _)| (*name, format!("{entry:?}")));
        let expected = vec![
            // KD-3 / audit B1: registration only in S4; the
            // FailClosed behavior change is S5's (#2043/#2046).
            (
                "basename",
                Entry::ComsubWord,
                StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::Unchecked),
            ),
            // S3 §3.2-a: the face's net rule — the concurrent
            // planner yields to a resolvable candidate of either
            // shape; the arm replaces planner-declined members.
            (
                "cat",
                Entry::PipelineStage,
                StandDown::new(ResolvablePolicy::Yield, UnresolvablePolicy::FailClosed),
            ),
            // S3 §3.1/§5.4: the word arm admits on shape alone.
            (
                "mktemp",
                Entry::ComsubWord,
                StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::Unchecked),
            ),
            // KD-4 / S3 §3.2-c: the consumer model never consults
            // the predicate (model-only divergence, kept).
            (
                "sleep",
                Entry::TimedConsumer,
                StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::Unchecked),
            ),
            // rubash#3488: the producer model consults only
            // emulated_external_stands_down — it models a resolvable
            // sleep and declines an unresolvable one, the (Replace,
            // FailClosed) cell. Registered when the row flipped to
            // Yield so the ledger keeps stating the face's measured
            // rule; the model code is unchanged (audit R6).
            (
                "sleep",
                Entry::TimedProducer,
                StandDown::new(ResolvablePolicy::Replace, UnresolvablePolicy::FailClosed),
            ),
        ];
        assert_eq!(recorded, expected);
    }

    #[test]
    fn tput_hash_record_separate_route_is_pinned() {
        // KD-5 disposition (S4): HashRecord::Separate stays, and
        // tput is its unique row. The route is
        // external_file_builtins::record_tput_resolution, called
        // from exactly the two admitted in-process faces (the
        // ExternalFile arm there, the PipelineStage arm in
        // pipeline_exec); the ComsubFront face records nothing.
        let separate: Vec<&str> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.hash_record == HashRecord::Separate)
            .map(|r| r.name)
            .collect();
        assert_eq!(separate, vec!["tput"]);
        assert_eq!(
            SRC_EXTERNAL_FILE
                .matches("fn record_tput_resolution")
                .count(),
            1,
            "the Separate route's definition"
        );
        assert_eq!(
            SRC_EXTERNAL_FILE.matches("record_tput_resolution(").count(),
            2,
            "definition + the ExternalFile arm's call"
        );
        assert_eq!(
            SRC_PIPELINE.matches("record_tput_resolution(").count(),
            1,
            "the PipelineStage arm's call"
        );
    }

    #[test]
    fn fastpath_hash_record_route_is_pinned() {
        // rubash#2736: the Fastpath rows record through
        // execution_misc::record_fastpath_command_resolution, called
        // from exactly the faces that answer the name in-process
        // (sleep's SimpPrimary arm; dirname/basename's SimpLate and
        // CmdLate arms). The timed models and the comsub word arm
        // record nothing.
        let fastpath: Vec<&str> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.hash_record == HashRecord::Fastpath)
            .map(|r| r.name)
            .collect();
        assert_eq!(fastpath, vec!["sleep", "dirname", "basename"]);
        assert_eq!(
            SRC_EXECUTION_MISC
                .matches("fn record_fastpath_command_resolution")
                .count(),
            1,
            "the Fastpath route's definition"
        );
        assert_eq!(
            SRC_EXECUTION_MISC
                .matches("record_fastpath_command_resolution(")
                .count(),
            1,
            "definition only; no internal callers"
        );
        assert_eq!(
            SRC_DISPATCH_PRIMARY
                .matches("record_fastpath_command_resolution(")
                .count(),
            1
        );
        assert_eq!(
            SRC_DISPATCH_LATE
                .matches("record_fastpath_command_resolution(")
                .count(),
            2,
            "the shared dirname/basename bodies (rubash#4204 slice 1: \
             both dispatch faces answer through them)"
        );
        assert_eq!(
            SRC_NO_ALIAS_LATE
                .matches("record_fastpath_command_resolution(")
                .count(),
            0,
            "the `command` face re-dispatches through the shared \
             execute_shared_late_slot bodies and carries no record \
             call of its own"
        );
    }

    // ------------------------------------------------- T1/T2: builtins

    #[test]
    fn builtin_rows_match_builtin_names() {
        let table: BTreeSet<String> = super::super::builtin_names::builtin_names()
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(table.len(), 61);
        assert_eq!(class_rows(ClaimClass::Builtin), table);
    }

    #[test]
    fn shell_builtins_projection_is_gnu_61() {
        // KD-1 / KD-2, closed on the report side by S2 (this test was
        // the drift pin in S1; it now pins the unified projection).
        //
        // KD-1: complete.rs SHELL_BUILTINS (compgen -b) and enable.rs
        // ALL_BUILTINS (enable -a + validation) were hand copies of
        // the GNU-61 list lacking `env`. Both consts are gone; the
        // faces project from the registry. The source scans below keep
        // a hand copy from silently returning, and the runtime checks
        // pin the completion face's accessors to the registry order.
        // rubash#3951 closed the drift the other way: `env` left the
        // projection entirely (it is an emulated external now, not a
        // builtin), so the projection is GNU's 61 names exactly.
        for (src, marker) in [
            (SRC_COMPLETE, "const SHELL_BUILTINS"),
            (SRC_COMPLETE, "const SHELL_KEYWORDS"),
            (SRC_COMPLETE, "const HELP_TOPIC_COMPLETIONS"),
            (SRC_ENABLE, "const ALL_BUILTINS"),
            (SRC_ENABLE, "const SPECIAL_BUILTINS"),
        ] {
            assert!(!src.contains(marker), "hand list returned: {marker}");
        }
        assert_eq!(
            crate::builtins::complete::shell_builtin_names(),
            introspection_builtin_names()
        );
        assert_eq!(
            crate::builtins::complete::shell_keyword_names(),
            introspection_keyword_names()
        );
        // rubash#3951: `env` is not a builtin — the projection is
        // GNU's 61 names, with no extension row.
        let projection = introspection_builtin_names();
        assert_eq!(projection.len(), 61);
        assert!(!projection.contains(&"env"));

        // KD-2: the registry's special-builtin set is GNU's 16-name
        // table (mkbuiltins.c:148-154; `enable -s` measurement on GNU
        // bash 5.3.20), including `source`. S1–S2 pinned the
        // execution-side difference at exactly {"source"}; S3 closed
        // it (the predicate gained `source` and this row set moved
        // with it), so the symmetric difference is now empty and the
        // two sets must stay equal.
        assert_eq!(SPECIAL_BUILTINS.len(), 16);
        let special = set(SPECIAL_BUILTINS);
        let builtins = class_rows(ClaimClass::Builtin);
        assert!(special.is_subset(&builtins), "special set must be builtins");
        let predicate_rows: BTreeSet<String> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.function_shadow == FunctionShadow::PosixSpecialBlock)
            .map(|r| r.name.to_string())
            .collect();
        let diff: BTreeSet<String> = special
            .symmetric_difference(&predicate_rows)
            .cloned()
            .collect();
        assert_eq!(diff, BTreeSet::new());
        assert_eq!(predicate_rows, special);
    }

    #[test]
    fn claim_classes_project_introspection_disclosure() {
        // S2 disclosure ruling: the simple-command claim classes
        // (HiddenFastpath / Fastpath / EmulatedExternal) project
        // Introspection::Emulated — the describe faces disclose the
        // in-process claim while it is live. The shape-scoped classes
        // (pipeline-only, comsub-only, the diff shortcut) and the
        // display bridge keep Introspection::External: `type` answers
        // the simple-command question, and those rows make no
        // simple-command claim to disclose.
        let emulated: BTreeSet<String> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.introspection == Introspection::Emulated)
            .map(|r| r.name.to_string())
            .collect();
        assert_eq!(
            emulated,
            set(&[
                "uname", "arch", "stty", "sleep", "dirname", "basename", "cat", "chmod", "cp",
                "env", "mkdir", "mkfifo", "rm", "rmdir", "sed", "touch", "tty", "tput",
            ])
        );
        for row in COMMAND_REGISTRY {
            match row.class {
                ClaimClass::HiddenFastpath
                | ClaimClass::Fastpath
                | ClaimClass::EmulatedExternal => {
                    assert_eq!(row.introspection, Introspection::Emulated, "{}", row.name)
                }
                ClaimClass::PipelineOnly
                | ClaimClass::ComsubOnly
                | ClaimClass::Shortcut
                | ClaimClass::DisplayBridge => {
                    assert_eq!(row.introspection, Introspection::External, "{}", row.name)
                }
                ClaimClass::Builtin => {
                    assert_eq!(row.introspection, Introspection::Builtin, "{}", row.name)
                }
                ClaimClass::Keyword => {
                    assert_eq!(row.introspection, Introspection::Keyword, "{}", row.name)
                }
            }
        }
    }

    #[test]
    fn help_topics_match_registry_projection() {
        // The help face's topic set is prose data (help_texts.rs) and
        // cannot be generated from the registry, so it is pinned
        // against the projection instead: every builtin row is a
        // topic, the keyword topics are the head words GNU has topics
        // for, and the only non-registry topics are the four measured
        // GNU extras — plus `env`, kept deliberately (rubash#3951:
        // `env` is no longer a builtin, but its help topic stays by
        // user ruling — the extra `help` entry is an intentional
        // deviation, not a registration). GNU bash 5.3.20
        // measurements: `compgen -A helptopic` lists exactly this
        // equation's GNU part (77 names), and `help then|fi|esac|do|in|]]|}`
        // each fail with "no help topics match" — the closing words
        // of compound commands are not topics in GNU either.
        let topics = crate::builtins::help::help_topic_names();
        let topic_set: BTreeSet<String> = topics.iter().map(|s| s.to_string()).collect();
        assert_eq!(topics.len(), topic_set.len(), "duplicate help topics");
        let mut expected = class_rows(ClaimClass::Builtin);
        for head in [
            "!",
            "[[ ... ]]",
            "case",
            "coproc",
            "for",
            "function",
            "if",
            "select",
            "time",
            "until",
            "while",
            "{ ... }",
        ] {
            expected.insert(head.to_string());
        }
        for extra in ["%", "(( ... ))", "for ((", "variables", "env"] {
            expected.insert(extra.to_string());
        }
        assert_eq!(topic_set, expected);
        // Every keyword row is either a topic (literally or in its
        // bracket display form) or a measured GNU non-topic.
        let non_topics = set(&[
            "then", "else", "elif", "fi", "esac", "do", "done", "in", "]]", "}",
        ]);
        for name in class_rows(ClaimClass::Keyword) {
            let display = match name.as_str() {
                "[[" => "[[ ... ]]".to_string(),
                "{" => "{ ... }".to_string(),
                other => other.to_string(),
            };
            assert!(
                topic_set.contains(&display) || non_topics.contains(&name),
                "keyword {name} has no help-topic accounting"
            );
        }
    }

    // ------------------------------------------- T3/T4/T5: predicates

    #[test]
    fn hidden_late_rows_match_predicate() {
        let names = registry_names();
        let positives: BTreeSet<String> = names
            .iter()
            .filter(|n| super::super::command_dispatch_late::is_hidden_late_builtin(n))
            .cloned()
            .collect();
        assert_eq!(positives, set(&["uname", "arch", "stty"]));
        assert_eq!(positives, class_rows(ClaimClass::HiddenFastpath));
        assert_eq!(
            class_rows(ClaimClass::Fastpath),
            set(&["sleep", "dirname", "basename"])
        );
    }

    #[test]
    fn posix_special_rows_match_predicate() {
        let names = registry_names();
        let positives: BTreeSet<String> = names
            .iter()
            .filter(|n| super::super::support_names::is_posix_special_builtin(n))
            .cloned()
            .collect();
        let rows: BTreeSet<String> = COMMAND_REGISTRY
            .iter()
            .filter(|r| r.function_shadow == FunctionShadow::PosixSpecialBlock)
            .map(|r| r.name.to_string())
            .collect();
        assert_eq!(positives, rows);
        // GNU's 16-name table (mkbuiltins.c:148-154); `source` joined
        // in S3 (KD-2) — before that this pin read 15 with the
        // difference carried explicitly.
        assert_eq!(positives.len(), 16);
        assert_eq!(positives, set(SPECIAL_BUILTINS));
    }

    #[test]
    fn keyword_rows_match_predicates() {
        let names = registry_names();
        let positives: BTreeSet<String> = names
            .iter()
            .filter(|n| super::super::builtin_names::is_shell_keyword(n))
            .cloned()
            .collect();
        // The audit's M8 count said 23; the predicate names 22. The
        // predicate is ground truth (recorded in the S1 report).
        assert_eq!(positives.len(), 22);
        assert_eq!(positives, class_rows(ClaimClass::Keyword));
        // Second reserved-word table (support_names::is_reserved_word)
        // — a scatter point the audit map did not itemize (M24
        // candidate): a 17-word parser-side subset of the keywords.
        let reserved: BTreeSet<String> = names
            .iter()
            .filter(|n| super::super::support_names::is_reserved_word(n))
            .cloned()
            .collect();
        assert_eq!(
            reserved,
            set(&[
                "if", "then", "else", "elif", "fi", "while", "do", "done", "until", "for", "case",
                "esac", "in", "function", "select", "time", "coproc",
            ])
        );
        assert!(reserved.is_subset(&positives));
    }

    // ------------------------------------- T6: the emulation layer

    #[test]
    fn external_layer_hash_set_matches_registry() {
        let hash_block = matches_block_containing(SRC_EXTERNAL_FILE, "\"/bin/pwd\"");
        let mut expected = BTreeSet::new();
        for row in COMMAND_REGISTRY
            .iter()
            .filter(|r| r.hash_record == HashRecord::Yes)
        {
            expected.insert(row.name.to_string());
            for slash in row.slash_forms {
                expected.insert(slash.form.to_string());
            }
        }
        // The layer's hash set also records the slash-redirect pair
        // (pwd/printf forms pass through this function on their way
        // to the builtins, and the resolution is recorded the same
        // way — the set in the code is the authority here).
        for form in ["/bin/pwd", "/usr/bin/pwd", "/bin/printf", "/usr/bin/printf"] {
            expected.insert(form.to_string());
        }
        assert_eq!(hash_block, expected);
    }

    #[test]
    fn external_layer_dispatch_matches_registry() {
        let start = SRC_EXTERNAL_FILE
            .find("match cmd.words[0].as_str()")
            .expect("dispatch match");
        let rest = &SRC_EXTERNAL_FILE[start..];
        let end = rest.find("_ => Ok(false)").expect("dispatch tail");
        let dispatch = arm_literals(&rest[..end]);
        let mut expected: BTreeSet<String> = claims(Entry::ExternalFile);
        for row in COMMAND_REGISTRY
            .iter()
            .filter(|r| r.impls.iter().any(|i| i.entry == Entry::ExternalFile))
        {
            for slash in row.slash_forms {
                expected.insert(slash.form.to_string());
            }
        }
        // The layer's slash-redirect pair (pwd/printf are builtins,
        // not ExternalFile rows, but their forms dispatch here).
        for form in ["/bin/pwd", "/usr/bin/pwd", "/bin/printf", "/usr/bin/printf"] {
            expected.insert(form.to_string());
        }
        assert_eq!(dispatch, expected);
    }

    // ------------------------------------- T7: the dispatch tables

    #[test]
    fn dispatch_tables_match_registry() {
        // S3: the four dispatch tables are data now (the slot tables
        // above), so the equality is proven on the data itself
        // instead of on source scans: each table's name set equals
        // the registry rows' claim set for its entry, both
        // directions, and each table is sorted and duplicate-free
        // (the binary-search lookups depend on it). The one listed
        // exception is the late table's `((`: a parser-produced
        // pseudo-word with no registry row (see the S3 section
        // header). `sudo` appears in NO table: it is the host
        // elevation pre-check, not a claim (also see the header).
        fn table_names<S: Copy>(table: &[(&str, S)]) -> BTreeSet<String> {
            let names: Vec<&str> = table.iter().map(|(name, _)| *name).collect();
            let mut sorted = names.clone();
            sorted.sort_unstable();
            assert_eq!(names, sorted, "dispatch table not sorted");
            let set: BTreeSet<String> = names.iter().map(|s| s.to_string()).collect();
            assert_eq!(set.len(), names.len(), "dispatch table has duplicates");
            set
        }
        for (names, entry, exceptions) in [
            (table_names(PRIMARY_DISPATCH), Entry::SimpPrimary, set(&[])),
            (table_names(LATE_DISPATCH), Entry::SimpLate, set(&["(("])),
            (
                table_names(CMD_PRIMARY_DISPATCH),
                Entry::CmdPrimary,
                set(&[]),
            ),
            (table_names(CMD_LATE_DISPATCH), Entry::CmdLate, set(&[])),
        ] {
            let registered: BTreeSet<String> =
                names.intersection(&registry_names()).cloned().collect();
            assert_eq!(registered, claims(entry), "dispatch drift at {entry:?}");
            let unregistered: BTreeSet<String> =
                names.difference(&registry_names()).cloned().collect();
            assert_eq!(unregistered, exceptions, "unlisted exception at {entry:?}");
            assert!(!names.contains("sudo"), "sudo is a pre-check, not a claim");
        }
        // The late table's hidden slots (the arms behind the
        // function guard) are exactly the HiddenFastpath rows.
        let hidden: BTreeSet<String> = LATE_DISPATCH
            .iter()
            .filter(|(_, slot)| slot.is_hidden())
            .map(|(name, _)| name.to_string())
            .collect();
        assert_eq!(hidden, class_rows(ClaimClass::HiddenFastpath));
        // The lookup functions agree with the tables (the dispatch
        // functions call these, not the tables directly).
        for (name, _) in PRIMARY_DISPATCH {
            assert!(primary_dispatch_slot(name).is_some(), "{name}");
        }
        for (name, _) in LATE_DISPATCH {
            assert!(late_dispatch_slot(name).is_some(), "{name}");
        }
        for (name, _) in CMD_PRIMARY_DISPATCH {
            assert!(cmd_primary_dispatch_slot(name).is_some(), "{name}");
        }
        for (name, _) in CMD_LATE_DISPATCH {
            assert!(cmd_late_dispatch_slot(name).is_some(), "{name}");
        }
        assert!(primary_dispatch_slot("rubash-no-such-name").is_none());
        // Shadow-arm guard (the S1/S2 direction of this pin): the
        // four dispatch source files may not (re)introduce a claim
        // for a name their entry does not project. Bodies still
        // reference their own names in calls (`is_disabled("echo")`,
        // the stand-down checks), which is why this direction is a
        // subset check, not the equality the data pin above proves.
        for (src, entry) in [
            (SRC_DISPATCH_PRIMARY, Entry::SimpPrimary),
            (SRC_DISPATCH_LATE, Entry::SimpLate),
            (SRC_NO_ALIAS, Entry::CmdPrimary),
            (SRC_NO_ALIAS_LATE, Entry::CmdLate),
        ] {
            let scanned = only_registered(claim_literals(src));
            let claimed = claims(entry);
            assert!(
                scanned.is_subset(&claimed),
                "shadow claim at {entry:?}: {:?}",
                scanned.difference(&claimed).collect::<Vec<_>>()
            );
        }
    }

    // ------------------------------------- T8: pipeline faces

    /// Name set of a slot table, asserting the sorted /
    /// duplicate-free shape the binary-search lookups depend on
    /// (the S3 data-pin shape).
    fn slot_table_names<S: Copy>(table: &[(&str, S)]) -> BTreeSet<String> {
        let names: Vec<&str> = table.iter().map(|(name, _)| *name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "slot table not sorted");
        let out: BTreeSet<String> = names.iter().map(|s| s.to_string()).collect();
        assert_eq!(out.len(), names.len(), "slot table has duplicates");
        out
    }

    fn str_table_names(table: &[&str]) -> BTreeSet<String> {
        let mut sorted: Vec<&str> = table.to_vec();
        sorted.sort_unstable();
        assert_eq!(table, &sorted[..], "name table not sorted");
        let out: BTreeSet<String> = table.iter().map(|s| s.to_string()).collect();
        assert_eq!(out.len(), table.len(), "name table has duplicates");
        out
    }

    #[test]
    fn pipeline_stage_arms_match_registry() {
        // S4: the stage face is data now (the S3 pin shape): the
        // stage table's name set equals the PipelineStage claims
        // minus the restricted-guard five, whose claims are the
        // `restricted_command_error` guard the stage executor
        // consults ahead of the match — the table's one listed
        // exception, pinned both directions plus a scan proving
        // each guard name is still keyed inside that function.
        let guard_five = set(&[".", "cd", "command", "exec", "source"]);
        let mut expected = claims(Entry::PipelineStage);
        for name in &guard_five {
            assert!(expected.remove(name), "{name} must claim PipelineStage");
        }
        assert_eq!(slot_table_names(PIPELINE_STAGE), expected);
        let guard_body = window(SRC_PIPELINE, "fn restricted_command_error", "\n    fn ");
        let guard_scanned = only_registered(claim_literals(guard_body));
        assert!(
            guard_five.is_subset(&guard_scanned),
            "guard claims missing: {:?}",
            guard_five.difference(&guard_scanned).collect::<Vec<_>>()
        );
        // The stage pre-check set (the seven emulated names) equals
        // the non-builtin PipelineStage rows; the spawn stand-in
        // set equals the PipelineStandIn claims.
        let expected_precheck: BTreeSet<String> = COMMAND_REGISTRY
            .iter()
            .filter(|r| {
                r.class != ClaimClass::Builtin
                    && r.impls.iter().any(|i| i.entry == Entry::PipelineStage)
            })
            .map(|r| r.name.to_string())
            .collect();
        assert_eq!(str_table_names(PIPELINE_PRECHECK), expected_precheck);
        assert_eq!(
            str_table_names(PIPELINE_STANDIN),
            claims(Entry::PipelineStandIn)
        );
        // The lookups agree with the tables over every registered
        // name (the stage executor calls these, not the tables).
        for name in registry_names() {
            assert_eq!(
                pipeline_stage_slot(&name).is_some(),
                expected.contains(&name),
                "stage slot drift: {name}"
            );
            assert_eq!(
                pipeline_precheck_claims(&name),
                expected_precheck.contains(&name),
                "precheck drift: {name}"
            );
            assert_eq!(
                pipeline_standin_claims(&name),
                claims(Entry::PipelineStandIn).contains(&name),
                "standin drift: {name}"
            );
        }
        assert!(pipeline_stage_slot("rubash-no-such-name").is_none());
        // Shadow-arm guard (the S1 direction of this pin): the
        // stage body may not (re)introduce a claim its entry does
        // not project. Arm bodies still reference names in calls
        // (the sed recheck's find_user_command("sed")), which is
        // why this direction is a subset check.
        let body = window(SRC_PIPELINE, "fn execute_pipeline_stage_inner", "\n    fn ");
        let scanned = only_registered(claim_literals(body));
        let claimed = claims(Entry::PipelineStage);
        assert!(
            scanned.is_subset(&claimed),
            "shadow claim in stage body: {:?}",
            scanned.difference(&claimed).collect::<Vec<_>>()
        );
    }

    #[test]
    fn timed_models_match_registry() {
        // S4 data pins for the three timed faces (producer /
        // consumer / followup), same shape as the stage pin.
        assert_eq!(
            slot_table_names(TIMED_PRODUCER),
            claims(Entry::TimedProducer)
        );
        assert_eq!(
            slot_table_names(TIMED_CONSUMER),
            claims(Entry::TimedConsumer)
        );
        assert_eq!(
            str_table_names(TIMED_FOLLOWUP),
            claims(Entry::TimedFollowup)
        );
        for name in registry_names() {
            assert_eq!(
                timed_producer_slot(&name).is_some(),
                claims(Entry::TimedProducer).contains(&name),
                "producer drift: {name}"
            );
            assert_eq!(
                timed_consumer_slot(&name).is_some(),
                claims(Entry::TimedConsumer).contains(&name),
                "consumer drift: {name}"
            );
            assert_eq!(
                timed_followup_claims(&name),
                claims(Entry::TimedFollowup).contains(&name),
                "followup drift: {name}"
            );
        }
        // Shadow-arm guards on the two model bodies.
        let producer = window(
            SRC_PIPELINE,
            "fn timed_pipeline_step",
            "\n    fn timed_read_consumer_output",
        );
        let scanned = only_registered(claim_literals(producer));
        let claimed = claims(Entry::TimedProducer);
        assert!(
            scanned.is_subset(&claimed),
            "shadow claim in producer: {:?}",
            scanned.difference(&claimed).collect::<Vec<_>>()
        );
        let consumer = window(
            SRC_PIPELINE,
            "fn timed_read_consumer_output",
            "\n    fn timed_read_options",
        );
        let scanned = only_registered(claim_literals(consumer));
        let mut claimed = claims(Entry::TimedConsumer);
        claimed.extend(claims(Entry::TimedFollowup));
        assert!(
            scanned.is_subset(&claimed),
            "shadow claim in consumer: {:?}",
            scanned.difference(&claimed).collect::<Vec<_>>()
        );
    }

    // ------------------------------------- T9–T11: comsub faces

    #[test]
    fn comsub_word_arms_match_registry() {
        // S4: the word chain is data now. The table's name set
        // equals the ComsubWord claims minus `cd` — the listed
        // exception: cd's ComsubWord face is the source-shape idiom
        // (command_substitution_cd_pwd_shape), not a first-word
        // chain arm. The shape function keeps its key literals;
        // the scan below pins them exactly ({cd, pwd} — both
        // ComsubWord claims).
        let mut expected = claims(Entry::ComsubWord);
        assert!(expected.remove("cd"), "cd must claim ComsubWord");
        assert_eq!(slot_table_names(COMSUB_WORD), expected);
        for name in registry_names() {
            assert_eq!(
                comsub_word_slot(&name).is_some(),
                expected.contains(&name),
                "word slot drift: {name}"
            );
        }
        let shape = window(SRC_COMSUB, "fn command_substitution_cd_pwd_shape", "\nfn ");
        assert_eq!(only_registered(claim_literals(shape)), set(&["cd", "pwd"]));
        // Shadow-arm guard: the whole evaluator file may not
        // (re)introduce a claim outside the ComsubWord set.
        let scanned = only_registered(claim_literals(SRC_COMSUB));
        let claimed = claims(Entry::ComsubWord);
        assert!(
            scanned.is_subset(&claimed),
            "shadow claim in comsub word evaluator: {:?}",
            scanned.difference(&claimed).collect::<Vec<_>>()
        );
    }

    #[test]
    fn comsub_timed_and_heredoc_match_registry() {
        // S4 data pins: the timed table's normalized name set
        // equals the ComsubTimed claims and its slash entries are
        // exactly the tty row's registered slash forms; the
        // heredoc table equals the ComsubHeredoc claims.
        assert_eq!(
            normalized(slot_table_names(COMSUB_TIMED)),
            claims(Entry::ComsubTimed)
        );
        let timed_slashes: BTreeSet<String> = COMSUB_TIMED
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| name.starts_with('/'))
            .map(str::to_string)
            .collect();
        let tty_forms: BTreeSet<String> = registry_row("tty")
            .expect("tty row")
            .slash_forms
            .iter()
            .map(|f| f.form.to_string())
            .collect();
        assert_eq!(timed_slashes, tty_forms);
        assert_eq!(comsub_timed_slot("tty"), Some(ComsubTimedSlot::Tty));
        assert_eq!(comsub_timed_slot("/bin/tty"), Some(ComsubTimedSlot::Tty));
        assert_eq!(
            comsub_timed_slot("/usr/bin/tty"),
            Some(ComsubTimedSlot::Tty)
        );
        assert_eq!(
            slot_table_names(COMSUB_HEREDOC),
            claims(Entry::ComsubHeredoc)
        );
        assert_eq!(comsub_heredoc_slot("cat"), Some(ComsubHeredocSlot::Cat));
        assert_eq!(comsub_heredoc_slot("sort"), Some(ComsubHeredocSlot::Sort));
        // Shadow-arm guard on the whole pipelines file, with the
        // known non-claims pinned exactly so a real claim cannot
        // hide behind them: "mktemp" is the word arm implementation
        // home's own name key (mktemp_command_substitution guards
        // itself; its claim is the ComsubWord entry, projected by
        // COMSUB_WORD in the word evaluator); "time" is the leading
        // time-prefix skip in the timed wrapper.
        let scanned = only_registered(normalized(claim_literals(SRC_COMSUB_PIPELINES)));
        let mut expected = claims(Entry::ComsubTimed);
        expected.extend(claims(Entry::ComsubHeredoc));
        let diff: BTreeSet<String> = scanned.difference(&expected).cloned().collect();
        assert_eq!(diff, set(&["mktemp", "time"]));
    }

    #[test]
    fn comsub_front_face_matches_registry() {
        // S4 data pins: the front table's normalized name set
        // equals the ComsubFront claims; its slash entries are
        // exactly the two rows' registered slash forms.
        assert_eq!(
            normalized(slot_table_names(COMSUB_FRONT)),
            claims(Entry::ComsubFront)
        );
        let front_slashes: BTreeSet<String> = COMSUB_FRONT
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| name.starts_with('/'))
            .map(str::to_string)
            .collect();
        let mut row_forms: BTreeSet<String> = BTreeSet::new();
        for name in ["tput", "tty"] {
            row_forms.extend(
                registry_row(name)
                    .expect("front row")
                    .slash_forms
                    .iter()
                    .map(|f| f.form.to_string()),
            );
        }
        assert_eq!(front_slashes, row_forms);
        for (word, slot) in COMSUB_FRONT {
            assert_eq!(comsub_front_slot(word), Some(*slot), "{word}");
        }
        assert_eq!(comsub_front_slot("cat"), None);
        // Shadow-arm guard on the whole front-face file, known
        // non-claims pinned exactly: "command" is the describe key
        // and the builtin pre-block's negative guard; "mktemp"
        // appears only as decline markers (the front face refuses
        // it so the word-level arm can claim it).
        let scanned = only_registered(normalized(claim_literals(SRC_COMSUB_VALUES)));
        let expected = claims(Entry::ComsubFront);
        let diff: BTreeSet<String> = scanned.difference(&expected).cloned().collect();
        assert_eq!(diff, set(&["command", "mktemp"]));
    }

    // ------------------------------------- T12/T13: bridge/shortcuts

    #[test]
    fn display_bridge_matches_registry() {
        let scanned = only_registered(claim_literals(SRC_LOOKUP_PATHS));
        assert_eq!(scanned, claims(Entry::DisplayBridge));
    }

    #[test]
    fn external_shortcuts_face_is_registered() {
        // handle_external_shortcuts + execute_env_command's home: the
        // file's registered-name literals are exactly these four —
        // echo (via its RedirectToBuiltin slash forms), cat (the
        // hash/checkhash special case, a registered ExternalShortcut
        // face), diff (the shebang shortcut row), env (the impl home
        // of the emulated-external env command, registered on env's
        // row — rubash#3951).
        let scanned = only_registered(normalized(claim_literals(SRC_EXTERNAL_INNER)));
        assert_eq!(scanned, set(&["cat", "diff", "echo", "env"]));
        assert_eq!(claims(Entry::ExternalShortcut), set(&["cat", "diff"]));
    }
}
