use super::cp_node::CpNode;
use super::*;

/// gnulib getopt_long resolution shared by the emulated coreutils
/// applets in this file (cp/touch/rm/mkfifo): a typed long option
/// resolves by exact match or by unambiguous prefix against the
/// command's table, and option VALUES resolve the same way through
/// argmatch. The diagnostic forms are the coreutils 9.4 shapes
/// measured against the local oracle (rubash#1941/#1942/#1946/#1947):
/// an unknown option is reported with the whole typed word (an
/// attached `=value` included), an ambiguous prefix lists every
/// candidate in table order (again with the whole typed word), a
/// no-argument option given `=value` and a value-list failure are
/// reported under the canonical name, and every form carries the
/// `Try '<cmd> --help'` line except rm's preserve-root pair, which
/// coreutils prints bare.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LongArg {
    /// No argument; an attached `=value` is an error.
    NoArg,
    /// An argument is required: attached, or the next word.
    Required,
    /// An argument may be attached with `=` but the next word is
    /// never consumed.
    Optional,
}

#[derive(Clone, Copy)]
pub(super) struct LongOption {
    pub(super) name: &'static str,
    pub(super) arg: LongArg,
    /// rm's --no-preserve-root: coreutils accepts the option only
    /// spelled in full (`rm: you may not abbreviate the
    /// --no-preserve-root option`, no Try line).
    pub(super) no_abbrev: bool,
}

pub(super) const fn long_option(name: &'static str, arg: LongArg) -> LongOption {
    LongOption {
        name,
        arg,
        no_abbrev: false,
    }
}

pub(super) const fn long_option_no_abbrev(name: &'static str, arg: LongArg) -> LongOption {
    LongOption {
        name,
        arg,
        no_abbrev: true,
    }
}

pub(super) enum LongResolution<'a> {
    Matched(&'a LongOption),
    Unknown,
    Ambiguous(Vec<&'a str>),
    /// The typed text abbreviates a no_abbrev option.
    Abbreviated(&'a LongOption),
}

/// Resolve the name part of one `--name[=value]` word against TABLE
/// the way gnulib getopt_long does: an exact match wins outright;
/// otherwise the typed text must be a prefix of exactly one entry.
pub(super) fn resolve_long_option<'a>(typed: &str, table: &'a [LongOption]) -> LongResolution<'a> {
    if typed.is_empty() {
        return LongResolution::Unknown;
    }
    if let Some(entry) = table.iter().find(|entry| entry.name == typed) {
        return LongResolution::Matched(entry);
    }
    let matches: Vec<&LongOption> = table
        .iter()
        .filter(|entry| entry.name.starts_with(typed))
        .collect();
    match matches.as_slice() {
        [] => LongResolution::Unknown,
        [only] => {
            if only.no_abbrev {
                LongResolution::Abbreviated(only)
            } else {
                LongResolution::Matched(only)
            }
        }
        many => LongResolution::Ambiguous(many.iter().map(|entry| entry.name).collect()),
    }
}

/// coreutils argmatch for an option VALUE (cp --preserve lists,
/// touch --time, cp --update): the value resolves by exact match or
/// unambiguous prefix; entries sharing a group collapse into one
/// value (touch's --time synonyms atime/access/use are one value, so
/// `ac` is unambiguous). The empty value matches every entry and is
/// therefore ambiguous whenever the list names two values — the
/// "ambiguous argument ''" wording, never "invalid".
pub(super) enum ArgMatch<'a> {
    Matched(&'a str, u8),
    Invalid,
    Ambiguous,
}

pub(super) fn argmatch<'a>(value: &str, valid: &[(&'a str, u8)]) -> ArgMatch<'a> {
    if let Some((name, group)) = valid.iter().find(|(name, _)| *name == value) {
        return ArgMatch::Matched(name, *group);
    }
    let mut matched: Option<(&str, u8)> = None;
    for (name, group) in valid {
        if !name.starts_with(value) {
            continue;
        }
        match matched {
            None => matched = Some((name, *group)),
            Some((_, seen_group)) if seen_group == *group => {}
            Some(_) => return ArgMatch::Ambiguous,
        }
    }
    match matched {
        Some((name, group)) => ArgMatch::Matched(name, group),
        None => ArgMatch::Invalid,
    }
}

pub(super) fn diag_try_line(stderr: &mut Vec<u8>, prog: &str) {
    let _ = writeln!(stderr, "Try '{prog} --help' for more information.");
}

