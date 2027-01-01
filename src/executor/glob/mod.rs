//! Pathname expansion (globbing) for command words.

use std::hash::BuildHasher;
use std::path::{Path, PathBuf};

use crate::executor::path::{
    anchor_at_session_cwd, shell_directory_entries_in, shell_path_to_windows,
};

mod globstar;
mod matcher;
mod sort;
#[cfg(test)]
mod tests;

use super::{case_pattern_matches, conditional, strmatch};
use crate::executor::markers::CTLESC;
use globstar::{globstar_expand, unmatched_expansion};
use matcher::{
    apply_globignore, globignore_assigned, globignore_patterns, gmatch, skipname,
    synthetic_dot_names, unquoted_glob_pattern_p, DotMode,
};
use sort::globsort_matches;

/// G-02: resolve a logical glob directory to its physical backing path,
/// anchoring relative forms at the session cwd. Before G-02 the relative
/// forms fell through to the process cwd, which the session owned.
fn anchored_physical<S: BuildHasher>(
    dir: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
) -> PathBuf {
    let physical = shell_path_to_windows(dir, env_vars);
    if physical.is_absolute() {
        physical
    } else {
        cwd.join(physical)
    }
}

/// The session cwd for call sites that hold no Executor (completion,
/// declare storage): $PWD is the session cwd's logical display form.
pub(crate) fn env_cwd_path<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> PathBuf {
    if let Some(pwd) = env_vars.get("PWD") {
        let physical = shell_path_to_windows(pwd, env_vars);
        if physical.is_absolute() {
            return physical;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

pub(crate) enum PathnameExpansion {
    Matches(Vec<String>),
    NoMatch,
    Fail(String),
}

/// Re-encode a compound array assignment element token (quotes still
/// inline) into the glob engine's escape model.
///
/// GNU re-parses the element text of `arr=( ... )` with the real parser
/// (arrayfunc.c:574 `parse_string_to_word_list`) and hands the resulting
/// words to pathname expansion via arrayfunc.c:610
/// `expand_words_no_vars` -> subst.c:12602 `glob_expand_word_list`. By then
/// each word has been through expand_word_internal's quote processing: the
/// quote characters themselves are gone (subst.c:11883 `string_extract_
/// single_quoted` / subst.c:11719 `string_extract_double_quoted`) and every
/// character that came from inside a quoted span is CTLESC-protected
/// (subst.c:4773 `quote_string` via the `add_quoted_string` label). Quoting
/// therefore protects only the characters it covers — a quoted segment
/// followed by an unquoted glob still pathname-expands
/// (`arr=("dir"/*.txt)` stores the matches, not the pattern), and the
/// pattern decision at pathexp.c:66 `unquoted_glob_pattern_p` skips the
/// CTLESC-protected characters instead of bailing on the whole word.
///
/// Rubash's compound-assignment tokens reach the globber with the quote
/// characters still inline, so this performs the same reduction: quote
/// characters are dropped, every character of a quoted span is
/// CTLESC-protected (the exact `quote_string` form), and unquoted text —
/// including unquoted backslash escapes, which the engine already treats
/// as hiding the next character — stays verbatim.
///
/// Only the compound-assignment call sites may use this: quote characters
/// in command-substitution output or field-split products are DATA (GNU
/// never re-parses that text), and re-encoding them as operators would
/// corrupt those patterns.
pub(crate) fn compound_element_glob_pattern(token: &str) -> String {
    // Fast path: no quote operators, nothing to re-encode (also keeps
    // tokens whose quote characters are data untouched by construction).
    // The token is still SOURCE text, so the entry contract of the general
    // walk below applies: a literal carrier byte is owner-tagged.
    if !token.contains(['\'', '"']) {
        return crate::lexer::ansi::tag_literal_source_span(token);
    }
    let mut out = String::with_capacity(token.len());
    let mut chars = token.chars().peekable();
    // Mirror the single/double quote state of read_token_word: inside `'`
    // everything is literal; inside `"` a backslash only escapes `"`, `\`,
    // `$`, `` ` `` and newline (subst.c skip_double_quoted), otherwise the
    // backslash itself stays as data.
    while let Some(ch) = chars.next() {
        match ch {
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                let mut body = String::new();
                let mut escaped = false;
                for c in chars.by_ref() {
                    if escaped {
                        body.push('\\');
                        body.push(c);
                        escaped = false;
                        continue;
                    }
                    if c == '\\' {
                        escaped = true;
                        continue;
                    }
                    if c == '\'' {
                        break;
                    }
                    body.push(c);
                }
                if escaped {
                    body.push('\\');
                }
                // `$'...'` bytes are quoted source data too (parse.y:5560-
                // 5575): decode through the lexer owner's ANSI-C table,
                // then CTLESC-protect every decoded character exactly like
                // quote_string (subst.c:4773). Raw-byte and literal-char
                // marker pairs stay paired; they are transport spellings,
                // not two independent pattern characters.
                let decoded = crate::lexer::ansi::decode_ansi_c_quoted(&body);
                let mut decoded_chars = decoded.chars().peekable();
                while let Some(decoded_ch) = decoded_chars.next() {
                    if decoded_ch as u32 == crate::executor::markers::RAW_BYTE_MARKER_ESCAPE
                        || decoded_ch == crate::executor::markers::LITERAL_CHAR_ESCAPE
                    {
                        out.push(decoded_ch);
                        if let Some(payload) = decoded_chars.next() {
                            out.push(payload);
                        }
                        continue;
                    }
                    out.push(crate::executor::markers::CTLESC);
                    out.push(decoded_ch);
                }
            }
            '\'' => {
                for quoted in chars.by_ref() {
                    if quoted == '\'' {
                        break;
                    }
                    out.push(crate::executor::markers::CTLESC);
                    if quoted == crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH {
                        out.push('\\');
                    } else {
                        out.push(quoted);
                    }
                }
            }
            '"' => {
                while let Some(quoted) = chars.next() {
                    if quoted == '"' {
                        break;
                    }
                    if quoted == crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH {
                        // A backslash produced by a quoted expansion inside a
                        // compound array element arrives encoded as
                        // ASSIGN_EXPANSION_BACKSLASH; decode it to a protected
                        // literal backslash for pathname expansion (rubash#5586).
                        out.push(crate::executor::markers::CTLESC);
                        out.push('\\');
                        continue;
                    }
                    if quoted == '\\' && matches!(chars.peek(), Some('"' | '\\' | '$' | '`' | '\n'))
                    {
                        // The escape is consumed by the quote processing;
                        // only the escaped character survives as data.
                        if let Some(escaped) = chars.next() {
                            out.push(crate::executor::markers::CTLESC);
                            out.push(escaped);
                        }
                        continue;
                    }
                    out.push(crate::executor::markers::CTLESC);
                    out.push(quoted);
                }
            }
            // An unquoted backslash keeps both characters in the word at
            // glob time (GNU keeps the pair; quote removal is deferred),
            // and unquoted_glob_pattern_p plus dequote_pathname already
            // treat the pair as a protected literal.
            '\\' => {
                out.push('\\');
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            }
            // Unquoted source text. A literal byte that collides with a
            // transport carrier is data and must reach the engine
            // owner-tagged (rubash#3816): GNU read_token_word puts a
            // CTLESC in front of a raw CTLESC/CTLNUL byte at read time
            // (parse.y:5695-5700 got_character). Bare, the byte reached the
            // engine as the carrier it collides with and quoted the
            // character after it — `[[:al<0x11>pha:]]` matched `x`
            // (rubash#2666).
            _ => crate::lexer::ansi::push_tagged_source_char(&mut out, ch),
        }
    }
    out
}

/// Re-encode a source word as the glob engine's protected pattern when the
/// word is provably literal-only. This is a whitelist (rubash#117): `$` /
/// backtick expansion, brace expansion, tilde expansion, and process
/// substitution all fall back to the expanded word unchanged. For the
/// admitted literal-only shape the raw word is the quoting oracle: quote
/// characters never enter `token.value`, but GNU still CTLESC-protects the
/// characters they covered before pathname expansion (subst.c:4773
/// quote_string; pathexp.c:212 quote_string_for_globbing). Building that
/// pattern here keeps the protection at the glob-entry boundary instead of
/// widening general lexer token values (rubash#4126).
pub(crate) fn source_literal_glob_pattern(raw: &str) -> Option<String> {
    // Fast reject on the same byte class pathname_expand_word uses before
    // its option lookups: without one of these bytes the word is provably
    // not a glob pattern, so the quoting oracle cannot change the result.
    // Non-ASCII UTF-8 bytes never collide with this ASCII set.
    if !raw
        .bytes()
        .any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']' | b'(' | b'+' | b'@' | b'!'))
    {
        return None;
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '$' | '`' => return None,
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' | '{' | '}' | '~' => return None,
            '$' => {
                if chars.get(index + 1) != Some(&'\'') {
                    return None;
                }
                index += 2;
                let mut escaped = false;
                let mut closed = false;
                while index < chars.len() {
                    let c = chars[index];
                    index += 1;
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '\'' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return None;
                }
                continue;
            }
            '<' | '>' if chars.get(index + 1) == Some(&'(') => return None,
            _ => {}
        }
        index += 1;
    }
    if in_single || in_double {
        return None;
    }
    Some(compound_element_glob_pattern(raw))
}

