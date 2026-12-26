use super::{
    active_locale_name, ansi_lex_locale_name, decimal_point, is_utf8, is_utf8_locale_name,
    locale_name, strcoll, strcoll_posixcmp, sync_process_locale, with_ansi_lex_locale,
    ShellLocaleGuard,
};
use std::cmp::Ordering;
use std::sync::{Arc, Barrier, Mutex};

static LOCALE_ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

fn write_test_catalog(path: &std::path::Path, message: &str, translation: &str) {
    write_test_catalog_with_endian(path, message, translation, true);
}

fn write_test_catalog_with_endian(
    path: &std::path::Path,
    message: &str,
    translation: &str,
    little_endian: bool,
) {
    let original_table = 28usize;
    let translation_table = original_table + 8;
    let strings_start = translation_table + 8;
    let original_offset = strings_start;
    let translation_offset = original_offset + message.len() + 1;
    let mut bytes = Vec::new();
    let mut push_u32 = |value: u32| {
        if little_endian {
            bytes.extend_from_slice(&value.to_le_bytes());
        } else {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
    };
    push_u32(0x9504_12de);
    push_u32(0);
    push_u32(1);
    push_u32(original_table as u32);
    push_u32(translation_table as u32);
    push_u32(0);
    push_u32(0);
    push_u32(message.len() as u32);
    push_u32(original_offset as u32);
    push_u32(translation.len() as u32);
    push_u32(translation_offset as u32);
    bytes.extend_from_slice(message.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(translation.as_bytes());
    bytes.push(0);
    std::fs::write(path, bytes).expect("write test catalog");
}

#[test]
fn message_catalog_cache_invalidates_when_file_length_changes() {
    let root = std::env::temp_dir().join(format!(
        "rubash-locale-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    ));
    let directory = root.join("en_US.UTF-8").join("LC_MESSAGES");
    std::fs::create_dir_all(&directory).expect("create test catalog directory");
    let path = directory.join("demo.mo");
    write_test_catalog(&path, "hello", "a");
    assert_eq!(
        super::lookup_message_catalog("hello", "en_US.UTF-8", "demo", root.to_str().unwrap()),
        Some("a".to_string())
    );
    write_test_catalog(&path, "hello", "longer");
    assert_eq!(
        super::lookup_message_catalog("hello", "en_US.UTF-8", "demo", root.to_str().unwrap()),
        Some("longer".to_string())
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn message_catalog_accepts_big_endian_files() {
    let root = std::env::temp_dir().join(format!(
        "rubash-locale-big-endian-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    ));
    let directory = root.join("en_US.UTF-8").join("LC_MESSAGES");
    std::fs::create_dir_all(&directory).expect("create test catalog directory");
    let path = directory.join("demo.mo");
    write_test_catalog_with_endian(&path, "hello", "bonjour", false);
    assert_eq!(
        super::lookup_message_catalog("hello", "en_US.UTF-8", "demo", root.to_str().unwrap()),
        Some("bonjour".to_string())
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn malformed_message_catalog_is_ignored() {
    let root = std::env::temp_dir().join(format!(
        "rubash-locale-malformed-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    ));
    let directory = root.join("en_US.UTF-8").join("LC_MESSAGES");
    std::fs::create_dir_all(&directory).expect("create test catalog directory");
    let path = directory.join("demo.mo");
    let mut bytes = vec![0u8; 36];
    bytes[..4].copy_from_slice(&0x9504_12deu32.to_le_bytes());
    bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&28u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&36u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&5u32.to_le_bytes());
    bytes[32..36].copy_from_slice(&36u32.to_le_bytes());
    std::fs::write(&path, bytes).expect("write malformed catalog");
    assert_eq!(
        super::lookup_message_catalog("hello", "en_US.UTF-8", "demo", root.to_str().unwrap()),
        None
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn untranslated_locale_quote_keeps_shell_active_text() {
    let mut vars = std::collections::HashMap::new();
    vars.insert("LC_MESSAGES".to_string(), "C".to_string());
    vars.insert("TEXTDOMAIN".to_string(), "demo".to_string());
    vars.insert("TEXTDOMAINDIR".to_string(), "/missing".to_string());
    assert_eq!(
        super::translate_dollar_double_quotes("$\"a$b\"", &vars).as_ref(),
        "\"a$b\""
    );
}

fn locale_env_snapshot() -> Vec<(&'static str, Option<std::ffi::OsString>)> {
    super::LOCALE_VAR_NAMES
        .iter()
        .map(|name| (*name, std::env::var_os(name)))
        .collect()
}

#[test]
fn c_locale_collate_is_bytewise() {
    let _lock = LOCALE_ENV_TEST_LOCK.lock().unwrap();
    // With no locale vars the collate category is C: strcmp order.
    let saved = std::env::var("LC_ALL").ok();
    std::env::remove_var("LC_ALL");
    std::env::remove_var("LC_COLLATE");
    std::env::remove_var("LANG");
    assert_eq!(strcoll("B", "a"), Ordering::Less); // 0x42 < 0x61
    assert_eq!(strcoll_posixcmp(".a", "a"), Ordering::Less);
    if let Some(v) = saved {
        std::env::set_var("LC_ALL", v);
    }
}

#[test]
fn ansi_lex_locale_override_restores_outer_pin() {
    // Unpinned: the decoder locale is the live environment's.
    assert_eq!(ansi_lex_locale_name(), locale_name());
    with_ansi_lex_locale("C", || {
        assert_eq!(ansi_lex_locale_name(), "C");
        with_ansi_lex_locale("en_US.UTF-8", || {
            assert_eq!(ansi_lex_locale_name(), "en_US.UTF-8");
        });
        // The inner pin's exit restores the outer pin, not a clear.
        assert_eq!(ansi_lex_locale_name(), "C");
    });
    assert_eq!(ansi_lex_locale_name(), locale_name());
}

#[test]
fn shell_locale_guard_restores_outer_guard() {
    let mut outer_vars = std::collections::HashMap::new();
    outer_vars.insert("LC_ALL".to_string(), "C".to_string());
    let mut inner_vars = std::collections::HashMap::new();
    inner_vars.insert("LC_ALL".to_string(), "en_US.UTF-8".to_string());
    assert_eq!(active_locale_name(), locale_name());
    {
        let _outer = ShellLocaleGuard::new(&outer_vars);
        assert_eq!(active_locale_name(), "C");
        {
            let _inner = ShellLocaleGuard::new(&inner_vars);
            assert_eq!(active_locale_name(), "en_US.UTF-8");
        }
        // The inner guard's exit restores the outer guard's locale.
        assert_eq!(active_locale_name(), "C");
    }
    assert_eq!(active_locale_name(), locale_name());
}

#[test]
fn sync_process_locale_is_thread_isolated_and_does_not_write_process_env() {
    let _lock = LOCALE_ENV_TEST_LOCK.lock().unwrap();
    if !super::utf8_locale_active("en_US.UTF-8") {
        eprintln!("skip: en_US.UTF-8 cannot be activated on this host");
        return;
    }
    let host = super::host_collate_name("en_US.UTF-8").expect("en_US is not C/POSIX");
    if super::platform_collate(".a", "a", &host) != Some(Ordering::Equal) {
        eprintln!("skip: en_US.UTF-8 collation is unavailable on this host");
        return;
    }

    let before = locale_env_snapshot();
    let barrier = Arc::new(Barrier::new(2));
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    let cases: [(&str, Vec<(&str, &str)>, bool, Ordering, char); 2] = [
        ("C", vec![("LC_ALL", "C")], false, Ordering::Less, '.'),
        (
            "en_US.UTF-8",
            vec![
                ("LC_CTYPE", "en_US.UTF-8"),
                ("LC_COLLATE", "en_US.UTF-8"),
                ("LC_NUMERIC", "de_DE.UTF-8"),
                ("LANG", "C"),
            ],
            true,
            Ordering::Equal,
            ',',
        ),
    ];
    let mut handles = Vec::new();
    for (locale, assignments, expected_utf8, expected_collation, expected_decimal) in cases {
        let barrier = Arc::clone(&barrier);
        let before_thread = before.clone();
        handles.push(std::thread::spawn(move || {
            let mut vars = std::collections::HashMap::new();
            for (name, value) in assignments {
                vars.insert(name.to_string(), value.to_string());
            }
            sync_process_locale(&vars);
            barrier.wait();
            for _ in 0..100 {
                assert_eq!(locale_name(), locale);
                assert_eq!(is_utf8(), expected_utf8);
                assert_eq!(decimal_point(), expected_decimal);
                assert_eq!(strcoll(".a", "a"), expected_collation);
            }
            assert_eq!(locale_env_snapshot(), before_thread);
        }));
    }
    for handle in handles {
        handle.join().expect("locale isolation worker panicked");
    }
    assert_eq!(locale_env_snapshot(), before);
}

#[test]
fn shell_locale_guard_table_overlay_precedes_synced_table() {
    std::thread::spawn(|| {
        let mut synced = std::collections::HashMap::new();
        synced.insert("LC_ALL".to_string(), "en_US.UTF-8".to_string());
        sync_process_locale(&synced);
        assert_eq!(locale_name(), "en_US.UTF-8");

        let mut guard_vars = std::collections::HashMap::new();
        guard_vars.insert("LC_CTYPE".to_string(), "C".to_string());
        guard_vars.insert("LANG".to_string(), "C".to_string());
        {
            let _guard = ShellLocaleGuard::new(&guard_vars);
            // LC_ALL is absent in the guard's complete variable-table
            // overlay: it must not fall through to the synced table's
            // en_US.UTF-8 slot.
            assert_eq!(locale_name(), "C");
        }
        assert_eq!(locale_name(), "en_US.UTF-8");
    })
    .join()
    .expect("guard overlay worker panicked");
}

#[test]
fn synced_thread_locale_tracks_assignment_funnel_updates() {
    std::thread::spawn(|| {
        let mut vars = std::collections::HashMap::new();
        vars.insert("LC_ALL".to_string(), "C".to_string());
        sync_process_locale(&vars);
        assert_eq!(locale_name(), "C");

        super::update_synced_thread_locale_var("LC_ALL", Some("en_US.UTF-8"));
        assert_eq!(locale_name(), "en_US.UTF-8");
        super::update_synced_thread_locale_var("LC_ALL", None);
        // The unset slot is authoritative: no stale process-environment
        // LC_ALL may resurrect after the funnel update.
        assert_eq!(locale_name(), "");
    })
    .join()
    .expect("thread locale update worker panicked");
}

#[test]
fn executor_drop_clears_synced_thread_locale() {
    std::thread::spawn(|| {
        const MARKER: &str = "rubash-locale-drop-marker";
        {
            let _executor = crate::executor::Executor::new();
            let mut vars = std::collections::HashMap::new();
            vars.insert("LC_ALL".to_string(), MARKER.to_string());
            sync_process_locale(&vars);
            assert_eq!(super::read_effective_locale_var("LC_ALL"), MARKER);
        }
        assert_eq!(
            super::read_effective_locale_var("LC_ALL"),
            std::env::var("LC_ALL").unwrap_or_default()
        );
        assert_ne!(super::read_effective_locale_var("LC_ALL"), MARKER);
    })
    .join()
    .expect("executor drop worker panicked");
}

#[test]
fn comsub_child_drop_restores_parent_synced_thread_locale() {
    std::thread::spawn(|| {
        fn run(executor: &mut crate::executor::Executor, source: &str) {
            let tokens = crate::lexer::tokenize(source);
            let ast = crate::parser::parse(&tokens);
            executor
                .execute_ast(&ast)
                .unwrap_or_else(|error| panic!("{source}: {error:?}"));
        }
        fn assert_parent_locale() {
            let table = super::snapshot_synced_thread_locale()
                .expect("parent synchronized locale table was erased");
            let lc_all = super::locale_var_index("LC_ALL").expect("LC_ALL slot");
            assert_eq!(table[lc_all].as_deref(), Some("C"));
            assert_eq!(locale_name(), "C");
            assert!(!is_utf8());
        }

        let mut executor = crate::executor::Executor::new();
        run(&mut executor, "export LC_ALL=C");
        assert_parent_locale();

        run(&mut executor, "x=$(echo hi)");
        assert_parent_locale();

        run(&mut executor, "x=$(export LC_ALL=en_US.UTF-8; echo hi)");
        assert_parent_locale();
    })
    .join()
    .expect("comsub locale worker panicked");
}

/// rubash#4228: when an `Executor` (or a `ShellLocaleGuard` / custom
/// teardown hook) lives inside a `thread_local!`, Rust's `LocalKey`
/// destructor order at thread exit is unspecified. If `THREAD_LOCALE_VARS`
/// or `SHELL_LOCALE_*_OVERRIDE` is destroyed before `Executor::drop` (or
/// `ShellLocaleGuard::drop`), calling `LocalKey::with` inside `Drop` panics
/// with `AccessError` and aborts the process (`0xc0000409` on Windows).
/// Exercise both TLS initialization orders on fresh threads.
#[test]
fn executor_and_locale_guards_drop_cleanly_during_tls_teardown_in_both_orders() {
    use std::cell::RefCell;

    struct TeardownProbe {
        executor: Option<crate::executor::Executor>,
        guard: Option<ShellLocaleGuard>,
        ansi_guard: Option<super::AnsiLexLocaleGuard>,
    }

    impl Drop for TeardownProbe {
        fn drop(&mut self) {
            // Drop guards and executor explicitly while also exercising
            // locale read/sync/restore helpers during TLS teardown.
            drop(self.ansi_guard.take());
            drop(self.guard.take());
            drop(self.executor.take());
            let mut vars = std::collections::HashMap::new();
            vars.insert("LC_ALL".to_string(), "C".to_string());
            sync_process_locale(&vars);
            super::update_synced_thread_locale_var("LC_ALL", Some("en_US.UTF-8"));
            let snap = super::snapshot_synced_thread_locale();
            let _ = locale_name();
            let _ = active_locale_name();
            let _ = super::active_numeric_locale_name();
            let _ = ansi_lex_locale_name();
            super::restore_synced_thread_locale(snap);
        }
    }

    thread_local! {
        static TLS_BEFORE_LOCALE: RefCell<Option<TeardownProbe>> = const { RefCell::new(None) };
        static TLS_AFTER_LOCALE: RefCell<Option<TeardownProbe>> = const { RefCell::new(None) };
    }

    // Order A: user TLS initialized BEFORE `THREAD_LOCALE_VARS` is touched.
    std::thread::spawn(|| {
        TLS_BEFORE_LOCALE.with(|slot| {
            // Touch the TLS cell before any locale TLS is initialized on this thread.
            *slot.borrow_mut() = None;
        });
        let executor = crate::executor::Executor::new();
        let mut vars = std::collections::HashMap::new();
        vars.insert("LC_ALL".to_string(), "C".to_string());
        sync_process_locale(&vars);
        let guard = ShellLocaleGuard::new(&vars);
        let ansi_guard = super::AnsiLexLocaleGuard::new("C");
        TLS_BEFORE_LOCALE.with(|slot| {
            *slot.borrow_mut() = Some(TeardownProbe {
                executor: Some(executor),
                guard: Some(guard),
                ansi_guard: Some(ansi_guard),
            });
        });
    })
    .join()
    .expect("TLS teardown order A (user TLS before THREAD_LOCALE_VARS) panicked");

    // Order B: `THREAD_LOCALE_VARS` initialized BEFORE user TLS is touched.
    std::thread::spawn(|| {
        let mut vars = std::collections::HashMap::new();
        vars.insert("LC_ALL".to_string(), "C".to_string());
        sync_process_locale(&vars);
        let executor = crate::executor::Executor::new();
        let guard = ShellLocaleGuard::new(&vars);
        let ansi_guard = super::AnsiLexLocaleGuard::new("C");
        TLS_AFTER_LOCALE.with(|slot| {
            *slot.borrow_mut() = Some(TeardownProbe {
                executor: Some(executor),
                guard: Some(guard),
                ansi_guard: Some(ansi_guard),
            });
        });
    })
    .join()
    .expect("TLS teardown order B (THREAD_LOCALE_VARS before user TLS) panicked");
}

/// rubash#681 slice b: the hoisted sort must match the per-comparison
/// comparator exactly (byte order under C collation, host collation
/// otherwise) — forward and reverse, on collation-tricky data.
#[test]
fn sort_collated_matches_per_comparison_sort() {
    let data = vec![
        ".a".to_string(),
        "a".to_string(),
        ".aa".to_string(),
        "aa".to_string(),
        "B".to_string(),
        "a".to_string(),
        "".to_string(),
        "z".to_string(),
    ];
    let mut hoisted = data.clone();
    super::sort_collated(&mut hoisted);
    let mut reference = data.clone();
    reference.sort_by(|a, b| strcoll_posixcmp(a, b));
    assert_eq!(hoisted, reference);
    let mut hoisted_rev = data.clone();
    super::sort_collated_reverse(&mut hoisted_rev);
    let mut reference_rev = data;
    reference_rev.sort_by(|a, b| strcoll_posixcmp(b, a));
    assert_eq!(hoisted_rev, reference_rev);
}

#[cfg(windows)]
#[test]
fn utf8_locale_collate_interleaves_punctuation() {
    let _lock = LOCALE_ENV_TEST_LOCK.lock().unwrap();
    // glibc en_US.UTF-8 ignores punctuation at the primary weight:
    // ".a" ties "a" and the posixcmp first-byte break orders it first.
    std::env::set_var("LC_ALL", "en_US.UTF-8");
    assert_eq!(strcoll(".a", "a"), Ordering::Equal);
    assert_eq!(strcoll_posixcmp(".a", "a"), Ordering::Less);
    assert_eq!(strcoll_posixcmp("a", ".aa"), Ordering::Less);
    assert_eq!(strcoll_posixcmp("!x", "-x"), Ordering::Less);
    assert_eq!(strcoll_posixcmp("-x", "[x]"), Ordering::Less);
    assert_eq!(strcoll_posixcmp("[x]", "_x"), Ordering::Less);
    assert_eq!(strcoll_posixcmp("_x", "x"), Ordering::Less);
    std::env::remove_var("LC_ALL");
}

#[test]
fn utf8_charset_names_are_recognized_case_insensitively() {
    assert!(is_utf8_locale_name("en_US.UTF-8"));
    assert!(is_utf8_locale_name("C.UTF-8"));
    assert!(is_utf8_locale_name("C.utf8"));
}

#[test]
fn decode_to_visible_text_restores_data_carriers() {
    // The lexer encodes quote/backslash/dollar/backtick data as C0
    // carriers; the decoder must render the source characters.
    assert_eq!(super::decode_to_visible_text("a\u{17}b"), "a'b");
    assert_eq!(super::decode_to_visible_text("a\u{18}b"), "a\"b");
    assert_eq!(super::decode_to_visible_text("a\u{14}b"), "a\\b");
    assert_eq!(super::decode_to_visible_text("a\u{1f}b"), "a$b");
    assert_eq!(super::decode_to_visible_text("a\u{1a}b"), "a`b");
    assert_eq!(super::decode_to_visible_text("a\u{16}b"), "a'b");
}

#[test]
fn decode_to_visible_text_ctlesc_protects_next_char() {
    // Quoted glob chars travel as CTLESC + char (parse.y:5694-5706
    // got_escaped_character port); decode emits the protected char.
    assert_eq!(super::decode_to_visible_text("a\u{11}*b"), "a*b");
    assert_eq!(super::decode_to_visible_text("\u{11}?"), "?");
    // A trailing lone CTLESC decodes to nothing.
    assert_eq!(super::decode_to_visible_text("a\u{11}"), "a");
}

#[test]
fn decode_to_visible_text_drops_structural_markers() {
    // Word-level prefix/infix markers carry no user-visible character.
    assert_eq!(super::decode_to_visible_text("\u{1b}~/x"), "~/x");
    assert_eq!(super::decode_to_visible_text("a\u{1c} b"), "a b");
    assert_eq!(super::decode_to_visible_text("\u{1d}(a b)"), "(a b)");
    assert_eq!(super::decode_to_visible_text("a\u{13}b"), "ab");
    assert_eq!(super::decode_to_visible_text("a\u{e002}b"), "ab");
    assert_eq!(super::decode_to_visible_text("a\u{E309}b"), "ab");
    assert_eq!(super::decode_to_visible_text("a\u{3}b"), "ab");
}

#[test]
fn decode_to_visible_text_restores_pua_quote_markers() {
    assert_eq!(super::decode_to_visible_text("a\u{e010}b"), "a'b");
    assert_eq!(super::decode_to_visible_text("a\u{e011}b"), "a\"b");
    // Assignment DATA_* sentinels (registry block E301-E308; the old
    // E101-E108 codepoints were inside the BYTE_CHAR_BASE byte-char
    // range and collided with pattern byte-chars 0x01-0x08).
    assert_eq!(super::decode_to_visible_text("a\u{E301}b"), "a'b");
    assert_eq!(super::decode_to_visible_text("a\u{E302}b"), "a\"b");
    assert_eq!(super::decode_to_visible_text("a\u{E303}b"), "a`b");
    assert_eq!(super::decode_to_visible_text("a\u{E304}b"), "a\"b");
    assert_eq!(super::decode_to_visible_text("a\u{E305}b"), "a'b");
    assert_eq!(super::decode_to_visible_text("a\u{E306}b"), "a\\b");
    assert_eq!(super::decode_to_visible_text("a\u{E307}b"), "a'b");
    assert_eq!(super::decode_to_visible_text("a\u{E308}b"), "a\\b");
    // Old DATA_* codepoints are plain byte-chars now: E101 = byte 0x01.
    assert_eq!(super::decode_to_visible_text("a\u{e101}b"), "a\u{1}b");
}

#[test]
fn decode_to_visible_text_drops_quoted_expansion_site() {
    // rubash#3433: a bare QUOTED_EXPANSION_SITE (U+E31B) is protocol —
    // the walkers consume it on sight, so the only text that still
    // carries it at a decode boundary is a diagnostic word recorded
    // pre-walk (bad_substitution_display) — and the decoder drops it,
    // the same treatment as the sibling U+E31A marker.
    // The site char is spelled via the registry const: the marker
    // lint forbids raw U+E31B literals outside markers.rs.
    let site = crate::executor::markers::QUOTED_EXPANSION_SITE;
    assert_eq!(super::decode_to_visible_text(&format!("a{site}b")), "ab");
    assert_eq!(
        super::decode_to_visible_text(&format!("a{site}${{-x}}")),
        "a${-x}"
    );
    // An E400-escaped occurrence is user data (push_literal_char) and
    // must still round-trip: the E400 arm above restores it before the
    // drop arm can see it.
    assert_eq!(
        super::decode_to_visible_text(&format!("a\u{E400}{site}b")),
        format!("a{site}b")
    );
}

#[test]
fn decode_to_visible_text_decodes_raw_byte_pairs_last() {
    // U+E000 + U+E0xx pair -> raw byte xx. The payload byte must not be
    // re-interpreted as a carrier: byte 0x11 (CTLESC) decodes to the
    // literal char U+0011 in output, it does not eat the next char.
    assert_eq!(
        super::decode_to_visible_text("a\u{e000}\u{e012}b"),
        "a\u{11}b"
    );
    // Byte 0x41 = 'A'.
    assert_eq!(super::decode_to_visible_text("\u{e000}\u{e042}"), "A");
    // E400 + c = literal-char escape for user data that would
    // otherwise alias a registry marker
    // (markers::push_literal_char). The char decodes verbatim and the
    // escape is consumed — including payload-range chars like E0A0,
    // which an E000 prefix could never carry unambiguously.
    assert_eq!(
        super::decode_to_visible_text("\u{e400}\u{E314}X"),
        "\u{E314}X"
    );
    assert_eq!(
        super::decode_to_visible_text("a\u{e400}\u{E0A0}b"),
        "a\u{E0A0}b"
    );
    assert_eq!(
        super::decode_to_visible_text("a\u{e400}\u{e000}b"),
        "a\u{e000}b"
    );
    // Conditional-pattern byte-chars: U+E100+byte.
    assert_eq!(super::decode_to_visible_text("x\u{e141}y"), "xAy");
}

#[test]
fn decode_to_visible_text_leaves_plain_text_untouched() {
    assert_eq!(
        super::decode_to_visible_text("echo hello world"),
        "echo hello world"
    );
    assert_eq!(super::decode_to_visible_text(""), "");
}

#[test]
fn single_byte_and_default_locale_names_are_not_utf8() {
    for name in [
        "C",
        "POSIX",
        "ru_RU.CP1251",
        "en_US.ISO-8859-1",
        "de_DE@euro",
        "",
    ] {
        assert!(!is_utf8_locale_name(name), "{name}");
    }
}

#[test]
fn multibyte_char_offsets_walk_invalid_bytes_one_at_a_time() {
    // Empty and plain ASCII: one offset per byte.
    assert_eq!(super::multibyte_char_offsets(b""), vec![0]);
    assert_eq!(super::multibyte_char_offsets(b"abc"), vec![0, 1, 2, 3]);
    // A valid multibyte sequence is a single character.
    assert_eq!(super::multibyte_char_offsets(b"\xc3\xa9"), vec![0, 2]);
    assert_eq!(super::multibyte_char_offsets(b"\xe2\x82\xac"), vec![0, 3]);
    // An invalid byte is one character (ADVANCE_CHAR's mbrlen -1 path).
    assert_eq!(super::multibyte_char_offsets(&[0xff]), vec![0, 1]);
    assert_eq!(
        super::multibyte_char_offsets(&[0x61, 0xff, 0x62]),
        vec![0, 1, 2, 3]
    );
    // Truncated lead bytes are each their own invalid character.
    assert_eq!(super::multibyte_char_offsets(&[0xe2, 0x82]), vec![0, 1, 2]);
    assert_eq!(
        super::multibyte_char_offsets(&[0xe2, 0x82, 0xac, 0xff, 0x41]),
        vec![0, 3, 4, 5]
    );
}

/// rubash#4035: glibc's UTF-8 mbrlen accepts the pre-2003 extended
/// range (up to six bytes, U+7FFFFFFF) that Rust's `str` UTF-8
/// rejects, so `${#v}`/`${v:off:len}` count those sequences as ONE
/// character. Boundaries probed against WSL GNU Bash 5.3.20 +
/// glibc under LC_ALL=C.utf8.
#[test]
fn multibyte_char_offsets_accepts_extended_utf8_band() {
    // Four-byte forms past U+10FFFF: F4 with second >= 0x90 and the
    // F5..=F7 leads are one character.
    assert_eq!(
        super::multibyte_char_offsets(&[0xf4, 0x90, 0x80, 0x80]),
        vec![0, 4]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xf4, 0x8f, 0xbf, 0xbf]),
        vec![0, 4]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xf5, 0x80, 0x80, 0x80]),
        vec![0, 4]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xf7, 0xbf, 0xbf, 0xbf]),
        vec![0, 4]
    );
    // Five-byte F8..=FB and six-byte FC..=FD forms are one
    // character at the non-overlong boundary and above.
    assert_eq!(
        super::multibyte_char_offsets(&[0xf8, 0x88, 0x80, 0x80, 0x80]),
        vec![0, 5]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xfb, 0xbf, 0xbf, 0xbf, 0xbf]),
        vec![0, 5]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xfc, 0x84, 0x80, 0x80, 0x80, 0x80]),
        vec![0, 6]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xfd, 0xbf, 0xbf, 0xbf, 0xbf, 0xbf]),
        vec![0, 6]
    );
    // Mixed with ASCII and valid scalar characters.
    assert_eq!(
        super::multibyte_char_offsets(&[0x61, 0xf4, 0x90, 0x80, 0x80, 0x62]),
        vec![0, 1, 5, 6]
    );
    assert_eq!(super::multibyte_char_count(&[0xf4, 0x90, 0x80, 0x80]), 1);
    assert_eq!(
        super::multibyte_char_count(&[0xc3, 0xa9, 0xf8, 0x88, 0x80, 0x80, 0x80]),
        2
    );
}

#[test]
fn multibyte_char_offsets_rejects_overlong_surrogate_and_truncated() {
    // Second-byte floors: one byte below the non-overlong boundary
    // the whole sequence is invalid and counts per byte.
    for lead_floor in [
        &[0xf8, 0x87, 0xbf, 0xbf, 0xbf][..], // 5-byte below U+200000
        &[0xfc, 0x83, 0xbf, 0xbf, 0xbf, 0xbf][..], // 6-byte below U+4000000
        &[0xf0, 0x8f, 0x80, 0x80][..],       // 4-byte below U+10000
        &[0xe0, 0x9f, 0xbf][..],             // 3-byte below U+0800
    ] {
        let expected: Vec<usize> = (0..=lead_floor.len()).collect();
        assert_eq!(super::multibyte_char_offsets(lead_floor), expected);
    }
    // The surrogate band ED A0..BF is rejected per byte.
    assert_eq!(
        super::multibyte_char_offsets(&[0xed, 0xa0, 0x80]),
        vec![0, 1, 2, 3]
    );
    assert_eq!(
        super::multibyte_char_offsets(&[0xed, 0xbf, 0xbf]),
        vec![0, 1, 2, 3]
    );
    // ED 9F stays valid (U+D7FF), as do C0/C1 overlong rejects and
    // truncated extended sequences.
    assert_eq!(
        super::multibyte_char_offsets(&[0xed, 0x9f, 0xbf]),
        vec![0, 3]
    );
    assert_eq!(super::multibyte_char_offsets(&[0xc0, 0x80]), vec![0, 1, 2]);
    assert_eq!(super::multibyte_char_offsets(&[0xf4, 0x90]), vec![0, 1, 2]);
    assert_eq!(
        super::multibyte_char_offsets(&[0xf8, 0x88, 0x80]),
        vec![0, 1, 2, 3]
    );
    // A non-continuation byte ends the candidate: the lead counts
    // once and the walk resumes at the next byte.
    assert_eq!(
        super::multibyte_char_offsets(&[0xf4, 0x90, 0x41]),
        vec![0, 1, 2, 3]
    );
    assert_eq!(super::multibyte_char_count(&[0xed, 0xa0, 0x80]), 3);
    assert_eq!(super::multibyte_char_count(&[0xf8, 0x88, 0x80]), 3);
}