/// `<prog>: unrecognized option '--<whole typed word>'` + Try line.
/// The whole word is reported, an attached `=value` included
/// (glibc getopt_long; measured for cp/rm/touch alike).
pub(super) fn diag_unrecognized_option(stderr: &mut Vec<u8>, prog: &str, whole_word: &str) {
    let _ = writeln!(stderr, "{prog}: unrecognized option '{whole_word}'");
    diag_try_line(stderr, prog);
}

/// `<prog>: option '--<whole typed word>' is ambiguous; possibilities:
/// '--a' '--b'` + Try line, candidates in table order.
pub(super) fn diag_ambiguous_option(
    stderr: &mut Vec<u8>,
    prog: &str,
    whole_word: &str,
    candidates: &[&str],
) {
    let listed: Vec<String> = candidates
        .iter()
        .map(|name| format!("'--{name}'"))
        .collect();
    let _ = writeln!(
        stderr,
        "{prog}: option '{whole_word}' is ambiguous; possibilities: {}",
        listed.join(" ")
    );
    diag_try_line(stderr, prog);
}

/// `<prog>: option '--<canonical>' doesn't allow an argument` + Try
/// line (rubash#1946: the canonical name is reported even when the
/// user typed an abbreviation).
pub(super) fn diag_option_no_argument_allowed(stderr: &mut Vec<u8>, prog: &str, canonical: &str) {
    let _ = writeln!(
        stderr,
        "{prog}: option '--{canonical}' doesn't allow an argument"
    );
    diag_try_line(stderr, prog);
}

/// `<prog>: option '--<canonical>' requires an argument` + Try line.
pub(super) fn diag_option_requires_argument(stderr: &mut Vec<u8>, prog: &str, canonical: &str) {
    let _ = writeln!(
        stderr,
        "{prog}: option '--{canonical}' requires an argument"
    );
    diag_try_line(stderr, prog);
}

/// `<prog>: option requires an argument -- '<ch>'` + Try line (the
/// short-option missing-value form).
pub(super) fn diag_short_option_requires_argument(stderr: &mut Vec<u8>, prog: &str, flag: char) {
    let _ = writeln!(stderr, "{prog}: option requires an argument -- '{flag}'");
    diag_try_line(stderr, prog);
}

/// `<prog>: invalid option -- '<ch>'` + Try line.
pub(super) fn diag_invalid_short_option(stderr: &mut Vec<u8>, prog: &str, flag: char) {
    let _ = writeln!(stderr, "{prog}: invalid option -- '{flag}'");
    diag_try_line(stderr, prog);
}

/// `<prog>: invalid argument '<value>' for '--<canonical>'` (or the
/// "ambiguous argument" wording) + the `Valid arguments are:` block
/// (one `  - '<line>'` per line) + Try line — the argmatch failure
/// form shared by cp --preserve/--update and touch --time.
pub(super) fn diag_invalid_value(
    stderr: &mut Vec<u8>,
    prog: &str,
    canonical: &str,
    value: &str,
    ambiguous: bool,
    valid_lines: &[&str],
) {
    if ambiguous {
        let _ = writeln!(
            stderr,
            "{prog}: ambiguous argument '{value}' for '--{canonical}'"
        );
    } else {
        let _ = writeln!(
            stderr,
            "{prog}: invalid argument '{value}' for '--{canonical}'"
        );
    }
    let _ = writeln!(stderr, "Valid arguments are:");
    for line in valid_lines {
        let _ = writeln!(stderr, "  - '{line}'");
    }
    diag_try_line(stderr, prog);
}

/// mkfifo's long-option table (coreutils mkfifo.c).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) const MKFIFO_LONG_OPTIONS: &[LongOption] = &[
    long_option("context", LongArg::Optional),
    long_option("help", LongArg::NoArg),
    long_option("mode", LongArg::Required),
    long_option("version", LongArg::NoArg),
];

/// rm's long-option table (coreutils rm.c). --no-preserve-root is
/// no_abbrev: coreutils accepts it only spelled in full.
pub(super) const RM_LONG_OPTIONS: &[LongOption] = &[
    long_option("dir", LongArg::NoArg),
    long_option("force", LongArg::NoArg),
    long_option("help", LongArg::NoArg),
    long_option("interactive", LongArg::Optional),
    long_option("one-file-system", LongArg::NoArg),
    long_option_no_abbrev("no-preserve-root", LongArg::NoArg),
    long_option("preserve-root", LongArg::Optional),
    long_option("recursive", LongArg::NoArg),
    long_option("verbose", LongArg::NoArg),
    long_option("version", LongArg::NoArg),
];

