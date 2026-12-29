//! The 1.5.0 Session API's external consumer test: this file
//! is an integration test, so it sees only the crate's public
//! surface — and it deliberately uses **only** `rubash::api`
//! (plus std), the way an embedding host would. It drives a
//! session end-to-end on the published contract alone:
//! build → run → state views → completion → parse → startup
//! sourcing → close.
//!
//! If a face a host needs is missing from `rubash::api`, this
//! file stops compiling — that is the point of putting it
//! outside the crate.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rubash::api::{
    Candidate, CompletionProvider, Diagnostic, DiagnosticKind, DiagnosticSink,
    ExternalCommandHandler, Flow, HistoryProvider, HostExternalCommandOutput, PreparedLine,
    RcPolicy, RunOptions, Session, SessionEvents, SharedHistoryProvider, StartupClass,
    StartupContext,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rubash-session-api-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).expect("output file written by the script")
}

fn opts() -> RunOptions {
    RunOptions::default()
}

// ---------------------------------------------------------------------------
// Q5: the threading contract is in the types.
// ---------------------------------------------------------------------------

mod send_sync_check {
    pub trait AmbiguousIfSend<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}

    pub trait AmbiguousIfSync<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u16> for T {}
}

#[test]
fn session_is_neither_send_nor_sync_by_construction() {
    <Session as send_sync_check::AmbiguousIfSend<_>>::check();
    <Session as send_sync_check::AmbiguousIfSync<_>>::check();
}

// ---------------------------------------------------------------------------
// Build + run + state views: the census operations, first-class.
// ---------------------------------------------------------------------------

#[test]
fn build_run_and_state_views_round_trip() {
    let dir = temp_dir("basic");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", dir_text.clone())
        .env("GREETING", "hello world")
        .working_directory(dir.clone())
        .argv0("consumer-test")
        .build()
        .expect("session builds");

    // Builder seeding is live shell state, and the shell's own
    // writes are visible through the views (one machinery).
    assert_eq!(
        session.variables().resolved_value("GREETING").as_deref(),
        Some("hello world")
    );
    let outcome = session
        .run(
            "printf '%s' \"$GREETING\" > \"$OUT/greeting.txt\"; FROM_SHELL=seen",
            &opts(),
        )
        .expect("run succeeds");
    assert_eq!(outcome.status, 0);
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(read(&dir, "greeting.txt"), "hello world");
    assert_eq!(
        session.variables().resolved_value("FROM_SHELL").as_deref(),
        Some("seen")
    );

    // Working directory: the builder entered it, `pwd` agrees,
    // and a view move goes through the cd machinery.
    assert_eq!(session.cwd(), dir.as_path());
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("subdir");
    assert!(session.set_cwd(&sub));
    assert_eq!(
        session.cwd(),
        std::fs::canonicalize(&sub)
            .expect("canonical sub")
            .as_path()
    );
    let outcome = session.run("pwd > \"$OUT/pwd.txt\"", &opts()).expect("run");
    assert_eq!(outcome.status, 0);
    assert!(read(&dir, "pwd.txt").contains("sub"));

    // Options + last status + positional parameters.
    assert!(session.options().set("extglob", true));
    assert_eq!(session.options().get("extglob"), Some(true));
    session.set_last_status(7);
    assert_eq!(session.last_status(), 7);
    session.set_positional(vec!["one".to_string(), "two".to_string()]);
    assert_eq!(session.positional(), vec!["one", "two"]);
    let outcome = session
        .run("false", &opts())
        .expect("a failing command is an outcome, not an error");
    assert_eq!(outcome.status, 1);
    assert_eq!(session.last_status(), 1);

    // Aliases, functions, and the environment view.
    session.run("alias ll='ls -l'", &opts()).expect("alias run");
    assert!(session
        .aliases()
        .contains(&("ll".to_string(), "ls -l".to_string())));
    session
        .run("greet() { return 7; }", &opts())
        .expect("function definition run");
    assert!(session.functions().contains(&"greet".to_string()));
    assert_eq!(session.call_function("greet", &[] as &[&str]), Ok(7));
    assert!(session
        .call_function("no_such_function_xyz", &[] as &[&str])
        .is_err());
    session.variables().set_exported("GREETING", true);
    assert!(session
        .environment()
        .contains(&("GREETING".to_string(), "hello world".to_string())));

    // Word expansion against live state (the read-only entry).
    assert_eq!(session.expand_word("$GREETING"), "hello world");
}

#[test]
fn build_refuses_an_unenterable_working_directory() {
    let result = Session::builder()
        .working_directory("/nonexistent-session-api-dir-xyz")
        .build();
    assert!(result.is_err(), "a bad cwd fails the build, per §5.1");
}

// ---------------------------------------------------------------------------
// Flow as a value, and the event observer.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct EventLog {
    before: usize,
    after: Vec<i32>,
    cwd_changes: Vec<PathBuf>,
    exported_changes: Vec<(String, Option<String>)>,
    prompts: Vec<String>,
    exit_requests: Vec<i32>,
}

struct Observer {
    log: Rc<RefCell<EventLog>>,
}

impl SessionEvents for Observer {
    fn before_command(&mut self, _event: &rubash::api::CommandEvent) {
        self.log.borrow_mut().before += 1;
    }
    fn after_command(
        &mut self,
        _event: &rubash::api::CommandEvent,
        status: i32,
        _elapsed: std::time::Duration,
    ) {
        self.log.borrow_mut().after.push(status);
    }
    fn cwd_changed(&mut self, new: &std::path::Path) {
        self.log.borrow_mut().cwd_changes.push(new.to_path_buf());
    }
    fn exported_variable_changed(&mut self, name: &str, value: Option<&str>) {
        self.log
            .borrow_mut()
            .exported_changes
            .push((name.to_string(), value.map(str::to_string)));
    }
    fn prompt_ready(&mut self, prompt: &str) {
        self.log.borrow_mut().prompts.push(prompt.to_string());
    }
    fn exit_requested(&mut self, status: i32) {
        self.log.borrow_mut().exit_requests.push(status);
    }
}

