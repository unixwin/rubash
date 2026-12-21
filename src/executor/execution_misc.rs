use super::*;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use std::hash::BuildHasher;

/// GNU general.c:1019 printable_filename: if the string contains non-
/// printable characters, return it as a $'...' ANSI-C quoted form; otherwise
/// return it unchanged. Used by execute_disk_command (execute_cmd.c:5909)
/// before printing "command not found" so a CR-only command name shows as
/// `$'\r'` instead of a raw control character.
pub(crate) fn printable_filename(name: &str) -> String {
    if word_needs_ansic_quote(name) {
        ansic_quote_with_markers(name)
    } else if name.contains(crate::executor::markers::LITERAL_CHAR_ESCAPE) {
        // The name arrives in transport form: a typed registry-zone
        // char rides as an E400 literal-char escape pair
        // (push_literal_char). GNU's printable_filename judges the raw
        // word (execute_cmd.c:5909 over general.c:1040), so the pair
        // folds back to the raw char through the same boundary decoder
        // the argv/env crossings use (rubash#2881, rubash#3040) —
        // otherwise the diagnostic names the pair instead of the char.
        super::substitution_metadata::decode_raw_byte_markers_to_byte_chars(name)
    } else {
        name.to_string()
    }
}

/// True when the word contains non-printable characters OR raw-byte markers
/// (U+E000 series). GNU strtrans.c:341 ansic_shouldquote tests printability
/// in the active locale; Rubash additionally must quote when internal
/// raw-byte markers are present so they don't leak as PUA chars.
pub(crate) fn word_needs_ansic_quote(word: &str) -> bool {
    // rubash#1060: only a genuine E000+payload pair is a marker; a literal
    // user U+E000 is printable text and takes the char test below.
    if super::substitution_metadata::has_raw_byte_marker_pair(word) {
        return true;
    }
    // GNU ansic_shouldquote (strtrans.c:341) judges printability in the
    // ACTIVE locale: byte-wise isprint in a single-byte locale (every byte
    // >= 0x80 fails it in the C locale), the wide-char test
    // (ansic_wshouldquote, strtrans.c:341) only under a multibyte locale.
    // A non-ASCII character is therefore quotable per se outside a
    // multibyte locale (rubash#3029: LC_ALL=C printed the raw UTF-8 bytes
    // of `à' where GNU prints $'\303\240').
    let multibyte = crate::locale::is_multi_byte_active();
    word.chars().any(|ch| {
        if ch.is_ascii() {
            !(0x20..=0x7e).contains(&(ch as u8))
        } else if multibyte {
            ch.is_control()
        } else {
            true
        }
    })
}

/// strtrans.c ansic_quote (230-308) over the decoded byte stream: raw-byte
/// markers (U+E000 series) are decoded back to their original bytes before
/// quoting, so diagnostics show `$'\247\100...'` instead of PUA replacement
/// characters. Printable ASCII and printable wide chars stay literal.
pub(crate) fn ansic_quote_with_markers(word: &str) -> String {
    let bytes = super::substitution_metadata::shell_text_to_raw_bytes(word);
    // GNU ansic_quote (strtrans.c:230) keeps a printable wide character
    // verbatim only under a multibyte locale (the ansic_wshouldquote
    // test); in a single-byte locale every byte >= 0x80 is octal-escaped
    // per byte (rubash#3029).
    let multibyte = crate::locale::is_multi_byte_active();
    let mut out = String::with_capacity(4 * bytes.len() + 4);
    out.push_str("$'");
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            0x1b => {
                out.push_str("\\E");
                index += 1;
            }
            0x07 => {
                out.push_str("\\a");
                index += 1;
            }
            0x08 => {
                out.push_str("\\b");
                index += 1;
            }
            0x09 => {
                out.push_str("\\t");
                index += 1;
            }
            0x0a => {
                out.push_str("\\n");
                index += 1;
            }
            0x0b => {
                out.push_str("\\v");
                index += 1;
            }
            0x0c => {
                out.push_str("\\f");
                index += 1;
            }
            0x0d => {
                out.push_str("\\r");
                index += 1;
            }
            b'\\' => {
                out.push_str("\\\\");
                index += 1;
            }
            b'\'' => {
                out.push_str("\\'");
                index += 1;
            }
            0x20..=0x7e => {
                out.push(byte as char);
                index += 1;
            }
            _ if byte >= 0x80 && multibyte => {
                // Try to decode a full UTF-8 character (GNU strtrans.c:266-282
                // emits a printable wide char verbatim under a UTF-8 locale).
                match std::str::from_utf8(&bytes[index..]) {
                    Ok(text) => {
                        if let Some(ch) = text.chars().next() {
                            if !ch.is_control() {
                                out.push(ch);
                                index += ch.len_utf8();
                            } else {
                                push_octal_escape(&mut out, byte);
                                index += 1;
                            }
                        } else {
                            push_octal_escape(&mut out, byte);
                            index += 1;
                        }
                    }
                    Err(error) => {
                        let valid = error.valid_up_to();
                        if valid > 0 {
                            if let Ok(text) = std::str::from_utf8(&bytes[index..index + valid]) {
                                for ch in text.chars() {
                                    if !ch.is_control() {
                                        out.push(ch);
                                    } else {
                                        for b in ch.encode_utf8(&mut [0u8; 4]).as_bytes() {
                                            push_octal_escape(&mut out, *b);
                                        }
                                    }
                                }
                                index += valid;
                            } else {
                                push_octal_escape(&mut out, byte);
                                index += 1;
                            }
                        } else {
                            push_octal_escape(&mut out, byte);
                            index += 1;
                        }
                    }
                }
            }
            _ => {
                push_octal_escape(&mut out, byte);
                index += 1;
            }
        }
    }
    out.push('\'');
    out
}

fn push_octal_escape(out: &mut String, byte: u8) {
    out.push('\\');
    out.push((b'0' + ((byte >> 6) & 0o7)) as char);
    out.push((b'0' + ((byte >> 3) & 0o7)) as char);
    out.push((b'0' + (byte & 0o7)) as char);
}

pub(in crate::executor) fn is_arithmetic_command_words(words: &[String]) -> bool {
    matches!(words, [open, _, close] if open == "((" && close == "))")
}

pub(in crate::executor) fn echo_args_without_background_marker(args: &[String]) -> Vec<String> {
    // TODO(parse.y/jobs.c): `&` is a command terminator that launches the
    // preceding command asynchronously. The parser now consumes a source-level
    // `&` (token_actions sets CommandNode::background), so args ending in `&`
    // are field-split expansion data (e.g. echo ${s//?/\\& }) and must be
    // printed. Keep the hook for legacy word shapes that still carry `&`.
    args.to_vec()
}

pub(in crate::executor) fn is_null_device(path: &str) -> bool {
    crate::executor::path::is_shell_null_device(path)
}

