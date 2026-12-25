use crate::executor::*;

/// rubash#2332: one span slot of the FN/ROOT span codecs — `0`
/// encodes None, any other value is the line itself.
fn parse_span_slot(text: &str) -> Option<Option<usize>> {
    match text.parse::<usize>() {
        Ok(0) => Some(None),
        Ok(line) => Some(Some(line)),
        Err(_) => None,
    }
}

/// rubash#2332: parse a comma-joined
/// `line.end_line.logical_line.first_word_end_line` list (the
/// encoding both span carriers share; the fourth field is
/// rubash#3054). Returns None when any entry is malformed — a span
/// that cannot be parsed must never reach a re-seed. The empty
/// string is an empty vector. A three-field entry is the pre-#3054
/// form and reads with no first-element stamp; parent and child are
/// the same binary, so it can only arrive from a hand-built stamp,
/// never from a live transport.
pub(in crate::executor) fn parse_line_spans(
    text: &str,
) -> Option<Vec<crate::parser::CommandLineSpan>> {
    let mut spans = Vec::new();
    if !text.is_empty() {
        for entry in text.split(',') {
            let fields: Vec<&str> = entry.split('.').collect();
            if fields.len() != 3 && fields.len() != 4 {
                return None;
            }
            let first_word_end_line = if fields.len() == 4 {
                parse_span_slot(fields[3])
            } else {
                Some(None)
            };
            match (
                parse_span_slot(fields[0]),
                parse_span_slot(fields[1]),
                parse_span_slot(fields[2]),
                first_word_end_line,
            ) {
                (Some(line), Some(end_line), Some(logical_line), Some(first_word_end_line)) => {
                    spans.push(crate::parser::CommandLineSpan {
                        line,
                        end_line,
                        logical_line,
                        first_word_end_line,
                    });
                }
                _ => return None,
            }
        }
    }
    Some(spans)
}

