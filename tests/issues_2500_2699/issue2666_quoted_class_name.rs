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
