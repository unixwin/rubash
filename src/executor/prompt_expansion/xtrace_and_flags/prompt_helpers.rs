use super::super::*;

pub(in crate::executor::prompt_expansion) fn prompt_release_version<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    let version = env_vars
        .get("BASH_VERSION")
        .cloned()
        .unwrap_or_else(bash_version_value);
    version
        .split_once('(')
        .map(|(release, _)| release.to_string())
        .unwrap_or(version)
}

pub(in crate::executor::prompt_expansion) fn prompt_short_version<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    let release = prompt_release_version(env_vars);
    let mut parts = release.split('.');
    match (parts.next(), parts.next()) {
        (Some(major), Some(minor)) => format!("{major}.{minor}"),
        _ => release,
    }
}

/// GNU general.c:942 trim_pathname — with PROMPT_DIRTRIM=N (N > 0), keep
/// any `~' prefix plus the final N directory components and replace the
/// elided middle with `...'. decode_prompt_string applies it to both \w
/// and \W (parse.y:6524, after the tilde collapse at :6519 / the \W
/// basename at :6501-6510). No trim when the variable is unset, empty,
/// non-numeric, or <= 0 (general.c:947-953), when the path has fewer
/// than N separators after the prefix (general.c:967-968), when nothing
/// precedes the kept tail (general.c:984-985), or when the elided span
/// is <= 3 characters (general.c:987-988).
pub(in crate::executor::prompt_expansion) fn prompt_dirtrim<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let Some(value) = env_vars.get("PROMPT_DIRTRIM") else {
        return name.to_string();
    };
    let value = value.trim();
    if value.is_empty() {
        return name.to_string();
    }
    let Ok(skip) = value.parse::<i64>() else {
        return name.to_string();
    };
    if skip <= 0 {
        return name.to_string();
    }
    // Skip a `~' prefix: GNU advances past the first `/' (general.c:956);
    // a name that is only `~' (or `~/') is left alone (general.c:962).
    let beg = match name.starts_with('~') {
        true => match name.find('/') {
            Some(slash) => slash + 1,
            None => return name.to_string(),
        },
        false => 0,
    };
    if beg >= name.len() {
        return name.to_string();
    }
    let body = &name[beg..];
    if (body.matches('/').count() as i64) < skip {
        return name.to_string();
    }
    // Walk back over the final N separators (general.c:975-982): the tail
    // starts at the Nth-from-last `/'.
    let mut remaining = skip;
    let mut tail = None;
    for (index, ch) in body.char_indices().rev() {
        if ch == '/' {
            remaining -= 1;
            if remaining == 0 {
                tail = Some(beg + index);
                break;
            }
        }
    }
    let Some(tail) = tail else {
        return name.to_string();
    };
    if tail == beg || tail - beg <= 3 {
        return name.to_string();
    }
    format!("{}...{}", &name[..beg], &name[tail..])
}

pub(in crate::executor::prompt_expansion) fn prompt_terminal_basename<S: BuildHasher>(
    _env_vars: &HashMap<String, String, S>,
) -> String {
    // GNU parse.y:6598-6607 `case 'l'`: ttyname(fileno(stdin)) basename,
    // else the literal "tty". The TTY/SSH_TTY lookup was wrong (those are
    // not consulted); the name comes from the stdin file descriptor.
    #[cfg(unix)]
    {
        // SAFETY: ttyname returns a static NUL-terminated string or NULL;
        // copied immediately into an owned String.
        let name = unsafe {
            let ptr = libc::ttyname(0);
            if ptr.is_null() {
                None
            } else {
                std::ffi::CStr::from_ptr(ptr)
                    .to_str()
                    .ok()
                    .map(|s| s.to_string())
            }
        };
        match name {
            Some(path) => path
                .rsplit('/')
                .next()
                .filter(|base| !base.is_empty())
                .unwrap_or("tty")
                .to_string(),
            None => "tty".to_string(),
        }
    }
    #[cfg(not(unix))]
    {
        "tty".to_string()
    }
}

pub(in crate::executor::prompt_expansion) fn prompt_dollar<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> char {
    if env_vars.get("EUID").map(String::as_str) == Some("0") {
        '#'
    } else {
        '$'
    }
}

/// Outcome of a prompt `\nnn` escape, mirroring GNU decode_prompt_string:
/// either the escape decoded to a byte value, or the three-byte window was
/// not a valid octal number and the escape stays literal.
pub(in crate::executor::prompt_expansion) enum PromptOctal {
    Value(u32),
    Literal,
}

/// GNU parse.y:6326-6329 copies a three-byte window starting at the first
/// octal digit (NUL-padded when the string ends inside the window) and
/// passes it to read_octal (builtins/common.c:562), which returns -1
/// unless the window's digit run reaches the end of the window. So `\101`
/// decodes and `\7` at end of string decodes, but `\07 `, `\18` and `\70x`
/// stay literal with no digits consumed. Mirror that contract: inspect
/// the window without consuming, and commit the extra digits only when
/// the whole window is octal digits.
pub(in crate::executor::prompt_expansion) fn read_prompt_octal<I>(
    first: char,
    chars: &mut std::iter::Peekable<I>,
) -> PromptOctal
where
    I: Iterator<Item = char> + Clone,
{
    let mut lookahead = chars.clone();
    let mut window = vec![first];
    while window.len() < 3 {
        match lookahead.next() {
            Some(next) => window.push(next),
            None => break,
        }
    }
    if !window.iter().all(|ch| ch.is_digit(8)) {
        return PromptOctal::Literal;
    }
    for _ in 1..window.len() {
        chars.next();
    }
    let text: String = window.iter().collect();
    PromptOctal::Value(u32::from_str_radix(&text, 8).unwrap_or(0))
}

