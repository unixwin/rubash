use std::path::Path;

pub fn should_run_with_shell(path: &Path) -> bool {
    if cfg!(windows) {
        if matches!(
            path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase),
            Some(ext) if matches!(ext.as_str(), "exe" | "com" | "bat" | "cmd")
        ) {
            return false;
        }
        // CreateProcess runs a PE image regardless of its file extension, so
        // an extension-less binary copy (posixexp.tests `cp ${THIS_SH}
        // $TMPDIR/sh`, then `$TMPDIR/sh -c ...`) must still exec directly —
        // mirroring GNU shell_execve, which only reaches the shell fallback
        // when execve itself refuses.
        if path.extension().is_none()
            && std::fs::read(path).is_ok_and(|sample| sample.starts_with(b"MZ"))
        {
            return false;
        }
        return true;
    }
    false
}

/// Mach-O native-image magics (darwin), for the two pre-emptive
/// native-binary classifiers below. This is pure format recognition —
/// whether the image is NATIVE is decided at the call sites by target:
/// only the Darwin kernel execs Mach-O, so on Linux a Mach-O file
/// stays an ENOEXEC candidate and GNU refuses it post-execve as
/// "cannot execute binary file" / 126 (verified against the GNU 5.3
/// oracle on Linux), while on macOS the same file spawns directly
/// (rubash#3510 rework: macOS /bin/sleep is MH_MAGIC_64, and the
/// pre-emptive refusal turned every native macOS spawn into
/// "cannot execute binary file" / 126).
///
/// Thin images, both byte orders: MH_MAGIC_64 (CF FA ED FE /
/// FE ED FA CF, `sizeof(struct mach_header_64)` = 32 bytes) and
/// MH_MAGIC (CE FA ED FE / FE ED FA CE, `sizeof(struct mach_header)` =
/// 28 bytes).
///
/// Fat/universal wrappers: FAT_MAGIC / FAT_CIGAM (CAFEBABE / BEBAFECA,
/// `fat_header` 8 bytes + `nfat_arch * 20` bytes) and FAT_MAGIC_64 /
/// FAT_CIGAM_64 (CAFEBABF / BFBAFECA, `fat_header` 8 bytes +
/// `nfat_arch * 32` bytes). The arch count in bytes 4..8 also
/// disambiguates CAFEBABE from Java class files (major version >= 45).
/// Truncated headers fail validation so XNU's ENOEXEC refusal is
/// preserved (rubash#3625).
///
/// The sniff window is sized for the largest supported fat Mach-O
/// header; at 520 bytes it also covers the 52/64-byte ELF headers
/// validated below. Keep the Mach-O name for the existing internal
/// constant rather than widening the engine's API surface.
pub(crate) const MACHO_SNIFF_BYTES: usize = 8 + 16 * 32;

pub(crate) fn read_exec_sniff_head(file: &mut std::fs::File, buf: &mut [u8]) -> usize {
    use std::io::Read;
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    total
}

pub(crate) fn is_macho_binary_magic(head: &[u8]) -> bool {
    if head.len() < 4 {
        return false;
    }
    let magic = [head[0], head[1], head[2], head[3]];
    match magic {
        // Thin 32-bit: MH_MAGIC / MH_CIGAM (`sizeof(struct mach_header)` = 28).
        [0xFE, 0xED, 0xFA, 0xCE] | [0xCE, 0xFA, 0xED, 0xFE] => head.len() >= 28,
        // Thin 64-bit: MH_MAGIC_64 / MH_CIGAM_64 (`sizeof(struct mach_header_64)` = 32).
        [0xFE, 0xED, 0xFA, 0xCF] | [0xCF, 0xFA, 0xED, 0xFE] => head.len() >= 32,
        // Fat 32-bit (20-byte fat_arch) and Fat 64-bit (32-byte fat_arch_64).
        [0xCA, 0xFE, 0xBA, 0xBE]
        | [0xBE, 0xBA, 0xFE, 0xCA]
        | [0xCA, 0xFE, 0xBA, 0xBF]
        | [0xBF, 0xBA, 0xFE, 0xCA] => {
            if head.len() < 8 {
                return false;
            }
            let is_be = magic[0] == 0xCA;
            let arch_size: usize = if magic[3] == 0xBF || magic[0] == 0xBF {
                32
            } else {
                20
            };
            let count_bytes = [head[4], head[5], head[6], head[7]];
            let nfat_arch = if is_be {
                u32::from_be_bytes(count_bytes)
            } else {
                u32::from_le_bytes(count_bytes)
            };
            if !(1..=16).contains(&nfat_arch) {
                return false;
            }
            let Some(required) = (nfat_arch as usize)
                .checked_mul(arch_size)
                .and_then(|n| n.checked_add(8))
            else {
                return false;
            };
            head.len() >= required
        }
        _ => false,
    }
}

