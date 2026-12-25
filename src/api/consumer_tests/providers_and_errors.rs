use super::run_and_diagnostics::{
    issue863_gap1_interactive_options, issue863_gap1_interactive_session,
};
use super::views_and_completion::{
    issue2875_require_rubash_binary, issue863_gap3_entry, issue863_gap3_run, issue863_gap3_session,
    issue863_gap3_variable, issue863_gap6_run, issue863_gap8_session,
};
use super::*;
use crate::api::{BindKindView, Flow, RunUnwind};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// niubash#863 GAP-10: the history-provider install is a Session
// contract face. The face is a pure lift of the executor setter:
// replace-always, unguarded; install-once stays the host's guard.
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Gap10Provider {
    entries: Vec<String>,
}

impl crate::history::HistoryProvider for Gap10Provider {
    fn entries(&mut self) -> std::io::Result<Vec<String>> {
        Ok(self.entries.clone())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.entries.clear();
        Ok(())
    }
    fn append(&mut self, command: String) -> std::io::Result<()> {
        self.entries.push(command);
        Ok(())
    }
    fn replace(&mut self, entries: Vec<String>) -> std::io::Result<()> {
        self.entries = entries;
        Ok(())
    }
    fn write_history(&mut self, path: &str) -> std::io::Result<()> {
        std::fs::write(path, self.entries.join("\n"))
    }
    fn read_history(&mut self, path: &str) -> std::io::Result<()> {
        let text = std::fs::read_to_string(path)?;
        self.entries = text.lines().map(str::to_string).collect();
        Ok(())
    }
    fn append_history(&mut self, path: &str) -> std::io::Result<()> {
        let mut text = std::fs::read_to_string(path).unwrap_or_default();
        for entry in &self.entries {
            text.push_str(entry);
            text.push('\n');
        }
        std::fs::write(path, text)
    }
    fn read_new_history(&mut self, path: &str) -> std::io::Result<()> {
        let text = std::fs::read_to_string(path)?;
        for line in text.lines() {
            if !self.entries.iter().any(|entry| entry == line) {
                self.entries.push(line.to_string());
            }
        }
        Ok(())
    }
}

fn issue863_gap10_provider(entries: &[&str]) -> crate::history::SharedHistoryProvider {
    Rc::new(RefCell::new(Gap10Provider {
        entries: entries.iter().map(|entry| entry.to_string()).collect(),
    }))
}