/// niubash#519: whether a Windows-translated redirect path is a bare DOS
/// device name (CON, CONIN$, CONOUT$, NUL, PRN, AUX, COMx, LPTx). Always
/// false off Windows.
pub(in crate::executor) fn is_dos_device_path(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        crate::fd::is_dos_device_path(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// niubash#519: whether the Windows-translated path is exactly the
/// console multiplex device CON — the one DOS device with no single
/// read+write handle (GENERIC_READ|GENERIC_WRITE fails CreateFileW;
/// CONIN$/CONOUT$ each open read-write fine). rubash#4151: the
/// funnel mints the device in `\\.\` device-namespace form, so the
/// name is compared after stripping that optional prefix, through
/// the same lens crate::fd::is_dos_device_path uses.
pub(in crate::executor) fn is_con_device_path(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        crate::fd::is_dos_device_path(path) && {
            let name = path.to_string_lossy();
            let name = name.strip_prefix(r"\\.\").unwrap_or(&name);
            name.eq_ignore_ascii_case("CON")
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// niubash#519: append-mode open of an output redirect target
/// (`N>>target`, `&>>target`, and the deferred-write reopens of
/// OutputTarget::Path). GNU redir.c:725 redir_open uses a single
/// open(O_WRONLY|O_CREAT|O_APPEND), which succeeds on /dev/tty because
/// O_APPEND is a no-op on a character device; the Windows adaptation maps
/// /dev/tty to CON, where FILE_APPEND_DATA fails CreateFileW with
/// ERROR_INVALID_PARAMETER. Devices open in plain write mode — an append
/// flag on a stream is meaningless — while regular paths keep O_APPEND.
pub(in crate::executor) fn open_redirect_append(
    path: &std::path::Path,
) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(path) {
            // rubash#1903: an append open of a fifo marker is the write
            // side of the rendezvous (O_APPEND is meaningless on a pipe,
            // exactly the device rule below). This is also the flush-side
            // single pairing open the #1868 walk relies on: the ordered
            // walk probe-validates the target, and this open is the one
            // real open GNU performs. The interrupt predicate is the
            // reduced SIGINT peek — this helper holds no Executor.
            return crate::winuxcmd_fifo::open_winuxcmd_fifo_write(
                path,
                &crate::winuxcmd_fifo::fifo_sigint_pending,
            );
        }
        // rubash#4793: delegate to fd::open_file_append (GENERIC_WRITE +
        // EOF seek, with DOS-device fallback) instead of std::fs::OpenOptions::append
        // (FILE_APPEND_DATA without FILE_WRITE_DATA), so MSYS2/Git Bash children
        // can write to inherited `>>` handles without EBADF.
        crate::fd::open_file_append(path).map(crate::fd::handle_to_file)
    }
    #[cfg(not(windows))]
    {
        if is_dos_device_path(path) {
            return std::fs::OpenOptions::new().write(true).open(path);
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    }
}

/// Existing-file twin of [`open_redirect_append`] (`O_WRONLY|O_APPEND`
/// without `O_CREAT`). On Windows delegates to [`crate::fd::open_file_append_existing`]
/// so MSYS2/Git Bash children see `FILE_WRITE_DATA` (rubash#4793).
pub(in crate::executor) fn open_redirect_append_existing(
    path: &std::path::Path,
) -> std::io::Result<std::fs::File> {
    crate::fd::open_file_append_existing(path).map(crate::fd::handle_to_file)
}

pub(in crate::executor) fn is_closed_redirect_target(path: &str) -> bool {
    path == "&-"
}

/// GNU command.h:57 `WRITE_REDIRECT(ri)` over rubash's RedirectKind: the
/// redirection directions a restricted shell refuses (vendored redir.c:919
/// `if (restricted && (WRITE_REDIRECT (ri))) return RESTRICTED_REDIRECT;`).
/// The set is `>` (r_output_direction), `>>` (r_appending_to), `<>`
/// (r_input_output), `&>`/`>&word` (r_err_and_out), `&>>`
/// (r_append_err_and_out), `>|` (r_output_force) — for ANY target
/// filename, including slash-free ones and `/dev/null`. Read-only input
/// (`<` `2<`, heredocs, here-strings, `<&N`) and fd dups/closes (`>&N`,
/// `>&-`) are outside the set and stay allowed (niubash#413 matrix rows
/// 11/12: rubash used to gate on a slash in the TARGET instead of on the
/// direction, which let `echo hi > out.txt` through and refused
/// `cat < /etc/hostname` with the output diagnostic).
pub(in crate::executor) fn is_restricted_write_redirect(
    kind: &crate::parser::RedirectKind,
) -> bool {
    matches!(
        kind,
        crate::parser::RedirectKind::Output
            | crate::parser::RedirectKind::Append
            | crate::parser::RedirectKind::ReadWrite
            | crate::parser::RedirectKind::ClobberOutput
            | crate::parser::RedirectKind::CombinedOutput
            | crate::parser::RedirectKind::CombinedAppend
    )
}

/// True when a DUP-kind redirect is, on its RAW word, decidable as the
/// r_err_and_out translation (`>&word` with redirector 1 and a non-digit,
/// non-variable word — redir.c:832-838). Undecidable shapes (`>&$v`,
/// `>&2`) return false: the apply-time gate resolves them post-expansion.
pub(in crate::executor) fn is_raw_err_and_out_redirect(redirect: &crate::parser::Redirect) -> bool {
    if redirect.kind != crate::parser::RedirectKind::DuplicateOutput {
        return false;
    }
    if redirect.fd.is_some_and(|fd| fd != 1) {
        return false;
    }
    let Some(word) = redirect.target.strip_prefix('&') else {
        return false;
    };
    !word.is_empty() && !word.starts_with('$') && redirect_target_fd(&redirect.target).is_none()
}

pub(in crate::executor) fn redirect_target_fd(target: &str) -> Option<u32> {
    redirect_target_fd_and_move(target).and_then(|(fd, move_fd)| (!move_fd).then_some(fd))
}

/// True when the expanded target is a DUP spelling (`&N` / `&N-`):
/// the only shape GNU services with a dup2 (redir.c
/// r_duplicating_input / r_duplicating_output). An fd-alias PATH
/// spelling (/dev/fd/N, /dev/stdin, /proc/self/fd/N) resolves to the
/// same fd number through redirect_target_fd_and_move, but GNU
/// services it with an OPEN over the alias layer (redir_open) — the
/// two shapes must not share a service face (rubash#1963: an alias
/// under a file-open kind failed with the dup face's
/// `N: Bad file descriptor` instead of the open's ENOENT).
pub(in crate::executor) fn redirect_target_is_dup_spelling(target: &str) -> bool {
    target
        .trim_start_matches([
            crate::executor::markers::QUOTED_WORD_PREFIX,
            STORAGE_WORD_PREFIX,
        ])
        .starts_with('&')
}

/// The dup source fd of a target, but only when the target is a dup
/// spelling; alias path spellings return None so file-open faces
/// fall through to their classified opens (rubash#1963).
pub(in crate::executor) fn dup_spelling_source_fd(target: &str) -> Option<u32> {
    if !redirect_target_is_dup_spelling(target) {
        return None;
    }
    redirect_target_fd_and_move(target).map(|(fd, _)| fd)
}

pub(in crate::executor) fn redirect_target_fd_and_move(target: &str) -> Option<(u32, bool)> {
    let target = target.trim_start_matches([
        crate::executor::markers::QUOTED_WORD_PREFIX,
        STORAGE_WORD_PREFIX,
    ]);
    let Some(fd) = target.strip_prefix('&') else {
        return dev_stdio_redirect_fd(target).map(|fd| (fd, false));
    };
    let fd = fd.trim_matches(|ch| ch == '"' || ch == STORAGE_WORD_PREFIX);
    let (fd, move_fd) = fd
        .strip_suffix('-')
        .map(|fd| (fd, true))
        .unwrap_or((fd, false));
    (!fd.is_empty() && fd.chars().all(|ch| ch.is_ascii_digit()))
        .then(|| fd.parse::<u32>().ok().map(|fd| (fd, move_fd)))
        .flatten()
}

/// GNU redir.c:1401 stdin_redirection + :1435 stdin_redirects — whether a
/// redirection alters the standard input for the async-stdin decision
/// (execute_cmd.c:828). Plain input forms (`<`, `<<`, `<<<`, `<>`) count at
/// ANY redirector fd — `3<file` sets the flag too; `N<&M` dups and `N<&-`
/// closes count only when N is 0; `N<&M-` moves and output forms never do.
/// REDIR_VARASSIGN (`{var}<f`) entries are skipped like the C code does.
pub(in crate::executor) fn redirect_updates_stdin_redir(
    redirect: &crate::parser::Redirect,
) -> bool {
    if redirect.fd_var.is_some() {
        return false;
    }
    use crate::parser::RedirectKind;
    match redirect.kind {
        RedirectKind::Input
        | RedirectKind::ReadWrite
        | RedirectKind::HereDoc
        | RedirectKind::HereString => true,
        RedirectKind::DuplicateInput => {
            if redirect_target_fd_and_move(&redirect.target).is_some_and(|(_, move_fd)| move_fd) {
                false
            } else {
                redirect.fd.unwrap_or(0) == 0
            }
        }
        RedirectKind::CloseInput => redirect.fd.unwrap_or(0) == 0,
        _ => false,
    }
}

/// GNU execute_cmd.c:474 shell_control_structure — the command types whose
/// redirects update the global stdin_redir (execute_cmd.c:828). `( )`
/// subshells and coprocs are deliberately absent: a subshell recomputes
/// stdin_redir from its own redirects inside execute_in_subshell
/// (execute_cmd.c:1733) instead of feeding the parent's flag.
pub(in crate::executor) fn command_is_shell_control_structure(cmd: &CommandNode) -> bool {
    cmd.for_command.is_some()
        || cmd.arithmetic_command.is_some()
        || cmd.if_command.is_some()
        || cmd.loop_command.is_some()
        || cmd.select_command.is_some()
        || cmd.case_command.is_some()
        || cmd.conditional_command.is_some()
        || cmd.brace_group.is_some()
        || cmd.function_command.is_some()
}

/// The fd-alias judgment now lives in the special-path registry
/// (vfs audit §4.5 slice S1); this re-export keeps the executor's
/// existing call sites pointed at the one definition. See
/// [`crate::special_paths::fd_alias_target`] for the GNU rationale.
pub(in crate::executor) use crate::special_paths::fd_alias_target as dev_stdio_redirect_fd;

/// GNU redir.c:298 redirection_expand → subst.c expand_words_no_vars: a
/// redirect word whose expansion is EMPTY still counts as one field when
/// the raw word contains a quoted span (`""`, `''`, `"$unset"`): the quoted
/// null anchors the field, so the open proceeds with the empty filename
/// and fails ENOENT (`: No such file or directory`). Only a word made
/// entirely of UNQUOTED expansions that produced nothing expands to zero
/// fields — redirection_expand returns NULL there and the caller reports
/// AMBIGUOUS_REDIRECT. A backslash escape always leaves a literal
/// character (never an empty expansion), so only quoting characters decide
/// the anchored-empty class.
pub(in crate::executor) fn raw_word_has_quoted_span(raw: &str) -> bool {
    raw.chars().any(|ch| ch == '\'' || ch == '"' || ch == '\\')
}

pub(in crate::executor) fn redirect_target_is_ambiguous(
    raw: &str,
    expanded: &str,
    extglob: bool,
) -> bool {
    if !expanded.chars().any(char::is_whitespace) {
        return false;
    }
    let mut single_quoted = false;
    let mut double_quoted = false;
    let mut escaped = false;
    let mut has_unquoted_expansion = false;

    let raw_chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    while index < raw_chars.len() {
        let ch = raw_chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single_quoted {
            escaped = true;
            index += 1;
            continue;
        }
        // `$'...'` / `$"..."` are QUOTED constructs (parse.y:5546-5558
        // hands `$'` to parse_matched_pair; locale `$"` likewise): their
        // `$` is not a field-splitting expansion introducer, and every
        // byte inside is quoted data -- skip the span instead of flagging
        // the `$` (rubash#379: `> $'out tab1.txt'` opens one literal
        // file, it is not an ambiguous redirect).
        if ch == '$' && !single_quoted && matches!(raw_chars.get(index + 1), Some('\'') | Some('"'))
        {
            let quote = raw_chars[index + 1];
            index += 2;
            while index < raw_chars.len() {
                if quote == '\'' && raw_chars[index] == '\\' {
                    index += 2;
                    continue;
                }
                if raw_chars[index] == quote {
                    break;
                }
                if quote == '"'
                    && raw_chars[index] == '\\'
                    && matches!(raw_chars.get(index + 1), Some('"' | '\\' | '$' | '`'))
                {
                    index += 1;
                }
                index += 1;
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double_quoted => single_quoted = !single_quoted,
            '"' if !single_quoted => double_quoted = !double_quoted,
            _ => {}
        }
        if single_quoted || double_quoted {
            index += 1;
            continue;
        }
        // GNU redir.c:298 redirection_expand resolves the operand with
        // expand_words_no_vars, whose full pipeline -- parameter/command/
        // process substitution, brace expansion, field splitting, pathname
        // expansion -- is the only way one operand word becomes several
        // fields. Every one of those expansions is introduced by an
        // UNQUOTED introducer character; quoted or escaped text can never
        // add a field (`> "a b"` opens one file whose name contains the
        // space). The introducer class is `$` and the backtick
        // (substitution), `{` (braces.c brace expansion), and the glob
        // metacharacters `*`, `?`, `[` (pathexp.c unquoted_glob_pattern_p).
        if matches!(ch, '$' | '`' | '{' | '*' | '?' | '[') {
            has_unquoted_expansion = true;
        }
        // pathexp.c unquoted_glob_pattern_p (the `+`/`@`/`!` case): with
        // extended_glob on, one of those characters followed by `(` is
        // also a glob introducer — an extglob group can expand to several
        // fields exactly like a plain glob can, so `> @(a|b)` with two
        // matches is AMBIGUOUS_REDIRECT, not one space-joined filename
        // (rubash#1673). `?(` and `*(` are already covered by the plain
        // metacharacters above.
        if extglob && matches!(ch, '+' | '@' | '!') && raw_chars.get(index + 1) == Some(&'(') {
            has_unquoted_expansion = true;
        }
        index += 1;
    }

    has_unquoted_expansion
}

pub(in crate::executor) fn stdio_output_target(fd: u32) -> Option<&'static str> {
    match fd {
        1 => Some(FD_STDOUT_TARGET),
        2 => Some(FD_STDERR_TARGET),
        _ => None,
    }
}

pub(in crate::executor) fn command_has_unterminated_heredoc(cmd: &CommandNode) -> bool {
    // GNU redir.c REDIR_VARASSIGN: a `{var}<<` body never takes the
    // fd-0 mirror (`cmd.heredoc`, rubash#3894), but its gather still
    // warns at EOF exactly like a plain `<<` — so the marker lives in
    // the twins too, and both carriers must be consulted.
    if cmd
        .heredoc
        .as_deref()
        .is_some_and(|body| strip_quoted_heredoc_marker(body).starts_with(DATA_DOLLAR))
    {
        return true;
    }
    cmd.heredoc_redirects.iter().any(|redirect| {
        redirect
            .body
            .as_deref()
            .is_some_and(|body| strip_quoted_heredoc_marker(body).starts_with(DATA_DOLLAR))
    })
}

/// True when the here-document delimiter was found but not on a line by
/// itself (e.g. `EOF)` inside a command substitution).  GNU make_cmd.c:606-627
/// sets `full_line = 0` via the PST_EOFTOKEN path and issues the same warning
/// as a truly unterminated heredoc.  The `\x1e` marker is inserted by the
/// lexer for this case.
pub(in crate::executor) fn command_has_warned_heredoc(cmd: &CommandNode) -> bool {
    // Same twin fallback as command_has_unterminated_heredoc (rubash#3894):
    // a `{var}<<` body never takes the fd-0 mirror, but its warned
    // marker still lives in the twin.
    if cmd.heredoc.as_deref().is_some_and(|body| {
        strip_quoted_heredoc_marker(body)
            .starts_with(crate::executor::markers::HEREDOC_WARNED_BODY_PREFIX)
    }) {
        return true;
    }
    cmd.heredoc_redirects.iter().any(|redirect| {
        redirect.body.as_deref().is_some_and(|body| {
            strip_quoted_heredoc_marker(body)
                .starts_with(crate::executor::markers::HEREDOC_WARNED_BODY_PREFIX)
        })
    })
}

pub(in crate::executor) fn strip_unterminated_heredoc_marker(body: &str) -> &str {
    let stripped = body
        .strip_prefix(DATA_DOLLAR)
        .or_else(|| body.strip_prefix(crate::executor::markers::HEREDOC_WARNED_BODY_PREFIX));
    match stripped {
        Some(s) => s,
        None => body,
    }
}

pub(in crate::executor) fn strip_quoted_heredoc_marker(body: &str) -> &str {
    body.strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
        .unwrap_or(body)
}

/// Marks a here-document body or here-string word already expanded by the
/// command dispatch (execute_command). GNU expands them inside
/// do_redirections — after word expansion, before the command runs — so
/// the executor expands them at the same point and stores the result with the
/// StdinBody::Preexpanded typed carrier; the stdin paths return it verbatim
/// instead of re-running embedded substitutions a second time. A raw 0x05 CAN
/// appear at the start of a user heredoc body or here-string word (script
/// files are arbitrary byte streams), so the parser encodes such bytes as
/// raw-byte marker pairs at collection time (parser/redirections.rs
/// encode_stdin_body_enq) and the expand/emit boundary decodes them back
/// (decode_stdin_body_enq).
pub(in crate::executor) const PREEXPANDED_STDIN_BODY: char =
    crate::executor::markers::PREEXPANDED_STDIN_BODY;

/// Returns the pre-expanded text when `body` carries
/// PREEXPANDED_STDIN_BODY (legacy sentinel check for parser/compat paths).
/// New code should use StdinBody::Preexpanded typed carrier instead.
pub(in crate::executor) fn preexpanded_stdin_body(body: &str) -> Option<&str> {
    body.strip_prefix(PREEXPANDED_STDIN_BODY)
}

/// Inverse of parser encode_stdin_body_enq: once stdin text leaves the
/// heredoc/here-string transport fields, a raw-byte marker pair for 0x05
/// decodes back to the literal ENQ char — the canonical in-value
/// representation, since 0x05 is not a carrier byte. Other marker pairs
/// (carriers, >=0x80 bytes) must stay encoded, so only the 0x05 pair is
/// touched.
pub(in crate::executor) fn decode_stdin_body_enq(text: &str) -> String {
    let (Some(esc), Some(marker)) = (
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE),
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_FIRST + 0x05),
    ) else {
        return text.to_string();
    };
    if !text.contains(esc) {
        return text.to_string();
    }
    let pair = [esc, marker].iter().collect::<String>();
    text.replace(&pair, crate::executor::markers::PREEXPANDED_STDIN_BODY_STR)
}

pub(in crate::executor) fn unterminated_heredoc_body_line_count(body: &str) -> usize {
    let body = strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(body));
    body.lines().count()
}

pub(in crate::executor) fn copy_command_substitution_heredoc(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    source: &mut String,
) {
    source.push('<');
    source.push('<');
    chars.next();

    // parse.y:3692-3704 read_token: a third `<` makes the operator a
    // here-string (LESS_LESS_LESS, grammar parse.y:664), not a heredoc —
    // consume it and return so the caller's word loop continues with the
    // here-string operand (`<<< y)` keeps `)` as the substitution closer,
    // rubash#304). Without this the third `<` was taken as the first
    // delimiter byte and ` y` split into a bogus `<<` header.
    if chars.peek().copied() == Some('<') {
        chars.next();
        source.push('<');
        return;
    }

    let strip_tabs = if chars.peek().copied() == Some('-') {
        source.push('-');
        chars.next();
        true
    } else {
        false
    };

    while let Some(&ch) = chars.peek() {
        if !matches!(ch, ' ' | '\t') {
            break;
        }
        chars.next();
        source.push(ch);
    }

    let mut raw_delimiter = String::new();
    // GNU read_token_word: quoting inside the delimiter word makes
    // metacharacters literal — `<< ')'` names `)` as the delimiter, so a
    // quoted `)` (or `;`, `|`, `&`) is delimiter text, not the
    // substitution closer (comsub-posix.tests).
    let mut delimiter_single = false;
    let mut delimiter_double = false;
    while let Some(next) = chars.peek().copied() {
        match next {
            '\'' if !delimiter_double => delimiter_single = !delimiter_single,
            '"' if !delimiter_single => delimiter_double = !delimiter_double,
            _ if !delimiter_single
                && !delimiter_double
                && (next.is_whitespace() || matches!(next, ';' | '|' | '&' | ')')) =>
            {
                break;
            }
            // A backslash quotes the next delimiter byte (`<<\)` uses a
            // literal `)` delimiter); consume the escape pair as one unit.
            '\\' if !delimiter_single && !delimiter_double => {
                chars.next();
                raw_delimiter.push('\\');
                source.push('\\');
                if let Some(escaped) = chars.next() {
                    raw_delimiter.push(escaped);
                    source.push(escaped);
                }
                continue;
            }
            _ => {}
        }
        chars.next();
        raw_delimiter.push(next);
        source.push(next);
    }
    let mut delimiter = crate::lexer::dequote_heredoc_delimiter(&raw_delimiter);
    if strip_tabs {
        delimiter = delimiter.trim_start_matches('\t').to_string();
    }
    if delimiter.is_empty() {
        return;
    }

    for ch in chars.by_ref() {
        source.push(ch);
        if ch == '\n' {
            break;
        }
    }

    loop {
        let mut line = String::new();
        while let Some(ch) = chars.peek().copied() {
            let comparable = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line.as_str()
            };
            // GNU make_cmd.c:605-611 (PST_EOFTOKEN): any body line that
            // starts with the delimiter and reaches `)` later ends the
            // document; the `)` is left for the caller so the command
            // substitution sees its closer (`EOFx)` counts too -- the `x`
            // stays in the collected source).
            if comparable.starts_with(delimiter.as_str()) && ch == ')' {
                source.push(crate::executor::markers::IFS_GLUE);
                return;
            }
            if ch == '\n' {
                break;
            }
            chars.next();
            line.push(ch);
            source.push(ch);
        }

        let comparable = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        if comparable == delimiter {
            if chars.peek().copied() == Some('\n') {
                source.push('\n');
                chars.next();
            }
            return;
        }

        match chars.next() {
            Some('\n') => source.push('\n'),
            Some(ch) => source.push(ch),
            None => return,
        }
    }
}

