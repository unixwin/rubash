//! Fail-first pins for the read-builtin performance dossier (no issue
//! number yet; rename to `issueNNNN_...` when one is filed).
//!
//! Measured on rubash 1.5.8 (`335bd26`, release + LTO) against GNU bash
//! 5.3.20 built from source, C and C.UTF-8 locales:
//!
//! - H1 `slurped_record_eof_no_delimiter` resolved the locale once PER
//!   CHARACTER (four locale-variable reads through the session overlay
//!   and getenv each time): one 1 MiB `read -d ''` record was 23-29x
//!   slower than GNU, 97% of its instructions in `locale_name`.
//! - H2 `read x < regular-file` slurped the WHOLE file to serve one
//!   record (0.28 s / 372 MB RSS for the first line of a 20 MB file;
//!   GNU: 3 ms / 11 MB — read.def:738 zreadc + read.def:940 zsyncfd).
//! - H4 `read_function_stdin` cloned the whole remaining FUNCTION_STDIN
//!   mirror and collected `char_indices()` of it on EVERY record, so a
//!   builtin-fed pipeline or a herestring/heredoc-fed loop was O(S^2):
//!   16,000 records took 7.3 s (GNU 0.2 s).
//! - H9 a record ending on an unescaped backslash at EOF made the
//!   line-continuation step re-read a slurp transport forever (hang);
//!   GNU returns `rc=1` with the backslash dropped.
//! - H5 (three locale resolutions per `read`, now one) is an
//!   instruction-count fix with no allocation signature (232 vs 227
//!   allocations per record), so it has no pin here; the dossier
//!   records its callgrind numbers instead.
//!
//! The default build carries the address-space pin (deterministic: the
//! slurp cannot fit under the limit, the record reader needs a few KiB)
//! and a growth-ratio pin. The allocation pins need
//! `--features alloc-counter` (the rubash#2812 facility), the same split
//! as the rubash#4334 pins.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rubash")
}

fn scratch_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rubash-read-perf-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_in(dir: &std::path::Path, script: &str) -> std::process::Output {
    Command::new(bin())
        .current_dir(dir)
        .env("LC_ALL", "C")
        .args(["-c", script])
        .output()
        .expect("run rubash binary")
}

/// H2: a sparse 2 GiB file whose first bytes are a short record. GNU
/// reads one 4096-byte buffer and rewinds; the slurp tried to allocate
/// the whole file. Under a 1.5 GB address-space limit (the 512 MiB
/// main-thread stack fits) the slurp aborts with an allocation failure,
/// so this fails on the unpatched binary deterministically, on any host.
#[cfg(target_os = "linux")]
#[test]
fn read_from_huge_regular_file_reads_only_the_record() {
    let dir = scratch_dir("sparse");
    let path = dir.join("sparse.dat");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&path).expect("create sparse file");
        file.write_all(b"first line\nsecond\n").unwrap();
        file.set_len(2 * 1024 * 1024 * 1024)
            .expect("extend sparse file");
    }
    let script = "IFS= read -r a < sparse.dat; echo \"rc=$? [$a]\"; \
                  IFS= read -r -d '' b < sparse.dat; printf 'rc=%s [%s]\\n' $? \"$b\"; \
                  read -r -n4 c < sparse.dat; echo \"rc=$? [$c]\"";
    let out = Command::new("/bin/sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .args([
            "-c",
            "ulimit -v 1500000 && exec \"$0\" -c \"$1\"",
            bin(),
            script,
        ])
        .output()
        .expect("run rubash under ulimit -v");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "read of a short record from a 2 GiB sparse file must not need \
         the whole file in memory: status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    // GNU bash 5.3.20 prints exactly this (the -d '' record ends at the
    // first NUL of the sparse hole, its trailing newline kept by IFS=).
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "rc=0 [first line]\nrc=0 [first line\nsecond\n]\nrc=0 [firs]\n"
    );
}

/// H2 semantics guard (passes before and after): every `read < file`
/// is a fresh open, so both reads see the first line; a compound
/// redirect shares one offset; the record reader's rewind leaves the
/// rest of the file to the next consumer.
#[test]
fn file_redirect_offsets_match_gnu() {
    let dir = scratch_dir("offsets");
    std::fs::write(dir.join("f"), b"1\n2\n3\n").unwrap();
    let out = run_in(
        &dir,
        "read a < f; read b < f; echo \"$a$b\"; \
         { read c; cat; } < f; \
         exec 3<f; read -u3 d; read e <&3; echo \"$d$e\"",
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "11\n2\n3\n12\n");
}

