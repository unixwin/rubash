//! The group reader's scans resume from line to line; each must answer at
//! every line end exactly what a fresh scan of the whole text answers.

use super::{stdin_source_is_function_signature, SignatureScan};
use crate::lexer::{
    subscript_residuals_advance, unclosed_extglob_group_line, ExtglobScan, SubscriptResidualState,
};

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
#[test]
fn resumed_scans_match_fresh_scans_on_repository_scripts() {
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
        starts.truncate(12);
        for start in starts {
            let window = lines[start..lines.len().min(start + limit)].concat();
            check_lines(&window, &format!("{}:{}", path.display(), start + 1));
        }
    }
}

#[test]
fn resumed_scans_match_fresh_scans_on_generated_text() {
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
        check_lines(&text, &format!("round {round}"));
    }
}
