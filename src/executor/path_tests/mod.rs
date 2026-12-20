use super::*;
#[cfg(windows)]
use std::collections::HashSet;
#[cfg(windows)]
use std::fs;

mod args_and_devices;
mod devices_and_tree;
mod operands_and_pwd;
mod pathmatrix_and_pwd;

#[cfg(windows)]
use devices_and_tree::{child_argv, i164_fixture_root, i164_rooted_env};
#[cfg(windows)]
use operands_and_pwd::windows_shell_path;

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