/// Check if a shopt option is enabled.
fn shopt_enabled<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
    name: &str,
) -> bool {
    crate::builtins::shopt::option_enabled(env_vars, name)
}

/// Check if a word contains glob or extglob pattern characters.
fn contains_glob_or_extglob(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' || ch == crate::executor::markers::CTLESC {
            index += 2;
            continue;
        }
        if matches!(ch, '*' | '?' | '[') {
            return true;
        }
        if matches!(ch, '@' | '+' | '!') && chars.get(index + 1) == Some(&'(') {
            return true;
        }
        index += 1;
    }
    false
}

/// Expand glob patterns (* ? [...]) in a word against the filesystem.
///
/// Admission mirrors GNU exactly (rubash#832 family): the only pattern test
/// is `unquoted_glob_pattern_p` below, the port of pathexp.c:66 — the same
/// predicate glob_expand_word_list consults (subst.c:12626: "If the word
/// isn't an assignment and contains an unquoted pattern matching character,
/// then glob it"). Quote and brace characters are NOT on that list: once a
/// `'` `"` `{` `}` reaches this function it is expansion OUTPUT data
/// (subst.c:6643 comsub_shouldquote CTLESC-quotes only IFS-special bytes for
/// an unquoted enclosing word, so `echo $(echo "'")*` globs in GNU), and a
/// literal brace survives only when brace expansion did not consume it
/// (`echo {a*` is an unmatched-brace literal word that still globs, GNU
/// subst.c brace expansion runs before pathname expansion and never
/// re-scans output). Genuine quoting suppression rides the CTLESC carrier
/// (markers::CTLESC, handled inside unquoted_glob_pattern_p) and the
/// callers' raw-word suppress_glob flags — never a re-sniff of the expanded
/// text. The former `starts_with('"')/contains('{')` NoMatch shortcuts made
/// globbing depend on word TEXT instead of quoting state: with a matching
/// file in CWD, GNU printed `'y` / `{ab` where rubash kept the literal
/// pattern — a CWD-observable divergence on the #832 face.
/// expw hotspot H4: exact pre-admission for [`pathname_expand_word`]
/// that callers can test before building its arguments (the open-fd
/// list allocates). `false` means `pathname_expand_word` would return
/// `NoMatch` without looking at any option, directory or fd: an empty
/// word, or a word that carries none of the admission bytes and no
/// transport pair whose fold could produce one. A `true` answer only
/// means "run the real pipeline".
pub(crate) fn pathname_word_may_glob(word: &str) -> bool {
    !word.is_empty()
        && (word
            .bytes()
            .any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']' | b'(' | b'+' | b'@' | b'!'))
            || crate::executor::markers::contains_decodable_transport(word))
}