/// rubash#1636: whether an rm invocation carries an option shape
/// the emulation accepts but does not implement — the interactive
/// forms (-i/-I/--interactive, any `--interactive=WHEN`) and
/// --one-file-system. The scan mirrors the handler's classification:
/// options may appear anywhere before the `--` terminator (getopt
/// permutation); words after it are operands, as is a bare `-`.
pub(super) fn rm_declines(words: &[String]) -> bool {
    let mut no_more_options = false;
    for word in words {
        let arg = word.as_str();
        if no_more_options {
            continue;
        }
        if arg == "--" {
            no_more_options = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let typed = long.split('=').next().unwrap_or(long);
            if let LongResolution::Matched(entry) = resolve_long_option(typed, RM_LONG_OPTIONS) {
                if matches!(entry.name, "interactive" | "one-file-system") {
                    return true;
                }
            }
            continue;
        }
        if arg.len() > 1
            && arg.starts_with('-')
            && arg[1..].chars().any(|ch| ch == 'i' || ch == 'I')
        {
            return true;
        }
    }
    false
}

/// rubash#1636: whether a mkdir invocation uses any option shape
/// other than the two the emulation implements exactly (-p and
/// --parents). The handler's parse consumes every other `-`-word as
/// a flag and drops it, so the declined class is "any option word in
/// flag position" (before the `--` terminator): -m/--mode in every
/// form, -v/--verbose, -Z/--context, bundles carrying them, unknown
/// options, and the --help/--version info requests.
/// rubash#4150: a prefix that is exactly a drive designator —
/// `C:` or `/C:` — while the operand continues past it with '/'
/// names the drive root, not a relative directory: the operand
/// is drive-absolute, and GNU coreutils mkdir.c `make_ancestors`
/// never creates the root. Returns the drive letter. A bare
/// `C:` OPERAND (nothing follows it) is not a root spelling —
/// it keeps the funnel's relative colon-name encoding, the
/// Git Bash agreement of the report's example 3.
pub(super) fn mkdir_drive_root_prefix(operand: &str, prefix: &str) -> Option<char> {
    let letter = match prefix.as_bytes() {
        [letter, b':'] if letter.is_ascii_alphabetic() => *letter as char,
        [b'/', letter, b':'] if letter.is_ascii_alphabetic() => *letter as char,
        _ => return None,
    };
    if operand.as_bytes().get(prefix.len()) == Some(&b'/') {
        Some(letter)
    } else {
        None
    }
}

/// rubash#4150: whether the operand carries a colon in a
/// non-final component (`x:y/z`, `C:/a:b/c`). The funnel
/// encodes a colon only in the final component, so for these
/// operands resolving each ancestor prefix independently is
/// not chain-preserving — the walk resolves them as a chain
/// instead (see mkdir_create_parents). A leading drive
/// designator (`C:` of a drive-absolute operand) is a root
/// spelling, not a name colon, and does not count.
pub(super) fn mkdir_colon_component_chains(operand: &str) -> bool {
    let components: Vec<&str> = operand.split('/').filter(|c| !c.is_empty()).collect();
    if components.len() < 2 {
        return false;
    }
    let mut first = 0;
    let head = components[0];
    if head.len() == 2 && head.as_bytes()[0].is_ascii_alphabetic() && head.as_bytes()[1] == b':' {
        // The designator counts only when the operand continues
        // with '/' right after it (drive-absolute); `C:foo/z`
        // keeps `C:foo` as an ordinary colon component.
        let after = if operand.starts_with('/') { 3 } else { 2 };
        if operand.as_bytes().get(after) == Some(&b'/') {
            first = 1;
        }
    }
    components[first..components.len() - 1]
        .iter()
        .any(|component| component.contains(':'))
}

