#!/usr/bin/env python3
"""Check internal Rust name resolution in an isolated copy of the target revision."""
from pathlib import Path
import os
import subprocess
import tempfile

CONTROL = """
#[allow(dead_code)]
fn verify_5534_exports(cmd: &crate::parser::CommandNode) {
    use external_file_builtins::{cat_format, parse_cat_argv, CatOptions, CatParsed};
    let _: CatParsed<'_> = parse_cat_argv(cmd);
    let _: Vec<u8> = cat_format(b"", &CatOptions::default());
}
"""
DIRECT = "const _: fn(&[u8]) -> Vec<u8> = external_file_builtins::cat_v_filter;\n"
NESTED = DIRECT.replace("::cat_v_filter", "::cat_options::cat_v_filter")


def check(root, label, additions):
    caller = root / "src/executor/mod.rs"
    with caller.open("a") as source:
        source.write(additions)
    result = subprocess.run(["cargo", "check", "--locked", "--lib", "--message-format=short"],
                            env=dict(os.environ, CARGO_TARGET_DIR=str(target / "visibility")),
                            cwd=root, capture_output=True, text=True, timeout=600)
    print(label, result.returncode)
    for line in result.stderr.splitlines():
        if "error" in line:
            print(line)
    if label == "control" and result.returncode:
        raise SystemExit(result.stderr)
    return result.returncode


target = Path("target").resolve()
target.mkdir(exist_ok=True)
print(subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip())
with tempfile.TemporaryDirectory(dir=target) as work:
    root = Path(work)
    files = ["src", "crates", "Cargo.toml", "Cargo.lock", "build.rs", "README.md"]
    archive = subprocess.check_output(["git", "archive", "HEAD", "--", *files])
    subprocess.run(["tar", "-x", "-C", root], input=archive, check=True)
    check(root, "control", CONTROL)
    child = root / "src/executor/external_file_builtins/cat_options.rs"
    path_probe = DIRECT + (NESTED if child.exists() else "")
    raise SystemExit(check(root, "cat_v_filter", path_probe))
