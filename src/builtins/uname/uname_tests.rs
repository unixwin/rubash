use super::*;

fn stdout(out: &IdentityToolOutput) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn default_reports_sysname_only() {
    let out = execute_uname(&[]);
    assert_eq!(out.status, 0);
    assert_eq!(stdout(&out), format!("{}\n", identity::sysname()));
}

#[test]
fn machine_and_arch_agree() {
    let out = execute_uname(&["-m".to_string()]);
    assert_eq!(stdout(&out), format!("{}\n", identity::machine()));
    let arch = execute_arch(&[]);
    assert_eq!(stdout(&arch), stdout(&out));
}

#[test]
fn all_shape_is_sysname_nodename_release_version_machine_os() {
    let out = execute_uname(&["-a".to_string()]);
    let text = stdout(&out);
    // The kernel-version slot itself contains spaces (MSYS2 prints a
    // build timestamp, Linux prints `#1 SMP ...`, darwin prints
    // `Darwin Kernel Version ...`), so anchor the shape at both ends
    // instead of word-counting.
    assert!(
        text.starts_with(&format!("{} {}", identity::sysname(), identity::nodename())),
        "-a head: {text}"
    );
    // -a tail per platform. coreutils 9.4 uname.c prints
    // s n r v m [p] [i] o and OMITS the p/i slots when they are
    // `unknown` (`if (! (toprint == UINT_MAX && element == unknown))
    // print_element (element)`; --help: "except omit -p and -i if
    // unknown"), so the machine/os anchors differ per platform:
    //
    // - Windows (MSYS persona): p/i are `unknown` -> tail `m o`
    //   (the Git Bash probe shape, see the module doc).
    // - Linux (glibc): p/i print the machine field (WSL coreutils 9.4
    //   probe 2026-09-27: `... x86_64 x86_64 x86_64 GNU/Linux`) ->
    //   tail `m m m o`; asserted with identity::machine() three times
    //   because on the glibc targets rubash builds for (x86_64,
    //   aarch64) utsname.machine equals the Rust arch spelling.
    // - macOS: coreutils uname.c fills -p from its compile-time
    //   `__APPLE__` arm (`__arm__`/`__arm64__` -> "arm",
    //   `__i386__`/`__x86_64__` -> "i386"; the sysctl path is guarded
    //   `! defined __APPLE__`) and has no -i source on darwin (no
    //   Solaris sysinfo; UNAME_HARDWARE_PLATFORM is FreeBSD/NetBSD/
    //   OpenBSD only) -> tail `m arm o` on an aarch64-apple-darwin
    //   build (`m i386 o` on x86_64), with -i omitted as `unknown`.
    //   BSD /usr/bin/uname on macOS agrees on -p ("arm") and does not
    //   offer -i. (`-m` itself still reports the Rust target arch
    //   spelling "aarch64", a persona simplification; coreutils prints
    //   utsname.machine "arm64" — darwin -m is not asserted here.)
    #[cfg(target_os = "linux")]
    let expected_tail = format!(
        "{} {} {} {}",
        identity::machine(),
        identity::machine(),
        identity::machine(),
        identity::operating_system()
    );
    #[cfg(target_os = "macos")]
    let expected_tail = format!(
        "{} {} {}",
        identity::machine(),
        if cfg!(target_arch = "aarch64") {
            "arm"
        } else {
            "i386"
        },
        identity::operating_system()
    );
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let expected_tail = format!("{} {}", identity::machine(), identity::operating_system());
    assert!(
        text.trim_end().ends_with(&format!(" {expected_tail}")),
        "-a tail: {text} (expected ... {expected_tail})"
    );
    // An `unknown` p/i value must never survive into the -a tail.
    assert!(
        !text.trim_end().ends_with("unknown"),
        "-a tail must be machine(+p/i)+os, not unknown: {text}"
    );
}

#[test]
fn combined_flags_print_in_field_order_not_flag_order() {
    let out = execute_uname(&["-mo".to_string()]);
    assert_eq!(
        stdout(&out),
        format!("{} {}\n", identity::machine(), identity::operating_system())
    );
}

#[test]
fn processor_and_hardware_platform_report_unknown() {
    let out = execute_uname(&["-p".to_string(), "-i".to_string()]);
    // Explicit -p/-i print the literal `unknown` when the platform has
    // no source for the slot (the -a omission rule does not apply to
    // explicit flags — coreutils 9.4 uname.c prints `unknown` there).
    // Per platform (sources cited in identity::processor /
    // identity::hardware_platform):
    // - Windows (MSYS persona): no source for either ->
    //   `unknown unknown` (the MSYS2 coreutils port shape).
    // - Linux (glibc): sysinfo(SI_ARCHITECTURE)/SI_PLATFORM print the
    //   machine field (WSL coreutils 9.4 probe 2026-09-27: x86_64
    //   x86_64; utsname.machine equals the Rust arch spelling).
    // - macOS: -p comes from the compile-time `__APPLE__` arm
    //   (`__arm__`/`__arm64__` -> "arm", `__i386__`/`__x86_64__` ->
    //   "i386"; the sysctl path is guarded `! defined __APPLE__`;
    //   BSD /usr/bin/uname's native_arch() agrees: "arm"/"i386"), and
    //   -i has no darwin source -> `arm unknown` on an
    //   aarch64-apple-darwin build, `i386 unknown` on x86_64.
    // - Other unix: unported sysctl sources -> both `unknown`.
    #[cfg(target_os = "linux")]
    assert_eq!(
        stdout(&out),
        format!("{} {}\n", identity::machine(), identity::machine())
    );
    #[cfg(target_os = "macos")]
    assert_eq!(
        stdout(&out),
        format!(
            "{} unknown\n",
            if cfg!(target_arch = "aarch64") {
                "arm"
            } else {
                "i386"
            }
        )
    );
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    assert_eq!(stdout(&out), "unknown unknown\n");
    #[cfg(not(unix))]
    assert_eq!(stdout(&out), "unknown unknown\n");
}

#[test]
fn invalid_option_is_usage_error() {
    let out = execute_uname(&["-z".to_string()]);
    assert_eq!(out.status, 1);
    assert!(out.stdout.is_empty());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.starts_with("uname: invalid option -- 'z'"),
        "stderr: {text}"
    );
}

#[test]
fn extra_operand_is_rejected_like_coreutils() {
    let out = execute_arch(&["extra".to_string()]);
    assert_eq!(out.status, 1);
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.starts_with("arch: extra operand 'extra'"),
        "stderr: {text}"
    );
}
