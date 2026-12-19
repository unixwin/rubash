use super::*;
#[cfg(windows)]
use std::collections::HashSet;
#[cfg(windows)]
use std::fs;

#[cfg(windows)]
#[test]
fn dev_console_devices_map_to_device_namespace() {
    // rubash#4151: the /dev/std* and /dev/tty funnel products
    // must be device-namespace paths — absolute, so no consumer
    // can cwd-join them into regular CON / CONIN$ / CONOUT$
    // files in the session's current directory.
    let env = HashMap::new();
    for (spelling, expected) in [
        ("/dev/stdin", r"\\.\CONIN$"),
        ("/dev/stdout", r"\\.\CONOUT$"),
        ("/dev/stderr", r"\\.\CONOUT$"),
        ("/dev/tty", r"\\.\CON"),
    ] {
        let mapped = shell_path_to_windows(spelling, &env);
        assert_eq!(mapped, PathBuf::from(expected), "{spelling}");
        assert!(mapped.is_absolute(), "{spelling} -> {mapped:?}");
    }
    // Control: /dev/null keeps its bare-name product — NUL is a
    // device in every directory, so the join cannot hurt it.
    assert_eq!(
        shell_path_to_windows("/dev/null", &env),
        PathBuf::from("NUL")
    );
}

#[cfg(windows)]
#[test]
fn windows_native_argv_probe() {
    if std::env::var_os("RUBASH_WINDOWS_ARGV_PROBE").is_none() {
        return;
    }
    println!();
    for arg in std::env::args().skip(1) {
        let hex: String = arg.bytes().map(|byte| format!("{byte:02x}")).collect();
        println!("ARGV_HEX:{hex}");
    }
}

#[cfg(windows)]
#[test]
fn windows_forced_quoted_args_round_trip_through_native_child() {
    // Run this test executable as a native argv observer. Libtest accepts
    // arbitrary nonempty --skip values, so no external tools or fixtures
    // are needed. The child's actual argv parser is the round-trip oracle.
    let mut args = vec![
        "--exact".to_string(),
        "executor::path::tests::windows_native_argv_probe".to_string(),
        "--nocapture".to_string(),
    ];
    let mut cases = vec![
        r#"console.log(["a b", "", "c\"d", "e\\f", "---"])"#.to_string(),
        r#"plain*"#.to_string(),
        "trailing?\\".to_string(),
        "trailing[\\\\".to_string(),
    ];
    for wildcard in ['*', '?', '['] {
        for count in 0..=4 {
            cases.push(format!(
                "before{wildcard}{}\"after with spaces",
                "\\".repeat(count)
            ));
        }
    }
    cases.push("Unicode[中文]\\\" with spaces\\".to_string());
    for case in cases {
        args.push("--skip".to_string());
        args.push(case);
    }
    // A final argument detects a broken closing quote spilling into argv.
    args.extend(["--skip".to_string(), "__argv_tail__".to_string()]);

    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.env("RUBASH_WINDOWS_ARGV_PROBE", "1");
    push_external_args(&mut command, &args);
    let output = command.output().expect("run native argv observer");
    assert!(output.status.success(), "{:?}", output);
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 observer output");
    let observed: Vec<_> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("ARGV_HEX:"))
        .collect();
    let expected: Vec<String> = args
        .iter()
        .map(|arg| arg.bytes().map(|byte| format!("{byte:02x}")).collect())
        .collect();
    assert_eq!(observed, expected);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[cfg(windows)]
#[test]
fn process_path_to_shell_rewrites_windows_process_form() {
    assert_eq!(
        process_path_to_shell("C:\\Windows;C:\\WINDOWS\\System32;D:\\Git\\bin"),
        "/c/Windows:/c/WINDOWS/System32:/d/Git/bin"
    );
    // Forward-slash drive entries normalize the same way.
    assert_eq!(
        process_path_to_shell("C:/Program Files/Git/usr/bin"),
        "/c/Program Files/Git/usr/bin"
    );
}

#[cfg(windows)]
#[test]
fn process_path_to_shell_is_idempotent_on_shell_form() {
    let shell_form = "/c/Windows:/d/Git/bin:/usr/bin";
    assert_eq!(process_path_to_shell(shell_form), shell_form);
    // Hybrid lists keep both spellings working.
    assert_eq!(
        process_path_to_shell("/c/tools/cloc:/c/tools/winuxcmd;C:/Windows"),
        "/c/tools/cloc:/c/tools/winuxcmd:/c/Windows"
    );
}

#[cfg(windows)]
#[test]
fn process_path_to_shell_round_trips_through_shell_path_to_process() {
    let env_vars = HashMap::new();
    let windows_form = "C:\\Windows;C:\\WINDOWS\\System32;D:\\Git\\bin";
    let shell_form = process_path_to_shell(windows_form);
    assert_eq!(shell_path_to_process(&shell_form, &env_vars), windows_form);
}

#[cfg(not(windows))]
#[test]
fn process_path_to_shell_passes_unix_form_through() {
    assert_eq!(process_path_to_shell("/usr/bin:/bin"), "/usr/bin:/bin");
}

/// rubash#3510 rework + rubash#3625: Mach-O native-image magics —
/// thin 32/64-bit in both byte orders (28/32-byte mach_header),
/// plus fat/fat64 wrappers (8-byte fat_header + nfat_arch * 20/32)
/// disambiguated from Java class files (same CAFEBABE magic) by the
/// arch count. Truncated headers must be rejected.
#[test]
fn macho_binary_magic_recognizes_thin_and_fat_images() {
    let with_len = |magic: [u8; 4], len: usize| {
        let mut buf = vec![0u8; len];
        buf[..4].copy_from_slice(&magic);
        buf
    };
    let fat_with_len = |magic: [u8; 4], count_bytes: [u8; 4], len: usize| {
        let mut buf = vec![0u8; len];
        buf[..4].copy_from_slice(&magic);
        buf[4..8].copy_from_slice(&count_bytes);
        buf
    };

    // Thin 64-bit, little- and big-endian: requires 32 bytes.
    for magic in [[0xCF, 0xFA, 0xED, 0xFE], [0xFE, 0xED, 0xFA, 0xCF]] {
        assert!(!is_macho_binary_magic(&magic));
        assert!(!is_macho_binary_magic(&with_len(magic, 31)));
        assert!(is_macho_binary_magic(&with_len(magic, 32)));
    }
    // Thin 32-bit, little- and big-endian: requires 28 bytes.
    for magic in [[0xCE, 0xFA, 0xED, 0xFE], [0xFE, 0xED, 0xFA, 0xCE]] {
        assert!(!is_macho_binary_magic(&magic));
        assert!(!is_macho_binary_magic(&with_len(magic, 27)));
        assert!(is_macho_binary_magic(&with_len(magic, 28)));
    }
    // Fat 32-bit, 2 slices: requires 8 + 2 * 20 = 48 bytes.
    for (magic, count) in [
        ([0xCA, 0xFE, 0xBA, 0xBE], 2u32.to_be_bytes()),
        ([0xBE, 0xBA, 0xFE, 0xCA], 2u32.to_le_bytes()),
    ] {
        assert!(!is_macho_binary_magic(&magic));
        assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 8)));
        assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 47)));
        assert!(is_macho_binary_magic(&fat_with_len(magic, count, 48)));
    }
    // Fat 64-bit, 2 slices: requires 8 + 2 * 32 = 72 bytes.
    for (magic, count) in [
        ([0xCA, 0xFE, 0xBA, 0xBF], 2u32.to_be_bytes()),
        ([0xBF, 0xBA, 0xFE, 0xCA], 2u32.to_le_bytes()),
    ] {
        assert!(!is_macho_binary_magic(&magic));
        assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 8)));
        assert!(!is_macho_binary_magic(&fat_with_len(magic, count, 71)));
        assert!(is_macho_binary_magic(&fat_with_len(magic, count, 72)));
    }
    // Max supported fat64 slice count (16): requires 8 + 16 * 32 = 520 bytes.
    assert!(!is_macho_binary_magic(&fat_with_len(
        [0xCA, 0xFE, 0xBA, 0xBF],
        16u32.to_be_bytes(),
        519,
    )));
    assert!(is_macho_binary_magic(&fat_with_len(
        [0xCA, 0xFE, 0xBA, 0xBF],
        16u32.to_be_bytes(),
        520,
    )));
    // A Java class file shares FAT_MAGIC but carries a major version
    // (>= 45) where the arch count sits — not a Mach-O image.
    assert!(!is_macho_binary_magic(&fat_with_len(
        [0xCA, 0xFE, 0xBA, 0xBE],
        0x34u32.to_be_bytes(),
        128,
    )));
    // Invalid / out-of-range arch counts (0, 17, u32::MAX) are rejected.
    for count in [0u32, 17, u32::MAX] {
        assert!(!is_macho_binary_magic(&fat_with_len(
            [0xCA, 0xFE, 0xBA, 0xBE],
            count.to_be_bytes(),
            64,
        )));
        assert!(!is_macho_binary_magic(&fat_with_len(
            [0xCA, 0xFE, 0xBA, 0xBF],
            count.to_be_bytes(),
            64,
        )));
    }
    // Everything else is not Mach-O.
    assert!(!is_macho_binary_magic(&[0x7F, b'E', b'L', b'F']));
    assert!(!is_macho_binary_magic(b"#!/bin/sh"));
    assert!(!is_macho_binary_magic(b"MZ\x90\x00"));
    assert!(!is_macho_binary_magic(b"hello"));
    assert!(!is_macho_binary_magic(&[]));
    assert!(!is_macho_binary_magic(&[0xCF, 0xFA, 0xED]));
}

/// rubash#3605: ELF native-image validation is structural, not a
/// four-byte magic prefix. Linux fs/binfmt_elf.c load_elf_binary refuses
/// truncated headers, invalid EI_CLASS/EI_DATA/EI_VERSION, and
/// non-executable e_type values; valid ET_EXEC/ET_DYN headers in either
/// endianness remain native-image candidates.
#[test]
fn elf_binary_magic_validates_header_structure() {
    let elf = |class: u8, data: u8, version: u8, e_type: u16, len: usize| {
        let mut buf = vec![0u8; len];
        if len >= 4 {
            buf[..4].copy_from_slice(b"\x7fELF");
        }
        if len > 4 {
            buf[4] = class;
        }
        if len > 5 {
            buf[5] = data;
        }
        if len > 6 {
            buf[6] = version;
        }
        if len >= 18 {
            let bytes = if data == 1 {
                e_type.to_le_bytes()
            } else {
                e_type.to_be_bytes()
            };
            buf[16..18].copy_from_slice(&bytes);
        }
        buf
    };

    // Minimal valid ELF64 headers: ET_EXEC and ET_DYN, little- and
    // big-endian. e_machine is intentionally unconstrained.
    for e_type in [2u16, 3] {
        for data in [1u8, 2] {
            assert!(
                is_elf_binary_magic(&elf(2, data, 1, e_type, 64)),
                "class=2 data={data} type={e_type}"
            );
        }
    }
    // Minimal valid ELF32 ET_EXEC header.
    assert!(is_elf_binary_magic(&elf(1, 1, 1, 2, 52)));
    assert!(is_elf_binary_magic(&elf(1, 2, 1, 2, 52)));

    // The issue reproducer and a header truncated at the ELF32 size
    // while declaring ELFCLASS64 are both invalid.
    assert!(!is_elf_binary_magic(b"\x7fELFgarbage"));
    assert!(!is_elf_binary_magic(&elf(2, 1, 1, 2, 52)));
    assert!(!is_elf_binary_magic(&elf(1, 1, 1, 2, 51)));
    assert!(!is_elf_binary_magic(&elf(2, 1, 1, 2, 17)));

    // Invalid identification bytes are rejected.
    for class in [0u8, 3, u8::MAX] {
        assert!(!is_elf_binary_magic(&elf(class, 1, 1, 2, 64)));
    }
    for data in [0u8, 3, u8::MAX] {
        assert!(!is_elf_binary_magic(&elf(2, data, 1, 2, 64)));
    }
    for version in [0u8, 2, u8::MAX] {
        assert!(!is_elf_binary_magic(&elf(2, 1, version, 2, 64)));
    }

    // ET_REL (.o) and other non-executable types are kernel ENOEXEC
    // cases, not directly executable images.
    for e_type in [0u16, 1, 4, 0xfe00, u16::MAX] {
        assert!(!is_elf_binary_magic(&elf(2, 1, 1, e_type, 64)));
        assert!(!is_elf_binary_magic(&elf(2, 2, 1, e_type, 64)));
    }

    // Non-ELF input remains false, including a short buffer shorter
    // than the fixed magic prefix.
    assert!(!is_elf_binary_magic(b"#!/bin/sh"));
    assert!(!is_elf_binary_magic(b"MZ\x90\x00"));
    assert!(!is_elf_binary_magic(b"\x7fEL"));
    assert!(!is_elf_binary_magic(&[]));
}

/// rubash#3605: on Linux a structurally valid ELF image bypasses the
/// ENOEXEC fallback, while corrupt or non-executable ELF headers stay
/// on the refusal path. On Apple kernels every ELF remains an ENOEXEC
/// candidate because Mach-O is the native format there.
#[cfg(unix)]
#[test]
fn native_binary_classifiers_admit_elf_images() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join("rubash-elf-classifiers");
    std::fs::create_dir_all(&base).unwrap();
    let write_exec = |name: &str, bytes: &[u8]| {
        let path = base.join(name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let elf = |class: u8, data: u8, version: u8, e_type: u16, len: usize| {
        let mut buf = vec![0u8; len];
        buf[..4].copy_from_slice(b"\x7fELF");
        buf[4] = class;
        buf[5] = data;
        buf[6] = version;
        let bytes = if data == 1 {
            e_type.to_le_bytes()
        } else {
            e_type.to_be_bytes()
        };
        buf[16..18].copy_from_slice(&bytes);
        buf
    };

    let valid64_exec = write_exec("elf64-exec", &elf(2, 1, 1, 2, 64));
    let valid64_dyn_be = write_exec("elf64-dyn-be", &elf(2, 2, 1, 3, 64));
    let valid32_exec = write_exec("elf32-exec", &elf(1, 1, 1, 2, 52));
    let truncated_magic = write_exec("elf-truncated-magic", b"\x7fELFgarbage");
    let truncated64 = write_exec("elf64-truncated", &elf(2, 1, 1, 2, 52));
    let invalid_class = write_exec("elf-invalid-class", &elf(3, 1, 1, 2, 64));
    let invalid_data = write_exec("elf-invalid-data", &elf(2, 3, 1, 2, 64));
    let invalid_version = write_exec("elf-invalid-version", &elf(2, 1, 2, 2, 64));
    let relocatable = write_exec("elf-rel-object", &elf(2, 1, 1, 1, 64));

    let elf_is_native = cfg!(not(target_vendor = "apple"));
    for path in [&valid64_exec, &valid64_dyn_be, &valid32_exec] {
        assert_eq!(
            program_execs_directly(path),
            elf_is_native,
            "{}",
            path.display()
        );
        assert_eq!(
            crate::executor::external_inner::is_enoexec_candidate(path),
            !elf_is_native,
            "{}",
            path.display()
        );
    }
    for path in [
        &truncated_magic,
        &truncated64,
        &invalid_class,
        &invalid_data,
        &invalid_version,
        &relocatable,
    ] {
        assert!(!program_execs_directly(path), "{}", path.display());
        assert!(
            crate::executor::external_inner::is_enoexec_candidate(path),
            "{}",
            path.display()
        );
    }
    for path in [
        &valid64_exec,
        &valid64_dyn_be,
        &valid32_exec,
        &truncated_magic,
        &truncated64,
        &invalid_class,
        &invalid_data,
        &invalid_version,
        &relocatable,
    ] {
        let _ = std::fs::remove_file(path);
    }
}

/// rubash#3510 rework + rubash#3625: the two pre-emptive native-binary
/// classifiers treat valid Mach-O images by platform — admitted on
/// macOS, where the Darwin kernel execs them, and still refused
/// elsewhere, where the kernel answers ENOEXEC. Truncated Mach-O
/// headers (< mach_header / < fat_header + nfat_arch * arch) are
/// rejected on every platform, matching XNU's ENOEXEC refusal.
#[cfg(unix)]
#[test]
fn native_binary_classifiers_admit_macho_images() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join("rubash-macho-classifiers");
    std::fs::create_dir_all(&base).unwrap();
    let write_exec = |name: &str, bytes: &[u8]| {
        let path = base.join(name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    // Thin Mach-O 64-bit (32-byte mach_header_64).
    let mut thin_bytes = vec![0u8; 32];
    thin_bytes[..8].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01]);
    let thin = write_exec("thin-macho", &thin_bytes);
    // Fat universal binary, 2 slices (8 + 2 * 20 = 48 bytes).
    let mut fat_bytes = vec![0u8; 48];
    fat_bytes[..8].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x02]);
    let fat = write_exec("fat-macho", &fat_bytes);
    // Fat64 universal binary, 2 slices (8 + 2 * 32 = 72 bytes).
    let mut fat64_bytes = vec![0u8; 72];
    fat64_bytes[..8].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBF, 0x00, 0x00, 0x00, 0x02]);
    let fat64 = write_exec("fat64-macho", &fat64_bytes);
    // Truncated Mach-O files: magic matches, header is incomplete.
    let truncated_thin = write_exec("truncated-thin", &thin_bytes[..12]);
    let truncated_fat = write_exec("truncated-fat", &fat_bytes[..12]);
    let truncated_fat64 = write_exec("truncated-fat64", &fat64_bytes[..40]);
    // Java class file: same FAT_MAGIC, major version 52 in the count slot.
    let mut class_bytes = vec![0u8; 64];
    class_bytes[..8].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0x00, 0x00, 0x34]);
    let class = write_exec("java-class", &class_bytes);
    // Shebangless text: the genuine ENOEXEC-candidate shape.
    let text = write_exec("plain-text", b"echo hi\n");
    // Sub-8-byte shebangless scripts: judged on their real prefix, not
    // on a short-read failure.
    let short_text = write_exec("short-text", b"echo hi");
    let tiny_text = write_exec("tiny-text", b"abc");
    if cfg!(target_os = "macos") {
        for path in [&thin, &fat, &fat64] {
            assert!(program_execs_directly(path), "{}", path.display());
            assert!(
                !crate::executor::external_inner::is_enoexec_candidate(path),
                "{}",
                path.display()
            );
        }
    } else {
        // Off macOS the kernel refuses Mach-O with ENOEXEC, so both
        // classifiers keep it on the refusal path (GNU: 126).
        for path in [&thin, &fat, &fat64] {
            assert!(!program_execs_directly(path), "{}", path.display());
            assert!(
                crate::executor::external_inner::is_enoexec_candidate(path),
                "{}",
                path.display()
            );
        }
    }
    for path in [&truncated_thin, &truncated_fat, &truncated_fat64] {
        assert!(!program_execs_directly(path), "{}", path.display());
        assert!(
            crate::executor::external_inner::is_enoexec_candidate(path),
            "{}",
            path.display()
        );
    }
    assert!(!program_execs_directly(&class));
    assert!(crate::executor::external_inner::is_enoexec_candidate(
        &class
    ));
    assert!(!program_execs_directly(&text));
    assert!(crate::executor::external_inner::is_enoexec_candidate(&text));
    for path in [&short_text, &tiny_text] {
        assert!(!program_execs_directly(path), "{}", path.display());
        assert!(
            crate::executor::external_inner::is_enoexec_candidate(path),
            "{}",
            path.display()
        );
    }
    for path in [
        &thin,
        &fat,
        &fat64,
        &truncated_thin,
        &truncated_fat,
        &truncated_fat64,
        &class,
        &text,
        &short_text,
        &tiny_text,
    ] {
        let _ = std::fs::remove_file(path);
    }
}