/// The operand text truncated after each of its components, in
/// order: `a/b` -> ["a", "a/b"], `./a/b` -> [".", "./a",
/// "./a/b"], `a/./b` -> ["a", "a/.", "a/./b"], `a//b` ->
/// ["a", "a//b"]. The literal separators survive — GNU names the
/// failing component in the operand's own spelling (rubash#3333).
/// An operand of only slashes, or the empty string, yields no
/// prefix. Slicing is safe: cuts land on '/' bytes, which are
/// ASCII and never inside a multi-byte UTF-8 sequence.
pub(super) fn mkdir_parent_prefixes(operand: &str) -> Vec<&str> {
    let bytes = operand.as_bytes();
    let mut prefixes = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i] == b'/' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j] != b'/' {
            j += 1;
        }
        prefixes.push(&operand[..j]);
        i = j;
    }
    prefixes
}

pub(super) fn mkdir_declines(words: &[String]) -> bool {
    let mut no_more_flags = false;
    for word in words {
        let arg = word.as_str();
        if no_more_flags {
            continue;
        }
        if arg == "--" {
            no_more_flags = true;
            continue;
        }
        if arg.len() > 1 && arg.starts_with('-') && arg != "-p" && arg != "--parents" {
            return true;
        }
    }
    false
}

/// touch's long-option table (coreutils touch.c). --file is NOT in
/// it: coreutils 9.4 answers `unrecognized option '--file'`.
pub(super) const TOUCH_LONG_OPTIONS: &[LongOption] = &[
    long_option("date", LongArg::Required),
    long_option("help", LongArg::NoArg),
    long_option("no-create", LongArg::NoArg),
    long_option("no-dereference", LongArg::NoArg),
    long_option("reference", LongArg::Required),
    long_option("time", LongArg::Required),
    long_option("version", LongArg::NoArg),
];

/// touch --time values with their argmatch groups: the three atime
/// synonyms are one value, the two mtime synonyms another, so a
/// prefix naming only synonyms of one value is unambiguous.
pub(super) const TOUCH_TIME_VALUES: &[(&str, u8)] = &[
    ("atime", 0),
    ("access", 0),
    ("use", 0),
    ("mtime", 1),
    ("modify", 1),
];

/// The --time `Valid arguments are:` lines, in the shape
/// diag_invalid_value prints them (`  - '<line>'` per line).
pub(super) const TOUCH_TIME_VALID_LINES: &[&str] = &["atime', 'access', 'use", "mtime', 'modify"];