pub(in crate::executor) fn contains_windows_forbidden_posix_filename_char(path: &str) -> bool {
    path.chars()
        .any(|ch| matches!(ch, '*' | '?' | '<' | '>' | '|'))
}

pub(in crate::executor) fn word_has_unquoted_command_substitution(word: &str) -> bool {
    // Fast reject (rubash#437): command substitution requires a `$` or a
    // backtick; without either the answer is false. Byte test (multi-byte
    // UTF-8 bytes are >= 0x80, never $ or `) so this is exact.
    if !word.bytes().any(|b| matches!(b, b'$' | b'`')) {
        return false;
    }
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let chars = word.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if !single && !double && ch == '`' {
            return true;
        }
        if !single && !double && ch == '$' && chars.get(index + 1) == Some(&'(') {
            return true;
        }
        if !single && !double && ch == '$' && chars.get(index + 1) == Some(&'{') {
            // Bash 5.3 (parser.h FUNSUB_CHAR): a whitespace-led `${ command; }`
            // is a nofork command substitution. Its unquoted output word-splits
            // and vanishes when empty, exactly like $() output
            // (comsub2.tests: `echo ${ printf '%s\n' aa bb; }` -> one line).
            // The `${| command; }` funsub form keeps field integrity and must
            // not trigger splitting here.
            if chars
                .get(index + 2)
                .is_some_and(|next| next.is_whitespace())
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

pub(in crate::executor) fn for_word_has_unquoted_expansion(word: &str, raw: Option<&str>) -> bool {
    if word.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
        || word.starts_with(STORAGE_WORD_PREFIX)
    {
        return false;
    }
    let source = raw.unwrap_or(word);
    word_has_unquoted_parameter_expansion(source) || word_has_unquoted_command_substitution(source)
}

fn word_has_unquoted_parameter_expansion(word: &str) -> bool {
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let chars = word.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if !single && !double && ch == '$' {
            match chars.get(index + 1).copied() {
                Some('{') => return true,
                Some(next) if is_shell_name_start(next) => return true,
                Some(next)
                    if next.is_ascii_digit()
                        || matches!(next, '@' | '*' | '#' | '?' | '$' | '!' | '-') =>
                {
                    return true;
                }
                _ => {}
            }
        }
        index += 1;
    }
    false
}

pub(in crate::executor) fn bash_aliases_assignment_name(word: &str) -> Option<String> {
    // TODO(variables.c/alias.c): BASH_ALIASES is a dynamic associative array
    // backed by the alias table. This narrow path reports invalid alias names
    // for upstream alias.tests.
    let rest = word.strip_prefix("BASH_ALIASES[")?;
    let (name, _) = rest.split_once("]=")?;
    Some(name.trim_matches('\'').to_string())
}

pub(in crate::executor) fn valid_alias_assignment_name(name: &str) -> bool {
    !name.is_empty()
        && !name.chars().any(|ch| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '/' | '$' | '`' | '"' | '\'' | '\\' | '(' | ')' | '<' | '>' | '&' | '|'
                )
        })
}

