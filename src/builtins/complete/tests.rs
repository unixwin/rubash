#[cfg(test)]
mod completion_hook_tests {
    use super::super::*;
    use std::collections::HashMap;

    fn empty_context() -> (
        crate::shell::var_table::VarTable,
        HashMap<String, crate::builtins::alias::Alias>,
        Vec<String>,
        Vec<JobCandidate>,
    ) {
        (
            crate::shell::var_table::VarTable::default(),
            HashMap::new(),
            Vec::new(),
            Vec::new(),
        )
    }

    #[test]
    fn default_command_completion_finds_echo() {
        let (env, aliases, fns, jobs) = empty_context();
        let specs = CompletionRegistry::new();
        let out = complete_line_candidates("ec", 2, &specs, &env, &aliases, &fns, &jobs);
        assert!(out.iter().any(|c| c == "echo"), "expected echo in {out:?}");
    }

    #[test]
    fn compspec_wordlist_filters_by_prefix() {
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert(
            "y",
            Compspec {
                identity: Default::default(),
                actions: 0,
                options: 0,
                globpat: None,
                words: Some("alpha beta gamma".to_string()),
                prefix: None,
                suffix: None,
                filterpat: None,
                command: None,
                funcname: None,
            },
        );
        let out = complete_line_candidates("y g", 4, &specs, &env, &aliases, &fns, &jobs);
        assert!(
            out.iter().any(|c| c == "gamma"),
            "expected gamma in {out:?}"
        );
        assert!(
            !out.iter().any(|c| c == "alpha"),
            "alpha should be filtered out by prefix g: {out:?}"
        );
    }

    fn wordlist_compspec(words: &str) -> Compspec {
        Compspec {
            identity: Default::default(),
            actions: 0,
            options: 0,
            globpat: None,
            words: Some(words.to_string()),
            prefix: None,
            suffix: None,
            filterpat: None,
            command: None,
            funcname: None,
        }
    }

