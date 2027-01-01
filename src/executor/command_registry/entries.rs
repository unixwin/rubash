use super::*;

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