pub(crate) fn pathname_expand_word<S: BuildHasher>(
    word: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
    open_fds: &[u32],
) -> PathnameExpansion {
    pathname_expand_word_gated(word, env_vars, cwd, false, open_fds)
}

/// The `compgen -G` / compspec globpat entry (pcomplete.c
/// gen_globpat_matches, shared by the compgen builtin and completion
/// attempts): GNU hands the pattern straight to glob_filename, so the
/// subst.c word-expansion admission gates in pathname_expand_word do
/// NOT apply (rubash#4272). `set -f` (noglob) is a glob_expand_word_list
/// check, not a glob.c one \u2014 an explicit -G request globs under noglob
/// too. A pattern without unquoted metacharacters still runs the
/// machinery: glob_vector's stat fast path (glob.c:695-752) returns its
/// dequoted text when the named file exists, glob_filename's
/// only_filename branch returns a trailing-slash word verbatim, and an
/// empty pattern yields glob_vector's one empty name (glob.c:669-691).
/// nullglob/failglob remain word-list policies \u2014 glob_filename knows
/// neither, and both compgen call sites consume only Matches, so the
/// Fail/NoMatch distinction never surfaces there.
pub(crate) fn compgen_globpat_expand_word<S: BuildHasher>(
    word: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
    open_fds: &[u32],
) -> PathnameExpansion {
    pathname_expand_word_gated(word, env_vars, cwd, true, open_fds)
}

