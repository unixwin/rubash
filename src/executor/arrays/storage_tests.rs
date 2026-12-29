use super::*;
use crate::shell::{ShellValue, VariableStore};
use std::collections::BTreeMap;

#[test]
fn quoted_member_inverse_agrees_with_storage_unquote() {
    for value in ["", "  ", "a b", "C:/x/y", "a+=b", "dir/file_1.rs", "-a,b:c"] {
        let quoted = quote_array_value(value);
        assert_eq!(plain_quoted_member(&quoted), Some(value));
        assert_eq!(
            decode_rendered_array_value(&quoted),
            unquote_storage_value(&quoted)
        );
    }
    let escaped_ansi_c_quote = format!("\"{LITERAL_CHAR_ESCAPE}{ANSI_C_QUOTE_MARKER}\"");
    for raw in [
        "",
        "\"",
        "'a'",
        r#""x"y""#,
        r#""x\\y""#,
        r#""x\"y""#,
        r#""$v""#,
        r#""[1]=x""#,
        r#""*""#,
        r#""雪""#,
        "\"\x11a\"",
        escaped_ansi_c_quote.as_str(),
    ] {
        assert_eq!(plain_quoted_member(raw), None, "{raw:?}");
        assert_eq!(decode_rendered_array_value(raw), unquote_storage_value(raw));
    }
}

#[test]
fn indexed_range_respects_sparse_offsets_and_empty_values() {
    use super::super::array_parameter_slice as slice;

    let text = format!("{STORAGE_WORD_PREFIX_STR}([9]=\"old\" [2]=\"a b\" [5]=\"\" [9]=\"tail\")");
    assert_eq!(slice(&text, 3, Some(2)), ["", "tail"]);
    assert_eq!(slice(&text, -5, Some(1)), [""]);
    assert_eq!(slice(&text, -1, None), ["tail"]);
    assert_eq!(slice(&text, -10, None), ["a b", "", "tail"]);
    assert!(slice(&text, -11, None).is_empty());
    assert!(slice(&text, 10, None).is_empty());
    assert!(slice(&text, 2, Some(0)).is_empty());
    assert!(slice("()", -1, None).is_empty());
}

