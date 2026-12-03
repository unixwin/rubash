//! rubash#3261 — `$"..."` locale translation (gettext).
//!
//! GNU bash translates a locale string while its reader builds the word
//! (parse.y:5582 read_token_word, parse.y:4100 inside `${...}`) through
//! locale.c:532 locale_expand -> locale.c:427 localetrans -> dgettext,
//! re-quoting the translation as `"msgstr"` (`'msgstr'` under
//! `shopt -s noexpand_translation`). Rubash returned the msgid in every
//! locale.
//!
//! Every expectation below was measured against WSL GNU Bash 5.3.20
//! running the same script files over byte-identical catalogs (the
//! builder below writes the layout msgfmt writes; raw oracle output is
//! kept with the change's probe artifacts). The scripts use
//! `en_US.UTF-8`: on Unix the C library must be able to activate the
//! locale — GNU prints msgids otherwise — so the tests skip on a host
//! that does not have it installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const LOCALE: &str = "en_US.UTF-8";

/// A GNU .mo image without a hash table, original strings sorted — the
/// layout msgfmt writes.
fn mo_image(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut entries = entries.to_vec();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let count = entries.len() as u32;
    let originals = 28u32;
    let translations = originals + count * 8;
    let data_start = translations + count * 8;
    let mut strings = Vec::new();
    let mut tables = Vec::new();
    for (msgid, _) in &entries {
        tables.push((msgid.len() as u32, data_start + strings.len() as u32));
        strings.extend_from_slice(msgid);
        strings.push(0);
    }
    for (_, msgstr) in &entries {
        tables.push((msgstr.len() as u32, data_start + strings.len() as u32));
        strings.extend_from_slice(msgstr);
        strings.push(0);
    }
    let mut image = Vec::new();
    for word in [0x9504_12de, 0, count, originals, translations, 0, 0] {
        image.extend_from_slice(&u32::to_le_bytes(word));
    }
    for (length, offset) in tables {
        image.extend_from_slice(&length.to_le_bytes());
        image.extend_from_slice(&offset.to_le_bytes());
    }
    image.extend_from_slice(&strings);
    image
}

const HEADER: (&[u8], &[u8]) = (
    b"",
    b"Project-Id-Version: rbtest\nMIME-Version: 1.0\n\
      Content-Type: text/plain; charset=UTF-8\n\
      Content-Transfer-Encoding: 8bit\n",
);

/// The `en` catalog (found for LANG=en_US.UTF-8 through glibc's
/// en_US.UTF-8 -> ... -> en variant walk).
fn english_entries() -> Vec<(&'static [u8], &'static [u8])> {
    vec![
        HEADER,
        (b"hello", b"hallo"),
        (b"greet $name", b"gruss $name"),
        (b"quote", b"say \"hi\" now"),
        (b"sq", b"it's $name"),
        (b"esc \\\"x\\\"", b"ESC \\\"x\\\""),
        (b"line1\nline2", b"zeile1\nzeile2"),
        (b"file\0files", b"Datei\0Dateien"),
        (b"ctx\x04hello", b"WRONG"),
        (b"utf", "gr\u{f6}\u{df}e".as_bytes()),
        (b"same", b"same"),
        (b"star", b"* glob"),
        (b"spaces", b"a   b"),
        (b"cmd $(echo hi)", b"KMD $(echo hi)"),
    ]
}

/// The `de` catalog (reached only through LANGUAGE=de).
fn german_entries() -> Vec<(&'static [u8], &'static [u8])> {
    vec![HEADER, (b"hello", b"hallo-de"), (b"only-de", b"nur-de")]
}

/// Whether the C library can activate the test locale (always on
/// Windows, where no locale archive rejects a name).
fn locale_available() -> bool {
    if cfg!(windows) {
        return true;
    }
    Command::new("locale")
        .arg("-a")
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.trim().to_ascii_lowercase().replace('-', "") == "en_us.utf8")
        })
        .unwrap_or(false)
}

struct Fixture {
    dir: PathBuf,
    catalogs: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Option<Fixture> {
        if !locale_available() {
            eprintln!("skipping rubash#3261 {tag}: {LOCALE} is not installed");
            return None;
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rubash-issue3261-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let catalogs = dir.join("locale");
        for (language, entries) in [("en", english_entries()), ("de", german_entries())] {
            let messages = catalogs.join(language).join("LC_MESSAGES");
            fs::create_dir_all(&messages).unwrap();
            fs::write(messages.join("rbtest.mo"), mo_image(&entries)).unwrap();
        }
        Some(Fixture { dir, catalogs })
    }

    /// Run `script` from a file with a clean environment plus `env`.
    fn run(&self, script: &str, env: &[(&str, &str)]) -> (String, String, i32) {
        let path = self.dir.join("case.sh");
        fs::write(&path, script).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.dir)
            .env("CATALOGS", &self.catalogs)
            .current_dir(&self.dir)
            .arg(&path);
        for (name, value) in env {
            command.env(name, value);
        }
        let output = command.output().unwrap();
        (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            output.status.code().unwrap_or(-1),
        )
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.path());
    }
}

