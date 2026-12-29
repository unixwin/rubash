//! help module.
//!
//! GNU Bash source ownership:
// - builtins/help.def (help_builtin 91-190, show_longdoc 224-243,
//   show_desc 245-283, show_manpage 287-368, dispcolumn 371-405)
// - builtins/bashgetopt.c (internal_getopt 60-130 with NOTOPT at :37)
// - builtins/common.h (ISHELP at :27)
// - lib/glob/glob_loop.c (internal_glob_pattern_p 24-77 via glob_pattern_p)
// - builtins/mkbuiltins.c (extraction of the doc table; see help_texts.rs)

use std::io::{self, Write};

#[path = "help_texts.rs"]
mod help_texts;

use help_texts::{HelpTopic, HELP_TOPICS_TABLE};

/// The help topic names, in table order — the single source the
/// completion `helptopic` action projects from (rubash#2036 S2; the
/// completion face previously carried its own hand copy, which had
/// drifted by thirteen `set -o` option names GNU does not treat as
/// help topics). The registry consistency tests pin this set against
/// the command registry's builtin/keyword projection.
pub(crate) fn help_topic_names() -> Vec<&'static str> {
    HELP_TOPICS_TABLE.iter().map(|topic| topic.name).collect()
}

const EXECUTION_SUCCESS: i32 = 0;
const EXECUTION_FAILURE: i32 = 1;
const EX_USAGE: i32 = 2;

pub fn execute(args: &[String]) -> io::Result<i32> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    execute_with_io(args, &mut stdout, &mut stderr)
}

/// The bare-listing layout inputs the rendering cannot see from the
/// argument list: the session's COLUMNS variable (GNU reads it through
/// get_string_value in default_columns, general.c:1461 — a shell
/// variable, not just the process environment) and whether the active
/// locale is multibyte (help.def selects wdispcolumn over dispcolumn
/// on MB_CUR_MAX > 1). The executor supplies both from its variable
/// table; the process-level entry points derive them from the
/// environment instead.
#[derive(Debug, Clone)]
pub(crate) struct HelpListingLayout {
    pub columns_var: Option<String>,
    pub multibyte: bool,
}

pub(crate) fn execute_with_io<W, E>(
    args: &[String],
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    let layout = HelpListingLayout {
        columns_var: crate::builtins::prefix::session_carrier("COLUMNS"),
        multibyte: crate::locale::is_multi_byte_active(),
    };
    execute_with_io_and_layout(args, stdout, stderr, &layout)
}

