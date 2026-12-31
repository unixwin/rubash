//! Selected Bash 5.4-devel input semantics (T73).

use super::rubash_command;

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