/// Structural ELF validator for the pre-exec native-binary classifiers.
///
/// GNU shell_execve (execute_cmd.c:6126-6233) tries execve(2) first and
/// inspects the file only after the kernel answers ENOEXEC; the first-bytes
/// test there is check_binary_file (general.c:738-761), which treats every
/// `\x7fELF` prefix as binary. The pre-spawn question is therefore not that
/// four-byte post-refusal test — it is whether the local kernel would have
/// accepted the ELF image in the first place. Linux fs/binfmt_elf.c
/// load_elf_binary rejects truncated ELF headers, unknown EI_CLASS/EI_DATA,
/// a non-current EI_VERSION, and non-executable e_type values such as ET_REL.
/// Validate exactly that header structure here; e_machine is deliberately
/// not filtered because binfmt_misc/qemu-user can execute valid foreign-arch
/// images.
pub(crate) fn is_elf_binary_magic(head: &[u8]) -> bool {
    if head.len() < 18 || &head[0..4] != b"\x7fELF" {
        return false;
    }
    let min_len = match head[4] {
        1 => 52, // ELFCLASS32: sizeof(Elf32_Ehdr)
        2 => 64, // ELFCLASS64: sizeof(Elf64_Ehdr)
        _ => return false,
    };
    if head.len() < min_len {
        return false;
    }
    let little_endian = match head[5] {
        1 => true,  // ELFDATA2LSB
        2 => false, // ELFDATA2MSB
        _ => return false,
    };
    if head[6] != 1 {
        return false; // EI_VERSION must be EV_CURRENT
    }
    let e_type_bytes = [head[16], head[17]];
    let e_type = if little_endian {
        u16::from_le_bytes(e_type_bytes)
    } else {
        u16::from_be_bytes(e_type_bytes)
    };
    matches!(e_type, 2 | 3) // ET_EXEC or ET_DYN
}

/// Whether `path` is directly exec-able by the kernel (rubash#1035): a file
/// carrying a `#!` interpreter line, an ELF image, or — on macOS only,
/// where the Darwin kernel execs it — a Mach-O image. GNU shell_execve
/// (execute_cmd.c:6126-6233) only reaches the in-process shell-script
/// fallback when execve refuses (ENOEXEC) — a script WITHOUT a hashbang.
/// A direct spawn of such a file does not fail cleanly everywhere: libc's
/// script fallback (glibc/bionic posix_spawn running `/bin/sh`) executes
/// it under the WRONG shell (a no-shebang `./script &` ran under
/// /system/bin/sh, which lacks even `trap -p`). The background direct gate
/// consults this after PATH resolution; anything else keeps the wrapper,
/// whose child provides the ENOEXEC shell-script fallback exactly like the
/// foreground path (execute_enoexec_shell_script, including the "cannot
/// execute binary file" refusal). Unreadable files answer true — the spawn
/// error path below reports those, as today.
pub fn program_execs_directly(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return true;
    };
    let mut prefix = [0u8; MACHO_SNIFF_BYTES];
    // Read until EOF or MACHO_SNIFF_BYTES (not read_exact): a short file
    // must still be judged on its real prefix (e.g. a 7-byte `echo hi`
    // script or a truncated Mach-O header). A file shorter than 4 bytes
    // matches no magic and falls through to the script path, as GNU does
    // (rubash#3510 rework, rubash#3625).
    let n = read_exec_sniff_head(&mut file, &mut prefix);
    let prefix = &prefix[..n];
    prefix.starts_with(b"#!")
        // ELF is native only where execve(2) accepts it. Darwin refuses
        // ELF with ENOEXEC; elsewhere a truncated/invalid header must stay
        // on the ENOEXEC classification path rather than reaching glibc's
        // silent /bin/sh fallback (rubash#3605).
        || (cfg!(not(target_vendor = "apple")) && is_elf_binary_magic(prefix))
        // PE (`MZ`) is native only on Windows; on Unix the kernel refuses
        // it with ENOEXEC (and a shebangless script starting with `MZ` must
        // route through the in-process ENOEXEC fallback rather than glibc's
        // silent `/bin/sh` fallback, symmetric with `is_enoexec_candidate`,
        // rubash#4271).
        || (cfg!(windows) && prefix.starts_with(b"MZ"))
        // Mach-O is native only where the Darwin kernel execs it; on
        // Linux the kernel refuses it with ENOEXEC, so it is not
        // directly exec-able there (rubash#3510 rework).
        || (cfg!(target_os = "macos") && is_macho_binary_magic(prefix))
}