/// rubash#4271: on Unix, PE (`MZ`) binaries and `MZ`-prefixed shebangless
/// scripts are not directly exec-able by the kernel and must stay on the
/// ENOEXEC classification path in both `program_execs_directly` and
/// `is_enoexec_candidate`.
#[cfg(unix)]
#[test]
fn native_binary_classifiers_gate_mz_by_platform() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join("rubash-mz-classifiers");
    std::fs::create_dir_all(&base).unwrap();
    let write_exec = |name: &str, bytes: &[u8]| {
        let path = base.join(name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let pe_stub = write_exec("pe-stub", b"MZ\x90\x00\x03\x00\x00\x00");
    let mz_script = write_exec("mz-script", b"MZ=1\necho \"$MZ\"\n");
    for path in [&pe_stub, &mz_script] {
        assert!(!program_execs_directly(path), "{}", path.display());
        assert!(
            crate::executor::external_inner::is_enoexec_candidate(path),
            "{}",
            path.display()
        );
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
#[test]
fn path_walk_prefers_executable_and_falls_back_to_existing() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join("rubash-execbit-walk");
    let dir_a = base.join("a");
    let dir_b = base.join("b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let non_exec = dir_a.join("rubash-execwalk");
    std::fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
    let mut env = HashMap::new();
    env.insert(
        "PATH".to_string(),
        format!("{}:{}", dir_a.display(), dir_b.display()),
    );
    // file_to_lose_on (findcmd.c:591/695): no executable anywhere -> the
    // first existing non-executable regular file is the command; the
    // exec then fails with EACCES (126), not 127.
    assert_eq!(
        find_user_command_uncached("rubash-execwalk", &env, "", false),
        Some(non_exec)
    );
    // FS_EXEC_PREFERRED (findcmd.c:580): an executable in a LATER PATH
    // dir beats the earlier non-executable candidate.
    let exec = dir_b.join("rubash-execwalk");
    std::fs::write(&exec, b"#!/bin/sh\n").unwrap();
    let mut perms = std::fs::metadata(&exec).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&exec, perms).unwrap();
    assert_eq!(
        find_user_command_uncached("rubash-execwalk", &env, "", false),
        Some(exec)
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(not(windows))]
#[test]
fn unix_shell_lookup_falls_back_to_standard_paths() {
    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), "target/rubash-isolated-bin".to_string());

    assert!(find_shell(&env_vars).is_some());
}

#[cfg(windows)]
#[test]
fn windows_display_path_decodes_literal_glob_markers() {
    assert_eq!(
        shell_path_display_from_windows("C:/tmp/%RUBASH_QMARK%/%RUBASH_STAR%"),
        "C:/tmp/?/*"
    );
}

#[cfg(windows)]
#[test]
fn windows_shell_lookup_ignores_compatible_shell_env() {
    let native_exe = std::env::current_exe().unwrap();
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "RUBASH_COMPATIBLE_SHELL_PATH".to_string(),
        native_exe.to_string_lossy().to_string(),
    );
    env_vars.insert("PATH".to_string(), String::new());

    assert_eq!(find_shell(&env_vars), None);
    assert_eq!(find_user_command("sh", &env_vars), None);
}

