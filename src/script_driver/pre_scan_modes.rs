use super::{dot_is_command_position, set_option_words, set_option_words_contain, SetWordRole};

/// rubash#2773: over-admitting routing scan in the
/// `script_may_set_onecmd` shape — the text may toggle `verbose`
/// mid-read (`set -v`/`set +v`, a bundled `-…v…`/`+…v…`,
/// `set -o/+o verbose`), or it may run a `.`/`source`/`eval` unit
/// whose body toggles it where a text scan cannot see. GNU's reader
/// echoes each input line at its read moment under the flag state
/// THEN in effect (flags.c:284 echo_input_at_read = verbose_flag;
/// parse.y:2712), so such texts take the grouped reader, whose
/// per-line read point samples the live state; the whole-file fast
/// path parses every line before any of them executes and cannot
/// reproduce a mid-text toggle. A false positive only costs the
/// incremental driver; the scan never decides semantics itself.
pub fn script_may_toggle_verbose(contents: &str) -> bool {
    contents.lines().any(line_may_toggle_verbose)
}

fn line_may_toggle_verbose(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let boundary = i == 0
            || matches!(
                bytes[i - 1],
                b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b'{'
            );
        if boundary {
            // A `.` in command position sources a file whose body
            // can toggle the flag invisibly to this scan.
            if bytes[i] == b'.' && dot_is_command_position(bytes, i) {
                return true;
            }
            for word in ["set", "eval", "source"] {
                let w = word.as_bytes();
                if bytes.len() - i >= w.len()
                    && &bytes[i..i + w.len()] == w
                    && (i + w.len() == bytes.len()
                        || matches!(bytes[i + w.len()], b' ' | b'\t' | b';' | b'&' | b'|'))
                {
                    // An eval/source body can toggle the flag where
                    // the scan cannot see it; the reader's per-line
                    // sampling after their unit is what GNU
                    // adjudicates.
                    if word != "set" {
                        return true;
                    }
                    if set_args_may_toggle_verbose(&line[i + w.len()..])
                        || set_option_words_contain(&line[i + w.len()..], "verbose")
                    {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

fn set_args_may_toggle_verbose(args: &str) -> bool {
    // A flag bundle carrying `v` in any position counts:
    // GNU's set parser works the bundle letter by letter,
    // and an `o` whose remainder is not an option name does
    // not swallow the rest (verified against GNU bash
    // 5.3.20: `set -ov` prints the option table AND sets
    // verbose, `$-` = hvBc). A false positive (the `-ovi`
    // name form) only costs the incremental driver.
    //
    // rubash#3410: the walk stops at `--` (and at a lone `-`,
    // and at the first non-option word) — a `v` bundle past
    // the stop point is a positional parameter, never a flag.
    set_option_words(args).iter().any(|(word, role)| {
        *role == SetWordRole::Bundle
            && (word.starts_with('-') || word.starts_with('+'))
            && word[1..].contains('v')
    })
}

pub(super) fn line_enables_history(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 3 <= bytes.len() {
        if &bytes[i..i + 3] == b"set"
            && (i == 0
                || matches!(
                    bytes[i - 1],
                    b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b'{'
                ))
            && (i + 3 == bytes.len() || matches!(bytes[i + 3], b' ' | b'\t'))
        {
            if set_args_enable_history(&line[i + 3..]) {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

fn set_args_enable_history(args: &str) -> bool {
    // rubash#3410: the walk stops at `--` (and at a lone `-`,
    // and at the first non-option word) — `-H` / `-o history`
    // past the stop point are positionals. A bundle `o` also
    // takes its option name from the next word (`set -eo history`
    // enables history, `set -o -H` enables histexpand via the
    // `-H` the `-o` refused to consume); the old exact-`-o`
    // check missed both, an under-admission the shared walk
    // fixes. (`set +o history` now routes too — disabling
    // history needs no grouped reader, but the over-admission
    // costs only the incremental driver.)
    set_option_words(args)
        .iter()
        .any(|(word, role)| match role {
            SetWordRole::Operand => *word == "history" || *word == "histexpand",
            SetWordRole::Bundle => word.starts_with('-') && word[1..].contains('H'),
        })
}

/// Does this script turn alias expansion on? `shopt -s expand_aliases` is
/// a runtime command, but its result must be visible to the READER of the
/// following lines (GNU reads and executes one complete command at a
/// time), so scripts mentioning the option take the grouped driver where
/// each group is lexed against the alias table live at that point.
/// `set -o posix` likewise flips expand_aliases at runtime (general.c
/// posix_initialize), so it must take the same driver — otherwise
/// `$(...)` bodies are extracted before the alias table applies
/// (comsub5.sub).
///
/// `alias_live_at_start` covers the same state established BEFORE the
/// reader starts — CLI `-o posix` / `--posix` (shell.c:1853
/// init_noninteractive: `expand_aliases = posixly_correct`, so a
/// non-interactive posix shell expands aliases from the first line) or
/// `-O expand_aliases`. GNU's reader is always incremental
/// (evalstring.c parse_and_execute); the whole-file `run_source` parse is
/// a rubash fast path admissible only while parse-time alias state is
/// inert for the entire file (rubash#414: `-o posix` + `alias for=echo`
/// let the fast path miss GNU's parse-time reserved-word decision).
pub fn script_uses_aliases(contents: &str, alias_live_at_start: bool) -> bool {
    alias_live_at_start
        || contents.contains("expand_aliases")
        || contents.contains("set -o posix")
        || script_runs_foreign_text(contents)
}

/// Textual markers for commands that execute FOREIGN text: `. file`,
/// `source file`, `eval string`. GNU's reader is incremental —
/// builtins/evalstring.c:359 `while (*(bash_input.location.string) ||
/// parser_expanding_alias ())` parses one complete command only after the
/// previous commands EXECUTED — and the alias gate is consulted live on
/// every token (parse.y:5759 `if (expand_aliases && quoted == 0)`;
/// `shopt -s expand_aliases` flips it at runtime through
/// builtins/shopt.def:630 shopt_set_expaliases). So foreign text sourced
/// or eval'd mid-script can open alias expansion for the LATER commands of
/// THIS file (rubash#2480: modernish's adj/std.sh:121 runs `shopt -s
/// expand_aliases` while bin/modernish is being sourced, and the script's
/// own text never mentions the option). A whole-file upfront parse cannot
/// reproduce that: it would hand those later commands to the executor's
/// word-level alias fallback, which flattens alias-introduced reserved
/// words into plain words — `{ { { _Msh_loop ...` became one simple
/// command with command name `{` (the modernish LOOP/DO/DONE failure).
/// Refuse the fast path for every script that can pull in foreign text.
/// Like the existing text scans this over-admits (a false positive only
/// costs the grouped driver's speed, never semantics); a dynamically
/// constructed command name still evades it — the same documented
/// limitation `script_uses_runtime_parse_gates` carries.
fn script_runs_foreign_text(contents: &str) -> bool {
    contents.contains("eval")
        || contents.contains("source")
        // `.` as the source builtin: always followed by whitespace before
        // its operand (`.  file`, `.\tfile`, `.` at end of a CRLF/LF line).
        || contents.contains(". ")
        || contents.contains(".\t")
        || contents.contains(".\n")
        || contents.contains(".\r")
}

/// True when the script may flip a parse-time gate at runtime, so the
/// whole-file `run_source` fast path cannot parse it soundly and it must
/// take the grouped driver (which lexes each command group only after all
/// previous groups executed).
///
/// GNU shell.c runs a script file through an incremental reader: every
/// complete command is parsed only after the previous commands EXECUTED
/// (reader_loop -> parse_and_execute), so a runtime `shopt -s extglob`
/// — via eval, a function body, or a sourced file — opens the parse-time
/// extglob gate for every LATER command (builtins/shopt.def
/// extglob_flag, propagated by reset_parser parse.y:3502; rubash models
/// the gate as PARSE_EXTENDED_GLOB, lexer/mod.rs). A `-c` string is one
/// parse_and_execute call and keeps the whole-string upfront parse, as
/// does eval's own string — only the script-file reader is incremental,
/// so only that path needs the grouped driver. The gate flips at runtime
/// solely through the shopt builtin with name == "extglob"
/// (builtins/shopt.rs set_option); any other shopt use is inert for the
/// parser, and the textual heuristic only over-admits (slower, never
/// wrong) — the same whitelist-admission shape as script_uses_aliases
/// (rubash#414). A dynamically constructed option name
/// (`shopt -s $x`) evades the text scan; GNU would honor it, this stays a
/// documented limitation of the fast path.
/// Verified: `shopt -s extglob` before a `case` with `+(...)` arms parses
/// under both drivers; `eval 'shopt -s extglob'` followed by such a
/// `case` parses only under the grouped driver (rubash#1093).
/// Admission is narrowed to extglob flips: unrelated shopt options
/// (e.g. failglob) must keep the fast path until grouped-driver
/// line-abandonment parity lands (rubash#1186).
pub fn script_uses_runtime_parse_gates(contents: &str) -> bool {
    contents.contains("shopt") && contents.contains("extglob")
}
