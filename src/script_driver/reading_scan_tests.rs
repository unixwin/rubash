//! The group reader's scans resume from line to line; each must answer at
//! every line end exactly what a fresh scan of the whole text answers.

use super::{
    stdin_source_is_function_signature, stdin_source_needs_more_posix, SignatureScan,
    StdinReadScan, WHOLE_TEXT_CALLS,
};
use crate::lexer::{
    heredoc_overflow_line, parse_extended_glob, set_parse_extended_glob,
    subscript_residuals_advance, unclosed_extglob_group_line, ExtglobScan, SubscriptResidualState,
};

/// The reader reads and writes two process-wide values: the extglob parse
/// gate and the here-document overflow line. Under `cargo test` other tests
/// share the process, so a test that drives the reader runs in a re-executed
/// child. True in that child; the parent asserts the child's exit.
fn in_own_process(test: &str) -> bool {
    const CHILD: &str = "RUBASH_READING_SCAN_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let name = format!("script_driver::reading_scan_tests::{test}");
    let output = std::process::Command::new(std::env::current_exe().expect("test exe"))
        .args(["--exact", &name, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("child test process spawns");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{name} in its own process: {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// The stdin reader over `text`: the parked scan and the whole-text
/// function must stop each group at the same line and leave the extglob
/// parse gate alike. `skip` mirrors the lines the reader does not ask about
/// (a declared here-doc is still open).
fn check_stdin_reader(text: &str, posix: bool, skip: usize, label: &str) {
    let entry = parse_extended_glob();
    let mut scan = StdinReadScan::new(posix);
    let mut pending = String::new();
    for (number, line) in text.split_inclusive('\n').enumerate() {
        pending.push_str(line);
        if number % skip != 0 {
            continue;
        }
        let gate = parse_extended_glob();
        let parked = scan.needs_more(&pending, posix);
        let parked_gate = parse_extended_glob();
        set_parse_extended_glob(gate);
        let fresh = stdin_source_needs_more_posix(&pending, posix);
        assert_eq!(
            parked, fresh,
            "stdin reader posix={posix} skip={skip} {label}: {pending:?}"
        );
        assert_eq!(
            parked_gate,
            parse_extended_glob(),
            "gate {label}: {pending:?}"
        );
        if !fresh {
            pending.clear();
        }
    }
    set_parse_extended_glob(entry);
    // More than 16 here-documents park a fatal error for the driver to
    // report; the next text must not see it.
    let _ = heredoc_overflow_line();
}

fn check_lines(text: &str, label: &str) {
    let mut extglob = [ExtglobScan::new(false), ExtglobScan::new(true)];
    let mut signature = SignatureScan::new();
    let mut chars: Vec<char> = Vec::new();
    let mut subscript = SubscriptResidualState::default();
    let mut resume = 0;
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        end += line.len();
        chars.extend(line.chars());
        let prefix = &text[..end];
        for (seed, scan) in [false, true].into_iter().zip(&mut extglob) {
            assert_eq!(
                scan.advance(&chars),
                unclosed_extglob_group_line(prefix, seed),
                "extglob seed={seed} {label}: {prefix:?}"
            );
        }
        signature.push(line);
        assert_eq!(
            signature.is_signature(),
            stdin_source_is_function_signature(prefix),
            "signature {label}: {prefix:?}"
        );
        let park = subscript_residuals_advance(&chars, resume, &mut subscript);
        let open = subscript.is_open();
        match park {
            Some(park) => {
                resume = park.pos;
                subscript = park.snapshot;
            }
            None => resume = chars.len(),
        }
        let mut fresh = SubscriptResidualState::default();
        subscript_residuals_advance(&chars, 0, &mut fresh);
        assert_eq!(open, fresh.is_open(), "subscript {label}: {prefix:?}");
    }
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(&path, out);
        } else if kind.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if [".sh", ".tests", ".sub", ".bash", "bash_completion"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
            {
                out.push(path);
            }
        }
    }
}

/// Windows of each script: from its start and from every function header,
/// which is where the reader begins a group.
fn for_each_script_window(starts_per_file: usize, mut check: impl FnMut(&str, &str)) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect(&root.join("tests"), &mut files);
    collect(&root.join("third_party"), &mut files);
    files.sort();
    let limit = std::env::var("RUBASH_SCAN_CORPUS_LINES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40usize);
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if text.len() > 400_000 {
            continue;
        }
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let mut starts = vec![0];
        starts.extend((1..lines.len()).filter(|&i| lines[i].trim_end().ends_with("() {")));
        starts.truncate(starts_per_file);
        for start in starts {
            let window = lines[start..lines.len().min(start + limit)].concat();
            check(&window, &format!("{}:{}", path.display(), start + 1));
        }
    }
}