/// rubash#1636: whether a touch invocation declines — it carries
/// -h/--no-dereference (parsed as a no-op; the stamp would land on
/// the symlink target instead of the link), or it has no operands at
/// all (the emulation exited 0 silently; GNU reports a missing file
/// operand). The walk mirrors the handler's option grammar so value
/// words for -t/-d/-r/--date/--reference/--time are never mistaken
/// for operands or options.
pub(super) fn touch_declines(words: &[String]) -> bool {
    let mut operands = 0usize;
    let mut no_more_options = false;
    let mut index = 0;
    while index < words.len() {
        let arg = words[index].as_str();
        index += 1;
        if no_more_options || !arg.starts_with('-') || arg == "-" {
            operands += 1;
            continue;
        }
        if arg == "--" {
            no_more_options = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (typed, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            if let LongResolution::Matched(entry) = resolve_long_option(typed, TOUCH_LONG_OPTIONS) {
                match entry.name {
                    "no-dereference" => return true,
                    "date" | "reference" | "time" if attached.is_none() => {
                        index += 1;
                    }
                    _ => {}
                }
            }
            continue;
        }
        let shorts = &arg[1..];
        let mut position = 0;
        let mut cluster_done = false;
        while position < shorts.len() && !cluster_done {
            let flag = shorts[position..].chars().next().unwrap_or('\0');
            position += flag.len_utf8();
            match flag {
                'h' => return true,
                't' | 'd' | 'r' => {
                    if position >= shorts.len() {
                        index += 1;
                    }
                    cluster_done = true;
                }
                _ => {}
            }
        }
    }
    operands == 0
}

/// cp's long-option table in coreutils cp.c declaration order —
/// the order is observable: an ambiguous prefix lists its candidates
/// in table order (measured: `--re` → '--recursive'
/// '--remove-destination' '--reflink'; `--c` → '--copy-contents'
/// '--context').
pub(super) const CP_LONG_OPTIONS: &[LongOption] = &[
    long_option("archive", LongArg::NoArg),
    long_option("attributes-only", LongArg::NoArg),
    long_option("backup", LongArg::Optional),
    long_option("copy-contents", LongArg::NoArg),
    long_option("context", LongArg::Optional),
    long_option("dereference", LongArg::NoArg),
    long_option("force", LongArg::NoArg),
    long_option("help", LongArg::NoArg),
    long_option("interactive", LongArg::NoArg),
    long_option("link", LongArg::NoArg),
    long_option("logical", LongArg::NoArg),
    long_option("no-clobber", LongArg::NoArg),
    long_option("no-dereference", LongArg::NoArg),
    long_option("no-preserve", LongArg::Required),
    long_option("no-target-directory", LongArg::NoArg),
    long_option("one-file-system", LongArg::NoArg),
    long_option("parents", LongArg::NoArg),
    long_option("physical", LongArg::NoArg),
    long_option("preserve", LongArg::Optional),
    long_option("recursive", LongArg::NoArg),
    long_option("remove-destination", LongArg::NoArg),
    long_option("reflink", LongArg::Optional),
    long_option("sparse", LongArg::Required),
    long_option("strip-trailing-slashes", LongArg::NoArg),
    long_option("suffix", LongArg::Required),
    long_option("symbolic-link", LongArg::NoArg),
    long_option("target-directory", LongArg::Required),
    long_option("update", LongArg::Optional),
    long_option("verbose", LongArg::NoArg),
    long_option("version", LongArg::NoArg),
];

/// The cp long options whose semantics this emulation does not
/// implement: resolving to one declines the invocation to the real
/// binary (the cp_declines narrowing, rubash#1636). --dereference
/// and --logical are NOT here: the emulation always follows links,
/// so both are honest no-ops.
pub(super) fn cp_long_option_declines(name: &str) -> bool {
    matches!(
        name,
        "attributes-only"
            | "backup"
            | "copy-contents"
            | "context"
            | "force"
            | "help"
            | "link"
            | "no-dereference"
            | "no-target-directory"
            | "one-file-system"
            | "parents"
            | "physical"
            | "reflink"
            | "sparse"
            | "strip-trailing-slashes"
            | "suffix"
            | "symbolic-link"
            | "version"
    )
}

/// The --preserve/--no-preserve attribute names (coreutils cp.c
/// argmatch table), in the order the `Valid arguments are:` block
/// prints them.
pub(super) const CP_PRESERVE_VALUES: &[(&str, u8)] = &[
    ("mode", 0),
    ("timestamps", 1),
    ("ownership", 2),
    ("links", 3),
    ("context", 4),
    ("xattr", 5),
    ("all", 6),
];

pub(super) const CP_PRESERVE_VALID_LINES: &[&str] = &[
    "mode",
    "timestamps",
    "ownership",
    "links",
    "context",
    "xattr",
    "all",
];

/// The --update values (coreutils cp.c argmatch table).
pub(super) const CP_UPDATE_VALUES: &[(&str, u8)] = &[("all", 0), ("none", 1), ("older", 2)];

pub(super) const CP_UPDATE_VALID_LINES: &[&str] = &["all", "none", "older"];

/// The attributes a cp invocation preserves (rubash#1941): mode and
/// timestamps are stamped by cp_apply_preserved; links reroutes a
/// repeated source inode to a hard link (cp_link_destination); xattr
/// and context copy through the platform attribute store on unix.
/// Ownership parses and is skipped, matching what an unprivileged
/// GNU cp can actually honor.
#[derive(Clone, Copy, Default)]
pub(super) struct CpPreserve {
    pub(super) mode: bool,
    pub(super) times: bool,
    pub(super) links: bool,
    pub(super) xattr: bool,
    pub(super) context: bool,
}

impl CpPreserve {
    pub(super) fn set_all(&mut self, value: bool) {
        self.mode = value;
        self.times = value;
        self.links = value;
        self.xattr = value;
        self.context = value;
    }
}

/// One bad --preserve/--no-preserve element: the offending text and
/// whether argmatch found it ambiguous (an empty element, or a
/// prefix of two attributes) rather than invalid.
pub(super) struct CpBadAttribute {
    pub(super) text: String,
    pub(super) ambiguous: bool,
}

/// rubash#1636: whether a cp invocation uses an option shape the
/// emulation accepts but does not implement — link creation
/// (-l/--link, -s/--symbolic-link: both produced a plain copy), the
/// no-dereference policy (-d/-P/--no-dereference: the copy always
/// follows symlinks), --parents, the backup machinery (--backup,
/// -S/--suffix), -Z/--context, -f/--force (the unlink-and-retry
/// semantics are not modeled), the --help/--version info requests
/// (--help printed the emulation's own short text to stderr), and
/// --update values other than the implemented `older` semantics
/// (any value, `all` included, was read as `older`; a bare --update
/// is `older` on the coreutils oracle and stays). The walk mirrors
/// the handler's grammar (notably -t consuming the next word).
pub(super) fn cp_declines(words: &[String]) -> bool {
    let mut no_more_flags = false;
    let mut index = 0;
    while index < words.len() {
        let arg = words[index].as_str();
        index += 1;
        if no_more_flags || arg == "-" || !arg.starts_with('-') {
            continue;
        }
        if arg == "--" {
            no_more_flags = true;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (typed, value) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (rest, None),
            };
            let entry = match resolve_long_option(typed, CP_LONG_OPTIONS) {
                LongResolution::Matched(entry) => entry,
                // Unknown and ambiguous words are the handler's to
                // diagnose (GNU diagnoses them too); a decline is
                // only for shapes GNU accepts but the emulation does
                // not implement.
                _ => continue,
            };
            if cp_long_option_declines(entry.name) {
                return true;
            }
            match entry.name {
                "update" => {
                    // Only the implemented `older` semantics stay
                    // (a bare --update is `older` on the oracle);
                    // all/none decline, and an unresolvable value
                    // declines so the real binary prints the argmatch
                    // diagnostic.
                    match value {
                        None => {}
                        Some(text) => match argmatch(text, CP_UPDATE_VALUES) {
                            ArgMatch::Matched("older", _) => {}
                            _ => return true,
                        },
                    }
                }
                "target-directory" if value.is_none() => {
                    index += 1;
                }
                _ => {}
            }
            continue;
        }
        let chars: Vec<char> = arg[1..].chars().collect();
        let mut position = 0;
        while position < chars.len() {
            match chars[position] {
                'l' | 's' | 'd' | 'P' | 'Z' | 'f' | 'S' | 'T' => return true,
                't' => {
                    // -t takes the rest of the cluster as its value,
                    // or the next word when it ends the cluster.
                    if position + 1 == chars.len() {
                        index += 1;
                    }
                    break;
                }
                _ => {}
            }
            position += 1;
        }
    }
    false
}

