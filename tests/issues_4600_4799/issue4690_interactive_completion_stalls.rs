//! Regression tests for rubash#4690: interactive PTY completion stalls on
//! cursor-left (`^B`) at-point completion, trailing `=` wordbreak delimiters,
//! and dynamic `-D -F` completion loaders returning exit status 124.

#[cfg(unix)]
#[test]
fn issue4690_pty_completion_at_point_equals_and_retry_124() {
    use std::process::Command;

    let rubash = env!("CARGO_BIN_EXE_rubash");
    let script = r#"
import fcntl, os, pty, re, select, signal, struct, subprocess, sys, tempfile, termios, time

RUBASH = sys.argv[1]
PS1 = "/@"
MAGIC = "__MaGiC-maRKz-NEtXZVZfKC__"
TMP = tempfile.mkdtemp(prefix="rubash_4690_")
INPUTRC = os.path.join(TMP, "inputrc")
with open(INPUTRC, "w") as f:
    f.write(
        "set show-all-if-ambiguous on\n"
        "set bell-style none\n"
        "set completion-query-items -1\n"
        "set page-completions off\n"
        "set completion-display-width 0\n"
    )

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 240, 0, 0))
env = os.environ.copy()
env.update({"PS1": PS1, "INPUTRC": INPUTRC, "TERM": "dumb", "LC_COLLATE": "C"})
p = subprocess.Popen(
    [RUBASH, "--norc"],
    stdin=slave, stdout=slave, stderr=slave,
    env=env, close_fds=True, preexec_fn=os.setsid,
)
os.close(slave)
buf = ""

def read_some(timeout=2.0):
    global buf
    r, _, _ = select.select([master], [], [], timeout)
    if not r:
        return False
    chunk = os.read(master, 65536).decode("utf-8", "replace")
    if not chunk:
        return False
    buf += chunk
    return True

def expect_exact(needle, timeout=5.0):
    global buf
    end = time.time() + timeout
    while True:
        idx = buf.find(needle)
        if idx != -1:
            before = buf[:idx]
            buf = buf[idx + len(needle):]
            return before
        rem = end - time.time()
        if rem <= 0:
            raise AssertionError(f"TIMEOUT waiting for {needle!r}; buf={buf[-250:]!r}")
        read_some(min(0.2, rem))

def expect_re(pat, timeout=5.0):
    global buf
    rx = re.compile(pat, re.MULTILINE)
    end = time.time() + timeout
    while True:
        m = rx.search(buf)
        if m:
            before = buf[:m.start()]
            buf = buf[m.end():]
            return before
        rem = end - time.time()
        if rem <= 0:
            raise AssertionError(f"TIMEOUT waiting for /{pat}/; buf={buf[-250:]!r}")
        read_some(min(0.2, rem))

def send(s):
    os.write(master, s.encode())

def run_cmd(cmd):
    send(cmd + "\n")
    expect_exact(cmd)
    expect_exact("\r\n" + PS1)

def complete_multi(cmd, trail=None):
    inp = cmd
    rendered = cmd
    re_magic = re.escape(MAGIC)
    if trail:
        inp += trail + "\x02" * len(trail)
        rendered += trail + "\x08" * len(trail)
        maybe = "(%s%s)?" % (re.escape(trail), "\x08" * len(trail))
        re_magic = "".join(re.escape(x) + maybe for x in MAGIC)
    send(inp + "\t")
    expect_exact(rendered, timeout=3.0)
    send(MAGIC)
    before = expect_re(r"\r\n" + re.escape(PS1 + rendered) + ".*" + re_magic, timeout=3.0)
    send("\x03")
    expect_exact(PS1, timeout=3.0)
    return [line.strip() for line in before.splitlines() if line.strip()]

try:
    expect_exact(PS1)
    run_cmd("_opt() { COMPREPLY=(any inet inet6); }; complete -F _opt demo")
    run_cmd("_dyn_loader() { complete -W 'bar foo' \"$1\"; return 124; }; complete -D -F _dyn_loader")

    # 1. Trailing `=` must be preserved on redraw (ssh -vo AddressFamily=, tree --sort=).
    got_eq = complete_multi("demo opt=")
    assert got_eq == ["any", "inet", "inet6"], f"unexpected eq completion: {got_eq!r}"

    # 2. Cursor-left (^B) + at-point completion must emit \x08 and repaint with \x08.
    # Also exercises dynamic -D -F loader returning 124 on the first TAB.
    got_at_point = complete_multi("dyn ", trail="foo")
    assert got_at_point == ["bar", "foo"], f"unexpected at-point completion: {got_at_point!r}"
finally:
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except Exception:
        pass
    p.wait()
    os.close(master)
"#;
    let python_ok = Command::new("python3")
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !python_ok {
        eprintln!("skipping issue4690 PTY probe: python3 unavailable");
        return;
    }
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(rubash)
        .output()
        .expect("spawn python3 PTY probe");
    assert!(
        out.status.success(),
        "PTY probe failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn retry_124_refreshes_functions_and_exhaustion_does_not_leak_literal_wordlist() {
    use rubash::Executor;

    fn run(ex: &mut Executor, script: &str) {
        let tokens = rubash::lexer::tokenize(script);
        let ast = rubash::parser::parse(&tokens);
        ex.execute_ast(&ast).expect("execute");
    }

    // Thread 3: a -F hook returning 124 that defines a new function and installs
    // `-A function` must expose the newly defined function on the very first TAB.
    let mut ex = Executor::new();
    run(
        &mut ex,
        r#"_loader() { my_loaded_fn() { :; }; complete -A function "$1"; return 124; }; complete -D -F _loader"#,
    );
    let (cands, _) = ex.complete_line_detailed("mycmd my_loaded_", "mycmd my_loaded_".len());
    let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, vec!["my_loaded_fn"]);

    // Thread 4: an infinite status-124 retry loop with `-W '$choice'` must not
    // fall back to literally splitting `$choice` once retries are exhausted.
    let mut ex2 = Executor::new();
    run(
        &mut ex2,
        "_loop() { return 124; }; complete -F _loop -W '$choice' demo",
    );
    let (cands2, _) = ex2.complete_line_detailed("demo ", "demo ".len());
    assert!(
        cands2.is_empty(),
        "exhausted 124 retry must yield no candidates, got: {:?}",
        cands2.iter().map(|c| &c.text).collect::<Vec<_>>()
    );
}