pub(crate) fn execute_with_io_and_layout<W, E>(
    args: &[String],
    stdout: &mut W,
    stderr: &mut E,
    layout: &HelpListingLayout,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    // builtins/bashgetopt.c internal_getopt(list, "dms"): option processing
    // stops at the first non-option word (NOTOPT at bashgetopt.c:37 also
    // treats a bare `-` as a non-option, so `help -` searches for the topic
    // `-`); `--` ends options; a `--help` word in option position (ISHELP,
    // common.h:27) makes CASE_HELPOPT print this builtin's own help and
    // return EX_USAGE (help.def:114).  Invalid option letters are reported
    // one at a time by sh_invalidopt (bashgetopt.c:107).
    let mut dflag = false;
    let mut sflag = false;
    let mut mflag = false;
    let mut patterns: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let word = args[index].as_str();
        if !word.starts_with('-') || word == "-" {
            // Non-option word: it and every remaining word are the pattern
            // list (loptend); no further option parsing happens.
            patterns = args[index..].iter().map(String::as_str).collect();
            break;
        }
        if word == "--help" {
            if let Some(topic) = find_topic("help") {
                print_topic_long(topic, stdout)?;
            }
            return Ok(EX_USAGE);
        }
        if word == "--" {
            patterns = args[index + 1..].iter().map(String::as_str).collect();
            break;
        }
        for option in word[1..].chars() {
            match option {
                'd' => dflag = true,
                'm' => mflag = true,
                's' => sflag = true,
                _ => {
                    writeln!(
                        stderr,
                        "{}help: -{option}: invalid option",
                        diagnostic_prefix()
                    )?;
                    writeln!(stderr, "help: usage: help [-dms] [pattern ...]")?;
                    return Ok(EX_USAGE);
                }
            }
        }
        index += 1;
    }

    if patterns.is_empty() {
        print_help_list(stdout, layout)?;
        return Ok(EXECUTION_SUCCESS);
    }

    // help.def:131-136: when the first pattern word is a glob pattern,
    // announce the search (ngettext picks keyword/keywords on whether the
    // whole word list has more than one member).
    if glob_pattern_p(patterns[0]) {
        let keyword = if patterns.len() > 1 {
            "keywords"
        } else {
            "keyword"
        };
        writeln!(
            stdout,
            "Shell commands matching {keyword} `{}'",
            patterns.join(", ")
        )?;
        writeln!(stdout)?;
    }

    // help.def:138-181: for each pattern, pass 1 takes exact or pattern
    // (strmatch, FNMATCH_EXTFLAG) matches over shell_builtins order; pass 2
    // runs only when pass 1 found nothing for that pattern and takes prefix
    // matches (strncmp of plen bytes).
    let mut match_found = 0usize;
    let last_pattern = patterns[patterns.len() - 1];
    for &pattern in &patterns {
        let mut this_found = false;
        // A literal pattern (no glob metacharacters, no backslash) can
        // only match the identical topic name under shell pattern
        // semantics, so pass 1 skips the full matcher for it — the
        // common `help echo' case otherwise runs the matcher against
        // every topic in the table.
        let literal = pattern_is_literal(pattern);
        for pass in 1..=2u8 {
            for topic in HELP_TOPICS_TABLE.iter() {
                let matched = if pass == 1 {
                    topic.name == pattern
                        || (!literal && {
                            #[cfg(test)]
                            MATCHER_CALLS.with(|c| c.set(c.get() + 1));
                            crate::executor::conditional::shell_pattern_matches(pattern, topic.name)
                        })
                } else {
                    topic.name.starts_with(pattern)
                };
                if !matched {
                    continue;
                }
                this_found = true;
                match_found += 1;
                // help.def:161-176: -d wins over -m; without them print
                // `name: short_doc', and the long doc unless -s.
                if dflag {
                    show_desc(topic, stdout)?;
                } else if mflag {
                    show_manpage(topic, stdout)?;
                } else {
                    print_topic_synopsis(topic, stdout)?;
                    if !sflag {
                        print_topic_longdoc(topic, stdout)?;
                    }
                }
            }
            if pass == 1 && this_found {
                break;
            }
        }
    }

    // help.def:183-187: no topic matched any pattern; the diagnostic names
    // the last pattern searched.  (`help bash' deliberately does nothing
    // special, per the comment at help.def:129.) GNU has no `sudo` help
    // topic either — rubash#759 item 4: with the sudo builtin hidden behind
    // the embedding-host elevation handler, `help sudo` takes this same
    // no-topics form instead of a hand-written page.
    if match_found == 0 {
        writeln!(
            stderr,
            "{}help: no help topics match `{last_pattern}'.  Try `help help' or `man -k {last_pattern}' or `info {last_pattern}'.",
            diagnostic_prefix()
        )?;
        return Ok(EXECUTION_FAILURE);
    }

    Ok(EXECUTION_SUCCESS)
}

fn find_topic(name: &str) -> Option<&'static HelpTopic> {
    HELP_TOPICS_TABLE.iter().find(|topic| topic.name == name)
}

/// The short documentation line for a builtin's help topic, for the
/// declaration table's `DocId` resolution (Stage-2 ④ Phase 0).
/// `None` when the name has no topic (rubash's own `env`).
pub(crate) fn builtin_short_doc(name: &str) -> Option<&'static str> {
    find_topic(name).map(|topic| topic.short_doc)
}

// help.def:172: `name: short_doc'.
fn print_topic_synopsis<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    writeln!(stdout, "{}: {}", topic.name, topic.short_doc)
}

// help.def:224-243 show_longdoc: every long-documentation line is printed
// with a BASE_INDENT (builtins.h:50) four-space prefix; blank documentation
// lines render as four spaces.  A doc string that mkbuiltins left ending in
// `\n` (a `#`-guard line after the last text line) renders as one final
// EMPTY line instead (see help_texts.rs).
fn print_topic_longdoc<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    for line in topic.doc {
        writeln!(stdout, "    {line}")?;
    }
    if topic.trailing_newline {
        writeln!(stdout)?;
    }
    Ok(())
}

// builtin_help (help.def:192-204), also used by `help --help`.
fn print_topic_long<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    print_topic_synopsis(topic, stdout)?;
    print_topic_longdoc(topic, stdout)
}

/// CASE_HELPOPT (builtins/common.h:31-36): a `--help` word in option
/// position makes the builtin print its own help. Shared by builtins that
/// run internal_getopt (the caller returns EX_USAGE, as the macro does).
pub(crate) fn print_builtin_help<W>(name: &str, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    if let Some(topic) = find_topic(name) {
        print_topic_long(topic, stdout)?;
    }
    Ok(())
}

// help.def:245-283 show_desc: `name - <first doc line>'.
fn show_desc<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    writeln!(
        stdout,
        "{} - {}",
        topic.name,
        topic.doc.first().copied().unwrap_or("")
    )
}

