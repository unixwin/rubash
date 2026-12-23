use super::command_registry::{
    comsub_heredoc_slot, comsub_timed_slot, ComsubHeredocSlot, ComsubTimedSlot,
};
use super::*;

#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::os::windows::ffi::{OsStrExt, OsStringExt};

/// True when the command-substitution source's first heredoc header line
/// also carries the closing `)` (`cat << EOF)`). GNU treats this as an
/// unterminated here-document inside the substitution (parse.y:4563-4567)
/// and warns before gathering it (heredoc7.sub).
///
/// The `)` must be AFTER the heredoc delimiter word, not part of it.
/// `cat <<\)` has `)` as the delimiter (backslash-quoted), so the `)` is
/// NOT the command-substitution closer.  `cat <<EOF)` has `EOF` as the
/// delimiter and `)` as the closer.
/// The delimiter word of the source's first `<<` header line, dequoted the
/// way the heredoc machinery compares body lines (rubash#2025): quote bytes
/// are syntax and drop out, a backslash contributes its escaped byte. Used
/// by the eof-gather warning arm, which must name the delimiter GNU's
/// `here-document ... (wanted `X')` report carries (make_cmd.c:627).
/// Byte index of the first `<<` in `header` that is a here-document
/// operator: outside quotes and backticks (opaque spans, skipped with
/// the same unit walkers the lexer uses) and outside every
/// classified-arithmetic `$((...))` unit, whose `<<` is the shift
/// operator (GNU parse.y:4463-4470 parse_comsub routes the whole
/// construct to the P_ARITH matched-pair scan; parse.y:4970
/// parse_arith_cmd supplies the arithmetic verdict). A `$((` the gate
/// classifies as a subshell-or-list is command text: its body is walked
/// char by char, so a real heredoc inside it is still found. Returns
/// None when no operator `<<` exists (rubash#2930).
fn first_heredoc_operator_index(header: &str) -> Option<usize> {
    let chars: Vec<char> = header.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => index += 2,
            '\'' => {
                single = true;
                index += 1;
            }
            '"' => {
                double = true;
                index += 1;
            }
            '`' => {
                index = crate::lexer::skip_backtick_corrected(&chars, index).unwrap_or(chars.len());
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                if chars.get(index + 2) == Some(&'(')
                    && crate::lexer::dollar_double_paren_is_arithmetic(
                        &chars[index + 1..].iter().collect::<String>(),
                    )
                {
                    index = crate::lexer::skip_arith_substitution_corrected(&chars, index + 3)
                        .unwrap_or(chars.len());
                } else {
                    // Command substitution (or subshell-or-list `$((`):
                    // descend — a heredoc inside the body is a real
                    // operator for this header scan.
                    index += 2;
                }
            }
            '<' if chars.get(index + 1) == Some(&'<') => {
                return Some(
                    header
                        .char_indices()
                        .nth(index)
                        .map(|(byte, _)| byte)
                        .unwrap_or(header.len()),
                );
            }
            _ => index += 1,
        }
    }
    None
}

fn heredoc_header_delimiter_word(header: &str) -> Option<String> {
    let ll_pos = first_heredoc_operator_index(header)?;
    let after = &header[ll_pos + 2..];
    let after = after.strip_prefix('-').unwrap_or(after);
    let after = after.trim_start();
    let bytes = after.as_bytes();
    let mut delimiter: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' && i + 1 < bytes.len() {
            delimiter.push(bytes[i + 1]);
            i += 2;
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            let quote = byte;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                delimiter.push(bytes[i]);
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        if byte.is_ascii_whitespace() || matches!(byte, b';' | b'|' | b'&' | b')' | b'<' | b'>') {
            break;
        }
        delimiter.push(byte);
        i += 1;
    }
    if delimiter.is_empty() {
        None
    } else {
        String::from_utf8(delimiter).ok()
    }
}