// pathexp.c:212 quote_string_for_globbing, lines 364-390: a raw
// backslash before CTLESC quotes the backslash generated for the next
// glob character. Our matcher understands either quote byte on its own,
// but treating the second byte as literal CTLESC would match a control
// character instead of a backslash. Do this *after* the shell pattern
// check and skip paired quotes so an already quoted backslash stays data.
fn filename_quotes(word: &str) -> std::borrow::Cow<'_, str> {
    if !word.contains(CTLESC) || !word.contains('\\') {
        return std::borrow::Cow::Borrowed(word);
    }
    let mut chars = word.chars().peekable();
    let mut out = String::with_capacity(word.len());
    while let Some(c) = chars.next() {
        out.push(c);
        if c != '\\' && c != CTLESC {
            continue;
        }
        let Some(next) = chars.next() else { break };
        if c != '\\' || next != CTLESC {
            out.push(next);
            continue;
        }
        // glob_char_p and glob_quote_char (pathexp.c:164-196).
        let mut rest = chars.clone();
        match rest.next() {
            Some('+' | '@') if rest.next() == Some('(') => out.push('\\'),
            Some(
                '(' | '|' | ')' | '!' | '^' | '-' | '.' | ':' | '=' | '*' | '[' | ']' | '?' | '\\'
                | '%' | '#',
            ) => out.push('\\'),
            Some(_) => out.push(chars.next().unwrap()),
            None => out.push(CTLESC),
        }
    }
    std::borrow::Cow::Owned(out)
}

