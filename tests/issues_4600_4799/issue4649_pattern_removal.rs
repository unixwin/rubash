//! GNU subst.c:5124 remove_upattern and :5195 remove_wpattern.
use std::process::Command;

#[test]
fn issue4649_separator_cuts_preserve_the_other_bytes() {
    let script = r#"
S=$'\x01' N=$'\n'
for sep in "$S" "$N" :; do
    v=éa${sep}b${sep}c
    printf '%s\0' "${v%%$sep*}" "${v#*$sep}" "${v%"$sep"*}" "${v##*"$sep"}"
done
v='éa;b:c'
printf '%s\0' "${v%%[:;]*}" "${v#*[:;]}" "${v%[:;]*}" "${v##*[:;]}" "${v%Q}"
"#;
    let expected = concat!(
        "éa\0b\x01c\0éa\x01b\0c\0",
        "éa\0b\nc\0éa\nb\0c\0",
        "éa\0b:c\0éa:b\0c\0",
        "éa\0b:c\0éa;b\0c\0éa;b:c\0",
    );
    for locale in ["C", "C.UTF-8"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .env_remove("BASH_ENV")
            .env_remove("ENV")
            .env("LC_ALL", locale)
            .args(["-c", script])
            .output()
            .expect("spawn rubash");
        assert!(output.status.success(), "{locale}: {:?}", output.stderr);
        assert!(output.stderr.is_empty(), "{locale}: {:?}", output.stderr);
        assert_eq!(output.stdout, expected.as_bytes(), "{locale}");
    }
}
