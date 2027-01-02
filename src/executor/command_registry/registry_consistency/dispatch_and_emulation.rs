use super::*;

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
        let registered: BTreeSet<String> = names.intersection(&registry_names()).cloned().collect();
        assert_eq!(registered, claims(entry), "dispatch drift at {entry:?}");
        let unregistered: BTreeSet<String> = names.difference(&registry_names()).cloned().collect();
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
