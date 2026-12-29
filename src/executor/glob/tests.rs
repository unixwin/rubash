use super::*;

/// niubash#1147: the fd directory enumerates through the glob
/// machinery when the caller feeds the session's open fds — the
/// compgen -G face ble.sh's load path depends on — and stays
/// empty when no fds are fed (the pre-fix behavior every
/// fd-less caller keeps).
#[test]
fn issue1147_compgen_fd_dir_enumerates_fed_fds() {
    if cfg!(windows) {
        let env = std::collections::HashMap::new();
        let fds = [0, 1, 2, 3];
        let got = compgen_globpat_expand_word("/proc/self/fd/[0-9]*", &env, Path::new("/"), &fds);
        match got {
            PathnameExpansion::Matches(matches) => {
                for fd in fds {
                    let want = format!("/proc/self/fd/{fd}");
                    assert!(matches.contains(&want), "missing {want}: {matches:?}");
                }
            }
            _ => panic!("fd pattern must match"),
        }
        // The literal leaf resolves through the same feed.
        let leaf = compgen_globpat_expand_word("/proc/self/fd/0", &env, Path::new("/"), &fds);
        assert!(
            matches!(leaf, PathnameExpansion::Matches(ref m) if m == &vec!["/proc/self/fd/0".to_string()]),
            "literal fd leaf must hit"
        );
        // No feed, no enumeration.
        let starved =
            compgen_globpat_expand_word("/proc/self/fd/[0-9]*", &env, Path::new("/"), &[]);
        assert!(
            matches!(starved, PathnameExpansion::NoMatch),
            "unfed fd pattern must not match"
        );
        // The ordinary pathname face enumerates identically.
        let plain = pathname_expand_word("/proc/self/fd/[0-9]*", &env, Path::new("/"), &fds);
        assert!(
            matches!(plain, PathnameExpansion::Matches(_)),
            "pathname face must enumerate the fd dir"
        );
    }
}

/// Contract for the #681 per-file staging removal: scratch-buffer reuse
/// plus the zero-copy extglob alt subslice must preserve dotfile,
/// casefold and extglob matching (whitelist rubash#117).
#[test]
fn glob_vector_expand_scratch_reuse_matches() {
    let root = std::env::temp_dir().join("rubash-glob-scratch-test");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for name in ["a.txt", "b.txt", "c.log", ".hidden.txt", "AB.TXT"] {
        std::fs::write(root.join(name), "x").unwrap();
    }
    let dir = root.to_string_lossy().to_string();
    let env = std::collections::HashMap::new();
    // `*` hides dotfiles under Period mode (dotglob off).
    let mut got = glob_vector_expand(
        "*.txt",
        &dir,
        false,
        false,
        DotMode::Period,
        true,
        &env,
        Path::new("/"),
        &[],
    );
    got.sort();
    assert_eq!(got, vec!["a.txt".to_string(), "b.txt".to_string()]);
    // nocaseglob folds AB.TXT in.
    let mut got = glob_vector_expand(
        "*.txt",
        &dir,
        true,
        false,
        DotMode::Period,
        true,
        &env,
        Path::new("/"),
        &[],
    );
    got.sort();
    assert_eq!(
        got,
        vec![
            "AB.TXT".to_string(),
            "a.txt".to_string(),
            "b.txt".to_string()
        ]
    );
    // Extglob exercises the zero-copy alt subslice path.
    let mut got = glob_vector_expand(
        "+(a|b).txt",
        &dir,
        false,
        true,
        DotMode::Period,
        true,
        &env,
        Path::new("/"),
        &[],
    );
    got.sort();
    assert_eq!(got, vec!["a.txt".to_string(), "b.txt".to_string()]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The rubash#148 re-encoding: quoted spans collapse to CTLESC-protected
/// characters (GNU subst.c:4773 quote_string), unquoted text (including
/// backslash escapes) stays verbatim, quote characters are dropped.
#[test]
fn compound_element_glob_pattern_reencodes_quoting() {
    let c = crate::executor::markers::CTLESC;
    // Fast path: no quote operators.
    assert_eq!(compound_element_glob_pattern("dir/*.txt"), "dir/*.txt");
    // Quoted prefix: every quoted char protected, glob suffix active.
    assert_eq!(
        compound_element_glob_pattern("\"dir\"/*.txt"),
        format!("{c}d{c}i{c}r/*.txt")
    );
    // Single quotes protect their span the same way.
    assert_eq!(
        compound_element_glob_pattern("'dir'/*.txt"),
        format!("{c}d{c}i{c}r/*.txt")
    );
    // A quoted metacharacter is inert; an unquoted one stays active.
    assert_eq!(
        compound_element_glob_pattern("\"p\"/\"*\""),
        format!("{c}p/{c}*")
    );
    // Inside double quotes only `"\$` and backquote/newline consume the
    // backslash (subst.c skip_double_quoted); `\*` keeps both chars.
    assert_eq!(
        compound_element_glob_pattern("\"a\\*b\"/x?y"),
        format!("{c}a{c}\\{c}*{c}b/x?y")
    );
    // An unquoted backslash keeps both characters for the engine's own
    // escape handling.
    assert_eq!(compound_element_glob_pattern("dir/\\*.txt"), "dir/\\*.txt");
    // ANSI-C decoded bytes are quoted span data too: a decoded `]` is
    // protected as a bracket member rather than closing the expression.
    assert_eq!(
        compound_element_glob_pattern(r#"[a$'\x5d'b]"#),
        format!("[a{c}]b]")
    );
}

#[test]
fn source_literal_glob_pattern_whitelists_literal_words() {
    let c = crate::executor::markers::CTLESC;
    assert_eq!(
        source_literal_glob_pattern(r#"[a']'b]"#),
        Some(format!("[a{c}]b]"))
    );
    assert_eq!(
        source_literal_glob_pattern(r#"@(a"("b)"#),
        Some(format!("@(a{c}(b)"))
    );
    assert!(source_literal_glob_pattern(r#"[a]$x"#).is_none());
    assert!(source_literal_glob_pattern(r#"[a]{x,y}"#).is_none());
    assert!(source_literal_glob_pattern(r#"~[a]"#).is_none());
}

#[cfg(windows)]
use super::{component_matches, pathname_expand_word, DotMode, PathnameExpansion};
#[cfg(windows)]
use std::collections::HashMap;

#[cfg(windows)]
#[test]
fn logical_root_glob_reads_backing_directory_and_returns_logical_names() {
    let root = std::env::temp_dir().join("rubash-logical-root-glob");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc").join("config"), "value").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "RUBASH_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    );

    let PathnameExpansion::Matches(matches) =
        pathname_expand_word("/etc/*", &env_vars, Path::new("/"), &[])
    else {
        panic!("logical root glob did not produce matches");
    };
    assert_eq!(matches, vec!["/etc/config".to_string()]);

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn ctlesc_filename_is_not_consumed_by_pathname_wildcards() {
    let marker_name = "uni\u{81}code";

    assert!(component_matches(
        &marker_name.chars().collect::<Vec<char>>(),
        &marker_name.chars().collect::<Vec<char>>(),
        false,
        false,
        DotMode::Period
    ));
    assert!(!component_matches(
        &"uni?code".chars().collect::<Vec<char>>(),
        &marker_name.chars().collect::<Vec<char>>(),
        false,
        false,
        DotMode::Period
    ));
    assert!(!component_matches(
        &"uni*code".chars().collect::<Vec<char>>(),
        &marker_name.chars().collect::<Vec<char>>(),
        false,
        false,
        DotMode::Period
    ));
}