fn pathname_expand_word_gated<S: BuildHasher>(
    word: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
    for_compgen: bool,
    open_fds: &[u32],
) -> PathnameExpansion {
    if word.is_empty() && !for_compgen {
        return PathnameExpansion::NoMatch;
    }
    // The pattern's literal segments are filename text: fold a
    // stored E400 pair to the raw char so matching compares against
    // the real readdir names (rubash#3076). A raw-byte pair whose byte
    // is a transport carrier is NOT folded to the bare char — it becomes
    // the matcher's byte char (fold_glob_pattern_transport), because the
    // engine reads a bare CTLESC as "quote the next character" and GNU's
    // engine never meets that byte unprotected (rubash#2666). A NoMatch
    // outcome keeps the CALLER's word, whose own boundary folds apply
    // downstream.
    // expw hotspot H4: fold only when a transport pair is present —
    // fold_glob_pattern_transport returns `text.to_string()` otherwise, a
    // per-word copy for nothing.
    let folded_word: std::borrow::Cow<'_, str> =
        if crate::executor::markers::contains_decodable_transport(word) {
            std::borrow::Cow::Owned(
                crate::executor::substitution_metadata::fold_glob_pattern_transport(word),
            )
        } else {
            std::borrow::Cow::Borrowed(word)
        };
    let word: &str = &folded_word;
    // Whitelist admission (rubash#117 discipline): `unquoted_glob_pattern_p`
    // below only reports a pattern when the word holds an unquoted glob
    // metacharacter, and every one of its true arms needs one of these
    // bytes present (`?*`, `[`, extglob `+@!` before `(` — the `]` arm
    // needs a preceding `[`). Without any of them the word is provably
    // pattern-free under every option combination (noglob/nullglob/
    // failglob only matter for real patterns), so skip the seven option
    // lookups + the quote-aware scan. A present byte runs the full
    // pipeline unchanged.
    // The compgen entry skips this admission and the noglob gate below:
    // a pattern-free word is precisely what glob_filename's stat fast
    // path exists for, so it must reach the machinery (rubash#4272).
    if !for_compgen
        && !word
            .bytes()
            .any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']' | b'(' | b'+' | b'@' | b'!'))
    {
        return PathnameExpansion::NoMatch;
    }
    if !for_compgen && crate::builtins::set::shell_option_enabled(env_vars, "noglob") {
        return PathnameExpansion::NoMatch;
    }

    let nullglob = shopt_enabled(env_vars, "nullglob");
    let failglob = shopt_enabled(env_vars, "failglob");
    let dotglob = shopt_enabled(env_vars, "dotglob");
    let globskipdots = shopt_enabled(env_vars, "globskipdots");
    let nocaseglob = shopt_enabled(env_vars, "nocaseglob");
    let globstar = shopt_enabled(env_vars, "globstar");
    let extglob = shopt_enabled(env_vars, "extglob");

    // Shell-side pattern check (pathexp.c unquoted_glob_pattern_p): a word
    // whose only bracket-like text is invalid (an unquoted `/` inside a
    // bracket, an unclosed bracket) is a literal word, not a pattern, so
    // nullglob must not swallow it (glob7.tests). The compgen entry skips
    // this whole-word check too: glob.c admits per component
    // (glob_pattern_p inside glob_vector / glob_filename), where such
    // text falls to the stat fast path and returns only when the literal
    // file exists \u2014 glob.c's own outcome for it (rubash#4272).
    if !for_compgen && !unquoted_glob_pattern_p(word, extglob) {
        return PathnameExpansion::NoMatch;
    }

    let quoted = filename_quotes(word);
    let word = quoted.as_ref();

    // GNU glob (glob.c glob_filename / pathexp.c): globstar recursion is
    // a property of a WHOLE path segment — a `**` that is only part of a
    // segment (`**.txt`, `a**`, `sub**/x`) is exactly equivalent to `*`
    // and must take the ordinary segment engines below, whose matchers
    // already treat consecutive stars as one. Routing every `**`-
    // containing word into the textual globstar splitter passed those
    // words through literally or misread them as recursive
    // (rubash#1466).
    if word.contains("**") && globstar && word.split('/').any(|segment| segment == "**") {
        return globstar_expand(
            word,
            nullglob,
            failglob,
            nocaseglob,
            dotglob,
            globskipdots,
            env_vars,
            cwd,
        );
    }

    if word.contains('/') {
        return pathname_expand_segments(
            word,
            nullglob,
            failglob,
            nocaseglob,
            dotglob,
            globskipdots,
            extglob,
            env_vars,
            cwd,
            open_fds,
        );
    }

    // No `/`: the whole word is a component matched against "." — the same
    // glob_vector path glob_filename takes for a slash-free word.
    // Assigning GLOBIGNORE also makes dotfiles matchable (bash variables.c
    // setup_glob_ignore clears noglob_dot_filenames).
    let dot_mode = if dotglob || globignore_assigned(env_vars) {
        DotMode::DotDot
    } else {
        DotMode::Period
    };
    let matches = glob_vector_expand(
        word,
        ".",
        nocaseglob,
        extglob,
        dot_mode,
        globskipdots,
        env_vars,
        cwd,
        open_fds,
    );
    let matches = apply_globignore(matches, env_vars);
    if matches.is_empty() {
        return unmatched_expansion(word, nullglob, failglob);
    }
    PathnameExpansion::Matches(matches)
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn pathname_expand_segments<S: BuildHasher>(
    word: &str,
    nullglob: bool,
    failglob: bool,
    nocaseglob: bool,
    dotglob: bool,
    globskipdots: bool,
    extglob: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
    open_fds: &[u32],
) -> PathnameExpansion {
    // Assigning GLOBIGNORE also makes dotfiles matchable (bash variables.c
    // setup_glob_ignore clears noglob_dot_filenames).
    let dot_mode = if dotglob || globignore_assigned(env_vars) {
        DotMode::DotDot
    } else {
        DotMode::Period
    };
    let matches = glob_filename_expand(
        word,
        nocaseglob,
        extglob,
        dot_mode,
        globskipdots,
        env_vars,
        cwd,
        open_fds,
    );
    let matches = apply_globignore(matches, env_vars);
    if matches.is_empty() {
        return unmatched_expansion(word, nullglob, failglob);
    }
    PathnameExpansion::Matches(matches)
}