/// cp's help text, scoped to the forms this implementation honours.
///
/// Whether an rm operand's target IS the root directory, for the
/// preserve-root failsafe (rubash#1847). A bare symlink operand
/// names the link itself — GNU unlinks it and never follows it to
/// the target — so symlink metadata excludes it; a trailing slash
/// makes symlink_metadata resolve through the link, so a slashed
/// link to the root still counts. Identity is canonical-path
/// equality with the root's own mapping, which covers the `//`
/// spelling and symlink chains without any name matching.
pub(super) fn rm_operand_resolves_to_root(
    target: &std::path::Path,
    root: &std::path::Path,
) -> bool {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => return false,
        Ok(_) => {}
        Err(_) => return false,
    }
    match (fs::canonicalize(target), fs::canonicalize(root)) {
        (Ok(target), Ok(root)) => target == root,
        _ => false,
    }
}

/// rm_operand_resolves_to_root's node form (rubash#3276), spent
/// only for an anchor-rooted operand: the string canonicalize
/// cannot walk through the dead component, so the verdict compares
/// identities instead — the operand's followed (dev, ino) against
/// the root node's, under the same symlink exclusion (a symlink
/// operand names the link, never the root). The (0, 0) identity is
/// the non-unix placeholder CpStat carries and never counts.
pub(super) fn rm_node_resolves_to_root(node: &CpNode, root: &CpNode) -> bool {
    match node.symlink_stat() {
        Ok(stat) if stat.is_symlink => return false,
        Ok(_) => {}
        Err(_) => return false,
    }
    match (node.stat(), root.stat()) {
        (Ok(target), Ok(root)) => {
            (target.dev, target.ino) != (0, 0) && (target.dev, target.ino) == (root.dev, root.ino)
        }
        _ => false,
    }
}

/// The name the preserve-root diagnostic prints for an operand: the
/// walked path (fts) collapses a leading run of three or more
/// slashes to one, while a leading pair is preserved as its own
/// spelling — which is why `//` carries the ` (same as '/')` suffix
/// and `///` is reported as plain `/` (coreutils 9.4 probes).
pub(super) fn rm_root_display_name(operand: &str) -> String {
    let leading = operand.bytes().take_while(|byte| *byte == b'/').count();
    if leading >= 3 {
        format!("/{}", &operand[leading..])
    } else {
        operand.to_string()
    }
}

