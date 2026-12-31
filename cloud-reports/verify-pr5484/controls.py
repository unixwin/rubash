#!/usr/bin/env python3
"""Probe the actual test executables and the two #1639 assertion blocks."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

OUT = Path("target/issue-suites/results/5484")
SHELL = Path("target/debug/rubash").resolve()


def run(args, **kwargs):
    return subprocess.run(args, capture_output=True, timeout=30, **kwargs)


def observe(label, p):
    print(f"{label} rc={p.returncode} stdout={p.stdout!r} stderr={p.stderr!r}")


def fixture_cases(root):
    suites = json.loads((OUT / "six.json").read_text())["rust-suites"]

    def test(binary, name, **env):
        suite = suites["rubash::" + binary]
        assert name in suite["testcases"]
        result = run([suite["binary-path"], "--exact", name],
                     env=dict(os.environ, **env))
        assert b"running 1 test" in result.stdout
        observe(name, result)

    # Replay concrete failures singly, outside nextest's parallel schedule.
    for binary, name in [
        ("issues_0001_0399", "issue381_empty_case_stray_delimiter_regressions::"
         "newline_empty_case_then_stray_paren_errors"),
        ("issues_0001_0399", "issue423_interactive_cd_child_cwd_regressions::"
         "interactive_cd_and_child_on_one_line_reports_new_dir"),
        ("issues_1000_1299", "issue1496_write_error_diag_regressions::write_errors_name_the_command"),
        ("issues_1000_1299", "issue705_error_branding::issue705_exit_too_many_c_mode_stops_with_prolog"),
        ("issues_2000_2299", "issue2246_compound_redirect_entry_binding_regressions::"
         "if_redirect_failure_not_flipped"),
        ("issues_2700_2799", "issue2750_conditional_followon_attribution_regressions::"
         "issue2750_glued_semicolon_follower"),
        ("issues_2700_2799", "issue2662_read_high_byte_delimiter::"
         "read_d_high_byte_delimiter_file_redirect_control"),
        ("compat_expand", "oils_spec_bracket_shift_regressions::test_dash_ef"),
    ]:
        test(binary, name)

    # This file would change the result of [a b]* in the shared cwd.
    old = root / "issue391-probe"
    old.mkdir()
    (old / "a").write_bytes(b"sentinel")
    test("issues_0001_0399", "issue391_compound_bracket_elements_regressions::"
         "no_match_bracket_pattern_stays_one_literal_element", TMPDIR=str(root))
    print("legacy cwd contents", sorted(p.name for p in old.iterdir()))

    # Detect clobber even if the read assertion itself passes.
    external = root / "delim.bin"
    external.write_bytes(b"sentinel")
    test("issues_2700_2799", "issue2662_read_high_byte_delimiter::"
         "read_d_high_byte_delimiter_file_redirect_control", TMPDIR=str(root))
    print("parent delim.bin", external.read_bytes())
    print("remaining entries", sorted(p.name for p in root.iterdir()))


def transcript_cases(root):
    # Isolate the assertions verbatim. No timing or pseudo-terminal in this control.
    for src in sorted(Path("tests/issues_1500_1699").glob("issue1639_*.rs")):
        body = src.read_text().split("fn ctrl_c_discards(", 1)[1]
        start = body.index("    assert!(")
        checks = body[start:body.index("    session.finish();", start)]
        code = r'''
struct Fake { transcript: String }
fn main() {
    let line = "read x; echo AFTER_READ";
    let forbidden = &["AFTER_READ"];
    let session = Fake { transcript: std::env::args().nth(1).unwrap() };
''' + checks + "}\n"
        exe = root / "check"
        build = run(["rustc", "--edition=2021", "-", "-o", exe], input=code.encode())
        build.check_returncode()
        echo = "read x; echo AFTER_READ\r\n"
        for label, text in [("single", echo), ("duplicate", echo * 2),
                            ("marker", echo * 2 + "AFTER_READ\r\n"), ("missing", "")]:
            p = run([exe, text + "NEXT_130\r\n"])
            assert p.returncode in (0, 101), p.stderr
            print(src.stem, label, p.returncode)


if __name__ == "__main__":
    assert SHELL.is_file()
    with tempfile.TemporaryDirectory(prefix="fixture space ", dir=OUT.resolve()) as tmp:
        fixture_cases(Path(tmp))
        transcript_cases(Path(tmp))
        # Vary only the invocation name of this checkout's rubash.
        for arg0 in [str(SHELL), "bash", "custom-name"]:
            observe(arg0, run([arg0, "-c", "case x in\nesac) echo hi;;\nesac"],
                              executable=SHELL, cwd=tmp))
        with open("/dev/full", "wb") as sink:
            p = subprocess.run(["/bin/echo", "hi"], stdout=sink,
                               stderr=subprocess.PIPE, timeout=5)
        print(f"host /bin/echo rc={p.returncode} stderr={p.stderr!r}")
