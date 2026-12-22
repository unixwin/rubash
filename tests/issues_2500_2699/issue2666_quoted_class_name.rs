//! rubash#2666 -> #4683 item 2 — quoted POSIX class names in bracket
//! expressions.
//!
//! GNU law (lib/glob/sm_loop.c:460-474 BRACKMATCH): the class name is the
//! span between `[:` and the first `:]` copied verbatim, then
//! `DEQUOTE_PATHNAME (ccname)` — glob.c:431 udequote_pathname / glob.c:452
//! wcdequote_pathname — removes the escape carrier in front of each
//! character ("As a result of a POSIX discussion, char class names are
//! allowed to be quoted", sm_loop.c:471-472). The parser has already turned
//! a quoted character into CTLESC + char and removed the quote characters
//! (parse.y:5694-5706), and quote_string_for_globbing (pathexp.c:212) turns
//! that back into `\c` or a bare `c` before strmatch — so `[[:"al"p"ha":]]`
//! and `[[:al\pha:]]` both classify as `alpha`. That is bash 5.3's "quoted
//! character classes work as if they were unquoted now" / "Posix says quoted
//! character class names work now" (glob3.sub matchfunc). An invalid name
//! yields no match and the scan skips it (sm_loop.c:475-486).
//!
//! No quote character is ever dropped from the span: one that arrives as
//! expansion DATA (an unquoted `${q}` with `q='"'`) makes the name invalid
//! and the pattern cannot match (GNU 5.3.20: `bad`).
//!
//! Rubash's matcher received the span with its CTLESC carrier intact (the
//! port's spelling of a quoted character) and looked the carrier bytes up
//! as part of the name, so the class never resolved — `bad` where GNU
//! prints `ok` (upstream glob3.sub `run-glob-test` probe lane PR #4669).
//!
//! Expectations are GNU bash 5.3.20 (vendored tree, `9c465866`) output for
//! these script bodies run as files.

use std::path::{Path, PathBuf};
use std::process::Command;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash2666qc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_script(dir: &Path, name: &str, body: &str) -> String {
    let script = dir.join(name);
    std::fs::write(&script, body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(name)
        .current_dir(dir)
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// glob3.sub ok 4 face — `[[:"alpha":]]` classifies as `alpha`.
#[test]
fn issue2666_quoted_class_name_matches() {
    let dir = tempdir("case");
    let body = "\
case x in
[[:\"alpha\":]])\techo ok ;;
*)\t\techo bad ;;
esac
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "ok\n",
        "quoted class name matches (stdout: {stdout:?})"
    );
}

/// Quoted class names work in FILENAME patterns too (shared bracket
/// matcher; GNU `echo [[:'alpha':]]` beside `touch p` prints `p`).
#[test]
fn issue2666_quoted_class_name_globs_filenames() {
    let dir = tempdir("glob");
    let stdout = run_script(&dir, "s.sh", "touch p\necho [[:'alpha':]]\n");
    assert_eq!(
        stdout, "p\n",
        "quoted class name globs filenames (stdout: {stdout:?})"
    );
}

/// Mid-name quotes work: GNU 5.3.20 prints `ok` when the class name is
/// quoted in pieces (`al`, `p`, `ha` — the span is CTLESC-quoted per
/// character) and `match` for `[[:al"pha":]]`; the unquoted form keeps
/// working.
#[test]
fn issue2666_mid_name_quotes_and_unquoted_class() {
    let dir = tempdir("mid");
    let body = "\
case x in
[[:\"al\"p\"ha\":]]) echo ok ;;
*) echo bad ;;
esac
case x in
[[:al\"pha\":]]) echo match ;;
*) echo nomatch ;;
esac
case x in
[[:alpha:]]) echo match ;;
*) echo nomatch ;;
esac
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "ok\nmatch\nmatch\n",
        "mid-name quotes and unquoted class (stdout: {stdout:?})"
    );
}

/// A backslash-escaped class-name character dequotes the same way: GNU
/// prints `ok` for `[[:al\pha:]]` and for `[[:\a\l\p\h\a:]]`, and `ok` for
/// `[[ x == [[:al${b}pha:]] ]]` with `b='\'` (the span is dequoted no matter
/// where the backslash came from).
#[test]
fn issue2666_backslash_escaped_class_name_dequotes() {
    let dir = tempdir("bslash");
    let body = "\
b='\\'
case x in
[[:al\\pha:]]) echo ok ;;
*) echo bad ;;
esac
case x in
[[:\\a\\l\\p\\h\\a:]]) echo ok ;;
*) echo bad ;;
esac
if [[ x == [[:al${b}pha:]] ]]; then echo ok; else echo bad; fi
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "ok\nok\nok\n",
        "backslash-escaped class name dequotes (stdout: {stdout:?})"
    );
}

