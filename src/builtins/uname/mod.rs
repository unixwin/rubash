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

mod diagnostics;
use diagnostics::{
    extra_operand, invalid_option_long, invalid_option_short, usage_text, version_banner,
};

#[cfg(test)]
mod uname_tests;
