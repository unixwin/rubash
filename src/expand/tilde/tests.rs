use super::*;

#[cfg(windows)]
#[test]
fn windows_home_value_prefers_home_before_userprofile() {
    let env_vars = HashMap::from([
        ("HOME".to_string(), "C:/from-home".to_string()),
        ("USERPROFILE".to_string(), "C:/from-userprofile".to_string()),
    ]);

    assert_eq!(home_value(&env_vars), "C:/from-home");
}

/// rubash#754 family, GNU lib/tilde/tilde.c:344-356: a set-but-empty
/// HOME is a VALUE, not a missing variable. `~` expands to "" and `~/x`
/// to "/x"; only a MISSING variable reaches the USERPROFILE/passwd
/// fallback chain.
#[test]
fn empty_home_value_is_a_value_not_a_fallback_trigger() {
    let env_vars = HashMap::from([("HOME".to_string(), String::new())]);

    assert_eq!(home_value(&env_vars), "");
    assert_eq!(expand_word_prefix("~", &env_vars), Some(String::new()));
    assert_eq!(expand_word_prefix("~/x", &env_vars), Some("/x".to_string()));
    assert_eq!(expand_tilde_segment("~/x", &env_vars), "/x");

    // The USERPROFILE fallback still answers when HOME is MISSING.
    #[cfg(windows)]
    {
        assert!(!home_value(&HashMap::new()).is_empty());
    }
}

#[test]
fn assignment_tilde_candidate_detects_only_expandable_segments() {
    assert!(!assignment_value_needs_tilde_expansion("plain", true));
    assert!(!assignment_value_needs_tilde_expansion("user~name", true));
    assert!(assignment_value_needs_tilde_expansion("~user/bin", true));
    assert!(assignment_value_needs_tilde_expansion("~", true));
    assert!(assignment_value_needs_tilde_expansion("~/bin", true));
    assert!(assignment_value_needs_tilde_expansion("bin:~/tools", true));
    assert!(assignment_value_needs_tilde_expansion(
        "bin:~user/tools",
        true
    ));
    assert!(!assignment_value_needs_tilde_expansion(
        "bin:~/tools",
        false
    ));
}

/// Creates a temporary RUBASH_ROOT with an etc/passwd fixture. No passwd
/// file is ever committed to the repository — the fixture lives in the
/// process temp directory and each test removes its own root.
#[allow(dead_code)]
fn fixture_env(user: &str, home: &str) -> (std::path::PathBuf, HashMap<String, String>) {
    // Cargo runs tests as threads of one process, so a per-process name
    // made concurrent fixtures share (and remove_dir_all) each other's
    // root — observed as an intermittent tilde_user_resolves_passwd_home
    // failure. Give every call its own root.
    use std::sync::atomic::{AtomicU32, Ordering};
    static FIXTURE_SEQ: AtomicU32 = AtomicU32::new(0);
    let unique = FIXTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "rubash-tilde-user-{}-{}-{}",
        user,
        std::process::id(),
        unique
    ));
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(
        root.join("etc").join("passwd"),
        format!(
            "# comment line\nroot:x:0:0:root:/root:/bin/bash\n{user}:x:1000:1000::{}:/bin/rubash\n",
            home.replace('\\', "/")
        ),
    )
    .unwrap();
    let env_vars = HashMap::from([(
        "RUBASH_ROOT".to_string(),
        root.to_string_lossy().to_string(),
    )]);
    (root, env_vars)
}

