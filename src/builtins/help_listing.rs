//! Bare `help` listing renderer and layout helpers.

use super::*;

pub(super) fn print_help_list<W>(
    stdout: &mut W,
    layout: &HelpListingLayout,
    single_column: bool,
) -> io::Result<()>
where
    W: Write,
{
    // GNU help.def prints the shell version banner as the first line of the
    // bare help listing (builtins10.sub pipes through "sed 1d" to strip it).
    // version.c:90 show_shell_version(): one "-release" (it is part of the
    // version string) followed by the configure-time MACHTYPE in parens.
    writeln!(
        stdout,
        "GNU bash, version {} ({})",
        crate::executor::bash_version_value(),
        crate::executor::machtype_value()
    )?;
    // TODO(builtins/help.def/builtins/gen-helpfiles.c): Generate this from the
    // builtin table. The current list matches the upstream builtins10.sub
    // expected output after its pipeline removes the Bash version line.
    writeln!(
        stdout,
        "These shell commands are defined internally.  Type `help' to see this list."
    )?;
    writeln!(
        stdout,
        "Type `help name' to find out more about the function `name'."
    )?;
    writeln!(
        stdout,
        "Use `info bash' to find out more about the shell in general."
    )?;
    writeln!(
        stdout,
        "Use `man -k' or `info' to find out more about commands not in this list."
    )?;
    writeln!(stdout)?;
    writeln!(
        stdout,
        "A star (*) next to a name means that the command is disabled."
    )?;
    writeln!(stdout)?;
    if single_column {
        // help.def disprow uses the full width and has no column separator.
        // wdisprow uses the same boundary as a multibyte left cell.
        let columns = default_columns(layout.columns_var.as_deref());
        let width = if layout.multibyte {
            columns
        } else {
            columns.min(256) + 1
        };
        for doc in HELP_ENTRIES {
            writeln!(
                stdout,
                "{}",
                listing_cell(doc, width, true, layout.multibyte)
            )?;
        }
        Ok(())
    } else {
        render_builtin_listing(stdout, layout)
    }
}

// general.c:1461 default_columns: the COLUMNS variable when atoi parses
// it to a positive value, else the window size, else 80. (The select
// menu's select_default_columns is the executor's other port of this
// function; this one keeps atoi semantics — a leading digit run wins,
// trailing junk is ignored — because that is what general.c does.)
fn default_columns(columns_var: Option<&str>) -> usize {
    if let Some(value) = columns_var {
        if let Some(columns) = atoi_positive(value) {
            return columns;
        }
    }
    if let Some((_, cols)) = crate::script_driver::process_console_size() {
        if cols > 0 {
            return cols as usize;
        }
    }
    80
}

/// C atoi: skips leading whitespace and an optional sign, then reads a
/// digit run; no digits (or a non-positive result) yields None here.
fn atoi_positive(value: &str) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    let mut negative = false;
    if index < bytes.len() && (bytes[index] == b'-' || bytes[index] == b'+') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let mut parsed: i64 = 0;
    let mut any_digit = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        any_digit = true;
        parsed = parsed
            .saturating_mul(10)
            .saturating_add(i64::from(bytes[index] - b'0'));
        index += 1;
    }
    if any_digit && !negative && parsed > 0 {
        usize::try_from(parsed).ok()
    } else {
        None
    }
}

// GNU bash 5.3 help.def show_builtin_command_help: the short docs of the
// builtin table are shown in two columns at default_columns()/2, capped
// at the 128-byte blurb size and floored back to 40 when that yields 3
// or less; height = (num + 1) / 2 rows pair entry i (left column) with
// entry i + height (right column) — a column-major fill.  The last row
// carries only the left entry when (i << 1) >= num or i + height >= num
// (dispcolumn's early newline).  The left cell is padded out to the
// column width before the right cell is printed.
fn render_builtin_listing<W>(stdout: &mut W, layout: &HelpListingLayout) -> io::Result<()>
where
    W: Write,
{
    let columns = default_columns(layout.columns_var.as_deref());
    let mut width = columns / 2;
    if width > 128 {
        width = 128;
    }
    if width <= 3 {
        width = 40;
    }
    let num = HELP_ENTRIES.len();
    let height = num.div_ceil(2);
    for i in 0..height {
        let first = listing_cell(HELP_ENTRIES[i], width, true, layout.multibyte);
        if (i << 1) >= num || i + height >= num {
            writeln!(stdout, "{first}")?;
            continue;
        }
        // The table is pure ASCII, so a cell's character count is its
        // display width — the quantity both GNU cells pad against
        // (strlen in dispcolumn, dispcols in wdispcolumn).
        let mut line = first;
        while line.chars().count() < width {
            line.push(' ');
        }
        line.push_str(&listing_cell(
            HELP_ENTRIES[i + height],
            width,
            false,
            layout.multibyte,
        ));
        writeln!(stdout, "{line}")?;
    }
    Ok(())
}

