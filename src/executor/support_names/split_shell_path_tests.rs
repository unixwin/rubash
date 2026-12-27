use super::*;

#[cfg(windows)]
#[test]
fn windows_splits_bash_style_prefix_before_native_path() {
    assert_eq!(
        split_shell_path("/c/tools/cloc:/c/tools/winuxcmd;C:/Windows"),
        vec![
            "/c/tools/cloc".to_string(),
            "/c/tools/winuxcmd".to_string(),
            "C:/Windows".to_string(),
        ]
    );
}

#[cfg(windows)]
#[test]
fn windows_preserves_drive_colons_while_accepting_colon_separators() {
    assert_eq!(
        split_shell_path("C:/Windows;D:\\Tools:/c/bin"),
        vec![
            "C:/Windows".to_string(),
            "D:\\Tools".to_string(),
            "/c/bin".to_string(),
        ]
    );
}

#[cfg(not(windows))]
#[test]
fn unix_splits_only_on_colons() {
    assert_eq!(
        split_shell_path("/usr/bin:/bin;/literal-semicolon"),
        vec![
            "/usr/bin".to_string(),
            "/bin;/literal-semicolon".to_string()
        ]
    );
}

#[test]
fn unix_path_walk_matches_extract_colon_unit() {
    // rubash#2943: the (PATH -> visited elements) table GNU
    // user_command_matches enumerates — path_value normalizes ""
    // to "." (findcmd.c:266-281), extract_colon_unit rests the
    // index on a colon so runs of empty elements fold
    // (general.c:1058), and empty units render "." here.
    let cases: &[(&str, &[&str])] = &[
        ("", &["."]),
        (":", &["."]),
        ("::", &[".", "."]),
        (":::", &[".", "."]),
        (":/usr/bin:", &[".", "/usr/bin", "."]),
        ("/usr/bin::", &["/usr/bin", "."]),
        ("::/usr/bin", &[".", "/usr/bin"]),
        (":/usr/bin:::/tmp", &[".", "/usr/bin", ".", "/tmp"]),
        (":::/usr/bin::", &[".", ".", "/usr/bin", "."]),
        ("/usr/bin:/bin", &["/usr/bin", "/bin"]),
    ];
    for (path, expected) in cases {
        let expected: Vec<String> = expected.iter().map(|e| e.to_string()).collect();
        assert_eq!(split_shell_path(path), expected, "PATH={path:?}");
    }
}
