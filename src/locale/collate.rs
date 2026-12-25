//! `LC_COLLATE` locale resolution, `strcoll`, and collated sorting.

use super::*;

/// The active LC_COLLATE locale name.
/// GNU setlocale category precedence: LC_ALL > LC_COLLATE > LANG > "C".
fn collate_locale_name() -> String {
    let locale_all = read_effective_locale_var("LC_ALL");
    let locale_collate = read_effective_locale_var("LC_COLLATE");
    let lang = read_effective_locale_var("LANG");
    if !locale_all.is_empty() {
        locale_all
    } else if !locale_collate.is_empty() {
        locale_collate
    } else if !lang.is_empty() {
        lang
    } else {
        "C".to_string()
    }
}

/// Map an environment locale name to the name the host collation call
/// wants: on Windows the BCP-47 base ("en_US.UTF-8" -> "en-US"); on POSIX
/// the name VERBATIM, because setlocale(3) resolves the full
/// "lang_TERRITORY.codeset[@modifier]" form while the codeset-stripped
/// base FAILS (returns NULL) whenever the locale was compiled under its
/// full name only — the usual localedef outcome — which silently reduced
/// every collation on such a system to byte order (rubash#1512).
/// Returns None for the C/POSIX locale (and every `C.<codeset>` /
/// `POSIX.<codeset>` form), where collation is plain strcmp — glibc defines
/// the C.UTF-8 family as code-point order (verified against WSL GNU Bash
/// 5.3.0: with `LANG=C.UTF-8`, `[[ ".a" < "a" ]]` and `[[ "B" < "a" ]]`
/// are both true and `sort` yields pure byte order). Without this mapping
/// every C.UTF-8 comparison took the host-collation call; on Windows that
/// is CompareStringEx with NORM_IGNORESYMBOLS, measured at 55ms to sort a
/// single 1500-entry glob result (98% of the glob expansion cost,
/// rubash#157).
pub(super) fn host_collate_name(name: &str) -> Option<String> {
    // C-family detection without the to_lowercase allocation: ASCII case
    // fold is all POSIX locale names use.
    let bytes = name.as_bytes();
    let is_c = |b: &[u8]| b.eq_ignore_ascii_case(b"c");
    let is_posix = |b: &[u8]| b.eq_ignore_ascii_case(b"posix");
    let c_family = is_c(bytes)
        || is_posix(bytes)
        || (bytes.len() > 1 && (bytes[0] == b'c' || bytes[0] == b'C') && bytes[1] == b'.')
        || (bytes.len() > 6 && name[..6].eq_ignore_ascii_case("posix."));
    if name.is_empty() || c_family {
        return None;
    }
    #[cfg(windows)]
    {
        // glibc "en_US" -> BCP-47 "en-US"; a bare language ("en") is kept
        // as a neutral name and resolved by CompareStringEx.
        let base = name.split(['.', '@']).next().unwrap_or(name);
        Some(base.replace('_', "-"))
    }
    #[cfg(not(windows))]
    {
        // POSIX setlocale wants the full "lang_TERRITORY.codeset[@modifier]"
        // form exactly as named (see the doc comment above, rubash#1512).
        Some(name.to_string())
    }
}

/// GNU strcoll(3): compare `a` and `b` under the LC_COLLATE collation.
/// C/POSIX and unresolvable locales fall back to bytewise strcmp, matching
/// glibc's behavior when setlocale() cannot activate the named locale.
pub fn strcoll(a: &str, b: &str) -> std::cmp::Ordering {
    // An empty string orders identically under strcoll and strcmp.
    if a.is_empty() || b.is_empty() {
        return a.cmp(b);
    }
    let name = collate_locale_name();
    let Some(host) = host_collate_name(&name) else {
        return a.cmp(b);
    };
    platform_collate(a, b, &host).unwrap_or_else(|| a.cmp(b))
}

