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

    /// Admission for the `cat` heredoc/here-string comsub shortcut,
    /// shared by the typed (&mut) and readback (&self) entry points
    /// below: tokenize + parse the body ONCE and run the full admission
    /// whitelist (a leading `cat` that does not stand down, rubash#320
    /// no file redirection, rubash#1130 no expansion error in the body).
    /// Both here-document warnings (the header-close warning at the top
    /// of this function and the delimited-by-end-of-file warning at the
    /// bottom) are entry-independent: a comsub in a double-quoted word
    /// is produced entirely by the readback entry, and gating either
    /// warning on the typed entry silenced it completely for that shape
    /// (rubash#1982 for the header-close warning, rubash#4128 for the
    /// delimited one). Once-ness across the two entries is the
    /// `last_heredoc_warning_source` dedup's contract, not an entry
    /// split.
    /// rubash#4190: take the mark a comsub dispatch site set for the
    /// funnel call in flight and resolve it against the current site
    /// frame. A site exists only when both halves are present and the
    /// frame belongs to the current dispatch generation — a frame a
    /// cloned child executor inherited is stale by construction. The
    /// heredoc entries are the only consumers: every route to the plan
    /// passes one of them, and a dispatch whose mark was already taken
    /// by an earlier face of the same funnel episode has either
    /// produced (no second plan follows) or declined into the decline
    /// memo (which skips the readback re-plan), so a taken mark never
    /// strands a later plan of the same occurrence.
    fn take_comsub_site(&self) -> Option<crate::executor::ComsubSite> {
        let mark = self.comsub_site_mark.take()?;
        let frame = self.comsub_site_frame.get()?;
        if frame.generation != self.preopened_generation.get() {
            return None;
        }
        Some(crate::executor::ComsubSite {
            slot: frame.slot,
            ordinal: mark.ordinal,
            header_line: frame.line + mark.line_offset,
        })
    }

    fn heredoc_comsub_plan(
        &self,
        source: &str,
        site: Option<crate::executor::ComsubSite>,
    ) -> Option<HeredocComsubPlan> {
        if !source.contains("<<") {
            return None;
        }
        // rubash#1982: the reader's comsub-heredoc rotation
        // (lexer::relocate_comsub_heredoc_paren) splices an IFS_GLUE
        // marker immediately after the owning `$(`, so a marker
        // inside the source's FIRST line records "the closing paren
        // sat on the heredoc header line" even though the reprinted
        // source no longer contains that `)`. A marker at or after
        // the first newline is the older delimiter-line record
        // (`EOF)`) and keeps its closed_by_paren meaning for the
        // delimited-by-end-of-file warning below.
        let first_line_end = source.find('\n').unwrap_or(source.len());
        let header_close_marked =
            source[..first_line_end].contains(crate::executor::markers::IFS_GLUE);
        // rubash#2025: a SECOND mark on the first line records that the
        // gather ran to end of input (complete_comsub_heredoc_header_close
        // synthesizes the delimiter line it consumed to EOF), so the
        // delimited-by-end-of-file warning must fire from this plan too —
        // GNU emits it at parse time (make_cmd.c:627 via
        // parse.y:4563-4567 gather_here_documents), entry-independently
        // like the header-close warning above.
        let eof_gather_marked = header_close_marked
            && source[..first_line_end]
                .matches(crate::executor::markers::IFS_GLUE)
                .count()
                >= 2;
        let closed_by_paren = source[first_line_end..].contains(crate::executor::markers::IFS_GLUE);
        let source = source.replace(crate::executor::markers::IFS_GLUE, "");
        let (source, comsub_marks, _nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(&source);
        if header_close_marked || heredoc_header_closes_command_substitution(&source) {
            // GNU parse.y:4563-4567: when the `)` that closes a command
            // substitution sits on the heredoc header line (`cat << EOF)`),
            // the heredoc has not been gathered yet, so bash warns and then
            // gathers it anyway (heredoc7.sub line 17).
            // rubash#1982: this warning belongs to the substitution's
            // parse, not to one expansion face — GNU emits it whichever
            // way the word is expanded, so it must not ride an entry
            // flag (some shapes are produced entirely by the readback
            // entry, which an entry split used to silence completely).
            // The textual check covers sources that still carry the
            // header-line `)`; reader-produced sources carry the
            // rotation's marker instead (header_close_marked above).
            // Once-ness across faces is already the decline memo's
            // contract (a typed decline is recorded and the readback
            // retry never re-plans the same source), so no second
            // emission site exists for one expansion episode. The
            // delimited-by-end-of-file warning further below is
            // entry-independent for the same reason (rubash#4128).
            let start_line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CMD_START_LINE")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"))
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1);
            eprintln!(
                "{}warning: command substitution: 1 unterminated here-document",
                self.error_prefix_for_line(start_line)
            );
        }
        if eof_gather_marked {
            // GNU make_cmd.c:627 make_here_document, driven by
            // parse.y:4563-4567 parse_comsub's gather_here_documents: the
            // pending heredoc hit end of input before its delimiter line,
            // so the reader warns per heredoc — at the line the gather
            // ended (the command's start line plus the body lines it
            // consumed) — and still runs the command with the gathered
            // body. The synthesized delimiter in the source gives every
            // downstream consumer that body; this arm owns only the
            // warning.
            let header = source.lines().next().unwrap_or("");
            let wanted = heredoc_header_delimiter_word(header).unwrap_or_default();
            let start_line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CMD_START_LINE")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"))
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1);
            let strip_tabs = header.contains("<<-");
            let body_line_count = source
                .lines()
                .skip(1)
                .take_while(|line| {
                    let comparable = if strip_tabs {
                        line.trim_start_matches('\t')
                    } else {
                        *line
                    };
                    comparable != wanted
                })
                .count();
            eprintln!(
                "{}warning: here-document at line {start_line} delimited by end-of-file (wanted `{wanted}')",
                self.error_prefix_for_line(start_line + body_line_count)
            );
        }
        // The cat/heredoc-optimized comsub paths re-derive the here-document
        // warning lines, which GNU reports from the outer script's physical
        // parse (parse_comsub yyparse + gather_here_documents), so seed the
        // body numbering from the command's START line, not the
        // execution-time line_number (rubash#201: comsub-eof0.sub).
        // rubash#4190: with a resolved occurrence site, the seed is the
        // occurrence's own header line instead — every comsub of one
        // command used to inherit the command's first line, so a
        // substitution on a later physical line (a later word, a
        // continuation) reported the first occurrence's lines.
        let comsub_start_line = match site {
            Some(site) => site.header_line,
            None => self
                .shell_state
                .env_vars
                .get("__RUBASH_CMD_START_LINE")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"))
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1),
        } + self.comsub_leading_newlines.get();
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            &source,
            self.posix_mode_enabled(),
            comsub_start_line,
            true,
            &comsub_marks,
        );
        let heredoc_site = last_comsub_heredoc_site(&tokens);
        let mut ast = crate::parser::parse(&tokens);
        super::command_substitution::normalize_comsub_body_statement_lines(&mut ast, &tokens);
        let first = ast.commands.first()?;
        let (first, piped_next) = if let Some(pipeline_command) = &first.pipeline_command {
            (
                pipeline_command.stages.first()?,
                pipeline_command.stages.get(1),
            )
        } else {
            (first, ast.commands.get(1))
        };
        if closed_by_paren || command_has_warned_heredoc(first) {
            // Deduplicate within one command dispatch only: the same
            // comsub occurrence can be planned through multiple expansion
            // paths of the SAME command (expand_assignment_value_inner and
            // expand_embedded_parameters_mut; a typed plan whose produce
            // declines is retried by the readback entry), which would emit
            // the warning twice for one GNU parse. The record is stamped
            // with the dispatch's preopened_generation — the same
            // per-command scoping the parked-handle channel uses, whose
            // walks (prepare probes included) all run inside the
            // generation — so a later command whose comsub source is
            // textually identical still warns: GNU make_cmd.c:627
            // make_here_document warns per heredoc occurrence per parse,
            // with no cross-command dedup (rubash#4140).
            //
            // rubash#4190: with a resolved occurrence site, the dedup
            // keys on the occurrence identity (slot, ordinal) instead of
            // the source text — two DISTINCT occurrences in one dispatch
            // whose sources are textually identical are different sites
            // and both warn, while the same occurrence's two entry faces
            // mint the same identity and warn once. The legacy
            // (source, generation) record is still written on a marked
            // emission, so an unmarked re-plan of the same source inside
            // this dispatch (a face whose dispatch site minted no mark)
            // stays suppressed by the legacy check below.
            let generation = self.preopened_generation.get();
            let should_emit = match site {
                Some(site) => {
                    if self.heredoc_warning_sites_generation.get() != generation {
                        self.heredoc_warning_sites.borrow_mut().clear();
                        self.heredoc_warning_sites_generation.set(generation);
                    }
                    self.heredoc_warning_sites
                        .borrow_mut()
                        .insert((site.slot, site.ordinal))
                }
                None => self
                    .last_heredoc_warning_source
                    .borrow()
                    .as_ref()
                    .map(|(last, last_generation)| {
                        *last_generation != generation || last.as_str() != source.as_str()
                    })
                    .unwrap_or(true),
            };
            if should_emit {
                *self.last_heredoc_warning_source.borrow_mut() =
                    Some((source.to_string(), generation));
                let (delimiter, gather_line, end_line) =
                    heredoc_site.clone().unwrap_or_else(|| {
                        let gather_line = first.heredoc_gather_line.or(first.line).unwrap_or(1);
                        (
                            first.heredoc_delimiter.clone().unwrap_or_default(),
                            gather_line,
                            None,
                        )
                    });
                let warning_line = end_line
                    .unwrap_or_else(|| gather_line + source.lines().count().saturating_sub(1));
                self.report_command_substitution_heredoc_warning(
                    gather_line,
                    warning_line,
                    &delimiter,
                );
            }
        }
        if first
            .words
            .first()
            .and_then(|word| comsub_heredoc_slot(word))
            != Some(ComsubHeredocSlot::Cat)
            || self.emulated_external_stands_down("cat")
        {
            // When cat does not resolve (PATH unset, rubash#1126; or a
            // set PATH without it, rubash#1545), the heredoc shortcut
            // must not produce the content.
            return None;
        }
        // GNU redir.c expands the heredoc / here-string word in the
        // child with the full error machinery: under `set -u` an
        // unbound variable there is fatal to the substitution
        // (rubash#1130: `$(cat <<< $p)` reported the diagnostic and
        // left the assignment status 1). This shortcut expands the
        // body itself and would silently substitute the empty string,
        // so decline any command whose body carries an expansion
        // error and let the real executor raise it.
        let body_has_expansion_error = ast.commands.iter().any(|command| {
            let mut blocked = false;
            if let Some(word) = &command.here_string {
                let trimmed = word.trim_start();
                if !trimmed.starts_with('\'') && !trimmed.starts_with("$'") {
                    blocked |= self
                        .parameter_expansion_error_in_word_isolated(word)
                        .is_some();
                }
            }
            for redirect in &command.heredoc_redirects {
                if let Some(body) = &redirect.body {
                    blocked |= self
                        .parameter_expansion_error_in_heredoc_body(body)
                        .is_some();
                }
            }
            blocked
        });
        if body_has_expansion_error {
            return None;
        }
        // rubash#320: admission whitelist — this fast path models only
        // `cat <<EOF` reading its heredoc and echoing it to the captured
        // stdout. GNU executes `cat <<EOF > /dev/null` with the redirect
        // bound first (redir.c do_redirection_internal before exec), so the
        // capture is EMPTY. A command carrying any file redirection (or an
        // fd duplication) must fall through to the real executor instead of
        // losing the redirect here — a false admission is a silent semantic
        // bug; declining only costs the shortcut.
        if command_has_file_redirect(first) {
            return None;
        }
        if piped_next.is_some_and(command_has_file_redirect) {
            return None;
        }
        // rubash#1981: admission must verify the whole shape the
        // produce step can model. heredoc_comsub_produce concatenates
        // each admitted cat's stdin body and nothing else: it cannot
        // honor file operands (GNU cat interleaves operand files with
        // the heredoc in argument order — `cat file <<EOF` prints the
        // file, `cat - file <<EOF` prints body then file) and it
        // cannot honor option flags. Every cat the plan can fetch
        // (the first command and, in the sequence arm, every top-level
        // command) must therefore carry no operands beyond a sole
        // bare `-`, cat's name for the stdin the heredoc supplies.
        // The pipeline arm models at most [cat, sort -u]; a third
        // stage would be silently dropped, so longer pipelines
        // decline too. Declining only costs the shortcut — the real
        // executor produces GNU's output for every declined shape.
        let cat_operands_admissible = |command: &CommandNode| {
            if command
                .words
                .first()
                .and_then(|word| comsub_heredoc_slot(word))
                != Some(ComsubHeredocSlot::Cat)
            {
                return true;
            }
            let operands = &command.words[1..];
            operands.is_empty() || (operands.len() == 1 && operands[0] == "-")
        };
        if !cat_operands_admissible(first)
            || ast
                .commands
                .iter()
                .any(|command| !cat_operands_admissible(command))
        {
            return None;
        }
        if ast
            .commands
            .first()
            .and_then(|command| command.pipeline_command.as_ref())
            .is_some_and(|pipeline| pipeline.stages.len() > 2)
        {
            return None;
        }
        Some(HeredocComsubPlan { ast })
    }

    pub(in crate::executor) fn command_substitution_heredoc_output_mut_typed(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> Option<SubstitutionOutput> {
        let output = self.heredoc_comsub_typed_output(source)?;
        self.last_command_substitution_status.set(Some(0));
        Some(SubstitutionOutput::readback(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
            0,
            context,
        ))
    }

    fn heredoc_comsub_typed_output(&mut self, source: &str) -> Option<String> {
        let site = self.take_comsub_site();
        let plan = self.heredoc_comsub_plan(source, site);
        let result = match &plan {
            // rubash#2681: this shortcut produces a command
            // substitution's captured output without running the real
            // executor, but the substitution is still GNU's forked
            // child (subst.c:7143 command_substitute ->
            // execute_in_subshell) and the admitted commands are
            // external `cat`s — the bodies' expansions (which the
            // typed fetch performs with side effects) belong to that
            // child, so they run inside the fork boundary. Real side
            // effects of substitutions inside the bodies (file writes)
            // are process-level and persist, exactly as in the child.
            Some(plan) => self.with_forked_heredoc_expansion(|executor| {
                heredoc_comsub_produce(plan, &mut |command| {
                    executor.stdin_string_for_command_mut(command)
                })
            }),
            None => None,
        };
        // Decline-only memo (see the field doc on
        // heredoc_admission_declined_source): when this typed attempt
        // declines, the readback retry of the same source inside the
        // same expansion episode skips a second admission parse; a
        // success clears any stale record.
        *self.heredoc_admission_declined_source.borrow_mut() = if result.is_none() {
            Some(heredoc_admission_memo_key(source))
        } else {
            None
        };
        result
    }

    pub(in crate::executor) fn command_substitution_heredoc_output(
        &self,
        source: &str,
    ) -> Option<String> {
        // rubash#4190: take the occurrence mark before the memo check —
        // a memo hit returns without planning, and a mark left set
        // would leak into a later plan of the same element expansion.
        let site = self.take_comsub_site();
        {
            let mut memo = self.heredoc_admission_declined_source.borrow_mut();
            if memo.as_deref() == Some(heredoc_admission_memo_key(source).as_str()) {
                // A typed attempt already declined this exact source in
                // this expansion episode: fall through to the real
                // executor without re-running the admission parse.
                return None;
            }
            // An unrelated heredoc attempt ends the recorded episode.
            *memo = None;
        }
        let Some(plan) = self.heredoc_comsub_plan(source, site) else {
            *self.heredoc_admission_declined_source.borrow_mut() =
                Some(heredoc_admission_memo_key(source));
            return None;
        };
        heredoc_comsub_produce(&plan, &mut |command| self.stdin_string_for_command(command))
    }

    /// Shared byte-read ladder for the two `cat` file-operand comsub
    /// arms (the word-level arm in command_substitution.rs and the
    /// `time` arm in this file): registry first, in the quick-read /
    /// external_cat order (rubash#1917) — synthetic /proc content has
    /// no filesystem file behind the mapped path on Windows, and a
    /// SyntheticLink operand (rubash#1900) resolves through the
    /// registry to its native target (the session cwd answers for
    /// self/cwd). Only the byte SOURCE is shared here: what a failed
    /// or non-UTF-8 read means is each arm's own policy (the word-level
    /// arm diagnoses and sets status 1, rubash#772; the timed arm
    /// silently skips and keeps status 0) and stays in the arms.
    pub(in crate::executor) fn comsub_cat_operand_bytes(
        &self,
        path: &str,
    ) -> std::io::Result<Vec<u8>> {
        if let Some(bytes) = crate::special_paths::synthetic_proc_content(path) {
            Ok(bytes)
        } else if let Some(link) = {
            let (cwd_forms, root_forms) = self.proc_link_forms();
            crate::special_paths::synthetic_link_target(path, Some(&cwd_forms), Some(&root_forms))
        } {
            fs::read(&link.native)
        } else {
            // niubash#177: same operand resolution as the argv funnel —
            // a virtual-root file operand may exist only under its `.exe`
            // spelling on disk.
            // rubash#3268(a): the read itself spends the cwd anchor,
            // in the same shape as the emulated cat's operand read —
            // this ladder runs IN the shell process, so a relative
            // operand escaping a deleted session cwd via `..` died on
            // the joined path string, where GNU's comsub child (a
            // fork sitting in the cwd inode, subst.c:7143
            // command_substitute) reads it fine.
            let native = crate::executor::path::windows_operand_file_path(
                shell_path_to_windows(path, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            );
            let joined = self.session_path(native.clone());
            // rubash#4469: the plain read below would return a WinuxCmd
            // fifo marker's 7 on-disk bytes as the substitution value
            // and strand a writer parked in its own rendezvous open —
            // the issue's `got=$(cat fifo)` face. A marker operand is
            // the read side of the named-pipe rendezvous (the same
            // #1903 bridge the emulated cat's operand serve and the
            // read/mapfile slurps take), blocking until the writer's
            // close like GNU's command substitution reading a fifo.
            #[cfg(windows)]
            if let Some(result) =
                crate::winuxcmd_fifo::slurp_marker_bytes(&joined, &self.shell_state.env_vars)
            {
                return result;
            }
            self.read_session_anchored(&native, &joined)
        }
    }

    /// An fd-0 `cat` operand in a comsub shortcut reads the shared
    /// FUNCTION_STDIN cursor: record the writeback both cat arms owe
    /// (the child drains the stream from the cursor onward) and return
    /// the remaining text.
    pub(in crate::executor) fn comsub_cat_function_stdin_text(&self) -> String {
        let remaining = self.function_stdin_remaining().unwrap_or_default();
        if let Some(text) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
            self.comsub_stdin_writeback
                .set(Some((text.len(), Self::function_stdin_fingerprint(text))));
        }
        remaining
    }

    pub(in crate::executor) fn timed_command_substitution_output(
        &self,
        words: &[String],
    ) -> Option<String> {
        if words.first().map(String::as_str) != Some("time") {
            return None;
        }
        // rubash#1218: posix mode + dash word — not the time keyword;
        // decline the shortcut so the body runs as an ordinary command.
        // The live mode is correct HERE (unlike the node-based sites,
        // rubash#1520): these words were split from the substitution
        // body text at this moment, so this body's parse time is now.
        if posix_time_dash_word(words, self.posix_mode_enabled()) {
            return None;
        }

        // rubash#1548: the operand window follows parse.y
        // special_case_tokens — at most one `-p`, then at most one
        // `--`; a `-p` beyond the window is the timed command's name
        // and must not be skipped (or counted for the report format).
        // Nested `time` words stay transparent, as before. These words
        // were split from the substitution body text, so the reading
        // is value-based. The window's `!` case has no arm here
        // (redundancy R7): this shortcut's only caller sits behind
        // command_substitution_body_is_trivial, whose byte set excludes
        // `!`, so an inverted timed body always takes full execution.
        let mut index = 1;
        let mut posix_format = false;
        let mut seen_opt = false;
        let mut seen_ign = false;
        while let Some(word) = words.get(index).map(String::as_str) {
            match word {
                "time" => index += 1,
                "-p" if !seen_opt && !seen_ign => {
                    seen_opt = true;
                    posix_format = true;
                    index += 1;
                }
                "--" if !seen_ign => {
                    seen_ign = true;
                    posix_format = true;
                    index += 1;
                }
                _ => break,
            }
        }

        let started = time_command_started();
        let output = self.timed_command_substitution_inner(&words[index..])?;
        // &self context: the executor's stderr endpoint needs &mut, so this
        // site keeps the raw stream write. A command substitution binds only
        // stdout — its stderr IS the shell's stderr in practice — so the
        // item-6 posix routing has no observable difference to close here.
        print_time(&self.shell_state.env_vars, posix_format, started);
        let status = self.last_command_substitution_status.get().unwrap_or(0);
        self.last_command_substitution_status.set(Some(status));
        Some(output)
    }

    fn timed_command_substitution_inner(&self, words: &[String]) -> Option<String> {
        // The claim keys are the registry's ComsubTimed projection
        // (rubash#2036 S4), slash forms included; arm bodies and
        // their order are unchanged.
        match words.first().map(|word| comsub_timed_slot(word)) {
            None | Some(Some(ComsubTimedSlot::TrueColon)) => {
                self.last_command_substitution_status.set(Some(0));
                Some(String::new())
            }
            Some(Some(ComsubTimedSlot::False)) => {
                self.last_command_substitution_status.set(Some(1));
                Some(String::new())
            }
            Some(Some(ComsubTimedSlot::Echo)) => {
                let args = words[1..]
                    .iter()
                    .map(|word| self.expand_word(word))
                    .collect::<Vec<_>>();
                self.last_command_substitution_status.set(Some(0));
                Some(echo_command_substitution_output(&args))
            }
            Some(Some(ComsubTimedSlot::Printf)) => {
                let expanded_args = words[1..]
                    .iter()
                    .flat_map(|word| self.expand_command_substitution_arg_values(word))
                    .collect::<Vec<_>>();
                let mut env_vars = self.shell_state.env_vars.clone();
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let status = crate::builtins::printf::execute_with_io(
                    expanded_args.iter().map(String::as_str),
                    &mut env_vars,
                    &mut stdout,
                    &mut stderr,
                )
                .unwrap_or(1);
                self.last_command_substitution_status.set(Some(status));
                Some(
                    bytes_to_shell_text(&stdout)
                        .trim_capture_terminator()
                        .to_string(),
                )
            }
            Some(Some(ComsubTimedSlot::Tty)) => {
                // Only the BARE form consults the stand-down
                // predicate; the slash forms never did (the Tty
                // slot covers all three registered forms).
                if words.first().map(String::as_str) == Some("tty")
                    && self.emulated_external_stands_down("tty")
                {
                    return None;
                }
                let silent = words
                    .iter()
                    .skip(1)
                    .any(|arg| arg == "-s" || arg == "--silent" || arg == "--quiet");
                self.last_command_substitution_status.set(Some(1));
                Some(if silent {
                    String::new()
                } else {
                    "not a tty".to_string()
                })
            }
            Some(Some(ComsubTimedSlot::Cat)) => {
                // When cat does not resolve (PATH unset, rubash#1126; or
                // a set PATH without it, rubash#1545), decline.
                if self.emulated_external_stands_down("cat") {
                    return None;
                }
                // Bare `cat` (or flag/`-` operands) reads fd 0 — the shared
                // FUNCTION_STDIN cursor — which this shortcut cannot model;
                // fall back to real execution (external_cat owns it).
                if words.len() <= 1 || words[1..].iter().any(|word| word.starts_with('-')) {
                    return None;
                }
                let mut output = String::new();
                for word in &words[1..] {
                    let path = self.expand_word(word);
                    // `/dev/fd/N` (N>0) needs the real descriptor table —
                    // full execution owns it. fd 0 is the FUNCTION_STDIN
                    // cursor when that channel exists; without it fd 0 is
                    // the inherited process stdin, which full execution
                    // drains (subst.c:7143).
                    if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&path) {
                        if fd != 0 || !self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
                            return None;
                        }
                        output.push_str(&self.comsub_cat_function_stdin_text());
                        continue;
                    }
                    // Byte source: the ladder shared with the word-level
                    // cat arm (comsub_cat_operand_bytes). This arm's own
                    // semantics are preserved exactly: the bytes must be
                    // valid UTF-8 and a failed read is silently skipped,
                    // status stays 0 — unlike the word-level arm, which
                    // keeps raw bytes as content and diagnoses failures
                    // (that fork is deliberate and stays unfused; see T2
                    // in the redundancy audit).
                    if let Ok(bytes) = self.comsub_cat_operand_bytes(&path) {
                        if let Ok(value) = String::from_utf8(bytes) {
                            output.push_str(&value);
                        }
                    }
                }
                self.last_command_substitution_status.set(Some(0));
                Some(output.trim_capture_terminator().to_string())
            }
            Some(_) => self.run_external_command_substitution(words),
        }
    }
}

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