#[test]
fn exit_is_a_value_and_events_fire_at_run_boundaries() {
    let dir = temp_dir("events");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("subdir");
    let log = Rc::new(RefCell::new(EventLog::default()));
    let mut session = Session::builder()
        .working_directory(dir.clone())
        .events(Box::new(Observer { log: log.clone() }))
        .build()
        .expect("session builds");

    let outcome = session
        .run(
            "export SESSION_API_NEWVAR=hello; PLAIN_NOT_EXPORTED=1",
            &opts(),
        )
        .expect("run");
    assert_eq!(outcome.flow, Flow::Completed);
    session.run("cd sub", &opts()).expect("cd run");
    let prompt = session.expand_prompt("P:\\w");
    assert!(
        prompt.contains("sub"),
        "prompt expands against the session: {prompt}"
    );

    {
        let log = log.borrow();
        assert_eq!(log.before, 2, "one before per run submission");
        assert_eq!(log.after, vec![0, 0]);
        assert_eq!(log.cwd_changes.len(), 1, "the cd fired cwd_changed");
        assert!(log.cwd_changes[0].ends_with("sub"));
        assert!(
            log.exported_changes
                .contains(&("SESSION_API_NEWVAR".to_string(), Some("hello".to_string()))),
            "the export fired exported_variable_changed: {:?}",
            log.exported_changes
        );
        assert!(
            !log.exported_changes
                .iter()
                .any(|(name, _)| name == "PLAIN_NOT_EXPORTED"),
            "an unexported write is not an environment event"
        );
        assert_eq!(log.prompts, vec![prompt.clone()]);
        assert!(log.exit_requests.is_empty());
    }

    // `exit` is a value the host acts on (§5.2), and the
    // observer hears about it.
    let outcome = session.run("exit 3", &opts()).expect("exit run");
    assert_eq!(outcome.status, 3);
    assert_eq!(outcome.flow, Flow::ExitRequested(3));
    assert_eq!(log.borrow().exit_requests, vec![3]);
}

// ---------------------------------------------------------------------------
// Completion: engine candidates + the host provider's, merged.
// ---------------------------------------------------------------------------

struct HostCommands;

impl CompletionProvider for HostCommands {
    fn candidates(&mut self, _line: &str, _cursor: usize) -> Vec<Candidate> {
        vec![Candidate::described("hostonly", "only the host knows")]
    }
}

#[test]
fn completion_merges_engine_and_provider_candidates() {
    let mut session = Session::builder()
        .completion_provider(Box::new(HostCommands))
        .build()
        .expect("session builds");

    let engine = session.complete("ech", 3);
    assert!(
        engine.iter().any(|candidate| candidate.text == "echo"),
        "the engine completes its own builtin: {engine:?}"
    );

    let merged = session.complete_detailed("hos", 3).candidates;
    let host = merged
        .iter()
        .find(|candidate| candidate.text == "hostonly")
        .expect("the provider's candidate is merged in");
    assert_eq!(host.description.as_deref(), Some("only the host knows"));

    assert!(!session.has_compspec("no_such_command_xyz"));
    session
        .run("complete -W 'alpha alpine' mycmd", &opts())
        .expect("compspec registration run");
    assert!(session.has_compspec("mycmd"));
    let words = session.complete("mycmd al", 8);
    assert!(
        words.iter().any(|candidate| candidate.text == "alpha"),
        "the compspec's word list completes: {words:?}"
    );
}

/// The readline glob-completion source: `bashline.c:4039 glob_complete_word`
/// calls `shell_glob_filename`, so the public face is the executor's
/// pathname expansion over the session cwd, not a second glob engine.
#[test]
fn glob_filename_uses_engine_pathname_expansion() {
    let dir = temp_dir("glob-api");
    for name in ["alpha.txt", "alpine.txt", "beta.log"] {
        std::fs::write(dir.join(name), name).expect("fixture file");
    }
    let mut session = Session::builder()
        .working_directory(dir)
        .build()
        .expect("session builds");

    assert_eq!(
        session.glob_filename("al*"),
        vec!["alpha.txt".to_string(), "alpine.txt".to_string()]
    );
    assert_eq!(session.glob_filename("*.log"), vec!["beta.log".to_string()]);
    // Unmatched patterns are an empty list (GLOB_FAILED in the C path).
    assert!(session.glob_filename("no-such-*").is_empty());
    // A backslash-quoted star is not a pattern at all.
    assert!(session.glob_filename("al\\*").is_empty());
    // `set -f` reaches the same source, since this is pathname expansion.
    session.run("set -f", &opts()).expect("noglob run");
    assert!(session.glob_filename("al*").is_empty());
}

// ---------------------------------------------------------------------------
// Parse: the tier-B syntax view, and diagnostics as values.
// ---------------------------------------------------------------------------

struct Sink {
    seen: Rc<RefCell<Vec<Diagnostic>>>,
}

impl DiagnosticSink for Sink {
    fn diagnostic(&mut self, diagnostic: &Diagnostic) {
        self.seen.borrow_mut().push(diagnostic.clone());
    }
}

#[test]
fn parse_returns_owned_syntax_views_and_value_diagnostics() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut session = Session::builder()
        .diagnostic_sink(Box::new(Sink { seen: seen.clone() }))
        .build()
        .expect("session builds");

    let unit = session
        .parse("f() {\n  echo hi\n}\n", Some("probe.sh"))
        .expect("a clean unit parses");
    assert_eq!(unit.classify_line(1), rubash::api::LineClass::Stoppable);
    assert_eq!(unit.classify_line(2), rubash::api::LineClass::Stoppable);
    let site = unit
        .function_site("f")
        .expect("the definition is in the view");
    assert_eq!(site.definition_line, 1);
    assert!(!unit.needs_more_input());
    assert!(session.needs_more_input("echo 'unclosed"));
    assert!(!session.needs_more_input("echo closed"));

    let failure = session
        .parse("if true; then echo x", Some("bad.sh"))
        .expect_err("an unclosed compound is a parse failure");
    let diagnostic = failure.diagnostic();
    assert_eq!(diagnostic.kind, DiagnosticKind::Parse);
    assert!(
        diagnostic.message.contains("unexpected end of file"),
        "the value carries the GNU-worded message: {}",
        diagnostic.message
    );
    assert_eq!(diagnostic.source_name.as_deref(), Some("bad.sh"));
    assert_eq!(seen.borrow().len(), 1, "the sink received the same value");
    assert_eq!(seen.borrow()[0], *diagnostic);
}

// ---------------------------------------------------------------------------
// The history capability: builder injection reaches the builtins, and
// history expansion in prepare_line resolves against the provider's list.
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct ListProvider {
    entries: Vec<String>,
}

impl HistoryProvider for ListProvider {
    fn entries(&mut self) -> io::Result<Vec<String>> {
        Ok(self.entries.clone())
    }
    fn clear(&mut self) -> io::Result<()> {
        self.entries.clear();
        Ok(())
    }
    fn append(&mut self, command: String) -> io::Result<()> {
        self.entries.push(command);
        Ok(())
    }
    fn replace(&mut self, entries: Vec<String>) -> io::Result<()> {
        self.entries = entries;
        Ok(())
    }
    fn write_history(&mut self, path: &str) -> io::Result<()> {
        std::fs::write(path, self.entries.join("\n"))
    }
    fn read_history(&mut self, path: &str) -> io::Result<()> {
        let text = std::fs::read_to_string(path)?;
        self.entries = text.lines().map(str::to_string).collect();
        Ok(())
    }
    fn append_history(&mut self, path: &str) -> io::Result<()> {
        let mut text = std::fs::read_to_string(path).unwrap_or_default();
        for entry in &self.entries {
            text.push_str(entry);
            text.push('\n');
        }
        std::fs::write(path, text)
    }
    fn read_new_history(&mut self, path: &str) -> io::Result<()> {
        let text = std::fs::read_to_string(path)?;
        for line in text.lines() {
            if !self.entries.iter().any(|entry| entry == line) {
                self.entries.push(line.to_string());
            }
        }
        Ok(())
    }
}