pub(in crate::executor) fn shell_display_path(path: &str) -> String {
    if cfg!(windows) {
        let path = path.strip_prefix("//?/").unwrap_or(path);
        let path = crate::executor::path::shell_path_display_from_windows(path);
        // GNU process_substitute (subst.c) emits forward-slash paths
        // (/dev/fd/N, or sh_mktmpname /-separated names) so the substituted
        // word survives eval/source re-parsing: a literal backslash would be
        // consumed as a shell escape. Normalize Windows backslashes to slashes
        // before the drive-letter check so bytes[2]=='/' fires too.
        let path = path.replace('\\', "/");
        return windows_native_to_slash_drive_display(&path);
    }
    path.to_string()
}

/// GNU findcmd.c:365/416 (search_for_command): a plain name resolved
/// through PATH for execution enters the hash table with
/// times_found=1; a repeat run bumps times_found (hashlib.c:254).
/// The Fastpath-class faces (sleep / dirname / basename) answer
/// in-process for exactly the name find_user_command resolves, so an
/// ANSWERED fast path records the same resolution — otherwise
/// `type <name>` reports the PATH body while `hash` has never heard
/// of it (rubash#2736). Same guards as the emulated layer's record
/// block (external_file_builtins::record_emulated_command_resolution)
/// and tput's Separate route: slash-free name, hashall on, temp-PATH
/// suppression. Called only from faces that actually answered: a
/// stand-down or a declined shape falls through to execute_external,
/// which records through the standard path.
pub(in crate::executor) fn record_fastpath_command_resolution(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
) {
    if name.contains('/')
        || name.contains('\\')
        || !crate::builtins::set::shell_option_enabled(env_vars, "hashall")
        || env_vars.get("__RUBASH_TEMP_PATH").map(String::as_str) == Some("1")
    {
        return;
    }
    if let Some(program) = crate::executor::path::find_user_command(name, env_vars) {
        let display = shell_display_path(&program.to_string_lossy().replace('\\', "/"));
        crate::builtins::hash::record_command_resolution(env_vars, name, &display);
    }
}

