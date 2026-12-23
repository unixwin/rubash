//! `uname`/`arch` engine builtins (rubash#154).
//!
//! uname(1)/arch(1) semantics with the persona-valued fields from
//! `crate::executor::identity`: the fields no PATH binary can supply
//! honestly (`-s`, `-r`, `-o`) come from the identity persona (uname(2)
//! utsname fields on unix), `-n`/`-m` from the host, `-p`/`-i` are
//! platform-sourced per coreutils uname.c (`unknown` where the platform
//! has no source, which the MSYS2/Windows persona reports for both).
//! Field order follows coreutils uname: `s n r v m [p] [i] o`, and `-a`
//! prints `s n r v m [p] [i] o` omitting `unknown` p/i — exactly the Git
//! Bash shape on Windows (probe 2026-09-26: `MINGW64_NT-10.0-19044 X12-C
//! 3.6.3-7674c51e.x86_64 2025-07-01 09:13 UTC x86_64 Msys`) and the WSL
//! coreutils 9.4 shape on Linux (`Linux X12-C 5.10.16.3-... x86_64
//! x86_64 x86_64 GNU/Linux`).
//!
//! The engine answers `uname`/`arch` itself instead of spawning a PATH
//! binary: identity is strategic information and must not depend on what
//! happens to be on PATH (rubash#154), and the spawn cost disappears
//! (#130). Like `sleep`/`dirname`/`basename`, these stay out of
//! BUILTIN_NAMES so introspection (`type`, `enable`, `compgen -b`) keeps
//! reporting them the way GNU bash reports external commands.

use crate::executor::identity;

/// Buffered result shared by both builtins: the executor routes stdout /
/// stderr through `write_buffered_builtin_output` so redirections apply.
pub struct IdentityToolOutput {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// uname(1). With no option, same as `-s` (coreutils uname.c).
// clippy::needless_borrow: the reborrows of the local Strings are what
// rustc 1.91 needs to infer the `push` closure's lifetime; newer rustc
// relaxed that inference.
#[allow(clippy::needless_borrow)]
pub fn execute_uname(args: &[String]) -> IdentityToolOutput {
    let mut fields = Fields::default();
    let mut saw_option = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "--" => {
                index += 1;
                break;
            }
            "--all" => {
                fields.all = true;
                saw_option = true;
            }
            "--kernel-name" => {
                fields.sysname = true;
                saw_option = true;
            }
            "--nodename" => {
                fields.nodename = true;
                saw_option = true;
            }
            "--kernel-release" => {
                fields.release = true;
                saw_option = true;
            }
            "--kernel-version" => {
                fields.version = true;
                saw_option = true;
            }
            "--machine" => {
                fields.machine = true;
                saw_option = true;
            }
            "--processor" => {
                fields.processor = true;
                saw_option = true;
            }
            "--hardware-platform" => {
                fields.hardware_platform = true;
                saw_option = true;
            }
            "--operating-system" => {
                fields.operating_system = true;
                saw_option = true;
            }
            "--help" => {
                return IdentityToolOutput {
                    status: 0,
                    stdout: usage_text("uname").into_bytes(),
                    stderr: Vec::new(),
                }
            }
            "--version" => {
                return version_banner("uname");
            }
            _ if arg.starts_with("--") => {
                return invalid_option_long("uname", arg);
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                for option in arg[1..].chars() {
                    match option {
                        'a' => fields.all = true,
                        's' => fields.sysname = true,
                        'n' => fields.nodename = true,
                        'r' => fields.release = true,
                        'v' => fields.version = true,
                        'm' => fields.machine = true,
                        'p' => fields.processor = true,
                        'i' => fields.hardware_platform = true,
                        'o' => fields.operating_system = true,
                        _ => {
                            return invalid_option_short("uname", option);
                        }
                    }
                    saw_option = true;
                }
            }
            _ => {
                // coreutils: uname takes no operands.
                return extra_operand("uname", arg);
            }
        }
        index += 1;
    }
    // Any operand after `--` (or trailing operands) is still an error for
    // uname — it accepts no operands at all.
    if let Some(operand) = args.get(index) {
        return extra_operand("uname", operand);
    }

    if !saw_option {
        fields.sysname = true;
    }

    let mut stdout = Vec::new();
    let mut push = |text: &str, first: &mut bool| {
        if !*first {
            stdout.push(b' ');
        }
        stdout.extend_from_slice(text.as_bytes());
        *first = false;
    };
    let mut first = true;
    if fields.all {
        // coreutils -a = -s -n -r -v -m -p -i -o, OMITTING the p/i slots
        // when they are `unknown` (uname.c: `if (! (toprint == UINT_MAX &&
        // element == unknown)) print_element (element)`; --help: "except
        // omit -p and -i if unknown"). One rule reproduces every shape:
        // glibc Linux keeps both (WSL probe: `... x86_64 x86_64 x86_64
        // GNU/Linux`), darwin keeps -p (`arm`/`i386`) and omits -i, and
        // the MSYS2/Windows persona skips both (the Git Bash probe shape
        // `... x86_64 Msys`).
        push(&identity::sysname(), &mut first);
        push(&identity::nodename(), &mut first);
        push(&identity::release(), &mut first);
        push(&identity::kernel_version(), &mut first);
        push(identity::machine(), &mut first);
        let processor = identity::processor();
        if processor != "unknown" {
            push(&processor, &mut first);
        }
        let hardware_platform = identity::hardware_platform();
        if hardware_platform != "unknown" {
            push(&hardware_platform, &mut first);
        }
        push(&identity::operating_system(), &mut first);
    } else {
        if fields.sysname {
            push(&identity::sysname(), &mut first);
        }
        if fields.nodename {
            push(&identity::nodename(), &mut first);
        }
        if fields.release {
            push(&identity::release(), &mut first);
        }
        if fields.version {
            push(&identity::kernel_version(), &mut first);
        }
        if fields.machine {
            push(identity::machine(), &mut first);
        }
        if fields.processor {
            push(&identity::processor(), &mut first);
        }
        if fields.hardware_platform {
            push(&identity::hardware_platform(), &mut first);
        }
        if fields.operating_system {
            push(&identity::operating_system(), &mut first);
        }
    }
    stdout.push(b'\n');

    IdentityToolOutput {
        status: 0,
        stdout,
        stderr: Vec::new(),
    }
}

