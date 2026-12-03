//! rubash#4324: word-expansion hot-path costs (locale resolution on ASCII
//! data, eager bad-substitution rendering, repeated brace-expander and
//! raw-word scans). The fixes are whitelist admissions that skip work
//! whose result is provably the identity, so these pins hold the
//! observable bytes of every shape the admissions now short-circuit —
//! and of the neighbouring shapes that must keep the full path.
//!
//! GNU oracle: WSL GNU Bash 5.3.20 (/usr/local/bin/bash), script-file
//! probes, 2026-12-03. Each expectation below is that probe's output.

use std::path::{Path, PathBuf};
use std::process::Command;

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rubash-issue4324-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("create scratch dir");
        Self { path }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn run_script(tag: &str, script: &str) -> (Vec<u8>, String, Option<i32>) {
    let scratch = ScratchDir::new(tag);
    run_in_dir(&scratch.path, script)
}

fn run_in_dir(dir: &Path, script: &str) -> (Vec<u8>, String, Option<i32>) {
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(dir)
        .output()
        .expect("run rubash");
    (
        output.stdout,
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

const PRINT_FIELDS: &str = "p() { printf '<%s>' \"$@\"; printf '\\n'; }\n";

fn assert_fields(tag: &str, body: &str, expected: &str) {
    let script = format!("{PRINT_FIELDS}{body}");
    let (stdout, stderr, code) = run_script(tag, &script);
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        expected,
        "stderr: {stderr}"
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(code, Some(0));
}

/// ASCII operands take the locale-free fast paths (pattern removal and
/// replacement gate, `${#v}`, `${v:o:l}`): the results must be the same
/// bytes under a single-byte and a UTF-8 locale, exactly as GNU prints
/// them in both.
#[test]
fn ascii_operands_expand_identically_in_both_locale_models() {
    let row = "<:beta:gamma:delta><delta><alpha:beta:gamma><alpha><lpha:beta:gamma:delta>\
<alpha:beta:gamma:delt><alpha:BETA:gamma:delta><AlphA:betA:gAmmA:deltA><22><pha><lta>\
<pha:beta:gamma:de><><ALPHA:BETA:GAMMA:DELTA><Alpha:beta:gamma:delta>\n";
    assert_fields(
        "ascii",
        concat!(
            "a=\"alpha:beta:gamma:delta\"\n",
            "for loc in C C.UTF-8; do\n",
            "  export LC_ALL=$loc\n",
            "  p ${a#alpha} ${a##*:} ${a%:*} ${a%%:*} \"${a#?}\" \"${a%?}\" ${a/beta/BETA} ",
            "${a//a/A} ${#a} ${a:2:3} ${a: -3} ${a:2:-3} \"${a:30}\" ${a^^} ${a~}\n",
            "done\n",
        ),
        &row.repeat(2),
    );
}

/// Non-ASCII text keeps its locale units: the fast paths only admit
/// all-ASCII data, so a multibyte value still counts, slices and
/// matches per character under C.UTF-8 and per byte under C — including
/// a `?` that ends mid-character and leaves a lone 0xA9 byte.
#[test]
fn non_ascii_values_keep_locale_units() {
    let script = format!(
        "{PRINT_FIELDS}{}",
        concat!(
            "m=h\u{e9}llo\n",
            "export LC_ALL=C\n",
            "p ${#m} \"${m:1:2}\" \"${m%?o}\" \"${m//?/.}\" \"${m: -2}\" \"${m/\u{e9}/E}\"\n",
            "printf '%s\\n' \"${m#h?}\"\n",
            "export LC_ALL=C.UTF-8\n",
            "p ${#m} \"${m:1:2}\" \"${m%?o}\" \"${m//?/.}\" \"${m: -2}\" \"${m/\u{e9}/E}\"\n",
            "printf '%s\\n' \"${m#h?}\"\n",
        )
    );
    let (stdout, stderr, code) = run_script("nonascii", &script);
    let mut expected = Vec::new();
    expected.extend_from_slice("<6><\u{e9}><h\u{e9}l><......><lo><hEllo>\n".as_bytes());
    expected.extend_from_slice(b"\xa9llo\n");
    expected.extend_from_slice("<5><\u{e9}l><h\u{e9}l><.....><lo><hEllo>\n".as_bytes());
    expected.extend_from_slice(b"llo\n");
    assert_eq!(
        stdout,
        expected,
        "stdout={:?} stderr={stderr}",
        String::from_utf8_lossy(&stdout)
    );
    assert_eq!(code, Some(0));
}

/// Carrier bytes keep the full substring round trip (they are outside
/// the plain-ASCII identity class), and pattern operations on values that
/// carry quote/dollar/backslash data restore every carrier.
#[test]
fn carrier_bearing_values_keep_their_bytes() {
    assert_fields(
        "carriers",
        concat!(
            "cb=$'a\\x1fb\\x11c\\x14d'\n",
            "p \"${#cb}\" \"$(printf %q \"${cb:1:1}\")\" \"$(printf %q \"${cb:2:3}\")\" ",
            "\"$(printf %q \"${cb#a}\")\"\n",
            "b='$x`y'\"'\"'z\"w\\v'\n",
            "p \"${b#?}\" \"${b%?}\" \"${b#*\\'}\" \"${b%%\\\"*}\" \"${b//\\\\/B}\"\n",
            "q1=\"a'b\\\"c\\\\d\\$e\"; p \"${q1#a}\" \"${q1%e}\" \"${q1//\\'/S}\"\n",
        ),
        concat!(
            "<7><$'\\037'><$'b\\021c'><$'\\037b\\021c\\024d'>\n",
            "<x`y'z\"w\\v><$x`y'z\"w\\><z\"w\\v><$x`y'z><$x`y'z\"wBv>\n",
            "<'b\"c\\d$e><a'b\"c\\d$><aSb\"c\\d$e>\n",
        ),
    );
}

/// Brace expansion beside `${...}`: the allocation-free probe must reject
/// exactly the words GNU's brace_gobbler cannot expand (braces.c:679-709
/// treats `${` like `\{`) and keep every real group.
#[test]
fn brace_groups_beside_parameter_expansions() {
    assert_fields(
        "braces",
        concat!(
            "a=A\n",
            "p ${a}{1,2} \"${a}\"{1,2} {x,y}${a} pre{${a},z} a${u-{x,y}}z '${a,b}' \"${a,b}\"\n",
            "p ${a}{}x ${a}{ ${a}} {${a}} x${a}{y} {1..3}${a} ${a}{a..c}\n",
            "x=$${a,b}; p \"${x#$$}\"\n",
        ),
        concat!(
            "<A1><A2><A1><A2><xA><yA><preA><prez><a{x,y}z><${a,b}><A>\n",
            "<A{}x><A{><A}><{A}><xA{y}><1A><2A><3A><Aa><Ab><Ac>\n",
            "<{a,b}>\n",
        ),
    );
}

/// The bad-substitution citation is rendered only on the diagnostic arms
/// now; it must still name the whole enclosing word (rubash#758), the
/// rebuilt raw word (rubash#4029) and the nested fragment, and each
/// failure discards only its own command.
#[test]
fn bad_substitution_citations_render_on_demand() {
    let (stdout, stderr, code) = run_script(
        "badsub",
        concat!(
            "a=alpha\n",
            "echo A${x[0]y}B\n",
            "echo ${x'y'}\n",
            "v=${a/b/${'u'%'v'}}\n",
            "echo \"pre ${-x} post\"\n",
            ": ${a:2:3}${(M)y}\n",
            "echo done\n",
        ),
    );
    assert_eq!(
        String::from_utf8_lossy(&stdout),
        "done\n",
        "stderr: {stderr}"
    );
    assert_eq!(
        stderr,
        concat!(
            "case.sh: line 2: A${x[0]y}B: bad substitution\n",
            "case.sh: line 3: ${x'y'}: bad substitution\n",
            "case.sh: line 4: ${'u'%'v'}: bad substitution\n",
            "case.sh: line 5: pre ${-x} post: bad substitution\n",
            "case.sh: line 6: ${a:2:3}${(M)y}: bad substitution\n",
        )
    );
    assert_eq!(code, Some(0));
}

/// The metadata keep-decision for an escaped `\<\(:\)` word (CTLESC
/// between the metachars) now scans without the dequoted copies; the
/// word must still reach dispatch as the literal `<(:)` command name.
#[test]
fn escaped_procsub_word_stays_a_command_name() {
    let (stdout, stderr, code) = run_script("procsub", "\\<\\(:\\)\necho status=$?\n");
    assert_eq!(String::from_utf8_lossy(&stdout), "status=127\n");
    assert_eq!(stderr, "case.sh: line 1: <(:): command not found\n");
    assert_eq!(code, Some(0));
}

/// Quoting provenance around the tightened raw-word rejects: quote-free
/// words split and glob as unquoted, partially quoted words keep their
/// quoted-null field, and `$@`/`$*` keep their field boundaries.
#[test]
fn quoting_provenance_of_expansion_words() {
    assert_fields(
        "quoting",
        concat!(
            "set -- p1 \"p 2\" '' p4\n",
            "arr=(one \"two 2\" '' four)\n",
            "e=\n",
            "p ''\"${arr[@]}\" ''\"$e\" \"$e\"'' $e'' x$'\\n'y \\$a \\\\$a \"\\$a\" '$a'\n",
            "c=\"1 2\"; p $c$'\\n'g \"$c\"$c\n",
            "p \"$@\" $@ \"$*\" $* x\"$@\"y\n",
            "IFS=:; p \"$*\" $* ${c}x; unset IFS\n",
            "p \u{e9}$c $c\"\u{e9}\"\n",
        ),
        concat!(
            "<one><two 2><><four><><><><x\ny><$a><\\><$a><$a>\n",
            "<1><2\ng><1 21><2>\n",
            "<p1><p 2><><p4><p1><p><2><p4><p1 p 2  p4><p1><p><2><p4><xp1><p 2><><p4y>\n",
            "<p1:p 2::p4><p1><p 2><><p4><1 2x>\n",
            "<\u{e9}1><2><1><2\u{e9}>\n",
        ),
    );
}

/// Assignment tilde segments: a `~`-free RHS skips the segment walk, a
/// `~`-bearing one still expands every unquoted segment prefix.
#[test]
fn assignment_tilde_segments_with_and_without_tilde() {
    assert_fields(
        "tilde",
        concat!(
            "HOME=/home/u\n",
            "a=alpha\n",
            "t1=~/x:~/y; t2=x~y; t3=a:~/z; t4='~/q'; t5=~; t6=$a~; t7=b:c\n",
            "p \"$t1\" \"$t2\" \"$t3\" \"$t4\" \"$t5\" \"$t6\" \"$t7\"\n",
        ),
        "</home/u/x:/home/u/y><x~y><a:/home/u/z><~/q></home/u><alpha~><b:c>\n",
    );
}
