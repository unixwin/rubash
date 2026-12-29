//! Mach-O, ELF, and MZ native binary magic classifier tests.

use super::*;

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
