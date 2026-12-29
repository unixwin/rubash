use super::cpu_count;

/// Standard per-CPU block. Win32 exposes CPUID, so vendor/family/flags come
/// from the real CPU rather than placeholders where cheap to fetch.
#[cfg(windows)]
pub(in crate::proc_vfs) fn cpuinfo() -> String {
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