fn windows_native_to_slash_drive_display(path: &str) -> String {
    if path.len() >= 3 && path.as_bytes()[1] == b':' && path.as_bytes()[2] == b'/' {
        let drive = (path.as_bytes()[0] as char).to_ascii_lowercase();
        return format!("/{drive}/{}", &path[3..]);
    }
    path.to_string()
}

pub(in crate::executor) fn current_epoch_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// GNU variables.c get_monoseconds (bash 5.3, BASH_MONOSECONDS):
/// CLOCK_MONOTONIC seconds, falling back to gettimeofday (i.e.
/// EPOCHSECONDS) where no monotonic clock is available.
pub(in crate::executor) fn current_monotonic_seconds() -> i64 {
    #[cfg(unix)]
    {
        let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0 {
            return ts.tv_sec as i64;
        }
    }
    current_epoch_seconds()
}

pub(in crate::executor) fn current_epoch_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_micros() as i64)
        .unwrap_or(0)
}

pub(in crate::executor) fn eval_source_for_reparse(source: &str) -> String {
    // rubash#1634: the two ASCII markers are NOT stripped here. The
    // only caller feeds this function the joined EXPANDED eval
    // arguments — pure runtime text, where a literal `__RUBASH_CA1__`
    // or `__RUBASH_HD1__` in user data is data, not protocol (GNU eval
    // re-parses the string as written). The transport producers for
    // eval operands are kept in source form by the dedicated gates in
    // command_prepare, so no marker-serialized form reaches this text;
    // the blanket replaces only ate user data. The C0/PUA carrier
    // restores below stay: those codepoints are not typeable text.
    let source = source
        .replace(crate::executor::markers::IFS_GLUE, "")
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::DATA_SQUOTE, "'")
        // GNU expand_word_internal's single-quote arm (subst.c:11882) takes the
        // region body from string_extract_single_quoted (subst.c:1088), which
        // only substrings the raw text, and then calls remove_quoted_escapes
        // (subst.c:11902 -> 4901 -> dequote_escapes:4692), which strips just
        // CTLESC-CTLESC and CTLESC-CTLNUL pairs. A `"` written inside single
        // quotes therefore reaches eval as a bare quote character, and eval
        // re-reads its argument as parser input (builtins/eval.def:49 ->
        // evalstring -> parse_and_execute) where that bare quote delimits
        // again. Rubash carries the same character as the data-double-quote
        // marker in the word value, so it has to be rendered back to source
        // here; otherwise eval re-parses the marker as literal data.
        // niubash #124: `eval 'd='\''x'\''; mkdir -p "$d"'` handed the quotes
        // to the child (`mkdir: cannot create directory '"/x"'`).
        .replace(crate::executor::markers::DATA_DQUOTE, "\"");
    // The ANSI-C markers are registry-zone sentinels — a typed
    // `$'\uE010'`/`$'\uE011'` arrives as the escaped member of an E400
    // pair and is user data, so only BARE carriers restore; the pair
    // rides through verbatim (keep-pair: the re-parse source is still
    // transport text, rubash#840).
    let source = crate::executor::markers::restore_bare_sentinels(
        &source,
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
        ],
    );
    protect_unmatched_double_quoted_backticks(&source)
}

fn protect_unmatched_double_quoted_backticks(source: &str) -> String {
    // GNU parse.y:5416-5432 (read_token_word, the backtick arm of the
    // double-quote scanner) + subst.c:925-932
    // (string_extract_double_quoted backquote mode): an UNESCAPED backtick
    // inside double quotes opens a backquote command substitution whose
    // body keeps its own quoting; the unit ends at the matching unescaped
    // backtick. `eval 'x="`echo "("`"'` must reach the re-parse with the
    // substitution intact (rubash#258 BUG_CSUBBTQUOT / modernish
    // bin/modernish:1580). Only a backtick with no closing partner is
    // treated as literal data (the original protector's unmatched case)
    // and travels as the DATA_BACKTICK carrier.
    let chars: Vec<char> = source.chars().collect();
    let mut output = String::with_capacity(source.len());
    let mut index = 0usize;
    let mut in_single = false;
    // GNU parse.y:3990-3994 / 5557-5559: backslash escapes the next char inside
    // ANSI-C `$'...'` single quotes (P_ALLOWESC), never inside ordinary `'...'`
    // single quotes where every character up to the closing `'` is literal
    // (rubash#4724).
    let mut in_ansi_c_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        index += 1;
        if escaped {
            output.push(ch);
            escaped = false;
            continue;
        }
        if in_single {
            if in_ansi_c_single && ch == '\\' {
                output.push(ch);
                escaped = true;
                continue;
            }
            if ch == '\'' {
                in_single = false;
                in_ansi_c_single = false;
            }
            output.push(ch);
            continue;
        }
        if ch == '\\' {
            output.push(ch);
            escaped = true;
            continue;
        }
        if !in_double && ch == '$' && chars.get(index) == Some(&'\'') {
            output.push('$');
            output.push('\'');
            index += 1;
            in_single = true;
            in_ansi_c_single = true;
            continue;
        }
        match ch {
            '\'' if !in_double => {
                in_single = true;
                output.push(ch);
            }
            '"' => {
                in_double = !in_double;
                output.push(ch);
            }
            '`' if in_double => {
                // Scan for the closing unescaped backtick of the backquote
                // unit; the body is copied verbatim (nested quotes belong
                // to the inner command).
                let mut scan = index;
                let mut unit_escaped = false;
                let mut close = None;
                while scan < chars.len() {
                    let unit_ch = chars[scan];
                    if unit_escaped {
                        unit_escaped = false;
                        scan += 1;
                        continue;
                    }
                    if unit_ch == '\\' {
                        unit_escaped = true;
                        scan += 1;
                        continue;
                    }
                    if unit_ch == '`' {
                        close = Some(scan);
                        break;
                    }
                    scan += 1;
                }
                match close {
                    Some(close) => {
                        output.extend(&chars[index - 1..=close]);
                        index = close + 1;
                    }
                    None => output.push(crate::executor::markers::DATA_BACKTICK),
                }
            }
            _ => output.push(ch),
        }
    }
    output
}