#[test]
fn word_level_strings_translate_like_gnu() {
    let Some(fixture) = Fixture::new("word") else {
        return;
    };
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         echo $\"hello\"\n\
         echo $\"missing\"\n\
         name=World\n\
         echo $\"greet $name\"\n\
         echo $\"quote\"\n\
         echo $\"esc \\\"x\\\"\"\n\
         echo $\"line1\nline2\"\n\
         echo $\"file\"\n\
         echo $\"utf\"\n\
         echo $\"same\"\n\
         echo $\"star\"\n\
         echo $\"spaces\"\n\
         echo $\"cmd $(echo hi)\"\n\
         x=$\"hello\"; echo \"x=$x\"\n\
         printf '%s\\n' $\"spaces\" \"${u:-$\"hello\"}\" ${u:-$\"hello\"}\n\
         echo pre$\"hello\"post\n",
        &[("LANG", LOCALE)],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "hallo\n\
         missing\n\
         gruss World\n\
         say hi now\n\
         ESC \"x\"\n\
         zeile1\n\
         zeile2\n\
         Datei\n\
         gr\u{f6}\u{df}e\n\
         same\n\
         * glob\n\
         a   b\n\
         KMD hi\n\
         x=hallo\n\
         a   b\n\
         hallo\n\
         hallo\n\
         prehallopost\n"
    );
}

#[test]
fn c_locales_and_missing_domains_keep_the_msgid() {
    let Some(fixture) = Fixture::new("c-locale") else {
        return;
    };
    // No locale variable at startup: the C locale.
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         echo \"none:\"$\"hello\"\n\
         LANG=C\n\
         echo \"C:\"$\"hello\"\n\
         LANG=POSIX\n\
         echo \"POSIX:\"$\"hello\"\n\
         LANG=C.UTF-8\n\
         echo \"C.UTF-8:\"$\"hello\"\n\
         LANG=en_US.UTF-8\n\
         echo \"en:\"$\"hello\"\n\
         LC_ALL=C\n\
         echo \"LC_ALL=C:\"$\"hello\"\n\
         unset LC_ALL\n\
         LC_MESSAGES=C\n\
         echo \"LC_MESSAGES=C:\"$\"hello\"\n\
         LC_MESSAGES=\n\
         echo \"LC_MESSAGES=:\"$\"hello\"\n\
         TEXTDOMAIN=\n\
         echo \"empty-domain:\"$\"hello\"\n\
         TEXTDOMAIN=nosuchdomain\n\
         echo \"no-such-domain:\"$\"hello\"\n\
         unset TEXTDOMAIN\n\
         echo \"unset-domain:\"$\"hello\"\n",
        &[],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "none:hello\n\
         C:hello\n\
         POSIX:hello\n\
         C.UTF-8:hello\n\
         en:hallo\n\
         LC_ALL=C:hello\n\
         LC_MESSAGES=C:hello\n\
         LC_MESSAGES=:hallo\n\
         empty-domain:hello\n\
         no-such-domain:hello\n\
         unset-domain:hello\n"
    );
}

#[test]
fn strings_are_translated_when_the_reader_reads_them() {
    let Some(fixture) = Fixture::new("read-time") else {
        return;
    };
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAINDIR=$CATALOGS\n\
         f() { echo \"f:\"$\"hello\"; }\n\
         g() {\n  echo \"g:\"$\"hello\"\n}\n\
         TEXTDOMAIN=rbtest; echo \"same-line:\"$\"hello\"\n\
         echo \"next-line:\"$\"hello\"\n\
         f\n\
         g\n\
         h() { echo \"h:\"$\"hello\"; }\n\
         h\n\
         unset TEXTDOMAIN; echo \"unset-same-line:\"$\"hello\"\n\
         echo \"after-unset:\"$\"hello\"\n\
         h\n\
         eval 'echo \"eval-unset:\"$\"hello\"'\n\
         TEXTDOMAIN=rbtest\n\
         eval 'echo \"eval-set:\"$\"hello\"'\n",
        &[("LANG", LOCALE)],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "same-line:hello\n\
         next-line:hallo\n\
         f:hello\n\
         g:hello\n\
         h:hallo\n\
         unset-same-line:hallo\n\
         after-unset:hello\n\
         h:hallo\n\
         eval-unset:hello\n\
         eval-set:hallo\n"
    );
}