fn issue863_gap10_run(session: &mut Session, source: &str) {
    let outcome = session.run(source, &RunOptions::new()).expect("run");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

#[test]
fn issue863_gap10_install_via_session_face_reaches_history_faces() {
    use crate::api::session::PreparedLine;
    let dir = temp_dir("gap10-install");
    let mut session = issue863_gap8_session();
    // Install AFTER build, through the Session face alone (no
    // builder injection, no executor seam).
    session.set_history_provider(issue863_gap10_provider(&["echo alpha", "echo beta"]));

    // History expansion resolves against the provider's list.
    issue863_gap10_run(&mut session, "set -H");
    assert_eq!(
        session.prepare_line("!!"),
        PreparedLine::Execute("echo beta".to_string())
    );

    // The history builtin reads the provider's list (provider
    // precedence over the engine's own session list).
    let out = dir.join("hist.txt");
    issue863_gap10_run(
        &mut session,
        &format!("history > \"{}\"", out.to_string_lossy()),
    );
    let text = read(&dir, "hist.txt");
    assert!(
        text.contains("echo alpha"),
        "provider entry listed: {text:?}"
    );
    assert!(
        text.contains("echo beta"),
        "provider entry listed: {text:?}"
    );
}

#[test]
fn issue863_gap10_second_install_replaces_first() {
    let dir = temp_dir("gap10-replace");
    let mut session = issue863_gap8_session();
    session.set_history_provider(issue863_gap10_provider(&["echo first-provider"]));
    // Replace-always: the face carries no install-once guard;
    // the second install wins outright.
    session.set_history_provider(issue863_gap10_provider(&["echo second-provider"]));
    let out = dir.join("hist.txt");
    issue863_gap10_run(
        &mut session,
        &format!("history > \"{}\"", out.to_string_lossy()),
    );
    let text = read(&dir, "hist.txt");
    assert!(
        text.contains("echo second-provider"),
        "second install is the list: {text:?}"
    );
    assert!(
        !text.contains("echo first-provider"),
        "first install fully replaced: {text:?}"
    );
}

#[test]
fn issue863_gap10_no_provider_default_unchanged() {
    let dir = temp_dir("gap10-default");
    let mut session = issue863_gap8_session();
    // No install: the engine's own session list is the plane,
    // exactly as before the face existed.
    issue863_gap10_run(&mut session, "set -o history");
    issue863_gap10_run(&mut session, "history -s \"echo gap10-engine-list\"");
    let out = dir.join("hist.txt");
    issue863_gap10_run(
        &mut session,
        &format!("history > \"{}\"", out.to_string_lossy()),
    );
    let text = read(&dir, "hist.txt");
    assert!(
        text.contains("echo gap10-engine-list"),
        "engine list serves the builtin: {text:?}"
    );
    assert_eq!(
        session.history_entries().map(|entries| entries.concat()),
        Some("echo gap10-engine-list".to_string())
    );
}

// ---------------------------------------------------------------------------
// niubash#863 GAP-11: `Candidate.kind` — the engine marks each
// candidate at generation from evidence already in hand (the
// dirent's class, the followed stat a directory action already
// performs, the PATH walk's executability verdict); the host
// consumes the mark for painting and the append decision instead
// of re-statting engine output or guessing from a trailing `/`
// the engine never appends. GNU anchors: pcomplete.c flattens
// every generator into a STRINGLIST (GNU carries no kind — this
// is a contract design decision); lib/readline/complete.c:1087
// `path_isdir` follows links at display, which is what the
// generator-classification principle mirrors at generation.
// ---------------------------------------------------------------------------

use crate::api::capabilities::{Candidate, CandidateKind, CompletionOutcome, CompletionProvider};

/// Fixture directory for the kind pins: a real directory, a
/// plain file, an executable file, and (unix only) a symlink to
/// the directory and a symlink to the file.
fn issue863_gap11_fixture(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture dir");
    std::fs::create_dir_all(dir.join("realdir")).expect("fixture realdir");
    std::fs::write(dir.join("plain.txt"), "x\n").expect("fixture file");
    std::fs::write(dir.join("run.sh"), "#!/bin/sh\n").expect("fixture exec file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("run.sh"), std::fs::Permissions::from_mode(0o755))
            .expect("fixture exec bit");
        std::os::unix::fs::symlink("realdir", dir.join("linkdir")).expect("symlink linkdir");
        std::os::unix::fs::symlink("plain.txt", dir.join("linkfile")).expect("symlink linkfile");
    }
    dir
}

fn issue863_gap11_session(dir: &PathBuf) -> Session {
    // The kind pins complete absolute fixture words. The
    // default COMP_WORDBREAKS splits at `:` (GNU bashline.c:313)
    // — on Windows that strips the drive letter from a `C:/...`
    // word, leaving a root-relative `/Users/...` that never
    // resolves to the fixture, while compgen (explicit word, no
    // split) completes the same word fine. Wordbreaks are not
    // what these pins test (issue2578 owns them), so the pins
    // bind the default set minus `:` and isolate kind marking.
    // The drive-letter completion shape itself is flagged for
    // triage in REPORT.md, not fixed here.
    Session::builder()
        .working_directory(dir)
        .env("COMP_WORDBREAKS", " \t\n\"'@><=;|&(")
        .build()
        .expect("session builds")
}

fn issue863_gap11_kinds(outcome: &CompletionOutcome) -> HashMap<String, Option<CandidateKind>> {
    outcome
        .candidates
        .iter()
        .map(|candidate| (issue863_gap11_slash(&candidate.text), candidate.kind))
        .collect()
}

/// An absolute completion word under the fixture dir: relative
/// words resolve against the PROCESS cwd in embedded sessions
/// (the session's logical cwd moves PWD, not the process — the
/// shell binary chdirs the process, a library session does
/// not), so the kind pins complete absolute words to reach the
/// fixture. `typed` is the partial name after the fixture
/// prefix (empty for the whole listing). The dir is spelled
/// with forward slashes: a backslash word is split at every
/// `\` before it reaches the filename generator on Windows,
/// while the path layer accepts `/` on all platforms.
/// The fixture dir spelled with forward slashes. Candidate
/// text is separator-sensitive on Windows (the engine's display
/// prefix keeps the word's separators, and the path layer may
/// canonicalize to `\`), and a backslash word is split at every
/// `\` before it reaches the filename generator — so every word
/// and every expected key is built from this spelling, and
/// `issue863_gap11_kinds` normalizes engine texts the same way
/// before lookup. Linux is unaffected (no backslashes occur).
fn issue863_gap11_slash_dir(dir: &Path) -> String {
    dir.display().to_string().replace('\\', "/")
}

/// Normalize one candidate text for lookup: `\` -> `/`.
fn issue863_gap11_slash(text: &str) -> String {
    text.replace('\\', "/")
}

fn issue863_gap11_word(dir: &Path, typed: &str) -> String {
    format!("{}/{typed}", issue863_gap11_slash_dir(dir))
}

fn issue863_gap11_complete(
    session: &mut Session,
    cmd: &str,
    dir: &Path,
    typed: &str,
) -> CompletionOutcome {
    let line = format!("{cmd} {}", issue863_gap11_word(dir, typed));
    let cursor = line.len();
    session.complete_detailed(&line, cursor)
}

fn issue863_gap11_texts(outcome: &CompletionOutcome) -> Vec<String> {
    outcome
        .candidates
        .iter()
        .map(|candidate| candidate.text.clone())
        .collect()
}

/// `-A file` marks each entry by its own class: a real
/// directory is Directory, a regular file is File, a symlink
/// (to a file, a directory, or nothing) is Symlink — the
/// producing action did not follow links, so the entry's own
/// class is the honest mark. The plain `Session::complete`
/// face carries the same kinds as the detailed one.
#[test]
fn issue863_gap11_file_action_marks_per_entry() {
    let dir = issue863_gap11_fixture("gap11-file");
    let mut session = issue863_gap11_session(&dir);
    issue863_gap6_run(&mut session, "complete -A file mycmd");
    let kinds = issue863_gap11_kinds(&issue863_gap11_complete(&mut session, "mycmd", &dir, ""));
    let slash = issue863_gap11_slash_dir(&dir);
    let plain = format!("{slash}/plain.txt");
    let run = format!("{slash}/run.sh");
    let real = format!("{slash}/realdir");
    assert_eq!(kinds.get(&plain), Some(&Some(CandidateKind::File)));
    assert_eq!(kinds.get(&run), Some(&Some(CandidateKind::File)));
    assert_eq!(kinds.get(&real), Some(&Some(CandidateKind::Directory)));
    #[cfg(unix)]
    {
        let linkdir = format!("{slash}/linkdir");
        let linkfile = format!("{slash}/linkfile");
        assert_eq!(kinds.get(&linkdir), Some(&Some(CandidateKind::Symlink)));
        assert_eq!(kinds.get(&linkfile), Some(&Some(CandidateKind::Symlink)));
    }
    // The plain face rides the same candidates.
    let line = format!("mycmd {}", issue863_gap11_word(&dir, ""));
    let plain_face = session.complete(&line, line.len());
    let plain_txt = plain_face
        .iter()
        .find(|candidate| issue863_gap11_slash(&candidate.text) == plain)
        .expect("plain.txt on the plain face");
    assert_eq!(plain_txt.kind, Some(CandidateKind::File));
}

/// `-A directory` marks every entry Directory — including a
/// symlink to a directory, because the directory action
/// follows links (the generator-classification principle; the
/// #2822 generation face). This is the engine half of the
/// directory-append acceptance face: with the mark present the
/// host can suppress the appended space for an engine-produced
/// directory instead of guessing from a trailing `/` the engine
/// never adds (the host-side append pin lands with the host
/// lane).
#[test]
fn issue863_gap11_directory_action_marks_symlink_to_dir_as_directory() {
    let dir = issue863_gap11_fixture("gap11-dir");
    let mut session = issue863_gap11_session(&dir);
    issue863_gap6_run(&mut session, "complete -A directory mycmd");
    let outcome = issue863_gap11_complete(&mut session, "mycmd", &dir, "");
    let kinds = issue863_gap11_kinds(&outcome);
    let real = format!("{}/realdir", issue863_gap11_slash_dir(&dir));
    assert_eq!(kinds.get(&real), Some(&Some(CandidateKind::Directory)));
    #[cfg(unix)]
    {
        let linkdir = format!("{}/linkdir", issue863_gap11_slash_dir(&dir));
        assert_eq!(kinds.get(&linkdir), Some(&Some(CandidateKind::Directory)));
    }
    assert!(
        outcome
            .candidates
            .iter()
            .all(|c| c.kind == Some(CandidateKind::Directory)),
        "a directory action's every entry is a directory: {:?}",
        outcome.candidates
    );
}

/// `-A command` marks PATH-walk entries Executable — each one
/// already passed the walk's executability verdict — while
/// names from the other command sources (aliases, keywords,
/// functions, builtins) stay unmarked: the taxonomy is
/// filesystem-only and no origin class is fabricated for them.
#[test]
fn issue863_gap11_command_action_marks_path_executables() {
    let dir = issue863_gap11_fixture("gap11-command");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("fixture bin dir");
    std::fs::write(bin.join("gap11tool"), "#!/bin/sh\n").expect("fixture tool");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            bin.join("gap11tool"),
            std::fs::Permissions::from_mode(0o755),
        )
        .expect("fixture tool exec bit");
    }
    let separator = if cfg!(windows) { ";" } else { ":" };
    let path = format!(
        "{}{}{}",
        bin.display(),
        separator,
        std::env::var("PATH").unwrap_or_default()
    );
    let mut session = Session::builder()
        .working_directory(&dir)
        .env("PATH", path)
        .build()
        .expect("session builds");
    issue863_gap6_run(&mut session, "complete -A command mycmd");
    let kinds = issue863_gap11_kinds(&session.complete_detailed("mycmd gap11t", 12));
    assert_eq!(
        kinds.get("gap11tool"),
        Some(&Some(CandidateKind::Executable)),
        "a PATH entry that qualified as executable is Executable"
    );
    let builtin_kinds = issue863_gap11_kinds(&session.complete_detailed("mycmd ec", 10));
    assert_eq!(
        builtin_kinds.get("echo"),
        Some(&None),
        "a builtin command name carries no filesystem class"
    );
}