fn heredoc_header_closes_command_substitution(source: &str) -> bool {
    let Some(header) = source.lines().next() else {
        return false;
    };
    // GNU parse.y:4463-4470 (parse_comsub) + parse.y:4970
    // (parse_arith_cmd): a `<<` inside a classified-arithmetic `$((...))`
    // unit is the shift operator, never a here-document operator — the
    // header scan must not see it. Find the first `<<` that sits outside
    // every arithmetic unit (and outside quotes/backticks, whose spans
    // the unit walkers treat as opaque); a header whose only `<<` is
    // arithmetic text has no heredoc at all (rubash#2930).
    let Some(ll_pos) = first_heredoc_operator_index(header) else {
        return false;
    };
    let after = &header[ll_pos + 2..];
    // Skip optional '-' for <<-
    let after = after.strip_prefix('-').unwrap_or(after);
    // Skip leading whitespace
    let after = after.trim_start();
    // Parse the delimiter word: characters until unquoted whitespace, `;`,
    // `|`, `&`, or `)`.  Backslash escapes the next character.  Single and
    // double quotes delimit quoted sections that are part of the delimiter.
    // Byte-level scan: the delimiter grammar is pure ASCII structure
    // (backslash, quotes, whitespace, ;|&)). Comparing raw bytes avoids the
    // byte->char widening hazard — a UTF-8 continuation byte 0x85 widened to
    // char would read as U+0085 and satisfy char::is_whitespace(),
    // truncating a multibyte delimiter mid-character (see
    // scripts/check-utf8-boundary-hygiene.sh).
    let bytes = after.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' && i + 1 < bytes.len() {
            // Escaped character is part of the delimiter
            i += 2;
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            // Quoted section: skip to matching quote
            let quote = byte;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i < bytes.len() {
                i += 1; // skip closing quote
            }
            continue;
        }
        if byte.is_ascii_whitespace() || matches!(byte, b';' | b'|' | b'&' | b')') {
            break;
        }
        i += 1;
    }
    // Check if there's a `)` after the delimiter word
    after[i..].trim_start().starts_with(')')
}

fn mktemp_command_substitution_display_path(path: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        windows_mktemp_display_path(path)
    }

    #[cfg(not(windows))]
    {
        let display = path.to_string_lossy().replace('\\', "/");
        shell_display_path(&display)
    }
}

#[cfg(windows)]
fn windows_mktemp_display_path(path: &std::path::Path) -> String {
    let native = windows_slash_drive_to_native(path);
    let long = windows_long_path(&native);
    windows_display_path(&long)
}