/// Port of glob.c glob_filename (glob.c:1120-1535) for non-globstar words:
/// split the pattern at the LAST unquoted `/` (glob_dirscan semantics), glob
/// the directory part (recursing when it holds unquoted wildcards), then match
/// the filename tail inside each directory found.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn glob_filename_expand<S: BuildHasher>(
    pattern: &str,
    nocaseglob: bool,
    extglob: bool,
    dot_mode: DotMode,
    globskipdots: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
    open_fds: &[u32],
) -> Vec<String> {
    let (directory, filename) = split_last_unquoted_slash(pattern);

    // glob.c:1179: when the directory part carries unquoted wildcards, glob
    // it first and match the tail inside every directory found.
    if !directory.is_empty() && unquoted_glob_pattern_p(directory, extglob) {
        // glob.c:1239 strips the final `/` (quoted or not) before recursing.
        let d = match directory.strip_suffix('/') {
            Some(stripped) => stripped,
            None => directory,
        };
        let dirs = glob_filename_expand(
            d,
            nocaseglob,
            extglob,
            dot_mode,
            globskipdots,
            env_vars,
            cwd,
            open_fds,
        );
        let mut out = Vec::new();
        for dname in dirs {
            if filename.is_empty() {
                // glob.c:1287-1289: scan even on a NULL filename, so `b*/`
                // yields only directories, with the `/` re-added by
                // glob_dir_to_array. rubash#1917 A3: a synthetic /proc
                // directory (a live pid dir) is a directory for this
                // check even though nothing physical backs it.
                if anchored_physical(&dname, env_vars, cwd).is_dir()
                    || crate::special_paths::synthetic_proc_dir_entries_with_fds(&dname, open_fds)
                        .is_some()
                {
                    // glob_dir_to_array adds the `/` only when the
                    // directory lacks one (`*//` globs `*/` first).
                    out.push(join_dir_to_name(&dname, ""));
                }
            } else {
                for name in glob_vector_expand(
                    filename,
                    &dname,
                    nocaseglob,
                    extglob,
                    dot_mode,
                    globskipdots,
                    env_vars,
                    cwd,
                    open_fds,
                ) {
                    out.push(join_dir_to_name(&dname, &name));
                }
            }
        }
        return out;
    }

    if filename.is_empty() {
        // glob.c:1432-1480 only_filename: the word ends in `/` and the
        // directory part has no unquoted wildcards; the directory name is
        // returned verbatim (the hasglob==2 dequote branch is dead code in
        // bash 5.3: glob_pattern_p never returns 2).
        return vec![directory.to_string()];
    }

    // glob.c:1482-1535: the directory part is glob-free; dequote it for the
    // scan and use the dequoted form as the output prefix.
    let scan_dir = if directory.is_empty() {
        ".".to_string()
    } else {
        dequote_pathname(directory)
    };
    let names = glob_vector_expand(
        filename,
        &scan_dir,
        nocaseglob,
        extglob,
        dot_mode,
        globskipdots,
        env_vars,
        cwd,
        open_fds,
    );
    if directory.is_empty() {
        return names;
    }
    names
        .into_iter()
        .map(|name| join_dir_to_name(&scan_dir, &name))
        .collect()
}