/// Dynamic candidates are user text the engine did not
/// classify: `-F` COMPREPLY entries ride unmarked, and the
/// filenames-intent policy bit — not a fabricated per-candidate
/// kind — is the only filename signal for them. With `-o
/// filenames` the bit is set; without it, it is not.
#[test]
fn issue863_gap11_dynamic_candidates_stay_unmarked() {
    let dir = issue863_gap11_fixture("gap11-dynamic");
    let mut session = issue863_gap11_session(&dir);
    issue863_gap6_run(
        &mut session,
        "_f() { COMPREPLY=(dyn-one dyn-two); }; complete -F _f mycmd",
    );
    let outcome = session.complete_detailed("mycmd dyn", 9);
    assert_eq!(
        issue863_gap11_texts(&outcome),
        vec!["dyn-one".to_string(), "dyn-two".to_string()]
    );
    assert!(
        outcome.candidates.iter().all(|c| c.kind.is_none()),
        "dynamic candidates are never classified: {:?}",
        outcome.candidates
    );
    assert!(
        !outcome.policy.filenames_intent,
        "a bare -F spec is not filename-flavored"
    );
    issue863_gap6_run(&mut session, "complete -o filenames -F _f mycmd");
    let outcome = session.complete_detailed("mycmd dyn", 9);
    assert!(
        outcome.candidates.iter().all(|c| c.kind.is_none()),
        "even under -o filenames, dynamic candidates stay unmarked: {:?}",
        outcome.candidates
    );
    assert!(
        outcome.policy.filenames_intent,
        "-o filenames sets the filenames-intent bit"
    );
}

/// The filenames-intent bit is a spec-intent fact about the
/// attempt's generation: set when the spec's actions include
/// file/directory production, unset for a non-filesystem
/// action, set for the no-spec filename fallback at argument
/// position, unset for the no-spec command fallback.
#[test]
fn issue863_gap11_filenames_intent_arms() {
    let dir = issue863_gap11_fixture("gap11-intent");
    let mut session = issue863_gap11_session(&dir);
    issue863_gap6_run(&mut session, "complete -A variable mycmd");
    let outcome = session.complete_detailed("mycmd ", 6);
    assert!(
        !outcome.policy.filenames_intent,
        "a variable-only spec is not filename-flavored"
    );
    assert!(
        outcome.candidates.iter().all(|c| c.kind.is_none()),
        "non-filesystem candidates stay unmarked: {:?}",
        outcome.candidates
    );
    issue863_gap6_run(&mut session, "complete -A file mycmd");
    let outcome = session.complete_detailed("mycmd ", 6);
    assert!(
        outcome.policy.filenames_intent,
        "a file-action spec is filename-flavored"
    );
    // No compspec governs `echo`: argument position falls back
    // to filename generation, command position to command
    // generation.
    let outcome = session.complete_detailed("echo pl", 7);
    assert!(
        outcome.policy.filenames_intent,
        "the no-spec argument-position fallback is filename generation"
    );
    let outcome = session.complete_detailed("ec", 2);
    assert!(
        !outcome.policy.filenames_intent,
        "the no-spec command-position fallback is not filename generation"
    );
}

/// Provider merge: dedup-by-text keeps the ENGINE's candidate
/// and its mark over a provider's same-text one, and a provider
/// candidate keeps whatever kind the provider set — the engine
/// never re-marks provider output.
struct Gap11Provider {
    candidates: Vec<Candidate>,
}

