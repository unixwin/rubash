use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn write_catalog(root: &Path, locale: &str, domain: &str, entries: &[(&str, &str)]) -> PathBuf {
    let directory = root.join(locale).join("LC_MESSAGES");
    fs::create_dir_all(&directory).expect("create catalog directory");

    let mut entries = entries.to_vec();
    entries.sort_by_key(|(message, _)| *message);

    let count = entries.len() as u32;
    let original_table = 28usize;
    let translation_table = original_table + entries.len() * 8;
    let strings_start = translation_table + entries.len() * 8;
    let mut strings = Vec::new();
    let mut originals = Vec::new();
    let mut translations = Vec::new();
    for (message, translation) in entries {
        let original_offset = strings_start + strings.len();
        strings.extend_from_slice(message.as_bytes());
        strings.push(0);
        originals.push((message.len() as u32, original_offset as u32));

        let translation_offset = strings_start + strings.len();
        strings.extend_from_slice(translation.as_bytes());
        strings.push(0);
        translations.push((translation.len() as u32, translation_offset as u32));
    }

    let mut bytes = Vec::with_capacity(strings_start + strings.len());
    bytes.extend_from_slice(&0x9504_12deu32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&(original_table as u32).to_le_bytes());
    bytes.extend_from_slice(&(translation_table as u32).to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for (length, offset) in originals {
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    for (length, offset) in translations {
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(&offset.to_le_bytes());
    }
    bytes.extend_from_slice(&strings);

    let path = directory.join(format!("{domain}.mo"));
    fs::write(&path, bytes).expect("write message catalog");
    path
}

fn run_script(root: &Path, script: &str) -> (String, String, Option<i32>) {
    let script_path = root.join("case.sh");
    fs::write(&script_path, script).expect("write shell script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&script_path)
        .env("LC_ALL", "")
        .env("LC_MESSAGES", "en_US.UTF-8")
        .env("LANG", "")
        .env("TEXTDOMAIN", "demo")
        .env("TEXTDOMAINDIR", root)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rubash3261-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create test root");
    root
}

#[test]
fn locale_quote_translates_command_assignment_default_and_comsub_paths() {
    let root = temp_root("paths");
    write_catalog(&root, "en_US.UTF-8", "demo", &[("hello", "bonjour")]);
    let script = "printf '<%s>\\n' $\"hello\"\n".to_string()
        + "x=\"\"\nprintf '<%s>\\n' \"${x:-$\"hello\"}\"\n"
        + "printf '<%s>\\n' \"$(printf %s $\"hello\")\"\n";
    let (stdout, stderr, status) = run_script(&root, &script);
    assert_eq!(stdout, "<bonjour>\n<bonjour>\n<bonjour>\n");
    assert_eq!(stderr, "");
    assert_eq!(status, Some(0));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn locale_quote_tracks_textdomain_updates_and_c_locale_falls_back_to_source() {
    let root = temp_root("dynamic");
    write_catalog(&root, "en_US.UTF-8", "demo", &[("hello", "bonjour")]);
    write_catalog(&root, "en_US.UTF-8", "other", &[("hello", "salut")]);
    let script = "printf '%s\\n' $\"hello\"\n".to_string()
        + "export TEXTDOMAIN=other\nprintf '%s\\n' $\"hello\"\n"
        + "TEXTDOMAIN=demo\nprintf '%s\\n' $\"hello\"\n"
        + "unset TEXTDOMAIN\nprintf '%s\\n' $\"hello\"\n"
        + "export LC_MESSAGES=C\nprintf '%s\\n' $\"hello\"\n";
    let (stdout, stderr, status) = run_script(&root, &script);
    assert_eq!(stdout, "bonjour\nsalut\nbonjour\nhello\nhello\n");
    assert_eq!(stderr, "");
    assert_eq!(status, Some(0));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn locale_quote_translation_preserves_shell_special_characters() {
    let root = temp_root("specials");
    write_catalog(
        &root,
        "en_US.UTF-8",
        "demo",
        &[
            ("quote", "a\"b"),
            ("slash", r"a\\b"),
            ("dollar", "a$b"),
            ("tick", "a`b"),
        ],
    );
    let script = "printf '<%s>\\n' $\"quote\"\n".to_string()
        + "printf '<%s>\\n' $\"slash\"\n"
        + "printf '<%s>\\n' $\"dollar\"\n"
        + "printf '<%s>\\n' $\"tick\"\n";
    let (stdout, stderr, status) = run_script(&root, &script);
    assert_eq!(stdout, "<a\"b>\n<a\\\\b>\n<a$b>\n<a`b>\n");
    assert_eq!(stderr, "");
    assert_eq!(status, Some(0));
    let _ = fs::remove_dir_all(root);
}