/// Whether the active collation is the C/POSIX family, where strcoll is
/// plain byte order (glibc defines C.UTF-8 as code-point order; verified
/// against WSL GNU Bash 5.3.0 — see host_collate_name). Lets sort call
/// sites resolve the locale ONCE per sort instead of paying
/// collate_locale_name's three env lookups + name mapping per COMPARISON
/// inside strcoll_posixcmp. Result-identical: under C collation
/// strcoll_posixcmp(a, b) == a.cmp(b) exactly, because strcoll never ties
/// distinct strings there so the first-byte/strcmp tie-break never fires
/// (rubash#681 slice b).
pub fn collation_is_c() -> bool {
    host_collate_name(&collate_locale_name()).is_none()
}

/// Sort with byte order under the C collation, host collation otherwise —
/// one locale resolution per sort (see collation_is_c).
pub fn sort_collated(names: &mut [String]) {
    if collation_is_c() {
        names.sort();
    } else {
        names.sort_by(|a, b| strcoll_posixcmp(a, b));
    }
}

/// Reverse variant of sort_collated.
pub fn sort_collated_reverse(names: &mut [String]) {
    if collation_is_c() {
        names.sort_by(|a, b| b.cmp(a));
    } else {
        names.sort_by(|a, b| strcoll_posixcmp(b, a));
    }
}

/// GNU strvec_posixcmp (lib/sh/stringvec.c:152-165): strcoll() first, then a
/// bytewise tie-break on the first byte, then strcmp. This is the comparator
/// used for glob result ordering via pathexp.c globsort_namecmp().
pub fn strcoll_posixcmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let r = strcoll(a, b);
    if r != Ordering::Equal {
        return r;
    }
    match a.as_bytes().first().cmp(&b.as_bytes().first()) {
        Ordering::Equal => a.cmp(b),
        ord => ord,
    }
}

#[cfg(windows)]
pub(super) fn platform_collate(a: &str, b: &str, locale: &str) -> Option<std::cmp::Ordering> {
    use windows_sys::Win32::Globalization::{
        CompareStringEx, CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, NORM_IGNORESYMBOLS,
    };
    let loc: Vec<u16> = locale.encode_utf16().chain(Some(0)).collect();
    let aw: Vec<u16> = a.encode_utf16().collect();
    let bw: Vec<u16> = b.encode_utf16().collect();
    // NORM_IGNORESYMBOLS approximates glibc collation, where punctuation
    // carries no primary weight (".a" ties with "a"); the residual ordering
    // is then decided by strvec_posixcmp's first-byte/strcmp tie-break,
    // which reproduces glibc's interleaved ".a a .aa aa" result.
    let r = unsafe {
        CompareStringEx(
            loc.as_ptr(),
            NORM_IGNORESYMBOLS,
            aw.as_ptr(),
            aw.len() as i32,
            bw.as_ptr(),
            bw.len() as i32,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    match r {
        CSTR_LESS_THAN => Some(std::cmp::Ordering::Less),
        CSTR_EQUAL => Some(std::cmp::Ordering::Equal),
        CSTR_GREATER_THAN => Some(std::cmp::Ordering::Greater),
        _ => None,
    }
}

#[cfg(unix)]
pub(super) fn platform_collate(a: &str, b: &str, locale: &str) -> Option<std::cmp::Ordering> {
    use std::ffi::CString;
    use std::sync::Mutex;
    // Activate LC_COLLATE once per distinct locale name; glibc compares with
    // the collation table installed by setlocale(LC_COLLATE, ...).
    static ACTIVE: Mutex<Option<String>> = Mutex::new(None);
    let mut active = ACTIVE.lock().ok()?;
    if active.as_deref() != Some(locale) {
        let cname = CString::new(locale).ok()?;
        let ok = unsafe { libc::setlocale(libc::LC_COLLATE, cname.as_ptr()) };
        if ok.is_null() {
            return None;
        }
        *active = Some(locale.to_string());
    }
    drop(active);
    let ca = CString::new(a).ok()?;
    let cb = CString::new(b).ok()?;
    let r = unsafe { libc::strcoll(ca.as_ptr(), cb.as_ptr()) };
    Some(r.cmp(&0))
}

#[cfg(not(any(windows, unix)))]
pub(super) fn platform_collate(_a: &str, _b: &str, _locale: &str) -> Option<std::cmp::Ordering> {
    None
}