/// rubash#2332: format spans in the list encoding parse_line_spans
/// reads (None renders as 0).
pub(in crate::executor) fn format_line_spans(spans: &[crate::parser::CommandLineSpan]) -> String {
    spans
        .iter()
        .map(|span| {
            format!(
                "{}.{}.{}.{}",
                span.line.unwrap_or(0),
                span.end_line.unwrap_or(0),
                span.logical_line.unwrap_or(0),
                span.first_word_end_line.unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// rubash#2202: decode a __RUBASH_FORK_FN_SPANS stamp value into the
/// per-function span map the child's definition path consumes
/// (init.rs). Malformed entries are dropped individually — a span
/// that cannot be parsed must never reach the re-seed.
pub(in crate::executor) fn decode_function_line_spans(
    value: &str,
) -> std::collections::HashMap<String, Vec<crate::parser::CommandLineSpan>> {
    let mut map = std::collections::HashMap::new();
    for entry in array_values(value) {
        let Some((name, nodes)) = entry.split_once('=') else {
            continue;
        };
        if let Some(spans) = parse_line_spans(nodes) {
            map.insert(name.to_string(), spans);
        }
    }
    map
}

/// rubash#2332: encode a __RUBASH_FORK_ROOT_SPANS stamp value —
/// element 0 is the count of prelude function-definition commands
/// ahead of the body in the child's `-c` source, element 1 the root
/// body's span list.
pub(in crate::executor) fn encode_root_line_spans(
    prelude_defs: usize,
    spans: &[crate::parser::CommandLineSpan],
) -> String {
    format_indexed_array_values(vec![prelude_defs.to_string(), format_line_spans(spans)])
}

/// rubash#2332: decode a __RUBASH_FORK_ROOT_SPANS stamp value into
/// (prelude definition count, root span vector). Any malformation
/// drops the whole stamp: the root body is one unit, and a partially
/// decoded span vector would misalign every command after the gap.
pub(in crate::executor) fn decode_root_line_spans(
    value: &str,
) -> Option<(usize, Vec<crate::parser::CommandLineSpan>)> {
    let values = array_values(value);
    let prelude_defs: usize = values.first()?.parse().ok()?;
    let spans = parse_line_spans(values.get(1)?)?;
    Some((prelude_defs, spans))
}

/// The parent-source line of the first command that will execute from
/// `cmd`'s transported text: descend through subshell / brace-group /
/// pipeline / list / wrapper nodes to the first leaf. The respawn
/// line seed must name where the child's body text starts — GNU's
/// forked child reports each body command's own line, and the
/// serialized body collapses onto the seed line, so the seed is the
/// first leaf's line (compound nodes' own `line` is their closing
/// line, which mis-seeded async subshells by the body's height).
pub(in crate::executor) fn first_leaf_command_line(cmd: &CommandNode) -> Option<usize> {
    if let Some(subshell) = &cmd.subshell_command {
        if let Some(first) = subshell.body.first() {
            return first_leaf_command_line(first);
        }
    }
    if let Some(group) = &cmd.brace_group {
        if let Some(first) = group.body.first() {
            return first_leaf_command_line(first);
        }
    }
    if let Some(pipeline) = &cmd.pipeline_command {
        if let Some(first) = pipeline.stages.first() {
            return first_leaf_command_line(first);
        }
    }
    if let Some(list) = &cmd.and_or_list {
        if let Some(first) = list.commands.first() {
            return first_leaf_command_line(first);
        }
    }
    if let Some(background) = &cmd.background_command {
        return first_leaf_command_line(&background.command);
    }
    if let Some(time) = &cmd.time_command {
        return first_leaf_command_line(&time.command);
    }
    if let Some(inverted) = &cmd.inverted_command {
        return first_leaf_command_line(&inverted.command);
    }
    cmd.line
}

/// niubash#362: true when a respawned async `&` child's `-c`
/// payload is too large to ride the OS command line / a single argv entry.
///
/// Windows caps the whole `CreateProcessW` lpCommandLine at 32767 UTF-16
/// units, so measure the exact encoded length (program + `-c` + script).
/// Unix caps one execve argument at MAX_ARG_STRLEN (32 pages * 4096 =
/// 131072 bytes), so compare the raw byte length. Either way the caller
/// switches to the temp-file transport (__RUBASH_CMD_FILE).
#[cfg(windows)]
pub(in crate::executor) fn respawn_source_needs_file(exe: &std::path::Path, source: &str) -> bool {
    const CMDLINE_LIMIT: usize = 32_767;
    // Headroom for the exe path, the "-c " separator and quoting growth.
    const HEADROOM: usize = 256;
    let args = ["-c".to_string(), source.to_string()];
    crate::fd::encoded_command_line_len(exe, &args) + HEADROOM > CMDLINE_LIMIT
}

#[cfg(unix)]
pub(in crate::executor) fn respawn_source_needs_file(_exe: &std::path::Path, source: &str) -> bool {
    const ARG_STRLEN_LIMIT: usize = 131_072;
    const HEADROOM: usize = 256;
    source.len() + HEADROOM > ARG_STRLEN_LIMIT
}

#[cfg(not(any(unix, windows)))]
pub(in crate::executor) fn respawn_source_needs_file(
    _exe: &std::path::Path,
    _source: &str,
) -> bool {
    false
}

/// `CARGO_BIN_EXE_rubash` is trustworthy only when it names a real
/// engine binary: `cargo test --lib` and `cargo nextest` export the
/// lib-test binary itself under that name, and every cargo test
/// artifact lands in `target/<profile>/deps` while the engine bin sits
/// directly under the profile dir. A `-c` respawn pointed at the test
/// binary prints `error: Unrecognized option: 'c'` and drops its body
/// (rubash#2875), so reject env values inside a `deps` dir — or missing
/// on disk — and let the current-exe helper take over.
pub(crate) fn test_rubash_binary_from_env() -> Option<std::path::PathBuf> {
    let candidate = std::path::PathBuf::from(std::env::var_os("CARGO_BIN_EXE_rubash")?);
    let parent = candidate.parent()?;
    if candidate.is_file() && parent.file_name().and_then(|name| name.to_str()) != Some("deps") {
        Some(candidate)
    } else {
        None
    }
}

/// rubash#3292: resolve the real rubash binary for a procsub /
/// background / coproc child spawned from a test binary. Cargo only
/// builds the bin (and sets `CARGO_BIN_EXE_rubash`) for full `cargo
/// test` runs; a lib-only run (`cargo test --lib`) on a fresh target
/// has neither, and the spawn chain would otherwise fall back to the
/// lib-test binary itself, which rejects `-c` (`Unrecognized option:
/// 'c'`, issue2875). Search, in order, the profile dir the test
/// binary lives under, the `CARGO_TARGET_DIR` target dir
/// (debug/release), the release sibling of the test binary's profile
/// dir, and the debug/release profile dirs under each ancestor of the
/// test binary (nested/workspace layouts). Only a file literally
/// named `rubash[.exe]` counts — a test binary is `rubash-<hash>`
/// under `deps/` or `build/<pkg>/<fingerprint>/out/` and never
/// matches. Production behaviour is unchanged: the test-layout gate
/// still returns `None` outside a test binary, so a real shell keeps
/// falling back to `current_exe()`.
pub(crate) fn test_rubash_binary_from_current_exe() -> Option<std::path::PathBuf> {
    let current = std::env::current_exe().ok()?;
    let dir = current.parent()?;
    // Test-binary layouts: `deps/` on the classic build dir, and
    // `build/<pkg>/<fingerprint>/out/` on the current cargo build-dir
    // layout (the unit-test binary for a package with a build script is
    // placed inside the package's own out dir).
    let dir_name = dir.file_name().and_then(|name| name.to_str());
    if dir_name != Some("deps") && dir_name != Some("out") {
        return None;
    }
    let binary_name = if cfg!(windows) {
        "rubash.exe"
    } else {
        "rubash"
    };
    let mut profile_dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(debug_dir) = dir.parent() {
        profile_dirs.push(debug_dir.to_path_buf());
        if let Some(target_dir) = debug_dir.parent() {
            profile_dirs.push(target_dir.join("release"));
        }
    }
    if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR").map(std::path::PathBuf::from) {
        profile_dirs.push(target_dir.join("debug"));
        profile_dirs.push(target_dir.join("release"));
    }
    let mut ancestor = current.parent();
    let mut depth = 0usize;
    while let Some(dir) = ancestor {
        if depth >= 8 {
            break;
        }
        profile_dirs.push(dir.join("debug"));
        profile_dirs.push(dir.join("release"));
        ancestor = dir.parent();
        depth += 1;
    }
    profile_dirs
        .into_iter()
        .map(|dir| dir.join(binary_name))
        .find(|candidate| candidate.is_file())
}
