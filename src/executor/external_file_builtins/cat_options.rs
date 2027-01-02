use crate::parser::CommandNode;
use std::io::Write;

/// GNU cat -v: display control characters using `^` notation and high-bit
/// bytes with `M-` prefix (coreutils cat.c cat_main + simple_cat). TAB and
/// LF pass through unchanged unless -T/-E are also given.
pub(in crate::executor) fn cat_v_filter(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len());
    for &byte in input {
        match byte {
            0x09 | 0x0a => output.push(byte),
            0x00..=0x08 | 0x0b..=0x1f => {
                output.push(b'^');
                output.push(byte + 0x40);
            }
            0x7f => {
                output.push(b'^');
                output.push(b'?');
            }
            0x80..=0xff => {
                output.extend_from_slice(b"M-");
                let low = byte & 0x7f;
                match low {
                    0x09 | 0x0a => output.push(low),
                    0x00..=0x08 | 0x0b..=0x1f => {
                        output.push(b'^');
                        output.push(low + 0x40);
                    }
                    0x7f => {
                        output.push(b'^');
                        output.push(b'?');
                    }
                    _ => output.push(low),
                }
            }
            _ => output.push(byte),
        }
    }
    output
}

/// GNU coreutils cat option model (rubash#415). Byte-for-byte behavioral
/// reference: WSL GNU coreutils 9.4 `/usr/bin/cat` probes
/// (target/i415/gnu-matrix.out, corners/corners2/perm/order2 probes,
/// 2026-10-02), which carry the observable cat.c contract:
/// * `-b' beats `-n' in EVERY argv order (`-nb', `-bn', `-n -b', `-b -n'
///   all number nonblank lines only — WSL probes, order2.sh).
/// * numbering is `%6d\t' right-aligned, grows past six digits, and does
///   NOT terminate a final line the input left unterminated.
/// * `-E'/`-A'/`-e' print `$' only where the input HAS a newline; an
///   unterminated final line gets neither `$' nor a newline.
/// * `-s' collapses runs of adjacent EMPTY lines to one (across operand
///   boundaries — the concatenated stream is one filter input).
/// * `-u' is accepted and ignored.
/// * GNU getopt permutes argv: `cat f -n' still numbers, `cat f -Z' still
///   reports the invalid option; `--' ends option parsing; a bare `-'
///   operand is stdin at that position.
#[derive(Default)]
pub(in crate::executor) struct CatOptions {
    /// -b/--number-nonblank: number non-empty lines only (wins over -n).
    number_nonblank: bool,
    /// -n/--number: number all lines.
    number_all: bool,
    /// -s/--squeeze-blank.
    squeeze_blank: bool,
    /// -v/--show-nonprinting (implied by -e/-t/-A).
    show_nonprinting: bool,
    /// -E/--show-ends (implied by -e/-A).
    show_ends: bool,
    /// -T/--show-tabs (implied by -t/-A).
    show_tabs: bool,
}

impl CatOptions {
    /// No transformation at all: the plain-concatenation fast path keeps
    /// its byte-identical passthrough (and the streaming stdin read).
    pub(in crate::executor) fn identity(&self) -> bool {
        !(self.number_nonblank
            || self.number_all
            || self.squeeze_blank
            || self.show_nonprinting
            || self.show_ends
            || self.show_tabs)
    }

    fn number_mode(&self) -> Option<CatNumbering> {
        if self.number_nonblank {
            Some(CatNumbering::Nonblank)
        } else if self.number_all {
            Some(CatNumbering::All)
        } else {
            None
        }
    }
}

enum CatNumbering {
    All,
    Nonblank,
}

/// GNU cat long-option table. Order is behavior-carrying: an ambiguous
/// abbreviation lists the possibilities in table order (`--numb' ->
/// "possibilities: '--number-nonblank' '--number'", `--show-' -> show-
/// nonprinting, show-ends, show-tabs, show-all — WSL 9.4 probes).
const CAT_LONG_OPTIONS: [(&str, &str); 9] = [
    ("number-nonblank", "b"),
    ("number", "n"),
    ("squeeze-blank", "s"),
    ("show-nonprinting", "v"),
    ("show-ends", "E"),
    ("show-tabs", "T"),
    ("show-all", "A"),
    ("help", ""),
    ("version", ""),
];

pub(in crate::executor) enum CatParsed<'a> {
    Options {
        options: CatOptions,
        /// Operand words in argv order (`-' operands included verbatim).
        operands: Vec<&'a String>,
    },
    /// `--help' / `--version': print the real binary's own text — not
    /// emulated, the caller falls through to the PATH subprocess.
    HelpOrVersion,
    /// Usage error: the two GNU diagnostic lines, exit status 1.
    Usage(String),
}

