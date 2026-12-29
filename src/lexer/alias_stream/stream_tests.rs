//! Unit tests for `alias_stream`.

use super::*;
use std::collections::HashMap;

fn lookup_for(
    table: HashMap<&'static str, (&'static str, bool)>,
) -> impl Fn(&str) -> Option<(String, bool)> {
    move |word: &str| {
        table
            .get(word)
            .map(|(value, next)| (value.to_string(), *next))
    }
}

/// Drive the streaming scanner line by line over `source` and
/// assert the streaming contract against the batch expander:
/// committed output is always a prefix of the batch expansion of
/// the input fed so far; whenever the scanner is not parked it is
/// EXACTLY that expansion; the final flush completes it.
fn assert_stream_matches_batch(source: &str, lookup: &AliasLookup<'_>, posix: bool) {
    let mut scanner = AliasStreamScanner::new(lookup, posix);
    let mut committed = String::new();
    let mut fed = String::new();
    for line in source.split_inclusive('\n') {
        scanner.push_line(line);
        committed.push_str(&scanner.take_committed());
        fed.push_str(line);
        let batch = expand_aliases_in_source(&fed, lookup, posix);
        assert!(
            batch.starts_with(&committed),
            "committed {committed:?} is not a prefix of batch {batch:?} after feeding {fed:?}"
        );
        if !scanner.parked() {
            assert_eq!(
                committed, batch,
                "unparked committed output must equal the batch expansion after {fed:?}"
            );
        }
    }
    committed.push_str(&scanner.finish());
    assert_eq!(
        committed,
        expand_aliases_in_source(source, lookup, posix),
        "final streaming expansion must equal the batch expansion of {source:?}"
    );
}

fn std_table() -> HashMap<&'static str, (&'static str, bool)> {
    HashMap::from([
        ("ll", ("ls -l", false)),
        ("ec", ("echo", false)),
        ("switch", ("case", false)),
        ("foo", ("echo 'Error:", false)),
        ("c", ("< ", false)),
        ("trail", ("echo ", true)),
        ("nums", ("echo 0", false)),
        ("self", ("self -x", false)),
    ])
}

#[test]
fn stream_matches_batch_plain_and_chains() {
    let table = lookup_for(std_table());
    let lookup = &table as &AliasLookup<'_>;
    assert_stream_matches_batch("ll /tmp\nec hi there\n", lookup, false);
    assert_stream_matches_batch("trail ll\nec one; ll two &\n", lookup, false);
    assert_stream_matches_batch("self again\nnums>&2\n", lookup, false);
    assert_stream_matches_batch("echo no aliases here\nplain words stay\n", lookup, false);
}

#[test]
fn stream_matches_batch_values_spanning_lines() {
    let table = lookup_for(std_table());
    let lookup = &table as &AliasLookup<'_>;
    // Unclosed quote inside the value continues into the next line.
    assert_stream_matches_batch("foo bar'\nfoo baz\n", lookup, false);
    // Value-introduced redirection operator takes the next word as target.
    assert_stream_matches_batch("ec a2 c file\n", lookup, false);
}

/// rubash#3813: the streaming phases must agree with the batch
/// expander on the alias-introduced group whose comsub body holds a
/// `#` comment with an odd number of apostrophes — the batch twin
/// used to swallow the closing alias `E` behind a phantom quote,
/// and the streaming pre-pass (which already skips comments via
/// skip_parenthesized_unit_corrected) must not diverge from it.
#[test]
fn stream_matches_batch_comsub_comment_quote() {
    let mut raw = std_table();
    raw.insert("T", ("{ f() {", false));
    raw.insert("E", ("}; }", false));
    let table = lookup_for(raw);
    let lookup = &table as &AliasLookup<'_>;
    assert_stream_matches_batch(
        "T\n  v=$(echo hi # don't\n)\n  echo \"v=[$v]\"\nE\nf\necho done\n",
        lookup,
        false,
    );
    // Funsub twin: the `${ ... }` body with the same comment shape.
    assert_stream_matches_batch(
        "T\n  v=${ echo hi # don't\n}\n  echo \"v=[$v]\"\nE\nf\necho done\n",
        lookup,
        false,
    );
}

