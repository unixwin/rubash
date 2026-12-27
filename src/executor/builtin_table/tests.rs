use super::super::command_registry;
use super::*;

#[test]
fn table_has_61_sorted_unique_rows() {
    assert_eq!(BUILTIN_TABLE.len(), 61);
    let mut names: Vec<&str> = BUILTIN_TABLE.iter().map(|row| row.name).collect();
    let sorted = {
        let mut s = names.clone();
        s.sort();
        s
    };
    assert_eq!(names, sorted, "table rows must be sorted by name");
    names.dedup();
    assert_eq!(names.len(), 61, "table rows must be unique");
}

#[test]
fn builtin_lookup_matches_exact_table_membership() {
    let check = |name: &str| {
        let expected = BUILTIN_TABLE.iter().find(|row| row.name == name);
        assert_eq!(builtin_table_row(name), expected, "{name:?}");
    };
    for row in BUILTIN_TABLE {
        check(row.name);
        check(&row.name.to_ascii_uppercase());
        check(&format!("{}x", row.name));
        // Prefixes can themselves be names (read, readarray, readonly).
        for (end, _) in row.name.char_indices() {
            check(&row.name[..end]);
        }
    }
    for byte in 0..=127u8 {
        check(&char::from(byte).to_string());
    }
    for name in [
        "",
        "env",
        "true\0",
        "[[",
        "readα",
        "函数",
        "\u{10000}",
        "/bin/test",
    ] {
        check(name);
    }
}

#[test]
fn table_special_names_match_special_builtins() {
    let mut expected: Vec<&str> = command_registry::SPECIAL_BUILTINS.to_vec();
    expected.sort();
    let mut got = table_special_builtin_names();
    got.sort();
    assert_eq!(got, expected);
    assert_eq!(got.len(), 16);
}

#[test]
fn table_flags_match_gnu_shell_builtins() {
    // The oracle's generated shell_builtins table
    // (build-gnu/bash-5.3/builtins/builtins.c), masked to the six
    // flag bits this table records. The table is GNU's 61 rows
    // exactly (rubash#3951: no `env` extension row).
    let expected: &[(&str, u8)] = &[
        (".", 0x01 | 0x08),
        (":", 0x01 | 0x08),
        ("[", 0x01 | 0x80),
        ("alias", 0x01 | 0x20 | 0x10),
        ("bg", 0x01 | 0x20),
        ("bind", 0x01),
        ("break", 0x01 | 0x08),
        ("builtin", 0x01),
        ("caller", 0x01),
        ("cd", 0x01 | 0x20),
        ("command", 0x01 | 0x20),
        ("compgen", 0x01),
        ("complete", 0x01),
        ("compopt", 0x01),
        ("continue", 0x01 | 0x08),
        ("declare", 0x01 | 0x10 | 0x40 | 0x80),
        ("dirs", 0x01),
        ("disown", 0x01),
        ("echo", 0x01),
        ("enable", 0x01),
        ("eval", 0x01 | 0x08),
        ("exec", 0x01 | 0x08),
        ("exit", 0x01 | 0x08),
        ("export", 0x01 | 0x08 | 0x10),
        ("false", 0x01 | 0x20),
        ("fc", 0x01 | 0x20),
        ("fg", 0x01 | 0x20),
        ("getopts", 0x01 | 0x20),
        ("hash", 0x01 | 0x20),
        ("help", 0x01),
        ("history", 0x01),
        ("jobs", 0x01 | 0x20),
        ("kill", 0x01 | 0x20),
        ("let", 0x01 | 0x80),
        ("local", 0x01 | 0x10 | 0x40 | 0x80),
        ("logout", 0x01),
        ("mapfile", 0x01),
        ("popd", 0x01),
        ("printf", 0x01 | 0x80),
        ("pushd", 0x01),
        ("pwd", 0x01 | 0x20),
        ("read", 0x01 | 0x20 | 0x80),
        ("readarray", 0x01),
        ("readonly", 0x01 | 0x08 | 0x10),
        ("return", 0x01 | 0x08),
        ("set", 0x01 | 0x08),
        ("shift", 0x01 | 0x08),
        ("shopt", 0x01),
        ("source", 0x01 | 0x08),
        ("suspend", 0x01),
        ("test", 0x01 | 0x80),
        ("times", 0x01 | 0x08),
        ("trap", 0x01 | 0x08),
        ("true", 0x01 | 0x20),
        ("type", 0x01 | 0x20),
        ("typeset", 0x01 | 0x10 | 0x40 | 0x80),
        ("ulimit", 0x01 | 0x20),
        ("umask", 0x01 | 0x20),
        ("unalias", 0x01 | 0x20),
        ("unset", 0x01 | 0x08 | 0x80),
        ("wait", 0x01 | 0x20 | 0x80),
    ];
    assert_eq!(expected.len(), 61);
    for (name, bits) in expected {
        let row = builtin_table_row(name).unwrap_or_else(|| panic!("no row for {name}"));
        assert_eq!(row.flags.0, *bits, "flags mismatch for {name}");
    }
}