/// GNU lib/sh/random.c state: `rseed` is RANDOM's Park-Miller seed
/// (random.c:51), `last_value` backs get_random_number's resample-on-repeat
/// loop (variables.c:1428-1431, reset to 0 by sbrand on every `RANDOM=`
/// assignment), and `rseed32` is SRANDOM's separate seed (random.c:132) so
/// SRANDOM draws never perturb the RANDOM sequence. `last32` mirrors
/// random.c:133 `last_rand32`, the previous SRANDOM draw, which
/// get_urandom32 records on every return and whose fallback arm
/// resamples against.
#[derive(Debug, Clone)]
pub(crate) struct RandomGen {
    pub rseed: Cell<u32>,
    pub last_value: Cell<u32>,
    pub rseed32: Cell<u32>,
    pub last32: Cell<u32>,
}

impl RandomGen {
    /// GNU variables.c:663-664 seeds both generators from genseed()
    /// (time/uid/pid mix) at startup; epoch microseconds is the rubash
    /// equivalent of that entropy. sbrand32 sets last_rand32 to the
    /// seed (random.c:150-153), so `last32` starts at the rseed32 seed.
    pub(crate) fn seeded() -> Self {
        let seed = current_epoch_micros() as u32;
        let seed32 = seed ^ 0x9e37_79b9;
        Self {
            rseed: Cell::new(seed),
            last_value: Cell::new(0),
            rseed32: Cell::new(seed32),
            last32: Cell::new(seed32),
        }
    }

    /// Command/process substitution clones carry the seeds over; the
    /// subshell boundary itself reseeds (see `reseed_fresh`).
    pub(crate) fn clone_state(&self) -> Self {
        Self {
            rseed: Cell::new(self.rseed.get()),
            last_value: Cell::new(self.last_value.get()),
            rseed32: Cell::new(self.rseed32.get()),
            last32: Cell::new(self.last32.get()),
        }
    }

    /// Restore a snapshot taken by `clone_state` (pipeline-stage bracket:
    /// the stage's reseeded generator must not leak back to the parent).
    pub(crate) fn restore_state(&self, saved: &Self) {
        self.rseed.set(saved.rseed.get());
        self.last_value.set(saved.last_value.get());
        self.rseed32.set(saved.rseed32.get());
        self.last32.set(saved.last32.get());
    }

    /// GNU variables.c:1418-1423 get_random_number: entering a subshell
    /// environment under a new pid reseeds via seedrand() — lib/sh/
    /// random.c:122-129, whose genseed (random.c:88-96) mixes time, pid,
    /// ppid and uid — and sbrand resets last_random_value to 0
    /// (random.c:117-121). Rubash subshells are in-process, so the entry
    /// points call this eagerly where GNU's fork would change the pid:
    /// the observable contract is identical (a fresh, run-varying
    /// sequence inside the subshell; the parent's state untouched, since
    /// every entry here sits behind a clone/save boundary). The counter
    /// keeps sibling entries within the same microsecond distinct.
    pub(crate) fn reseed_fresh(&self) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static ENTRY_COUNTER: AtomicU32 = AtomicU32::new(0);
        let tick = ENTRY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let seed = (current_epoch_micros() as u32)
            ^ std::process::id().rotate_left(7)
            ^ tick.wrapping_mul(0x9e37_79b9);
        self.rseed.set(seed);
        self.last_value.set(0);
    }
}

/// GNU lib/sh/random.c:57-78 intrand32 — the Park-Miller "minimal standard"
/// generator x(n+1) = 16807*x(n) mod 2147483647 with Schrage splitting
/// (q=127773, r=2836); a zero seed is replaced by 123459876.
fn intrand32(last: u32) -> u32 {
    let ret = if last == 0 { 123_459_876u32 } else { last };
    let h = ret / 127_773;
    let l = ret % 127_773;
    let t = 16_807i64 * i64::from(l) - 2_836i64 * i64::from(h);
    if t < 0 {
        (t + 0x7fff_ffff) as u32
    } else {
        t as u32
    }
}

/// GNU lib/sh/random.c:99-113 brand(): the 15-bit fold
/// `(rseed >> 16) ^ (rseed & 65535)` applies only when
/// shell_compatibility_level > 50; at lower levels the raw state is
/// masked directly (`ret = rseed & BASH_RAND_MAX`) — the pre-5.1
/// generator sequence `shopt -s compat32/compat44` selects
/// (rubash#1167). The level derivation mirrors GNU's: a set compatNN
/// flag (all ≤ 44) wins, else the BASH_COMPAT parse, else the 5.3
/// default of 53.
pub(in crate::executor) fn random_compat_fold<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> bool {
    for flag in [
        "compat31", "compat32", "compat40", "compat41", "compat42", "compat43", "compat44",
    ] {
        if crate::builtins::shopt::option_enabled(env_vars, flag) {
            return false;
        }
    }
    crate::builtins::shopt::compatibility_level(env_vars) > 50
}

/// GNU lib/sh/random.c:99-113 brand() + variables.c:1424-1431
/// get_random_number: advance the Park-Miller state, fold per the
/// compat level (see random_compat_fold), and resample while the draw
/// repeats the previous value.
pub(in crate::executor) fn next_random_from_state<S: BuildHasher>(
    state: &RandomGen,
    env_vars: &HashMap<String, String, S>,
) -> u32 {
    let fold = random_compat_fold(env_vars);
    loop {
        let rseed = intrand32(state.rseed.get());
        state.rseed.set(rseed);
        let ret = if fold {
            ((rseed >> 16) ^ (rseed & 65_535)) & 32_767
        } else {
            rseed & 32_767
        };
        if ret != state.last_value.get() {
            state.last_value.set(ret);
            return ret;
        }
    }
}

