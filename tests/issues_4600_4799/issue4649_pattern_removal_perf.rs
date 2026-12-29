//! rubash#4649: `${v#pat}`, `${v##pat}`, `${v%pat}`, `${v%%pat}` must run in
//! linear time (not O(n^2) with per-boundary Vec<char> / bytes_to_shell_text
//! rebuilds) for newlines, control chars (`$'\x01'`), bracket expressions
//! (`[:;]`), and non-ASCII text under both `LC_ALL=C` and `LC_ALL=C.UTF-8`,
//! while preserving exact GNU semantics for escaped wildcards, byte-locale
//! slicing, and multi-wildcard fallbacks.

use std::process::{Command, Output};
use std::time::Instant;

fn run_with_locale(locale: &str, script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", locale)
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn large_pattern_removal_cases_match_and_stay_linear_in_c_and_utf8() {
    let script = r#"
S=$'\x01' N=$'\n'
n=40000
printf -v s '%*s' "$n" ''
s=${s// /a}

v=$s:tail
x=${v%%:*}; printf 'ascii_ss=%d\n' "${#x}"
x=${v#*:}; printf 'ascii_p=%s\n' "$x"
x=${v%%[:;]*}; printf 'brk_ss=%d\n' "${#x}"
x=${v#*[:;]}; printf 'brk_p=%s\n' "$x"

v=$s$N'tail'
x=${v%%$N*}; printf 'nl_ss=%d\n' "${#x}"
x=${v#*$N}; printf 'nl_p=%s\n' "$x"

v=$s$S'tail'
x=${v%%$S*}; printf 'ctrl_ss=%d\n' "${#x}"
x=${v#*$S}; printf 'ctrl_p=%s\n' "$x"
x=${v%%"$S"*}; printf 'ctrlq_ss=%d\n' "${#x}"
x=${v#*"$S"}; printf 'ctrlq_p=%s\n' "$x"

v=é$s:tail
x=${v%%:*}; printf 'nonascii_ss=%d\n' "${#x}"
x=${v#*:}; printf 'nonascii_p=%s\n' "$x"
x=${v%Q}; printf 'nonascii_lit=%d\n' "${#x}"
"#;

    for (locale, expected_nonascii_ss, expected_nonascii_lit) in [
        ("C", 40002usize, 40007usize),
        ("C.UTF-8", 40001usize, 40006usize),
    ] {
        let start = Instant::now();
        let out = run_with_locale(locale, script);
        let elapsed = start.elapsed();
        assert!(
            out.status.success(),
            "locale={locale} failed: stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let expected = format!(
            "ascii_ss=40000\n\
             ascii_p=tail\n\
             brk_ss=40000\n\
             brk_p=tail\n\
             nl_ss=40000\n\
             nl_p=tail\n\
             ctrl_ss=40000\n\
             ctrl_p=tail\n\
             ctrlq_ss=40000\n\
             ctrlq_p=tail\n\
             nonascii_ss={expected_nonascii_ss}\n\
             nonascii_p=tail\n\
             nonascii_lit={expected_nonascii_lit}\n"
        );
        assert_eq!(stdout, expected, "locale={locale} output mismatch");
        assert!(
            elapsed.as_secs() < 10,
            "locale={locale} took {elapsed:?}, expected linear-time completion (<10s even in debug)"
        );
    }

    // Measure each representative pattern family individually so a quadratic
    // regression in any single case cannot hide under a combined budget.
    let per_case_probes = [
        ("ascii_lit", "v=$s:tail; x=${v%%:*}; y=${v#*:}"),
        ("bracket", "v=$s:tail; x=${v%%[:;]*}; y=${v#*[:;]}"),
        ("newline", "N=$'\n'; v=$s$N'tail'; x=${v%%$N*}; y=${v#*$N}"),
        ("ctrl", "S=$'\x01'; v=$s$S'tail'; x=${v%%$S*}; y=${v#*$S}"),
        ("nonascii", "v=é$s:tail; x=${v%%:*}; y=${v#*:}"),
    ];
    for (name, body) in per_case_probes {
        let probe_script = format!(r#"n=40000; printf -v s '%*s' "$n" ''; s=${{s// /a}}; {body}"#);
        let start = Instant::now();
        let out = run_with_locale("C.UTF-8", &probe_script);
        let elapsed = start.elapsed();
        assert!(
            out.status.success(),
            "per-case probe {name} failed: stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            elapsed.as_secs_f64() < 2.0,
            "per-case probe {name} took {:.3}s, expected < 2.0s",
            elapsed.as_secs_f64()
        );
    }
}

#[test]
fn staged_removal_preserves_escaped_stars_brackets_and_byte_locale_edges() {
    let script = r#"
# Escaped star must be matched literally, not treated as a wildcard.
v='foo*bar*baz'
printf 'esc_s=%s\n' "${v%\*baz}"
printf 'esc_p=%s\n' "${v#foo\*}"
v='fooXbaz'
printf 'esc_nomatch=%s\n' "${v%\*baz}"

# Unclosed '[' acts as literal '['.
v='a[b[c'
printf 'unclosed_ss=%s\n' "${v%%[*}"
printf 'unclosed_p=%s\n' "${v#*[}"

# Bare '*' and '**' for shortest vs longest.
v='hello'
printf 'star=%s|%s|%s|%s\n' "${v#*}" "${v##*}" "${v%*}" "${v%%*}"
printf 'dstar=%s|%s|%s|%s\n' "${v#**}" "${v##**}" "${v%**}" "${v%%**}"

# Negated and POSIX bracket classes with '*'.
v='abc123def'
printf 'digit_p=%s\n' "${v#*[[:digit:]]}"
printf 'digit_pp=%s\n' "${v##*[[:digit:]]}"
printf 'digit_ss=%s\n' "${v%%[[:digit:]]*}"
printf 'digit_s=%s\n' "${v%[[:digit:]]*}"

# Multi-star fallback path.
v='a:b:c:d'
printf 'multi=%s|%s\n' "${v#*:*:}" "${v%%:*:*}"

# Literal suffix longer than value (must not underflow in debug builds).
v='a'
printf 'long_lit=%s|%s\n' "${v%QQQ}" "${v%%QQQ}"
"#;

    for locale in ["C", "C.UTF-8"] {
        let out = run_with_locale(locale, script);
        assert!(
            out.status.success(),
            "locale={locale} failed: stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        let expected = "\
esc_s=foo*bar
esc_p=bar*baz
esc_nomatch=fooXbaz
unclosed_ss=a
unclosed_p=b[c
star=hello||hello|
dstar=hello||hello|
digit_p=23def
digit_pp=def
digit_ss=abc
digit_s=abc12
multi=c:d|a
long_lit=a|a
";
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            expected,
            "locale={locale} edge-case mismatch"
        );
    }
}

#[test]
fn issue4649_many_unclosed_brackets_no_quadratic_rescan() {
    let script = r#"
v='abc'
pat="z$(printf '%015000d' 0 | tr '0' '[')"
printf 'res=%s|%s\n' "${v#$pat}" "${v%$pat}"
"#;
    let start = Instant::now();
    let out = run_with_locale("C", script);
    let elapsed = start.elapsed();
    assert!(
        out.status.success(),
        "failed: stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "res=abc|abc\n");
    assert!(
        elapsed.as_secs_f64() < 2.0,
        "many unclosed `[` took {:.3}s, expected < 2.0s",
        elapsed.as_secs_f64()
    );
}

#[test]
fn issue4649_malformed_posix_bracket_members_no_quadratic_scan() {
    let script = r#"
v='abc'
colon=$(printf '%08000d' 0 | sed 's/0/[:/g')
dot=$(printf '%08000d' 0 | sed 's/0/[./g')
eq=$(printf '%08000d' 0 | sed 's/0/[=/g')

p1="z[${colon}x]"
p2="*[${colon}x]"
p3="[${dot}x]*"
p4="[${eq}x]*"
printf 'res=%s|%s|%s|%s
' "${v#$p1}" "${v#$p2}" "${v%$p3}" "${v%$p4}"
"#;
    let start = Instant::now();
    let out = run_with_locale("C", script);
    let elapsed = start.elapsed();
    assert!(
        out.status.success(),
        "failed: stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "res=abc|abc|abc|abc
"
    );
    assert!(
        elapsed.as_secs_f64() < 2.0,
        "malformed POSIX bracket scan took {:.3}s, expected < 2.0s",
        elapsed.as_secs_f64()
    );
}
