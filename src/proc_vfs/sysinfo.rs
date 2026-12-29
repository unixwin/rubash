//! Windows system-wide `/proc` generators (`meminfo`, `stat`, `uptime`, `loadavg`, `version`, `mounts`, `net/dev`, `cpuinfo`).

#[cfg(windows)]
pub(super) fn cpu_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

#[cfg(windows)]
struct MemSnapshot {
    total_phys_kb: u64,
    free_phys_kb: u64,
    swap_total_kb: u64,
    swap_free_kb: u64,
}

#[cfg(windows)]
fn mem_snapshot() -> MemSnapshot {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // The global status query does not fail in practice; on failure the
    // zeroed struct yields 0 kB fields rather than a panic mid-redirection.
    unsafe {
        GlobalMemoryStatusEx(&mut status);
    }
    MemSnapshot {
        total_phys_kb: status.ullTotalPhys / 1024,
        free_phys_kb: status.ullAvailPhys / 1024,
        swap_total_kb: status.ullTotalPageFile.saturating_sub(status.ullTotalPhys) / 1024,
        swap_free_kb: status.ullAvailPageFile.saturating_sub(status.ullAvailPhys) / 1024,
    }
}

/// The Linux meminfo line set. Windows cannot observe page-cache/Slab-style
/// accounting, so derived-from-nothing fields read 0 -- the field NAMES and
/// order match Linux so downstream `grep '^Field:'` consumers find them.
#[cfg(windows)]
pub(super) fn meminfo() -> String {
    let m = mem_snapshot();
    let cached = 0u64;
    let avail = m.free_phys_kb.max(cached);
    format!(
        "MemTotal:       {total} kB\n\
         MemFree:        {free} kB\n\
         MemAvailable:   {avail} kB\n\
         Buffers:        0 kB\n\
         Cached:         {cached} kB\n\
         SwapCached:     0 kB\n\
         Active:         0 kB\n\
         Inactive:       0 kB\n\
         Active(anon):   0 kB\n\
         Inactive(anon): 0 kB\n\
         Active(file):   0 kB\n\
         Inactive(file): 0 kB\n\
         Unevictable:    0 kB\n\
         Mlocked:        0 kB\n\
         SwapTotal:      {swap_total} kB\n\
         SwapFree:       {swap_free} kB\n\
         Dirty:          0 kB\n\
         Writeback:      0 kB\n\
         AnonPages:      0 kB\n\
         Mapped:         0 kB\n\
         Shmem:          0 kB\n\
         KReclaimable:   0 kB\n\
         Slab:           0 kB\n\
         SReclaimable:   0 kB\n\
         SUnreclaim:     0 kB\n\
         KernelStack:    0 kB\n\
         PageTables:     0 kB\n\
         NFS_Unstable:   0 kB\n\
         Bounce:         0 kB\n\
         WritebackTmp:   0 kB\n\
         CommitLimit:    {commit_limit} kB\n\
         Committed_AS:   {committed} kB\n\
         VmallocTotal:   0 kB\n\
         VmallocUsed:    0 kB\n\
         VmallocChunk:   0 kB\n\
         Percpu:         0 kB\n\
         AnonHugePages:  0 kB\n\
         ShmemHugePages: 0 kB\n\
         ShmemPmdMapped: 0 kB\n\
         FileHugePages:  0 kB\n\
         FilePmdMapped:  0 kB\n\
         HugePages_Total:       0\n\
         HugePages_Free:        0\n\
         HugePages_Rsvd:        0\n\
         HugePages_Surp:        0\n\
         Hugetlb:        0 kB\n\
         Hugepagesize:       2048 kB\n\
         DirectMap4k:    0 kB\n\
         DirectMap2M:    0 kB\n\
         DirectMap1G:    0 kB\n",
        total = m.total_phys_kb,
        free = m.free_phys_kb,
        swap_total = m.swap_total_kb,
        swap_free = m.swap_free_kb,
        commit_limit = (m.total_phys_kb + m.swap_total_kb) / 2,
        committed = m.total_phys_kb.saturating_sub(m.free_phys_kb),
    )
}

/// USER_HZ tick counts (user, nice, system, idle, iowait, irq, softirq,
/// steal) for /proc/stat cpu lines. Linux uses USER_HZ=100; Win32 times are
/// 100ns units. Windows has no per-CPU GetSystemTimes, so per-CPU lines
/// repeat the aggregate split evenly (GNU consumers read totals anyway).
#[cfg(windows)]
fn cpu_times() -> [u64; 8] {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut idle = zero;
    let mut kernel = zero;
    let mut user = zero;
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return [0; 8];
    }
    let ticks =
        |t: FILETIME| (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64) / 100_000;
    let (idle_t, user_t, kern_t) = (ticks(idle), ticks(user), ticks(kernel));
    let sys = kern_t.saturating_sub(idle_t);
    [user_t, 0, sys, idle_t, 0, 0, 0, 0]
}

#[cfg(windows)]
fn uptime_secs() -> u64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    (unsafe { GetTickCount64() }) / 1000
}

