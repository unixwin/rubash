use super::super::{fold_indexed_storage_dupes, push_assoc_value_parsed};
use super::*;
use crate::executor::markers::{
    COMPOUND_EXPANSION_WS_TAG, CTLESC, DEFERRED_COMPOUND_BODY_STR, LITERAL_CHAR_ESCAPE,
    PARAM_WORD_BACKSLASH_GUARD, PROMPT_IGNORE_START_STR, RAW_BYTE_MARKER_ESCAPE,
    RAW_BYTE_MARKER_FIRST, STORAGE_WORD_PREFIX_STR, SUBSCRIPT_CARRIER,
};

fn fast_assoc(value: &str, nbuckets: usize) -> Option<String> {
    let mut out = String::from("<");
    let taken = push_assoc_display(value, nbuckets, &mut out);
    if !taken {
        assert_eq!(out, "<", "a declined value must leave the buffer alone");
    }
    taken.then(|| out[1..].to_string())
}

fn parsed_assoc(value: &str, nbuckets: usize) -> String {
    let mut out = String::new();
    push_assoc_value_parsed(&mut out, value, nbuckets);
    out
}

/// Deterministic picks, so a failure reproduces.
struct Picker(u64);

impl Picker {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }
}

#[test]
fn canonical_assoc_storage_is_taken() {
    assert_eq!(fast_assoc("([a]=1)", 1024).unwrap(), r#"([a]="1" )"#);
    assert_eq!(
        fast_assoc(r#"(["k k"]="a\"b" [b]="")"#, 1024).unwrap(),
        parsed_assoc(r#"(["k k"]="a\"b" [b]="")"#, 1024),
    );
    // A transient duplicate keeps its slot and takes the last value.
    assert_eq!(fast_assoc("([a]=1 [a]=2)", 1024).unwrap(), r#"([a]="2" )"#);
}

#[test]
fn unusual_assoc_storage_is_declined() {
    for value in [
        "",
        "()",
        "(a 1 b 2)",
        "([a]+=1)",
        "([a]=)",
        "([]=1)",
        "([a]=1  [b]=2)",
        "([a]=1 )",
        "([a[b]=1)",
        "([a]=$x)",
        "([a]=`x`)",
        r"([a]=b\c)",
        r#"([a]="b\c")"#,
        r#"([a]="$x")"#,
        r#"([a]="b"c)"#,
        "([a]='b')",
        r"([a]=$'it\'s')",
    ] {
        assert_eq!(fast_assoc(value, 1024), None, "{value:?}");
    }
    let raw_byte: String = [RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST]
        .into_iter()
        .filter_map(char::from_u32)
        .collect();
    for value in [
        format!("([a]={CTLESC}b)"),
        format!("([{SUBSCRIPT_CARRIER}61]=b)"),
        format!("([a]=\"{COMPOUND_EXPANSION_WS_TAG} b\")"),
        format!("([a]=\"{raw_byte}\")"),
    ] {
        assert_eq!(fast_assoc(&value, 1024), None, "{value:?}");
    }
}

/// Bodies of `$'...'`, both as ansic_quote writes them and not.
const ESCAPES: [&str; 22] = [
    "a",
    "é",
    " ",
    r"\n",
    r"\t",
    r"\r",
    r"\a",
    r"\b",
    r"\v",
    r"\f",
    r"\E",
    r"\\",
    r"\001",
    r"\003",
    r"\021",
    r"\034",
    r"\037",
    r"\177",
    r"\011",
    r"\101",
    r"\303\251",
    r"\356\200\200",
];

#[test]
fn control_bytes_quote_like_the_general_quoter() {
    for byte in 1..=0x7fu8 {
        let text = format!("a{}'\\\"$", char::from(byte));
        let mut fast = String::new();
        if push_ascii_quoted(&mut fast, &text) {
            assert_eq!(fast, super::super::quote_declare_value(&text), "{byte:#x}");
        } else {
            assert_eq!(fast, "");
        }
    }
}

#[test]
fn assoc_render_matches_the_parsing_path() {
    const PIECES: [&str; 28] = [
        "a",
        "b1",
        "Z_",
        " ",
        "=",
        "]",
        "[",
        "(",
        ")",
        "~",
        "#",
        "*",
        "@",
        "'",
        "\\\"",
        "\\\\",
        "\\$",
        "\\`",
        "é",
        "日",
        "\t",
        "\n",
        PROMPT_IGNORE_START_STR,
        "\u{85}",
        DEFERRED_COMPOUND_BODY_STR,
        "\u{7f}",
        "\u{b}",
        "\r",
    ];
    let mut pick = Picker(42);
    let mut taken = 0;
    for _ in 0..4000 {
        let mut value = String::from("(");
        for slot in 0..1 + pick.below(6) {
            if slot > 0 {
                value.push(' ');
            }
            let word = |pick: &mut Picker, out: &mut String| {
                let quoted = pick.below(2) == 0;
                if quoted {
                    out.push('"');
                }
                let pieces = if quoted { PIECES.len() } else { 13 };
                for _ in 0..1 + pick.below(3) {
                    out.push_str(PIECES[pick.below(pieces)]);
                }
                if quoted {
                    out.push('"');
                }
            };
            value.push('[');
            word(&mut pick, &mut value);
            value.push_str("]=");
            match pick.below(4) {
                0 => {
                    value.push_str("$'");
                    for _ in 0..1 + pick.below(3) {
                        value.push_str(ESCAPES[pick.below(ESCAPES.len())]);
                    }
                    value.push('\'');
                }
                _ => word(&mut pick, &mut value),
            }
        }
        // A raw control byte inside `$'...'` must be respelled.
        if pick.below(20) == 0 {
            value.push_str(" [raw]=$'x\ty\\n'");
        }
        value.push(')');
        if let Some(rendered) = fast_assoc(&value, 128) {
            taken += 1;
            assert_eq!(rendered, parsed_assoc(&value, 128), "{value:?}");
        }
    }
    assert!(taken > 500, "only {taken} values took the fast path");
}

#[test]
fn assoc_order_survives_table_growth() {
    for count in [1usize, 127, 128, 129, 200, 513, 2100] {
        let body: Vec<String> = (0..count).map(|i| format!("[k{i}]=v{i}")).collect();
        let value = format!("({})", body.join(" "));
        for nbuckets in [64, 128, 1024] {
            assert_eq!(
                fast_assoc(&value, nbuckets).unwrap(),
                parsed_assoc(&value, nbuckets),
                "{count} entries, {nbuckets} buckets"
            );
        }
    }
}

#[test]
fn indexed_storage_verdict_matches_the_folding_path() {
    const VALUES: [&str; 12] = [
        r#""""#,
        r#""a b""#,
        r#""[1]=x""#,
        r#""q\"\\\$\`""#,
        "\"é 日\"",
        r"$'a\nb'",
        r"$'\\'",
        r"$'\001'",
        r"$'\356\200\200'",
        r"$'\E['",
        r"$'it\'s'",
        "bare",
    ];
    let mut pick = Picker(7);
    let mut taken = 0;
    for _ in 0..4000 {
        let mut index = 0;
        let mut rendered = String::from("(");
        for slot in 0..1 + pick.below(5) {
            if slot > 0 {
                rendered.push(' ');
            }
            // Mostly ascending; sometimes a repeat or a step back.
            index = (index + pick.below(9)).saturating_sub(usize::from(pick.below(6) == 0));
            let escape = ESCAPES[pick.below(ESCAPES.len())];
            let value = match pick.below(3) {
                0 => VALUES[pick.below(VALUES.len())].to_string(),
                1 => format!("$'{escape}'"),
                _ => format!("$'{escape}{}'", ESCAPES[pick.below(ESCAPES.len())]),
            };
            rendered.push_str(&format!("[{index}]={value}"));
        }
        rendered.push(')');
        if indexed_storage_is_display(&rendered) {
            taken += 1;
            let value = format!("{STORAGE_WORD_PREFIX_STR}{rendered}");
            assert_eq!(fold_indexed_storage_dupes(&value, &rendered), rendered);
        }
    }
    assert!(taken > 300, "only {taken} values took the fast path");
    assert!(!indexed_storage_is_display("()"));
    assert!(!indexed_storage_is_display(r#"([1]="a" [0]="b")"#));
    let guarded = format!("([0]=\"{LITERAL_CHAR_ESCAPE}{PARAM_WORD_BACKSLASH_GUARD}\")");
    assert!(!indexed_storage_is_display(&guarded));
}