#[test]
fn history_provider_is_the_sessions_history_list() {
    let dir = temp_dir("history");
    let dir_text = dir.to_string_lossy().into_owned();
    let provider: SharedHistoryProvider = Rc::new(RefCell::new(ListProvider {
        entries: vec!["echo alpha".to_string(), "echo beta".to_string()],
    }));
    let mut session = Session::builder()
        .env("OUT", dir_text)
        .history_provider(provider)
        .build()
        .expect("session builds");

    // `!!` resolves against the provider's list (the newest entry).
    session.run("set -H", &opts()).expect("histexpand on");
    assert_eq!(
        session.prepare_line("!!"),
        PreparedLine::Execute("echo beta".to_string())
    );

    // A script that uses `history` is routed to the history
    // driver, and the builtin reads the provider's list.
    let outcome = session
        .run("history > \"$OUT/hist.txt\"", &opts())
        .expect("history run");
    assert_eq!(outcome.status, 0);
    let text = read(&dir, "hist.txt");
    assert!(
        text.contains("echo alpha"),
        "provider entry listed: {text:?}"
    );
    assert!(
        text.contains("echo beta"),
        "provider entry listed: {text:?}"
    );

    // The session-history view is the distinct list face.
    assert!(session.history_entries().is_none());
    session.set_history_entries(vec!["one".to_string(), "two".to_string()]);
    assert_eq!(
        session.history_entries(),
        Some(vec!["one".to_string(), "two".to_string()])
    );
}

// ---------------------------------------------------------------------------
// The external-command capability: the handler's decision is the result.
// ---------------------------------------------------------------------------

struct Intercept;

impl ExternalCommandHandler for Intercept {
    fn handle_command(
        &mut self,
        argv: &[String],
        _env: &HashMap<String, String>,
    ) -> Option<HostExternalCommandOutput> {
        if argv.first().map(String::as_str) == Some("cat") {
            Some(HostExternalCommandOutput {
                stdout: b"from the host\n".to_vec(),
                stderr: Vec::new(),
                status: 42,
            })
        } else {
            None
        }
    }
}

#[test]
fn external_command_handler_decides_for_its_commands() {
    let dir = temp_dir("extcmd");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", dir_text)
        .external_command_handler(Box::new(Intercept))
        .build()
        .expect("session builds");
    let outcome = session
        .run(
            "cat /dev/null > \"$OUT/host.txt\"; printf '%s' \"$?\" > \"$OUT/host.rc\"",
            &opts(),
        )
        .expect("host command run");
    assert_eq!(outcome.status, 0);
    assert_eq!(read(&dir, "host.txt"), "from the host\n");
    assert_eq!(read(&dir, "host.rc"), "42");
}

// ---------------------------------------------------------------------------
// Startup sourcing: the RcPolicy face, custom and default.
// ---------------------------------------------------------------------------

struct OneFile {
    file: PathBuf,
    classes: Rc<RefCell<Vec<StartupClass>>>,
}

impl RcPolicy for OneFile {
    fn startup_files(&mut self, class: StartupClass, _context: &StartupContext) -> Vec<PathBuf> {
        self.classes.borrow_mut().push(class);
        vec![self.file.clone()]
    }
}

#[test]
fn rc_policy_decides_and_default_lists_source() {
    // Custom policy: its file is sourced with startup semantics.
    let dir = temp_dir("rcpolicy");
    let rc = dir.join("myrc");
    std::fs::write(&rc, "RC_MARKER=from-custom-policy\n").expect("rc file");
    let classes = Rc::new(RefCell::new(Vec::new()));
    let mut session = Session::builder()
        .rc_policy(Box::new(OneFile {
            file: rc,
            classes: classes.clone(),
        }))
        .build()
        .expect("session builds");
    let outcome = session
        .source_startup_files(StartupClass::InteractiveRc)
        .expect("sourcing succeeds");
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(
        session.variables().resolved_value("RC_MARKER").as_deref(),
        Some("from-custom-policy")
    );
    assert_eq!(classes.borrow().as_slice(), [StartupClass::InteractiveRc]);

    // Default policy: the engine's own invocation lists — a
    // $HOME/.bashrc in a seeded HOME is the personal rc.
    let home = temp_dir("default-rc");
    std::fs::write(home.join(".bashrc"), "DEFAULT_RC_MARKER=from-bashrc\n").expect("bashrc");
    let mut session = Session::builder()
        .env("HOME", home.to_string_lossy().into_owned())
        .build()
        .expect("session builds");
    let outcome = session
        .source_startup_files(StartupClass::InteractiveRc)
        .expect("default sourcing succeeds");
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(
        session
            .variables()
            .resolved_value("DEFAULT_RC_MARKER")
            .as_deref(),
        Some("from-bashrc")
    );
}

// ---------------------------------------------------------------------------
// Interactive line running: prepare + run in one call.
// ---------------------------------------------------------------------------

#[test]
fn run_line_records_and_runs() {
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.run_line("LINE_VAR=via-run-line").expect("run_line");
    assert_eq!(outcome.status, 0);
    assert_eq!(
        session.variables().resolved_value("LINE_VAR").as_deref(),
        Some("via-run-line")
    );
}

// ---------------------------------------------------------------------------
// Close: the finish machinery's duties are the contract's (§5.1).
// ---------------------------------------------------------------------------

#[cfg(unix)]
const EMBEDDED_TERMSIG_CHILD_ENV: &str = "RUBASH_SESSION_API_EMBEDDED_TERMSIG_CHILD";
#[cfg(unix)]
const EMBEDDED_TERMSIG_DIR_ENV: &str = "RUBASH_SESSION_API_EMBEDDED_TERMSIG_DIR";

/// rubash#4211: an embedded Session reports a termsig finish as
/// 128+sig; it must not re-raise the signal or exit the host process.
/// The body runs in a re-executed test process so the pre-fix failure
/// mode (death by SIGTERM) is observable as the child's wait status
/// instead of killing the whole integration-test harness.
#[cfg(unix)]
fn embedded_termsig_close_child(dir: &Path) {
    let expected = 128 + libc::SIGTERM;
    let mut session = Session::builder()
        .env("OUT", dir.to_string_lossy().into_owned())
        .build()
        .expect("session builds");
    session
        .run("trap 'echo trapped > \"$OUT/trap.txt\"' EXIT", &opts())
        .expect("trap run");
    session.inject_signal(libc::SIGTERM);
    let outcome = session
        .run("true", &opts())
        .expect("termsig adjudication run");
    assert_eq!(
        outcome.status, expected,
        "the queued termsig must adjudicate before close: {:?}",
        outcome.classification
    );

    let report = session.close_with_report();
    assert_eq!(report.status, expected);
    assert_eq!(read(dir, "trap.txt"), "trapped\n");
    println!("embedded termsig close returned {expected}");
}

