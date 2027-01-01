//! Regression tests for rubash#4691:
//! GNU readline's `printable_part` trims filename-flavored completion candidates
//! to the basename after the last `/` (preserving the final component when a
//! directory candidate ends with `/`), while non-filename completions display
//! the full candidate text verbatim.

#[cfg(unix)]
#[test]
fn issue4691_pty_filename_completion_displays_printable_part() {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let script = r#"
import os, pty, select, subprocess, sys, tempfile, time

bin_path = sys.argv[1]

def run_probe(setup, line, cwd):
    master, slave = pty.openpty()
    env = os.environ.copy()
    env["TERM"] = "dumb"
    env["PS1"] = "/@"
    env["COLUMNS"] = "80"
    p = subprocess.Popen(
        [bin_path, "--norc", "--noprofile", "-i"],
        stdin=slave, stdout=slave, stderr=slave, env=env, cwd=cwd, close_fds=True
    )
    os.close(slave)
    def drain(timeout=0.4):
        out = b""
        end = time.time() + timeout
        while time.time() < end:
            r, _, _ = select.select([master], [], [], max(0.01, end - time.time()))
            if r:
                try:
                    d = os.read(master, 4096)
                    if not d:
                        break
                    out += d
                except OSError:
                    break
        return out
    drain(0.3)
    os.write(master, (setup + "\n").encode())
    drain(0.4)
    os.write(master, (line + "\t").encode())
    out = drain(0.5)
    p.terminate()
    try:
        p.wait(timeout=2)
    except Exception:
        p.kill()
    os.close(master)
    return out.decode("utf-8", errors="replace")

with tempfile.TemporaryDirectory() as td:
    os.makedirs(os.path.join(td, "xz", "a"))
    for name in ("bashcomp.lzma", "bashcomp.xz"):
        open(os.path.join(td, "xz", name), "w").close()

    # 1. File-action completion (-f): displays basenames only
    out1 = run_probe(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; complete -f xf",
        "xf xz/",
        td,
    )
    lines1 = [l.strip() for l in out1.splitlines() if l.strip()]
    assert "a/" in lines1 and "bashcomp.lzma" in lines1 and "bashcomp.xz" in lines1, repr(out1)
    assert not any(l.startswith("xz/") for l in lines1), repr(out1)

    # 2. Programmable -o filenames with option prefix (-Ishared/default/)
    out2 = run_probe(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; "
        "_p() { compopt -o filenames; COMPREPLY=('-Ishared/default/bar bar.d/' '-Ishared/default/foo.d/'); }; "
        "complete -F _p xp",
        "xp -Ishared/default/",
        td,
    )
    lines2 = [l.strip() for l in out2.splitlines() if l.strip()]
    assert "bar bar.d/" in lines2 and "foo.d/" in lines2, repr(out2)
    assert not any(l.startswith("-Ishared/default/") for l in lines2), repr(out2)

    # 3. Non-filename completion keeps full candidate text
    out3 = run_probe(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; complete -W 'xz/a xz/b' xn",
        "xn xz/",
        td,
    )
    lines3 = [l.strip() for l in out3.splitlines() if l.strip()]
    assert "xz/a" in lines3 and "xz/b" in lines3, repr(out3)

    # Readline sorts raw matches before appending directory marks.
    for name in ("box", "box-d"):
        os.mkdir(os.path.join(td, name))
    out4 = run_probe(
        "bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 0'; "
        "_d() { COMPREPLY=(box-d box); compopt -o filenames; }; complete -F _d xd",
        "xd b",
        td,
    )
    assert [s for s in out4.splitlines() if s.startswith("box")] == ["box/", "box-d/"], repr(out4)

    # A control character in a single insertion is painted just like a list entry.
    out5 = run_probe(
        r"_l() { COMPREPLY=($'line\\\ntwo'); }; complete -F _l xl",
        "xl line",
        td,
    )
    assert r"\^Jtwo" in out5, repr(out5)
"#;
    let out = std::process::Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(bin)
        .output()
        .expect("run python3 pty probe");
    assert!(
        out.status.success(),
        "issue4691 pty probe failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}
