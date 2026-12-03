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
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use rubash::api::{
    Candidate, CommandEvent, CompletionProvider, Diagnostic, DiagnosticKind, DiagnosticSink,
    ExternalCommandHandler, Flow, HistoryProvider, HostExternalCommandOutput, PreparedLine,
    Program, RcPolicy, RunOptions, RunUnwind, Session, SessionEvents, SharedHistoryProvider,
    StartupClass, StartupContext,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("rubash-session-api-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn read(dir: &PathBuf, name: &str) -> String {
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

    let merged = session.complete("hos", 3);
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
fn embedded_termsig_close_child(dir: &PathBuf) {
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
    let outcome = session.run(&script, &opts()).expect("run");
    assert_eq!(outcome.status, 0, "{:?}", outcome.classification);
    assert_eq!(read(&dir, "out.txt"), "foo=v bar=\n");
}

// ---------------------------------------------------------------------------
// rubash#2376: the parsed-program route. A parsed unit runs on the same
// RunOutcome channel as source text — the host never matches the
// engine's error variants — and its read face is the tier-B view.
// ---------------------------------------------------------------------------

#[test]
fn issue2376_parse_program_runs_on_the_run_outcome_channel() {
    let mut session = Session::builder().build().expect("session builds");
    let source = "greeting=hello; f() { return 4; }; f";
    let program = session
        .parse_program(source, Some("unit.sh"))
        .expect("the program parses");
    assert_eq!(program.source_name(), Some("unit.sh"));
    assert_eq!(program.source_text(), Some(source));
    assert!(
        program.syntax().function_site("f").is_some(),
        "the program's tier-B view sees the definition"
    );
    let outcome = session
        .run_program(&program, &opts())
        .expect("a run of a parsed unit is an outcome, not an error");
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(outcome.status, 4);
    assert_eq!(session.last_status(), 4, "the settled status is $?");
    assert_eq!(session.variable_value("greeting").as_deref(), Some("hello"));
}

#[test]
fn issue2376_run_program_reports_exit_as_a_flow() {
    let mut session = Session::builder().build().expect("session builds");
    let program = session.parse_program("exit 7", None).expect("parses");
    let outcome = session.run_program(&program, &opts()).expect("outcome");
    assert_eq!(outcome.flow, Flow::ExitRequested(7));
    assert_eq!(outcome.status, 7);
    assert_eq!(outcome.classification.unwind, Some(RunUnwind::ExitJump));
    assert!(outcome.classification.exit_jump);
    // An exit is a flow the host acts on; the session itself lives.
    let next = session.run("true", &opts()).expect("the session is usable");
    assert_eq!(next.status, 0);
}

#[test]
fn issue2376_run_program_reaches_the_same_verdict_as_run() {
    // The same unit, once as text and once parsed: one settle, one
    // classification — the errexit unwind included.
    let source = "set -e; false; reached=yes";
    let mut by_text = Session::builder().build().expect("session builds");
    let text_outcome = by_text.run(source, &opts()).expect("outcome");
    let mut by_program = Session::builder().build().expect("session builds");
    let program = by_program.parse_program(source, None).expect("parses");
    let program_outcome = by_program.run_program(&program, &opts()).expect("outcome");
    assert_eq!(program_outcome.flow, text_outcome.flow);
    assert_eq!(program_outcome.status, text_outcome.status);
    assert_eq!(
        program_outcome.classification.unwind,
        text_outcome.classification.unwind
    );
    assert_eq!(
        program_outcome.classification.errexit_break,
        text_outcome.classification.errexit_break
    );
    assert_ne!(program_outcome.status, 0, "errexit ended the unit");
    assert_eq!(by_text.variable_value("reached"), None);
    assert_eq!(by_program.variable_value("reached"), None);
}

#[test]
fn issue2376_parse_program_fails_on_a_syntax_error_exactly_like_parse() {
    let mut session = Session::builder().build().expect("session builds");
    let source = "echo ok; if then";
    let program_failure = session
        .parse_program(source, Some("broken.sh"))
        .expect_err("a syntax error is a parse failure");
    let parse_failure = session
        .parse(source, Some("broken.sh"))
        .expect_err("the same failure");
    assert_eq!(program_failure, parse_failure);
    assert_eq!(program_failure.diagnostic().kind, DiagnosticKind::Parse);
}

#[test]
fn issue2376_tier_c_tree_round_trips_and_runs() {
    let mut session = Session::builder().build().expect("session builds");
    let parsed = session
        .parse_program("value=$((6 * 7))", None)
        .expect("parses");
    let program = Program::from_ast(parsed.into_ast());
    assert_eq!(program.source_text(), None, "a host tree carries no text");
    let outcome = session.run_program(&program, &opts()).expect("outcome");
    assert_eq!(outcome.flow, Flow::Completed);
    assert_eq!(session.variable_value("value").as_deref(), Some("42"));
}

#[derive(Default)]
struct ObservedEvents {
    before: Vec<String>,
    after: Vec<i32>,
    exits: Vec<i32>,
}

struct ProgramObserver(Rc<RefCell<ObservedEvents>>);

impl SessionEvents for ProgramObserver {
    fn before_command(&mut self, event: &CommandEvent) {
        self.0.borrow_mut().before.push(event.text.clone());
    }

    fn after_command(&mut self, _event: &CommandEvent, status: i32, _elapsed: Duration) {
        self.0.borrow_mut().after.push(status);
    }

    fn exit_requested(&mut self, status: i32) {
        self.0.borrow_mut().exits.push(status);
    }
}

#[test]
fn issue2376_run_program_drives_the_observer_like_run() {
    let log = Rc::new(RefCell::new(ObservedEvents::default()));
    let mut session = Session::builder()
        .events(Box::new(ProgramObserver(Rc::clone(&log))))
        .build()
        .expect("session builds");
    let program = session.parse_program("exit 5", None).expect("parses");
    session.run_program(&program, &opts()).expect("outcome");
    session.run("exit 6", &opts()).expect("outcome");
    let log = log.borrow();
    assert_eq!(log.before, vec!["exit 5".to_string(), "exit 6".to_string()]);
    assert_eq!(log.after, vec![5, 6]);
    assert_eq!(log.exits, vec![5, 6]);
}

// ---------------------------------------------------------------------------
// rubash#4249 Phase 1 (niubash#1121): the escape-hatch lifts — every
// face below used to be reachable only through the tier-C executor
// seam or an internal module.
// ---------------------------------------------------------------------------

#[test]
fn issue4249_builtin_command_names_is_the_sorted_builtin_table() {
    let names = rubash::api::builtin_command_names();
    for builtin in ["cd", "echo", "export", "trap"] {
        assert!(names.contains(&builtin), "{builtin} is a builtin");
    }
    assert!(
        !names.contains(&"ls"),
        "an external command is not a builtin"
    );
    assert!(
        names.windows(2).all(|pair| pair[0] <= pair[1]),
        "sorted, so a membership test can binary-search it"
    );
}

#[test]
fn issue4249_bind_toolkit_is_reachable_through_the_contract() {
    use rubash::api::bind::{
        format_invalid_keymap, format_macro_plain, format_variable_plain, parse_inputrc_with_env,
        parse_positional_binding, parse_unix_command_spec, strip_set_keyword, BindingSpec,
        InputrcEnv, DEFAULT_FUNCTION_BINDINGS, READLINE_FUNCTIONS,
    };
    assert!(READLINE_FUNCTIONS.contains(&"accept-line"));
    assert!(DEFAULT_FUNCTION_BINDINGS
        .iter()
        .any(|(seq, name)| *seq == "\\C-a" && *name == "beginning-of-line"));
    let parsed = parse_positional_binding("\"\\C-t\": \"text\"").expect("a macro binding parses");
    assert!(matches!(parsed.spec, BindingSpec::Macro { ref text } if text == "text"));
    let (_keyseq, command) =
        parse_unix_command_spec("\"\\C-x\": echo hi").expect("a bind -x spec parses");
    assert_eq!(command, "echo hi");
    assert!(strip_set_keyword("set bell-style none").is_some());
    assert!(strip_set_keyword("\"\\C-a\": beginning-of-line").is_none());
    assert_eq!(
        format_variable_plain("bell-style", "none"),
        "bell-style is set to `none'"
    );
    assert_eq!(format_macro_plain("\\C-t", "text"), "\\C-t outputs text");
    assert_eq!(
        format_invalid_keymap("bogus"),
        "`bogus': invalid keymap name"
    );
    let inputrc = parse_inputrc_with_env(
        "set bell-style none\n\"\\C-t\": \"text\"\n",
        "test.inputrc",
        &InputrcEnv::default(),
        &mut |_| None,
    );
    assert!(inputrc
        .variables
        .iter()
        .any(|(name, value)| name == "bell-style" && value == "none"));
    assert_eq!(inputrc.bindings.len(), 1);
    assert!(inputrc.diagnostics.is_empty(), "{:?}", inputrc.diagnostics);
}

#[test]
fn issue4249_execute_unix_command_runs_the_bind_x_protocol() {
    let mut session = Session::builder().build().expect("session builds");
    let outcome = session.execute_unix_command(
        "READLINE_LINE=\"$READLINE_LINE!\"; READLINE_POINT=2",
        "hello",
        5,
        0,
    );
    assert_eq!(outcome.line.as_deref(), Some("hello!"));
    assert_eq!(outcome.point, Some(2));
    assert_eq!(outcome.status, 0);
    assert!(!outcome.interrupted);
    assert_eq!(
        session.variable_value("READLINE_LINE"),
        None,
        "the READLINE_* variables exist only for the command's duration"
    );
}

#[test]
fn issue4249_read_bash_input_line_follows_a_retargeted_fd0() {
    let dir = temp_dir("bash-input-line");
    std::fs::write(dir.join("input.txt"), "first line\nsecond\n").expect("input file");
    let mut session = Session::builder()
        .working_directory(&dir)
        .build()
        .expect("session builds");
    // Relative spelling: see posix_run_expands_aliases_defined_in_the_same_submission.
    let outcome = session.run("exec 0<input.txt", &opts()).expect("run");
    assert_eq!(outcome.status, 0);
    let mut line = String::new();
    let read = session
        .read_bash_input_line(&mut line)
        .expect("fd 0 is retargeted, so the engine reads it");
    assert!(read > 0);
    assert_eq!(line.trim_end(), "first line");
    line.clear();
    session.read_bash_input_line(&mut line);
    assert_eq!(line.trim_end(), "second");
}

#[test]
fn issue4249_path_and_termsig_faces_answer_through_the_contract() {
    let session = Session::builder().build().expect("session builds");
    assert_eq!(
        session.find_path_file("no-such-script-rubash-4249.sh"),
        None
    );
    assert_eq!(
        session.terminating_signal(),
        None,
        "no signal death is pending on a fresh session"
    );
}