#[cfg(unix)]
#[test]
fn embedded_session_termsig_close_does_not_kill_host_process() {
    if std::env::var_os(EMBEDDED_TERMSIG_CHILD_ENV).is_some() {
        let dir =
            PathBuf::from(std::env::var_os(EMBEDDED_TERMSIG_DIR_ENV).expect("child temp dir env"));
        embedded_termsig_close_child(&dir);
        return;
    }

    let dir = temp_dir("embedded-termsig-close");
    let mut command = std::process::Command::new(std::env::current_exe().expect("test executable"));
    command
        .arg("--exact")
        .arg("embedded_session_termsig_close_does_not_kill_host_process")
        .arg("--nocapture")
        .env(EMBEDDED_TERMSIG_CHILD_ENV, "1")
        .env(EMBEDDED_TERMSIG_DIR_ENV, &dir);
    let output = command.output().expect("run embedded-close child");
    assert!(
        output.status.success(),
        "embedded host must survive close and report 128+SIGTERM; status {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn close_runs_exit_trap_and_persistent_procsub_delivery() {
    let dir = temp_dir("close");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", dir_text)
        .build()
        .expect("session builds");
    session
        .run("trap 'echo trapped > \"$OUT/trap.txt\"' EXIT", &opts())
        .expect("trap run");
    // The consumption audit's data-loss shape: a persistent
    // output process substitution whose consumer only runs
    // when the finish machinery closes it at close().
    session
        .run(
            "exec > >(cat > \"$OUT/proc.txt\"); echo hello-procsub",
            &opts(),
        )
        .expect("procsub run");
    let status = session.close();
    assert_eq!(status, 0);
    assert_eq!(read(&dir, "trap.txt"), "trapped\n");
    assert_eq!(read(&dir, "proc.txt"), "hello-procsub\n");
}

// ---------------------------------------------------------------------------
// niubash#627: the fd-table enumeration face host completion reads.
// ---------------------------------------------------------------------------

#[test]
fn open_fds_reflect_the_session_fd_table() {
    use std::collections::BTreeSet;

    let mut session = Session::builder().build().expect("session builds");
    // The live set always holds the standard trio. It can also hold
    // descriptors the host process itself inherited open, which the
    // executor adopts into the table (rubash#1557) — /dev/fd shows
    // those too, so the exact fresh set is environment-dependent
    // and the pin works in deltas from the session's own baseline.
    let baseline: BTreeSet<u32> = session.executor().open_fds().into_iter().collect();
    assert!(
        baseline.is_superset(&BTreeSet::from([0, 1, 2])),
        "standard trio present: {baseline:?}"
    );
    // `exec 3>` is a persistent redirection: the fd joins the table
    // (and therefore the /dev/fd namespace completion enumerates).
    let outcome = session
        .run("exec 3>/dev/null", &opts())
        .expect("exec run succeeds");
    assert_eq!(outcome.status, 0);
    let with3: BTreeSet<u32> = session.executor().open_fds().into_iter().collect();
    assert_eq!(
        with3,
        baseline.union(&BTreeSet::from([3])).copied().collect()
    );
    // Closing it removes it again — the dynamic tier tracks the
    // table, not a name list.
    let outcome = session
        .run("exec 3>&-", &opts())
        .expect("close run succeeds");
    assert_eq!(outcome.status, 0);
    let closed: BTreeSet<u32> = session.executor().open_fds().into_iter().collect();
    assert_eq!(
        closed,
        baseline.difference(&BTreeSet::from([3])).copied().collect()
    );
}

// ---------------------------------------------------------------------------
// rubash#2001: Session::call_function_with_env — the env channel
// §8's mapping row covers for the call_function pair. Before this
// face existed, a host injecting per-call variables (niubash's
// compdef NIU_COMP_WORDS / NIU_COMP_CWORD) had to drop to the
// tier-C seam; these tests pin the contract surface itself.
// ---------------------------------------------------------------------------

#[test]
fn issue2001_env_channel_binds_for_the_call_and_rolls_back() {
    let dir = temp_dir("i2001-rollback");
    let dir_text = dir.to_string_lossy().into_owned();
    let mut session = Session::builder()
        .env("OUT", dir_text)
        .env("CTX", "base")
        .build()
        .expect("session builds");
    session
        .run(
            "probe() { printf '%s:%s' \"$CTX\" \"$1\" > \"$OUT/seen.txt\"; CTX=changed; SIDE=kept; return 7; }",
            &opts(),
        )
        .expect("function definition run");

    let status = session
        .call_function_with_env("probe", ["alpha"], [("CTX", "temp")])
        .expect("call succeeds");
    assert_eq!(status, 7);
    // The function saw the channel value (and its argument).
    assert_eq!(read(&dir, "seen.txt"), "temp:alpha");
    // The channel name is restored to its pre-call value even
    // though the function reassigned it mid-call...
    assert_eq!(
        session.variables().resolved_value("CTX").as_deref(),
        Some("base")
    );
    // ...while the function's unrelated side effect persists.
    assert_eq!(
        session.variables().resolved_value("SIDE").as_deref(),
        Some("kept")
    );
}

#[test]
fn issue2001_env_channel_previously_unset_name_is_unset_again_after() {
    let mut session = Session::builder().build().expect("session builds");
    session
        .run("mark2() { SEEN_FRESH=${FRESH-unset}; }", &opts())
        .expect("function definition run");
    session
        .call_function_with_env("mark2", &[] as &[&str], [("FRESH", "x")])
        .expect("call succeeds");
    assert_eq!(
        session.variables().resolved_value("SEEN_FRESH").as_deref(),
        Some("x")
    );
    // FRESH was unset before the call: rollback removes it, it
    // does not linger as set-but-empty.
    assert_eq!(session.variables().resolved_value("FRESH"), None);
    assert!(session.run("[[ -v FRESH ]]", &opts()).expect("run").status != 0);
}

#[test]
fn issue2001_env_channel_empty_string_is_set_but_empty() {
    let mut session = Session::builder().build().expect("session builds");
    session
        .run(
            "probe() { SEEN_EMPTY=${CH_EMPTY+set}; SEEN_ABSENT=${CH_ABSENT+set}; }",
            &opts(),
        )
        .expect("function definition run");
    session
        .call_function_with_env("probe", &[] as &[&str], [("CH_EMPTY", "")])
        .expect("call succeeds");
    // A channel value of "" is a set-but-empty binding for the
    // call...
    assert_eq!(
        session.variables().resolved_value("SEEN_EMPTY").as_deref(),
        Some("set")
    );
    // ...distinct from a name the channel never mentioned: the
    // probe assigned the (empty) expansion, so the marker itself is
    // set-but-empty rather than "set".
    assert_eq!(
        session.variables().resolved_value("SEEN_ABSENT").as_deref(),
        Some("")
    );
    assert_eq!(session.variables().resolved_value("CH_EMPTY"), None);
}

#[test]
fn issue2001_env_channel_nested_calls_compose() {
    let mut session = Session::builder()
        .env("X", "session")
        .build()
        .expect("session builds");
    session
        .run(
            "inner() { SEEN_INNER=$X; }; outer() { SEEN_OUTER=$X; inner; }",
            &opts(),
        )
        .expect("function definition run");
    // The channel binding is live for the whole call tree: the
    // outer function and the function it calls both see it,
    // shadowing the session value.
    session
        .call_function_with_env("outer", &[] as &[&str], [("X", "call")])
        .expect("call succeeds");
    assert_eq!(
        session.variables().resolved_value("SEEN_OUTER").as_deref(),
        Some("call")
    );
    assert_eq!(
        session.variables().resolved_value("SEEN_INNER").as_deref(),
        Some("call")
    );
    // After the call the session value is back, and a plain
    // call_function (no channel) observes exactly that.
    assert_eq!(
        session.variables().resolved_value("X").as_deref(),
        Some("session")
    );
    session
        .call_function("inner", &[] as &[&str])
        .expect("plain call");
    assert_eq!(
        session.variables().resolved_value("SEEN_INNER").as_deref(),
        Some("session")
    );
}

#[test]
fn issue2001_env_channel_compdef_shape_round_trips_through_the_views() {
    // The consumer shape that motivated the channel: the host
    // injects NIU_COMP_WORDS / NIU_COMP_CWORD, the function
    // writes its result to a plain variable, and the host reads
    // the result back through the variables view — no seam.
    let mut session = Session::builder().build().expect("session builds");
    session
        .run(
            "comp() { NIU_COMP_RESULT=\"w:${NIU_COMP_WORDS}|c:${NIU_COMP_CWORD}\"; }",
            &opts(),
        )
        .expect("function definition run");
    session
        .call_function_with_env(
            "comp",
            std::iter::empty::<&str>(),
            [("NIU_COMP_WORDS", "gi st"), ("NIU_COMP_CWORD", "1")],
        )
        .expect("call succeeds");
    assert_eq!(
        session
            .variables()
            .resolved_value("NIU_COMP_RESULT")
            .as_deref(),
        Some("w:gi st|c:1")
    );
    // The injected names were channel-bound only: neither
    // lingers in the session afterwards.
    assert_eq!(session.variables().resolved_value("NIU_COMP_WORDS"), None);
    assert_eq!(session.variables().resolved_value("NIU_COMP_CWORD"), None);
}

#[test]
fn issue2001_env_channel_missing_function_applies_nothing() {
    let mut session = Session::builder().build().expect("session builds");
    let result = session.call_function_with_env(
        "no_such_function_2001",
        &[] as &[&str],
        [("SHOULD_NOT_STICK", "x")],
    );
    assert!(result.is_err());
    assert_eq!(session.variables().resolved_value("SHOULD_NOT_STICK"), None);
}

/// rubash#3605 class B: Session::run takes the grouped driver whenever
/// expand_aliases is live at submission start — even with an empty
/// alias table. GNU's reader is incremental (evalstring.c
/// parse_and_execute) and the alias gate is live on every token
/// (parse.y:5759); a non-interactive posix shell has expand_aliases =
/// posixly_correct (shell.c:1853 init_noninteractive), so `alias
/// for=echo` on line 1 must be in the table when `al for` is read on
/// line 2 — and under the posix reserved-word-first order
/// (parse.y:5751-5755) `for` stays the loop keyword. The empty-table
/// shortcut sent this shape down the whole-source route, whose
/// word-level alias fallback expanded `for` to `echo` and broke the
/// loop with a syntax error (the niubash host's `-o posix -c` path
/// reproduces this through this contract).
#[test]
fn posix_run_expands_aliases_defined_in_the_same_submission() {
    let dir = temp_dir("posix-alias-live-empty-table");
    let mut session = Session::builder()
        .working_directory(&dir)
        .build()
        .expect("session builds");
    session.options().set("posix", true);
    // Redirect through a RELATIVE spelling: the session's
    // working_directory is `dir`, and an absolute Windows path
    // (`C:\...`) embedded in shell text loses its backslashes to
    // quote removal — the pin must mean the same thing on every host.
    let script = concat!(
        "alias al=\" \"\n",
        "alias foo=bar\n",
        "alias for=echo\n",
        "al for foo in v\n",
        "do echo foo=$foo bar=$bar\n",
        "done >out.txt"
    );
    let outcome = session.run(script, &opts()).expect("run");
    assert_eq!(outcome.status, 0, "{:?}", outcome.classification);
    assert_eq!(read(&dir, "out.txt"), "foo=v bar=\n");
}

/// rubash#4205: concurrent `Session` threads mutating exported variables,
/// `PATH`, and `LC_ALL` must never mutate the host process environment or
/// leak state across sessions, even while host threads hammer `std::env::var`.
#[test]
fn concurrent_sessions_and_host_env_var_readers_do_not_cross_talk() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};

    const SESSIONS: usize = 4;
    const ITERS: usize = 40;
    const SHARED_KEY: &str = "RUBASH_4205_STRESS_SHARED";
    const PER_SESS_KEY: &str = "RUBASH_4205_STRESS_MINE";

    assert!(
        std::env::var_os(SHARED_KEY).is_none(),
        "{SHARED_KEY} must not be pre-set in host environment"
    );

    let done = Arc::new(AtomicBool::new(false));
    let start_barrier = Arc::new(Barrier::new(SESSIONS + 2));

    std::thread::scope(|scope| {
        let mut reader_handles = Vec::new();
        for _ in 0..2 {
            let done = Arc::clone(&done);
            let barrier = Arc::clone(&start_barrier);
            reader_handles.push(scope.spawn(move || {
                barrier.wait();
                let mut reads = 0usize;
                while !done.load(Ordering::Acquire) {
                    assert!(
                        std::env::var(SHARED_KEY).is_err(),
                        "host std::env::var observed session-exported {SHARED_KEY}"
                    );
                    assert!(
                        std::env::var(PER_SESS_KEY).is_err(),
                        "host std::env::var observed session-exported {PER_SESS_KEY}"
                    );
                    if let Ok(path) = std::env::var("PATH") {
                        assert!(
                            !path.contains("rubash_4205_sess_"),
                            "host PATH observed session mutation: {path}"
                        );
                    }
                    reads += 1;
                    if reads.is_multiple_of(64) {
                        std::thread::yield_now();
                    }
                }
                assert!(reads > 0);
            }));
        }

        let mut session_handles = Vec::new();
        for sid in 0..SESSIONS {
            let barrier = Arc::clone(&start_barrier);
            session_handles.push(scope.spawn(move || {
                let mut session = Session::builder().build().expect("session builds");
                barrier.wait();
                for iter in 0..ITERS {
                    let expected_shared = format!("s{sid}_i{iter}");
                    let expected_mine = format!("mine_{sid}_{iter}");
                    let script = format!(
                        "export {SHARED_KEY}={expected_shared}\n\
                         export {PER_SESS_KEY}={expected_mine}\n\
                         export LC_ALL=C\n\
                         export PATH=\"/tmp/rubash_4205_sess_{sid}:$PATH\"\n\
                         sub_val=$(printf '%s' \"${SHARED_KEY}\")\n\
                         [ \"$sub_val\" = \"{expected_shared}\" ]\n"
                    );
                    let outcome = session.run(&script, &opts()).expect("session run");
                    assert_eq!(
                        outcome.status, 0,
                        "session {sid} iter {iter} failed: {:?}",
                        outcome.classification
                    );
                    assert_eq!(
                        session.variables().resolved_value(SHARED_KEY).as_deref(),
                        Some(expected_shared.as_str())
                    );
                    assert_eq!(
                        session.variables().resolved_value(PER_SESS_KEY).as_deref(),
                        Some(expected_mine.as_str())
                    );

                    let unset_script = format!("unset {SHARED_KEY} {PER_SESS_KEY}");
                    let unset_outcome = session.run(&unset_script, &opts()).expect("unset run");
                    assert_eq!(unset_outcome.status, 0);
                    assert_eq!(session.variables().resolved_value(SHARED_KEY), None);
                }
                assert_eq!(session.close(), 0);
            }));
        }

        for h in session_handles {
            h.join().expect("session thread panicked");
        }
        done.store(true, Ordering::Release);
        for h in reader_handles {
            h.join().expect("host env reader thread panicked");
        }
    });
}