/// One 32-bit draw from the operating system's entropy source:
/// /dev/urandom on unix (kept open across draws, mirroring the
/// persistent urandfd of GNU's getrandom emulation, random.c:183-215),
/// BCryptGenRandom's system-preferred RNG on Windows. None where the
/// platform offers neither or the draw fails — the caller then takes
/// the deterministic fallback, exactly get_urandom32's structure.
fn os_entropy_u32() -> Option<u32> {
    #[cfg(unix)]
    {
        use std::io::Read;
        static URANDOM: std::sync::OnceLock<std::sync::Mutex<Option<std::fs::File>>> =
            std::sync::OnceLock::new();
        let slot =
            URANDOM.get_or_init(|| std::sync::Mutex::new(std::fs::File::open("/dev/urandom").ok()));
        let mut guard = slot.lock().ok()?;
        let file = guard.as_mut()?;
        let mut bytes = [0u8; 4];
        file.read_exact(&mut bytes).ok()?;
        Some(u32::from_ne_bytes(bytes))
    }
    #[cfg(windows)]
    {
        let mut bytes = [0u8; 4];
        // NTSTATUS STATUS_SUCCESS is 0; a null algorithm handle with
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG draws from the system CNG
        // generator — the Windows counterpart of a /dev/urandom read.
        let status = unsafe {
            windows_sys::Win32::Security::Cryptography::BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                windows_sys::Win32::Security::Cryptography::BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status == 0 {
            Some(u32::from_ne_bytes(bytes))
        } else {
            None
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// SRANDOM's draw, mirroring GNU get_urandom32 (lib/sh/random.c:
/// :219-240) behind variables.c:1441-1447 get_urandom. SRANDOM is
/// registered with a NULL assign function (variables.c:1859 — RANDOM
/// at :1857 gets assign_random instead), so per doc/bash.1 the
/// generator "cannot be seeded, so assignments to this variable have
/// no effect": there is no seeded SRANDOM sequence to match, and
/// exact stream equality with GNU is impossible in principle (two
/// GNU runs never agree). The observable contract is the shape of
/// this function: the primary path returns the raw 32-bit OS-entropy
/// draw unmasked; only when the platform has no entropy source does
/// the Park-Miller brand32 stream (random.c:140-146) run, masked to
/// BASH_RAND32_MAX and resampled while it repeats the previous draw.
///
/// rubash#2201: the pre-fix shape ran the brand32 fallback
/// unconditionally, so on entropy-capable systems draws were capped
/// below 2^31 and successive values were linearly related — the
/// fallback is now the fallback again.
pub(in crate::executor) fn next_srandom_from_state(state: &RandomGen) -> u32 {
    if let Some(value) = os_entropy_u32() {
        state.last32.set(value);
        return value;
    }
    loop {
        let rseed = intrand32(state.rseed32.get());
        state.rseed32.set(rseed);
        let ret = rseed & 0x7fff_ffff;
        if ret != state.last32.get() {
            state.last32.set(ret);
            return ret;
        }
    }
}

pub(in crate::executor) fn strip_shebang(source: &str) -> &str {
    source
        .strip_prefix("#!")
        .and_then(|rest| rest.split_once('\n').map(|(_, body)| body))
        .unwrap_or(source)
}

pub(in crate::executor) fn command_substitution_word_split(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

const COMSUB_PAYLOAD_SENTINEL: char = crate::executor::markers::COMSUB_PAYLOAD_SENTINEL;

pub(in crate::executor) fn contains_command_substitution_payload(value: &str) -> bool {
    // E400-aware: a user U+E319 char rides transport as the E400 pair and
    // is not a payload (rubash#840 — the admission question is "is the
    // protocol already present", which only a bare sentinel answers).
    crate::executor::markers::contains_bare_sentinel(value, COMSUB_PAYLOAD_SENTINEL)
}

pub(in crate::executor) fn command_substitution_value_needs_payload_protection(
    source: &str,
    value: &str,
) -> bool {
    source.contains('$')
        && !source.contains('`')
        && !contains_command_substitution_payload(value)
        && value.chars().any(|ch| {
            // Same byte set protect_command_substitution_output encodes
            // (rubash#729): the registered C0 markers below 0x10 plus the
            // 0x10..=0x1f carrier block.
            matches!(
                ch,
                crate::executor::markers::PROMPT_IGNORE_START
                    | crate::executor::markers::PROMPT_IGNORE_END
                    | crate::executor::markers::DEFERRED_COMPOUND_BODY
                    | crate::executor::markers::PREEXPANDED_STDIN_BODY
            ) || (crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER..=DATA_DOLLAR).contains(&ch)
        })
}

pub(in crate::executor) fn protect_command_substitution_output(value: &str) -> String {
    // `U+E319` + two hex chars + `;` carries one byte. No introducer
    // escaping is needed: the sentinel is a registry-zone PUA char, so the
    // only way it reaches `value` at all is a bare (already-protocol)
    // occurrence or the escaped member of an E400 literal-char pair —
    // both ride through verbatim (user zone chars are E400-escaped at
    // entry, rubash#840).
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            // C0 text-layer carrier bytes travel as U+E319 sentinel
            // payloads, never as literal chars. 0x10..=0x1f was the original
            // set; rubash#729 adds the registered markers below it that a
            // substitution_result_visible_text decode can re-materialize
            // from the child's output: 0x01/0x02 (PROMPT_IGNORE_*), 0x03
            // (DEFERRED_COMPOUND_BODY), 0x05 (PREEXPANDED_STDIN_BODY). A
            // literal 0x01-0x05 escaping into pattern/word text is
            // indistinguishable from those markers and gets claimed by
            // their consumers. Whitespace and unregistered bytes (0x06-0x08,
            // 0x09-0x0a, 0x0b, 0x0d-0x0f) carry no marker and stay literal
            // so field splitting and line arms keep working.
            crate::executor::markers::PROMPT_IGNORE_START
            | crate::executor::markers::PROMPT_IGNORE_END
            | crate::executor::markers::DEFERRED_COMPOUND_BODY
            | crate::executor::markers::PREEXPANDED_STDIN_BODY
            | crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER..=DATA_DOLLAR => {
                output.push(COMSUB_PAYLOAD_SENTINEL);
                output.push_str(&format!("{:02x};", ch as u32));
            }
            '`' => output.push(crate::executor::markers::DATA_BACKTICK),
            '$' => output.push(DATA_DOLLAR),
            '\\' => output.push(crate::executor::markers::PROTECTED_BACKSLASH),
            _ => output.push(ch),
        }
    }
    output
}

pub(in crate::executor) fn restore_command_substitution_output(value: &str) -> String {
    value
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(DATA_DOLLAR, "$")
        .replace(
            [
                crate::executor::markers::PROTECTED_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH,
            ],
            "\\",
        )
        // A `"` that was data inside single quotes travels as DATA_DQUOTE
        // (lexer quotes.rs single-quote arm; registry: Output boundary).
        // The sequential pipeline stage / argv paths decode carriers here,
        // so without this a fully single-quoted awk script argument
        // (`awk -F '\t' 'BEGIN { print "..." }'`) reached the child with a
        // raw 0x18 byte. GNU: subst.c:11882-11886 (case '\'') copies the
        // span verbatim — the child argv gets a real `"`.
        .replace(crate::executor::markers::DATA_DQUOTE, "\"")
        // A `'` that was quote-removal data inside a double-quoted word
        // travels as DATA_SQUOTE (lexer quotes.rs:208). The pipeline spawn
        // faces decode carriers here (rubash#177), so a member word mixing
        // a live backtick substitution with an apostrophe reached the
        // child argv with a raw 0x17 byte (`member^Ws`; niubash defect D11,
        // stage-log §235). GNU: subst.c:11882-11886 case '\'' copies the
        // span verbatim — the child argv gets a real `'`. Raw-byte safe:
        // the plain-command argv boundary has decoded DATA_SQUOTE with
        // `.replace` since the carrier landed (command_prepare.rs), and
        // typed 0x17 user data cannot arrive bare (markers.rs raw-byte
        // marker pair on entry).
        .replace(crate::executor::markers::DATA_SQUOTE, "'")
}

/// E400-escape bare DEFERRED_COMPOUND_BODY (0x03) data bytes in
/// command-substitution dispatcher output (rubash#3650).
///
/// GNU keeps a substitution's raw output bytes intact (subst.c:7143
/// command_substitute hands the child's bytes to expand_word_internal),
/// so a 0x03 the child printed is DATA. But the char-level decode below
/// (locale::decode_to_visible_text) consumes a bare 0x03 as the live
/// DEFERRED_COMPOUND_BODY marker, so the byte never reached the caller's
/// protect step and `read`/`mapfile` bound values silently lost it —
/// heredoc and here-string bodies alike, while `echo "$(...)"` and
/// assignments kept it (their fragment path never runs that decode).
/// Live 0x03 markers never reach this boundary: the parser pushes them
/// into source text, and dispatcher output is child stdout bytes (or
/// in-process function text), where 0x03 is always data. 0x03 is also
/// the only bare byte the drop arm can eat here: every other C0 member
/// of that arm (0x13/0x1b/0x1c/0x1d) is an assignment-carrier byte the
/// capture already tagged as an E000 pair, and the PUA members arrive
/// E400-escaped. The literal-char escape is the decoder's own data idiom
/// (its E400 arm emits the escaped char verbatim), so the byte survives
/// to the caller's protect step, which re-encodes it as the E319
/// payload. A 0x03 already covered by an E400 escape is left alone —
/// the decoder already restores that pair verbatim — which is decided
/// by the parity of the E400 run immediately before it.
fn escape_deferred_compound_body_data(value: &str) -> std::borrow::Cow<'_, str> {
    // Registry const, not a raw literal (marker lint, rubash#2885 E7);
    // single pass with no needle operation on the const, so no L3 hit.
    let escape = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    let deferred = crate::executor::markers::DEFERRED_COMPOUND_BODY;
    let mut output = String::with_capacity(value.len());
    let mut escape_run = 0usize;
    for ch in value.chars() {
        if ch == escape {
            escape_run += 1;
        } else {
            if ch == deferred && escape_run.is_multiple_of(2) {
                output.push(escape);
            }
            escape_run = 0;
        }
        output.push(ch);
    }
    std::borrow::Cow::Owned(output)
}

/// The command-substitution dispatchers return transport text; a body that
/// ran the real parser/executor path can still carry marker pairs and C0
/// DATA_* sentinels. A consumer materializing final text (heredoc bodies,
/// embedded expansion) must decode to visible text — subst.c
/// command_substitute yields the command's raw stdout bytes — before
/// re-protecting for its own downstream boundary, or the carriers leak
/// into the output (e.g. `cat <<EOF` with `` `echo '\`'` ``).
pub(in crate::executor) fn substitution_result_visible_text(value: &str) -> String {
    // rubash#3650: shield data 0x03 bytes from the char-level decode
    // below (see escape_deferred_compound_body_data).
    let value = escape_deferred_compound_body_data(value);
    // The dispatcher's output can nest the raw-byte marker pair inside
    // literal-char escapes (E400+E000/E4xx), which the char-level decoder
    // resolves to a live E000+payload pair again.
    //
    // Ordering matters: restore transport carriers FIRST — a bare C0 carrier
    // char in `value` is syntax (DATA_BACKTICK -> `, PROTECTED_BACKSLASH ->
    // \). Only then decode marker pairs; a decoded pair byte is DATA and must
    // be re-tagged by bytes_to_shell_text so no later carrier restore claims
    // it (unicode1.sub `$(printf '\x15')` in a heredoc body printed `\` —
    // the decoded 0x15 was read as PROTECTED_BACKSLASH).
    let restored = restore_command_substitution_output(&value);
    // GNU keeps a command substitution's raw output bytes intact through
    // word expansion into assignment storage: subst.c:7143
    // command_substitute hands the child's bytes to expand_word_internal,
    // and an assignment-shaped consumer (variables.c:3536 assign_in_env ->
    // bind_variable, declare.def do_assignment for `local x=$(...)` /
    // `declare x=$(...)` operands) copies them into the value cell
    // verbatim — the byte decodes only at the output/child boundary.
    // decode_to_visible_text collapses a live U+E000+payload pair to its
    // visible char (E000 branch) and remaps the byte-0xFF payload U+E100
    // as a byte-char (BYTE_CHAR_BASE zone, -> U+0000), which destroyed
    // that byte identity before storage (`local x=$(printf '\377')` came
    // back as UTF-8 C3 BF instead of the raw byte). Splice live pairs out
    // of the char-level decode and re-merge them verbatim: a doubled
    // introducer (E000 E000) is a literal user E000 and stays in the
    // decoded run, so only real pairs bypass the decode. The byte-level
    // decode + bytes_to_shell_text re-tag below keeps the pair in
    // transport form for storage.
    use crate::executor::substitution_metadata::{
        RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
    };
    let is_payload = |code: u32| (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&code);
    let mut visible = String::with_capacity(restored.len());
    let mut other = String::new();
    let mut chars = restored.chars().peekable();
    let flush = |other: &mut String, visible: &mut String| {
        if !other.is_empty() {
            visible.push_str(&crate::locale::decode_to_visible_text(other));
            other.clear();
        }
    };
    while let Some(ch) = chars.next() {
        if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
            match chars.peek().copied() {
                Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                    // Doubled introducer: literal user E000 -> decode run.
                    other.push(ch);
                }
                Some(next) if is_payload(next as u32) => {
                    // Live raw-byte pair: bypass the char-level decode.
                    flush(&mut other, &mut visible);
                    chars.next();
                    visible.push(ch);
                    visible.push(next);
                }
                _ => other.push(ch),
            }
        } else {
            other.push(ch);
        }
    }
    flush(&mut other, &mut visible);
    let bytes = crate::executor::substitution_metadata::decode_raw_byte_markers(visible.as_bytes());
    crate::executor::substitution_metadata::bytes_to_shell_text(&bytes)
}