/// GNU getopt_long over cat's argv: short clusters (-benstuvAET), long
/// options with unambiguous-prefix matching, `--' terminator, `-'
/// operand, and argv permutation (options after operands still parse).
/// `cmd.words` is pure argv: the parser has already separated every
/// redirection into the node's redirect fields (execute_cmd.c builds
/// the child's argv from the word list alone; redirections travel in
/// their own list), so no word here is redirect syntax — a word that
/// happens to spell a redirect target, or a quoted `>`/`<`, is a
/// genuine operand. This parser therefore never re-derives
/// redirections from word text. An earlier classifier did (dropping
/// any word equal to a redirect target, and any word shaped like a
/// redirect operator plus the word after it), which silently emptied
/// the operand list of `cat out >> out`: the serve fell through to
/// the no-operand stdin drain and blocked on fd 0 (rubash#4180), and
/// `cat '>' f` lost both operands the same way.
/// Shared owner: both the simple-command path (external_cat) and the
/// inline pipeline stage arm parse through this one function
/// (niubash#165 — a second, option-dropping parser there lost -n/-s/-E
/// on pipe input).
pub(in crate::executor) fn parse_cat_argv(cmd: &CommandNode) -> CatParsed<'_> {
    let program = cmd.words.first().map(String::as_str).unwrap_or("cat");
    let mut options = CatOptions::default();
    let mut operands: Vec<&String> = Vec::new();
    let mut options_done = false;
    for word in cmd.words.iter().skip(1) {
        if !options_done && word.starts_with("--") && word.len() > 2 {
            let name = &word[2..];
            // Exact match wins even when the name is also a prefix of a
            // longer option (GNU getopt_long).
            let mut matches: Vec<&str> = CAT_LONG_OPTIONS
                .iter()
                .filter(|(long, _)| *long == name)
                .map(|(long, _)| *long)
                .collect();
            if matches.is_empty() {
                matches = CAT_LONG_OPTIONS
                    .iter()
                    .filter(|(long, _)| long.starts_with(name))
                    .map(|(long, _)| *long)
                    .collect();
                if matches.len() > 1 {
                    let possibilities = matches
                        .iter()
                        .map(|long| format!("'--{long}'"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    return CatParsed::Usage(format!(
                        "{program}: option '--{name}' is ambiguous; possibilities: {possibilities}\nTry '{program} --help' for more information.\n"
                    ));
                }
            }
            let Some(long) = matches.first() else {
                return CatParsed::Usage(format!(
                    "{program}: unrecognized option '--{name}'\nTry '{program} --help' for more information.\n"
                ));
            };
            match *long {
                "number-nonblank" => options.number_nonblank = true,
                "number" => options.number_all = true,
                "squeeze-blank" => options.squeeze_blank = true,
                "show-nonprinting" => options.show_nonprinting = true,
                "show-ends" => options.show_ends = true,
                "show-tabs" => options.show_tabs = true,
                "show-all" => {
                    options.show_nonprinting = true;
                    options.show_ends = true;
                    options.show_tabs = true;
                }
                "help" | "version" => return CatParsed::HelpOrVersion,
                _ => unreachable!("table is exhaustive"),
            }
            continue;
        }
        if !options_done && word == "--" {
            options_done = true;
            continue;
        }
        if !options_done && word.starts_with('-') && word.len() > 1 {
            for ch in word[1..].chars() {
                match ch {
                    'b' => options.number_nonblank = true,
                    'n' => options.number_all = true,
                    's' => options.squeeze_blank = true,
                    'v' => options.show_nonprinting = true,
                    'E' => options.show_ends = true,
                    'T' => options.show_tabs = true,
                    'e' => {
                        options.show_nonprinting = true;
                        options.show_ends = true;
                    }
                    't' => {
                        options.show_nonprinting = true;
                        options.show_tabs = true;
                    }
                    'A' => {
                        options.show_nonprinting = true;
                        options.show_ends = true;
                        options.show_tabs = true;
                    }
                    'u' => {}
                    other => {
                        return CatParsed::Usage(format!(
                            "{program}: invalid option -- '{other}'\nTry '{program} --help' for more information.\n"
                        ));
                    }
                }
            }
            continue;
        }
        operands.push(word);
    }
    CatParsed::Options { options, operands }
}

/// Apply the parsed cat formatting options to one complete byte stream
/// (the concatenation of all operands / stdin — GNU's line filters see
/// one stream, so a squeeze or numbering counter carries across operand
/// boundaries). Byte semantics fixed by the WSL 9.4 probes above.
pub(in crate::executor) fn cat_format(input: &[u8], options: &CatOptions) -> Vec<u8> {
    if options.identity() {
        return input.to_vec();
    }
    let numbering = options.number_mode();
    let mut output = Vec::with_capacity(input.len() + input.len() / 8);
    let mut number = 0u64;
    let mut previous_blank = false;
    let mut rest = input;
    while !rest.is_empty() {
        let (line, terminated, remainder) = match rest.iter().position(|&b| b == b'\n') {
            Some(index) => (&rest[..index], true, &rest[index + 1..]),
            None => (rest, false, &[][..]),
        };
        rest = remainder;
        let blank = terminated && line.is_empty();
        if options.squeeze_blank && blank && previous_blank {
            continue;
        }
        previous_blank = blank;
        match numbering {
            Some(CatNumbering::All) => {
                number += 1;
                let _ = write!(output, "{number:>6}\t");
            }
            Some(CatNumbering::Nonblank) if !blank => {
                number += 1;
                let _ = write!(output, "{number:>6}\t");
            }
            _ => {}
        }
        if options.show_tabs {
            let mut escaped = Vec::with_capacity(line.len());
            for &byte in line {
                if byte == b'\t' {
                    escaped.extend_from_slice(b"^I");
                } else {
                    escaped.push(byte);
                }
            }
            output.extend_from_slice(&cat_v_content(&escaped, options));
        } else {
            output.extend_from_slice(&cat_v_content(line, options));
        }
        if terminated {
            if options.show_ends {
                output.push(b'$');
            }
            output.push(b'\n');
        }
        // An unterminated final line gets neither `$' nor a newline
        // (WSL 9.4 probes: `cat -E f' / `cat -n f' with no trailing LF).
    }
    output
}

/// The show-nonprinting escape over one line's content bytes (LF cannot
/// occur; a TAB passes through literally — only -T/-A convert it, and
/// that replacement already happened before this runs).
fn cat_v_content(line: &[u8], options: &CatOptions) -> Vec<u8> {
    if options.show_nonprinting {
        cat_v_filter(line)
    } else {
        line.to_vec()
    }
}