/// H9 (hang): a record that ENDS on an unescaped backslash (no newline
/// after it) must not loop. The line-continuation step asked the slurp
/// transports for "the next line", and a fresh open / re-slurp served the
/// same record forever (100% CPU). GNU 5.3.20 backs over the trailing
/// backslash and returns status 1 at once (read.def:767, :885-891, :949).
#[test]
fn trailing_backslash_at_eof_does_not_loop() {
    let dir = scratch_dir("backslash");
    std::fs::write(dir.join("f"), b"abc\\").unwrap();
    for script in [
        "read v < f; printf 'rc=%s <%s>\\n' $? \"$v\"",
        "read v <<< 'abc\\'; printf 'rc=%s <%s>\\n' $? \"$v\"",
        "read v <<'EOF'\nabc\\\nEOF\nprintf 'rc=%s <%s>\\n' $? \"$v\"",
    ] {
        let mut child = Command::new(bin())
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .args(["-c", script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn rubash");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll rubash") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(
            status.is_some(),
            "`{script}` did not finish within 20 s (trailing backslash at EOF loops)"
        );
        let mut out = String::new();
        use std::io::Read;
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out, "rc=1 <abc>\n", "script: {script}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// H4 growth pin: records served from the in-process pipeline mirror
/// must cost O(record), so 4x the records must take ~4x the time, not
/// ~16x. Uses the min of three runs per size and a wide margin (8x);
/// the unpatched binary measures 11-16x here. The feeder writes one
/// record per `printf` call, so the timing measures the read side, not
/// a single printf call's own output buffering.
#[test]
fn builtin_fed_pipeline_read_grows_linearly() {
    fn best_of(n: usize) -> f64 {
        let script = format!(
            "for ((i=1;i<={n};i++)); do printf 'record-%06d/with some payload\\0' \"$i\"; done | \
             {{ c=0; while IFS= read -r -d '' x; do c=$((c+1)); done; echo $c; }}"
        );
        (0..3)
            .map(|_| {
                let start = std::time::Instant::now();
                let out = Command::new(bin())
                    .env("LC_ALL", "C")
                    .args(["-c", &script])
                    .output()
                    .expect("run rubash binary");
                let elapsed = start.elapsed().as_secs_f64();
                assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{n}\n"));
                elapsed
            })
            .fold(f64::INFINITY, f64::min)
    }
    let small = best_of(1_500);
    let large = best_of(6_000);
    assert!(
        large < small * 8.0,
        "4x the records took {:.1}x the time ({small:.3}s -> {large:.3}s): \
         the FUNCTION_STDIN serve is not O(record)",
        large / small
    );
}

/// H4 window-gate semantics guard (passes before and after; outputs are
/// GNU bash 5.3.20's): the byte-domain serve must still engage for a
/// record whose own units need it, in both locale families.
#[test]
fn pipeline_mirror_byte_domain_cases_match_gnu() {
    // (locale, script, GNU 5.3.20 stdout bytes). The pipeline runs the
    // loop in a subshell, so the trailing `{%s}` sees an unset `v` in
    // GNU and rubash alike.
    let cases: &[(&str, &str, &[u8])] = &[
        (
            "C",
            "printf 'a\\303\\251 b' | while IFS= read -r -n1 c; do printf '<%s>' \"$c\"; done",
            b"<a><\xc3><\xa9>< ><b>",
        ),
        (
            "C.UTF-8",
            "printf 'a\u{e9} b' | while IFS= read -r -n1 c; do printf '<%s>' \"$c\"; done",
            "<a><\u{e9}>< ><b>".as_bytes(),
        ),
        (
            // GNU keys `-d é` on its first byte (read.def:385): the
            // second record starts with the character's tail byte.
            "C.UTF-8",
            "printf 'x\u{e9}y\u{e9}z' | while IFS= read -r -d \u{e9} v; do printf '[%s]' \"$v\"; done; printf '{%s}' \"$v\"",
            b"[x][\xa9y]{}",
        ),
        (
            "C",
            "printf 'a\\\\:b:c' | while read -d : v; do printf '[%s]' \"$v\"; done; printf '{%s}' \"$v\"",
            b"[a:b]{}",
        ),
    ];
    for (locale, script, want) in cases {
        let out = Command::new(bin())
            .env("LC_ALL", locale)
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert_eq!(out.stdout, want.to_vec(), "LC_ALL={locale} script={script}");
    }
}

#[cfg(not(feature = "alloc-counter"))]
#[test]
fn read_perf_alloc_pins_need_the_alloc_counter_feature() {
    // Presence pin: the allocation assertions below run only with
    // `--features alloc-counter`; keep a smoke of the shapes they drive.
    let out = Command::new(bin())
        .env("LC_ALL", "C")
        .args([
            "-c",
            "printf -v big '%0512d' 0; IFS= read -r -d '' x <<< \"$big\"; \
             printf 'a\\0b\\0' | { IFS= read -r -d '' p; IFS= read -r -d '' q; echo ${#x} $p $q; }",
        ])
        .output()
        .expect("run rubash binary");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "513 a b\n");
}

#[cfg(feature = "alloc-counter")]
mod alloc_counter_enabled {
    use super::*;

    fn stats_for(dir: Option<&std::path::Path>, script: &str) -> (u64, u64) {
        let mut cmd = Command::new(bin());
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        let output = cmd
            .env("RUBASH_ALLOC_STATS", "1")
            .env("LC_ALL", "C")
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert!(output.status.success(), "rubash failed: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let field = |key: &str| -> u64 {
            stderr
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
                .unwrap_or_else(|| panic!("no {key} in stats output: {stderr}"))
        };
        (field("alloc_count"), field("alloc_bytes"))
    }

    /// H1: a 256 KiB slurped record (herestring) must not allocate per
    /// character. Unpatched: every character resolved the locale
    /// (String-returning env reads, a lowercase copy) — millions of
    /// allocations; patched: a handful per record.
    #[test]
    fn long_slurped_record_allocations_do_not_scale_per_character() {
        let setup = "printf -v big '%0262144d' 0";
        let (base, _) = stats_for(None, &format!("{setup}; : <<< \"$big\""));
        for read in [
            "IFS= read -r -d '' x <<< \"$big\"",
            "IFS= read -r x <<< \"$big\"",
            "read -r a b <<< \"$big\"",
        ] {
            // `; :` — a record that reaches EOF without its delimiter
            // fails the builtin (read.def:949); only allocations count.
            let (probe, _) = stats_for(None, &format!("{setup}; {read}; :"));
            assert!(
                probe < base + 20_000,
                "`{read}` over a 256 KiB record allocated {} times more than \
                 the herestring alone (base={base}): the record walk is \
                 doing per-character work that allocates",
                probe.saturating_sub(base)
            );
        }
    }

    /// H2: the first record of a 4 MiB file must not cost the file.
    #[test]
    fn first_record_of_large_file_allocates_like_a_small_file() {
        let dir = scratch_dir("alloc-file");
        let line = b"0123456789abcdef0123456789abcdef0123456789abcdef012345678\n";
        let mut big = Vec::with_capacity(4 << 20);
        while big.len() < 4 << 20 {
            big.extend_from_slice(line);
        }
        std::fs::write(dir.join("big"), &big).unwrap();
        std::fs::write(dir.join("small"), line).unwrap();
        let (_, small) = stats_for(Some(&dir), "IFS= read -r x < small; : \"$x\"");
        let (_, large) = stats_for(Some(&dir), "IFS= read -r x < big; : \"$x\"");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            large < small + 256 * 1024,
            "reading one line of a 4 MiB file allocated {} bytes more than \
             reading the same line from a one-line file",
            large.saturating_sub(small)
        );
    }

    /// H4: allocation BYTES of the mirror serve must grow linearly with
    /// the record count (unpatched: each record copied the remaining
    /// stream and a 16-byte-per-char index of it — quadratic).
    #[test]
    fn pipeline_mirror_read_allocation_bytes_grow_linearly() {
        let delta = |n: usize| -> u64 {
            let produce = format!("printf 'record-%06d/with some payload\\0' {{1..{n}}}");
            let (_, idle) = stats_for(None, &format!("{produce} | :"));
            let (_, read) = stats_for(
                None,
                &format!("{produce} | while IFS= read -r -d '' x; do :; done"),
            );
            read.saturating_sub(idle)
        };
        let small = delta(1_000);
        let large = delta(4_000);
        assert!(
            large < small * 6,
            "4x the records allocated {:.1}x the bytes ({small} -> {large})",
            large as f64 / small as f64
        );
    }
}
