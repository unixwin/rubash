//! Selected Bash 5.4-devel input semantics (T73).

use super::rubash_command;

#[cfg(target_os = "linux")]
#[test]
fn large_here_string_binds_the_document_during_conditional_expansion() {
    let output = rubash_command()
        .args([
            "-c",
            r#"
            printf -v x %100000s y
            [[ $(readlink /proc/self/fd/0) = /memfd:* ]] <<<"$x" || exit 1
            [[ $(wc -c) = 100001 ]] <<<"$x" || exit 2
            [[ $(readlink /proc/self/fd/0) != /memfd:* ]] <<<small || exit 3
            [[ $(readlink /proc/self/fd/0) != /memfd:* ]] || exit 4
            wc -c <<<"$x"
            { readlink /proc/self/fd/0; wc -c; } <<EOF
$x
EOF
        "#,
        ])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert!(output.stdout.starts_with(b"100001\n/memfd:"));
    assert!(output.stdout.ends_with(b"\n100001\n"));
}

#[cfg(target_os = "linux")]
#[test]
fn small_conditional_here_string_does_not_gain_expansion_side_effects() {
    let output = rubash_command()
        .args(["-c", r#"v=1; [[ x = x ]] <<<"$((++v))"; echo "$v""#])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"1\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn read_timeout_accepts_locale_radix_and_dot() {
    for (locale, timeout, valid) in [
        ("fr_FR.UTF-8", "0,5", true),
        ("fr_FR.UTF-8", "0.5", true),
        ("fr_FR.UTF-8", "0,5,1", false),
        ("fr_FR.UTF-8", "0,5e1", false),
        ("C", "0,5", false),
    ] {
        let output = rubash_command()
            .args(["-c", r#"read -t "$1" x <<<ok && echo "$x""#, "p", timeout])
            .env("LC_ALL", locale)
            .output()
            .unwrap();
        if valid {
            assert_eq!(output.status.code(), Some(0), "{locale} {timeout}");
            assert_eq!(output.stdout, b"ok\n");
            assert!(output.stderr.is_empty());
        } else {
            assert_eq!(output.status.code(), Some(1), "{locale} {timeout}");
            assert!(output.stdout.is_empty());
            assert_eq!(
                output.stderr,
                format!("p: line 1: read: {timeout}: invalid timeout specification\n").as_bytes()
            );
        }
    }
}

#[test]
fn getopts_opterr_requires_a_complete_zero() {
    for (value, noisy) in [
        ("0x", true),
        ("bad", true),
        ("0 ", true),
        ("0", false),
        (" +00", false),
    ] {
        let output = rubash_command()
            .args(["-c", "OPTERR=$1; getopts a f -x", "p", value])
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{value:?}");
        assert!(output.stdout.is_empty());
        let expected = if noisy {
            "p: illegal option -- x\n"
        } else {
            ""
        };
        assert_eq!(output.stderr, expected.as_bytes(), "{value:?}");
    }
}