#[derive(Default)]
struct Fields {
    all: bool,
    sysname: bool,
    nodename: bool,
    release: bool,
    version: bool,
    machine: bool,
    processor: bool,
    hardware_platform: bool,
    operating_system: bool,
}

/// arch(1): print machine hardware name — `uname -m` (coreutils arch.c).
pub fn execute_arch(args: &[String]) -> IdentityToolOutput {
    let mut index = 0;
    if let Some(arg) = args.get(index) {
        match arg.as_str() {
            "--" => {
                index += 1;
            }
            "--help" => {
                return IdentityToolOutput {
                    status: 0,
                    stdout: usage_text("arch").into_bytes(),
                    stderr: Vec::new(),
                }
            }
            "--version" => {
                return version_banner("arch");
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                let option = arg[1..].chars().next().unwrap_or(' ');
                return invalid_option_short("arch", option);
            }
            _ => {
                return extra_operand("arch", arg);
            }
        }
    }
    if let Some(operand) = args.get(index) {
        return extra_operand("arch", operand);
    }

    let mut stdout = identity::machine().as_bytes().to_vec();
    stdout.push(b'\n');
    IdentityToolOutput {
        status: 0,
        stdout,
        stderr: Vec::new(),
    }
}

/// coreutils error shape: `uname: invalid option -- 'z'` plus the
/// "Try 'uname --help'" hint, in the GNU C-locale ASCII quote style
/// (rubash#2046 C2; the MSYS2 build's locale-dependent ‘’ forms are
/// not the contract anchor).
fn invalid_option_short(tool: &str, option: char) -> IdentityToolOutput {
    IdentityToolOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: format!(
            "{tool}: invalid option -- '{option}'\nTry '{tool} --help' for more information.\n"
        )
        .into_bytes(),
    }
}

fn invalid_option_long(tool: &str, arg: &str) -> IdentityToolOutput {
    IdentityToolOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: format!(
            "{tool}: unrecognized option '{arg}'\nTry '{tool} --help' for more information.\n"
        )
        .into_bytes(),
    }
}

fn extra_operand(tool: &str, operand: &str) -> IdentityToolOutput {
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
fn version_banner(tool: &str) -> IdentityToolOutput {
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
fn usage_text(tool: &str) -> String {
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

#[cfg(test)]
mod uname_tests;