impl CompletionProvider for Gap11Provider {
    fn candidates(&mut self, _line: &str, _cursor: usize) -> Vec<Candidate> {
        self.candidates.clone()
    }
}

#[test]
fn issue863_gap11_provider_merge_keeps_engine_mark_and_provider_kind() {
    let dir = issue863_gap11_fixture("gap11-provider");
    // The provider must return the engine candidate's EXACT
    // text for dedup-by-text to engage: on Windows the engine
    // text may spell separators differently from the test's
    // forward-slash spelling, so learn it from a probe
    // completion first (same fixture dir, same spec).
    let mut probe = issue863_gap11_session(&dir);
    issue863_gap6_run(&mut probe, "complete -A file mycmd");
    let engine_plain =
        issue863_gap11_texts(&issue863_gap11_complete(&mut probe, "mycmd", &dir, ""))
            .into_iter()
            .find(|text| issue863_gap11_slash(text).ends_with("/plain.txt"))
            .expect("engine produced plain.txt");
    let provider = Gap11Provider {
        candidates: vec![
            // Same text as an engine file candidate, with a
            // deliberately wrong kind: the engine mark must win.
            Candidate::kinded(engine_plain, CandidateKind::Directory),
            Candidate::kinded("provider-only", CandidateKind::Symlink),
        ],
    };
    let mut session = Session::builder()
        .working_directory(&dir)
        .env("COMP_WORDBREAKS", " \t\n\"'@><=;|&(")
        .completion_provider(Box::new(provider))
        .build()
        .expect("session builds");
    issue863_gap6_run(&mut session, "complete -A file mycmd");
    let kinds = issue863_gap11_kinds(&issue863_gap11_complete(&mut session, "mycmd", &dir, ""));
    let plain = format!("{}/plain.txt", issue863_gap11_slash_dir(&dir));
    assert_eq!(
        kinds.get(&plain),
        Some(&Some(CandidateKind::File)),
        "dedup keeps the engine candidate and its mark"
    );
    assert_eq!(
        kinds.get("provider-only"),
        Some(&Some(CandidateKind::Symlink)),
        "a provider candidate keeps the kind the provider set"
    );
}

/// compgen's printed output stays byte-identical to the
/// detailed attempt's texts: kind never leaks into text. The
/// two paths print in different orders (compgen keeps
/// generation order, the attempt sorts), so the golden compares
/// sorted multisets.
#[test]
fn issue863_gap11_compgen_text_stays_byte_identical() {
    let dir = issue863_gap11_fixture("gap11-compgen");
    let mut session = issue863_gap11_session(&dir);
    issue863_gap6_run(&mut session, "complete -A file mycmd");
    let mut detailed =
        issue863_gap11_texts(&issue863_gap11_complete(&mut session, "mycmd", &dir, "pl"));
    detailed.sort();
    issue863_gap6_run(
        &mut session,
        &format!(
            "OUT=$(compgen -A file -- \"{}\")",
            issue863_gap11_word(&dir, "pl")
        ),
    );
    let out = session
        .variable_value("OUT")
        .expect("compgen capture persisted");
    let mut printed: Vec<String> = out.lines().map(str::to_string).collect();
    printed.sort();
    assert_eq!(
        printed, detailed,
        "compgen prints exactly the detailed attempt's texts"
    );
}

/// The U-5 fallback arms mark through the same generators:
/// `-o dirnames` replaces an empty result with directory
/// candidates, `-o plusdirs` appends them beside the spec's
/// own, and `-o default` materializes filename candidates —
/// each marked, and each attempt filename-flavored.
#[test]
fn issue863_gap11_fallback_arms_mark_directories() {
    let dir = issue863_gap11_fixture("gap11-fallback");
    let mut session = issue863_gap11_session(&dir);
    let slash = issue863_gap11_slash_dir(&dir);
    let real = format!("{slash}/realdir");
    let plain = format!("{slash}/plain.txt");
    // plusdirs: the wordlist candidate does not extend the
    // absolute word, so it is prefix-filtered out, and the
    // directory candidates append beside the empty result. The
    // fallback sets `filename_sourced`, so the trailing-slash
    // block marks the directory texts with `/` (the insert
    // layer's mark — the kind stays Directory).
    issue863_gap6_run(&mut session, "complete -W 'zzz' -o plusdirs mycmd");
    let outcome = issue863_gap11_complete(&mut session, "mycmd", &dir, "");
    let kinds = issue863_gap11_kinds(&outcome);
    assert_eq!(
        kinds.get(&format!("{real}/")),
        Some(&Some(CandidateKind::Directory)),
        "plusdirs appends marked directory candidates"
    );
    assert!(outcome.policy.filenames_intent);
    // dirnames: the wordlist candidate is prefix-filtered out,
    // so the directory set replaces the empty result.
    issue863_gap6_run(&mut session, "complete -W 'zzz' -o dirnames mycmd2");
    let outcome = issue863_gap11_complete(&mut session, "mycmd2", &dir, "r");
    let kinds = issue863_gap11_kinds(&outcome);
    assert_eq!(
        kinds.get(&format!("{real}/")),
        Some(&Some(CandidateKind::Directory)),
        "dirnames replaces an empty result with marked directories"
    );
    assert!(outcome.policy.filenames_intent);
    // default: the wordlist candidate is prefix-filtered out,
    // so the filename set materializes.
    issue863_gap6_run(&mut session, "complete -W 'zzz' -o default mycmd3");
    let outcome = issue863_gap11_complete(&mut session, "mycmd3", &dir, "p");
    let kinds = issue863_gap11_kinds(&outcome);
    assert_eq!(
        kinds.get(&plain),
        Some(&Some(CandidateKind::File)),
        "default materializes marked filename candidates"
    );
    assert_eq!(
        kinds.get(&real),
        None,
        "default filename candidates are prefix-filtered like the rest"
    );
    assert!(outcome.policy.filenames_intent);
}

