use super::find_topic;
use super::help_texts::HelpTopic;
use std::io::{self, Write};

// help.def:172: `name: short_doc'.
pub(super) fn print_topic_synopsis<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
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
pub(super) fn print_topic_longdoc<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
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
pub(super) fn print_topic_long<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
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
pub(super) fn show_desc<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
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
pub(super) fn show_manpage<W>(topic: &HelpTopic, stdout: &mut W) -> io::Result<()>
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
pub(super) fn pattern_is_literal(pattern: &str) -> bool {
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
pub(super) fn glob_pattern_p(pattern: &str) -> bool {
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