pub(in crate::executor) fn decode_command_substitution_payload(value: &str) -> String {
    decode_command_substitution_payload_cow(value).into_owned()
}

/// Borrowing form for hot split-decision sites: a word carrying no
/// substitution payload is returned borrowed, sparing one allocation +
/// one scan per expanded operand. Marked words keep the exact old
/// decoder.
pub(in crate::executor) fn decode_command_substitution_payload_cow(
    value: &str,
) -> std::borrow::Cow<'_, str> {
    if !value.contains(COMSUB_PAYLOAD_SENTINEL) {
        return std::borrow::Cow::Borrowed(value);
    }
    // Tail of the legacy decoder below, factored so both spellings share
    // one implementation (the owned wrapper above delegates here).
    std::borrow::Cow::Owned(decode_payload_slow(value))
}

fn decode_payload_slow(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        // E400 + c is the literal-char escape: the pair is user data
        // riding transport and the escaped member must never satisfy the
        // payload grammar below — a typed `$'\uE319'` is U+E319 data, not
        // an introducer (rubash#840; same contract as
        // markers::restore_bare_sentinels).
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
            continue;
        }
        if ch != COMSUB_PAYLOAD_SENTINEL {
            output.push(ch);
            continue;
        }
        // `U+E319` <hex><hex> `;` decodes to the carried byte. A sentinel
        // without the full tail is malformed protocol — emit it verbatim.
        let mut probe = chars.clone();
        let byte = match (probe.next(), probe.next(), probe.next()) {
            (Some(high), Some(low), Some(';'))
                if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() =>
            {
                u8::from_str_radix(&format!("{high}{low}"), 16).ok()
            }
            _ => None,
        };
        match byte {
            Some(byte) => {
                output.push(char::from(byte));
                chars.next();
                chars.next();
                chars.next();
            }
            None => output.push(ch),
        }
    }
    output
}

#[cfg(test)]
mod command_substitution_payload_tests {
    use super::decode_command_substitution_payload;
    use crate::executor::markers::{COMSUB_PAYLOAD_SENTINEL, LITERAL_CHAR_ESCAPE};

    #[test]
    fn decodes_c0_payload_without_utf8_loss() {
        assert_eq!(
            decode_command_substitution_payload(&format!("a{}15;b", COMSUB_PAYLOAD_SENTINEL)),
            format!(
                "{}{}{}",
                "a",
                crate::executor::markers::PROTECTED_BACKSLASH_STR,
                "b"
            )
        );
    }

    /// rubash#840 divergence 2: the former ASCII prefix was typeable text;
    /// a user-literal `__RUBASH_CSB1_<hex>;` is now pure data and passes
    /// the decode boundary verbatim where GNU prints it literally.
    #[test]
    fn typed_ascii_lookalike_passes_through_verbatim() {
        assert_eq!(
            decode_command_substitution_payload("a__RUBASH_CSB1_15;b"),
            "a__RUBASH_CSB1_15;b"
        );
    }

    /// A user U+E319 char reaches the boundary as the E400 literal-char
    /// pair — the pair is data and survives verbatim (rubash#840).
    #[test]
    fn escaped_sentinel_char_is_user_data() {
        let input = format!("{LITERAL_CHAR_ESCAPE}{COMSUB_PAYLOAD_SENTINEL}41;");
        assert_eq!(decode_command_substitution_payload(&input), input);
    }

    #[test]
    fn leaves_malformed_payload_literal() {
        let input = format!("x{COMSUB_PAYLOAD_SENTINEL}no_semicolon");
        assert_eq!(decode_command_substitution_payload(&input), input);
    }

    #[test]
    fn single_quote_trailing_backslash_does_not_shift_backtick_protection() {
        use super::protect_unmatched_double_quoted_backticks;
        // rubash#4724: backslash inside ordinary `'...'` is literal and must
        // not escape the closing single quote; otherwise a `"` in a later
        // single-quoted span opens `in_double` and rewrites `` ` `` to 0x1a.
        for case in [
            r#"printf '%s|' '\''"`'"#,
            r#"printf '%s|' '\' '"`'"#,
            r#"printf '%s|' '\'"x"'"`'"#,
            r#"printf '%s|' '\''x"y`'"#,
            r#"printf '%s|' \$'\' '"`'"#,
            r#"printf '%s|' $'\\\'' '"`'"#,
        ] {
            let out = protect_unmatched_double_quoted_backticks(case);
            assert_eq!(
                out, case,
                "single-quoted backtick must not be rewritten for {case}"
            );
        }
    }
}