/// cp quotes names with quotearg_colon: single quotes around the name, and
/// an embedded single quote becomes '\'' .
/// coreutils' last-component test for the rm dot refusal: trailing
/// slashes do not hide the component (`existing/../` and `./` still name
/// `..`/`.`); a bare root names the root, not a dot component.
pub(super) fn rm_operand_is_dot_or_dotdot(operand: &str) -> bool {
    let normalized = operand.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    last == "." || last == ".."
}

pub(super) fn cp_quoted_name(name: &str) -> String {
    let mut out = String::new();
    out.push('\u{27}');
    for ch in name.chars() {
        if ch == '\u{27}' {
            out.push('\u{27}');
            out.push('\u{5c}');
            out.push('\u{27}');
            out.push('\u{27}');
        } else {
            out.push(ch);
        }
    }
    out.push('\u{27}');
    out
}

/// cp's overwrite prompt. EOF or anything but a leading y/Y is a refusal.
pub(super) fn cp_confirm_overwrite(target_display: &str) -> bool {
    use std::io::{BufRead, Write};
    let mut prompt = String::from("cp: overwrite ");
    prompt.push_str(&cp_quoted_name(target_display));
    prompt.push_str("? ");
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(prompt.as_bytes());
    let _ = stderr.flush();
    let mut answer = String::new();
    match std::io::stdin().lock().read_line(&mut answer) {
        Ok(0) => false,
        Ok(_) => answer.trim_start().starts_with(['y', 'Y']),
        Err(_) => false,
    }
}

/// cp without -p sets the destination's modification time to now. Rust's
/// fs::copy preserves the source's timestamps (it uses CopyFileW on
/// Windows), so the value must be reset explicitly; otherwise -u compares
/// against the stale source time instead of the copy time.
#[cfg(windows)]
pub(super) fn cp_set_modified_now(target: &CpNode) {
    // At roots are unix-only; a windows target is always a Plain
    // node and its joined path is the name CreateFileW opens.
    let target_buf = target.eff_path();
    let target = target_buf.as_path();
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, SetFileTime};

    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

    // FILETIME counts 100-nanosecond intervals since 1601-01-01 in UTC,
    // while SystemTime is anchored at 1970-01-01. The 11644473600-second
    // offset converts between the two.
    const FILETIME_EPOCH_OFFSET_SECS: u64 = 11_644_473_600;
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = (duration.as_secs() + FILETIME_EPOCH_OFFSET_SECS) * 10_000_000
        + (duration.subsec_nanos() as u64) / 100;
    let mut wide: Vec<u16> = target.to_string_lossy().encode_utf16().collect();
    wide.push(0);

    let last_write = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        );
        if handle != INVALID_HANDLE_VALUE {
            SetFileTime(handle, std::ptr::null(), std::ptr::null(), &last_write);
            CloseHandle(handle);
        }
    }
}

#[cfg(not(windows))]
pub(super) fn cp_set_modified_now(_target: &CpNode) {}

/// -u/--update: skip the copy when the source is not strictly newer than
/// the destination. Missing metadata is not grounds for skipping.
pub(super) fn cp_source_not_newer(source: &CpNode, target: &CpNode) -> bool {
    match (source.stat(), target.stat()) {
        (Ok(source_stat), Ok(target_stat)) => source_stat.modified <= target_stat.modified,
        _ => false,
    }
}

/// Per-invocation --preserve=links bookkeeping: source inode
/// identity → the first destination node it was copied to.
pub(super) type CpLinkMap = std::collections::HashMap<(u64, u64), CpNode>;

/// The identity two names of one file share: (device, inode) on
/// unix, (volume serial, file index) on Windows. None where the
/// platform exposes neither (links preservation then degrades to
/// plain copies).
#[cfg(unix)]
pub(super) fn cp_inode_key(source: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(source)
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
pub(super) fn cp_inode_key(source: &std::path::Path) -> Option<(u64, u64)> {
    // std's MetadataExt::file_index is unstable (windows_by_handle);
    // the executor's handle-based identity helper is the stable
    // route and the same pair `[ a -ef b ]` compares.
    crate::executor::path::file_identity(source).map(|(serial, index)| (u64::from(serial), index))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn cp_inode_key(_source: &std::path::Path) -> Option<(u64, u64)> {
    None
}