// ---------------------------------------------------------------------------
// rubash#4249 Phase 1: the API-only host reader, pending-trap poll,
// Send+Sync console-signal handle, the script-route admission
// predicates, the builtin-table export, the HISTSIZE value rule,
// and the scattered executor faces as contract values. This section
// is the unixwin/niubash#1121 seam-closure gate on the engine side:
// a host drives every one of these through rubash::api alone, and
// this file proves the contract shapes carry the facts.
// ---------------------------------------------------------------------------

mod phase1_faces {
    use rubash::api::{
        builtin_command_names, history_size_limit, AstRunOutcome, ConsoleSignalHandle, Session,
    };

    #[test]
    fn host_supplied_cancellation_is_distinct_from_sigint() {
        use rubash::api::{CancelToken, Flow};

        let token = CancelToken::new();
        let mut session = Session::builder()
            .cancel_token(token.clone())
            .build()
            .unwrap();
        token.cancel();
        assert!(session.cancellation_token().is_cancelled());
        let outcome = session.run_line(":").unwrap();
        assert_eq!(outcome.flow, Flow::Cancelled);
        assert!(outcome.classification.cancelled);
        assert!(!outcome.classification.signal_discard);
        assert_ne!(outcome.status, 130);

        token.reset();
        let resumed = session.run_line("RESULT=resumed").unwrap();
        assert!(!resumed.classification.cancelled);
        assert_eq!(
            session.variables().resolved_value("RESULT").as_deref(),
            Some("resumed")
        );
    }