#[test]
fn table_docs_all_resolve() {
    // Every row has a help topic (rubash#3951 removed the one
    // `env` row, the only row that carried `DocId::None`).
    for row in BUILTIN_TABLE {
        let DocId::Topic(name) = row.doc;
        assert_eq!(name, row.name, "doc key must be the row name");
        assert!(
            row.doc.short_doc().is_some(),
            "no help topic for {}",
            row.name
        );
    }
}

#[test]
fn table_introspection_matches_registry_rows() {
    for row in BUILTIN_TABLE {
        let reg = command_registry::registry_row(row.name)
            .unwrap_or_else(|| panic!("no registry row for {}", row.name));
        assert_eq!(
            row.introspection, reg.introspection,
            "introspection mismatch for {}",
            row.name
        );
    }
}

#[test]
fn table_covers_registry_builtins() {
    // The reverse direction of `table_introspection_matches_registry_rows`:
    // every registry row with `Introspection::Builtin` is a table row,
    // so `is_table_builtin_name` is exactly
    // `is_static_introspection_builtin`.
    for row in command_registry::COMMAND_REGISTRY {
        if row.introspection == command_registry::Introspection::Builtin {
            assert!(
                builtin_table_row(row.name).is_some(),
                "registry builtin {} has no table row",
                row.name
            );
        }
    }
}

#[test]
fn table_help_entry_set_is_the_def_truth() {
    // False exactly for the six rows with no --help entry:
    // the four NoScan builtins whose .def never checks
    // (--help is an operand or ignored) and the two Grammar
    // builtins whose own parser takes --help as an operand.
    let false_rows: Vec<&str> = BUILTIN_TABLE
        .iter()
        .filter(|row| !row.help_entry)
        .map(|row| row.name)
        .collect();
    assert_eq!(false_rows, [":", "[", "echo", "false", "test", "true"]);
    // Every Getopt row has the entry (ISHELP in option position).
    for row in BUILTIN_TABLE {
        if matches!(row.opt_spec, OptSpec::Getopt(_)) {
            assert!(
                row.help_entry,
                "{} is Getopt but has no help entry",
                row.name
            );
        }
    }
}

#[test]
fn primary_projection_matches_dispatch_table() {
    let expected: Vec<(&str, PrimarySlot)> = command_registry::PRIMARY_DISPATCH
        .iter()
        // The primary table's two non-builtin entries: the `sleep`
        // fast path and the `env` emulated-external claim
        // (rubash#3951) keep their dispatch arms without table rows.
        .filter(|(name, _)| *name != "sleep" && *name != "env")
        .copied()
        .collect();
    assert_eq!(primary_projection(), expected);
}