/// Port of glob.c glob_vector (glob.c:640-930) for one directory: either the
/// stat fast path for a glob-free tail, or the skipname-filtered scan with the
/// component matcher and the per-directory GLOBSORT application.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn glob_vector_expand<S: BuildHasher>(
    pattern: &str,
    dir: &str,
    nocaseglob: bool,
    extglob: bool,
    dot_mode: DotMode,
    globskipdots: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
    open_fds: &[u32],
) -> Vec<String> {
    // G-02: every physical access anchors at the session cwd; `dir` keeps
    // its logical form for result construction only.
    let dir_physical = anchored_physical(dir, env_vars, cwd);
    // rubash#1917 A3: a synthetic /proc directory has no physical
    // backing; its entries come from the registry's one enumeration
    // source. Asked once here, the answer serves all three branches
    // below (directory probe, stat fast path, scan). niubash#1147: the
    // fd-fed face — the shell's own fd directory enumerates the
    // caller-fed live fd numbers through the same source.
    let proc_entries = crate::special_paths::synthetic_proc_dir_entries_with_fds(dir, open_fds);
    // glob.c:669-691: an empty pattern just requires DIR to be a directory
    // and yields one empty name (glob_dir_to_array re-attaches the slash).
    if pattern.is_empty() {
        return if dir_physical.is_dir() || proc_entries.is_some() {
            vec![String::new()]
        } else {
            Vec::new()
        };
    }
    // glob.c:695-752: a tail without unquoted wildcards (glob_loop.c
    // glob_pattern_p == 0) skips the directory scan and stats DIR/PAT,
    // returning the dequoted name on success.
    if !glob_pattern_p_component(pattern) {
        let npat = dequote_pathname(pattern);
        // glob.c:703-712: the stat path joins DIR and the dequoted tail
        // (the physical join is the anchored equivalent).
        if dir_physical.join(&npat).exists() {
            return vec![npat];
        }
        // rubash#1917 A3: inside a synthetic /proc directory the joined
        // name may itself be synthetic (a content file, a link entry,
        // or a live pid directory) with nothing physical to stat.
        if proc_entries.is_some() {
            let joined = join_dir_to_name(dir, &npat);
            // niubash#1147: membership in the enumerated names is the
            // direct truth for a child of an enumerated directory —
            // the fd directory's leaves are none of the three classes
            // below (no content, no link entry, no sub-directory), so
            // without this arm a literal `/proc/self/fd/0` tail missed
            // even while the scan branch enumerated it.
            if proc_entries
                .as_ref()
                .is_some_and(|names| names.iter().any(|name| name == &npat))
                || crate::special_paths::synthetic_proc_content(&joined).is_some()
                || crate::special_paths::is_synthetic_link_path(&joined)
                || crate::special_paths::synthetic_proc_dir_entries(&joined).is_some()
            {
                return vec![npat];
            }
        }
        return Vec::new();
    }
    let entry_names: Vec<String> = match &proc_entries {
        Some(names) => names.clone(),
        None => match shell_directory_entries_in(&dir_physical) {
            Ok(entries) => entries.into_iter().map(|entry| entry.name).collect(),
            Err(_) => return Vec::new(),
        },
    };
    // rubash#1533: in a byte locale glob matching is byte-wise (glob.c
    // matches the compiled pattern against raw dirent bytes), so stage
    // both sides as byte units whenever the locale is not UTF-8; the
    // split is the identity on ASCII and on the carrier plane.
    let byte_locale = !crate::locale::is_utf8();
    let pattern_chars: Vec<char> = if byte_locale {
        super::conditional::pattern::split_text_chars_into_byte_units(pattern.chars().collect())
    } else {
        pattern.chars().collect()
    };
    let mut names = Vec::new();
    // With globskipdots off, `.` and `..` come back from readdir and the
    // dot-filter/matcher decide whether they match (glob10.sub).
    if !globskipdots && !skipname(&pattern_chars, ".", dot_mode, globskipdots) {
        names.push(".".to_string());
        names.push("..".to_string());
    }
    names.extend(entry_names);
    // GNU glob.c:641 glob_vector matches every dirent against the same
    // compiled byte-domain pattern; decode each candidate into one reused
    // scratch buffer instead of a fresh Vec<char> per file (no per-file
    // staging allocation, same class as the #281 Vec<char> removal).
    let mut scratch: Vec<char> = Vec::new();
    let mut matches: Vec<String> = names
        .into_iter()
        .filter(|name| {
            scratch.clear();
            if byte_locale {
                scratch.extend(
                    super::conditional::pattern::split_text_chars_into_byte_units(
                        name.chars().collect(),
                    ),
                );
            } else {
                scratch.extend(name.chars());
            }
            !skipname(&pattern_chars, name, dot_mode, globskipdots)
                && component_matches(&pattern_chars, &scratch, nocaseglob, extglob, dot_mode)
        })
        .collect();
    globsort_matches(&mut matches, env_vars);
    matches
}