    #[test]
    fn prepared_history_runs_one_alias_pass_at_the_document_offset() {
        use super::{ListProvider, PreparedLine, RunOptions};
        use rubash::api::InvocationShape;
        use std::{cell::RefCell, rc::Rc};

        let history = Rc::new(RefCell::new(ListProvider {
            entries: vec!["stamp".into()],
        }));
        let mut session = Session::builder()
            .invocation_shape(InvocationShape::interactive())
            .history_provider(history.clone())
            .build()
            .unwrap();
        session
            .run(
                "set -H; shopt -s expand_aliases; stamp() { RESULT=$1:$2; }",
                &RunOptions::new(),
            )
            .unwrap();
        // Self-reference is suppressed for one reader pass. A second
        // expansion would pass "once once" instead of "once <line>".
        session.views().define_alias("stamp", "stamp once");
        assert_eq!(session.options().get("expand_aliases"), Some(true));
        // The host editor saves the raw line before submitting it.
        let raw = "!! $LINENO";
        history.borrow_mut().entries.push(raw.into());
        let PreparedLine::Execute(text) = session.prepare_line(raw) else {
            panic!("valid history reference discarded");
        };
        assert_eq!(text, "stamp $LINENO");
        assert_eq!(session.token_view(&text).tokens[0].text, "stamp");
        assert!(!session.parse(&text, None).unwrap().needs_more_input());
        let mut opts = RunOptions::new();
        opts.interactive = true;
        opts.line_offset = 40;
        opts.source_name = Some("host.sh".into());
        let result = session.run(&text, &opts).unwrap();
        assert_eq!(result.status, 0);
        assert_eq!(
            session.variables().resolved_value("RESULT").as_deref(),
            Some("once:41")
        );
        assert_eq!(history.borrow().entries, ["stamp", "stamp $LINENO"]);

        let missing = "!999999";
        history.borrow_mut().entries.push(missing.into());
        assert_eq!(session.prepare_line(missing), PreparedLine::Discard);
        assert_eq!(history.borrow().entries, ["stamp", "stamp $LINENO"]);
    }

    #[test]
    fn parse_abort_reports_the_document_line_once_and_allows_another_submission() {
        use super::{RunOptions, Sink};
        use std::{cell::RefCell, rc::Rc};

        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut session = Session::builder()
            .diagnostic_sink(Box::new(Sink { seen: seen.clone() }))
            .build()
            .unwrap();
        let mut opts = RunOptions::new();
        opts.source_name = Some("host.sh".into());
        opts.line_offset = 40;
        let result = session.run("echo ;;", &opts).unwrap();
        assert_eq!(result.status, 2);
        assert!(result.classification.parse_error);
        assert!(!result.classification.signal_discard);
        assert_eq!(result.diagnostics.len(), 1);
        assert_eq!(result.diagnostics[0].line, Some(41));
        assert_eq!(
            result.diagnostics[0].source_name.as_deref(),
            Some("host.sh")
        );
        assert_eq!(*seen.borrow(), result.diagnostics);
        assert!(!session.take_classification().parse_error);
        assert_eq!(session.run_line(":").unwrap().status, 0);
    }