#[cfg(windows)]
fn windows_slash_drive_to_native(path: &std::path::Path) -> std::path::PathBuf {
    let display = path.to_string_lossy().replace('\\', "/");
    if display.len() >= 3
        && display.as_bytes()[0] == b'/'
        && display.as_bytes()[2] == b'/'
        && display.as_bytes()[1].is_ascii_alphabetic()
    {
        let drive = display.as_bytes()[1] as char;
        return std::path::PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), &display[3..]).replace('/', "\\"),
        );
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn windows_long_path(path: &std::path::Path) -> std::path::PathBuf {
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut buffer = vec![0u16; 32768];
    let written =
        unsafe { GetLongPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
    if written == 0 || written as usize >= buffer.len() {
        return path.to_path_buf();
    }
    buffer.truncate(written as usize);
    std::path::PathBuf::from(OsString::from_wide(&buffer))
}

#[cfg(windows)]
fn windows_display_path(path: &std::path::Path) -> String {
    let display = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = display.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    if let Some(rest) = display.strip_prefix("//?/") {
        return rest.to_string();
    }
    display
}

/// An admitted `cat` heredoc/here-string comsub body: the parsed AST
/// of a body that passed the shared admission whitelist in
/// `Executor::heredoc_comsub_plan`. Production (expanding each
/// command's stdin body and concatenating) is parameterized by the
/// caller's fetch — the typed path expands with side effects, the
/// readback path without — so both entry points share this one
/// plan/produce pair and a body is admission-parsed at most once per
/// expansion chain.
struct HeredocComsubPlan {
    ast: crate::parser::Ast,
}

/// Key for the decline-only heredoc-admission memo: the source with
/// the lexer-spliced IFS_GLUE marker removed. The typed entry point
/// sees the raw source (marker present); the readback retry inside
/// the mut dispatcher sees the cleaned source — normalizing on the
/// stripped text lets the two spellings of one body share a record.
fn heredoc_admission_memo_key(source: &str) -> String {
    if source.contains(crate::executor::markers::IFS_GLUE) {
        source.replace(crate::executor::markers::IFS_GLUE, "")
    } else {
        source.to_string()
    }
}

/// Replay the gather order of the tokenized substitution body: heredoc
/// headers queue in operator order and each HereDocBody consumes the oldest
/// queue entry (GNU parse.y:3120-3135 gather_here_documents). The final body
/// is the one whose delimiter line can carry the substitution's EOF token;
/// its token position is the gather-start line GNU passes as `lineno`, and
/// `heredoc_end_line` is the delimiter/EOF line used by internal_warning.
fn last_comsub_heredoc_site(
    tokens: &[crate::lexer::Token],
) -> Option<(String, usize, Option<usize>)> {
    let mut pending = std::collections::VecDeque::new();
    let mut last = None;
    let mut index = 0usize;
    while index < tokens.len() {
        match tokens[index].kind {
            crate::lexer::TokenKind::HereDoc => {
                if let Some(delimiter) = tokens.get(index + 1) {
                    // string_quote_removal on the RAW word (make_cmd.c:540):
                    // the value's carrier transport cannot distinguish a
                    // #2919 path escape from an escaped backslash.
                    pending.push_back(crate::lexer::dequote_heredoc_delimiter(&delimiter.raw));
                    index += 1;
                }
            }
            crate::lexer::TokenKind::HereDocBody => {
                if let Some(delimiter) = pending.pop_front() {
                    last = Some((
                        delimiter,
                        tokens[index].position,
                        tokens[index].heredoc_end_line,
                    ));
                }
            }
            _ => {}
        }
        index += 1;
    }
    last
}

/// Produce the captured output of an admitted heredoc comsub plan:
/// a sequence of plain `cat` commands concatenates each command's
/// stdin body; a single `cat` may feed the `[sort, -u]` pipeline arm.
/// `fetch` supplies one command's stdin text (typed or readback
/// expansion, per the entry point).
fn heredoc_comsub_produce(
    plan: &HeredocComsubPlan,
    fetch: &mut dyn FnMut(&CommandNode) -> Option<String>,
) -> Option<String> {
    let ast = &plan.ast;
    let first = ast.commands.first()?;
    let (first, piped_next) = if let Some(pipeline_command) = &first.pipeline_command {
        (
            pipeline_command.stages.first()?,
            pipeline_command.stages.get(1),
        )
    } else {
        (first, ast.commands.get(1))
    };
    let mut output = if first.pipe.is_none() && ast.commands.len() > 1 {
        let mut output = String::new();
        for command in &ast.commands {
            // The producer's claim keys are the registry's
            // ComsubHeredoc projection (rubash#2036 S4).
            if command
                .words
                .first()
                .and_then(|word| comsub_heredoc_slot(word))
                != Some(ComsubHeredocSlot::Cat)
                || command.pipe.is_some()
                // rubash#320: redirect-carrying cats are not
                // shortcut-eligible (see command_has_file_redirect).
                || command_has_file_redirect(command)
            {
                return None;
            }
            output.push_str(&fetch(command)?);
        }
        output
    } else {
        let mut output = fetch(first)?;
        if first.pipe.is_some() {
            let next = piped_next?;
            match next.words.as_slice() {
                [cmd, option]
                    if comsub_heredoc_slot(cmd) == Some(ComsubHeredocSlot::Sort)
                        && option == "-u" =>
                {
                    let mut lines = output.lines().map(str::to_string).collect::<Vec<_>>();
                    lines.sort();
                    lines.dedup();
                    output = lines.join("\n");
                    output.push('\n');
                }
                _ => return None,
            }
        }
        output
    };
    output = output.trim_capture_terminator().to_string();
    Some(output)
}

impl Executor {
    pub(in crate::executor) fn mktemp_command_substitution(
        &self,
        words: &[String],
    ) -> Option<String> {
        // TODO(subst.c/execute_cmd.c): command substitution should fork a
        // subshell and capture external command stdout. This covers common
        // script prologues like `tmp=$(mktemp -t name.XXXXXX) || exit`.
        if words.first().map(String::as_str) != Some("mktemp") {
            return None;
        }
        let mut directory = false;
        // coreutils default template: tmp.XXXXXXXXXX (10 X's, gnulib
        // __gen_tempname base "tmp").
        let mut template = "tmp.XXXXXXXXXX";
        let mut index = 1;
        while index < words.len() {
            match words[index].as_str() {
                "-d" => {
                    directory = true;
                    index += 1;
                }
                "-t" => {
                    template = words.get(index + 1)?.as_str();
                    index += 2;
                }
                "<" | ">" | ">>" | ">|" | "1>" | "1>>" | "1>|" | "2>" | "2>>" | "2>|" => {
                    words.get(index + 1)?;
                    index += 2;
                }
                value if value.starts_with('-') => return None,
                value => {
                    template = value;
                    index += 1;
                }
            }
        }
        let dir = self
            .shell_state
            .env_vars
            .get("TMPDIR")
            .filter(|value| !value.contains('\0'))
            .cloned()
            .unwrap_or_else(safe_temp_dir_string);
        let dir = shell_path_to_windows(&dir, &self.shell_state.env_vars);
        std::fs::create_dir_all(&dir).ok()?;
        let mut path = None;
        // coreutils mktemp name generation (gnulib try_tempname_len /
        // mktemp(1)): the trailing run of X's in the template (minimum 3)
        // is replaced character-by-character from the 62-char
        // [a-zA-Z0-9] alphabet — never a pid/timestamp string (rubash#232:
        // `mktemp /tmp/t.XXXXXX` output must look like `TnVGKu`, and
        // scripts parse/validate the shape). Randomness comes from a
        // splitmix of (nanos, pid, attempt); the create_new retry loop
        // below is the collision backstop.
        let x_run = template.chars().rev().take_while(|c| *c == 'X').count();
        for attempt in 0..32u64 {
            let mut state = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos() as u64)
                .unwrap_or(0)
                ^ ((std::process::id() as u64) << 32)
                ^ attempt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let random_suffix = |state: &mut u64| {
                *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = *state;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                const ALPHABET: &[u8; 62] =
                    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
                char::from(ALPHABET[(z ^ (z >> 31)) as usize % 62])
            };
            let suffix: String = (0..x_run).map(|_| random_suffix(&mut state)).collect();
            let filename = if x_run >= 3 {
                format!("{}{}", &template[..template.len() - x_run], suffix)
            } else {
                // No X-run in the template: GNU mktemp appends its own
                // 10-char random suffix (`tmp.XXXXXXXXXX` shape); keep the
                // historical dotted-append with the same alphabet.
                let dot_suffix: String = (0..10).map(|_| random_suffix(&mut state)).collect();
                format!("{template}.{dot_suffix}")
            };
            let candidate = dir.join(filename);
            let created = if directory {
                std::fs::create_dir_all(&candidate).is_ok()
            } else {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&candidate)
                    .is_ok()
            };
            if created {
                path = Some(candidate);
                break;
            }
        }
        let path = path?;
        self.last_command_substitution_status.set(Some(0));
        Some(mktemp_command_substitution_display_path(&path))
    }
}

