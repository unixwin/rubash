//! The registry is a ledger of claims the code makes; these tests
//! re-derive the claim sets from the code itself (callable
//! predicates, data tables, and literal scans of the claim sites)
//! and diff them against the registry. The only tolerated
//! differences are the explicitly listed known drifts, each with
//! its adjudication slice. Anything else failing here means a
//! claim was added, dropped, or moved without updating the
//! registry — update the registry in the same change.

mod dispatch_and_emulation;
use super::*;
use std::collections::BTreeSet;

const SRC_COMPLETE: &str = concat!(
    include_str!("../../builtins/complete/mod.rs"),
    include_str!("../../builtins/complete/tables.rs"),
);
const SRC_ENABLE: &str = include_str!("../../builtins/enable.rs");
const SRC_DISPATCH_PRIMARY: &str = include_str!("../command_dispatch_primary.rs");
const SRC_DISPATCH_LATE: &str = include_str!("../command_dispatch_late.rs");
const SRC_NO_ALIAS: &str = include_str!("../command_no_alias.rs");
const SRC_NO_ALIAS_LATE: &str = include_str!("../command_no_alias_late.rs");
const SRC_EXECUTION_MISC: &str = include_str!("../execution_misc.rs");
const SRC_EXTERNAL_FILE: &str = concat!(
    include_str!("../external_file_builtins/mod.rs"),
    include_str!("../external_file_builtins/chmod_mode.rs"),
    include_str!("../external_file_builtins/cp_rm.rs"),
    include_str!("../external_file_builtins/cat_sed_mkfifo/mod.rs"),
    include_str!("../external_file_builtins/cat_sed_mkfifo/helpers_and_sed_mkfifo.rs"),
    include_str!("../external_file_builtins/options_diag.rs"),
    include_str!("../external_file_builtins/cp_node/mod.rs"),
    include_str!("../external_file_builtins/cp_node/node_ops.rs"),
    include_str!("../external_file_builtins/cp_node/copy_preserve.rs"),
);
const SRC_EXTERNAL_INNER: &str = concat!(
    include_str!("../external_inner/mod.rs"),
    include_str!("../external_inner/fd_setup/mod.rs"),
    include_str!("../external_inner/fd_setup/pin_and_anchor.rs"),
    include_str!("../external_inner/cwd_anchor.rs"),
    include_str!("../external_inner/fd_delivery/mod.rs"),
    include_str!("../external_inner/fd_delivery/ambient.rs"),
    include_str!("../external_inner/fd_delivery/fd_var.rs"),
    include_str!("../external_inner/guards_diag/mod.rs"),
    include_str!("../external_inner/guards_diag/sigint_guards.rs"),
    include_str!("../external_inner/guards_diag/spawn_diag.rs"),
    include_str!("../external_inner/guards_diag/env_command.rs"),
);
const SRC_PIPELINE: &str = concat!(
    include_str!("../pipeline_exec/mod.rs"),
    include_str!("../pipeline_exec/helpers.rs"),
    include_str!("../pipeline_exec/stage_exec/word_prepare.rs"),
    include_str!("../pipeline_exec/stage_exec/outer.rs"),
    include_str!("../pipeline_exec/stage_exec/mod.rs"),
    include_str!("../pipeline_exec/stage_exec/stage0_input.rs"),
    include_str!("../pipeline_exec/inline_filters.rs"),
);
const SRC_COMSUB: &str = concat!(
    include_str!("../command_substitution/mod.rs"),
    include_str!("../command_substitution/body_normalize.rs"),
    include_str!("../command_substitution/body_scan/mod.rs"),
    include_str!("../command_substitution/body_scan/errors_and_helpers.rs"),
    include_str!("../command_substitution/layout.rs"),
);
const SRC_COMSUB_PIPELINES: &str = concat!(
    include_str!("../command_substitution_pipelines/mod.rs"),
    include_str!("../command_substitution_pipelines/heredoc_and_timed.rs"),
);
const SRC_COMSUB_VALUES: &str = concat!(
    include_str!("../command_substitution_values/mod.rs"),
    include_str!("../command_substitution_values/segments/mod.rs"),
    include_str!("../command_substitution_values/segments/body_and_expand.rs"),
);
const SRC_LOOKUP_PATHS: &str = include_str!("../lookup_paths.rs");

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
        "rmdir", "sed", "touch", "tty", "tput", "grep", "head", "tr", "wc", "yes", "sort", "diff",
        "time",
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
            "uname", "arch", "stty", "sleep", "dirname", "basename", "cat", "chmod", "cp", "env",
            "mkdir", "mkfifo", "rm", "rmdir", "sed", "touch", "tty", "tput",
        ])
    );
    for row in COMMAND_REGISTRY {
        match row.class {
            ClaimClass::HiddenFastpath | ClaimClass::Fastpath | ClaimClass::EmulatedExternal => {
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