    #[test]
    fn offline_command_binding_round_trips_through_the_editor() {
        use rubash::api::{bind, BindKindView, BindXRunOutcome};

        let (key, command) = bind::parse_unix_command_spec(
            r#""\C-r": READLINE_LINE=edited; READLINE_POINT=3; READLINE_MARK=1"#,
        )
        .unwrap();
        let mut session = Session::builder().build().unwrap();
        assert!(session.is_known_keymap("emacs-standard"));
        assert!(!session.is_known_keymap("missing"));
        assert_eq!(
            bind::format_invalid_keymap("missing"),
            "`missing': invalid keymap name"
        );
        session.register_binding(
            &key,
            BindKindView::Execute { command },
            Some("emacs-standard"),
        );
        let view = session.bind_view();
        let entry = view
            .entries
            .iter()
            .find(|e| e.keyseq == key && e.keymap == "emacs-standard")
            .unwrap();
        let BindKindView::Execute { command } = &entry.kind else {
            panic!("expected a command binding")
        };
        let edit: BindXRunOutcome = session.run_bind_x_command(command, "old", 2, 0);
        assert_eq!(edit.status, 0);
        assert!(!edit.interrupted);
        assert_eq!(edit.line.as_deref(), Some("edited"));
        assert_eq!((edit.point, edit.mark), (Some(3), Some(1)));
        assert!(session
            .variables()
            .resolved_value("READLINE_LINE")
            .is_none());
    }