// help.def:287-368 show_manpage: pseudo-manpage rendering.  The version,
// copyright, and license lines come from version.c:90-94 show_shell_version
// and version.c:50-51 bash_copyright/bash_license (the license string itself
// ends in a newline, so the page ends with a blank line).
fn show_manpage<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    writeln!(stdout, "NAME")?;
    writeln!(
        stdout,
        "    {} - {}",
        topic.name,
        topic.doc.first().copied().unwrap_or("")
    )?;
    writeln!(stdout)?;
    writeln!(stdout, "SYNOPSIS")?;
    writeln!(stdout, "    {}", topic.short_doc)?;
    writeln!(stdout)?;
    writeln!(stdout, "DESCRIPTION")?;
    print_topic_longdoc(topic, stdout)?;
    writeln!(stdout)?;
    writeln!(stdout, "SEE ALSO")?;
    writeln!(stdout, "    bash(1)")?;
    writeln!(stdout)?;
    writeln!(stdout, "IMPLEMENTATION")?;
    writeln!(
        stdout,
        "    GNU bash, version {} ({})",
        crate::executor::bash_version_value(),
        crate::executor::machtype_value()
    )?;
    writeln!(
        stdout,
        "    Copyright (C) 2025 Free Software Foundation, Inc."
    )?;
    writeln!(
        stdout,
        "    License GPLv3+: GNU GPL version 3 or later <http://gnu.org/licenses/gpl.html>"
    )?;
    writeln!(stdout)
}

/// True when `pattern` carries nothing a shell pattern matcher could
/// interpret: no `*` or `?`, no `[` that a `]` could close, no backslash, and no extglob
/// introducer (`+(`, `@(`, `!(`). Such a pattern matches only the
/// identical string, so an equality test is the whole match.
fn pattern_is_literal(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    // A `[` with no `]` anywhere in the word cannot open a complete
    // bracket expression, so the matcher reads it as a literal `[`.
    let has_close = chars.contains(&']');
    for (index, ch) in chars.iter().enumerate() {
        match ch {
            '*' | '?' | '\\' => return false,
            '[' if has_close => return false,
            '+' | '@' | '!' if chars.get(index + 1) == Some(&'(') => {
                return false;
            }
            _ => {}
        }
    }
    true
}

// lib/glob/glob_loop.c internal_glob_pattern_p (24-77), reached through
// glob_pattern_p (lib/glob/glob.c:155): `*' and `?' anywhere, a `]' that
// closes an earlier `[' (bracket expressions must be complete), and the
// extended-glob openers `+(' `@(' `!(' make the word a pattern; a backslash
// hides the following character, and a trailing backslash is not a pattern.
fn glob_pattern_p(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut bracket_open = false;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '?' | '*' => return true,
            '[' => bracket_open = true,
            ']' => {
                if bracket_open {
                    return true;
                }
            }
            '+' | '@' | '!' => {
                if chars.get(index + 1) == Some(&'(') {
                    return true;
                }
            }
            '\\' => {
                if index + 1 < chars.len() {
                    index += 1;
                } else {
                    return false;
                }
            }
            _ => {}
        }
        index += 1;
    }
    false
}

pub(crate) fn print_caller_help_with_io<W>(stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    if let Some(topic) = find_topic("caller") {
        return print_topic_long(topic, stdout);
    }
    Ok(())
}

#[path = "help_listing.rs"]
mod help_listing;
use help_listing::print_help_list;

fn diagnostic_prefix() -> String {
    // The single argv[0] carrier chain (builtins::prefix,
    // rubash#2791): the old fallback's "rubash: " literal named
    // every renamed shell "rubash" whenever one arm was missing.
    crate::builtins::prefix::diagnostic_prefix(&crate::builtins::prefix::session_carrier)
}

#[cfg(test)]
thread_local! {
    static MATCHER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let layout = HelpListingLayout {
            columns_var: None,
            multibyte: false,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = execute_with_io_and_layout(&args, &mut out, &mut err, &layout).unwrap();
        (status, String::from_utf8(out).unwrap())
    }

    #[test]
    fn lone_open_bracket_topic_skips_the_pattern_matcher() {
        MATCHER_CALLS.with(|c| c.set(0));
        let (status, out) = run(&["["]);
        assert_eq!(status, 0);
        assert!(out.starts_with("[: [ arg... ]\n"));
        assert_eq!(MATCHER_CALLS.with(|c| c.get()), 0);
    }

    #[test]
    fn complete_bracket_expression_still_uses_the_matcher() {
        MATCHER_CALLS.with(|c| c.set(0));
        let (status, out) = run(&["[ec]cho"]);
        assert_eq!(status, 0);
        assert!(out.contains("echo: echo [-neE] [arg ...]"));
        assert!(MATCHER_CALLS.with(|c| c.get()) > 0);
    }

    #[test]
    fn unclosed_bracket_pattern_is_literal() {
        assert!(pattern_is_literal("["));
        assert!(pattern_is_literal("[["));
        assert!(!pattern_is_literal("[a]"));
        assert!(!pattern_is_literal("[]"));
        assert!(!pattern_is_literal("a*"));
    }
}