// One column cell: a space marker (a disabled builtin would print *; the
// default table never has one) plus the short doc, truncated with a
// trailing > at the column boundary.  The two GNU renderers differ by
// one kept character at the boundary, and the multibyte one is selected
// purely by the locale (MB_CUR_MAX > 1), so both are kept:
// - wdispcolumn (multibyte): dispchars = min(len, width - 2) display
//   characters fit the cell; truncation fires when dispchars + 1 >=
//   width - 2 and keeps dispchars - 1 characters on the left,
//   dispchars - 2 on the right (the right column's dispchars-1 index
//   is the bash-4.3 terminal guard).
// - dispcolumn (single-byte): the doc is copied into a width-1 buffer
//   whose last two (left) / last-but-two (right) slots the '>' and the
//   NUL overwrite, so truncation fires at len >= width - 3 (left) /
//   len >= width - 4 (right) and keeps width - 3 / width - 4
//   characters; a doc of exactly that length still gains the '>'.
fn listing_cell(doc: &str, width: usize, first_column: bool, multibyte: bool) -> String {
    let len = doc.chars().count();
    if multibyte {
        let mut slen = len;
        if slen >= width {
            slen = width.saturating_sub(2);
        }
        let dispchars = slen.min(width.saturating_sub(2));
        if dispchars + 1 >= width.saturating_sub(2) {
            let kept = if first_column {
                dispchars.saturating_sub(1)
            } else {
                dispchars.saturating_sub(2)
            };
            let truncated: String = doc.chars().take(kept).collect();
            return format!(" {truncated}>");
        }
        return format!(" {doc}");
    }
    let (threshold, keep) = if first_column {
        (width.saturating_sub(3), width.saturating_sub(3))
    } else {
        (width.saturating_sub(4), width.saturating_sub(4))
    };
    if len >= threshold {
        let truncated: String = doc.chars().take(keep).collect();
        return format!(" {truncated}>");
    }
    format!(" {doc}")
}

// GNU bash 5.3 builtin-table short docs in shell_builtins[] display order
// (builtins/*.def $SHORT_DOC strings; reserved.def supplies the leading `!`
// entry, new in 5.3: `. [-p path]`, `read [-Eers]`, `trap [-Plp]`,
// `compgen [-V varname]`, and the reworded `cd` usage).
const HELP_ENTRIES: &[&str] = &[
    "! PIPELINE",
    "job_spec [&]",
    "(( expression ))",
    ". [-p path] filename [arguments]",
    ":",
    "[ arg... ]",
    "[[ expression ]]",
    "alias [-p] [name[=value] ... ]",
    "bg [job_spec ...]",
    "bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]",
    "break [n]",
    "builtin [shell-builtin [arg ...]]",
    "caller [expr]",
    "case WORD in [PATTERN [| PATTERN]...) COMMANDS ;;]... esac",
    "cd [-L|[-P [-e]]] [-@] [dir]",
    "command [-pVv] command [arg ...]",
    "compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]",
    "complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]",
    "compopt [-o|+o option] [-DEI] [name ...]",
    "continue [n]",
    "coproc [NAME] command [redirections]",
    "declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]",
    "dirs [-clpv] [+N] [-N]",
    "disown [-h] [-ar] [jobspec ... | pid ...]",
    "echo [-neE] [arg ...]",
    "enable [-a] [-dnps] [-f filename] [name ...]",
    "env [-i] [-u name] [name=value ...] [command [argument ...]]",
    "eval [arg ...]",
    "exec [-cl] [-a name] [command [argument ...]] [redirection ...]",
    "exit [n]",
    "export [-fn] [name[=value] ...] or export -p [-f]",
    "false",
    "fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]",
    "fg [job_spec]",
    "for NAME [in WORDS ... ] ; do COMMANDS; done",
    "for (( exp1; exp2; exp3 )); do COMMANDS; done",
    "function name { COMMANDS ; } or name () { COMMANDS ; }",
    "getopts optstring name [arg ...]",
    "hash [-lr] [-p pathname] [-dt] [name ...]",
    "help [-dms] [pattern ...]",
    "history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]",
    "if COMMANDS; then COMMANDS; [ elif COMMANDS; then COMMANDS; ]... [ else COMMANDS; ] fi",
    "jobs [-lnprs] [jobspec ...] or jobs -x command [args]",
    "kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]",
    "let arg [arg ...]",
    "local [option] name[=value] ...",
    "logout [n]",
    "mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
    "popd [-n] [+N | -N]",
    "printf [-v var] format [arguments]",
    "pushd [-n] [+N | -N | dir]",
    "pwd [-LPW]",
    "read [-Eers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]",
    "readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
    "readonly [-aAf] [name[=value] ...] or readonly -p",
    "return [n]",
    "select NAME [in WORDS ... ;] do COMMANDS; done",
    "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]",
    "shift [n]",
    "shopt [-pqsu] [-o] [optname ...]",
    "source [-p path] filename [arguments]",
    "suspend [-f]",
    "test [expr]",
    "time [-p] pipeline",
    "times",
    "trap [-Plp] [[action] signal_spec ...]",
    "true",
    "type [-afptP] name [name ...]",
    "typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...]",
    "ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]",
    "umask [-p] [-S] [mode]",
    "unalias [-a] name [name ...]",
    "unset [-f] [-v] [-n] [name ...]",
    "until COMMANDS; do COMMANDS-2; done",
    "variables - Names and meanings of some shell variables",
    "wait [-fn] [-p var] [id ...]",
    "while COMMANDS; do COMMANDS-2; done",
    "{ COMMANDS ; }",
];