#[cfg(windows)]
#[test]
fn windows_shell_lookup_does_not_probe_path() {
    let bin_dir = std::env::temp_dir().join("rubash-path-only-shell-bin");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let shell = bin_dir.join("sh.exe");
    fs::write(&shell, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());

    assert_eq!(find_shell(&env_vars), None);
    assert_eq!(find_user_command("sh", &env_vars), Some(shell));
    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_shell_lookup_uses_explicit_internal_shell() {
    let shell = std::env::current_exe().unwrap();
    let mut env_vars = HashMap::new();
    env_vars.insert(
        COMPATIBLE_SHELL_PATH_ENV.to_string(),
        shell.to_string_lossy().to_string(),
    );
    env_vars.insert("PATH".to_string(), String::new());

    assert_eq!(find_shell(&env_vars), Some(shell));
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_works_with_mixed_case_path() {
    // On Windows, std::env::vars() returns PATH as "Path" (capital P).
    // find_user_command reads env_vars.get("PATH") (all caps), so we should
    // fail to find the command when only "Path" is set. This test documents
    // the upstream behavior and motivates the init.rs fix that mirrors
    // the value into the all-caps key.
    let target_dir = std::env::temp_dir().join("rubash-mixed-case-path");
    let _ = fs::remove_dir_all(&target_dir);
    fs::create_dir_all(&target_dir).unwrap();
    let marker = target_dir.join("cmd.exe");
    fs::write(&marker, "").unwrap();

    // This lookup attempts to find "cmd" using only the all-caps PATH key,
    // which is what Executor::new() will hold after the init.rs fix runs.
    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), target_dir.to_string_lossy().to_string());
    assert_eq!(
        find_user_command("cmd", &env_vars).map(|p| p.to_string_lossy().to_string()),
        Some(marker.to_string_lossy().to_string()),
    );

    let _ = fs::remove_dir_all(&target_dir);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_cache_invalidates_on_path_change() {
    // The resolution cache keys results on a fingerprint of the env vars
    // that affect lookup. Assigning PATH must reset it so a command that
    // missed under the old PATH resolves under the new one.
    let bin_dir = std::env::temp_dir().join("rubash-lookup-cache-path-change");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let marker = bin_dir.join("newtool.exe");
    fs::write(&marker, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), String::new());
    assert_eq!(find_user_command("newtool", &env_vars), None);

    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
    assert_eq!(find_user_command("newtool", &env_vars), Some(marker));

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_fails_when_only_path_lower_is_set() {
    // Direct counter-test for the casing bug: setting the OS-side
    // "Path" (capital P) without the all-caps "PATH" key causes
    // find_user_command to miss the command. Bug surfaces in shells
    // embedding rubash on Windows until Executor::new() normalizes.
    let target_dir = std::env::temp_dir().join("rubash-only-path-lower");
    let _ = fs::remove_dir_all(&target_dir);
    std::fs::create_dir_all(&target_dir).unwrap();
    let marker = target_dir.join("cmd.exe");
    std::fs::write(&marker, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("Path".to_string(), target_dir.to_string_lossy().to_string());

    // find_user_command has no normalization itself; the init.rs workaround
    // upstream performs the casing mirror. Without that workaround, this
    // lookup returns None.
    assert_eq!(
        find_user_command("cmd", &env_vars),
        None,
        "find_user_command should not see the lowercase Path key until init.rs normalizes"
    );

    let _ = std::fs::remove_dir_all(&target_dir);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_splits_bash_style_prefix_before_native_path() {
    let empty_dir = std::env::temp_dir().join("rubash-bash-style-path-prefix-empty");
    let bin_dir = std::env::temp_dir().join("rubash-bash-style-path-prefix-bin");
    let _ = fs::remove_dir_all(&empty_dir);
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&empty_dir).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();

    let marker = bin_dir.join("clear.exe");
    fs::write(&marker, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "PATH".to_string(),
        format!(
            "{}:{};C:/definitely/missing",
            windows_shell_path(&empty_dir),
            windows_shell_path(&bin_dir)
        ),
    );

    assert_eq!(find_user_command("clear", &env_vars), Some(marker));

    let _ = fs::remove_dir_all(empty_dir);
    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_maps_logical_usr_bin_from_shell_root() {
    let root = std::env::temp_dir().join("rubash-logical-root-absolute-command");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("usr").join("bin")).unwrap();
    let command = root.join("usr").join("bin").join("tool.exe");
    fs::write(&command, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "RUBASH_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    assert_eq!(find_user_command("/usr/bin/tool", &env_vars), Some(command));
    let _ = fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn windows_bin_commands_fall_back_to_path_lookup() {
    // `/bin/X` and `/usr/bin/X` name the system tool namespace, which
    // has no Windows location without a shell root; resolve the
    // basename through PATH so suites spawn real subprocesses instead
    // of hitting "command not found".
    let dir = std::env::temp_dir().join("rubash-bin-path-fallback");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let sh = dir.join("sh.exe");
    let cat = dir.join("cat.exe");
    fs::write(&sh, "").unwrap();
    fs::write(&cat, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());

    assert_eq!(find_user_command("/bin/sh", &env_vars), Some(sh.clone()));
    assert_eq!(find_user_command("/usr/bin/sh", &env_vars), Some(sh));
    assert_eq!(find_user_command("/bin/cat", &env_vars), Some(cat.clone()));
    assert_eq!(find_user_command("/usr/bin/cat", &env_vars), Some(cat));
    // Basenames absent from PATH keep the 127 result; non-/bin
    // absolute paths and nested paths never fall back.
    assert_eq!(find_user_command("/bin/nonexistent-tool", &env_vars), None);
    assert_eq!(find_user_command("/sbin/cat", &env_vars), None);
    assert_eq!(find_user_command("/bin/sub/cat", &env_vars), None);
    let _ = fs::remove_dir_all(dir);
}

#[cfg(windows)]
#[test]
fn windows_neutral_shell_root_env_drives_root_resolution() {
    // The neutral __RUBASH_SHELL_ROOT name must be sufficient on its own;
    // RUBASH_ROOT is a compatibility fallback only.
    let root = std::env::temp_dir().join("rubash-neutral-shell-root");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("etc")).unwrap();
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );
    assert_eq!(
        shell_path_to_windows("/etc/config", &env_vars),
        root.join("etc").join("config")
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn winux_purge_s3_configured_shell_root_ignores_winuxsh_root() {
    // Winux purge S3 (bridge demolition, not a rename): WINUXSH_ROOT
    // is no longer a root-resolution input. A legacy-only environment
    // resolves no root at all; the surviving names keep their order
    // (__RUBASH_SHELL_ROOT leads, RUBASH_ROOT is the fallback).
    let mut env_vars = HashMap::new();
    env_vars.insert("WINUXSH_ROOT".to_string(), "/legacy/root".to_string());
    assert_eq!(configured_shell_root(&env_vars), None);

    env_vars.insert("RUBASH_ROOT".to_string(), "/fallback/root".to_string());
    assert_eq!(
        configured_shell_root(&env_vars),
        Some(PathBuf::from("/fallback/root"))
    );

    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        "/neutral/root".to_string(),
    );
    assert_eq!(
        configured_shell_root(&env_vars),
        Some(PathBuf::from("/neutral/root"))
    );
}

/// Dual-layer /etc fallback fixtures (niubash#1144): a scratch
/// base holding a user root and a machine root, plus an env
/// naming both. Callers remove the returned base when done.
fn etc_fallback_roots(tag: &str) -> (PathBuf, PathBuf, PathBuf, HashMap<String, String>) {
    let base = std::env::temp_dir().join(format!("rubash-etc-fallback-{tag}"));
    let _ = std::fs::remove_dir_all(&base);
    let user_root = base.join("user");
    let machine_root = base.join("machine");
    std::fs::create_dir_all(user_root.join("etc")).unwrap();
    std::fs::create_dir_all(machine_root.join("etc")).unwrap();
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        user_root.to_string_lossy().to_string(),
    );
    env_vars.insert(
        "__RUBASH_MACHINE_SHELL_ROOT".to_string(),
        machine_root.to_string_lossy().to_string(),
    );
    (base, user_root, machine_root, env_vars)
}

#[test]
fn etc_fallback_machine_only_file_resolves_to_machine_layer() {
    let (base, user_root, machine_root, env_vars) = etc_fallback_roots("machine-only");
    std::fs::write(machine_root.join("etc").join("profile"), b"# machine\n").unwrap();
    assert_eq!(
        shell_path_to_windows("/etc/profile", &env_vars),
        machine_root.join("etc").join("profile")
    );
    // The /etc directory itself falls back the same way when the
    // user layer has no etc directory at all.
    let _ = std::fs::remove_dir_all(user_root.join("etc"));
    assert_eq!(
        shell_path_to_windows("/etc", &env_vars),
        machine_root.join("etc")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn etc_fallback_user_layer_wins_when_present_in_both() {
    let (base, user_root, machine_root, env_vars) = etc_fallback_roots("user-wins");
    std::fs::write(user_root.join("etc").join("profile"), b"# user\n").unwrap();
    std::fs::write(machine_root.join("etc").join("profile"), b"# machine\n").unwrap();
    assert_eq!(
        shell_path_to_windows("/etc/profile", &env_vars),
        user_root.join("etc").join("profile")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn etc_fallback_missing_in_both_layers_stays_on_user_layer() {
    // Creation semantics: a path that exists in neither layer must
    // keep resolving to the user layer so writes land there.
    let (base, user_root, _machine_root, env_vars) = etc_fallback_roots("neither");
    assert_eq!(
        shell_path_to_windows("/etc/newfile", &env_vars),
        user_root.join("etc").join("newfile")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn etc_fallback_write_intent_never_leaves_user_layer() {
    // The fallback is a read affordance. A write-intent
    // resolution of a machine-only /etc path must name the
    // user-layer location, so a redirect creates its override
    // there instead of truncating the shared machine file.
    let (base, user_root, machine_root, env_vars) = etc_fallback_roots("write-intent");
    std::fs::write(machine_root.join("etc").join("profile"), b"# machine\n").unwrap();
    assert_eq!(
        shell_path_to_windows_for_write("/etc/profile", &env_vars),
        user_root.join("etc").join("profile")
    );
    // ...while the read-intent resolution of the same path
    // still falls back (the intents disagree exactly here).
    assert_eq!(
        shell_path_to_windows("/etc/profile", &env_vars),
        machine_root.join("etc").join("profile")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn etc_fallback_does_not_reach_outside_etc() {
    let (base, user_root, machine_root, env_vars) = etc_fallback_roots("outside");
    std::fs::create_dir_all(machine_root.join("bin")).unwrap();
    std::fs::write(machine_root.join("bin").join("tool"), b"").unwrap();
    std::fs::create_dir_all(machine_root.join("etcfoo")).unwrap();
    std::fs::write(machine_root.join("etcfoo").join("x"), b"").unwrap();
    assert_eq!(
        shell_path_to_windows("/bin/tool", &env_vars),
        user_root.join("bin").join("tool")
    );
    assert_eq!(
        shell_path_to_windows("/etcfoo/x", &env_vars),
        user_root.join("etcfoo").join("x")
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// /etc system-file quartet fixtures (rubash#4721): a scratch
/// SystemRoot and a scratch shell root, plus an env naming both,
/// so a resolution shows which root it landed under. Callers
/// remove the returned base when done.
#[cfg(windows)]
fn etc_system_file_roots(tag: &str) -> (PathBuf, PathBuf, PathBuf, HashMap<String, String>) {
    let base = std::env::temp_dir().join(format!("rubash-etc-system-{tag}"));
    let _ = std::fs::remove_dir_all(&base);
    let system_root = base.join("WinRoot");
    let shell_root = base.join("shell");
    std::fs::create_dir_all(system_root.join("System32").join("drivers").join("etc")).unwrap();
    std::fs::create_dir_all(shell_root.join("etc")).unwrap();
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "SystemRoot".to_string(),
        system_root.to_string_lossy().to_string(),
    );
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        shell_root.to_string_lossy().to_string(),
    );
    (base, system_root, shell_root, env_vars)
}

#[cfg(windows)]
fn drivers_etc(system_root: &PathBuf) -> PathBuf {
    system_root.join("System32").join("drivers").join("etc")
}

#[cfg(windows)]
#[test]
fn etc_system_file_quartet_resolves_to_windows_drivers_etc() {
    let (base, system_root, _shell_root, env_vars) = etc_system_file_roots("quartet");
    let dir = drivers_etc(&system_root);
    assert_eq!(
        shell_path_to_windows("/etc/hosts", &env_vars),
        dir.join("hosts")
    );
    assert_eq!(
        shell_path_to_windows("/etc/networks", &env_vars),
        dir.join("networks")
    );
    assert_eq!(
        shell_path_to_windows("/etc/services", &env_vars),
        dir.join("services")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn etc_protocols_resolves_to_singular_windows_protocol() {
    // The trap in the quartet: the POSIX name is plural, the
    // Windows resolver file is the singular `protocol`. A basename
    // passthrough would name a file that does not exist.
    let (base, system_root, _shell_root, env_vars) = etc_system_file_roots("protocols");
    let resolved = shell_path_to_windows("/etc/protocols", &env_vars);
    assert_eq!(resolved, drivers_etc(&system_root).join("protocol"));
    assert_ne!(resolved, drivers_etc(&system_root).join("protocols"));
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn etc_system_file_quartet_beats_shell_root_for_read_and_write() {
    // The quartet names the OS file itself, so it wins over the
    // install-tree layers even when the user layer carries its own
    // copy — and unlike the niubash#1144 machine-layer fallback it
    // is not a read affordance: a write-intent resolution lands on
    // the real file too.
    let (base, system_root, shell_root, env_vars) = etc_system_file_roots("precedence");
    std::fs::write(shell_root.join("etc").join("hosts"), b"# install copy\n").unwrap();
    assert_eq!(
        shell_path_to_windows("/etc/hosts", &env_vars),
        drivers_etc(&system_root).join("hosts")
    );
    assert_eq!(
        shell_path_to_windows_for_write("/etc/hosts", &env_vars),
        drivers_etc(&system_root).join("hosts")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn etc_system_file_quartet_applies_without_shell_root() {
    let (base, system_root, _shell_root, mut env_vars) = etc_system_file_roots("no-root");
    env_vars.remove("__RUBASH_SHELL_ROOT");
    assert_eq!(configured_shell_root(&env_vars), None);
    assert_eq!(
        shell_path_to_windows("/etc/services", &env_vars),
        drivers_etc(&system_root).join("services")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn etc_non_quartet_paths_keep_the_root_map() {
    // The set is closed: neighbours of the quartet stay on the
    // install-tree mapping (user layer), and a quartet name with a
    // trailing component is not the file itself.
    let (base, _system_root, shell_root, env_vars) = etc_system_file_roots("non-quartet");
    for name in ["hostname", "passwd", "profile", "protocols.bak"] {
        assert_eq!(
            shell_path_to_windows(&format!("/etc/{name}"), &env_vars),
            shell_root.join("etc").join(name),
            "/etc/{name} must stay on the shell root"
        );
    }
    assert_eq!(
        shell_path_to_windows("/etc/hosts/inner", &env_vars),
        shell_root.join("etc").join("hosts").join("inner")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(windows)]
#[test]
fn etc_system_file_quartet_is_a_virtual_root_for_argv() {
    // Native-child argv translation classifies the quartet as
    // root-map-shaped even with no shell root configured, because
    // shell_path_to_windows resolves the names in every
    // configuration; a non-quartet /etc name keeps the root gate.
    let (base, _system_root, _shell_root, mut env_vars) = etc_system_file_roots("argv");
    env_vars.remove("__RUBASH_SHELL_ROOT");
    for name in ["hosts", "networks", "services", "protocols"] {
        assert!(
            windows_virtual_system_root_argument(&format!("/etc/{name}"), &env_vars),
            "/etc/{name} must classify as a virtual system root"
        );
    }
    assert!(!windows_virtual_system_root_argument(
        "/etc/hostname",
        &env_vars
    ));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn configured_machine_shell_root_takes_first_non_empty() {
    let mut env_vars = HashMap::new();
    assert_eq!(configured_machine_shell_root(&env_vars), None);
    env_vars.insert("__RUBASH_MACHINE_SHELL_ROOT".to_string(), String::new());
    assert_eq!(configured_machine_shell_root(&env_vars), None);
    env_vars.insert(
        "__RUBASH_MACHINE_SHELL_ROOT".to_string(),
        "/machine/root".to_string(),
    );
    assert_eq!(
        configured_machine_shell_root(&env_vars),
        Some(PathBuf::from("/machine/root"))
    );
}

#[cfg(windows)]
#[test]
fn winux_purge_s5_shell_root_with_only_winuxsh_exe_is_not_adopted() {
    // Winux purge S5 (probe demolition): the engine no longer probes
    // <shell-root>/winuxsh.exe when resolving a standard /bin/bash
    // path. A configured root whose only shell-looking payload is
    // the legacy exe name must not be adopted; resolution falls
    // through to the PATH search (empty here, so no result).
    let root = std::env::temp_dir().join("rubash-winux-purge-s5-winuxsh-only-root");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("winuxsh.exe"), b"").unwrap();
    let empty_path_dir = std::env::temp_dir().join("rubash-winux-purge-s5-empty-path");
    let _ = fs::remove_dir_all(&empty_path_dir);
    fs::create_dir_all(&empty_path_dir).unwrap();
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );
    env_vars.insert(
        "PATH".to_string(),
        empty_path_dir.to_string_lossy().to_string(),
    );
    assert_eq!(find_user_command("/bin/bash", &env_vars), None);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&empty_path_dir);
}

#[cfg(windows)]
#[test]
fn windows_shell_root_maps_root_and_clamps_parent_components() {
    let root = std::env::temp_dir().join("rubash-logical-root-paths");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "RUBASH_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );
    env_vars.insert("TMPDIR".to_string(), r"C:\Windows\Temp".to_string());

    assert_eq!(shell_path_to_windows("/", &env_vars), root);
    assert_eq!(
        shell_path_to_windows("/bin/../etc/config", &env_vars),
        root.join("etc").join("config")
    );
    // /tmp resolves through TMPDIR even when a shell root is configured
    // (unixwin/niubash#94), never below a possibly read-only root.
    assert_eq!(
        shell_path_to_windows("/tmp/cache", &env_vars),
        PathBuf::from(r"C:\Windows\Temp").join("cache")
    );
    assert_eq!(
        shell_path_to_windows("/c/Users/example", &env_vars),
        PathBuf::from(r"C:\Users\example")
    );
    assert_eq!(
        shell_path_to_windows("C:/Users/example", &env_vars),
        PathBuf::from(r"C:/Users/example")
    );
    // A drive pattern after real path components is an invalid mid-path
    // component (Win32: a colon is only valid at position 1; GNU stat
    // fails on the analogous doubled /mnt path), not a drive designator
    // — the joined text stays relative to the Z: root so `[[ -f ]]`
    // fails like bashdb's `_Dbg_dir` join does on GNU. Since
    // rubash#4188 the funnel encodes that component like any other
    // colon component (`D<F03A>`): the path is still anchored under
    // Z:\nope (no tail truncation — the invariant this pin guards)
    // and still names nothing that exists, so the stat still fails.
    assert_eq!(
        shell_path_to_windows(
            "Z:/nope/D:/repo/rubash/target/bashdb-probe-target.sh",
            &env_vars
        ),
        PathBuf::from("Z:\\nope\\D\u{F03A}\\repo\\rubash\\target\\bashdb-probe-target.sh")
    );
    // A drive pattern directly after the leading slash IS a prefix
    // drive designator (the `/D:/…` spelling).
    assert_eq!(
        shell_path_to_windows("/D:/repo/rubash/target/bashdb-probe-target.sh", &env_vars),
        PathBuf::from(r"D:\repo\rubash\target\bashdb-probe-target.sh")
    );
    assert_eq!(
        shell_path_to_windows("/dev/null", &env_vars),
        PathBuf::from("NUL")
    );
    assert_eq!(
        shell_path_to_windows("/dev/fd/1", &env_vars),
        PathBuf::from(r"\\.\RUBASH_UNSUPPORTED_DEVICE")
    );
}

#[test]
fn ntfs_colon_mapping_encodes_every_component() {
    // rubash#4188: the funnel encodes ':' in EVERY component, not
    // only the final one — the build side (the named-mkdir chain)
    // and the MSYS contract both encode per component, so a
    // lookup that stops at the final component cannot reach a
    // directory the shell itself created (`mkdir -p x:y/z` then
    // `[ -d x:y/z ]` missed). The mapping fn is platform-free
    // text handling, so these pins run on every host; the
    // windows-only call site gates their effect.
    let enc = |s: &str| map_ntfs_colon_components(PathBuf::from(s));
    // Non-final components (the #4188 shapes).
    assert_eq!(enc(r"x:y\z"), PathBuf::from("x\u{F03A}y\\z"));
    assert_eq!(enc("x:y/z"), PathBuf::from("x\u{F03A}y/z"));
    assert_eq!(
        enc(r"a:b\c:d\e:f"),
        PathBuf::from("a\u{F03A}b\\c\u{F03A}d\\e\u{F03A}f")
    );
    // Final-component shapes keep the #359 behavior.
    assert_eq!(enc("a:b.log"), PathBuf::from("a\u{F03A}b.log"));
    assert_eq!(
        enc("2026-09-30 14:48:26 UTC.log"),
        PathBuf::from("2026-09-30 14\u{F03A}48\u{F03A}26 UTC.log")
    );
    // The leading drive designator is exempt in its absolute
    // form only; the rest of the path still encodes.
    assert_eq!(enc(r"C:\x:y"), PathBuf::from("C:\\x\u{F03A}y"));
    assert_eq!(enc("C:/x:y/z:w"), PathBuf::from("C:/x\u{F03A}y/z\u{F03A}w"));
    assert_eq!(enc("C:\\"), PathBuf::from("C:\\"));
    assert_eq!(enc(r"D:\plain\path"), PathBuf::from(r"D:\plain\path"));
    // A bare `C:` is a RELATIVE colon name (the #4150 control:
    // Git Bash creates the encoded name in the cwd), and a
    // drive-relative `C:foo` is an ordinary colon component —
    // neither is the absolute designator.
    assert_eq!(enc("C:"), PathBuf::from("C\u{F03A}"));
    assert_eq!(enc("C:foo"), PathBuf::from("C\u{F03A}foo"));
    // A designator-shaped component mid-path is not the path's
    // drive: it encodes like any other component (the doubled
    // drive text stays anchored under its first drive — only
    // the invalid component takes the encoded spelling).
    assert_eq!(
        enc(r"Z:\nope\D:\repo\x"),
        PathBuf::from("Z:\\nope\\D\u{F03A}\\repo\\x")
    );
    // UNC: server/share carry no colon; components encode.
    assert_eq!(
        enc(r"\\srv\share\a:b\c"),
        PathBuf::from("\\\\srv\\share\\a\u{F03A}b\\c")
    );
    assert_eq!(enc(r"\\srv\share"), PathBuf::from(r"\\srv\share"));
    // Verbatim / device prefixes keep their designator.
    assert_eq!(enc(r"\\?\D:\a:b"), PathBuf::from("\\\\?\\D:\\a\u{F03A}b"));
    assert_eq!(
        enc(r"\\?\UNC\srv\share\a:b\c:d"),
        PathBuf::from("\\\\?\\UNC\\srv\\share\\a\u{F03A}b\\c\u{F03A}d")
    );
    // No colon beyond the designator: returned untouched.
    assert_eq!(enc(r"C:\plain"), PathBuf::from(r"C:\plain"));
}

#[cfg(windows)]
#[test]
fn windows_tmp_prefers_tmpdir_even_with_shell_root() {
    // unixwin/niubash#94: a shell root under a non-user-writable install
    // dir must not leave /tmp read-only; TMPDIR wins over <root>/tmp.
    let root = std::env::temp_dir().join("rubash-tmp-shell-root");
    let tmp = std::env::temp_dir().join("rubash-tmpdir-base");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );
    env_vars.insert("TMPDIR".to_string(), tmp.to_string_lossy().to_string());

    assert_eq!(shell_path_to_windows("/tmp", &env_vars), tmp);
    assert_eq!(
        shell_path_to_windows("/tmp/cache", &env_vars),
        tmp.join("cache")
    );

    // A TMPDIR that spells the virtual /tmp itself must not recurse;
    // it falls back to the real process temp dir.
    env_vars.insert("TMPDIR".to_string(), "/tmp".to_string());
    assert_eq!(
        shell_path_to_windows("/tmp/x", &env_vars),
        std::env::temp_dir().join("x")
    );
    env_vars.insert("TMPDIR".to_string(), "/tmp/".to_string());
    assert_eq!(
        shell_path_to_windows("/tmp/y", &env_vars),
        std::env::temp_dir().join("y")
    );

    // With no TMPDIR at all /tmp lands in the process temp dir too.
    env_vars.remove("TMPDIR");
    assert_eq!(
        shell_path_to_windows("/tmp", &env_vars),
        std::env::temp_dir()
    );
}

#[cfg(windows)]
#[test]
fn windows_var_tmp_stays_in_user_temp_even_with_shell_root() {
    // unixwin/niubash#94: /var/tmp follows /tmp into the per-user temp
    // namespace so a read-only install root cannot break it either.
    let root = std::env::temp_dir().join("rubash-var-tmp-shell-root");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    let var_tmp = windows_var_tmp_dir().unwrap();
    assert_eq!(shell_path_to_windows("/var/tmp", &env_vars), var_tmp);
    assert_eq!(
        shell_path_to_windows("/var/tmp/f", &env_vars),
        var_tmp.join("f")
    );
    // Other /var children still live below the shell root.
    assert_eq!(
        shell_path_to_windows("/var/log/x", &env_vars),
        root.join("var").join("log").join("x")
    );
}

#[cfg(windows)]
#[test]
fn windows_home_path_maps_to_real_user_profiles_parent() {
    let real_home = std::env::temp_dir()
        .join("rubash-real-home-paths")
        .join("alice");
    let mut env_vars = HashMap::new();
    env_vars.insert("HOME".to_string(), real_home.to_string_lossy().to_string());

    assert_eq!(
        shell_path_to_windows("/home", &env_vars),
        real_home.parent().unwrap()
    );
    assert_eq!(
        shell_path_to_windows("/home/alice/docs", &env_vars),
        real_home.join("docs")
    );
}

#[cfg(windows)]
#[test]
fn windows_home_path_uses_real_profile_before_shell_root() {
    let shell_root = std::env::temp_dir().join("rubash-home-shell-root");
    let user_profile = std::env::temp_dir()
        .join("rubash-real-userprofile")
        .join("bob");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        shell_root.to_string_lossy().to_string(),
    );
    env_vars.insert("HOME".to_string(), "/home/bob".to_string());
    env_vars.insert(
        "USERPROFILE".to_string(),
        user_profile.to_string_lossy().to_string(),
    );

    assert_eq!(
        shell_path_to_windows("/home", &env_vars),
        user_profile.parent().unwrap()
    );
    assert_eq!(
        shell_path_to_windows("/home/bob/project", &env_vars),
        user_profile.join("project")
    );
}

#[cfg(windows)]
#[test]
fn windows_shell_root_selects_logical_standard_path() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    assert_eq!(
        standard_path(&env_vars),
        "/usr/local/bin:/usr/bin:/bin".to_string()
    );
}

#[cfg(windows)]
#[test]
fn windows_dispatcher_requires_explicit_session_path() {
    let dir = std::env::temp_dir().join("rubash-explicit-winuxcmd-dispatcher");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dispatcher = dir.join("winuxcmd.exe");
    fs::write(&dispatcher, b"").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());
    assert_eq!(find_winuxcmd_dispatcher(&env_vars), None);

    env_vars.insert(
        "WINUXCMD_PATH".to_string(),
        dispatcher.to_string_lossy().to_string(),
    );
    assert_eq!(find_winuxcmd_dispatcher(&env_vars), Some(dispatcher));
    let _ = fs::remove_dir_all(dir);
}

#[cfg(windows)]
#[test]
fn windows_real_installation_tree_resolves_commands_without_provider_overlay() {
    let root = std::env::temp_dir().join("rubash-real-winuxcmd-tree");
    let _ = fs::remove_dir_all(&root);
    let shell_root = root.join("winuxcmd");
    fs::create_dir_all(shell_root.join("bin")).unwrap();
    fs::create_dir_all(shell_root.join("usr").join("bin")).unwrap();

    let dispatcher = shell_root.join("usr").join("bin").join("winuxcmd.exe");
    let bin_command = shell_root.join("bin").join("ls.exe");
    let usr_command = shell_root.join("usr").join("bin").join("awk.exe");
    fs::write(&dispatcher, b"").unwrap();
    fs::write(&bin_command, b"").unwrap();
    fs::write(&usr_command, b"").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        shell_root.to_string_lossy().to_string(),
    );
    env_vars.insert(
        "WINUXCMD_PATH".to_string(),
        dispatcher.to_string_lossy().to_string(),
    );
    env_vars.insert(
        "WINUXCMD_HOME".to_string(),
        shell_root.to_string_lossy().to_string(),
    );

    assert_eq!(find_user_command("/usr/bin/ls", &env_vars), None);
    assert_eq!(
        find_user_command("/bin/ls", &env_vars),
        Some(bin_command.clone())
    );
    assert_eq!(
        shell_path_to_windows_for_lookup("/usr/bin/awk", &env_vars),
        usr_command
    );
    assert_eq!(
        find_user_command("/usr/bin/awk", &env_vars),
        Some(shell_root.join("usr").join("bin").join("awk.exe"))
    );

    let _ = fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn windows_real_bin_directory_view_excludes_wpm_state() {
    let root = std::env::temp_dir().join("rubash-real-bin-directory-view");
    let _ = fs::remove_dir_all(&root);
    let shell_root = root.join("winuxcmd");
    fs::create_dir_all(shell_root.join("usr").join("bin")).unwrap();
    fs::create_dir_all(shell_root.join(".wpm").join("cache")).unwrap();
    fs::write(shell_root.join("usr").join("bin").join("local.exe"), b"").unwrap();
    fs::write(shell_root.join("usr").join("bin").join("ls.exe"), b"").unwrap();
    fs::write(shell_root.join("usr").join("bin").join("wpm.exe"), b"").unwrap();
    fs::write(shell_root.join(".wpm").join("cache").join("jq.exe"), b"").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        shell_root.to_string_lossy().to_string(),
    );
    env_vars.insert(
        "WINUXCMD_HOME".to_string(),
        shell_root.to_string_lossy().to_string(),
    );

    let entries = shell_directory_entries("/usr/bin", &env_vars).unwrap();
    let names = entries
        .into_iter()
        .map(|entry| entry.name)
        .collect::<HashSet<_>>();
    assert!(names.contains("local.exe"));
    assert!(names.contains("ls.exe"));
    assert!(names.contains("wpm.exe"));
    assert!(!names.contains(".wpm"));
    assert!(!names.contains("jq.exe"));

    let _ = fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn windows_real_path_process_entries_use_only_backing_directory() {
    let root = std::env::temp_dir().join("rubash-real-path-process-entries");
    let _ = fs::remove_dir_all(&root);
    let shell_root = root.join("winuxcmd");
    fs::create_dir_all(shell_root.join("usr").join("bin")).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        shell_root.to_string_lossy().to_string(),
    );
    let entries = shell_path_process_entries("/usr/bin", &env_vars);
    assert_eq!(entries, vec![shell_root.join("usr").join("bin")]);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn winuxcmd_installation_root_is_derived_from_canonical_and_legacy_paths() {
    let root = std::env::temp_dir().join("rubash-winuxcmd-installation-root");
    assert_eq!(
        winuxcmd_installation_root_from_path(&root.join("usr/bin/winuxcmd.exe")),
        root
    );
    assert_eq!(
        winuxcmd_installation_root_from_path(&root.join("usr/bin")),
        root
    );
    assert_eq!(
        winuxcmd_installation_root_from_path(&root.join("winuxcmd.exe")),
        root
    );
}

#[test]
fn dispatcher_command_name_strips_logical_bin_prefixes() {
    assert_eq!(dispatcher_command_name("head"), "head");
    assert_eq!(dispatcher_command_name("/bin/cat"), "cat");
    assert_eq!(dispatcher_command_name("/usr/bin/cat"), "cat");
    assert_eq!(dispatcher_command_name("/usr/local/bin/cat"), "cat");
}

#[cfg(windows)]
#[test]
fn windows_cmd_switches_are_not_mapped_into_shell_root() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );
    let program = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let args = vec!["/C".to_string(), "echo child".to_string()];
    let (command, _) =
        external_command_for_named_program(&program, Some("cmd.exe"), &args, &env_vars, false);
    let actual = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(actual, args);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_prefers_native_wrapper_before_extensionless_script() {
    let bin_dir = std::env::temp_dir().join("rubash-native-wrapper-before-script");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("code");
    let wrapper = bin_dir.join("code.cmd");
    fs::write(&script, "#!/usr/bin/env sh\n").unwrap();
    fs::write(&wrapper, "@echo off\r\n").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
    env_vars.insert("PATHEXT".to_string(), ".EXE;.PS1".to_string());

    assert_eq!(find_user_command("code", &env_vars), Some(wrapper));

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_find_user_command_prefers_ps1_before_extensionless_script() {
    let bin_dir = std::env::temp_dir().join("rubash-ps1-before-script");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("tool");
    let wrapper = bin_dir.join("tool.ps1");
    fs::write(&script, "#!/usr/bin/env sh\n").unwrap();
    fs::write(&wrapper, "Write-Output tool\r\n").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());
    env_vars.insert("PATHEXT".to_string(), ".EXE".to_string());

    assert_eq!(find_user_command("tool", &env_vars), Some(wrapper));

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_extensionless_script_without_sh_falls_back_to_current_shell() {
    let bin_dir = std::env::temp_dir().join("rubash-extensionless-self-shell");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("code");
    fs::write(&script, "#!/usr/bin/env sh\n").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), String::new());

    let (command, used_shell) = external_command_for_program(&script, &[".".into()], &env_vars);
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(used_shell);
    assert_eq!(
        PathBuf::from(command.get_program()),
        std::env::current_exe().unwrap()
    );
    // The wrapper's script argument is the child shell's $0
    // (findcmd.c:395 + execute_cmd.c:6252), carried in forward-slash
    // form — not the resolved Windows backslash path.
    assert_eq!(
        args,
        vec![script.to_string_lossy().replace('\\', "/"), ".".into()]
    );

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_ps1_commands_run_through_powershell_file() {
    let bin_dir = std::env::temp_dir().join("rubash-powershell-bin");
    let _ = fs::remove_dir_all(&bin_dir);
    fs::create_dir_all(&bin_dir).unwrap();
    let pwsh = bin_dir.join("pwsh");
    fs::write(&pwsh, "").unwrap();
    let script = bin_dir.join("probe.ps1");
    fs::write(&script, "").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), bin_dir.to_string_lossy().to_string());

    let (command, used_shell) =
        external_command_for_program(&script, &["one".into(), "two".into()], &env_vars);
    let expected_script = cmd_compatible_windows_path(&script)
        .to_string_lossy()
        .to_string();
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(PathBuf::from(command.get_program()), pwsh);
    assert_eq!(
        args,
        vec![
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            expected_script,
            "one".to_string(),
            "two".to_string(),
        ]
    );

    let _ = fs::remove_dir_all(bin_dir);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_translate_shell_display_paths() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("head.exe"),
        &["/c/Users/example/file.txt".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec![r"C:\Users\example\file.txt"]);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_preserve_native_literals_and_options() {
    let root = std::env::temp_dir().join("rubash-native-argv-literals");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("pwsh.exe"),
        &[
            "-Command".to_string(),
            r"Copy-Item full\bin\* smoke -Force".to_string(),
            "repos/nmap/nmap/contents/configure.ac?ref=v7.991".to_string(),
            "--send-only".to_string(),
            "/CN=test".to_string(),
        ],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    // push_external_args wraps wildcard-bearing argv in double quotes so
    // MSYS2/WinuxCmd-hosted children do not re-glob them (niubash#119):
    // `*` and `?` reach the child literally through CommandLineToArgvW.
    assert_eq!(
        args,
        vec![
            "-Command".to_string(),
            r#""Copy-Item full\bin\* smoke -Force""#.to_string(),
            r#""repos/nmap/nmap/contents/configure.ac?ref=v7.991""#.to_string(),
            "--send-only".to_string(),
            "/CN=test".to_string(),
        ]
    );
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_preserve_bare_drive_shaped_patterns() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &["/h/".to_string(), "--literal".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["/h/".to_string(), "--literal".to_string()]);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_translate_drive_shaped_uniformly() {
    // Option B (niubash#124(b)): native children translate drive-shaped
    // `/X/...` operands UNCONDITIONALLY — the pre-Option-B existence
    // gate turned one argv into `D:\a` + `/d/b` mixed dialect and left
    // a native child unable to address a not-yet-existing target (an
    // output file being created). Ambiguous operands (git pathspecs,
    // regexes) belong to POSIX-aware children, which now receive
    // verbatim argv (posix_aware_child); a native git.exe under the
    // MSYS model gets the converted spelling, exactly as Git Bash
    // hands native children converted paths (MSYS_NO_PATHCONV is the
    // documented user-side opt-out there; __RUBASH_ARGV_DIALECT=legacy
    // is ours).
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &["/h/not-a-real-pathspec".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["H:\\not-a-real-pathspec".to_string()]);

    // The legacy escape hatch restores the existence-gated behavior
    // (nonexistent drive-shaped operand stays verbatim).
    let mut legacy_env = HashMap::new();
    legacy_env.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let (command, _) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &["/h/not-a-real-pathspec".to_string()],
        &legacy_env,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(args, vec!["/h/not-a-real-pathspec".to_string()]);
}

#[cfg(windows)]
#[test]
fn issue779_drive_root_forms_stay_verbatim_for_native_children() {
    // niubash#779 (owner ruling 2026-11-01; R0 for the root forms plus
    // the R2 cleanup): root forms (`/X`, `/X/`) reach a native child
    // verbatim on EVERY drive. A root-form token is indistinguishable
    // from a switch in the receiving program's grammar (`/c` is both
    // the C-drive root spelling and cmd.exe's run-and-exit flag), and
    // the #779 experiment round killed every discriminating rule —
    // unconditional translation and the existence gate score
    // identically on the killing rows (`cmd /c`, `xcopy /D`,
    // `robocopy /E`). Drive c's root forms used to be the exception:
    // they fell through the funnel's root-form guard and translated
    // to `C:\`, which also corrupted data-shaped operands (below).
    // With-components forms keep translating (Option B); the
    // spellings that reach a drive root are `/X/.`, `/mnt/X/`, `X:/`.
    let env_vars = HashMap::new();
    let native = PathBuf::from("git.exe");
    for root_form in ["/c", "/c/", "/d", "/d/", "/C/"] {
        assert_eq!(
            child_argv(&native, &[root_form], &env_vars),
            vec![root_form.to_string()],
            "root form {root_form:?} must reach a native child verbatim"
        );
    }
    // Overreach guard: with-components drive forms still translate.
    assert_eq!(
        child_argv(&native, &["/c/Users"], &env_vars),
        vec![r"C:\Users".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/d/x"], &env_vars),
        vec![r"D:\x".to_string()]
    );
    // The data case the old drive-c exception corrupted: `tr` is not
    // one of the grammar-masked tools (grep/sed/awk/find/basename/
    // dirname), so a native tr's SET1 flows through the funnel — and
    // `/c/` as SET1 is data, not a path. It used to arrive as `C:\`.
    let tr = PathBuf::from("tr.exe");
    assert_eq!(
        child_argv(&tr, &["/c/", "X"], &env_vars),
        vec!["/c/".to_string(), "X".to_string()]
    );
}

#[cfg(windows)]
#[test]
fn windows_native_argv_never_mixed_dialect() {
    // Option B class invariant (niubash#124(b)): one invocation, one
    // dialect. A native child receiving a drive-shaped POSIX operand
    // pair (one existing, one missing) must see BOTH in Windows form —
    // never `D:\existing` + `/d/missing` mixed. This is the exact
    // reproducer class from the reopened report (mktemp -p / mv / cp
    // operands), pinned at the funnel boundary.
    let env_vars = HashMap::new();
    let base = std::env::temp_dir().join("rubash-optb-mixed");
    std::fs::create_dir_all(base.join("m")).unwrap();
    let drive = base.to_string_lossy().to_string();
    let drive = drive.trim_end_matches('\\').to_string();
    let drive_letter = drive.chars().next().unwrap().to_ascii_lowercase();
    let posix_existing = format!("/{}{}/m", drive_letter, &drive[2..]).replace('\\', "/");
    let posix_missing = format!("/{}{}/missing/x", drive_letter, &drive[2..]).replace('\\', "/");

    let (command, _) = external_command_for_program(
        &PathBuf::from("git.exe"),
        &[posix_existing.clone(), posix_missing.clone()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(args.len(), 2, "both operands reach the child: {args:?}");
    for arg in &args {
        let bytes = arg.as_bytes();
        assert!(
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/'),
            "native child argv must be uniform Windows form, got {arg:?}"
        );
    }

    // POSIX-aware children now take the SAME uniform Windows form
    // (rubash#592: the per-child verbatim premise died with the
    // toolchain evidence — sed/du had no operand resolution, niugit
    // existence-gates it). One invocation, one dialect, every class:
    // both operands arrive as `D:\...` whether they exist or not.
    let (command, _) = external_command_for_program(
        &PathBuf::from(r"C:\t\winuxcmd\usr\bin\winuxcmd.exe"),
        &[posix_existing.clone(), posix_missing.clone()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(args.len(), 2, "both operands reach the child: {args:?}");
    for arg in &args {
        let bytes = arg.as_bytes();
        assert!(
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/'),
            "POSIX-aware child argv must be uniform Windows form, got {arg:?}"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_repair_host_rewritten_drive_backslashes() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("where.exe"),
        &["C://Windows//System32".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["C:\\Windows\\System32".to_string()]);
}

#[cfg(windows)]
#[test]
fn windows_external_arguments_preserve_leading_backslash_data() {
    let root = std::env::temp_dir().join("rubash-preserve-backslash-argument");
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    let (command, used_shell) = external_command_for_program(
        &PathBuf::from("tr.exe"),
        &[" ".to_string(), r"\n".to_string()],
        &env_vars,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec![" ".to_string(), r"\n".to_string()]);
}

#[cfg(windows)]
#[test]
fn windows_dispatcher_receives_original_command_name_before_arguments() {
    let env_vars = HashMap::new();
    let (command, used_shell) = external_command_for_named_program(
        Path::new(r"C:\tools\winuxcmd.exe"),
        Some("head"),
        &["-3000".to_string(), "input.txt".to_string()],
        &env_vars,
        false,
    );
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    assert!(!used_shell);
    assert_eq!(args, vec!["head", "-3000", "input.txt"]);
}

#[cfg(windows)]
#[test]
fn windows_dispatcher_does_not_re_dispatch_itself() {
    let env_vars = HashMap::new();
    for command_name in ["winuxcmd", "winuxcmd.exe", r"C:\tools\winuxcmd.exe"] {
        let (command, used_shell) = external_command_for_named_program(
            Path::new(r"C:\tools\winuxcmd.exe"),
            Some(command_name),
            &["--version".to_string()],
            &env_vars,
            false,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();

        assert!(!used_shell);
        assert_eq!(args, vec!["--version"], "command name: {command_name}");
    }
}

#[cfg(windows)]
#[test]
fn windows_unc_path_with_single_leading_backslash_is_restored() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // After shell backslash escaping, `\\DFDB-A1` becomes `\DFDB-A1`.
    // shell_path_to_windows should restore it to `\\DFDB-A1` (UNC).
    assert_eq!(
        shell_path_to_windows(r"\DFDB-A1", &env_vars),
        PathBuf::from(r"\\DFDB-A1")
    );
}

#[cfg(windows)]
#[test]
fn windows_unc_path_with_share_is_restored() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // `\DFDB-A1\share` after shell escaping should become UNC.
    assert_eq!(
        shell_path_to_windows(r"\DFDB-A1\share", &env_vars),
        PathBuf::from(r"\\DFDB-A1\share")
    );
}

#[cfg(windows)]
#[test]
fn windows_root_relative_drive_path_not_treated_as_unc() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // A path like `\C:\Users` with a drive letter after the first
    // backslash should NOT be treated as UNC.
    assert_eq!(
        shell_path_to_windows(r"\C:\Users", &env_vars),
        PathBuf::from(r"C:\Users")
    );
}

#[cfg(windows)]
#[test]
fn windows_bare_leading_backslash_becomes_unc_root() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // A bare single backslash should become UNC root.
    assert_eq!(shell_path_to_windows(r"\", &env_vars), PathBuf::from(r"\\"));
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_map_to_windows_drives() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // /mnt/c -> C:\
    assert_eq!(
        shell_path_to_windows("/mnt/c", &env_vars),
        PathBuf::from(r"C:\")
    );
    // /mnt/c/some/path -> C:\some\path
    assert_eq!(
        shell_path_to_windows("/mnt/c/some/path", &env_vars),
        PathBuf::from(r"C:\some\path")
    );
    // /mnt/d -> D:\
    assert_eq!(
        shell_path_to_windows("/mnt/d", &env_vars),
        PathBuf::from(r"D:\")
    );
    // /mnt/e/Users -> E:\Users
    assert_eq!(
        shell_path_to_windows("/mnt/e/Users", &env_vars),
        PathBuf::from(r"E:\Users")
    );
    // /mnt/z -> Z:\
    assert_eq!(
        shell_path_to_windows("/mnt/z", &env_vars),
        PathBuf::from(r"Z:\")
    );
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_are_case_insensitive() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // /mnt/C -> C:\ (uppercase drive letter)
    assert_eq!(
        shell_path_to_windows("/mnt/C", &env_vars),
        PathBuf::from(r"C:\")
    );
    // /mnt/D/path -> D:\path
    assert_eq!(
        shell_path_to_windows("/mnt/D/path", &env_vars),
        PathBuf::from(r"D:\path")
    );
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_need_translation() {
    let env_vars = HashMap::new();

    // All /mnt/X paths should need translation
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/c", &env_vars
        )
    );
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/d/some/path",
            &env_vars
        )
    );
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/z", &env_vars
        )
    );

    // Invalid /mnt paths should not need translation
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt", &env_vars
        )
    );
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/", &env_vars
        )
    );
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/123", &env_vars
        )
    );
    // /mnt/cfoo should NOT match (letter not followed by / or end-of-string)
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            "/mnt/cfoo",
            &env_vars
        )
    );
}

#[cfg(windows)]
#[test]
fn windows_bare_root_slash_argument_never_translates() {
    // unixwin/niubash#153: a single "/" is an operand character (expr's
    // division operator, tr's SET1), not a path operand. GNU passes
    // argv verbatim (execute_cmd.c:6126 shell_execve); translating "/"
    // to the configured shell root corrupted `expr 10 / 3` (rc=2 with
    // the root path as the "unexpected argument") and `tr / X` (SET1
    // silently replaced by the root path string). Must hold both with
    // and without a configured root.
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation("/", &env_vars)
    );
    let empty = HashMap::new();
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation("/", &empty)
    );
    // Root-mapped logical dirs keep their (existence-checked)
    // translation so the gnu-compat fixture root still works.
    let root = std::env::temp_dir().join("rubash-logical-root-paths");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let mut rooted = HashMap::new();
    rooted.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().into_owned(),
    );
    assert!(
        super::windows_argv::windows_external_absolute_argument_needs_translation("/bin", &rooted)
    );
}

#[cfg(windows)]
#[test]
fn windows_path_parameter_arguments_never_empty_or_quoted() {
    // unixwin/niubash#124 (reopened): the reported symptom was `mktemp -p
    // "$d"` failing with template `""/x.XXXXXX`, which is exactly what a
    // child sees when the -p value arrives as two literal `"` characters
    // (byte-verified against GNU coreutils mktemp 8.32: `mktemp -p '""'
    // x.XXXXXX` prints that very message). GNU hands argv verbatim to
    // execve (execute_cmd.c:6126 shell_execve); the Windows adaptation
    // may translate a path-shaped operand to drive form, but it must
    // never empty it or let quoting leak into the value. Pin the whole
    // path-parameter family (mktemp -p/--tmpdir=, tar -C/-o, cp/mv
    // operands) across existing/missing targets, Windows-form input,
    // relative operands, and comsub-captured round-trips: every output
    // keeps the full value with no `"` byte.
    let env = {
        let mut env_vars = HashMap::new();
        env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            std::env::temp_dir().to_string_lossy().to_string(),
        );
        env_vars
    };
    let base = std::env::temp_dir().join("rubash-p124-path-params");
    std::fs::create_dir_all(base.join("m")).unwrap();
    let drive = base.to_string_lossy().to_string();
    let drive = drive.trim_end_matches('\\').to_string();
    let drive_letter = drive.chars().next().unwrap().to_ascii_lowercase();
    let posix = format!("/{}{}", drive_letter, &drive[2..]).replace('\\', "/");
    let posix_existing = format!("{}/m", posix);
    let posix_missing = format!("{}/missing", posix);
    let win_existing = format!("{}/m", drive);
    let win_missing = format!("{}/missing", drive);

    let attached_tmpdir = format!("--tmpdir={posix_existing}");
    let attached_p = format!("-p{posix_existing}");
    let shapes = [
        // (label, argument)
        ("-p existing POSIX", posix_existing.as_str()),
        ("-p existing Windows", win_existing.as_str()),
        ("-p missing POSIX", posix_missing.as_str()),
        ("-p missing Windows", win_missing.as_str()),
        ("--tmpdir= attached", attached_tmpdir.as_str()),
        ("-p attached", attached_p.as_str()),
        ("relative operand", "m"),
        ("comsub-captured Windows form", win_existing.as_str()),
    ];
    for (label, arg) in shapes {
        let translated = external_argument_path(arg, &env);
        assert!(!translated.is_empty(), "{label}: emptied {arg:?}");
        assert!(
            !translated.contains('"'),
            "{label}: literal quote leaked into {translated:?}"
        );
        // The value must survive whole: it either stays verbatim or maps
        // onto the same drive with the same tail components.
        if translated != arg {
            let normalized = translated.replace('\\', "/");
            assert!(
                normalized.starts_with(&win_existing.replace('\\', "/"))
                    || normalized.starts_with(&win_missing.replace('\\', "/")),
                "{label}: value changed meaning: {arg:?} -> {translated:?}"
            );
        }
    }
    // Empty-string operand (host-boundary quote collapse can reduce
    // `d="..."` to empty): stays empty, never gains `""` payload bytes.
    assert_eq!(external_argument_path("", &env), "");
}

// ---- rubash#1506: /dev/null for native children ------------------------

#[test]
fn native_null_device_argument_value_positions() {
    // The reporter's shapes: a standalone operand, and the value of
    // curl's separate `-o` (translated word-by-word at the funnel, so
    // the pair is `-o` verbatim + the token rewritten).
    assert_eq!(
        native_null_device_argument("/dev/null").as_deref(),
        Some("nul")
    );
    let pair: Vec<String> = ["-s", "-o", "/dev/null"]
        .into_iter()
        .map(|arg| native_null_device_argument(arg).unwrap_or_else(|| arg.to_string()))
        .collect();
    assert_eq!(pair, ["-s", "-o", "nul"]);
    // Short-option attached value, plain and bundled.
    assert_eq!(
        native_null_device_argument("-o/dev/null").as_deref(),
        Some("-onul")
    );
    assert_eq!(
        native_null_device_argument("-so/dev/null").as_deref(),
        Some("-sonul")
    );
    assert_eq!(
        native_null_device_argument("-o=/dev/null").as_deref(),
        Some("-o=nul")
    );
    // Assignment-shaped and long-option attached values.
    assert_eq!(
        native_null_device_argument("FOO=/dev/null").as_deref(),
        Some("FOO=nul")
    );
    assert_eq!(
        native_null_device_argument("--output=/dev/null").as_deref(),
        Some("--output=nul")
    );
}

#[test]
fn native_null_device_argument_rejects_lookalikes() {
    for arg in [
        // Case variants: the existing device table matches /dev/null
        // exactly (only the native name NUL folds case).
        "/DEV/NULL",
        "/Dev/Null",
        "/dev/NULL",
        // Trailing slash / doubled separators are not the token.
        "/dev/null/",
        "/dev/null//",
        "/dev//null",
        // Paths that merely contain the component, and relatives.
        "/foo/dev/null",
        "/dev/null/x",
        "/dev/nullfoo",
        "/dev/null.bak",
        "dev/null",
        "./dev/null",
        // Quoted literals: the quote bytes are data, not a path word
        // (quote removal happens in the lexer, before this funnel).
        "\"/dev/null\"",
        "'/dev/null'",
        "\"FOO=/dev/null\"",
        // The token embedded in script/sentence data.
        "open('/dev/null')",
        "send it to /dev/null please",
        "a=/dev/null b",
        // Assignment-shaped data whose prefix is not a name/switch:
        // empty, path-shaped, or whitespace-bearing.
        "=/dev/null",
        "/tmp/x=/dev/null",
        "my file=/dev/null",
        // The fd-bound siblings keep the rubash#120 verbatim rule:
        // they name the child's descriptors, not a sink.
        "/dev/stdin",
        "/dev/stdout",
        "/dev/stderr",
        "/dev/fd/0",
        "/dev/fd/1",
        "/dev/tty",
        "/dev",
        // Already-native spellings and non-operands pass through.
        "nul",
        "NUL",
        "",
        "-",
        "--",
        "-o",
        "/",
    ] {
        assert_eq!(
            native_null_device_argument(arg),
            None,
            "{arg:?} must not be rewritten"
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_external_argument_path_translates_null_device() {
    // The funnel itself: on Windows a native child receives `nul`,
    // while the #120 fd-bound devices and lookalike paths stay
    // verbatim. (Off Windows the funnel is the identity, so the
    // cross-platform tests above pin the pure function instead.)
    let env = HashMap::new();
    assert_eq!(external_argument_path("/dev/null", &env), "nul");
    assert_eq!(external_argument_path("-o/dev/null", &env), "-onul");
    assert_eq!(external_argument_path("FOO=/dev/null", &env), "FOO=nul");
    assert_eq!(
        external_argument_path("--output=/dev/null", &env),
        "--output=nul"
    );
    assert_eq!(external_argument_path("/dev/stdout", &env), "/dev/stdout");
    assert_eq!(external_argument_path("/dev/fd/1", &env), "/dev/fd/1");
    assert_eq!(
        external_argument_path("/foo/dev/null", &env),
        "/foo/dev/null"
    );
    assert_eq!(external_argument_path("/dev/null/", &env), "/dev/null/");
}

// ---- Option B (niubash#124(b)): per-child argv dialect -------------------

#[test]
fn argv_dialect_legacy_escape_hatch() {
    let mut env = HashMap::new();
    assert!(!argv_dialect_legacy(&env), "unset must mean Option B");
    env.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    assert!(argv_dialect_legacy(&env));
    env.insert("__RUBASH_ARGV_DIALECT".to_string(), "LEGACY".to_string());
    assert!(argv_dialect_legacy(&env), "match is case-insensitive");
    env.insert("__RUBASH_ARGV_DIALECT".to_string(), "optionb".to_string());
    assert!(!argv_dialect_legacy(&env));
}

#[cfg(windows)]
#[test]
fn posix_aware_child_detection_routes() {
    // Route 1: the winuxcmd dispatcher itself (name match; no file needed).
    assert!(posix_aware_child(
        Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"),
        &HashMap::new()
    ));
    assert!(posix_aware_child(
        Path::new(r"C:\t\WINUXCMD.exe"),
        &HashMap::new()
    ));

    // Route 2: under the env-configured WinuxCmd root (WINUXCMD_HOME is
    // set by Executor::set_winuxcmd_path). Only hardlinks of winuxcmd.exe
    // count as applets; a separate third-party file in the same tree is
    // native (D6: rg/bat/fd have no shell-tree layer).
    let home_root = std::env::temp_dir().join("rubash-optb-wcmd-home");
    let _ = fs::remove_dir_all(&home_root);
    let home_bin = home_root.join("usr").join("bin");
    fs::create_dir_all(&home_bin).unwrap();
    fs::write(home_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(home_bin.join("winuxcmd.exe"), home_bin.join("ls.exe")).unwrap();
    fs::write(home_bin.join("rg.exe"), b"third-party").unwrap();

    let mut env = HashMap::new();
    env.insert(
        "WINUXCMD_HOME".to_string(),
        home_root.to_string_lossy().into_owned(),
    );
    assert!(posix_aware_child(&home_bin.join("ls.exe"), &env));
    assert!(
        !posix_aware_child(&home_bin.join("rg.exe"), &env),
        "third-party tree member must not be POSIX-aware"
    );
    assert!(!posix_aware_child(
        &home_root.join("winuxcmd-other").join("x.exe"),
        &env
    ));
    assert!(!posix_aware_child(
        Path::new(r"D:\elsewhere\node.exe"),
        &env
    ));

    // Route 3: the per-tree winuxcmd.exe marker probe — a WinuxCmd
    // installation reached through PATH without any env configuration.
    let root = std::env::temp_dir().join("rubash-optb-wcmd-tree");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("printf.exe")).unwrap();
    fs::write(usr_bin.join("fd.exe"), b"third-party").unwrap();
    assert!(posix_aware_child(
        &usr_bin.join("printf.exe"),
        &HashMap::new()
    ));
    assert!(!posix_aware_child(&usr_bin.join("fd.exe"), &HashMap::new()));

    // Flat (legacy) installation layout: marker directly in the root.
    let flat = std::env::temp_dir().join("rubash-optb-wcmd-flat");
    let _ = fs::remove_dir_all(&flat);
    fs::create_dir_all(&flat).unwrap();
    fs::write(flat.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(flat.join("winuxcmd.exe"), flat.join("printf.exe")).unwrap();
    assert!(posix_aware_child(&flat.join("printf.exe"), &HashMap::new()));

    // A plain directory without the marker stays native.
    let plain = std::env::temp_dir().join("rubash-optb-plain-tree");
    let _ = fs::remove_dir_all(&plain);
    let plain_bin = plain.join("usr").join("bin");
    fs::create_dir_all(&plain_bin).unwrap();
    fs::write(plain_bin.join("node.exe"), b"MZ").unwrap();
    assert!(!posix_aware_child(
        &plain_bin.join("node.exe"),
        &HashMap::new()
    ));

    let _ = fs::remove_dir_all(&home_root);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&flat);
    let _ = fs::remove_dir_all(&plain);
}

#[cfg(windows)]
#[test]
fn issue2225_fifo_marker_aware_classification() {
    // The dispatcher itself bridges markers (name match; no file
    // needed) — its runtime owns open_fifo_read_handle.
    assert!(winuxcmd_fifo_marker_aware(
        Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe"),
        &HashMap::new()
    ));

    // Under the env-configured WinuxCmd root: only hardlinks of the
    // tree's winuxcmd.exe are the runtime binary. A separate file in
    // the same tree (third-party package, or a plain COPY of the
    // dispatcher) contains no bridging runtime and must classify as
    // not aware — tree membership alone is not awareness (D6).
    let home_root = std::env::temp_dir().join("rubash-2225-wcmd-home");
    let _ = fs::remove_dir_all(&home_root);
    let home_bin = home_root.join("usr").join("bin");
    fs::create_dir_all(&home_bin).unwrap();
    fs::write(home_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(home_bin.join("winuxcmd.exe"), home_bin.join("cat.exe")).unwrap();
    fs::write(home_bin.join("rg.exe"), b"third-party").unwrap();
    fs::copy(home_bin.join("winuxcmd.exe"), home_bin.join("head.exe")).unwrap();

    let mut env = HashMap::new();
    env.insert(
        "WINUXCMD_HOME".to_string(),
        home_root.to_string_lossy().into_owned(),
    );
    assert!(winuxcmd_fifo_marker_aware(&home_bin.join("cat.exe"), &env));
    assert!(
        !winuxcmd_fifo_marker_aware(&home_bin.join("rg.exe"), &env),
        "third-party tree member must not receive marker operands"
    );
    assert!(
        !winuxcmd_fifo_marker_aware(&home_bin.join("head.exe"), &env),
        "a plain copy of the dispatcher is not the runtime binary"
    );
    assert!(!winuxcmd_fifo_marker_aware(
        Path::new(r"C:\Windows\System32\findstr.exe"),
        &env
    ));
    assert!(!winuxcmd_fifo_marker_aware(
        Path::new(r"D:\elsewhere\node.exe"),
        &env
    ));

    // No env configuration: a hardlink applet in a tree carrying the
    // winuxcmd.exe marker still classifies aware via the per-tree
    // probe (a PATH-reached install).
    let root = std::env::temp_dir().join("rubash-2225-wcmd-tree");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("cat.exe")).unwrap();
    assert!(winuxcmd_fifo_marker_aware(
        &usr_bin.join("cat.exe"),
        &HashMap::new()
    ));

    let _ = fs::remove_dir_all(&home_root);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn third_party_tree_member_translates_shell_tree_operands() {
    // D6: rg/bat/fd live under the WinuxCmd tree as standalone binaries.
    // They must take the native funnel: `/tmp/f` and `/mnt/c/...` become
    // Windows spellings before CreateProcess, not verbatim POSIX words.
    let root = std::env::temp_dir().join("rubash-d6-third-party");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("ls.exe")).unwrap();
    fs::write(usr_bin.join("rg.exe"), b"third-party").unwrap();

    let env_vars = i164_rooted_env(&root);
    let rg = usr_bin.join("rg.exe");
    let ls = usr_bin.join("ls.exe");

    // Applet keeps the shell-tree spelling verbatim.
    assert_eq!(
        child_argv(&ls, &["/tmp"], &env_vars),
        vec!["/tmp".to_string()]
    );

    // Third-party gets a native path for the same operand.
    let rg_tmp = child_argv(&rg, &["/tmp"], &env_vars);
    assert_eq!(rg_tmp.len(), 1);
    assert!(
        !rg_tmp[0].starts_with('/'),
        "third-party /tmp must translate, got {}",
        rg_tmp[0]
    );

    let rg_mnt = child_argv(&rg, &["/mnt/c/Windows"], &env_vars);
    assert_eq!(rg_mnt, vec![r"C:\Windows".to_string()]);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn path_prefix_match_ignores_case_and_components() {
    assert!(path_starts_with_ignore_case(
        Path::new(r"C:\Tools\WinuxCmd\usr\bin\ls.exe"),
        Path::new(r"c:\tools\winuxcmd")
    ));
    assert!(path_starts_with_ignore_case(
        Path::new(r"C:/Tools/WinuxCmd/ls.exe"),
        Path::new(r"c:\tools\winuxcmd")
    ));
    assert!(!path_starts_with_ignore_case(
        Path::new(r"C:\Tools\WinuxCmd2\ls.exe"),
        Path::new(r"c:\tools\winuxcmd")
    ));
    assert!(!path_starts_with_ignore_case(
        Path::new(r"C:\tools"),
        Path::new(r"c:\tools\winuxcmd")
    ));
}

#[cfg(windows)]
#[test]
fn under_winuxcmd_tree_marker_probe() {
    // NOTE: the probe is memoized per process — use distinct trees so
    // this test cannot read another test's cache entry (and vice
    // versa). The program file must exist: the root derivation treats
    // an existing file's parent as the bin directory.
    let root = std::env::temp_dir().join("rubash-optb-marker-probe");
    let usr_bin = root.join("usr").join("bin");
    std::fs::create_dir_all(&usr_bin).unwrap();
    std::fs::write(usr_bin.join("cat.exe"), b"MZ").unwrap();
    // No marker yet: native.
    assert!(!under_winuxcmd_tree(&usr_bin.join("cat.exe")));
    let marked = std::env::temp_dir().join("rubash-optb-marker-probe-marked");
    let marked_bin = marked.join("usr").join("bin");
    std::fs::create_dir_all(&marked_bin).unwrap();
    std::fs::write(marked_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    std::fs::write(marked_bin.join("cat.exe"), b"MZ").unwrap();
    assert!(under_winuxcmd_tree(&marked_bin.join("cat.exe")));
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_paths_do_not_false_positive() {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        std::env::temp_dir().to_string_lossy().to_string(),
    );

    // /mnt/cfoo should NOT map to C:\foo — it should fall through to shell root
    let result = shell_path_to_windows("/mnt/cfoo", &env_vars);
    let root_str = std::env::temp_dir().to_string_lossy().to_string();
    assert!(result.starts_with(&root_str));
    assert!(result.ends_with("mnt\\cfoo"));

    // /mnt/c without trailing slash maps correctly
    assert_eq!(
        shell_path_to_windows("/mnt/c", &env_vars),
        PathBuf::from(r"C:\")
    );
    // /mnt/c/ with trailing slash also maps correctly
    assert_eq!(
        shell_path_to_windows("/mnt/c/", &env_vars),
        PathBuf::from(r"C:\")
    );
}

// ---- unixwin/niubash#164: virtual system roots for every child class ----

/// Fixture install tree: <root>/usr/bin/{winuxcmd.exe marker,ls.exe},
/// <root>/etc/i164.conf. __RUBASH_SHELL_ROOT points at <root> so the
/// root map
/// (/usr -> <root>\usr etc.) is active, mirroring the niu host.
#[cfg(windows)]
fn i164_fixture_root() -> PathBuf {
    let root = std::env::temp_dir().join("rubash-i164-root");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(&usr_bin).unwrap();
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("ls.exe")).unwrap();
    fs::write(root.join("etc").join("i164.conf"), b"i164\n").unwrap();
    root
}

#[cfg(windows)]
fn i164_rooted_env(root: &Path) -> HashMap<String, String> {
    let mut env_vars = HashMap::new();
    env_vars.insert(
        "__RUBASH_SHELL_ROOT".to_string(),
        root.to_string_lossy().into_owned(),
    );
    env_vars
}

#[cfg(windows)]
fn child_argv(program: &Path, args: &[&str], env_vars: &HashMap<String, String>) -> Vec<String> {
    let (command, _) = external_command_for_program(
        program,
        &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
        env_vars,
    );
    command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
}

#[cfg(windows)]
#[test]
fn shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others() {
    // niubash#346 ("coreutils own the shell tree") x niubash#164 matrix:
    // the bundled coreutils — the winuxcmd dispatcher and every applet
    // under its tree (`posix_aware`) — resolve {/usr, /usr/bin, /etc/...,
    // /tmp, /home, /mnt/X} through their own shell-tree layer
    // (WinuxCmd native_path.cppm shell_tree_to_native_w), so those
    // spellings reach them VERBATIM and render the POSIX face.
    //
    // Every other child class (native exes, cmd, MSYS/Cygwin tools) still
    // resolves the same roots through the engine map (shell_path_to_windows
    // — the map `cd` uses), so `ls /usr/bin | wc -l` lists the bundled tree
    // instead of failing with rc=2 on the verbatim POSIX spelling. MSYS
    // model evidence: Git Bash hands native children `D:/Git/usr/bin` for
    // /usr/bin and the %TEMP% spelling for /tmp.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mut env_with_home = env_vars.clone();
    env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());

    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
    let applet = root.join("usr").join("bin").join("ls.exe");
    let native = PathBuf::from("git.exe");
    let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");

    let usr_bin = root.join("usr").join("bin").to_string_lossy().into_owned();
    let usr = root.join("usr").to_string_lossy().into_owned();
    let etc_conf = root
        .join("etc")
        .join("i164.conf")
        .to_string_lossy()
        .into_owned();

    // Coreutils class: the shell-tree spelling stays verbatim, in the
    // dispatcher route and for an under-tree applet exe alike.
    for operand in [
        "/usr",
        "/usr/bin",
        "/etc/i164.conf",
        "/tmp",
        "/tmp/x",
        "/home",
        "/home/u/x",
        "/mnt/c",
        "/mnt/c/Users",
    ] {
        // Applet class 1: the winuxcmd dispatcher route (prepends the
        // dispatch name, then the verbatim operand).
        let (command, _) = external_command_for_named_program(
            &dispatcher,
            Some("ls"),
            &[operand.to_string()],
            &env_vars,
            false,
        );
        let argv = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(argv, vec!["ls".to_string(), operand.to_string()]);

        // Applet class 2: an applet executable under the WinuxCmd tree.
        assert_eq!(
            child_argv(&applet, &[operand], &env_vars),
            vec![operand.to_string()],
            "coreutils operand {operand:?} must stay verbatim"
        );
    }

    // Non-shell classes: the engine map still owns the same roots.
    for (operand, expected) in [
        ("/usr", usr.as_str()),
        ("/usr/bin", usr_bin.as_str()),
        ("/etc/i164.conf", etc_conf.as_str()),
    ] {
        assert_eq!(child_argv(&native, &[operand], &env_vars), vec![expected]);
        assert_eq!(
            child_argv(&cmd, &["/C", "echo", operand], &env_vars),
            vec!["/C".to_string(), "echo".to_string(), expected.to_string()]
        );
    }

    // /tmp maps to the per-user temp base (niubash#94), not the install
    // tree — exactly the target MSYS uses for native children.
    assert_eq!(
        child_argv(&native, &["/tmp"], &env_vars),
        vec![std::env::temp_dir().to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&native, &["/tmp/x"], &env_vars),
        vec![std::env::temp_dir()
            .join("x")
            .to_string_lossy()
            .into_owned()]
    );

    // /home maps to the real home's parent (HOME/USERPROFILE map).
    assert_eq!(
        child_argv(&native, &["/home"], &env_with_home),
        vec![r"C:\Users".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/home/u/x"], &env_with_home),
        vec![r"C:\Users\u\x".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

// ---- pathmatrix section 7 item 1: namespace bridges cross verbatim ----

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_wsl_argv_crosses_verbatim() {
    // Final ruling 2026-10-27 item (a): wsl is a namespace bridge —
    // its argv is interpreted inside the WSL guest's filesystem
    // namespace, so every word crosses the spawn boundary
    // byte-for-byte. The pre-exclusion funnel rewrote the /home word
    // through the home map (section 3 bridge_wsl cell: /home/user/...
    // became C:/users\user\...). The token set gives every funnel rule
    // a representative — home map, /tmp map, a root-mapped virtual
    // root, a drive form, the /dev/null rewrite — so the pin guards
    // the whole exclusion, not just the one rule the matrix caught.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let wsl = PathBuf::from(r"C:\Windows\System32\wsl.exe");

    let args = [
        "-d",
        "Ubuntu",
        "cat",
        "/home/user/PM_PAYLOAD_HOME_MARKER.txt",
        "/tmp/x",
        "/usr/bin",
        "/c/Windows/win.ini",
        "/dev/null",
    ];
    assert_eq!(
        child_argv(&wsl, &args, &env_vars),
        args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_ssh_argv_crosses_verbatim() {
    // The remote command words name files on the SSH server, not on
    // this machine: the pre-exclusion funnel prefixed /var/log/x with
    // the enclave root (section 3 bridge_ssh cell:
    // C:\niu-payload\var\log\x). Host word and command word are not
    // path-shaped and stay untouched either way; the three path-shaped
    // words are the discriminating ones.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let ssh = PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe");

    let args = [
        "deploy@build-box",
        "cat",
        "/var/log/x",
        "/tmp/x",
        "/c/Windows/win.ini",
    ];
    assert_eq!(
        child_argv(&ssh, &args, &env_vars),
        args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_openssh_family_members_cross_verbatim() {
    // Class membership is the platform property, not the two headline
    // names: scp/sftp operands are remote-namespace paths by the same
    // property and cross verbatim too.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    for program in [
        PathBuf::from(r"C:\Windows\System32\OpenSSH\scp.exe"),
        PathBuf::from(r"C:\Windows\System32\OpenSSH\sftp.exe"),
    ] {
        for operand in ["/tmp/x", "/home/u/x", "/usr/bin"] {
            assert_eq!(
                child_argv(&program, &[operand], &env_vars),
                vec![operand.to_string()],
                "bridge operand {operand:?} must stay verbatim for {program:?}"
            );
        }
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_mosh_argv_crosses_verbatim() {
    // rubash#4747 (ruling 2026-12-18): mosh joins the bridge class by
    // the same platform property as ssh — its trailing command words
    // are interpreted on the remote host, so whitelist-root shapes in
    // them name files in the REMOTE namespace (`mosh host cat
    // /etc/hosts` must not land on the local tree's etc\hosts). The
    // token set mirrors the ssh pin's discriminating shapes: the
    // /etc quartet face, the /tmp map, a root-mapped virtual root and
    // the /mnt drive form all cross byte-for-byte.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mosh = PathBuf::from(r"C:\Program Files\Mosh\mosh.exe");

    let args = [
        "deploy@build-box",
        "cat",
        "/etc/hosts",
        "/tmp/x",
        "/var/log/syslog",
        "/mnt/c/Windows/win.ini",
    ];
    assert_eq!(
        child_argv(&mosh, &args, &env_vars),
        args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_exclusion_docker_still_translates() {
    // rubash#4747 boundary pin: docker is NOT a namespace bridge and
    // stays out of the class — its argv mixes namespaces in a single
    // command line (the -v host side and the image operand are local,
    // only some words belong to the container), so no uniform
    // namespace owns the whole argv the way it does for wsl/ssh/mosh.
    // The same whitelist-root shapes therefore take the native funnel
    // exactly as for any other native child (expectations mirror the
    // class-scoped sibling pin). This guards the class boundary
    // against widening by individual-tool requests.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mut env_with_home = env_vars.clone();
    env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());
    let docker = PathBuf::from(r"C:\Program Files\Docker\docker.exe");

    assert_eq!(
        child_argv(&docker, &["/tmp/x"], &env_vars),
        vec![std::env::temp_dir()
            .join("x")
            .to_string_lossy()
            .into_owned()]
    );
    assert_eq!(
        child_argv(&docker, &["/home/u/x"], &env_with_home),
        vec![r"C:\Users\u\x".to_string()]
    );
    assert_eq!(
        child_argv(&docker, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&docker, &["/c/Windows"], &env_vars),
        vec![r"C:\Windows".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_exclusion_is_class_scoped_native_still_translates() {
    // The exclusion is scoped to the bridge class: a native child
    // takes the same shapes through the funnel exactly as before
    // (expectations mirror the #164/#592 sibling pins).
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let mut env_with_home = env_vars.clone();
    env_with_home.insert("HOME".to_string(), r"C:\Users\i164home".to_string());
    let native = PathBuf::from("git.exe");

    assert_eq!(
        child_argv(&native, &["/tmp/x"], &env_vars),
        vec![std::env::temp_dir()
            .join("x")
            .to_string_lossy()
            .into_owned()]
    );
    assert_eq!(
        child_argv(&native, &["/home/u/x"], &env_with_home),
        vec![r"C:\Users\u\x".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&native, &["/c/Windows"], &env_vars),
        vec![r"C:\Windows".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn pathmatrix_bridge_legacy_dialect_restores_funnel() {
    // __RUBASH_ARGV_DIALECT=legacy is the internal field rollback for
    // the whole Option B dialect; the bridge class rides the same
    // hatch, so the rollback restores the pre-exclusion funnel for
    // bridge children too (an existing root target translates through
    // the native funnel, a missing one stays verbatim — the legacy
    // existence gate of the sibling pins).
    let root = i164_fixture_root();
    let mut env_vars = i164_rooted_env(&root);
    env_vars.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let wsl = PathBuf::from(r"C:\Windows\System32\wsl.exe");

    assert_eq!(
        child_argv(&wsl, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );
    assert_eq!(
        child_argv(&wsl, &["/usr/definitely/missing"], &env_vars),
        vec!["/usr/definitely/missing".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_arguments_keep_option_b_shapes_verbatim() {
    // niubash#164 does NOT widen translation past the root class: the
    // regression guards for the sibling shapes must hold for the applet
    // child. "/" is an operand character (niubash#153); /dev/* belongs
    // to the child's descriptor map (rubash#120); /cygdrive/d/x folds
    // in the applet's own native layer (normalize_api_operand_w, the
    // one drive form the #568 four-way probe confirmed resolves
    // in-child); switches, relative words and leading-backslash data
    // never enter the root class. /c/Windows is NOT in this list
    // anymore: drive forms translate for the applet too since
    // rubash#592 — the toolchain's self-resolution is partial (sed/du
    // had none, WinuxCmd#1178; niugit existence-gates it), so the
    // engine funnel owns the form.
    //
    // /mnt/c and the virtual roots (/usr, /etc, /tmp, /home) joined the
    // verbatim class with niubash#346: the bundled coreutils resolve the
    // whole shell tree in-child (WinuxCmd native_path.cppm
    // shell_tree_to_native_w, which owns a /mnt arm), so they are no
    // longer translated engine-side for the applet. The coreutils pins
    // live in
    // shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others
    // and windows_mnt_drive_argument_translates_for_non_coreutils_children.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    let verbatim = [
        "/cygdrive/d/x",
        "/",
        "/dev/null",
        "/dev/stdout",
        "/nologo",
        "/CN=test",
        "relative/file",
        r"\n",
        "--flag=/usr/bin",
    ];
    for operand in verbatim {
        assert_eq!(
            child_argv(&dispatcher, &[operand], &env_vars),
            vec![operand.to_string()],
            "operand {operand:?} must stay verbatim for the applet"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn drive_form_arguments_translate_for_the_posix_aware_child() {
    // rubash#592: the Option-B verbatim premise ("the child's own layer
    // resolves /d/x") is false for the shipped toolchain — sed/du had
    // no operand resolution at all (WinuxCmd#1178) and niugit
    // existence-gates it (`git -C /d/existing` worked while
    // `worktree add /d/new` landed at D:\d\new). The engine funnel now
    // hands the applet the same Windows spelling a native child gets:
    // unconditional in execution context, argument position and target
    // existence.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
    let applet = root.join("usr").join("bin").join("ls.exe");

    for program in [&dispatcher, &applet] {
        // Positional operand, existing or to-be-created: same form.
        assert_eq!(
            child_argv(program, &["/d/repo/x"], &env_vars),
            vec![r"D:\repo\x".to_string()],
        );
        assert_eq!(
            child_argv(program, &["/d/repo/wt-new"], &env_vars),
            vec![r"D:\repo\wt-new".to_string()],
            "a to-be-created target must translate like an existing one"
        );
        // /c/... keeps its always-translated display-path spelling.
        assert_eq!(
            child_argv(program, &["/c/Windows"], &env_vars),
            vec![r"C:\Windows".to_string()],
        );
        // A flag-consumed value (-C-style position) is a positional
        // word to the funnel and translates by shape.
        assert_eq!(
            child_argv(program, &["-C", "/d/repo"], &env_vars),
            vec!["-C".to_string(), r"D:\repo".to_string()],
        );
        // Bare drive roots stay verbatim (the native funnel's rule).
        assert_eq!(
            child_argv(program, &["/d"], &env_vars),
            vec!["/d".to_string()]
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn data_primary_operands_stay_verbatim_for_the_applet() {
    // rubash#592 rule table: the shape cannot tell a path from pattern
    // data (niubash#62), so the four tools whose grammar puts DATA in a
    // slash-shaped operand keep those words verbatim while their real
    // path operands translate.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let applet = root.join("usr").join("bin").join("ls.exe");

    let named = |command: &str, args: &[&str]| {
        let (command, _) = external_command_for_named_program(
            &applet,
            Some(command),
            &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
            &env_vars,
            false,
        );
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };

    // grep: the first positional is the PATTERN; with -e it moves into
    // the option value (masked there) and the positional is a file.
    assert_eq!(
        named("grep", &["-F", "/d/pat", "/d/file"]),
        vec![
            "-F".to_string(),
            "/d/pat".to_string(),
            r"D:\file".to_string()
        ],
        "grep pattern stays verbatim, file operand translates"
    );
    assert_eq!(
        named("grep", &["-e", "/d/pat", "/d/file"]),
        vec![
            "-e".to_string(),
            "/d/pat".to_string(),
            r"D:\file".to_string()
        ],
    );
    // sed: the first positional is the SCRIPT (`/n/d` is an address, not
    // a path); with -f the script comes via the option value (masked)
    // and the positional is a file.
    assert_eq!(
        named("sed", &["/n/d", "/d/file"]),
        vec!["/n/d".to_string(), r"D:\file".to_string()],
        "sed script text stays verbatim, file operand translates"
    );
    assert_eq!(
        named("sed", &["-f", "/d/script.sed", "/d/file"]),
        vec![
            "-f".to_string(),
            r"D:\script.sed".to_string(),
            r"D:\file".to_string()
        ],
    );
    // awk: first positional is the program; -f flips it to a file.
    assert_eq!(
        named("awk", &["{print}", "/d/file"]),
        vec!["{print}".to_string(), r"D:\file".to_string()],
    );
    assert_eq!(
        named("awk", &["-f", "/d/prog.awk", "/d/file"]),
        vec![
            "-f".to_string(),
            r"D:\prog.awk".to_string(),
            r"D:\file".to_string()
        ],
    );
    // find: start paths translate (WinuxCmd#1170's engine-side half),
    // pattern-primary values stay verbatim.
    assert_eq!(
        named("find", &["/d/repo", "-name", "/d/pat"]),
        vec![
            r"D:\repo".to_string(),
            "-name".to_string(),
            "/d/pat".to_string()
        ],
    );
    // basename/dirname are filesystem-blind string transforms (GNU
    // dirname.c/basename.c never stat their operand): their operands —
    // name and SUFFIX alike — are display text and stay verbatim so
    // `dirname /a/b/c.txt` keeps printing `/a/b` (issue71).
    assert_eq!(
        named("dirname", &["/a/b/c.txt"]),
        vec!["/a/b/c.txt".to_string()],
        "dirname operand is display text, not an FS operand"
    );
    assert_eq!(
        named("basename", &["/a/b/c.txt", ".txt"]),
        vec!["/a/b/c.txt".to_string(), ".txt".to_string()],
    );
    // Without a command name (external_command_for_program route) the
    // grammar keys on the program's own file stem (rubash#2063); `ls`
    // is not a grammar tool, so nothing is masked, shapes translate.
    assert_eq!(
        child_argv(&applet, &["/d/repo/x"], &env_vars),
        vec![r"D:\repo\x".to_string()],
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn data_primary_positions_hold_for_native_children() {
    // rubash#2063 (dsh-bash-native patch 0001, SpookyWaste): a
    // third-party suite is never `posix_aware`, so its operands
    // still take the native funnel; the pattern/script/program
    // positions are grammar properties of the tool and must stay
    // verbatim for this child class too.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    // The production spawn routes hand the typed command word to
    // the funnel and the table keys on it; this name-less helper
    // hands in no word, so the executable's own file stem
    // identifies the grammar instead.
    let argv_for = |program: &Path, args: &[&str]| {
        let owned = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let (command, _) = external_command_for_program(program, &owned, &env_vars);
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };

    let grep = PathBuf::from(r"C:\tools\grep.exe");
    let argv = argv_for(&grep, &["-F", "/tmp/pat", "/tmp/file.txt"]);
    assert_eq!(argv[0], "-F");
    assert_eq!(argv[1], "/tmp/pat", "the grep pattern stays verbatim");
    assert_ne!(
        argv[2], "/tmp/file.txt",
        "the file operand still translates"
    );

    let sed = PathBuf::from(r"C:\tools\sed.exe");
    let argv = argv_for(&sed, &["-n", "/tmp/x/p", "/tmp/file.txt"]);
    assert_eq!(argv[1], "/tmp/x/p", "the sed script stays verbatim");

    let awk = PathBuf::from(r"C:\tools\awk.exe");
    let argv = argv_for(&awk, &["/tmp/x/{print}", "/tmp/file.txt"]);
    assert_eq!(argv[0], "/tmp/x/{print}", "the awk program stays verbatim");

    // `-e` carries data; `-f` carries a path, so only the former
    // stays verbatim.
    let argv = argv_for(&grep, &["-e", "/tmp/pat", "/tmp/file.txt"]);
    assert_eq!(
        argv[1], "/tmp/pat",
        "a -e pattern is data and stays verbatim"
    );
    assert_ne!(
        argv[2], "/tmp/file.txt",
        "the file operand still translates"
    );
    let argv = argv_for(&grep, &["-f", "/tmp/pats.txt", "/tmp/file.txt"]);
    assert_ne!(
        argv[1], "/tmp/pats.txt",
        "a pattern file is a path and translates"
    );

    // Drive-shaped data skips the second (native) funnel verbatim
    // too, while a drive-shaped file operand still translates.
    let argv = argv_for(&grep, &["-F", "/c/pat", "/c/file.txt"]);
    assert_eq!(argv[1], "/c/pat", "the drive-shaped pattern stays verbatim");
    assert_eq!(argv[2], r"C:\file.txt", "the file operand still translates");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn legacy_dialect_reverts_drive_form_translation_for_the_applet() {
    // __RUBASH_ARGV_DIALECT=legacy restores the pre-#592 behavior for
    // the whole widening: the applet class rejoins the native funnel's
    // existence-gated half-translation (an existing drive target still
    // translates, a missing one stays verbatim).
    let root = i164_fixture_root();
    let existing = root.join("etc").join("i164.conf");
    let existing_native = existing.to_string_lossy().into_owned();
    // The drive designator is the path's first CHAR (ASCII on any
    // Windows temp path); rebuild the POSIX spelling from the tail.
    let drive_letter = existing_native.chars().next().unwrap().to_ascii_lowercase();
    let drive_form = format!("/{drive_letter}{}", &existing_native[2..]).replace('\\', "/");
    let mut legacy = i164_rooted_env(&root);
    legacy.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // Existing target under legacy: the native funnel translates.
    assert_eq!(
        child_argv(&dispatcher, &[drive_form.as_str()], &legacy),
        vec![existing_native],
    );
    // Missing target under legacy: verbatim (the pre-#592 gate).
    assert_eq!(
        child_argv(&dispatcher, &["/d/repo/missing-592"], &legacy),
        vec!["/d/repo/missing-592".to_string()],
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_mnt_drive_argument_translates_for_non_coreutils_children() {
    // WSL drive forms are resolved engine-side for every NON-coreutils
    // child: before the /mnt pin, `cd /mnt/c` worked (the builtin
    // resolves through shell_path_to_windows, which owns a /mnt branch)
    // while `ls /mnt/c` and every other external command failed — the
    // form only reached a child verbatim. niubash#346 moved the coreutils
    // class to the child side: WinuxCmd's native_path shell-tree layer
    // now owns a /mnt arm, so the bundled applets receive /mnt/X verbatim
    // (see the assertions below).
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // Shape class: only /mnt/X and /mnt/X/... are drive forms.
    for drive_form in [
        "/mnt/c",
        "/mnt/c/Users",
        "/mnt/D",
        "/mnt/d/repo/x",
        "/mnt/z",
    ] {
        assert!(
            windows_mnt_drive_argument(drive_form),
            "{drive_form:?} is a /mnt drive form"
        );
    }
    for ordinary in [
        "/mnt",
        "/mnt/",
        "/mnt/cfoo",
        "/mnt/123",
        "/mntx/c",
        "/usr/bin",
    ] {
        assert!(
            !windows_mnt_drive_argument(ordinary),
            "{ordinary:?} is not a /mnt drive form"
        );
    }
    // Only ONE letter is a drive designator: /mnt/CD is not a drive form,
    // and neither is a bare /mnt/<letter> with a second letter behind it.
    assert!(!windows_mnt_drive_argument("/mnt/CD"));
    // An uppercase letter is a valid drive designator (the resolver
    // upper-cases it; the shape test is case-insensitive by construction).
    assert!(windows_mnt_drive_argument("/mnt/D"));

    // Coreutils class (niubash#346): the applet resolves /mnt/X in its own
    // shell-tree layer, so it receives the spelling verbatim.
    for drive_form in ["/mnt/c", "/mnt/d/repo/x"] {
        assert_eq!(
            child_argv(&dispatcher, &[drive_form], &env_vars),
            vec![drive_form.to_string()],
            "{drive_form:?} must stay verbatim for the applet"
        );
    }
    // Non-shell classes still get the engine translation.
    let native = PathBuf::from("git.exe");
    assert_eq!(
        child_argv(&native, &["/mnt/c"], &env_vars),
        vec![r"C:\".to_string()]
    );
    assert_eq!(
        child_argv(&native, &["/mnt/d/repo/x"], &env_vars),
        vec![r"D:\repo\x".to_string()]
    );

    // The bare MSYS shapes: /cygdrive/d/x folds in the applet's own
    // native layer (normalize_api_operand_w, #568 probe) and stays
    // verbatim; /d/x joined the engine translation with rubash#592 —
    // the applet receives the same Windows spelling a native child
    // gets, target existence regardless.
    let argv = child_argv(&dispatcher, &["/d/repo/x"], &env_vars);
    assert_eq!(argv, vec![r"D:\repo\x".to_string()]);
    let argv = child_argv(&dispatcher, &["/cygdrive/d/x"], &env_vars);
    assert_eq!(argv, vec!["/cygdrive/d/x".to_string()]);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_arguments_shell_wrapped_children_verbatim() {
    // A child SHELL (ENOEXEC re-entry, execute_cmd.c:6252) resolves
    // /usr/... through its own identical root map and must see the
    // words verbatim — GNU hands the child shell argv raw. argv[0] is
    // the child shell's script word ($0), not an operand.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let script = root.join("i164script.sh");
    fs::write(&script, b"#!/bin/sh\n").unwrap();

    let argv = child_argv(&script, &["/usr/bin", "/etc/i164.conf"], &env_vars);
    assert_eq!(argv.len(), 3, "shell-wrapped child: $0 + two operands");
    assert_eq!(argv[0], script.to_string_lossy().replace('\\', "/"));
    assert_eq!(argv[1], "/usr/bin");
    assert_eq!(argv[2], "/etc/i164.conf");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_arguments_legacy_dialect_reverts() {
    // __RUBASH_ARGV_DIALECT=legacy is the field rollback hatch for the
    // argv dialect: it must also revert the #164 translation, landing
    // on the pre-fix behavior (existence-gated translation through the
    // native funnel: an EXISTING root target still translates, a
    // missing one stays verbatim).
    let root = i164_fixture_root();
    let mut env_vars = i164_rooted_env(&root);
    env_vars.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // Missing root target under legacy: verbatim (pre-Option-B gate).
    assert_eq!(
        child_argv(&dispatcher, &["/usr/definitely/missing"], &env_vars),
        vec!["/usr/definitely/missing".to_string()]
    );
    // Existing root target under legacy: still translated.
    assert_eq!(
        child_argv(&dispatcher, &["/usr/bin"], &env_vars),
        vec![root.join("usr").join("bin").to_string_lossy().into_owned()]
    );

    let _ = fs::remove_dir_all(&root);
}

// ---- unixwin/niubash#177: operand spelling resolution ----------------

/// Fixture install tree for the operand-resolution family:
/// <root>/usr/bin/{winuxcmd.exe marker,seq.exe} (NO plain `seq`),
/// <root>/usr/bin/{dirboth/ directory + dirboth.exe file} (collision),
/// <root>/etc/i177.conf (existing as-spelled text operand).
#[cfg(windows)]
fn i177_fixture_root() -> PathBuf {
    let root = std::env::temp_dir().join("rubash-i177-root");
    let _ = fs::remove_dir_all(&root);
    let usr_bin = root.join("usr").join("bin");
    fs::create_dir_all(usr_bin.join("dirboth")).unwrap();
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(usr_bin.join("winuxcmd.exe"), b"MZ").unwrap();
    fs::hard_link(usr_bin.join("winuxcmd.exe"), usr_bin.join("seq.exe")).unwrap();
    fs::write(usr_bin.join("dirboth.exe"), b"MZ").unwrap();
    fs::write(root.join("etc").join("i177.conf"), b"one\n").unwrap();
    root
}

#[cfg(windows)]
#[test]
fn windows_operand_file_path_prefers_existing_spelling_then_exe() {
    // The MSYS open/exec order, pinned directly: (1) an existing
    // as-spelled path (file OR directory) is handed out verbatim — a
    // directory `dirboth` is never swapped for a coincidental
    // `dirboth.exe`; (2) a name absent as-spelled resolves to the
    // existing `seq.exe` spelling (niubash#177: `head -1 /usr/bin/seq`
    // must open what `test -f /usr/bin/seq` says exists); (3) a name
    // missing under BOTH spellings keeps the as-spelled form — never a
    // blind append (the child reports the original operand, as before).
    let root = i177_fixture_root();
    let env_vars = i164_rooted_env(&root);

    let seq = root.join("usr").join("bin").join("seq");
    assert_eq!(
        windows_operand_file_path(seq.clone(), &env_vars),
        root.join("usr").join("bin").join("seq.exe"),
        "missing as-spelled + seq.exe on disk resolves to the exe"
    );

    let conf = root.join("etc").join("i177.conf");
    assert_eq!(
        windows_operand_file_path(conf.clone(), &env_vars),
        conf,
        "existing as-spelled file is handed out verbatim"
    );

    let dir = root.join("usr").join("bin").join("dirboth");
    assert_eq!(
        windows_operand_file_path(dir.clone(), &env_vars),
        dir,
        "existing directory wins over the .exe sibling"
    );

    let missing = root.join("usr").join("bin").join("nope");
    assert_eq!(
        windows_operand_file_path(missing.clone(), &env_vars),
        missing,
        "neither spelling exists: as-spelled stands, no blind append"
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn shell_tree_file_operands_verbatim_for_coreutils_resolve_for_others() {
    // niubash#346: the argv funnel used to hand every non-shell child the
    // RESOLVED spelling for a file operand that exists only as
    // `<name>.exe` (`head -1 /usr/bin/seq` used to fail with "cannot open
    // ...\usr\bin\seq", niubash#177). The coreutils class now resolves
    // that spelling in-child (WinuxCmd native_path.cppm
    // shell_tree_to_native_w applies the same open order), so the engine
    // hands them the shell-tree spelling VERBATIM; every other child class
    // still gets the resolved native spelling.
    let root = i177_fixture_root();
    let env_vars = i164_rooted_env(&root);
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");
    let applet = root.join("usr").join("bin").join("seq.exe");
    let native = PathBuf::from("git.exe");

    let seq_exe = root.join("usr").join("bin").join("seq.exe");
    let usr_bin = root.join("usr").join("bin");
    let conf = root.join("etc").join("i177.conf");
    let missing = root.join("usr").join("bin").join("nope");

    // Coreutils class: verbatim shell-tree spellings (winuxcmd resolves
    // the `.exe` leaf itself, and `ls -d` keeps the operand spelling).
    for program in [&dispatcher, &applet] {
        for operand in [
            "/usr/bin/seq",
            "/usr/bin",
            "/etc/i177.conf",
            "/usr/bin/nope",
        ] {
            assert_eq!(
                child_argv(program, &[operand], &env_vars),
                vec![operand.to_string()],
                "{program:?}: coreutils operand {operand:?} stays verbatim"
            );
        }
    }

    // Non-shell class: the resolved native spelling.
    assert_eq!(
        child_argv(&native, &["/usr/bin/seq"], &env_vars),
        vec![seq_exe.to_string_lossy().into_owned()],
        "native child must receive the resolved .exe spelling"
    );
    assert_eq!(
        child_argv(&native, &["/usr/bin"], &env_vars),
        vec![usr_bin.to_string_lossy().into_owned()],
        "native child: directory operand keeps the plain form"
    );
    assert_eq!(
        child_argv(&native, &["/etc/i177.conf"], &env_vars),
        vec![conf.to_string_lossy().into_owned()],
        "native child: existing file operand keeps the plain form"
    );
    assert_eq!(
        child_argv(&native, &["/usr/bin/nope"], &env_vars),
        vec![missing.to_string_lossy().into_owned()],
        "native child: missing under both spellings keeps the original"
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn virtual_system_root_operand_resolution_keeps_option_b_and_legacy_verbatim() {
    // The resolution rides ONLY on the root-map translation (#164):
    // drive forms, /dev/*, "/" and switches never enter the class, and
    // the legacy dialect hatch reverts the whole translation unchanged.
    let root = i177_fixture_root();
    let mut legacy = i164_rooted_env(&root);
    legacy.insert("__RUBASH_ARGV_DIALECT".to_string(), "legacy".to_string());
    let dispatcher = root.join("usr").join("bin").join("winuxcmd.exe");

    // /mnt/c is not listed here; its coreutils-verbatim contract is pinned
    // by
    // shell_tree_arguments_are_verbatim_for_coreutils_and_translate_for_others
    // and windows_mnt_drive_argument_translates_for_non_coreutils_children.
    // /c/Windows moved out with rubash#592 (drive forms translate for the
    // applet class too); /cygdrive/d/x stays — it folds in-child.
    for verbatim in [
        "/cygdrive/d/x",
        "/",
        "/dev/null",
        "/nologo",
        "relative/file",
    ] {
        assert_eq!(
            child_argv(&dispatcher, &[verbatim], &i164_rooted_env(&root)),
            vec![verbatim.to_string()],
            "{verbatim:?} must stay verbatim for the applet"
        );
    }

    // Legacy dialect: the #164 translation never applies, so neither
    // does the operand resolution (pre-fix behavior byte-for-byte).
    assert_eq!(
        child_argv(&dispatcher, &["/usr/bin/seq"], &legacy),
        vec!["/usr/bin/seq".to_string()]
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_virtual_system_root_argument_shape_class() {
    // The admission predicate owns the class boundary: install-tree
    // components under a configured root, the temp namespaces, and
    // /home. Drive forms, /dev, switches, relative words and the empty
    // string are not in the class.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    for shape in [
        "/usr",
        "/usr/bin",
        "/bin",
        "/etc",
        "/etc/passwd",
        "/lib",
        "/lib64",
        "/opt",
        "/sbin",
        "/var/log",
        "/var/tmp",
        "/tmp",
        "/tmp/x",
        "/home",
        "/home/u",
    ] {
        assert!(
            windows_virtual_system_root_argument(shape, &env_vars),
            "{shape:?} is a virtual system root"
        );
    }
    for shape in [
        "/c/Windows",
        "/d",
        "/mnt/c",
        "/cygdrive/d/x",
        "/dev/null",
        "/",
        "/nologo",
        "/CN=test",
        "usr/bin",
        "",
    ] {
        assert!(
            !windows_virtual_system_root_argument(shape, &env_vars),
            "{shape:?} is not a virtual system root"
        );
    }

    // Without a configured shell root the install-tree components have
    // no root-map entry (the tools-dir fallback belongs to command
    // lookup, not argv), while the temp namespaces still do.
    let unrooted = HashMap::new();
    assert!(!windows_virtual_system_root_argument("/usr/bin", &unrooted));
    assert!(!windows_virtual_system_root_argument("/etc", &unrooted));
    assert!(windows_virtual_system_root_argument("/tmp", &unrooted));
    assert!(windows_virtual_system_root_argument(
        "/var/tmp/x",
        &unrooted
    ));

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_shell_namespace_argument_shape_class() {
    // niubash#346: the predicate that hands the bundled coreutils the
    // spelling verbatim is the shell-tree class — virtual system roots,
    // the temp namespaces, /home, the /mnt/X WSL drive form, the bare "/"
    // and /dev/* — and nothing else. Drive forms (/d/x, /cygdrive/d/x)
    // stay outside: they keep rubash#592's engine translation.
    let root = i164_fixture_root();
    let env_vars = i164_rooted_env(&root);

    for shape in [
        "/usr",
        "/usr/bin",
        "/etc/passwd",
        "/tmp",
        "/tmp/x",
        "/var/tmp",
        "/home",
        "/home/u",
        "/mnt/c",
        "/mnt/d/repo/x",
        "/",
        "/dev",
        "/dev/null",
    ] {
        assert!(
            windows_shell_namespace_argument(shape, &env_vars),
            "{shape:?} is a shell-tree spelling"
        );
    }
    for shape in [
        "/c/Windows",
        "/d",
        "/cygdrive/d/x",
        "/nologo",
        "/CN=test",
        "relative/file",
        r"\n",
        "",
    ] {
        assert!(
            !windows_shell_namespace_argument(shape, &env_vars),
            "{shape:?} is not a shell-tree spelling"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_merged_listing_scan_preserves_path_and_extension_order() {
    // rubash#159 merged scan must match the per-candidate stat walk it
    // replaced (GNU findcmd.c:623 find_user_command_in_path: first
    // match wins in PATH order; executable_candidate order within a
    // directory: PATHEXT extensions before the bare extensionless
    // file). Case policy since rubash#799: the command stem matches
    // byte-for-byte (GNU's findcmd walk is a literal join+stat — WSL
    // 5.3 oracle), only the appended extension folds ASCII case.
    let dir_a = std::env::temp_dir().join("rubash-merged-scan-a");
    let dir_b = std::env::temp_dir().join("rubash-merged-scan-b");
    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    fs::write(dir_a.join("toolA.exe"), b"").unwrap();
    fs::write(dir_b.join("toolA.exe"), b"").unwrap(); // later PATH dir loses
    fs::write(dir_b.join("TOOLB.exe"), b"").unwrap(); // stem-exact hit only
    let wrapper = dir_b.join("code.cmd");
    let script = dir_b.join("code");
    fs::write(&wrapper, b"").unwrap();
    fs::write(&script, b"").unwrap(); // extension probe wins over bare file

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "PATH".to_string(),
        format!(
            "{};{};C:/definitely/missing-dir",
            dir_a.display(),
            dir_b.display()
        ),
    );
    env_vars.insert("PATHEXT".to_string(), ".COM;.EXE;.BAT;.CMD".to_string());

    assert_eq!(
        find_user_command("toolA", &env_vars),
        Some(dir_a.join("toolA.exe"))
    );
    // rubash#799 as relaxed by #1283: lowercase `toolb` reaches
    // on-disk `TOOLB.exe` through the ASCII stem fold and reports the
    // ON-DISK spelling, and so does `TOOLB` (byte-equal and folded
    // spellings converge on the same file on a case-folding volume).
    assert_eq!(
        find_user_command("toolb", &env_vars),
        Some(dir_b.join("TOOLB.exe"))
    );
    assert_eq!(
        find_user_command("TOOLB", &env_vars),
        Some(dir_b.join("TOOLB.exe"))
    );
    assert_eq!(find_user_command("code", &env_vars), Some(wrapper));
    // A miss in every listed directory stays a miss.
    assert_eq!(find_user_command("no_such_tool_xyz", &env_vars), None);

    let _ = fs::remove_dir_all(dir_a);
    let _ = fs::remove_dir_all(dir_b);
}

#[cfg(windows)]
#[test]
fn windows_listing_cache_finds_files_that_appear_but_not_ghosts() {
    // rubash#392: before a miss is concluded every candidate name is
    // stat'ed directly (GNU find_in_path_element -> file_status
    // semantics — no timestamp oracle, which on Windows cannot prove
    // an entry set did not move), so a file created inside an
    // already-listed PATH directory (the `wpm` unlink+create window,
    // WinuxCmd#1188/#1206) is found on the next lookup instead of
    // staying "command not found" for the life of the process. A name
    // with no file behind it stays a miss, and `hash -r`
    // (phash_flush, builtins/hash.def:150) still drops everything.
    let dir = std::env::temp_dir().join("rubash-listing-negative-boundary");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());

    assert_eq!(find_user_command("late_tool", &env_vars), None);
    assert_eq!(find_user_command("late_tool2", &env_vars), None);

    fs::write(dir.join("late_tool.exe"), b"").unwrap();
    fs::write(dir.join("late_tool2.exe"), b"").unwrap();

    // The files appeared: both names resolve now, including the
    // never-seen-before `late_tool2` -- the listing staleness is gone.
    assert_eq!(
        find_user_command("late_tool", &env_vars),
        Some(dir.join("late_tool.exe"))
    );
    assert_eq!(
        find_user_command("late_tool2", &env_vars),
        Some(dir.join("late_tool2.exe"))
    );
    // ...while a name with no file behind it is still a miss, and
    // stays findable the moment its file appears.
    assert_eq!(find_user_command("late_tool3", &env_vars), None);
    fs::write(dir.join("late_tool3.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("late_tool3", &env_vars),
        Some(dir.join("late_tool3.exe"))
    );

    // A probe hit is a staleness signal, never a match: the
    // filesystem folds case, so `ghost_tool` stats true against
    // on-disk `GHOST_TOOL.exe`; the rescan refreshes the listing and
    // the stem fold then resolves it (rubash#799 as relaxed by
    // #1283), reporting the on-disk spelling.
    fs::write(dir.join("GHOST_TOOL.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("ghost_tool", &env_vars),
        Some(dir.join("GHOST_TOOL.exe"))
    );
    assert_eq!(
        find_user_command("GHOST_TOOL", &env_vars),
        Some(dir.join("GHOST_TOOL.exe"))
    );

    // `hash -r` drops everything; the fresh listing sees the files.
    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(
        find_user_command("late_tool", &env_vars),
        Some(dir.join("late_tool.exe"))
    );

    // A PATH change still resets the scan scaffold (fingerprint
    // mismatch), and the newly created file is visible either way.
    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(find_user_command("late_tool4", &env_vars), None);
    fs::write(dir.join("late_tool4.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("late_tool4", &env_vars),
        Some(dir.join("late_tool4.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", std::env::temp_dir().display(), dir.display()),
    );
    assert_eq!(
        find_user_command("late_tool4", &env_vars),
        Some(dir.join("late_tool4.exe"))
    );

    let _ = fs::remove_dir_all(dir);
}

#[cfg(windows)]
#[test]
fn windows_nohash_mode_memoizes_misses_with_probe_gate() {
    // GNU findcmd.c:348-427 search_for_command with hashing disabled
    // (`set +h`): no phash_search / phash_insert, every lookup
    // re-walks PATH. rubash#159 memoized that walk per fingerprint;
    // rubash#392 keeps the walk cache and rubash#1723 memoizes misses
    // again but gates every memoized-miss serve on the candidate probe
    // grid, so GNU's re-scan semantics hold for a command that appears
    // mid-session -- in a later directory or in the same one.
    let dir0 = std::env::temp_dir().join("rubash-nohash-memo-0");
    let dir1 = std::env::temp_dir().join("rubash-nohash-memo-1");
    let _ = fs::remove_dir_all(&dir0);
    let _ = fs::remove_dir_all(&dir1);
    fs::create_dir_all(&dir0).unwrap();
    fs::create_dir_all(&dir1).unwrap();
    let later = dir1.join("memo_tool.exe");
    fs::write(&later, b"").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir0.display(), dir1.display()),
    );
    env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

    // Positive: NOT memoized in the results map. Deletion is observed
    // on the next lookup because every listing hit is confirmed with
    // a live is_file() -- with hashing on, the stale cached path
    // would be returned instead (GNU phash without checkhash).
    assert_eq!(
        find_user_command("memo_tool", &env_vars),
        Some(later.clone())
    );
    fs::remove_file(&later).unwrap();
    assert_eq!(find_user_command("memo_tool", &env_vars), None);

    // Positives track a PATH reorder (fingerprint change resets the
    // scan scaffold): the now-first directory wins.
    fs::write(dir1.join("memo_hit.exe"), b"").unwrap();
    fs::write(dir0.join("memo_hit.exe"), b"").unwrap();
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir1.display(), dir0.display()),
    );
    assert_eq!(
        find_user_command("memo_hit", &env_vars),
        Some(dir1.join("memo_hit.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir0.display(), dir1.display()),
    );
    assert_eq!(
        find_user_command("memo_hit", &env_vars),
        Some(dir0.join("memo_hit.exe"))
    );

    // Miss: NOT memoized (rubash#392). GNU finds the file on the next
    // lookup and so must we -- with or without a fingerprint change.
    assert_eq!(find_user_command("memo_missing", &env_vars), None);
    fs::write(dir1.join("memo_missing.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("memo_missing", &env_vars),
        Some(dir1.join("memo_missing.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir1.display(), dir0.display()),
    );
    assert_eq!(
        find_user_command("memo_missing", &env_vars),
        Some(dir1.join("memo_missing.exe"))
    );

    let _ = fs::remove_dir_all(dir0);
    let _ = fs::remove_dir_all(dir1);
}

#[cfg(windows)]
#[test]
fn windows_memoized_miss_self_heals_via_probe_grid() {
    // rubash#1723: GNU never remembers a failed search — a memoized
    // miss (the `set +h` / tempenv-PATH bypass) is served only after
    // the rubash#392 probe grid re-stats every candidate spelling
    // under every PATH dir, so a command that appears inside an
    // already-listed directory (the `wpm` unlink+create window) is
    // found on the next lookup WITHOUT `hash -r` or a PATH change —
    // findcmd.c:348-380 re-stats hashed entries and findcmd.c:623-697
    // re-walks $PATH for every unhashed lookup.
    let dir = std::env::temp_dir().join("rubash-memoized-miss-gate");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());
    env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    // The miss is memoized (rubash#159)...
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "")
                .results
                .get("gate_tool")
                .cloned()
        },
        Some(None)
    );
    // ...and a still-absent repeat stays absent WITHOUT growing the
    // listings: the bounded probe grid (stat walk) ran, not the full
    // directory re-scan (rubash#159 miss-cost contract).
    let listings_before = {
        let mut stores = command_lookup_stores();
        session_lookup_slice(&mut stores, "").listings.len()
    };
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "").listings.len()
        },
        listings_before
    );

    // The wpm window: create inside the already-listed directory; the
    // next lookup drops the stale memo and resolves the file.
    fs::write(dir.join("gate_tool.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("gate_tool", &env_vars),
        Some(dir.join("gate_tool.exe"))
    );
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "")
                .results
                .get("gate_tool")
                .cloned()
        },
        None
    );

    let _ = fs::remove_dir_all(dir);
    clear_command_lookup_cache(&HashMap::new());
}

// unixwin/niubash#659: std::fs::canonicalize on Windows returns
// extended-length verbatim paths (\\?\C:\..., \\?\UNC\...). GNU's
// physical path always comes from getcwd after a real chdir
// (builtins/common.c:592 get_working_directory), which never
// carries that prefix, so neither a session-cwd probe result nor
// the PWD display form may keep it (1.4.4 regression via G-02).
#[cfg(windows)]
#[test]
fn issue659_strip_verbatim_prefix_restores_getcwd_form() {
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\C:\Users\cmx\AppData\Local\Temp")),
        PathBuf::from(r"C:\Users\cmx\AppData\Local\Temp")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
        PathBuf::from(r"\\server\share\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"C:\plain\dir")),
        PathBuf::from(r"C:\plain\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\server\share")),
        PathBuf::from(r"\\server\share")
    );
}

#[cfg(windows)]
#[test]
fn issue659_canonicalize_native_reports_getcwd_form() {
    let resolved = canonicalize_native(&std::env::temp_dir()).unwrap();
    let text = resolved.to_string_lossy();
    assert!(!text.starts_with(r"\\?\"), "{text}");
}

#[cfg(windows)]
#[test]
fn issue659_pwd_display_of_verbatim_physical_path_is_posix() {
    assert_eq!(
        shell_pwd_display_path(r"\\?\C:\Users\cmx\AppData\Local\Temp"),
        "/c/Users/cmx/AppData/Local/Temp"
    );
    assert_eq!(shell_pwd_display_path("//?/C:/Users/cmx"), "/c/Users/cmx");
    assert_eq!(
        shell_pwd_display_path(r"\\?\UNC\server\share\dir"),
        "//server/share/dir"
    );
}

#[cfg(windows)]
#[test]
fn hash_consult_returns_spawnable_fs_path_for_display_spelling() {
    // rubash#3845 (introduced by #3554's verbatim-served return):
    // the hash-table consult must hand back the FILESYSTEM path of
    // the served spelling. The table stores the shell-domain
    // display form (/x/...) for `hash -t` fidelity; feeding that
    // spelling to Command::new spawn routes ENOENTs — the
    // issue1230 comsub pipeline-stage diagnostic on stderr.
    // GNU execute_cmd.c:6133 shell_execve execve()s the recorded
    // string, which on unix already IS the fs path; on Windows the
    // fs form comes from shell_path_to_windows, the same funnel
    // record_command_resolution used to build the mirror.
    let dir = std::env::temp_dir().join(format!("rubash-3845-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let tool = dir.join("rubash3845tool.exe");
    fs::write(&tool, b"MZ").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().into_owned());
    env_vars.insert("PWD".to_string(), dir.to_string_lossy().into_owned());
    // The recorded spelling is the shell-domain display form,
    // exactly what record_command_resolution stores for a
    // PATH-walk hit; the mirror entry is its fs-path twin.
    let display = crate::executor::execution_misc::shell_display_path(
        &tool.to_string_lossy().replace('\\', "/"),
    );
    let sep = crate::executor::markers::HASH_ENV_FIELD_SEP;
    env_vars.insert(
        "__RUBASH_HASH_TABLE".to_string(),
        format!("rubash3845tool={display}{sep}1{sep}0{sep}0"),
    );
    set_command_lookup_cache("rubash3845tool", Some(tool.clone()), &env_vars);

    let found = find_user_command("rubash3845tool", &env_vars).expect("hashed command resolves");
    assert!(
        found.is_file(),
        "hash consult must return the spawnable fs path, got {}",
        found.display()
    );
    assert_eq!(found.canonicalize().unwrap(), tool.canonicalize().unwrap());

    let _ = fs::remove_dir_all(&dir);
}

#[allow(dead_code)]
fn windows_shell_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    let bytes = value.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        format!(
            "/{}/{}",
            char::from(bytes[0].to_ascii_lowercase()),
            &value[3..]
        )
    } else {
        value
    }
}

#[test]
fn collapse_posix_leading_slashes_preserves_double_slash_and_unc() {
    assert_eq!(collapse_posix_leading_slashes("/////dev", false), "/dev");
    assert_eq!(collapse_posix_leading_slashes("///tmp/a", false), "/tmp/a");
    assert_eq!(
        collapse_posix_leading_slashes("////c/Users", false),
        "/c/Users"
    );
    assert_eq!(collapse_posix_leading_slashes("/////", false), "/");
    // Exactly two leading slashes stay intact (UNC root / POSIX //).
    assert_eq!(
        collapse_posix_leading_slashes("//server/share", false),
        "//server/share"
    );
    assert_eq!(collapse_posix_leading_slashes("//dev", false), "//dev");
    // Backslash-led UNC / device paths are never collapsed.
    assert_eq!(
        collapse_posix_leading_slashes("///server/share", true),
        "///server/share"
    );
    assert_eq!(collapse_posix_leading_slashes("//./CON", true), "//./CON");
    assert_eq!(collapse_posix_leading_slashes("/dev", false), "/dev");
    assert_eq!(
        collapse_posix_leading_slashes("rel/path", false),
        "rel/path"
    );
}

#[test]
fn issue4743_root_multi_slash_normalization_and_unc_preservation() {
    let root = Path::new("/virtual-niu-root");
    // /test/test.txt -> <root>/test/test.txt
    assert_eq!(
        super::shell_root_map::map_logical_path(
            &normalize_external_posix_path("/test/test.txt"),
            root
        ),
        Some(root.join("test").join("test.txt"))
    );
    // //test/test.txt -> preserved as UNC (never mapped under shell root)
    assert_eq!(
        normalize_external_posix_path("//test/test.txt"),
        "//test/test.txt"
    );
    assert_eq!(
        super::shell_root_map::map_logical_path(
            &normalize_external_posix_path("//test/test.txt"),
            root
        ),
        None
    );
    // /////test/test.txt -> collapsed to /test/test.txt -> <root>/test/test.txt
    assert_eq!(
        normalize_external_posix_path("/////test/test.txt"),
        "/test/test.txt"
    );
    assert_eq!(
        super::shell_root_map::map_logical_path(
            &normalize_external_posix_path("/////test/test.txt"),
            root
        ),
        Some(root.join("test").join("test.txt"))
    );
    // Virtual roots and /mnt/X with 3+ leading slashes classify identically to single slash.
    let env: HashMap<String, String> = HashMap::new();
    for (multi, single) in [
        ("/////tmp/a", "/tmp/a"),
        ("///etc/hosts", "/etc/hosts"),
        ("////mnt/c/foo", "/mnt/c/foo"),
    ] {
        let norm = normalize_external_posix_path(multi);
        assert_eq!(norm, single);
        assert!(
            super::windows_argv::windows_external_absolute_argument_needs_translation(&norm, &env)
        );
    }
    assert!(
        !super::windows_argv::windows_external_absolute_argument_needs_translation(
            &normalize_external_posix_path("//test/test.txt"),
            &env
        )
    );
}
