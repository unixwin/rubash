use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4273-{}-{}",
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

/// rubash#4273: with a null IFS, GNU subst.c:3040-3056
/// string_list_pos_params dispatches a double-quoted `*` to
/// string_list_dollar_star in EVERY word position — the parameters
/// join with IFS[0], which is no separator at all. The command-word
/// embedded form joined with spaces (the unquoted Posix interp-888
/// dispatch) while the assignment form already joined correctly.
#[test]
fn null_ifs_quoted_star_command_positions_join_without_separator() {
    assert_script(
        "set -- a b c\n\
         IFS=\n\
         echo \"[$*]\"\n\
         echo \"a$*b\"\n\
         echo \"$*\"\n\
         printf '<%s>\\n' \"[$*]\"\n\
         x=\"[$*]\"\n\
         printf '<%s>\\n' \"$x\"\n\
         x=\"a$*b\"\n\
         printf '<%s>\\n' \"$x\"\n\
         x=\"$*\"\n\
         printf '<%s>\\n' \"$x\"\n\
         for v in \"$*\"; do echo \"<$v>\"; done\n\
         for v in \"[$*]\"; do echo \"<$v>\"; done\n\
         echo \"[$*][$*]\"\n\
         echo \"[${*}]\"\n\
         echo \"${*}\"\n\
         echo \"[$*][$@]\"\n\
         echo \"$(echo \"[$*]\")\"\n\
         echo x\"[$*]\"y\n\
         echo \"x$(echo \"[$*]\")y\"\n",
        "[abc]\n\
         aabcb\n\
         abc\n\
         <[abc]>\n\
         <[abc]>\n\
         <aabcb>\n\
         <abc>\n\
         <abc>\n\
         <[abc]>\n\
         [abc][abc]\n\
         [abc]\n\
         abc\n\
         [abc][a b c]\n\
         [abc]\n\
         x[abc]y\n\
         x[abc]y\n",
    );
}

/// The joined word is ONE field whose element text survives verbatim:
/// an element carrying a space stays inside the single argument, a
/// lone parameter is unchanged, and zero parameters still produce
/// exactly one (possibly affix-only) field.
#[test]
fn null_ifs_quoted_star_parameter_shapes() {
    assert_script(
        "set -- \"a b\" c\n\
         IFS=\n\
         echo \"[$*]\"\n\
         set -- solo\n\
         echo \"[$*]\"\n\
         set --\n\
         printf '<%s>\\n' \"[$*]\"\n\
         printf '<%s>\\n' \"$*\"\n",
        "[a bc]\n\
         [solo]\n\
         <[]>\n\
         <>\n",
    );
}

/// Non-null and unset IFS were already correct and must not move:
/// the quoted join uses IFS[0] and the quoted word never splits.
#[test]
fn nonnull_ifs_quoted_star_unchanged() {
    assert_script(
        "set -- a b c\n\
         IFS=:\n\
         echo \"[$*]\"\n\
         printf '<%s>\\n' \"[$*]\"\n\
         IFS=xy\n\
         echo \"[$*]\"\n\
         unset IFS\n\
         echo \"[$*]\"\n\
         IFS=' :'\n\
         printf '<%s>\\n' \"[$*]\"\n\
         set -- \"a:b\" c\n\
         IFS=:\n\
         printf '<%s>\\n' \"[$*]\"\n",
        "[a:b:c]\n\
         <[a:b:c]>\n\
         [axbxc]\n\
         [a b c]\n\
         <[a b c]>\n\
         <[a:b:c]>\n",
    );
}

/// The unquoted dispatch is Posix interp-888 and must stay: an
/// unquoted `$*` under a null IFS is the dollar_at word list.
#[test]
fn null_ifs_unquoted_star_stays_word_list() {
    assert_script(
        "set -- a b c\n\
         IFS=\n\
         echo [$*]\n\
         echo $*\n\
         echo \"[$@]\"\n",
        "[a b c]\n\
         a b c\n\
         [a b c]\n",
    );
}

/// The same quoted dispatch reaches the other word positions GNU
/// expands with quoting intact: case subject, `[[ ]]` operand,
/// here-document body, and a `${...}` default word.
#[test]
fn null_ifs_quoted_star_other_word_positions() {
    assert_script(
        "set -- a b c\n\
         IFS=\n\
         case \"[$*]\" in\n\
         \"[abc]\") echo MATCH ;;\n\
         *) echo NO ;;\n\
         esac\n\
         case \"x$*y\" in\n\
         \"xabcy\") echo MATCH2 ;;\n\
         *) echo NO2 ;;\n\
         esac\n\
         [[ \"[$*]\" == \"[abc]\" ]] && echo T1 || echo F1\n\
         [[ \"a$*b\" == \"aabcb\" ]] && echo T2 || echo F2\n\
         cat <<EOF\n\
         [$*]\n\
         EOF\n\
         echo \"${x:-[$*]}\"\n",
        "MATCH\n\
         MATCH2\n\
         T1\n\
         T2\n\
         [abc]\n\
         [abc]\n",
    );
}