#[test]
fn indexed_member_bind_preserves_word_boundaries_and_sparse_index() {
    let vars = crate::shell::var_table::VarTable::default();
    let cwd = std::path::Path::new(".");
    let decode = |base, rhs| {
        super::super::append_array_value(base, None, rhs, "a", false, Some(" :"), &vars, cwd)
            .unwrap()
    };
    let result = decode(
        "()",
        r#"("one two" "" "a+=b" [5]=middle "C:/x y" "a:b" "雪" "*")"#,
    );
    assert_eq!(
        result.entries.unwrap(),
        BTreeMap::from([
            (0, "one two".to_string()),
            (1, String::new()),
            (2, "a+=b".to_string()),
            (5, "middle".to_string()),
            (6, "C:/x y".to_string()),
            (7, "a:b".to_string()),
            (8, "雪".to_string()),
            (9, "*".to_string()),
        ])
    );
    let append = decode("(seed)", r#"("a b" "")"#);
    assert!(append.appended_only);
    assert_eq!(
        append.appended,
        [(1, "a b".to_string()), (2, String::new())]
    );
    let scalar = decode("(seed)", r#""a b""#);
    assert_eq!(scalar.entries.unwrap()[&0], "seed\"a b\"");
}

#[test]
fn indexed_member_bind_keeps_integer_and_case_attributes() {
    let mut vars = crate::shell::var_table::VarTable::default();
    mark_env_name(&mut vars, super::super::UPPERCASE_VARS, "a");
    let cwd = std::path::Path::new(".");
    let decode = |rhs, integer| {
        super::super::append_array_value("()", None, rhs, "a", integer, None, &vars, cwd)
            .unwrap()
            .entries
            .unwrap()
    };
    assert_eq!(decode(r#"("a b")"#, false)[&0], "A B");
    assert_eq!(decode(r#"("2+3")"#, true)[&0], "5");
}

#[test]
fn equal_last_index_and_long_prefix_have_one_final_value() {
    assert_eq!(
        rendered_array_values(r#"([1]="first" [1]="last")"#),
        ["last"]
    );
    let mut text = String::from("(");
    for i in 0..256 {
        text.push_str(&format!("[{i}]=\"v{i}\" "));
    }
    text.push_str("[255]=\"replacement\")");
    let values = rendered_array_values(&text);
    assert_eq!(values.len(), 256);
    assert_eq!(values[0], "v0");
    assert_eq!(values[254], "v254");
    assert_eq!(values[255], "replacement");
}

#[test]
fn empty_replacement_transfers_map_but_populated_append_keeps_delta() {
    let vars = crate::shell::var_table::VarTable::default();
    let cwd = std::path::Path::new(".");
    let decode = |base, rhs| {
        super::super::append_array_value(base, None, rhs, "a", false, None, &vars, cwd).unwrap()
    };
    let replacement = decode("()", "(first second)");
    assert!(!replacement.appended_only);
    assert!(replacement.appended.is_empty());
    assert!(replacement.bad_subscript.is_none());
    assert_eq!(
        replacement.entries.unwrap(),
        BTreeMap::from([(0, "first".to_string()), (1, "second".to_string())])
    );
    let partial = decode("()", "(first [-5]=oops ignored)");
    assert!(partial.bad_subscript.is_some());
    assert_eq!(
        partial.entries.unwrap(),
        BTreeMap::from([(0, "first".to_string())])
    );
    let append = decode("(first)", "(second)");
    assert!(append.appended_only);
    assert!(append.entries.is_none());
    assert_eq!(append.appended, [(1, "second".to_string())]);
}

#[test]
fn ordered_array_render_matches_reference_and_preserves_bytes() {
    let values = ["", "a b", "x\\", "a\" b", "'$", "tab\t", "\n", "雪", "😀"];
    for stride in [1, 7] {
        let entries: BTreeMap<_, _> = values
            .iter()
            .enumerate()
            .map(|(n, v)| (n * stride, v.to_string()))
            .collect();
        let reference = entries
            .iter()
            .map(|(i, v)| format!("[{i}]={}", quote_array_value(v)))
            .collect::<Vec<_>>()
            .join(" ");
        let storage = format_indexed_array_storage(entries.clone());
        assert_eq!(storage, format!("{STORAGE_WORD_PREFIX_STR}({reference})"));
        assert_eq!(array_values(&storage), values);
        assert_eq!(indexed_array_entries_uncached(&storage), entries);
    }
    assert_eq!(
        format_indexed_array_values(Vec::new()),
        format!("{STORAGE_WORD_PREFIX_STR}()")
    );
}

#[test]
fn unordered_or_duplicate_mirror_uses_last_value_in_index_order() {
    let text = "([9]=\"first\" bad [1]=\"a b\"\u{2003}[9]=\"last\" [11]=$'c\\nd')";
    assert_eq!(rendered_array_values(text), ["a b", "last", "c\nd"]);
    assert_eq!(rendered_array_values("invalid"), Vec::<String>::new());
}

fn readonly_indexed_store(name: &str, values: &[&str]) -> VariableStore {
    let mut store = VariableStore::default();
    store.set_scalar(name, "").unwrap();
    let entries: BTreeMap<i64, String> = values
        .iter()
        .enumerate()
        .map(|(index, value)| (index as i64, value.to_string()))
        .collect();
    let variable = store.get_mut(name).unwrap();
    variable.value = ShellValue::IndexedArray(entries);
    variable.readonly = true;
    store
}

fn usize_entries(values: &[&str]) -> BTreeMap<usize, String> {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| (index, value.to_string()))
        .collect()
}

#[test]
fn readonly_refusal_drops_typed_cell_reads_fall_back_to_mirror() {
    // storage.rs:432-436: a refused write (readonly typed cell while the
    // mirror write still lands, e.g. `read -a` on a readonly array) must
    // not leave the structured cell shadowing the mirror — drop it so
    // reads fall back to the mirror projection.
    let mut store = readonly_indexed_store("RUBASH_DIRTY_RO", &["old0", "old1"]);
    let fresh = usize_entries(&["new0", "new1"]);
    sync_typed_indexed_array(&mut store, "RUBASH_DIRTY_RO", &fresh);
    assert!(
        store.get("RUBASH_DIRTY_RO").is_none(),
        "refused sync must drop the stale typed cell"
    );
    // The landed mirror still serves the fresh values.
    let mirror = format_indexed_array_storage(fresh);
    assert_eq!(array_value_at(&mirror, 0).as_deref(), Some("new0"));
    assert_eq!(array_value_at(&mirror, 1).as_deref(), Some("new1"));
}

#[test]
fn readonly_refusal_drops_typed_cell_on_dense_replace() {
    // Same contract through the dense replacer used by `read -a` /
    // declare sync writers: refusal drops the cell, the mirror stays
    // authoritative.
    let mut store = readonly_indexed_store("RUBASH_DIRTY_RO2", &["old0"]);
    replace_typed_indexed_array(&mut store, "RUBASH_DIRTY_RO2", ["new0"]);
    assert!(
        store.get("RUBASH_DIRTY_RO2").is_none(),
        "refused replace must drop the stale typed cell"
    );
    let mirror = format_indexed_array_values(vec!["new0".to_string()]);
    assert_eq!(array_value_at(&mirror, 0).as_deref(), Some("new0"));
}

#[test]
fn clean_negative_literal_admits_only_dash_nonzero_digits() {
    // The negative-subscript fast lane (executor.rs) must admit exactly
    // the spellings whose shell-arithmetic value equals the literal:
    // `-[1-9][0-9]*`. A leading zero is octal (`-08` is an evalexp
    // error, `-0` is element 0), and whitespace/quotes/signs/expansions
    // keep the full expand+evalexp pipeline with its diagnostics.
    assert_eq!(clean_negative_literal_subscript("-1"), Some(-1));
    assert_eq!(clean_negative_literal_subscript("-10"), Some(-10));
    assert_eq!(clean_negative_literal_subscript("-0"), None);
    assert_eq!(clean_negative_literal_subscript("-08"), None);
    assert_eq!(clean_negative_literal_subscript("-01"), None);
    assert_eq!(clean_negative_literal_subscript("1"), None);
    assert_eq!(clean_negative_literal_subscript("-"), None);
    assert_eq!(clean_negative_literal_subscript("--1"), None);
    assert_eq!(clean_negative_literal_subscript("- 1"), None);
    assert_eq!(clean_negative_literal_subscript("-1 "), None);
    assert_eq!(clean_negative_literal_subscript(" -1"), None);
    assert_eq!(clean_negative_literal_subscript("'-1'"), None);
    assert_eq!(clean_negative_literal_subscript("-$i"), None);
    assert_eq!(clean_negative_literal_subscript(""), None);
    // i64 overflow rides the slow path (whose i128 evalexp owns the
    // diagnostic), exactly like any other rejected spelling.
    assert_eq!(
        clean_negative_literal_subscript("-99999999999999999999"),
        None
    );
}

#[test]
fn indexed_mirror_segment_append_matches_full_render() {
    // The write-path in-place append must stay byte-identical to the
    // canonical renderer for every value shape: plain double-quotable
    // values (the numeric fill-loop case) go through the direct push,
    // and anything the quoter special-cases still rides
    // `quote_array_value`. This is the `declare -p` correctness bar for
    // `append_indexed_mirror_segments`.
    let values = [
        "0",
        "7999",
        "plain value",
        "",
        "a\"b",
        "a$b",
        "a`b",
        "a\\b",
        "a(b",
        "$'x'",
        "a b c",
    ];
    let mut entries: BTreeMap<usize, String> = BTreeMap::new();
    let mut table = crate::shell::var_table::VarTable::default();
    table.insert("m".to_string(), format!("{STORAGE_WORD_PREFIX_STR}()"));
    for (index, value) in values.iter().enumerate() {
        entries.insert(index, (*value).to_string());
        assert!(append_indexed_mirror_segments(
            &mut table,
            "m",
            std::iter::once((index, *value)),
        ));
    }
    let rendered = format_indexed_array_storage(entries);
    assert_eq!(table.get("m").map(String::as_str), Some(rendered.as_str()));
}

#[test]
fn canonical_mark_after_append_means_a_full_render_agrees() {
    // `cut_mirror_segment` trusts the mark: whenever an appended segment
    // keeps it, re-rendering the parsed string must change nothing.
    let mut values: Vec<String> = [
        "plain",
        "",
        "a\"b",
        "a'b",
        "a$b",
        "a`b",
        "a\\b",
        "\\",
        "\") [9]=\"",
        " [1]=\"y",
        "$'x'",
        "a\nb",
        "a\tb",
        "é",
    ]
    .map(str::to_string)
    .to_vec();
    // Control, format and private-use (carrier) characters.
    for code in [1, 0x7f, 0x85, 0x200b, 0xe000, 0xe010, 0xe400, 0xef80] {
        values.extend(char::from_u32(code).map(|ch| format!("a{ch}b")));
    }
    for value in &values {
        for tail in [false, true] {
            let mut table = crate::shell::var_table::VarTable::default();
            table.insert("a".to_string(), format!("{STORAGE_WORD_PREFIX_STR}()"));
            table.mark_canonical_array("a");
            if tail {
                let segments = [(0, value.as_str()), (7, "z")];
                assert!(append_indexed_tail_segments(&mut table, "a", segments).is_some());
            } else {
                assert!(append_indexed_element_segment(
                    &mut table, "a", 0, value, false
                ));
            }
            if value == "plain" {
                assert!(table.is_canonical_array("a"), "the mark survives");
            }
            if table.is_canonical_array("a") {
                let mirror = table.get("a").cloned().unwrap_or_default();
                let rendered = format_indexed_array_storage(indexed_array_entries(&mirror));
                assert_eq!(mirror, rendered, "value {value:?}");
            }
        }
    }
}

#[test]
fn assoc_upsert_reports_new_overwrite_and_missing_cell() {
    // The fast-append budget spends only on an OVERWRITE (a new key adds no
    // duplicate segment, so a fill stays compact), so the upsert outcome
    // must distinguish the two. A cell the append cannot sync reports
    // NoCell so the caller forces a canonical re-sync.
    let mut store = VariableStore::default();
    assert_eq!(
        upsert_typed_assoc_element(&mut store, "A", "k", "v"),
        AssocElementUpsert::NoCell,
        "no cell yet"
    );
    store.set_scalar("A", "").unwrap();
    store.get_mut("A").unwrap().value =
        ShellValue::AssociativeArray(std::collections::HashMap::new());
    assert_eq!(
        upsert_typed_assoc_element(&mut store, "A", "k", "v"),
        AssocElementUpsert::NewKey
    );
    assert_eq!(
        upsert_typed_assoc_element(&mut store, "A", "k", "v2"),
        AssocElementUpsert::Overwrote
    );
    assert_eq!(store.associative_element("A", "k"), Some("v2"));
    // A readonly cell is dropped behind the mirror write and reports
    // NoCell so reads fall back and the next canonical write re-syncs.
    store.get_mut("A").unwrap().readonly = true;
    assert_eq!(
        upsert_typed_assoc_element(&mut store, "A", "k", "v3"),
        AssocElementUpsert::NoCell
    );
    assert!(store.get("A").is_none(), "readonly cell dropped");
}

#[test]
fn find_bytes_agrees_with_str_find_across_block_edges() {
    let needle = "[k7]=";
    for before in [0, 1, 58, 59, 60, 63, 64, 65, 127, 128, 200] {
        for after in [0, 1, 63, 64, 70] {
            let hay = ["[".repeat(before).as_str(), needle, &"=".repeat(after)].concat();
            for from in [0, 1, before, before + 1] {
                let want = hay
                    .get(from..)
                    .and_then(|rest| rest.find(needle))
                    .map(|at| at + from);
                assert_eq!(find_bytes(hay.as_bytes(), needle.as_bytes(), from), want);
            }
        }
    }
}

#[test]
fn find_segments_takes_every_shadowed_segment_and_no_quoted_text() {
    let filler = "[f]=1 ".repeat(30);
    let body = format!("[k]=old [v]=\"x [k]=new y\" {filler}[k]=new");
    let found = find_segments(&body, "[k]=", "[k]=new", &[]).expect("editable");
    let cut: Vec<&str> = found.iter().map(|&(a, b)| &body[a..b]).collect();
    assert_eq!(cut, ["[k]=old", "[k]=new"]);
    // The last segment must be the live binding.
    assert_eq!(find_segments(&body, "[k]=", "[k]=old", &[]), None);
    // Spellings a re-render would change are left to the full path.
    let other = [String::from("[\"k\"]=")];
    assert_eq!(
        find_segments("[\"k\"]=1 [k]=2", "[k]=", "[k]=2", &other),
        None
    );
    assert_eq!(find_segments("[a]=$'x' [k]=2", "[k]=", "[k]=2", &[]), None);
    assert_eq!(find_segments("[a]=\t [k]=2", "[k]=", "[k]=2", &[]), None);
}

#[test]
fn quote_state_counts_parity_across_blocks_and_escapes() {
    let long = ["\"", &"a".repeat(200)].concat();
    assert_eq!(quote_state(long.as_bytes(), false), Some(true));
    assert_eq!(quote_state(long.as_bytes(), true), Some(false));
    assert_eq!(quote_state(br#""a\"b""#, false), Some(false));
    assert_eq!(quote_state(br"a\b", false), None);
}
