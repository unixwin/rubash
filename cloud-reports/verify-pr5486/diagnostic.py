#!/usr/bin/env python3
"""Build a throwaway *Linux* diagnostic from git HEAD. No Windows runtime.

Enable the two real clean-launch policy branches and their classifier dependencies.
Keep Linux program lookup, OS strings, argv, value conversion and process spawning.
Do not use this binary for ordinary regression tests or ship it.
"""
from pathlib import Path
from subprocess import run
import re
import sys
import tempfile


def replace_once(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise ValueError(f"expected exactly one {old!r} in {path}")
    path.write_text(text.replace(old, new))


def enable(path, start):
    # Fail closed if the targeted declaration or cfg moves.
    old = "#[cfg(windows)]\n" + start
    replace_once(path, old, start)


def body(path, signature, replacement):
    text = path.read_text()
    i = text.index(signature) + len(signature)
    j = text.index("\n}", i)
    replace_once(path, text[i:j], "\n    " + replacement)


def diagnostic(src):
    path = src / "executor/path"
    spawn = path / "command_spawn"
    # On Windows the command holds the resolver's program. The Unix-only
    # exec_name arm may instead use the word as typed, changing get_program().
    replace_once(spawn / "mod.rs", "Some(name) if cfg!(unix) && name.contains('/')",
                 "Some(name) if false && name.contains('/')")
    choose = spawn / "shebang_and_winuxcmd.rs"
    clean = path / "clean_windows_env.rs"
    env = src / "executor/external_inner"
    replace_once(path / "mod.rs", "#[cfg(any(windows, test))]\npub(crate) mod clean_windows_env;",
                 "pub(crate) mod clean_windows_env;")
    # Only .test files opt into the Windows shebang path. The kernel must
    # still handle normal ELF files such as /usr/bin/printenv.
    replace_once(path / "exec_sniff.rs", "if cfg!(windows) {",
                 'if cfg!(windows) || path.extension().is_some_and(|e| e == "test") {')
    replace_once(choose, "cfg!(windows)\n        && path", "true\n        && path")
    for name in ("path_starts_with_ignore_case", "under_winuxcmd_tree",
                 "is_namespace_bridge_program", "posix_aware_child",
                 "is_winuxcmd_applet", "file_identity", "same_windows_file",
                 "find_winuxcmd_dispatcher"):
        declaration = re.search(r"^pub\([^\n]+?\) fn " + name + r"\b", choose.read_text(), re.M)
        enable(choose, declaration[0])
    body(choose, "fn file_identity(path: &Path) -> Option<(u32, u64)> {",
         "use std::os::unix::fs::MetadataExt;\n"
         "    let m = path.metadata().ok()?;\n    Some((m.dev() as u32, m.ino()))")
    enable(spawn / "mod.rs", "pub(in crate::executor) use shebang_and_winuxcmd::posix_aware_child;")
    replace_once(spawn / "mod.rs", "mod shebang_and_winuxcmd;",
                 "mod shebang_and_winuxcmd;\npub(super) use shebang_and_winuxcmd::is_namespace_bridge_program;")

    # The old gate classifies the pre-rewrite filename. Select its Windows
    # branch without editing any condition inside it.
    arg = path / "windows_argv/arg_translate.rs"
    text = arg.read_text()
    i = text.index("fn external_child_uses_native_env")
    old = text[i:text.index("\n}", i)]
    replace_once(arg, old, old.replace("#[cfg(windows)]", "")
                 .replace("#[cfg(not(windows))]", "#[cfg(any())]"))
    enable(clean, "pub(crate) fn apply_system_directories")
    enable(clean, "fn system_directory()")
    body(clean, "fn system_directory() -> Option<String> {", 'Some("X:/OS".to_owned())')
    enable(src / "builtins/exec/spawn_and_options/process.rs", "    if clean_env")
    helper = env / "guards_diag/env_command.rs"
    if "fn child_needs_windows_system_directories" in clean.read_text():
        enable(clean, "pub(crate) fn child_needs_windows_system_directories")
        enable(env / "mod.rs", "        if config.ignore_environment")
    else:
        enable(helper, "    let convert_native")
        enable(helper, "    if !inherit_required_windows")


if __name__ == "__main__":
    # Use a fresh directory even for re-runs. Keep the archive and build
    # separate from the pristine worktree, and remove them on exit.
    with tempfile.TemporaryDirectory(prefix="diagnostic-", dir=Path.cwd() / "target") as tmp:
        d = Path(tmp)
        with (d / "source.tar").open("wb") as stream:
            run(["git", "archive", "HEAD"], stdout=stream, check=True)
        run(["tar", "-xf", "source.tar"], cwd=d, check=True)
        diagnostic(d / "src")
        run(["cargo", "build", "--locked", "--bin", "rubash", "--target-dir", d / "build"],
            cwd=d, timeout=1200, check=True)
        run([sys.executable, Path(__file__).with_name("probes.py").resolve(),
             d / "build/debug/rubash"], check=True, timeout=300)