    /// rubash#154 ordering guarantee (owner decision in the issue thread):
    /// the engine registration table owns completion once a compspec is
    /// registered; the host's native completion layers (builtin-name table,
    /// PATH scan, `native:<name>` CommandDef fallback) must never
    /// reverse-override it. `cd` is a real builtin — exactly the name a
    /// host-native builtin-completion layer would offer — so a registered
    /// compspec on it proves the layering: registry first, native fallback
    /// only for commands with no registration.
    #[test]
    fn registered_compspec_wins_over_native_builtin_name_fallback() {
        let (env, aliases, fns, jobs) = empty_context();

        // Before registration: `cd c` completes nothing from a registry, so
        // the generic fallback (file completion) applies — the host native
        // layer would own this word.
        let unregistered = CompletionRegistry::new();
        let before =
            complete_line_candidates("cd c", 4, &unregistered, &env, &aliases, &fns, &jobs);
        assert!(
            !before.iter().any(|c| c == "cdfoo" || c == "cdbar"),
            "no compspec registered yet, wordlist must not appear: {before:?}"
        );

        // After registration the engine registry owns `cd`'s second word:
        // candidates come from the compspec wordlist, not from builtin
        // names or files.
        let mut specs = CompletionRegistry::new();
        specs.insert("cd", wordlist_compspec("cdfoo cdbar"));
        assert!(specs.get("cd").is_some(), "registration must be visible");
        let after = complete_line_candidates("cd c", 4, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(
            after,
            vec!["cdbar".to_string(), "cdfoo".to_string()],
            "registered compspec must win over native fallbacks: {after:?}"
        );
    }

    /// Same guarantee across re-registration order (bash-completion loads
    /// late, after any host warm-up): the LAST registration is what the
    /// engine serves, and it still beats the fallback layers.
    #[test]
    fn reregistration_order_last_write_wins_and_still_beats_fallback() {
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("git", wordlist_compspec("staged stash"));
        specs.insert("git", wordlist_compspec("checkout cherry-pick"));
        let out = complete_line_candidates("git ch", 5, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(
            out,
            vec!["checkout".to_string(), "cherry-pick".to_string()],
            "last registration must be served: {out:?}"
        );
    }

    #[test]
    fn compspec_file_action_lists_root() {
        // Some supported hosts deny directory enumeration at `/`.
        if std::fs::read_dir("/").is_err() {
            return;
        }
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        let file_bit = COMPACTS
            .iter()
            .find(|(n, _, _)| *n == "file")
            .map(|(_, b, _)| *b)
            .expect("file action bit");
        specs.insert(
            "z",
            Compspec {
                identity: Default::default(),
                actions: file_bit,
                options: 0,
                globpat: None,
                words: None,
                prefix: None,
                suffix: None,
                filterpat: None,
                command: None,
                funcname: None,
            },
        );
        let out = complete_line_candidates("z /", 3, &specs, &env, &aliases, &fns, &jobs);
        assert!(!out.is_empty(), "expected directory entries under /");
        assert!(
            out.iter().all(|c| c.starts_with('/')),
            "entries should be absolute paths: {out:?}"
        );
    }

    #[test]
    fn default_compspec_governs_unregistered_command() {
        // niubash#520: with only a -D compspec registered, an unregistered
        // command's argument words complete from it (bashline.c
        // attempt_shell_completion falls back to the default compspec).
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("-D", wordlist_compspec("dalpha dbeta"));
        let out = complete_line_candidates("ls da", 5, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(out, vec!["dalpha".to_string()]);
    }

    #[test]
    fn emptycm_compspec_resolves_on_empty_line_only() {
        // niubash#520: -E governs completion attempted on an empty line
        // and never governs argument words.
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("-E", wordlist_compspec("eone etwo"));
        let out = complete_line_candidates("", 0, &specs, &env, &aliases, &fns, &jobs);
        assert_eq!(out, vec!["eone".to_string(), "etwo".to_string()]);
        let out = complete_line_candidates("ls e", 4, &specs, &env, &aliases, &fns, &jobs);
        assert!(
            !out.iter().any(|c| c == "eone"),
            "-E wordlist must not govern argument words: {out:?}"
        );
    }

    #[test]
    fn dynamic_candidates_merge_unfiltered() {
        // niubash#520 / pcomplete.c:1129-1132: -F COMPREPLY output is NOT
        // prefix-filtered — an entry that does not extend the partial word
        // still reaches the host — while the static generators' output is.
        let (env, aliases, fns, jobs) = empty_context();
        let mut specs = CompletionRegistry::new();
        specs.insert("dyncmd", wordlist_compspec("alpha alpine"));
        let dynamic = CompgenDynamic {
            options_override: None,
            function_candidates: vec!["zzz".to_string(), "alps".to_string()],
            command_candidates: Vec::new(),
            expanded_wordlist: None,
            open_fds: Vec::new(),
            ..Default::default()
        };
        let out = complete_line_candidates_with_dynamic(
            "dyncmd al",
            9,
            &specs,
            &env,
            &aliases,
            &fns,
            &jobs,
            Some(dynamic),
            &ReadlineCompletionSettings::default(),
        );
        assert_eq!(
            out,
            vec![
                "alpha".to_string(),
                "alpine".to_string(),
                "alps".to_string(),
                "zzz".to_string()
            ]
        );
    }

    /// rubash#4686: the static generators of a completion attempt see
    /// readline's word — the text after an unclosed opening quote, which
    /// they match dequoted (complete.c:2103, :2539/:2585; pcomplete.c:657).
    #[test]
    fn static_generators_inside_an_open_quote_match_the_dequoted_word() {
        let dir = std::env::temp_dir().join(format!("rubash4686-static-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (sub, file) in [("q b", "i"), ("q$b", "h")] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join(file), "x").unwrap();
        }
        let mut env = crate::shell::var_table::VarTable::default();
        env.insert(
            "PWD".to_string(),
            dir.display().to_string().replace('\\', "/"),
        );
        let aliases = HashMap::new();
        let (fns, jobs): (Vec<String>, Vec<JobCandidate>) = (Vec::new(), Vec::new());
        let specs = CompletionRegistry::new();
        // No compspec: the filename fallback.
        assert_eq!(
            complete_line_candidates("f \"q b/", 7, &specs, &env, &aliases, &fns, &jobs),
            vec!["q b/i".to_string()]
        );
        assert_eq!(
            complete_line_candidates("f 'q$b/", 7, &specs, &env, &aliases, &fns, &jobs),
            vec!["q$b/h".to_string()]
        );
        // A word list behind a quote.
        let mut specs = CompletionRegistry::new();
        specs.insert("w", wordlist_compspec("alpha alpine beta"));
        assert_eq!(
            complete_line_candidates("w 'al", 5, &specs, &env, &aliases, &fns, &jobs),
            vec!["alpha".to_string(), "alpine".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