/// rubash#2653: a multi-line alias DEFINITION read while the
/// table is live parks the pre-pass on its open quote. The park
/// must retire once the closing line is fed — a throttle deadline
/// with a 2048-char floor stranded it for the rest of any shorter
/// input, and park_needs_batch did not cover the stale park, so
/// the grouped driver's gather read it as "unterminated by
/// construction" and swallowed the rest of the script into one
/// read unit. After the closing line the scanner must either be
/// unparked or owe the caller a batch verdict, and the released
/// text must total exactly the batch expansion.
#[test]
fn multiline_alias_definition_park_retires_on_closing_line() {
    let mut raw: HashMap<&'static str, (&'static str, bool)> = HashMap::new();
    raw.insert("foo1", ("echo one; echo two", false));
    raw.insert("foo2", ("echo three\necho four", false));
    let table = lookup_for(raw);
    let lookup = &table as &AliasLookup<'_>;
    let mut scanner = AliasStreamScanner::new(lookup, false);
    scanner.push_line("alias foo1='echo one; echo two'\n");
    scanner.push_line("alias foo2='echo three\n");
    assert!(
        scanner.parked(),
        "the open quote of the multi-line definition parks the scanner"
    );
    scanner.push_line("echo four'\n");
    assert!(
        !scanner.parked() || scanner.park_needs_batch(),
        "the closing line retires the park or marks it batch-owed"
    );
    let fed = "alias foo1='echo one; echo two'\nalias foo2='echo three\necho four'\n";
    let mut total = scanner.take_committed();
    total.push_str(&scanner.finish());
    assert_eq!(total, expand_aliases_in_source(fed, lookup, false));
}

#[test]
fn stream_matches_batch_comsub_bodies() {
    let table = lookup_for(std_table());
    let lookup = &table as &AliasLookup<'_>;
    assert_stream_matches_batch("x=$(ec inner)\nec $x\n", lookup, false);
    assert_stream_matches_batch(
        "out=$(switch foo in\n  foo) ec hit ;;\nesac)\n",
        lookup,
        false,
    );
    assert_stream_matches_batch("y=$(ec one\nec two)\nll\n", lookup, false);
    assert_stream_matches_batch("z=${ ec funsub; }\n", lookup, false);
}

#[test]
fn stream_matches_batch_heredocs() {
    let table = lookup_for(std_table());
    let lookup = &table as &AliasLookup<'_>;
    assert_stream_matches_batch(
        "cat <<EOF\nll not expanded in body\n$(ec in body phase)\nEOF\nll after\n",
        lookup,
        false,
    );
    assert_stream_matches_batch("cat <<-'EOT'\n\tbody\n\tEOT\nec done\n", lookup, false);
    assert_stream_matches_batch(
        "ec start <<A && cat <<B\nbody a\nA\nbody b\nB\n",
        lookup,
        false,
    );
}

#[test]
fn stream_matches_batch_compound_assign_and_cond() {
    let table = lookup_for(std_table());
    let lookup = &table as &AliasLookup<'_>;
    assert_stream_matches_batch("arr=(one ll three)\nec ${arr[1]}\n", lookup, false);
    assert_stream_matches_batch("arr=(\n  ec elem\n  two\n)\nll\n", lookup, false);
    assert_stream_matches_batch("[[ ll == ll ]] && ec yes\n", lookup, false);
    assert_stream_matches_batch("case x in\n  a) ec A ;;\n  *) ll ;;\nesac\n", lookup, false);
}

#[test]
fn stream_matches_batch_multiline_units() {
    let table = lookup_for(std_table());
    let lookup = &table as &AliasLookup<'_>;
    // Unclosed quote across lines, continued words, open comsub.
    assert_stream_matches_batch("ec 'one\ntwo'\nll\n", lookup, false);
    assert_stream_matches_batch("ec a \\\n  b\n", lookup, false);
    assert_stream_matches_batch("ec $(nested $(deep)\nspan)\n", lookup, false);
    assert_stream_matches_batch("((arith + 1))\nec after\n", lookup, false);
    assert_stream_matches_batch("(ec sub\nshell)\n", lookup, false);
}

#[test]
fn stream_matches_batch_posix_order() {
    let mut table = std_table();
    table.insert("for", ("echo", false));
    let table = lookup_for(table);
    let lookup = &table as &AliasLookup<'_>;
    assert_stream_matches_batch("for i in a b; do ec $i; done\n", lookup, true);
    assert_stream_matches_batch("for i in a b; do ec $i; done\n", lookup, false);
}