#[cfg(windows)]
pub(super) fn stat() -> String {
    let t = cpu_times();
    let line = |name: &str| {
        format!(
            "{name} {} {} {} {} {} {} {} {} 0 0\n",
            t[0], t[1], t[2], t[3], t[4], t[5], t[6], t[7]
        )
    };
    let mut out = line("cpu ");
    for i in 0..cpu_count() {
        out.push_str(&line(&format!("cpu{i}")));
    }
    let btime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().saturating_sub(uptime_secs()))
        .unwrap_or(0);
    out.push_str(&format!(
        "intr 0\nctxt 0\nbtime {btime}\nprocesses 0\nprocs_running 1\nprocs_blocked 0\n\
         softirq 0 0 0 0 0 0 0 0 0 0 0\n"
    ));
    out
}

#[cfg(windows)]
pub(super) fn uptime() -> String {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    let ms = unsafe { GetTickCount64() };
    // GNU uptime prints "<up> <idle>" as fractional seconds; Windows idle
    // time is not exposed without PDH, so both share the uptime value.
    format!("{:.2} {:.2}\n", ms as f64 / 1000.0, ms as f64 / 1000.0)
}

#[cfg(windows)]
pub(super) fn loadavg() -> String {
    // No per-run-queue counter without PDH; report the shell itself as the
    // one runnable task so the five-field shape consumers expect holds.
    format!("0.00 0.00 0.00 1/1 {}\n", std::process::id())
}

#[cfg(windows)]
pub(super) fn version() -> String {
    "Linux version 6.1-rubash-proc (rubash minimal /proc emulation) (windows) #1 SMP\n".to_string()
}

/// /proc/mounts (niubash#758): one line per logical volume, in the
/// procfs six-field shape — device spelling, mountpoint in the
/// shell namespace (the drive-root spelling the path mapper serves),
/// the volume's real filesystem name (GetVolumeInformationW), and
/// rw/ro from the volume's read-only flag. The payload root's own
/// line is deliberately absent: the root's native path is session
/// state this generator does not hold (the /proc/<pid>/root link
/// resolves it through the caller-fed forms channel instead — the
/// content face takes no caller input), and a mounts line with a
/// fabricated source would be worse than its absence — volume
/// consumers key on the drive mountpoints, which are exact.
#[cfg(windows)]
pub(super) fn mounts() -> String {
    use windows_sys::Win32::Storage::FileSystem::{GetLogicalDriveStringsW, GetVolumeInformationW};
    // FILE_READ_ONLY_VOLUME (Win32 file-system flag).
    const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;
    let mut buffer = vec![0u16; 1024];
    let written = unsafe { GetLogicalDriveStringsW(buffer.len() as u32, buffer.as_mut_ptr()) };
    if written == 0 {
        return String::new();
    }
    buffer.truncate(written as usize);
    let mut out = String::new();
    for root in buffer.split(|unit| *unit == 0) {
        if root.is_empty() {
            continue;
        }
        let root_str = String::from_utf16_lossy(root);
        let Some(drive) = root_str.chars().next() else {
            continue;
        };
        let mut root_z = root.to_vec();
        root_z.push(0);
        let mut fs_name = vec![0u16; 64];
        let mut flags = 0u32;
        let ok = unsafe {
            GetVolumeInformationW(
                root_z.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        };
        let fstype = if ok != 0 {
            let end = fs_name
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(fs_name.len());
            let raw = String::from_utf16_lossy(&fs_name[..end]).to_lowercase();
            if raw == "fat32" {
                "vfat".to_string()
            } else if raw.is_empty() {
                "unknown".to_string()
            } else {
                raw
            }
        } else {
            "unknown".to_string()
        };
        let opts = if ok != 0 && flags & FILE_READ_ONLY_VOLUME != 0 {
            "ro"
        } else {
            "rw"
        };
        let lower = drive.to_ascii_lowercase();
        let upper = drive.to_ascii_uppercase();
        out.push_str(&format!("{upper}: /{lower} {fstype} {opts} 0 0\n"));
    }
    out
}

/// One interface's display name for /proc/net/dev: the friendly
/// alias (what Windows users recognize), sanitized to the
/// whitespace-free shape net/dev consumers split on.
#[cfg(windows)]
fn iface_display_name(
    row: &windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2,
) -> String {
    let take = |units: &[u16]| -> String {
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end])
            .chars()
            .map(|c| {
                if c.is_whitespace() || c == ':' {
                    '_'
                } else {
                    c
                }
            })
            .collect()
    };
    let alias = take(&row.Alias);
    if !alias.is_empty() {
        return alias;
    }
    let description = take(&row.Description);
    if !description.is_empty() {
        return description;
    }
    format!("if{}", row.InterfaceIndex)
}