/// The RUBASH_ROOT /etc/passwd fixture is the non-unix/embedded fallback
/// path; on unix `~user` resolves through getpwnam_r instead (E9,
/// tilde.c:329 tilde_expand_word -> getpwnam :379) and never consults
/// the fixture, so these fixture-value assertions are Windows-only.
#[cfg(windows)]
#[test]
fn tilde_user_resolves_passwd_home() {
    let (root, env) = fixture_env("niu", "/c/Users/niu-home");

    assert_eq!(
        expand_word_prefix("~niu", &env),
        Some("/c/Users/niu-home".to_string())
    );
    assert_eq!(
        expand_word_prefix("~niu/docs", &env),
        Some("/c/Users/niu-home/docs".to_string())
    );
    assert_eq!(expand_word_prefix("~missinguser", &env), None);
    assert_eq!(expand_word_prefix("~missinguser/x", &env), None);
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn tilde_user_word_colon_tail_glues_verbatim() {
    let (root, env) = fixture_env("niu", "/c/Users/niu-home");

    assert_eq!(
        expand_word_prefix("~niu:sub", &env),
        Some("/c/Users/niu-home:sub".to_string())
    );
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn tilde_user_assignment_segments_expand_and_fall_back() {
    let (root, env) = fixture_env("niu", "/c/Users/niu-home");

    assert_eq!(
        expand_assignment_value("~niu/bin", &env),
        "/c/Users/niu-home/bin"
    );
    assert_eq!(
        expand_assignment_value("bin:~niu/tools", &env),
        "bin:/c/Users/niu-home/tools"
    );
    assert_eq!(expand_assignment_value("~missing/x", &env), "~missing/x");
    assert_eq!(
        expand_assignment_value("a:~missing/x:b", &env),
        "a:~missing/x:b"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// GNU general.c:1120 bash_special_tilde_expansions +
/// builtins/pushd.def:620 get_dirstack_from_string (rubash#1244):
/// `~+N`/bare `~N` count from the stack top (0 = $PWD), `~-N` from
/// the bottom (-0 = oldest), a `/tail` glues on, and out-of-range
/// indices keep the word verbatim. Non-numeric prefixes are not
/// special (the caller falls through to the `~user` lookup).
#[test]
fn special_tilde_expansion_resolves_dirstack_forms() {
    let sep = crate::executor::markers::DIR_STACK_FIELD_SEP;
    let env_vars = HashMap::from([
        ("PWD".to_string(), "/c".to_string()),
        ("OLDPWD".to_string(), "/b".to_string()),
        (
            crate::builtins::pushd::DIR_STACK.to_string(),
            format!("/c{sep}/b{sep}/a"),
        ),
    ]);

    // Bare +/- keep their historical meaning ($PWD / $OLDPWD).
    assert_eq!(
        special_tilde_expansion("~+", &env_vars),
        Some(Some("/c".to_string()))
    );
    assert_eq!(
        special_tilde_expansion("~-", &env_vars),
        Some(Some("/b".to_string()))
    );
    // From the top.
    assert_eq!(
        special_tilde_expansion("~+0", &env_vars),
        Some(Some("/c".to_string()))
    );
    assert_eq!(
        special_tilde_expansion("~+1", &env_vars),
        Some(Some("/b".to_string()))
    );
    assert_eq!(
        special_tilde_expansion("~2", &env_vars),
        Some(Some("/a".to_string()))
    );
    // From the bottom.
    assert_eq!(
        special_tilde_expansion("~-0", &env_vars),
        Some(Some("/a".to_string()))
    );
    assert_eq!(
        special_tilde_expansion("~-2", &env_vars),
        Some(Some("/c".to_string()))
    );
    // Tails glue onto the resolved directory.
    assert_eq!(
        special_tilde_expansion("~+1/sub", &env_vars),
        Some(Some("/b/sub".to_string()))
    );
    assert_eq!(
        special_tilde_expansion("~-0/sub", &env_vars),
        Some(Some("/a/sub".to_string()))
    );
    // Out of range: special form, no resolution (verbatim word).
    assert_eq!(special_tilde_expansion("~+9", &env_vars), Some(None));
    assert_eq!(special_tilde_expansion("~-9", &env_vars), Some(None));
    // Not special at all: user-name territory.
    assert_eq!(special_tilde_expansion("~1abc", &env_vars), None);
    assert_eq!(special_tilde_expansion("~root", &env_vars), None);
    assert_eq!(special_tilde_expansion("~+abc", &env_vars), None);
}

/// Unix wiring (E9, GNU tilde.c:329 tilde_expand_word -> getpwnam :379):
/// `~root` returns the passwd-database home for THIS host -- computed
/// here through the same libc call so the test pins the wiring rather
/// than a platform constant (/root on Linux, /var/root on macOS) -- and
/// a nonexistent user stays unexpanded.
#[cfg(unix)]
#[test]
fn tilde_user_resolves_via_getpwnam_on_unix() {
    let expected = unsafe {
        let entry = libc::getpwnam(c"root".as_ptr());
        assert!(!entry.is_null(), "no passwd entry for root on this host");
        std::ffi::CStr::from_ptr((*entry).pw_dir)
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(
        expand_word_prefix("~root", &HashMap::new()),
        Some(expected.clone())
    );
    assert_eq!(
        expand_word_prefix("~root/sub", &HashMap::new()),
        Some(format!("{expected}/sub"))
    );
    assert_eq!(expand_word_prefix("~nosuchuser", &HashMap::new()), None);
    assert_eq!(expand_word_prefix("~nosuchuser/x", &HashMap::new()), None);
}