/// The `[[ ]]` pattern side shares the matcher: GNU prints `ok` for
/// `[[ x == [[:"alpha":]] ]]` and `bad` for the unknown name.
#[test]
fn issue2666_quoted_class_name_in_conditional() {
    let dir = tempdir("cond");
    let body = "\
if [[ x == [[:\"alpha\":]] ]]; then echo ok; else echo bad; fi
if [[ x == [[:\"bogus\":]] ]]; then echo match; else echo nomatch; fi
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "ok\nnomatch\n",
        "quoted class name in [[ ]] (stdout: {stdout:?})"
    );
}

/// A quote right after the `[:` introducer does not make a class. GNU 5.3.20
/// prints `ok` (= no match against `x`) for all three lines. The first and
/// the third ARE class syntax, but the quote puts a second `:` in front of
/// the name, so the span is `:alpha` — an invalid name (sm_loop.c:475-486).
/// The second has no `:]` at all: it is not a class but a plain bracket
/// expression followed by a literal `]`.
#[test]
fn issue2666_quote_inside_introducer_still_fails() {
    let dir = tempdir("introducer");
    let body = "\
case x in
[[[:\":alpha\":]]])\techo bad ;;
*)\t\techo ok ;;
esac
case x in
[[[:\":alpha\"]])\techo bad ;;
*)\t\techo ok ;;
esac
case x in
[[:\":alpha\":]]) echo bad ;;
*)\t\techo ok ;;
esac
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "ok\nok\nok\n",
        "quotes inside the introducer are not a class (stdout: {stdout:?})"
    );
}

/// A quoted UNKNOWN class name degenerates through the invalid-class law:
/// it matches nothing (GNU 5.3.20 nomatch for `[[:"bogus":]]` against x
/// and against b).
#[test]
fn issue2666_quoted_unknown_class_degenerates() {
    let dir = tempdir("bogus");
    let body = "\
case x in
[[:\"bogus\":]]) echo match ;;
*) echo nomatch ;;
esac
case b in
[[:\"bogus\":]]) echo match ;;
*) echo nomatch ;;
esac
case b in
[[:\"bo\"\"gus\":]]) echo match ;;
*) echo nomatch ;;
esac
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "nomatch\nnomatch\nnomatch\n",
        "quoted unknown class degenerates (stdout: {stdout:?})"
    );
}

/// Regression guard — sm_loop.c:466-474 copies the span VERBATIM: a quote
/// character that arrives as expansion data is not an escape and makes the
/// name invalid. GNU 5.3.20 prints `nomatch` / `bad` for both.
#[test]
fn issue2666_expansion_sourced_quote_in_class_name_stays_invalid() {
    let dir = tempdir("dataquote");
    let body = "\
q='\"'
case x in
[[:${q}alpha${q}:]]) echo match ;;
*) echo nomatch ;;
esac
if [[ x == [[:${q}alpha${q}:]] ]]; then echo match; else echo nomatch; fi
case x in
[[:al${q}pha:]]) echo match ;;
*) echo nomatch ;;
esac
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "nomatch\nnomatch\nnomatch\n",
        "expansion-sourced quote stays data (stdout: {stdout:?})"
    );
}

/// A control byte written LITERALLY in the source is data, not a carrier.
/// GNU read_token_word puts a CTLESC in front of a raw carrier byte at read
/// time (parse.y:5695-5699 got_character), so a raw U+0011 or U+0018 inside
/// a class name makes the name invalid: GNU 5.3.20 prints `nomatch`,
/// `nomatch`, `[xalphab]` and the untouched pattern for the four lines.
///
/// Regression guard for the class-name dequote. Its first shape also folded
/// PATTERN_LITERAL_BACKSLASH (U+0018: the pattern-domain spelling of an
/// already-dequoted literal backslash, markers.rs). The filename-glob path
/// hands the matcher the pattern as plain chars, so a raw U+0018 byte
/// written in the source arrived as that marker: the class read as `alpha`
/// and the last line printed `[x]` instead of the pattern.
#[test]
fn issue2666_raw_control_byte_in_class_name_is_data() {
    let dir = tempdir("rawbyte");
    let body = "\
mkdir -p g
: > g/x
case x in [[:al\u{18}pha:]]) echo match ;; *) echo nomatch ;; esac
if [[ x == [[:al\u{11}pha:]] ]]; then echo match; else echo nomatch; fi
v=xalphab; echo \"[${v#[[:al\u{18}pha:]]}]\"
echo \"[$(cd g && echo [[:al\u{18}pha:]])]\"
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "nomatch\nnomatch\n[xalphab]\n[[[:al\u{18}pha:]]]\n",
        "a raw control byte in a class name is data (stdout: {stdout:?})"
    );
}

/// One grid row: append `line` to the script and `id=gnu` to the expected
/// output.
fn push_row(script: &mut String, expected: &mut String, id: &str, line: &str, gnu: &str) {
    script.push_str(line);
    script.push('\n');
    expected.push_str(&format!("{id}={gnu}\n"));
}

/// Append the grid rows of one control byte for the given
/// `(source form, matcher context)` cells, at the three positions of the
/// class name. Source forms: `R` — the byte written literally and
/// unquoted; `Q` — written literally inside double quotes; `E` — arriving
/// from an expansion (`v=$'...\xNN...'`, pattern `[[:${v}:]]`). The
/// script needs the `r` helper and the directory `g` holding `x` and `y`.
fn push_raw_carrier_rows(
    script: &mut String,
    expected: &mut String,
    tag: &str,
    byte: u32,
    cells: &[(&str, &str)],
) {
    let raw = char::from_u32(byte).expect("byte is a scalar value");
    let hex = format!("\\x{byte:02x}");
    let positions = [
        (
            "mid",
            format!("al{raw}pha"),
            format!("al\"{raw}\"pha"),
            format!("$'al{hex}pha'"),
        ),
        (
            "start",
            format!("{raw}alpha"),
            format!("\"{raw}\"alpha"),
            format!("$'{hex}alpha'"),
        ),
        (
            "end",
            format!("alpha{raw}"),
            format!("alpha\"{raw}\""),
            format!("$'alpha{hex}'"),
        ),
    ];
    for (position, core_raw, core_quoted, value) in &positions {
        for &(form, context) in cells {
            let id = format!("{tag}_{form}_{position}_{context}");
            // The pattern, a prelude that sets `v`, and the pattern as it
            // spells once the expansion produced it.
            let (pattern, prelude, literal) = match form {
                "Q" => (
                    format!("[[:{core_quoted}:]]"),
                    String::new(),
                    format!("[[:{core_quoted}:]]"),
                ),
                "E" => (
                    "[[:${v}:]]".to_string(),
                    format!("v={value}; "),
                    format!("[[:{core_raw}:]]"),
                ),
                _ => (
                    format!("[[:{core_raw}:]]"),
                    String::new(),
                    format!("[[:{core_raw}:]]"),
                ),
            };
            let line = match context {
                "case" => format!(
                    "case x in {pattern}) x=match ;; *) x=nomatch ;; esac; r {id} \"$x\""
                ),
                "extcase" => format!(
                    "shopt -s extglob; case x in {pattern}) x=match ;; *) x=nomatch ;; esac; \
                     shopt -u extglob; r {id} \"$x\""
                ),
                "nccase" => format!(
                    "shopt -s nocasematch; case x in {pattern}) x=match ;; *) x=nomatch ;; esac; \
                     shopt -u nocasematch; r {id} \"$x\""
                ),
                "cond" => format!(
                    "if [[ x == {pattern} ]]; then x=match; else x=nomatch; fi; r {id} \"$x\""
                ),
                "nccond" => format!(
                    "shopt -s nocasematch; if [[ x == {pattern} ]]; then x=match; else x=nomatch; fi; \
                     shopt -u nocasematch; r {id} \"$x\""
                ),
                "pfx" => format!("v=xalphab; r {id} \"[${{v#{pattern}}}]\""),
                "psub" => format!("v=xalphab; r {id} \"[${{v//{pattern}/X}}]\""),
                "sfx" => format!("v=xalphab; r {id} \"[${{v%{pattern}b}}]\""),
                "glob" => format!("r {id} \"[$(cd g && echo {pattern})]\""),
                other => panic!("unknown context {other}"),
            };
            let gnu = match context {
                "glob" => format!("[{literal}]"),
                "pfx" | "psub" | "sfx" => "[xalphab]".to_string(),
                _ => "nomatch".to_string(),
            };
            push_row(script, expected, &id, &format!("{prelude}{line}"), &gnu);
        }
    }
}

/// The 48-row regression family of the class-name dequote (review grid: 6
/// control bytes x 3 source forms x 3 positions of the name x 12 matcher
/// contexts, GNU 5.3.20 against main `c278082af` and `36f041b16`): a
/// carrier byte written literally in the source — raw and unquoted, raw
/// inside double quotes, or arriving from an expansion — inside a POSIX
/// class name, in every producer that hands the matcher a pattern.
///
/// GNU never resolves the class. read_token_word puts a CTLESC in front of
/// a raw CTLESC/CTLNUL byte at read time (parse.y:5695-5700 got_character),
/// so the byte reaches every matcher as data: BRACKMATCH copies the class
/// name verbatim and DEQUOTE_PATHNAME (sm_loop.c:460-474) leaves the byte
/// in it — an invalid name (sm_loop.c:475-486). Filename expansion goes
/// through shell_glob_filename (pathexp.c:449), where
/// quote_string_for_globbing spells the protected byte `\` + byte
/// (pathexp.c:271-274): a literal no filename contains.
///
/// Rubash's lexer tags such a byte as a raw-byte marker pair (rubash#3816)
/// and the class-name dequote honors the port's quoting spellings (`\`,
/// CTLESC). Four producers handed the engine the byte UNTAGGED — the case
/// parser's raw pattern word, the `${...}` body copy and the pattern
/// builders' double-quoted segment (lexer), and the glob entry fold — so
/// it arrived as the carrier it collides with (CTLESC, DATA_BACKSLASH,
/// PROTECTED_BACKSLASH), the dequote honored that quoting, the class read
/// as `alpha`, and all 48 rows matched where neither base did. The
/// producers now apply the lexer's entry contract and the glob entry
/// spells a carrier pair as the matcher's byte char; every row prints the
/// no-match spelling of its context.
#[test]
fn issue2666_raw_carrier_byte_is_data_in_every_pattern_producer() {
    let dir = tempdir("rawcarrier");
    let mut script =
        String::from("r() { printf '%s=%s\\n' \"$1\" \"$2\"; }\nmkdir -p g\n: > g/x\n: > g/y\n");
    let mut expected = String::new();
    push_raw_carrier_rows(
        &mut script,
        &mut expected,
        "b11",
        0x11,
        &[
            ("R", "pfx"),
            ("R", "psub"),
            ("R", "sfx"),
            ("R", "glob"),
            ("Q", "cond"),
            ("Q", "nccond"),
            ("Q", "pfx"),
            ("Q", "psub"),
            ("Q", "sfx"),
            ("E", "glob"),
        ],
    );
    push_raw_carrier_rows(
        &mut script,
        &mut expected,
        "b14",
        0x14,
        &[("R", "case"), ("R", "extcase"), ("R", "nccase")],
    );
    push_raw_carrier_rows(
        &mut script,
        &mut expected,
        "b15",
        0x15,
        &[("R", "pfx"), ("R", "psub"), ("R", "sfx")],
    );
    let stdout = run_script(&dir, "s.sh", &script);
    assert_eq!(
        stdout, expected,
        "a raw carrier byte is data in every pattern producer (stdout: {stdout:?})"
    );
}

/// The same family where both bases ALREADY differed from GNU: a raw
/// U+0011 in a `case` pattern (plain, extglob, nocasematch). The case
/// parser keeps the quote-free pattern word as its raw source spelling
/// and stripped the byte as a lexer CTLESC, so the class read as `alpha`
/// and the arm matched. GNU 5.3.20 prints `nomatch` on all nine rows; the
/// owner-tagged raw word keeps the byte in the class name.
#[test]
fn issue2666_raw_esc_byte_in_case_patterns_is_data() {
    let dir = tempdir("rawesc");
    let mut script = String::from("r() { printf '%s=%s\\n' \"$1\" \"$2\"; }\n");
    let mut expected = String::new();
    push_raw_carrier_rows(
        &mut script,
        &mut expected,
        "b11",
        0x11,
        &[("R", "case"), ("R", "extcase"), ("R", "nccase")],
    );
    let stdout = run_script(&dir, "s.sh", &script);
    assert_eq!(
        stdout, expected,
        "a raw U+0011 in a case pattern is data (stdout: {stdout:?})"
    );
}

/// Guard for the producer change: a raw unquoted control byte in a `[[ ]]`
/// pattern — the one producer that always kept the lexer's tag — is
/// unchanged. GNU 5.3.20 prints `nomatch` for each of the six bytes
/// (U+0001, U+0011, U+0014, U+0015, U+0018, U+007F) at each of the three
/// positions; main and the fail-first base print the same.
#[test]
fn issue2666_raw_unquoted_control_byte_in_conditional_pattern_is_unchanged() {
    let dir = tempdir("rawcond");
    let mut script = String::from("r() { printf '%s=%s\\n' \"$1\" \"$2\"; }\n");
    let mut expected = String::new();
    for (tag, byte) in [
        ("b01", 0x01u32),
        ("b11", 0x11),
        ("b14", 0x14),
        ("b15", 0x15),
        ("b18", 0x18),
        ("b7f", 0x7f),
    ] {
        push_raw_carrier_rows(&mut script, &mut expected, tag, byte, &[("R", "cond")]);
    }
    let stdout = run_script(&dir, "s.sh", &script);
    assert_eq!(
        stdout, expected,
        "a raw unquoted control byte in a [[ ]] pattern (stdout: {stdout:?})"
    );
}