/// /proc/net/dev (niubash#758): the two Linux header lines, then one
/// line per interface with GetIfTable2's real counters in the
/// 16-column receive/transmit layout. Packet counts fold unicast +
/// non-unicast (the row's only total); the fifo/frame/compressed
/// columns have no Windows source and read 0.
#[cfg(windows)]
pub(super) fn net_dev() -> String {
    use std::ffi::c_void;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
    };
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 || table.is_null() {
        return String::new();
    }
    let count = unsafe { (*table).NumEntries } as usize;
    let rows = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), count) };
    let mut out = String::from(
        "Inter-|   Receive                                                |  Transmit\n\
         face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n",
    );
    for row in rows {
        let name = iface_display_name(row);
        out.push_str(&format!(
            "{name}: {} {} {} {} 0 0 0 {} {} {} {} {} 0 0 0 0\n",
            row.InOctets,
            row.InUcastPkts + row.InNUcastPkts,
            row.InErrors,
            row.InDiscards,
            row.InNUcastPkts,
            row.OutOctets,
            row.OutUcastPkts + row.OutNUcastPkts,
            row.OutErrors,
            row.OutDiscards,
        ));
    }
    unsafe {
        FreeMibTable(table as *const c_void);
    }
    out
}

/// Standard per-CPU block. Win32 exposes CPUID, so vendor/family/flags come
/// from the real CPU rather than placeholders where cheap to fetch.
#[cfg(windows)]
pub(super) fn cpuinfo() -> String {
    let cores = cpu_count();
    let (vendor, family, model, stepping, flags, mhz) = cpuid_identity();
    let mut out = String::new();
    for i in 0..cores {
        out.push_str(&format!(
            "processor\t: {i}\n\
             vendor_id\t: {vendor}\n\
             cpu family\t: {family}\n\
             model\t\t: {model}\n\
             model name\t: {mhz_name}\n\
             stepping\t: {stepping}\n\
             microcode\t: 0xffffffff\n\
             cpu MHz\t\t: {mhz}\n\
             cache size\t: 0 KB\n\
             physical id\t: 0\n\
             siblings\t: {cores}\n\
             core id\t\t: 0\n\
             cpu cores\t: {cores}\n\
             apicid\t\t: {i}\n\
             initial apicid\t: {i}\n\
             fpu\t\t: yes\n\
             fpu_exception\t: yes\n\
             cpuid level\t: 5\n\
             wp\t\t: yes\n\
             flags\t\t: {flags}\n\
             bugs\t\t:\n\
             bogomips\t: {bogo}\n\
             clflush size\t: 64\n\
             cache_alignment\t: 64\n\
             address sizes\t: 39 bits physical, 48 bits virtual\n\
             power management:\n\n",
            mhz_name = "Windows Virtual CPU",
            vendor = vendor,
            family = family,
            model = model,
            stepping = stepping,
            flags = flags,
            mhz = mhz,
            bogo = mhz * 2,
            cores = cores,
        ));
    }
    out
}

/// Real CPUID identity via __cpuid. Falls back to placeholders if the
/// intrinsic is unavailable.
#[cfg(windows)]
#[allow(unused_unsafe)] // __cpuid became a safe intrinsic on newer toolchains
fn cpuid_identity() -> (&'static str, u32, u32, u32, String, u64) {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        unsafe {
            let max = __cpuid(0).eax;
            if max >= 1 {
                let leaf1 = __cpuid(1);
                let vendor_words = [__cpuid(0).ebx, __cpuid(0).ecx, __cpuid(0).edx];
                let vendor = match &vendor_words {
                    [0x756e6547, 0x6c65746e, 0x49656e69] => "GenuineIntel",
                    [0x68747541, 0x444d4163, 0x69746e65] => "AuthenticAMD",
                    _ => "GenuineIntel",
                };
                let family = (leaf1.eax >> 8) & 0xf;
                let family = if family == 0xf {
                    family + ((leaf1.eax >> 20) & 0xff)
                } else {
                    family
                };
                let model_base = (leaf1.eax >> 4) & 0xf;
                let model_ext = (leaf1.eax >> 16) & 0xf;
                let model = if (leaf1.eax >> 8) & 0xf == 0xf || (leaf1.eax >> 8) & 0xf >= 0x6 {
                    (model_ext << 4) | model_base
                } else {
                    model_base
                };
                let stepping = leaf1.eax & 0xf;
                // Leaf 1 EDX+ECX flag bits, rendered as Linux flag names.
                let ecx = leaf1.ecx;
                let edx = leaf1.edx;
                let mut flags = String::from(
                    "fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 ht",
                );
                let extra: &[(u32, u32, &str)] = &[
                    (ecx, 0, "sse3"),
                    (ecx, 9, "ssse3"),
                    (ecx, 19, "sse4_1"),
                    (ecx, 20, "sse4_2"),
                    (ecx, 23, "popcnt"),
                    (ecx, 25, "aes"),
                    (ecx, 28, "avx"),
                    (edx, 19, "clflush"),
                    (edx, 27, "pni"),
                    (edx, 22, "acpi"),
                    (edx, 29, "lm"),
                ];
                for (reg, bit, name) in extra {
                    if reg & (1 << bit) != 0 {
                        flags.push(' ');
                        flags.push_str(name);
                    }
                }
                let mhz = 2_000_000; // kHz-ish scale for "cpu MHz" display
                return (vendor, family, model, stepping, flags, mhz);
            }
        }
    }
    (
        "GenuineIntel",
        6,
        0,
        0,
        String::from("fpu tsc msr"),
        2_000_000,
    )
}