#[test]
fn late_projection_matches_dispatch_table() {
    let non_builtin = [
        "((", "[[", "arch", "basename", "dirname", "stty", "time", "uname",
    ];
    let expected: Vec<(&str, LateSlot)> = command_registry::LATE_DISPATCH
        .iter()
        .filter(|(name, _)| !non_builtin.contains(name))
        .copied()
        .collect();
    assert_eq!(late_projection(), expected);
}

#[test]
fn cmd_primary_projection_matches_dispatch_table() {
    let expected: Vec<(&str, CmdPrimarySlot)> = command_registry::CMD_PRIMARY_DISPATCH.to_vec();
    assert_eq!(cmd_primary_projection(), expected);
}

#[test]
fn cmd_late_projection_matches_dispatch_table() {
    let non_builtin = ["arch", "basename", "dirname", "stty", "uname"];
    let expected: Vec<(&str, LateSlot)> = command_registry::CMD_LATE_DISPATCH
        .iter()
        .filter(|(name, _)| !non_builtin.contains(name))
        .copied()
        .collect();
    assert_eq!(cmd_late_projection(), expected);
}

#[test]
fn pipeline_projection_matches_dispatch_table() {
    let non_builtin = ["cat", "grep", "head", "sed", "tput", "tr", "wc"];
    let expected: Vec<(&str, PipelineSlot)> = command_registry::PIPELINE_STAGE
        .iter()
        .filter(|(name, _)| !non_builtin.contains(name))
        .copied()
        .collect();
    assert_eq!(pipeline_projection(), expected);
}

#[test]
fn every_handler_is_claimed_on_some_path() {
    for row in BUILTIN_TABLE {
        let claimed = row.handler.primary_slot().is_some()
            || row.handler.late_slot().is_some()
            || row.handler.cmd_primary_slot().is_some()
            || row.handler.cmd_late_slot().is_some()
            || row.handler.pipeline_slot().is_some();
        assert!(claimed, "{} is claimed on no path", row.name);
    }
}

#[test]
fn opt_specs_are_verbatim_def_strings() {
    // Spot pins for the specs that are easy to get wrong: the
    // dynamic ones, the plus-mode ones, and the leading-colon one.
    let spec = |name: &str| builtin_table_row(name).unwrap().opt_spec;
    // set's spec is flags.c:372-382's built optflags: '+' +
    // shell_flags[] letters + "o;". The Phase 0 census carried
    // a stray `l` — flags.c:188-190 keeps `l` out of
    // shell_flags[] under `#if 0`, so it is not in optflags
    // (Phase 3 correction; `set -l` is an invalid option in
    // GNU, and with `l` in the spec the scan would have let it
    // through to the apply loop at the wrong status).
    assert_eq!(spec("set"), OptSpec::Getopt("+abefhikmnprtuvxBCEHPTo;"));
    assert_eq!(
        spec("ulimit"),
        OptSpec::Getopt("aSHP;R;T;b;c;d;e;f;i;k;l;m;n;p;q;r;s;t;u;v;w;x;")
    );
    assert_eq!(spec("declare"), OptSpec::Getopt("+acfgilnprtuxAFGI"));
    assert_eq!(spec("local"), OptSpec::Getopt("+acfgilnprtuxAFGI"));
    assert_eq!(spec("typeset"), OptSpec::Getopt("+acfgilnprtuxAFGI"));
    assert_eq!(spec("compopt"), OptSpec::Getopt("+o:DEI"));
    assert_eq!(spec("fc"), OptSpec::Getopt(":e:lnrs"));
    assert_eq!(spec("cd"), OptSpec::Getopt("eLP@"));
    assert_eq!(spec("source"), OptSpec::Getopt("p:"));
    assert_eq!(spec("."), OptSpec::Getopt("p:"));
    assert_eq!(spec("export"), OptSpec::Getopt("aAfnp"));
    assert_eq!(spec("kill"), OptSpec::Grammar);
    assert_eq!(spec("test"), OptSpec::Grammar);
    assert_eq!(spec(":"), OptSpec::NoScan);
    assert_eq!(spec("echo"), OptSpec::NoScan);
}
