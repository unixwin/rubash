//! rubash#4833: positional and named indirect operator expansions (`${!1//pat/repl}`,
//! `${!1#pat}`, `${!1%pat}`, `${!1^^}`, `${!1@Q}`) must:
//! 1. preserve per-element word boundaries when the target is `arr[@]` or `@`
//!    (and IFS[0] joining for quoted `arr[*]` / `*`), and
//! 2. resolve special parameter targets (`$`, `-`, `?`, `#`) instead of expanding empty.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn indirect_array_at_preserves_element_boundaries_across_operators() {
    let out = run_script(
        r#"
arr=("a 1" "a 2")
set -- "arr[@]"
printf '<%s>\n' "${!1//a/X}"
echo '---'
printf '<%s>\n' "${!1#a }"
echo '---'
printf '<%s>\n' "${!1%2}"
echo '---'
printf '<%s>\n' "${!1^^}"
echo '---'
printf '<%s>\n' "${!1@Q}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<X 1>\n<X 2>\n---\n<1>\n<2>\n---\n<a 1>\n<a >\n---\n<A 1>\n<A 2>\n---\n<'a 1'>\n<'a 2'>\n"
    );
}

#[test]
fn indirect_named_and_positional_at_star_preserve_word_splitting() {
    let out = run_script(
        r#"
arr=("a 1" "a 2")
ref="arr[@]"
printf '<%s>|' "${!ref//a/X}"; echo
printf '<%s>|' ${!ref//a/X}; echo
set -- "@" "a 1" "a 2"
printf '<%s>|' "${!1//a/X}"; echo
set -- "*" "a 1" "a 2"
IFS=:
printf '<%s>|' "${!1//a/X}"; echo
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<X 1>|<X 2>|\n<X>|<1>|<X>|<2>|\n<@>|<X 1>|<X 2>|\n<*:X 1:X 2>|\n"
    );
}

#[test]
fn indirect_special_parameter_targets_expand_for_patsub_and_casemod() {
    let out = run_script(
        r#"
set -- '?' x y
printf 'q=<%s>\n' "${!1//0/Z}"
set -- '#' x y
printf 'n=<%s>\n' "${!1//3/THREE}"
set -- '-' x y
printf 'f=<%s>\n' "${!1//h/H}"
printf 'c=<%s>\n' "${!1^^}"
set -- '$' x y
pid="${!1//9/9}"
test -n "$pid" && test "$pid" = "$$" && echo "pid=ok"
ref='?'
printf 'named_q=<%s>\n' "${!ref//0/Z}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "q=<Z>\nn=<THREE>\nf=<HBc>\nc=<HBC>\npid=ok\nnamed_q=<Z>\n"
    );
}

#[test]
fn indirect_transform_unquoted_splits_quoted_casemod_pattern_and_star_ifs_join() {
    // Thread 0: unquoted indirect @U transform undergoes IFS field splitting.
    let out = run_script(
        r#"
arr=("a 1" "a 2")
set -- 'arr[@]'
printf '<%s>|' ${!1@U}; echo
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "<A>|<1>|<A>|<2>|\n");

    // Thread 1: quoted pattern in indirect case-mod stays literal while bare [ab] matches.
    let out = run_script(
        r#"
arr=(a)
ref='arr[@]'
printf 'quoted=<%s> bare=<%s>\n' "${!ref^^"[ab]"}" "${!ref^^[ab]}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "quoted=<a> bare=<A>\n"
    );

    // Thread 2: indirect positional `*` in scalar assignment joins with IFS[0].
    let out = run_script(
        r#"
ref='*'
IFS=:
set -- a b
x="${!ref^^}"
printf '<%s>\n' "$x"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "<A:B>\n");
}

#[test]
fn issue4833_mixed_quote_indirect_transform_preserves_quoting() {
    let out = run_script(
        r#"
IFS=:
arr=("a b" "c d")
ref='arr[@]'
printf '<%s>
' ''"${!ref@U}"
printf '<%s>
' ''"${!ref@k}"
ref='arr[*]'
printf '<%s>
' ''"${!ref@U}"
printf '<%s>
' ''"${!ref@k}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<A B>
<C D>
<0>
<a b>
<1>
<c d>
<A B:C D>
<0:a b:1:c d>
"
    );
}

#[test]
fn indirect_positional_at_and_star_preserve_boundaries_in_transforms() {
    let out = run_script(
        r#"
set -- '@' 'a b' c
printf '<%s>\n' "${!1@Q}"
echo '---'
printf '<%s>\n' "${!1@U}"
echo '---'
printf '<%s>\n' ${!1@U}
echo '---'
IFS=:
printf '<%s>\n' "${!1@U}"
printf '<%s>\n' "${!1@Q}"
echo '---'
set -- '*' 'a b' c
printf '<%s>\n' "${!1@U}"
printf '<%s>\n' "${!1@Q}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<'@'>\n<'a b'>\n<'c'>\n---\n<@>\n<A B>\n<C>\n---\n<@>\n<A>\n<B>\n<C>\n---\n<@ A B C>\n<'@' 'a b' 'c'>\n---\n<* A B C>\n<'*' 'a b' 'c'>\n"
    );
}

#[test]
fn issue4833_adjacent_empty_quotes_do_not_suppress_unquoted_indirect_split() {
    let out = run_script(
        r#"
arr=('a b' 'c d')
ref='arr[@]'
printf '<%s>\n' ''${!ref@U}
echo '---'
printf '<%s>\n' ''"${!ref@U}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<A>\n<B>\n<C>\n<D>\n---\n<A B>\n<C D>\n"
    );
}

#[test]
fn issue4833_indirect_special_targets_honor_nounset() {
    let out = run_script(
        r#"
set -u
false
set -- '?'
printf 'q=<%s>\n' "${!1}"
set -- '#'
printf 'n=<%s>\n' "${!1}"
set -- '-'
flags="${!1}"
case "$flags" in *u*) echo 'dash=ok' ;; *) echo "dash=bad:$flags" ;; esac
set -- '$'
pid="${!1}"
test -n "$pid" && test "$pid" = "$$" && echo 'pid=ok'
set -- '@'
printf 'at=<%s>\n' "${!1}"
set -- '*'
printf 'star=<%s>\n' "${!1}"
v='?'
printf 'vq=<%s>\n' "${!v}"
v='@'
set --
printf 'empty_at=<%s>\n' "${!v}"
true & wait
set -- '!'
bg="${!1}"
test -n "$bg" && echo 'bang_set=ok'
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "q=<0>\nn=<1>\ndash=ok\npid=ok\nat=<@>\nstar=<*>\nvq=<0>\nempty_at=<>\nbang_set=ok\n"
    );

    // Unset `$!` and empty `$*` remain unbound under `set -u` (GNU bash 5.2).
    let unset_bang = run_script(r#"set -u; set -- '!'; printf '<%s>\n' "${!1}""#);
    assert!(!unset_bang.status.success());

    let empty_star = run_script(r#"v='*'; set --; set -u; printf '<%s>\n' "${!v}""#);
    assert!(!empty_star.status.success());
}

#[test]
fn issue4833_embedded_quoted_indirect_array_and_at_preserve_boundaries() {
    let out = run_script(
        r#"
arr=(ab ac)
set -- 'arr[@]'
printf '<%s>|' "P${!1}S"; echo
printf '<%s>|' "P${!1//a/A}S"; echo
printf '<%s>|' "P${!1#a}S"; echo
printf '<%s>|' "P${!1^^}S"; echo
printf '<%s>|' "P${!1@Q}S"; echo
printf '<%s>|' "P${arr[@]@Q}S"; echo
arr=(ab cd ef)
printf '<%s>|' "P${!1:0:2}S"; echo
set -- '@' ab ac ef
printf '<%s>|' "P${!1}S"; echo
printf '<%s>|' "P${!1//a/A}S"; echo
printf '<%s>|' "P${!1:2:2}S"; echo
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "<Pab>|<acS>|\n",
            "<PAb>|<AcS>|\n",
            "<Pb>|<cS>|\n",
            "<PAB>|<ACS>|\n",
            "<P'ab'>|<'ac'S>|\n",
            "<P'ab'>|<'ac'S>|\n",
            "<Pab>|<cdS>|\n",
            "<P@>|<ab>|<ac>|<efS>|\n",
            "<P@>|<Ab>|<Ac>|<efS>|\n",
            "<Pab>|<acS>|\n",
        )
    );
}