#[test]
fn resumed_scans_match_fresh_scans_on_repository_scripts() {
    for_each_script_window(12, check_lines);
}

#[test]
fn stdin_reader_stops_where_the_whole_text_function_does_on_repository_scripts() {
    if !in_own_process(
        "stdin_reader_stops_where_the_whole_text_function_does_on_repository_scripts",
    ) {
        return;
    }
    for_each_script_window(2, |window, label| {
        check_stdin_reader(window, false, 1, label);
    });
}

/// A group that flips the extglob gate takes the whole-text function; the
/// groups after it must not.
#[test]
fn a_group_after_an_extglob_toggle_is_resumed_again() {
    if !in_own_process("a_group_after_an_extglob_toggle_is_resumed_again") {
        return;
    }
    let entry = parse_extended_glob();
    for executed in [true, false] {
        set_parse_extended_glob(false);
        let mut scan = StdinReadScan::new(false);
        let first = "shopt -s extglob\n";
        assert!(!scan.needs_more(first, false));
        set_parse_extended_glob(executed);
        WHOLE_TEXT_CALLS.with(|calls| calls.set(0));
        let mut pending = String::from("f() {\n");
        assert!(scan.needs_more(&pending, false));
        for number in 0..50 {
            pending.push_str(&format!("x{number}=1\n"));
            assert!(scan.needs_more(&pending, false));
        }
        pending.push_str("}\n");
        assert!(!scan.needs_more(&pending, false));
        assert_eq!(
            WHOLE_TEXT_CALLS.with(|calls| calls.get()),
            0,
            "executed={executed}"
        );
    }
    set_parse_extended_glob(entry);
}

/// Texts on which an earlier attempt at a resumed stdin reader stopped at a
/// different line than the whole-text function.
#[test]
fn stdin_reader_stops_where_the_whole_text_function_does_on_recorded_cases() {
    if !in_own_process("stdin_reader_stops_where_the_whole_text_function_does_on_recorded_cases") {
        return;
    }
    let cases = [
        " esac$;; in [[ shopt -s extglob\" esac  esacf ;;\n",
        "{\n\tx \"$( )\"\n\t) || y 'z' \\\n\ttrue\n}\n",
        "fdUser() {\n\t(\n\t\tfor i in 1\n\t\tdo\n\t\t\t:\n\t\tdone 2>&1\n\t) || err_exit 'x' \\\n\t\t\"y\"\n}\n",
        "{\n\t((x)) && set -x\n\n\tcompound out=( typeset a b ; integer res )\n\tcompound -r -a tests=(\n\t\t(\n\t\t\tcmd='a ;  b' ; p=' 90==90'\n\t\t)\n\t)\n}\n",
    ];
    for (number, text) in cases.iter().enumerate() {
        for posix in [false, true] {
            for skip in [1, 3] {
                check_stdin_reader(text, posix, skip, &format!("recorded {number}"));
            }
        }
    }
}

#[test]
fn resumed_scans_match_fresh_scans_on_generated_text() {
    if !in_own_process("resumed_scans_match_fresh_scans_on_generated_text") {
        return;
    }
    const PIECES: &[&str] = &[
        "${",
        "}",
        "{",
        "\"",
        "'",
        "\\",
        "$(",
        ")",
        "(",
        "@(",
        "!(",
        "*(",
        "|",
        "[",
        "]",
        "a[",
        "x=(",
        "<<E",
        "\nE\n",
        "<<<",
        "#",
        "\n",
        "\n",
        "\n",
        " ",
        " ",
        ";",
        "&",
        "`",
        "$'",
        "$$",
        "$",
        "[[ ",
        " ]]",
        "case ",
        " in ",
        " esac",
        ";;",
        "$((",
        "$[",
        "function ",
        "f",
        "a",
        "shopt -s extglob",
        "shopt -u extglob",
        "=",
        "-",
    ];
    let rounds = std::env::var("RUBASH_SCAN_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000u64);
    for round in 0..rounds {
        let mut seed = round.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let mut text = String::new();
        for _ in 0..next() % 40 + 2 {
            text.push_str(PIECES[next() % PIECES.len()]);
        }
        let label = format!("round {round}");
        check_lines(&text, &label);
        check_stdin_reader(&text, false, 1, &label);
        check_stdin_reader(&text, true, 1, &label);
        check_stdin_reader(&text, false, 3, &label);
    }
}