    #[test]
    fn redirected_script_reader_and_finish_use_session_state() {
        let mut session = Session::builder()
            .environment([("HOST_INPUT", "next")])
            .build()
            .unwrap();
        assert_eq!(
            session
                .run_line(r#"trap 'exit 7' EXIT; exec <<<"$HOST_INPUT""#)
                .unwrap()
                .status,
            0
        );
        let mut line = String::new();
        assert_eq!(session.script_fd0_line(&mut line), Some(5));
        assert_eq!(line, "next\n");
        assert_eq!(session.script_fd0_line(&mut line), Some(0));
        let finish = session.begin_finish(0).finish_all();
        assert!(finish.trap_ran);
        assert_eq!(finish.status, 7);
    }

    #[test]
    fn console_forwarding_and_idle_trap_flow() {
        // The mailbox is process-wide. Isolate it even under parallel libtest.
        const CHILD: &str = "RUBASH_HOST_POLL_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(std::thread::current().name().expect("libtest test name"))
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let mut session = Session::builder().interactive(true).build().unwrap();
        // ExitCode alone cannot distinguish a discarded input from an exit.
        session.interrupt();
        assert_eq!(session.poll_pending_traps(), AstRunOutcome::ExitCode(130));
        assert!(session.take_classification().signal_discard);
        assert!(!session.take_classification().signal_discard);

        assert_eq!(
            session
                .run_line("hits=0; trap 'hits=$((hits+1))' INT")
                .unwrap()
                .status,
            0
        );
        let handle = session.console_signal_handle();
        std::thread::spawn(move || {
            assert!(!handle.offer_console_stop());
            assert!(!handle.offer_console_quit());
            handle.console_interrupt();
        })
        .join()
        .unwrap();
        assert_eq!(session.poll_pending_traps(), AstRunOutcome::Completed);
        let expected = if cfg!(unix) { "0" } else { "1" };
        assert_eq!(
            session.variables().resolved_value("hits").as_deref(),
            Some(expected)
        );
        assert_eq!(session.run_line("trap 'exit 130' INT").unwrap().status, 0);
        session.interrupt();
        assert_eq!(session.poll_pending_traps(), AstRunOutcome::ExitCode(130));
        assert!(!session.take_classification().signal_discard);
        assert_eq!(session.poll_pending_traps(), AstRunOutcome::Completed);
    }

    #[test]
    fn poll_pending_traps_runs_nothing_and_leaves_no_trace() {
        let mut session = Session::builder().build().expect("session builds");
        session.set_last_status(9);

        // The empty-program poll dispatches nothing: no trap, no
        // hook, no synthetic command, and the seeded status stands.
        assert_eq!(session.poll_pending_traps(), AstRunOutcome::Completed);
        assert_eq!(session.last_status(), 9);
    }

    #[test]
    fn console_signal_handle_is_send_sync_and_inert_without_a_wait() {
        let session = Session::builder().build().expect("session builds");
        let handle = session.console_signal_handle();

        // The reason the handle exists: it crosses thread
        // boundaries, where the !Send Session cannot.
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ConsoleSignalHandle>();

        // The stop/quit offers are accept handshakes over the
        // engine's foreground-wait windows: with no wait armed
        // (the shell holds the terminal) both refuse, on every
        // platform, and a refused offer enqueues nothing.
        // console_interrupt is deliberately not called here: it
        // notes the process-level mailbox, and this suite's other
        // tests run sessions on parallel threads — the engine's
        // own driver tests cover the note behind their arm lock.
        assert!(!handle.offer_console_stop());
        assert!(!handle.offer_console_quit());

        // Direct construction reaches the same process-level
        // channels (the handle is not pinned to a session).
        let direct = ConsoleSignalHandle::new();
        assert!(!direct.offer_console_stop());
    }

    #[test]
    fn script_route_predicates_mirror_the_engine_gates() {
        // The heredoc arm: a quoted delimiter whose quote never
        // closes is an unclosed read; a closed heredoc is not.
        assert!(rubash::api::syntax::heredoc_delimiter_unclosed(
            "cat <<'EOFX"
        ));
        assert!(!rubash::api::syntax::heredoc_delimiter_unclosed(
            "cat <<'EOFX'\nbody\nEOFX"
        ));

        assert!(rubash::api::syntax::has_unclosed_input_syntax(
            "echo \"unclosed",
            false
        ));
        assert!(!rubash::api::syntax::has_unclosed_input_syntax(
            "echo \"closed\"",
            false
        ));

        assert!(rubash::api::syntax::script_uses_history(
            "set -H\nhistory -s x"
        ));
        assert!(!rubash::api::syntax::script_uses_history("echo plain"));

        // Defining an alias does not by itself need read-time
        // expansion (GNU: the definition is executor-side); turning
        // the shopt on in the text does.
        assert!(rubash::api::syntax::script_uses_aliases(
            "shopt -s expand_aliases",
            false
        ));
        assert!(
            rubash::api::syntax::script_uses_aliases("g status", true),
            "alias live at reader start needs read-time expansion"
        );
        assert!(!rubash::api::syntax::script_uses_aliases(
            "echo plain",
            false
        ));
    }

    #[test]
    fn builtin_table_export_is_sorted_and_names_builtins() {
        let names = builtin_command_names();
        assert!(!names.is_empty());
        assert!(
            names.windows(2).all(|pair| pair[0] <= pair[1]),
            "the exported table stays sorted (binary-search ready)"
        );
        assert!(names.contains(&"echo"));
    }

    #[test]
    fn history_size_limit_is_the_histsize_value_rule() {
        assert_eq!(history_size_limit(None), None);
        assert_eq!(history_size_limit(Some("")), None);
        assert_eq!(history_size_limit(Some("not-a-number")), None);
        assert_eq!(history_size_limit(Some("-3")), None);
        assert_eq!(history_size_limit(Some("500")), Some(500));
    }

    #[test]
    fn script_path_and_fd0_faces_answer_off_the_session() {
        let mut session = Session::builder().build().expect("session builds");

        // A slash-less miss that exists on PATH resolves; a name
        // with a separator is not PATH-searched; a slash-less miss
        // that exists nowhere is None.
        let probe = if cfg!(windows) { "cmd" } else { "sh" };
        let found = session.find_script_on_path(probe);
        assert!(found.is_some(), "{probe} resolves through PATH");
        assert!(session
            .find_script_on_path("definitely_missing_script_xyz")
            .is_none());

        // fd 0 is the process's real stdin here: the face reports
        // None and the caller keeps reading for itself.
        let mut line = String::new();
        assert_eq!(session.script_fd0_line(&mut line), None);

        // A pure read: no hangup mark pending on a fresh session.
        assert!(!session.hangup_death_pending());
    }

    #[test]
    fn bind_helpers_publish_through_the_api_module() {
        // The re-exports are the builtin's own parsers and tables:
        // a host parses a binding spec and formats a dump line with
        // the same code `bind` runs.
        let spec = rubash::api::bind::parse_unix_command_spec("\"\\C-r\": printf 'hi\\n'");
        assert!(spec.is_ok());

        let positional =
            rubash::api::bind::parse_positional_binding("\"\\C-a\": beginning-of-line");
        assert!(positional.is_ok());

        assert_eq!(
            rubash::api::bind::format_macro_plain("\\C-t", "text"),
            "\\C-t outputs text"
        );
        assert_eq!(
            rubash::api::bind::format_variable_plain("editing-mode", "emacs"),
            "editing-mode is set to `emacs'"
        );

        assert!(rubash::api::bind::READLINE_FUNCTIONS.contains(&"beginning-of-line"));
        assert!(
            !rubash::api::bind::DEFAULT_FUNCTION_BINDINGS.is_empty(),
            "the default function table carries the GNU defaults"
        );

        // The inputrc reader runs offline: an env snapshot and an
        // include loader, no session.
        let env = rubash::api::bind::InputrcEnv {
            term: Some("xterm"),
            editing_mode: None,
        };
        let parsed = rubash::api::bind::parse_inputrc_with_env(
            "set editing-mode vi\nControl-a: beginning-of-line\n",
            "fixture-inputrc",
            &env,
            &mut |_| None,
        );
        assert_eq!(
            parsed
                .variables
                .iter()
                .find(|(name, _)| name == "editing-mode"),
            Some(&("editing-mode".to_string(), "vi".to_string())),
            "the inputrc body parses to variables and bindings"
        );

        // The offline reader's set-keyword rule.
        assert_eq!(
            rubash::api::bind::strip_set_keyword("set editing-mode vi"),
            Some("editing-mode vi")
        );
        assert_eq!(
            rubash::api::bind::strip_set_keyword("Control-a: beginning-of-line"),
            None
        );
    }
}

#[test]
fn handler_shares_state_and_receives_the_executing_directory() {
    struct Track(Vec<PathBuf>);
    impl ExternalCommandHandler for Track {
        fn handle_command(
            &mut self,
            _: &[String],
            _: &HashMap<String, String>,
        ) -> Option<HostExternalCommandOutput> {
            panic!("session must supply the working directory")
        }
        fn handle_command_with_cwd(
            &mut self,
            _: &[String],
            _: &HashMap<String, String>,
            cwd: &Path,
        ) -> Option<HostExternalCommandOutput> {
            self.0.push(cwd.to_path_buf());
            Some(HostExternalCommandOutput {
                stdout: format!(
                    "{}:{}\n",
                    self.0.len(),
                    cwd.file_name().unwrap().to_string_lossy()
                )
                .into_bytes(),
                stderr: Vec::new(),
                status: 0,
            })
        }
    }
    let root = temp_dir("handler-cwd");
    let dir = root.join("outer");
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    let mut session = Session::builder()
        .working_directory(&dir)
        .external_command_handler(Box::new(Track(Vec::new())))
        .build()
        .unwrap();
    let outcome=session.run(r#"unset PWD; hostcmd > a; v=$(cd inner; unset PWD; hostcmd); echo "$v" > b; hostcmd > c"#,&opts()).unwrap();
    assert_eq!(outcome.status, 0);
    assert_eq!(read(&dir, "a"), "1:outer\n");
    assert_eq!(read(&dir, "b"), "2:inner\n");
    assert_eq!(read(&dir, "c"), "3:outer\n");
}

#[test]
fn buffered_host_pipeline_supplies_input_without_consuming_on_delegation() {
    use std::cell::Cell;

    struct CopyInput(Rc<Cell<bool>>);
    impl ExternalCommandHandler for CopyInput {
        fn handle_command(
            &mut self,
            _: &[String],
            _: &HashMap<String, String>,
        ) -> Option<HostExternalCommandOutput> {
            unreachable!()
        }
        fn handle_command_with_input(
            &mut self,
            argv: &[String],
            _: &HashMap<String, String>,
            _: &Path,
            input: Option<&[u8]>,
        ) -> Option<HostExternalCommandOutput> {
            if argv[0] != "hostcopy" {
                assert_eq!(input, Some(b"xyz".as_slice()));
                self.0.set(true);
                return None;
            }
            Some(HostExternalCommandOutput {
                stdout: input.unwrap_or(b"unavailable").to_vec(),
                stderr: Vec::new(),
                status: 0,
            })
        }
    }
    let root = temp_dir("handler-input");
    let delegated = Rc::new(Cell::new(false));
    // Use Cargo's shell as the reader so delegation needs no external cat.
    // Resolve its drive before switching to the session's temporary directory.
    let reader = std::path::absolute(env!("CARGO_BIN_EXE_rubash")).unwrap();
    let mut session = Session::builder()
        .env("HOST_READER", reader.to_str().unwrap())
        .working_directory(&root)
        .external_command_handler(Box::new(CopyInput(delegated.clone())))
        .build()
        .unwrap();
    let result = session
        .run(
            r#"printf 'abc def' | hostcopy > copied
printf xyz | "$HOST_READER" -c 'IFS= read -r line; printf %s "$line"' > delegated"#,
            &opts(),
        )
        .unwrap();
    assert_eq!(result.status, 0);
    assert_eq!(read(&root, "copied"), "abc def");
    assert!(delegated.get(), "the handler must get a chance to decline");
    assert_eq!(read(&root, "delegated"), "xyz");
}