#[test]
fn issue4833_indirect_array_default_operators_preserve_boundaries() {
    let out = run_script(
        r#"
arr=(ab cd)
set -- 'arr[@]'
ref='arr[@]'
printf '<%s>|' "${!1:-Z}"; echo
printf '<%s>|' "${!1-Z}"; echo
printf '<%s>|' "P${!1:-Z}S"; echo
printf '<%s>|' "P${!1-Z}S"; echo
printf '<%s>|' "${!ref:-Z}"; echo
printf '<%s>|' "P${!ref:-Z}S"; echo
printf '<%s>|' "P${arr[@]:-Z}S"; echo
arr=()
printf '<%s>|' "${!1:-Z}"; echo
printf '<%s>|' "P${!1:-Z}S"; echo
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "<ab>|<cd>|\n",
            "<ab>|<cd>|\n",
            "<Pab>|<cdS>|\n",
            "<Pab>|<cdS>|\n",
            "<ab>|<cd>|\n",
            "<Pab>|<cdS>|\n",
            "<Pab>|<cdS>|\n",
            "<Z>|\n",
            "<PZS>|\n",
        )
    );
}

#[test]
fn issue4833_coderabbit_embedded_list_default_indirect_split_and_key_list() {
    let out = run_script(
        r#"
# 1. Earliest operator wins in embedded list default (`-` before `:-` in RHS)
arr=(x y)
printf '<%s>' "${arr[@]-a:-b}"; echo
printf '<%s>' "P${arr[@]-a:-b}S"; echo
printf '<%s>' "P${arr[@]:-a-b}S"; echo
unset arr
printf '<%s>' "P${arr[@]-a:-b}S"; echo
arr=()
printf '<%s>' "P${arr[@]-a:-b}S"; echo
printf '<%s>' "P${arr[@]:-a-b}S"; echo

# 2. Embedded list-default fallback with shell metacharacters in scalar RHS
arr=()
v=VALUE
printf '<%s>' "P${arr[@]:-a;b$v}S"; echo
printf '<%s>' "P${arr[@]:-"a;b$v"}S"; echo
printf '<%s>' "P${arr[@]:-a b $v}S"; echo

# 3. Unquoted embedded indirect transform/pattern/patsub/casemod defers IFS splitting until after affix attachment
(
    IFS=:
    arr=('a:')
    ref='arr[@]'
    printf '<%s>' P${!ref@U}S; echo
    arr=('a:b' 'c:d')
    printf '<%s>' P${!ref@U}S; echo
    arr=('a:b')
    printf '<%s>' P${!ref#a}S; echo
    printf '<%s>' P${!ref/a/X}S; echo
    printf '<%s>' P${!ref^^}S; echo
)

# 4. Plain indirect key-list forms `${!name[@]}` / `${!name[*]}` stay key lists
arr=(ab cd)
ref='arr[@]'
printf '<%s>' "P${!ref[@]}S"; echo
printf '<%s>' "P${!ref[*]}S"; echo
printf '<%s>' P${!ref[@]}S; echo
printf '<%s>' P${!ref[*]}S; echo
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "<x><y>\n",
            "<Px><yS>\n",
            "<Px><yS>\n",
            "<Pa:-bS>\n",
            "<Pa:-bS>\n",
            "<Pa-bS>\n",
            "<Pa;bVALUES>\n",
            "<Pa;bVALUES>\n",
            "<Pa b VALUES>\n",
            "<PA><S>\n",
            "<PA><B><C><DS>\n",
            "<P><bS>\n",
            "<PX><bS>\n",
            "<PA><BS>\n",
            "<P0S>\n",
            "<P0S>\n",
            "<P0S>\n",
            "<P0S>\n",
        )
    );
}

#[test]
fn indirect_nounset_distinguishes_source_target_and_value() {
    // GNU Bash 5.3.20, subst.c:7883 parameter_brace_expand_indir.
    // In -c mode an unset target exits 127, unlike a script file (1).
    for (script, status, diagnostic) in [
        (
            r#"set -u; unset ref; echo "${!ref}""#,
            1,
            "ref: invalid indirect expansion\n",
        ),
        (
            r#"set -u; ref=missing; unset missing; echo "${!ref}""#,
            127,
            "!ref: unbound variable\n",
        ),
    ] {
        let out = run_script(script);
        assert_eq!(out.status.code(), Some(status), "{script}");
        assert!(out.stdout.is_empty(), "{script}");
        assert!(out.stderr.ends_with(diagnostic.as_bytes()), "{out:?}");
    }

    let out = run_script(r#"set -u; ref=target; target=ok; echo "${!ref}""#);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"ok\n");
    assert!(out.stderr.is_empty());
}