mod heredoc_and_timed;

/// rubash#320 admission predicate for the `cat` heredoc comsub shortcut:
/// GNU binds file redirections (and fd duplications) before the command
/// runs (redir.c do_redirection_internal), so `cat <<EOF > /dev/null`
/// captures nothing. The shortcut only models heredoc/here-string input
/// (`<<`, `<<-`, `<<<` operators — input plumbing), so any other redirect
/// operator disqualifies the command and it falls through to the real
/// executor.
fn command_has_file_redirect(command: &CommandNode) -> bool {
    command
        .redirects
        .iter()
        .any(|r| !r.operator.starts_with("<<"))
        || command.redirect_in.is_some()
        || command.redirect_out.is_some()
        || command.append.is_some()
        || command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
}

#[cfg(test)]
mod mktemp_display_path_tests {
    use super::*;

    #[test]
    fn mktemp_display_path_uses_native_windows_drive() {
        let display = mktemp_command_substitution_display_path(std::path::Path::new(
            "/c/Users/example/AppData/Local/Temp/rubash-mktemp.1",
        ));

        if cfg!(windows) {
            assert_eq!(
                display,
                "C:/Users/example/AppData/Local/Temp/rubash-mktemp.1"
            );
        } else {
            assert_eq!(
                display,
                "/c/Users/example/AppData/Local/Temp/rubash-mktemp.1"
            );
        }
    }
}
