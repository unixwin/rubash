//! TokStr public-contract tests (rubash#4207).
//!
//! The type moved out of the shell crate with no test module of its own —
//! the lexer suite exercised it only through `scanner.rs`. As a standalone
//! workspace crate it owns its contract: value fidelity across the
//! documented 22-byte inline boundary, `str`-shaped comparison/hashing/
//! ordering, and the `String` conversions on its public surface. The
//! boundary lengths below straddle `INLINE_CAP` (22) from the module
//! docs; everything here pins observable values, not the private
//! representation.

use std::collections::{BTreeSet, HashSet};

use rubash_token_str::TokStr;

/// 22 bytes of ASCII — the documented inline capacity.
const AT_CAP: &str = "abcdefghijklmnopqrstuv";

/// 23 bytes of ASCII — one past it.
const OVER_CAP: &str = "abcdefghijklmnopqrstuvw";

// The two lengths are the point of this file: a typo that moved either
// constant back inside the inline range would leave the heap paths
// unexercised while every assertion below still passed.
const _: () = assert!(AT_CAP.len() == 22);
const _: () = assert!(OVER_CAP.len() == 23);

#[test]
fn empty_and_default_are_the_same_empty_text() {
    let empty = TokStr::empty();
    assert_eq!(empty.len(), 0);
    assert!(empty.is_empty());
    assert_eq!(empty.as_str(), "");
    assert_eq!(TokStr::default(), empty);
    assert_eq!(empty, TokStr::from(""));
}

#[test]
fn short_and_long_round_trip_byte_for_byte() {
    for text in ["a", ";;", "$1", "v0=0", AT_CAP, OVER_CAP] {
        let tok = TokStr::from(text);
        assert!(!tok.is_empty());
        assert_eq!(tok.len(), text.len());
        assert_eq!(tok.as_str(), text);
        assert_eq!(&*tok, text);
    }
}

#[test]
fn utf8_round_trips_across_the_inline_boundary() {
    // 11 two-byte chars = 22 bytes (at the cap); 12 = 24 bytes (past it);
    // one four-byte char per emoji keeps the long case over the cap too.
    let at_cap = "é".repeat(11);
    let over_cap = "é".repeat(12);
    let long_emoji = "🦀🦀🦀🦀🦀🦀";
    // A multi-byte character cannot be split to fit: ending exactly on the
    // cap stays inline, and the same character one byte later spills.
    let fits = format!("{}é", "a".repeat(20));
    let spills = format!("{}é", "a".repeat(21));
    for text in [
        at_cap.as_str(),
        over_cap.as_str(),
        long_emoji,
        fits.as_str(),
        spills.as_str(),
    ] {
        let tok = TokStr::from(text);
        assert_eq!(tok.len(), text.len());
        assert_eq!(tok.as_str(), text);
        assert_eq!(String::from(tok), text);
    }
}

#[test]
fn string_conversions_preserve_the_text() {
    // Past the cap through both `From` paths: the borrowed form copies,
    // the owned form reuses the incoming buffer.
    let owned = String::from(OVER_CAP);
    assert_eq!(TokStr::from(&owned).as_str(), OVER_CAP);
    assert_eq!(TokStr::from(owned).as_str(), OVER_CAP);

    let tok = TokStr::from(String::from("word"));
    assert_eq!(String::from(tok), "word");

    // Clones stay equal to their source whatever the representation.
    let long = TokStr::from(OVER_CAP);
    assert_eq!(long.clone(), long);
    assert_eq!(long.clone().as_str(), OVER_CAP);
    assert_eq!(String::from(long), OVER_CAP);
}

#[test]
fn compares_as_str_across_all_text_shapes() {
    let tok = TokStr::from("delta");
    assert_eq!(tok, "delta");
    assert_ne!(tok, "alpha");
    assert_eq!(tok, String::from("delta"));
    assert_ne!(tok, String::from("alpha"));
    let owned = String::from("delta");
    assert_eq!(tok, owned.as_str());
    assert_eq!(tok, owned);
    assert_ne!(tok, String::from("echo"));
    assert_eq!(tok, TokStr::from("delta"));

    // The same comparisons against text stored past the inline cap.
    let heap = TokStr::from(OVER_CAP);
    assert_eq!(heap, OVER_CAP);
    assert_ne!(heap, AT_CAP);
    assert_eq!(heap, String::from(OVER_CAP));
    assert_ne!(heap, String::from(AT_CAP));
    assert_eq!(heap, TokStr::from(OVER_CAP));
    assert_ne!(heap, TokStr::from(AT_CAP));
}

#[test]
fn hashes_and_looks_up_as_str() {
    let mut set = HashSet::new();
    set.insert(TokStr::from(AT_CAP));
    set.insert(TokStr::from(OVER_CAP));
    set.insert(TokStr::from("keyword"));
    // Borrow<str> lets the lexer's word tables look up by plain &str,
    // whichever side of the inline cap the stored text sits on.
    assert!(set.contains(AT_CAP));
    assert!(set.contains(OVER_CAP));
    assert!(set.contains("keyword"));
    assert!(!set.contains("absent"));
}

#[test]
fn orders_as_str() {
    let sorted: BTreeSet<TokStr> = ["if", "fi", "for"]
        .iter()
        .map(|text| TokStr::from(*text))
        .collect();
    let names: Vec<&str> = sorted.iter().map(|tok| tok.as_str()).collect();
    assert_eq!(names, ["fi", "for", "if"]);

    let tok = TokStr::from("abc");
    let other = TokStr::from("abd");
    assert!(tok < other);
    assert!(tok.partial_cmp(&other) == Some(std::cmp::Ordering::Less));
}

#[test]
fn display_and_debug_render_the_text() {
    let tok = TokStr::from("word");
    assert_eq!(tok.to_string(), "word");
    assert_eq!(format!("{tok:?}"), "\"word\"");
    let as_ref: &str = tok.as_ref();
    assert_eq!(as_ref, "word");
}

#[test]
fn long_text_round_trips() {
    let chunk = "abcdefghijklmnopqrstuvwxyz012345"; // 32 bytes
    let long: String = chunk.repeat(320); // 10,240 bytes
    let tok = TokStr::from(long.as_str());
    assert_eq!(tok.len(), long.len());
    assert_eq!(tok.as_str(), long.as_str());
    assert_eq!(String::from(tok), long);
}