// ---------------------------------------------------------------
// niubash#863 GAP-13: the bind/readline assembly faces. The
// registry is the `bind` builtin's data plane and the host
// mirrors it through Session::bind_view (GAP-3), but the two
// assembly verbs — registering a binding and triggering the
// once-per-process inputrc read — existed only as tier-C
// executor seam calls, and the host built the engine's internal
// BindEntry by hand to register anything. These pins drive the
// registry through the Session faces only and read it back
// through Session::bind_view / the `bind` builtin's own dumps.
// ---------------------------------------------------------------

fn issue863_gap13_session() -> Session {
    // An empty INPUTRC keeps the host's own inputrc out of the
    // registry: the first `bind` runs initialize_readline.
    #[cfg(unix)]
    const EMPTY_INPUTRC: &str = "/dev/null";
    #[cfg(windows)]
    const EMPTY_INPUTRC: &str = "NUL";
    Session::builder()
        .env("INPUTRC", EMPTY_INPUTRC)
        .build()
        .expect("session builds")
}

fn issue863_gap13_session_with_inputrc(path: &std::path::Path) -> Session {
    Session::builder()
        .env("INPUTRC", path.to_string_lossy())
        .build()
        .expect("session builds")
}

#[test]
fn issue863_gap13_register_binding_reads_back_through_bind_view() {
    let mut session = issue863_gap13_session();
    let g0 = session.bind_view().generation;

    // None keymap resolves to the registry's current keymap at
    // registration time; the three kinds round-trip verbatim.
    session.register_binding(
        r"\C-a",
        BindKindView::Function {
            name: "beginning-of-line".to_string(),
        },
        None,
    );
    let view = session.bind_view();
    assert_eq!(view.generation, g0 + 1);
    let entry = issue863_gap3_entry(&view, r"\C-a");
    assert_eq!(entry.keymap, "emacs-standard");
    assert_eq!(
        entry.kind,
        BindKindView::Function {
            name: "beginning-of-line".to_string()
        }
    );
    assert_eq!(entry.dump, r#""\C-a": beginning-of-line"#);

    session.register_binding(
        r"\C-t",
        BindKindView::Macro {
            text: "ins-macro".to_string(),
        },
        Some("vi-insert"),
    );
    let view = session.bind_view();
    assert_eq!(view.generation, g0 + 2);
    let entry = issue863_gap3_entry(&view, r"\C-t");
    assert_eq!(entry.keymap, "vi-insert");
    assert_eq!(
        entry.kind,
        BindKindView::Macro {
            text: "ins-macro".to_string()
        }
    );
    assert_eq!(entry.dump, r#""\C-t": "ins-macro""#);

    session.register_binding(
        r"\C-g",
        BindKindView::Execute {
            command: "echo bound-c-g".to_string(),
        },
        None,
    );
    let view = session.bind_view();
    assert_eq!(view.generation, g0 + 3);
    let entry = issue863_gap3_entry(&view, r"\C-g");
    assert_eq!(entry.keymap, "emacs-standard");
    assert_eq!(
        entry.kind,
        BindKindView::Execute {
            command: "echo bound-c-g".to_string()
        }
    );
    assert_eq!(entry.dump, r#""\C-g" "echo bound-c-g""#);

    // The view normalizes the keymap alias: "vi" folds to
    // "vi-movement" (normalize_keymap_name, bind.def:37-40).
    session.register_binding(
        r"\C-b",
        BindKindView::Function {
            name: "backward-char".to_string(),
        },
        Some("vi"),
    );
    let view = session.bind_view();
    assert_eq!(issue863_gap3_entry(&view, r"\C-b").keymap, "vi-movement");
}

// rubash#3013: the view carries a keymap-valued kind — a
// `prefix-meta` registration reads back as `BindKindView::Keymap`
// with its real target map, and the kind round-trips through
// `register_binding` verbatim.
#[test]
fn issue3013_keymap_kind_round_trips_through_the_view() {
    let mut session = issue863_gap3_session();
    // The old-style keyname arm is the one GNU's PREFIX_META_HACK
    // intercepts (bind.c:1845-1855): it binds the key to the
    // emacs-meta KEYMAP (ISKMAP), not to a function name.
    issue863_gap3_run(&mut session, r#"bind 'Control-v: prefix-meta'"#);
    let view = session.bind_view();
    let entry = view
        .entries
        .iter()
        .find(|entry| matches!(entry.kind, BindKindView::Keymap { .. }))
        .expect("a Keymap entry registered");
    match &entry.kind {
        BindKindView::Keymap { name } => {
            assert_eq!(name, "emacs-meta");
        }
        _ => unreachable!(),
    }
    // The ISKMAP slot keeps its raw-byte keyseq form.
    assert_eq!(entry.bytes, vec![0x16]);
    // GNU's dumper still prints the ISKMAP slot as `prefix-meta`.
    assert!(
        entry.dump.ends_with(": prefix-meta"),
        "dump={:?}",
        entry.dump
    );

    // The write face accepts the kind too (GAP-13 register path).
    session.register_binding(
        r"\C-w",
        BindKindView::Keymap {
            name: "vi-insert".to_string(),
        },
        Some("emacs"),
    );
    let view = session.bind_view();
    let entry = issue863_gap3_entry(&view, r"\C-w");
    assert_eq!(entry.keymap, "emacs-standard");
    assert_eq!(
        entry.kind,
        BindKindView::Keymap {
            name: "vi-insert".to_string()
        }
    );
}

#[test]
fn issue863_gap13_reregister_replaces_in_place_and_bumps_generation_once() {
    let mut session = issue863_gap13_session();
    session.register_binding(
        r"\C-a",
        BindKindView::Function {
            name: "beginning-of-line".to_string(),
        },
        None,
    );
    let before = session.bind_view();
    assert_eq!(
        before
            .entries
            .iter()
            .filter(|entry| entry.keyseq == r"\C-a")
            .count(),
        1
    );

    // Same keyseq, same keymap, different function: replace in
    // place (no duplicate) and bump the generation by exactly one.
    session.register_binding(
        r"\C-a",
        BindKindView::Function {
            name: "backward-char".to_string(),
        },
        None,
    );
    let view = session.bind_view();
    assert_eq!(view.generation, before.generation + 1);
    let matches: Vec<_> = view
        .entries
        .iter()
        .filter(|entry| entry.keyseq == r"\C-a")
        .collect();
    assert_eq!(matches.len(), 1);
    assert_eq!(
        matches[0].kind,
        BindKindView::Function {
            name: "backward-char".to_string()
        }
    );
    assert_eq!(matches[0].dump, r#""\C-a": backward-char"#);
}

#[test]
fn issue863_gap13_register_clears_bind_r_tombstone() {
    let mut session = issue863_gap13_session();
    session.register_binding(
        r"\C-a",
        BindKindView::Function {
            name: "beginning-of-line".to_string(),
        },
        None,
    );
    issue863_gap3_run(&mut session, r"bind -r '\C-a'");
    let view = session.bind_view();
    assert!(view.entries.iter().all(|entry| entry.keyseq != r"\C-a"));
    assert!(view
        .removals
        .iter()
        .any(|removal| removal.keyseq == r"\C-a"));

    // Registering the sequence again through the face clears its
    // tombstone — the same sink the `bind` builtin writes.
    session.register_binding(
        r"\C-a",
        BindKindView::Function {
            name: "beginning-of-line".to_string(),
        },
        None,
    );
    let view = session.bind_view();
    assert!(view
        .removals
        .iter()
        .all(|removal| removal.keyseq != r"\C-a"));
    assert!(view.entries.iter().any(|entry| entry.keyseq == r"\C-a"));
}

#[test]
fn issue863_gap13_face_writes_visible_to_bind_builtin_dump() {
    let dir = temp_dir("gap13-dump");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = issue863_gap13_session();
    session.variables().set("OUT", &dir_text);
    session.register_binding(
        r"\C-a",
        BindKindView::Function {
            name: "beginning-of-line".to_string(),
        },
        None,
    );
    session.register_binding(
        r"\C-t",
        BindKindView::Macro {
            text: "ins-macro".to_string(),
        },
        None,
    );
    session.register_binding(
        r"\C-g",
        BindKindView::Execute {
            command: "echo bound-c-g".to_string(),
        },
        None,
    );
    // One pool, two doors: the face's writes show up in the
    // `bind` builtin's own dumps.
    issue863_gap3_run(&mut session, "bind -s > \"$OUT/macros.txt\"");
    assert_eq!(
        read(&dir, "macros.txt").lines().collect::<Vec<_>>(),
        vec![r#""\C-t": "ins-macro""#]
    );
    issue863_gap3_run(&mut session, "bind -X > \"$OUT/exec.txt\"");
    assert_eq!(
        read(&dir, "exec.txt").lines().collect::<Vec<_>>(),
        vec![r#""\C-g" "echo bound-c-g""#]
    );
    issue863_gap3_run(&mut session, "bind -p > \"$OUT/funcs.txt\"");
    assert!(read(&dir, "funcs.txt")
        .lines()
        .any(|line| line == r#""\C-a": beginning-of-line"#));
}

#[test]
fn issue863_gap13_initialize_readline_loads_inputrc_and_second_call_is_noop() {
    let dir = temp_dir("gap13-initrc");
    let rc_path = dir.join(".inputrc");
    std::fs::write(
        &rc_path,
        "\"\\C-t\": \"ins-macro\"\nset editing-mode vi\nset keyseq-timeout 250\n",
    )
    .expect("inputrc written");
    let mut session = issue863_gap13_session_with_inputrc(&rc_path);
    session.initialize_readline();
    let view = session.bind_view();
    assert_eq!(view.editing_mode.as_deref(), Some("vi"));
    assert_eq!(issue863_gap3_variable(&view, "keyseq-timeout"), Some("250"));
    let entry = issue863_gap3_entry(&view, r"\C-t");
    assert_eq!(
        entry.kind,
        BindKindView::Macro {
            text: "ins-macro".to_string()
        }
    );

    // The file changes between calls — the second call must not
    // re-read it (re-reading is the separate `bind -f` route).
    std::fs::write(
        &rc_path,
        "\"\\C-y\": \"second-macro\"\nset editing-mode emacs\nset keyseq-timeout 300\n",
    )
    .expect("inputrc rewritten");
    session.initialize_readline();
    let view = session.bind_view();
    assert_eq!(view.editing_mode.as_deref(), Some("vi"));
    assert_eq!(issue863_gap3_variable(&view, "keyseq-timeout"), Some("250"));
    assert!(view.entries.iter().all(|entry| entry.keyseq != r"\C-y"));
}

#[test]
fn issue863_gap13_initialize_flag_poisoned_when_home_empty_first() {
    // U-1 through the Session face: the first call with HOME
    // empty sets the engine flag and reads nothing; a later call
    // with HOME set must not re-read the file. GNU poisons the
    // same way (bashline.c:451-456 early return on the flag, :646
    // flag set unconditionally after rl_initialize). The session
    // is built plain — NOT with INPUTRC=/dev/null, which would
    // take precedence over the HOME path and mask the probe.
    let dir = temp_dir("gap13-u1");
    std::fs::write(dir.join(".inputrc"), "set editing-mode vi\n").expect("inputrc written");
    let dir_text = dir.to_string_lossy().into_owned();

    // Control: HOME set from the start — the file IS read.
    let mut control = Session::builder().build().expect("session builds");
    control.variables().unset("INPUTRC");
    control.variables().set("HOME", &dir_text);
    control.initialize_readline();
    assert_eq!(
        control.bind_view().editing_mode.as_deref(),
        Some("vi"),
        "control: inputrc read when HOME is set before the first call"
    );

    let mut session = Session::builder().build().expect("session builds");
    session.variables().unset("INPUTRC");
    session.variables().set("HOME", "");
    session.initialize_readline();
    assert_eq!(
        session.bind_view().editing_mode.as_deref(),
        None,
        "first call with HOME empty reads nothing"
    );
    session.variables().set("HOME", &dir_text);
    session.initialize_readline();
    assert_eq!(
        session.bind_view().editing_mode.as_deref(),
        None,
        "U-1: second call after HOME is set must NOT re-read the inputrc"
    );
}

#[test]
fn issue863_gap13_is_known_keymap() {
    let session = issue863_gap13_session();
    for name in [
        "emacs",
        "emacs-standard",
        "emacs-meta",
        "emacs-ctlx",
        "vi",
        "vi-move",
        "vi-command",
        "vi-insert",
    ] {
        assert!(
            session.is_known_keymap(name),
            "{name} is one of the eight GNU keymap names (bind.def:37-40)"
        );
    }
    assert!(!session.is_known_keymap("bogus"));
    assert!(!session.is_known_keymap(""));
    assert!(!session.is_known_keymap("VI"));
}

#[test]
fn issue863_gap13_applied_invocation_shopt_flag_oracle_arms() {
    // rubash#2848: the retained invocation's explicit shopt flag
    // — the read `enter_interactive` needs for `expand_aliases`
    // (last entry wins, default true). GNU oracle arms, as the
    // face's Option values (the host maps None to the interactive
    // default, ON): silent + `-i` -> None; `+O expand_aliases
    // -i` -> Some(false), OFF wins; `-O expand_aliases -i` ->
    // Some(true), ON.
    let mut silent = Session::builder().build().expect("session builds");
    silent
        .apply_invocation_before_startup(&gap12_parse(&["-i"]))
        .expect("apply succeeds");
    assert_eq!(
        silent.applied_invocation_shopt_flag("expand_aliases"),
        None,
        "silent invocation says nothing about expand_aliases"
    );

    let mut off = Session::builder().build().expect("session builds");
    off.apply_invocation_before_startup(&gap12_parse(&["+O", "expand_aliases", "-i"]))
        .expect("apply succeeds");
    assert_eq!(
        off.applied_invocation_shopt_flag("expand_aliases"),
        Some(false),
        "+O expand_aliases -i: the explicit OFF wins over the interactive default"
    );

    let mut on = Session::builder().build().expect("session builds");
    on.apply_invocation_before_startup(&gap12_parse(&["-O", "expand_aliases", "-i"]))
        .expect("apply succeeds");
    assert_eq!(
        on.applied_invocation_shopt_flag("expand_aliases"),
        Some(true),
        "-O expand_aliases -i: explicitly ON"
    );

    // No invocation applied at all: None, like silence.
    let plain = Session::builder().build().expect("session builds");
    assert_eq!(plain.applied_invocation_shopt_flag("expand_aliases"), None);
    // An unrelated flag does not leak into the answer.
    assert_eq!(
        silent.applied_invocation_shopt_flag("extglob"),
        None,
        "silent invocation says nothing about extglob either"
    );
    let mut other = Session::builder().build().expect("session builds");
    other
        .apply_invocation_before_startup(&gap12_parse(&["-O", "extglob"]))
        .expect("apply succeeds");
    assert_eq!(other.applied_invocation_shopt_flag("extglob"), Some(true));
    assert_eq!(other.applied_invocation_shopt_flag("expand_aliases"), None);
}

#[test]
fn issue863_gap13_applied_invocation_shopt_flag_last_entry_wins() {
    // The argv walk records every -O/+O pair in order; the face
    // answers from the last entry for the name (shell.c:931-958).
    let mut off = Session::builder().build().expect("session builds");
    off.apply_invocation_before_startup(&gap12_parse(&[
        "-O",
        "expand_aliases",
        "+O",
        "expand_aliases",
    ]))
    .expect("apply succeeds");
    assert_eq!(
        off.applied_invocation_shopt_flag("expand_aliases"),
        Some(false)
    );
    let mut on = Session::builder().build().expect("session builds");
    on.apply_invocation_before_startup(&gap12_parse(&[
        "+O",
        "expand_aliases",
        "-O",
        "expand_aliases",
    ]))
    .expect("apply succeeds");
    assert_eq!(
        on.applied_invocation_shopt_flag("expand_aliases"),
        Some(true)
    );
}

// ---- rubash#2794: the expansion-error discard face on the classification ----
//
// The fate matrix these cells ride on is locked by
// tests/issue2794_expansion_error_discard_classification.rs; the
// assertions here are the classification face that pin could not
// reference before the field existed. GNU law: the FATAL
// word-expansion class (`${var:?}` — subst.c:10416-10418;
// nounset unbound — subst.c:11032-11034; arithmetic nounset —
// expr.c:1208-1216) returns the error descriptor in an
// interactive shell and the fatal descriptor otherwise, so the
// interactive fate is a DISCARD: status 1, the line dropped,
// the session alive — indistinguishable from an ordinary
// status-1 completion until the classification carries the
// fact. The face reports the executor's adjudication at its
// raise points, never a session-layer re-derivation; the
// lesser expansion classes (bad substitution and kin) carry
// no interactive/fatal branch in GNU and stay off this face.

#[test]
fn issue2794_discard_face_grouped_and_line_routes() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    let outcome = session
        .run("echo ${q6_undef:?boom}", &options)
        .expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    let class = outcome.classification;
    assert!(class.expansion_error_discard);
    assert!(!class.parse_error);
    assert!(!class.signal_discard);
    assert_eq!(class.unwind, None);
    // The record is the run's own: the next run classifies clear.
    let outcome = session.run("true", &options).expect("run");
    assert_eq!(outcome.status, 0);
    assert!(!outcome.classification.expansion_error_discard);

    // The line route reports the same fact.
    let mut session = issue863_gap1_interactive_session();
    let outcome = session
        .run_line("echo ${q6_undef:?boom}")
        .expect("run_line");
    assert_eq!(outcome.status, 1);
    assert!(outcome.classification.expansion_error_discard);
    let outcome = session.run_line("true").expect("run_line");
    assert_eq!(outcome.status, 0);
    assert!(!outcome.classification.expansion_error_discard);
}

#[test]
fn issue2794_discard_face_coexists_with_errexit_verdict() {
    // The discard happened; the errexit verdict on its status
    // ends the session. Both facts stand — the verdict does
    // not erase the discard (evalstring.c:387-393).
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -e", &options).expect("run");
    let outcome = session
        .run("echo ${q6_undef:?boom}", &options)
        .expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::ErrexitBreak(1));
    let class = outcome.classification;
    assert!(class.expansion_error_discard);
    assert!(class.errexit_break);
    assert_eq!(class.unwind, Some(RunUnwind::ErrexitBreak));
}

#[test]
fn issue2794_fatal_face_stays_off_the_discard_face() {
    // Non-interactive, the same error is the fatal descriptor:
    // an exit jump, not a discard — the face stays clear.
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session
        .run("echo ${q6_undef:?boom}", &RunOptions::new())
        .expect("run");
    assert_eq!(outcome.status, 1);
    let class = outcome.classification;
    assert!(!class.expansion_error_discard);
    assert!(class.exit_jump);
    assert_eq!(class.unwind, Some(RunUnwind::ExitJump));
}

#[test]
fn issue2794_nounset_member_of_the_class_reports_the_face() {
    // subst.c:11032-11034: nounset unbound is the same
    // interactive-error / non-interactive-fatal branch.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -u", &options).expect("run");
    let outcome = session.run("echo $q6_undef", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    assert!(outcome.classification.expansion_error_discard);
}

#[test]
fn issue2794_plain_failure_and_lesser_class_stay_clear() {
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    // An ordinary status-1 completion is not a discard — the
    // distinction this face exists to carry.
    let outcome = session.run("false", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert!(!outcome.classification.expansion_error_discard);
    // A lesser expansion class (bad substitution) abandons the
    // command in every mode; GNU gives it no interactive/fatal
    // branch, so it is not this face.
    let outcome = session.run("echo ${#:}", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    assert!(!outcome.classification.expansion_error_discard);
}

#[test]
fn issue2794_bare_arithmetic_nounset_reports_the_face() {
    // The bare-arithmetic fast entry makes its own DISCARD
    // ruling on the arithmetic nounset latch (expr.c:1208-1216)
    // without passing the generic `(( ))` route; the ruling is
    // noted at the fast entry's own arm.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -u", &options).expect("run");
    let outcome = session.run("(( q6_undef + 1 ))", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    assert!(outcome.classification.expansion_error_discard);
    // The record is the run's own: the next run classifies clear.
    let outcome = session.run("true", &options).expect("run");
    assert_eq!(outcome.status, 0);
    assert!(!outcome.classification.expansion_error_discard);

    // The line route reports the same fact.
    let mut session = issue863_gap1_interactive_session();
    session.run_line("set -u").expect("run_line");
    let outcome = session.run_line("(( q6_undef + 1 ))").expect("run_line");
    assert_eq!(outcome.status, 1);
    assert!(outcome.classification.expansion_error_discard);
    let outcome = session.run_line("true").expect("run_line");
    assert_eq!(outcome.status, 0);
    assert!(!outcome.classification.expansion_error_discard);
}

#[test]
fn issue2794_assignment_only_arithmetic_nounset_reports_the_face() {
    // An assignment-only command consumes the arithmetic
    // nounset latch itself, ahead of any word-expansion
    // consumer (expr.c:1208-1216); its DISCARD ruling rides
    // the same face.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -u", &options).expect("run");
    let outcome = session.run("x=$((q6_undef + 1))", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    assert!(outcome.classification.expansion_error_discard);
}

#[test]
fn issue2794_conditional_arith_compare_nounset_reports_the_face() {
    // The `[[ ]]` arithmetic-comparison nounset trap rules
    // DISCARD where the trap fires (expr.c:1208-1216 through
    // cond's arithcomp evaluation); the conditional wrapper
    // only unwinds the parked status, so the note belongs to
    // the trap, not the conversion.
    let mut session = issue863_gap1_interactive_session();
    let options = issue863_gap1_interactive_options();
    session.run("set -u", &options).expect("run");
    let outcome = session.run("[[ q6_undef -eq 1 ]]", &options).expect("run");
    assert_eq!(outcome.status, 1);
    assert_eq!(outcome.flow, Flow::Completed);
    assert!(outcome.classification.expansion_error_discard);
}

/// rubash#4252: run inside `--lib` so `Rust tests (macOS)` on CI
/// exercises the exact `procsub_body_walks_stay_undoable` output-procsub
/// pipe-capture shape (`Command::output()` after immediate parent exit)
/// as well as non-blocking exit for slow readers (#4296).
#[test]
fn issue4252_output_procsub_body_output_not_lost_on_exit() {
    issue2875_require_rubash_binary();
    let rubash = crate::executor::test_rubash_binary_from_env()
        .or_else(crate::executor::test_rubash_binary_from_current_exe)
        .expect("rubash binary");
    let dir = std::env::temp_dir().join(format!("rubash-issue4252-lib-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(
        dir.join("probe.sh"),
        "echo hi > >({ true; } 8>/dev/null 8>&10-)\n",
    )
    .expect("write probe.sh");
    let mut probe_cmd = std::process::Command::new(&rubash);
    probe_cmd.arg("probe.sh").current_dir(&dir);
    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt as _;
        probe_cmd.pre_exec(|| {
            for fd in 3..256 {
                let _ = libc::close(fd);
            }
            Ok(())
        });
    }
    let output = probe_cmd.output().expect("run rubash probe.sh");
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "probe.sh: redirection error: cannot duplicate fd: Bad file descriptor\n\
         probe.sh: line 1: 10: Bad file descriptor\n"
    );

    // Non-blocking exit (#4296 preservation): a slow `>(sleep 10)`
    // body with stdio redirected away from the harness pipes must not
    // stall the exiting shell.
    std::fs::write(dir.join("slow.sh"), "echo hi > >(sleep 10)\n").expect("write slow.sh");
    let start = std::time::Instant::now();
    let mut child = std::process::Command::new(&rubash)
        .arg("slow.sh")
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn slow.sh");
    let status = child.wait().expect("wait slow.sh");
    let elapsed = start.elapsed();
    assert_eq!(status.code(), Some(0));
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "shell exit blocked {elapsed:?} waiting for slow procsub body"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
