//! rubash#4683 (item 2): quoted POSIX character class names inside bracket
//! expressions (`[[:"alpha":]]`, `[[:'alpha':]]`, `[[:al"ph"a:]]`,
//! `[[:\alpha:]]`) must dequote single escape/quote-marker introducers before
//! class-name lookup, matching GNU `lib/glob/sm_loop.c:470`
//! (`udequote_pathname`) across `case`, `[[ == ]]`, parameter pattern removal/
//! substitution, and pathname globbing, while keeping escaped delimiters
//! (`[[":"alpha:]]`, `[[:alpha":]"]]`), double backslashes (`[[:\\alpha:]]`),
//! and literal quotes stored in variables non-matching.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn quoted_posix_class_names_match_in_case_cond_and_patsub() {
    let script = r#"
case x in [[:"alpha":]]) echo case_dq=ok ;; *) echo case_dq=bad ;; esac
case x in [[:'alpha':]]) echo case_sq=ok ;; *) echo case_sq=bad ;; esac
case x in [[:\alpha:]]) echo case_bs=ok ;; *) echo case_bs=bad ;; esac
case x in [[:al"ph"a:]]) echo case_pdq=ok ;; *) echo case_pdq=bad ;; esac
case x in [[:al'ph'a:]]) echo case_psq=ok ;; *) echo case_psq=bad ;; esac
case 5 in [[:"digit":]]) echo case_dig=ok ;; *) echo case_dig=bad ;; esac
case x in [[:"digit":]]) echo case_dig_no=ok ;; *) echo case_dig_no=bad ;; esac
case 5 in [![:"alpha":]]) echo case_neg_hit=ok ;; *) echo case_neg_hit=bad ;; esac
case x in [![:"alpha":]]) echo case_neg_miss=ok ;; *) echo case_neg_miss=bad ;; esac
case x in [[:alpha\:]]) echo case_esc_colon_bs=ok ;; *) echo case_esc_colon_bs=bad ;; esac
case x in [[:alpha":"]]) echo case_esc_colon_dq=ok ;; *) echo case_esc_colon_dq=bad ;; esac

[[ x == [[:"alpha":]] ]] && echo cond_dq=ok || echo cond_dq=bad
[[ x == [[:'alpha':]] ]] && echo cond_sq=ok || echo cond_sq=bad
[[ x == [[:\alpha:]] ]] && echo cond_bs=ok || echo cond_bs=bad

v=x1
echo "patsub_dq=${v#[[:"alpha":]]}"
echo "patsub_sq=${v#[[:'alpha':]]}"
"#;
    let out = run_script(script);
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "case_dq=ok\n",
            "case_sq=ok\n",
            "case_bs=ok\n",
            "case_pdq=ok\n",
            "case_psq=ok\n",
            "case_dig=ok\n",
            "case_dig_no=bad\n",
            "case_neg_hit=ok\n",
            "case_neg_miss=bad\n",
            "case_esc_colon_bs=ok\n",
            "case_esc_colon_dq=ok\n",
            "cond_dq=ok\n",
            "cond_sq=ok\n",
            "cond_bs=ok\n",
            "patsub_dq=1\n",
            "patsub_sq=1\n",
        )
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
fn quoted_posix_class_names_negative_controls_and_glob() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4683-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    for name in ["a", "1", "x"] {
        std::fs::write(dir.join(name), "").expect("create fixture file");
    }
    let dir_shell = dir.to_string_lossy().replace('\\', "/");

    let script = format!(
        r#"
cd "{dir_shell}" || exit 99

p='[[:a]b:]]'
case 'ab:]]' in $p) echo stop ;; *) echo wrong ;; esac
echo "glob_dq=$(echo [[:"alpha":]])"
echo "glob_sq=$(echo [[:'alpha':]])"
echo "glob_bs=$(echo [[:\alpha:]])"
echo "glob_pdq=$(echo [[:al"ph"a:]])"
echo "glob_dbs=$(echo [[:\\alpha:]])"

# Negative controls: quoted introducer/terminator, double backslash, and
# literal quote chars inside an unquoted variable must not match.
case x in [[:":alpha":]]) echo intro_colon=ok ;; *) echo intro_colon=bad ;; esac
case x in [[":"alpha:]]) echo open_colon=ok ;; *) echo open_colon=bad ;; esac
case x in [[:alpha":]"]]) echo close_dq=ok ;; *) echo close_dq=bad ;; esac
case x in [[:alpha:"]"]]) echo close_br=ok ;; *) echo close_br=bad ;; esac
case x in [[:\\alpha:]]) echo double_bs=ok ;; *) echo double_bs=bad ;; esac
case x in [[:"\\alpha":]]) echo dq_double_bs=ok ;; *) echo dq_double_bs=bad ;; esac
p='[[:"alpha":]]'
case x in $p) echo var_quotes=ok ;; *) echo var_quotes=bad ;; esac
"#
    );

    let out = run_script(&script);
    // Use raw bytes in the script source, not an expanded variable.
    for byte in ['\x14', '\x18'] {
        let pat = format!("[[:al{byte}pha:]]");
        let raw = run_script(&format!(
            "cd \"{dir_shell}\" || exit 99\ncase x in {pat}) echo wrong ;; *) echo data ;; esac\nprintf '<%s>\\n' {pat}\n"
        ));
        assert!(raw.status.success());
        assert!(raw.stderr.is_empty());
        assert_eq!(raw.stdout, format!("data\n<{pat}>\n").as_bytes());
    }
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "stop\n",
            "glob_dq=a x\n",
            "glob_sq=a x\n",
            "glob_bs=a x\n",
            "glob_pdq=a x\n",
            "glob_dbs=[[:\\alpha:]]\n",
            "intro_colon=bad\n",
            "open_colon=bad\n",
            "close_dq=bad\n",
            "close_br=bad\n",
            "double_bs=bad\n",
            "dq_double_bs=bad\n",
            "var_quotes=bad\n",
        )
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}