#[test]
fn language_is_the_startup_environment_value() {
    let Some(fixture) = Fixture::new("language") else {
        return;
    };
    // glibc reads LANGUAGE with its own getenv: the inherited value wins
    // over LANG and survives in-script unset/export.
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         echo $\"hello\"\n\
         echo $\"only-de\"\n\
         echo $\"utf\"\n\
         unset LANGUAGE\n\
         echo $\"hello\"\n\
         export LANGUAGE=en\n\
         echo $\"hello\"\n",
        &[("LANG", LOCALE), ("LANGUAGE", "de")],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(stdout, "hallo-de\nnur-de\nutf\nhallo-de\nhallo-de\n");

    // ...and an in-script LANGUAGE never reaches the lookup.
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         export LANGUAGE=de\n\
         echo $\"hello\"\n\
         LANGUAGE=de\n\
         echo $\"hello\"\n",
        &[("LANG", LOCALE)],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(stdout, "hallo\nhallo\n");
}

#[test]
fn noexpand_translation_single_quotes_translations() {
    let Some(fixture) = Fixture::new("noexpand") else {
        return;
    };
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         name=World\n\
         shopt -s noexpand_translation\n\
         echo $\"greet $name\"\n\
         echo $\"sq\"\n\
         echo $\"same\"\n\
         echo $\"missing $name\"\n\
         printf '%s\\n' \"${u:-$\"greet $name\"}\" ${u:-$\"greet $name\"} \"${name/World/$\"greet $name\"}\"\n",
        &[("LANG", LOCALE)],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "gruss $name\n\
         it's $name\n\
         same\n\
         missing World\n\
         gruss $name\n\
         gruss $name\n\
         gruss $name\n"
    );
}

#[test]
fn translations_reach_every_word_context() {
    let Some(fixture) = Fixture::new("contexts") else {
        return;
    };
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         echo $(echo $\"hello\") `echo $\"hello\"`\n\
         for w in $\"hello\" $\"spaces\"; do echo \"[$w]\"; done\n\
         case $\"hello\" in hallo) echo case-hit;; *) echo case-miss;; esac\n\
         case hallo in $\"hello\") echo pattern-hit;; *) echo pattern-miss;; esac\n\
         local_f() { local v=$\"hello\"; echo \"$v\"; }; local_f\n\
         declare d=$\"hello\"; echo \"$d\"\n\
         echo $\"hello\" | { read -r l; echo \"piped:$l\"; }\n\
         ar=($\"hello\" $\"same\"); echo \"${ar[@]}\"\n\
         select s in $\"hello\" $\"same\"; do echo \"s=$s\"; break; done <<< 1\n\
         echo \"$\"hello\"\" '$\"hello\"' \\$\"hello\"\n",
        &[("LANG", LOCALE)],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        "hallo hallo\n\
         [hallo]\n\
         [a   b]\n\
         case-hit\n\
         pattern-hit\n\
         hallo\n\
         hallo\n\
         piped:hallo\n\
         hallo same\n\
         s=hallo\n\
         $hello $\"hello\" $hello\n"
    );
    // The select menu (stderr) lists the translated words.
    assert!(
        stderr.starts_with("1) hallo\n2) same\n"),
        "stderr: {stderr:?}"
    );
}

#[test]
fn compound_lists_keep_their_shape_when_translated() {
    let Some(fixture) = Fixture::new("compound") else {
        return;
    };
    // The declaration-builtin operand keeps the parser's compound shape:
    // `"$"same""` is still the quoted `$` + `same` element GNU reads
    // (a re-derivation that lost the compound marker printed `$"same"`).
    let (stdout, stderr, code) = fixture.run(
        "TEXTDOMAIN=rbtest\n\
         TEXTDOMAINDIR=$CATALOGS\n\
         f() { local -a arr=($\"hello\" \"$\"same\"\"); echo \"1:${arr[*]}\"; }; f\n\
         declare -a e=($\"hello\" $\"utf\"); echo \"2:${e[*]}\"\n\
         a=($\"hello\" $\"same\"); echo \"3:${a[*]}\"\n\
         a+=($\"spaces\"); echo \"4:${a[2]}\"\n\
         declare -A m=([k]=$\"hello\"); echo \"5:${m[k]}\"\n",
        &[("LANG", LOCALE)],
    );
    assert_eq!(stderr, "");
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        "1:hallo $same\n\
         2:hallo gr\u{f6}\u{df}e\n\
         3:hallo same\n\
         4:a   b\n\
         5:hallo\n"
    );
}