/// glob_loop.c INTERNAL_GLOB_PATTERN_P (glob.c's internal pattern test for a
/// single component): wildcards, a completed bracket expression, or an
/// extglob operator followed by `(` make a pattern. Note there is no slash
/// handling and no extglob flag check here, matching bash 5.3.
pub(crate) fn glob_pattern_p_component(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    let mut bopen = 0usize;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '?' | '*' => return true,
            '[' => bopen += 1,
            ']' => {
                if bopen > 0 {
                    return true;
                }
            }
            '+' | '@' | '!' => {
                if chars.get(i) == Some(&'(') {
                    return true;
                }
            }
            '\\' | CTLESC => {
                if i >= chars.len() {
                    return false;
                }
                i += 1;
            }
            _ => {}
        }
    }
    false
}

/// Split at the LAST `/` (glob.c:1136 `strrchr (pathname, '/')`): the split
/// is quoting-blind — a `\/` or CTLESC-quoted slash still separates the
/// directory part from the filename (`a\/b*` globs directory `a` for `b*`).
/// glob_dirscan additionally skips extglob `x(...)` spans when extended_glob
/// is set; that nuance is handled by the extglob paths, not here. The
/// directory part keeps its trailing slash.
fn split_last_unquoted_slash(pattern: &str) -> (&str, &str) {
    match pattern.rfind('/') {
        Some(offset) => {
            let slash_end = offset + '/'.len_utf8();
            (&pattern[..slash_end], &pattern[slash_end..])
        }
        None => ("", pattern),
    }
}

/// glob.c udequote_pathname (glob.c:429-448) extended to rubash's CTLESC
/// marker: a backslash or CTLESC quoting any character reduces to that
/// character.
fn dequote_pathname(pathname: &str) -> String {
    let mut output = String::new();
    let mut chars = pathname.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some(next) => output.push(next),
                None => output.push('\\'),
            },
            CTLESC => {
                if let Some(next) = chars.next() {
                    output.push(next);
                }
            }
            _ => output.push(ch),
        }
    }
    output
}

/// glob.c glob_dir_to_array (glob.c:1030-1101) name joining: an empty
/// directory passes names through; otherwise a `/` is added unless DIR
/// already ends with one.
fn join_dir_to_name(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_string();
    }
    if dir.ends_with('/') {
        format!("{}{}", dir, name)
    } else {
        format!("{}/{}", dir, name)
    }
}

fn join_path_segment(prefix: &str, segment: &str) -> String {
    if prefix.is_empty() {
        segment.to_string()
    } else if prefix == "/" {
        format!("/{segment}")
    } else {
        format!("{prefix}/{segment}")
    }
}

/// Match one pathname component with the GNU strmatch engine, including the
/// leading-dot rules (FNM_PERIOD/FNM_DOTDOT) and the directory-scan dot
/// filter already applied by the caller via skipname().
fn component_matches(
    pattern: &[char],
    name: &[char],
    nocaseglob: bool,
    extglob: bool,
    dot_mode: DotMode,
) -> bool {
    // Bash's CTLESC marker (0x81) in a filename is an indivisible literal for
    // pathname expansion; wildcards never consume it (see
    // pathname_pattern_matches).
    if cfg!(windows)
        && name.contains(&'\u{81}')
        && contains_glob_or_extglob(&pattern.iter().collect::<String>())
    {
        return false;
    }
    gmatch(pattern, 0, name, 0, extglob, dot_mode, nocaseglob)
}

fn case_pattern_matches_nocase(pattern: &str, word: &str) -> bool {
    // rubash#1533: in a byte locale GNU's FNM_CASEFOLD folds per byte
    // (ASCII only); a Unicode fold would equate é with É, which are
    // different byte strings there.
    if !crate::locale::is_utf8() {
        let pattern_lower = pattern.to_ascii_lowercase();
        let word_lower = word.to_ascii_lowercase();
        return super::case_pattern_matches(&pattern_lower, &word_lower);
    }
    let pattern_lower = pattern.to_lowercase();
    let word_lower = word.to_lowercase();
    super::case_pattern_matches(&pattern_lower, &word_lower)
}
