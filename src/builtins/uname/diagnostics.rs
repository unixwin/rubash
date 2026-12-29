//! GNU coreutils diagnostics, `--version`, and `--help` texts for `uname`/`arch`.

use super::IdentityToolOutput;

/// coreutils error shape: `uname: invalid option -- 'z'` plus the
/// "Try 'uname --help'" hint, in the GNU C-locale ASCII quote style
/// (rubash#2046 C2; the MSYS2 build's locale-dependent ‘’ forms are
/// not the contract anchor).
pub(super) fn invalid_option_short(tool: &str, option: char) -> IdentityToolOutput {
    IdentityToolOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: format!(
            "{tool}: invalid option -- '{option}'\nTry '{tool} --help' for more information.\n"
        )
        .into_bytes(),
    }
}

pub(super) fn invalid_option_long(tool: &str, arg: &str) -> IdentityToolOutput {
    IdentityToolOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: format!(
            "{tool}: unrecognized option '{arg}'\nTry '{tool} --help' for more information.\n"
        )
        .into_bytes(),
    }
}

pub(super) fn extra_operand(tool: &str, operand: &str) -> IdentityToolOutput {
    // rubash#2046 C2: the diagnostic quote style is the GNU C-locale
    // ASCII form, like the sibling invalid-option texts below — the
    // Unicode ‘’ pair this used to print is what the MSYS2 build
    // emits under a UTF-8 locale, and the contract's anchor is the
    // C-locale GNU text (the S6 sibling census found this was the
    // only non-ASCII quote site in the emulation texts).
    IdentityToolOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: format!(
            "{tool}: extra operand '{operand}'\nTry '{tool} --help' for more information.\n"
        )
        .into_bytes(),
    }
}

/// `--version`: the exact GNU coreutils 9.4 banner (rubash#240). The
/// compatibility contract names the baseline build — coreutils 9.4 on the
/// WSL reference — the same stance `bash --version` line 1 already takes;
/// an engine-naming banner leaks a nonexistent coreutils version to
/// scripts scraping tool output.
pub(super) fn version_banner(tool: &str) -> IdentityToolOutput {
    // Tool-specific author line (coreutils 9.4: uname is MacKenzie alone,
    // arch credits Karel Zak as well).
    let authors = if tool == "arch" {
        "David MacKenzie and Karel Zak"
    } else {
        "David MacKenzie"
    };
    IdentityToolOutput {
        status: 0,
        stdout: format!(
            "{tool} (GNU coreutils) 9.4\n\
             Copyright (C) 2023 Free Software Foundation, Inc.\n\
             License GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\n\
             This is free software: you are free to change and redistribute it.\n\
             There is NO WARRANTY, to the extent permitted by law.\n\
             \n\
             Written by {authors}.\n"
        )
        .into_bytes(),
        stderr: Vec::new(),
    }
}

/// `--help`: the exact GNU coreutils 9.4 help text on stdout with
/// exit 0 (rubash#2046 C1 — the two-line short answer the engine
/// used to give displaced the real file's full page wherever the
/// spelling resolved here). Same stance as `version_banner`: the
/// compatibility contract names the 9.4 baseline build. WinuxCmd's
/// own `--help` is framework-generated from its registration
/// synopsis and differs in the description body; the recorded
/// three-way anchor for this face is the GNU text (S5 corpus).
pub(super) fn usage_text(tool: &str) -> String {
    if tool == "arch" {
        return "Usage: arch [OPTION]...\n\
                Print machine architecture.\n\
                \n\
                \x20     --help        display this help and exit\n\
                \x20     --version     output version information and exit\n\
                \n\
                GNU coreutils online help: <https://www.gnu.org/software/coreutils/>\n\
                Report any translation bugs to <https://translationproject.org/team/>\n\
                Full documentation <https://www.gnu.org/software/coreutils/arch>\n\
                or available locally via: info '(coreutils) arch invocation'\n"
            .to_string();
    }
    "Usage: uname [OPTION]...\n\
     Print certain system information.  With no OPTION, same as -s.\n\
     \n\
     \x20 -a, --all                print all information, in the following order,\n\
     \x20                            except omit -p and -i if unknown:\n\
     \x20 -s, --kernel-name        print the kernel name\n\
     \x20 -n, --nodename           print the network node hostname\n\
     \x20 -r, --kernel-release     print the kernel release\n\
     \x20 -v, --kernel-version     print the kernel version\n\
     \x20 -m, --machine            print the machine hardware name\n\
     \x20 -p, --processor          print the processor type (non-portable)\n\
     \x20 -i, --hardware-platform  print the hardware platform (non-portable)\n\
     \x20 -o, --operating-system   print the operating system\n\
     \x20     --help        display this help and exit\n\
     \x20     --version     output version information and exit\n\
     \n\
     GNU coreutils online help: <https://www.gnu.org/software/coreutils/>\n\
     Report any translation bugs to <https://translationproject.org/team/>\n\
     Full documentation <https://www.gnu.org/software/coreutils/uname>\n\
     or available locally via: info '(coreutils) uname invocation'\n"
        .to_string()
}
