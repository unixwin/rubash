use std::path::PathBuf;
use std::process::Command;

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rubash-issue4276-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&path).expect("create scratch dir");
        Self { path }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn run_in_dir(dir: &std::path::Path, script: &str) -> (Vec<u8>, String, Option<i32>) {
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(dir)
        .output()
        .expect("run rubash");
    (
        output.stdout,
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn assert_script_bytes(script: &str, expected: &[u8]) {
    let scratch = ScratchDir::new("bytes");
    let (stdout, stderr, code) = run_in_dir(&scratch.path, script);
    assert_eq!(
        stdout,
        expected,
        "stdout={:?}",
        String::from_utf8_lossy(&stdout)
    );
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}

fn assert_script(script: &str, expected: &str) {
    assert_script_bytes(script, expected.as_bytes());
}

/// rubash#4276 (a): under a non-null IFS (single-byte locale / raw-byte
/// field-split paths), quoted literal affixes around `$@` carry CTLESC
/// (\x11) glob protection (`remove_double_quoted_into_cursor`). The
/// byte-domain field splitter re-encoded bare \x11 as a raw-byte data
/// pair (`\u{E000}\u{E011}`), leaking literal \x11 into argv/for-list
/// and splitting on \x11 when `IFS=$'\x11'`, instead of keeping bare
/// CTLESC protocol separate from pair-encoded user data \x11.
/// GNU subst.c:1148 string_extract_verbatim / subst.c:4807 dequote_string.
#[test]
fn nonnull_ifs_quoted_at_segment_ctlesc_affix_no_leak() {
    let scratch = ScratchDir::new("ctlesc-glob");
    std::fs::write(scratch.path.join("xa"), b"").expect("create xa");
    let (stdout, stderr, code) = run_in_dir(
        &scratch.path,
        "set -- a b c\n\
         IFS=:\n\
         printf 'a1:<%s>\\n' \"[$@]\"\n\
         printf 'a2:<%s>\\n' \"*$@?\"\n\
         set -- \"a:b\" c\n\
         printf 'a3:<%s>\\n' \"[$@]\"\n\
         set -- a b c\n\
         for v in \"[$@]\"; do printf 'a4:<%s>\\n' \"$v\"; done\n\
         IFS=$'\\x11'\n\
         printf 'a5:<%s>\\n' \"[$@]\"\n",
    );
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        b"a1:<[a>\na1:<b>\na1:<c]>\n\
          a2:<*a>\na2:<b>\na2:<c?>\n\
          a3:<[a:b>\na3:<c]>\n\
          a4:<[a>\na4:<b>\na4:<c]>\n\
          a5:<[a>\na5:<b>\na5:<c]>\n"
    );

    // User data 0x11 inside a positional parameter must still survive verbatim.
    assert_script_bytes(
        "set -- \"$(printf '\\x11')\" b\n\
         IFS=:\n\
         printf 'a6:<%s>\\n' \"[$@]\"\n",
        b"a6:<[\x11>\na6:<b]>\n",
    );
}

/// rubash#4276 (b): redirect target expansion (`redir.c:298 redirection_expand`)
/// and here-string expansion (`redir.c:373 heredoc_expand`) must preserve
/// quoted `$*`/`$@` provenance and strip `SPLIT_ON_SPACES_SENTINEL` (U+E31C)
/// at the value/filename decode boundary so sentinel codepoints never leak
/// into filenames or stdin text.
#[test]
fn redirect_target_quoted_star_at_and_sentinel_decode() {
    let scratch = ScratchDir::new("redir-files");
    let (stdout, stderr, code) = run_in_dir(
        &scratch.path,
        "set -- a b c\n\
         IFS=\n\
         echo hi > \"[$*]\"\n\
         echo hi > a\"[$*]\"b\n\
         echo hi > \"${x:-[$*]}\"\n\
         set --\n\
         echo hi > \"[$*]\"\n\
         set -- a\n\
         echo hi > [$*]\n",
    );
    assert!(
        stdout.is_empty(),
        "unexpected stdout: {:?}",
        String::from_utf8_lossy(&stdout)
    );
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));

    let mut files: Vec<String> = std::fs::read_dir(&scratch.path)
        .expect("read scratch dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "case.sh")
        .collect();
    files.sort();
    assert_eq!(files, vec!["[a]", "[abc]", "[]", "a[abc]b"]);

    // Non-null IFS quoted single-param "$@" redirect must not leak CTLESC (\x11).
    let scratch_colon = ScratchDir::new("redir-at-colon");
    let (_, stderr, code) = run_in_dir(
        &scratch_colon.path,
        "set -- a\n\
         IFS=:\n\
         echo hi > \"[$@]\"\n",
    );
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
    let files_colon: Vec<String> = std::fs::read_dir(&scratch_colon.path)
        .expect("read scratch dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "case.sh")
        .collect();
    assert_eq!(files_colon, vec!["[a]"]);

    // Multi-field quoted "$@" and unquoted [$*] under null IFS are ambiguous redirects.
    let scratch_ambig = ScratchDir::new("redir-ambig");
    let (_, stderr, code) = run_in_dir(
        &scratch_ambig.path,
        "set -- a b c\n\
         IFS=\n\
         echo hi > \"[$@]\"\n\
         rc1=$?\n\
         echo hi > [$*]\n\
         rc2=$?\n\
         printf 'rc=%d,%d\\n' \"$rc1\" \"$rc2\"\n",
    );
    assert_eq!(code, Some(0));
    assert!(stderr.contains("ambiguous redirect"), "stderr: {stderr}");
    let created: Vec<String> = std::fs::read_dir(&scratch_ambig.path)
        .expect("read scratch dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "case.sh")
        .collect();
    assert!(
        created.is_empty(),
        "ambiguous redirect created files: {created:?}"
    );

    // Here-string (`redir.c:373 expand_assignment_string_to_string`) joins `$*`
    // under null IFS without leaking U+E31C.
    assert_script(
        "set -- a b c\n\
         IFS=\n\
         IFS= read -r hs <<< \"[$*]\"\n\
         printf 'hs:<%s>\\n' \"$hs\"\n",
        "hs:<[abc]>\n",
    );
}

/// rubash#4276 (c): GNU `cond_expand_word` (`subst.c:4077-4126`) sets
/// `expand_no_split_dollar_star = 1` and `W_NOSPLIT2` for every `[[ ]]`
/// operand, and pattern/regex RHS retain per-segment quoting — mixed-quoted
/// and unquoted `$*`/`$@` operands on both sides must not fall back to the
/// plain split path or leak U+E31C.
#[test]
fn conditional_mixed_quoted_and_unquoted_dollar_star_at() {
    assert_script(
        "set -- a b c\n\
         IFS=\n\
         [[ a\"[$*]\"b == \"a[abc]b\" ]] && echo c1_ok || echo c1_fail\n\
         [[ a[$*]b == \"a[abc]b\" ]] && echo c2_ok || echo c2_fail\n\
         [[ \"a[abc]b\" == a\"[$*]\"b ]] && echo c3_ok || echo c3_fail\n\
         [[ \"a[a*c]b\" == a\"[$*]\"b ]] && echo c4_bad || echo c4_ok\n\
         [[ \"a[abc]b\" =~ ^a\"[$*]\"b$ ]] && echo c5_ok || echo c5_fail\n\
         [[ a\"[$@]\"b == \"a[a b c]b\" ]] && echo c6_ok || echo c6_fail\n\
         [[ a\"${x:-$*}\"b == \"aabcb\" ]] && echo c7_ok || echo c7_fail\n\
         [[ a${x:-$*}b == \"aa b cb\" ]] && echo c8_ok || echo c8_fail\n\
         IFS=:\n\
         [[ a\"[$*]\"b == \"a[a:b:c]b\" ]] && echo c9_ok || echo c9_fail\n\
         [[ a\"[$@]\"b == \"a[a b c]b\" ]] && echo c10_ok || echo c10_fail\n",
        "c1_ok\n\
         c2_ok\n\
         c3_ok\n\
         c4_ok\n\
         c5_ok\n\
         c6_ok\n\
         c7_ok\n\
         c8_ok\n\
         c9_ok\n\
         c10_ok\n",
    );
}