/// Post-expansion transport decode for prompt channels. The template half
/// of a prompt string is decoded inside `decode_prompt_string`, but the
/// expansion pass (parameter expansion, command substitution) runs AFTER
/// it and its results carry control bytes as raw-byte marker pairs
/// (E000+payload) — GNU inserts command-substitution output verbatim
/// (subst.c command_substitute → the prompt string bytes), so a PS0 like
/// `$(printf '\033]3008;…\033\\')` must reach the terminal as real ESC
/// bytes, not U+E000/U+E01C PUA pairs that render as `]3008;…` text.
/// The same pass carries typed registry-zone chars from stored values as
/// E400 literal-char pairs (markers::push_literal_char): a stored
/// `$'\uE314'` reaches the expansion result as E400+E314, and GNU renders
/// the raw char (parse.y:6689 inserts the stored value verbatim), so the
/// E400 pair must fold here too. The gate therefore opens on EITHER
/// transport family — gating on the raw-byte marker alone left the E400
/// pair unfolded whenever no unrelated raw-byte pair happened to be
/// present in the same prompt (rubash#3038).
pub(in crate::executor) fn decode_prompt_transport(text: &str) -> String {
    if !crate::executor::markers::contains_decodable_transport(text) {
        return text.to_string();
    }
    let decoded = crate::executor::substitution_metadata::decode_raw_byte_markers(text.as_bytes());
    String::from_utf8_lossy(&decoded).into_owned()
}

/// readline display.c:437-463 (expand_prompt): the `\[`/`\]` prompt-ignore
/// markers (RL_PROMPT_START/END_IGNORE, rubash `markers::PROMPT_IGNORE_*`)
/// are width-accounting delimiters only — the displayed prompt is assembled
/// WITHOUT them, so no terminal-bound render path may carry the bytes (nor
/// the literal `\[`/`\]` text they decode from). The render consumers funneled
/// through here (rubash#431) are the piped `-i` driver and the host
/// line-editor channel (`expand_prompt_string{,_mut}`). The `${var@P}`
/// transform deliberately does NOT funnel through here: a script-visible
/// transform result must keep bytes that were literally in the value (GNU
/// exp.right:253), and its `\[`/`\]` handling already lives inside
/// decode_prompt_string's no_line_editing branch. ESC and other real control
/// bytes are untouched by this strip, so cursor-positioning and color
/// geometry survive intact.
pub(in crate::executor) fn strip_prompt_ignore_markers(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            ch != &crate::executor::markers::PROMPT_IGNORE_START
                && ch != &crate::executor::markers::PROMPT_IGNORE_END
        })
        .collect()
}

/// Where one `$-` letter reads its state (see `shell_option_flags`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) enum DashFlagSource {
    /// A `set -o` option: its bit in the cached option bitmap.
    Option(u32),
    /// `i` (flags.c:174 `forced_interactive`).
    ForcedInteractive,
    /// A name that fell out of the option universe — never on. Kept
    /// instead of a panic; `dash_flag_table_resolves_every_letter` pins
    /// that no row resolves here.
    Never,
}

/// GNU flags.c:165-204 shell_flags[] in table order (the `$-` order),
/// each letter with its `set -o` name (`None` for `i`).
const DASH_FLAG_TABLE: [(char, Option<&str>); 21] = [
    ('a', Some("allexport")),
    ('b', Some("notify")),
    ('e', Some("errexit")),
    ('f', Some("noglob")),
    ('h', Some("hashall")),
    ('i', None),
    ('k', Some("keyword")),
    // flags.c:177 `{ 'm', &jobs_m_flag }` in its table slot between
    // `k` and `n`. GNU turns jobs_m_flag on via `set -m` / change_flag
    // (flags.c:216 case 'm') and at startup initialize_job_control ends
    // with `change_flag ('m', job_control ? '-' : '+')` (jobs.c:4869) —
    // dropping the letter when no terminal process group could be
    // taken. The invocation-side drop lives in main.rs
    // apply_startup_job_control.
    ('m', Some("monitor")),
    ('n', Some("noexec")),
    ('p', Some("privileged")),
    ('r', Some("restricted")),
    ('t', Some("onecmd")),
    ('u', Some("nounset")),
    ('v', Some("verbose")),
    ('x', Some("xtrace")),
    ('B', Some("braceexpand")),
    ('C', Some("noclobber")),
    ('E', Some("errtrace")),
    ('H', Some("histexpand")),
    ('P', Some("physical")),
    ('T', Some("functrace")),
];

/// [`DASH_FLAG_TABLE`] with every option name resolved to its bitmap
/// bit, once per process.
pub(in crate::executor) fn dash_flag_sources() -> &'static [(char, DashFlagSource); 21] {
    static SOURCES: std::sync::OnceLock<[(char, DashFlagSource); 21]> = std::sync::OnceLock::new();
    SOURCES.get_or_init(|| {
        DASH_FLAG_TABLE.map(|(flag, option)| {
            let source = match option {
                None => DashFlagSource::ForcedInteractive,
                Some(name) => match crate::builtins::set::shell_option_bit(name) {
                    Some(bit) => DashFlagSource::Option(bit),
                    None => DashFlagSource::Never,
                },
            };
            (flag, source)
        })
    })
}
