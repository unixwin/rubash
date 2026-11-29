use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4272-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir)
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn assert_script(script: &str, expected: &str) {
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(stdout, expected);
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}

/// rubash#4272 (face 1): pcomplete.c gen_globpat_matches hands the -G
/// pattern straight to glob_filename (glob.c) — the subst.c
/// word-expansion admission (`unquoted_glob_pattern_p`, the byte
/// whitelist) never gates it. A pattern without unquoted metacharacters
/// therefore still produces a result: glob_vector's stat fast path
/// (glob.c:695-752) returns the DEQUOTED pattern when the named file
/// exists, glob_filename's only_filename branch returns a
/// trailing-slash word verbatim (no existence check — `nope/` and
/// `fix/a.dat/` both come back), and a path under a nonexistent
/// directory produces nothing.
#[test]
fn literal_globpat_returns_existing_path_dequoted() {
    assert_script(
        "mkdir -p fix/sub\n\
         : > fix/a.dat\n\
         show() { r=$(compgen -G \"$1\"); printf '%s rc=%s [%s]\\n' \"$1\" $? \"$r\"; }\n\
         show fix\n\
         show fix/a.dat\n\
         show fix/sub\n\
         show fix/\n\
         show \"fix/a\\.dat\"\n\
         show ./fix\n\
         show fix/.\n\
         show fix//a.dat\n\
         show nope/\n\
         show fix/a.dat/\n\
         show nope\n\
         show fix/nope\n\
         show nodir/file\n\
         show \"fix/*.zzz\"\n\
         show \"fi*\"\n\
         show \"fix/*.dat\"\n\
         r=$(compgen -G \"$PWD/fix/a.dat\")\n\
         [ \"$r\" = \"$PWD/fix/a.dat\" ] && echo \"abs ok\" || echo \"abs [$r]\"\n",
        "fix rc=0 [fix]\n\
         fix/a.dat rc=0 [fix/a.dat]\n\
         fix/sub rc=0 [fix/sub]\n\
         fix/ rc=0 [fix/]\n\
         fix/a\\.dat rc=0 [fix/a.dat]\n\
         ./fix rc=0 [./fix]\n\
         fix/. rc=0 [fix/.]\n\
         fix//a.dat rc=0 [fix//a.dat]\n\
         nope/ rc=0 [nope/]\n\
         fix/a.dat/ rc=0 [fix/a.dat/]\n\
         nope rc=1 []\n\
         fix/nope rc=1 []\n\
         nodir/file rc=1 []\n\
         fix/*.zzz rc=1 []\n\
         fi* rc=0 [fix]\n\
         fix/*.dat rc=0 [fix/a.dat]\n\
         abs ok\n",
    );
}

/// rubash#4272 (face 2): `set -f` (noglob) is a subst.c
/// glob_expand_word_list check, not a glob.c one — an explicit
/// `compgen -G` request globs under noglob too, for real patterns and
/// literal patterns alike. Ordinary word expansion in the same script
/// must stay suppressed: the two gates live on different paths.
#[test]
fn noglob_does_not_suppress_compgen_globpat() {
    assert_script(
        "mkdir -p fix/sub\n\
         : > fix/a.dat\n\
         show() { r=$(compgen -G \"$1\"); printf '%s rc=%s [%s]\\n' \"$1\" $? \"$r\"; }\n\
         set -f\n\
         show \"fi*\"\n\
         show fix/a.dat\n\
         show \"fix/*.dat\"\n\
         show fix/\n\
         echo \"echo-noglob: $(echo fi*)\"\n\
         set +f\n\
         echo \"echo-glob: $(echo fi*)\"\n",
        "fi* rc=0 [fix]\n\
         fix/a.dat rc=0 [fix/a.dat]\n\
         fix/*.dat rc=0 [fix/a.dat]\n\
         fix/ rc=0 [fix/]\n\
         echo-noglob: fi*\n\
         echo-glob: fix\n",
    );
}

/// rubash#4272: an empty -G pattern reaches glob_vector, whose empty
/// pattern branch (glob.c:669-691) yields one empty name when the
/// directory exists — GNU prints exactly one empty line, rc 0. The
/// word-expansion entry returns NoMatch for an empty word instead.
#[test]
fn empty_globpat_yields_one_empty_match() {
    assert_script(
        "mkdir -p fix\n\
         x=$(compgen -G \"\")\n\
         echo \"empty rc=$? [$x]\"\n\
         compgen -G \"\" > lines.txt\n\
         n=0\n\
         while IFS= read -r _l; do n=$((n+1)); done < lines.txt\n\
         echo \"lines=$n\"\n",
        "empty rc=0 []\n\
         lines=1\n",
    );
}

/// rubash#4272: bracket text that never completes is not a pattern to
/// glob.c either — the component falls to the stat fast path, so the
/// literal name comes back only when the file exists. The compgen word
/// prefix filter keeps applying on top of -G results.
#[test]
fn invalid_bracket_globpat_is_literal_and_prefix_filter_applies() {
    assert_script(
        "mkdir -p fix/sub\n\
         : > fix/a.dat\n\
         r=$(compgen -G \"fi[x\"); echo \"bracket-nofile rc=$? [$r]\"\n\
         : > \"fi[x\"\n\
         r=$(compgen -G \"fi[x\"); echo \"bracket-file rc=$? [$r]\"\n\
         r=$(compgen -G \"fix/*.dat\" -- fix/a); echo \"prefix [$r]\"\n\
         r=$(compgen -G \"fix/*.dat\" -- zzz); echo \"prefix-miss rc=$? [$r]\"\n",
        "bracket-nofile rc=1 []\n\
         bracket-file rc=0 [fi[x]\n\
         prefix [fix/a.dat]\n\
         prefix-miss rc=1 []\n",
    );
}

/// rubash#4272: nullglob/failglob are word-list policies of
/// glob_expand_word_list; glob_filename knows neither, so a -G
/// no-match stays a quiet rc 1 under both (no failglob diagnostic on
/// stderr — assert_script requires it empty), while ordinary expansion
/// keeps honoring them.
#[test]
fn nullglob_failglob_do_not_leak_into_compgen_globpat() {
    assert_script(
        "mkdir -p fix/sub\n\
         : > fix/a.dat\n\
         show() { r=$(compgen -G \"$1\"); printf '%s rc=%s [%s]\\n' \"$1\" $? \"$r\"; }\n\
         shopt -s failglob\n\
         show \"zzz*\"\n\
         show fix\n\
         shopt -u failglob\n\
         shopt -s nullglob\n\
         show \"zzz*\"\n\
         echo \"nullglob-echo: [$(echo zzz*)]\"\n\
         shopt -u nullglob\n",
        "zzz* rc=1 []\n\
         fix rc=0 [fix]\n\
         zzz* rc=1 []\n\
         nullglob-echo: []\n",
    );
}
