//! rubash#3232 — the position on the shared fd-0 stream after a `read`
//! that split a character ran in a child: GNU bash keeps one position per
//! open file description, so a function (execute_cmd.c execute_function),
//! a subshell, a command substitution (subst.c command_substitute) and a
//! pipeline element all leave the caller where they stopped.
//! Expectations are the byte-exact stdout and exit status of bash 5.3.20
//! script files.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

const PRELUDE: &str = r#"p() { printf "%s=<%q>\n" "$1" "${!1}"; }
h() { IFS= read -r -d é u; p u; }
"#;

fn check(script: &str, expected: &[u8]) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("rubash-3232-child-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join("probe.sh");
    std::fs::write(&path, format!("{PRELUDE}{script}")).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(path.to_str().expect("utf8 path"))
        .env("LC_ALL", "C.UTF-8")
        .env("TMPDIR", &dir)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(expected),
        "script: {script}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_function_call_shares_the_cursor() {
    check(
        r#"{ IFS= read -r -d é v; p v; h; IFS= read -r -d é v; p v; h; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"g() { h; }
{ IFS= read -r -d é v; p v; g; IFS= read -r -d é v; p v; g; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"r() { (( $1 )) || return 0; h; r $(($1 - 1)); }
{ IFS= read -r -d é v; p v; r 2; IFS= read -r -d é v; p v; r 2; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nu=<$'\\251c'>\nv=<$'\\251d'>\nu=<$'\\251e'>\nu=<$'\\251\\n'>\nv=<''>\n",
    );
    check(
        r#"f() { h; return 3; }
{ IFS= read -r -d é v; p v; f; IFS= read -r -d é v; p v; f; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; h 2>/dev/null; IFS= read -r -d é v; p v; h 2>/dev/null; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"f() { h; } 2>/dev/null
{ IFS= read -r -d é v; p v; f; IFS= read -r -d é v; p v; f; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
}

#[test]
fn a_subshell_hands_its_position_back() {
    check(
        r#"{ IFS= read -r -d é v; p v; ( IFS= read -r -d é z; p z ); IFS= read -r -d é v; p v; ( IFS= read -r -d é z; p z ); IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nz=<$'\\251b'>\nv=<$'\\251c'>\nz=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; ( ( h ); h ); IFS= read -r -d é v; p v; ( ( h ); h ); IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nu=<$'\\251c'>\nv=<$'\\251d'>\nu=<$'\\251e'>\nu=<$'\\251\\n'>\nv=<''>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; ( h; exit 3 ); IFS= read -r -d é v; p v; ( h; exit 3 ); IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"printf 'aébécédéeé' | { IFS= read -r -d é v; p v; ( h ); IFS= read -r -d é v; p v; }
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\n",
    );
    check(
        r#"{ read -r a; ( read -r b; p b ); read -r c; p c; } <<<$'1\n2\n3'
"#,
        b"b=<2>\nc=<3>\n",
    );
    check(
        r#"{ read -r a; ( read -r b; p b ) <<<own; read -r c; p c; } <<<$'1\n2\n3'
"#,
        b"b=<own>\nc=<2>\n",
    );
}

#[test]
fn a_command_substitution_hands_its_position_back() {
    check(
        r#"{ IFS= read -r -d é v; p v; x=$(IFS= read -r -d é q; echo "$q"); p x; IFS= read -r -d é v; p v; x=$(IFS= read -r -d é q; echo "$q"); p x; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nx=<$'\\251b'>\nv=<$'\\251c'>\nx=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; x=$(h); p x; IFS= read -r -d é v; p v; x=$(h); p x; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nx=<u=\\<\\$\\'\\\\251b\\'\\>>\nv=<$'\\251c'>\nx=<u=\\<\\$\\'\\\\251d\\'\\>>\nv=<$'\\251e'>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; echo "$(h)" "$(h)"; IFS= read -r -d é v; p v; echo "$(h)" "$(h)"; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'> u=<$'\\251c'>\nv=<$'\\251d'>\nu=<$'\\251e'> u=<$'\\251\\n'>\nv=<''>\n",
    );
    check(
        r#"{ read -r a; x=$(IFS= read -r b; echo "$b"); read -r c; p x; p c; } <<<$'1\n2\n3'
"#,
        b"x=<2>\nc=<3>\n",
    );
}

#[test]
fn pipeline_stages_hand_their_position_back() {
    check(
        r#"{ IFS= read -r -d é v; p v; h | cat; IFS= read -r -d é v; p v; h | cat; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; ( h ) | cat; IFS= read -r -d é v; p v; ( h ) | cat; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
    check(
        r#"{ IFS= read -r -d é v; p v; { h; } | cat; IFS= read -r -d é v; p v; { h; } | cat; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nu=<$'\\251b'>\nv=<$'\\251c'>\nu=<$'\\251d'>\nv=<$'\\251e'>\n",
    );
}

#[test]
fn the_remainder_after_a_split_in_a_function_reaches_cat() {
    check(
        r#"f() { IFS= read -r -d é a; IFS= read -r b; printf 'f <%q> <%q>\n' "$a" "$b"; }
{ f; cat; } <<<$'\303\251\na\303\251\303\251'
echo "rc=$?"
"#,
        b"f <''> <$'\\251'>\na\xc3\xa9\xc3\xa9\nrc=0\n",
    );
}

#[test]
fn mapfile_keeps_the_unread_bytes_of_a_split_character() {
    check(
        r#"{ IFS= read -r -d é v; p v; mapfile -n1 -t z; p z; IFS= read -r -d é v; p v; mapfile -n1 -t z; p z; IFS= read -r -d é v; p v; } <<<'aébécédéeé'
"#,
        b"v=<a>\nz=<$'\\251b\xc3\xa9c\xc3\xa9d\xc3\xa9e\xc3\xa9'>\nv=<''>\nz=<''>\nv=<''>\n",
    );
    check(
        r#"{ mapfile -n1 -t z; p z; } <<<$'\251b'
"#,
        b"z=<$'\\251b'>\n",
    );
    check(
        r#"{ mapfile -n1 -d é -t z; p z; IFS= read -r v; p v; } <<<'aébc'
"#,
        b"z=<a>\nv=<$'\\251bc'>\n",
    );
    check(
        r#"cb() { IFS= read -r -d é c; p c; }
{ mapfile -n2 -C cb -c 1 -t z; declare -p z; cat; } <<<$'q\naébécé\nr\ns'
"#,
        b"c=<a>\nc=<$'r\\ns\\n'>\ndeclare -a z=([0]=\"q\" [1]=$'\\251b\xc3\xa9c\xc3\xa9')\n",
    );
    check(
        r#"cb() { IFS= read -r -d é c; p c; }
{ mapfile -n3 -C cb -c 2 -t z; declare -p z; cat; } <<<$'q\nw\naébécé\nr\ns\nt'
"#,
        b"c=<a>\ndeclare -a z=([0]=\"q\" [1]=\"w\" [2]=$'\\251b\xc3\xa9c\xc3\xa9')\nr\ns\nt\n",
    );
}

#[test]
fn a_process_substitution_inside_a_function_leaves_the_stream_to_the_caller() {
    check(
        r#"{ h() { read -r a < <(echo ps); p a; }; h; h; read -r l; p l; cat; } <<<$'1\n2\n3'
"#,
        b"a=<ps>\na=<ps>\nl=<1>\n2\n3\n",
    );
    check(
        r#"printf '1\n2\n' | { h() { while read -r a; do p a; done < <(echo ps); cat <(echo c); }; h; cat; }
"#,
        b"a=<ps>\nc\n1\n2\n",
    );
}

#[test]
fn a_child_that_binds_its_own_fd0_hands_nothing_back() {
    for child in [
        "( exec 3<<<é; exec 0<&3; read -r -d é a )",
        "x=$(exec 3<<<é; exec 0<&3; read -r -d é a)",
        "( exec <<<é; read -r -d é a; cat >/dev/null )",
        "{ exec 0<&3; read -r -d é a; } 3<<<é | :",
    ] {
        check(
            &format!("{{ {child}; IFS= read -r l; p l; cat; }} <<<$'P1é\\nP2'\n"),
            b"l=<P1\xc3\xa9>\nP2\n",
        );
    }
}

#[test]
fn mapfile_noop_callback_after_split_character_reaches_eof() {
    check(
        r#"{ mapfile -d é -C : -c 1 a; IFS= read -r rest; printf 'rc=%d rest=<%s>\n' "$?" "$rest"; } <<<'éXéY'
"#,
        b"rc=1 rest=<>
",
    );
}

#[test]
fn comsub_keeps_pre_rebind_stdin_position_after_exec_fd0() {
    check(
        r#"{ x=$(IFS= read -r a; exec </dev/null; printf '%s' "$a"); IFS= read -r b; printf 'x=<%s> b=<%s>\n' "$x" "$b"; } <<<$'first\nsecond'
"#,
        b"x=<first> b=<second>
",
    );
}

#[test]
fn a_pipeline_stage_that_reads_before_binding_fd0_hands_back_what_it_read() {
    for stage in [
        "{ IFS= read -r -d é v; exec 0</dev/null; p v; }",
        "( IFS= read -r -d é v; exec 0</dev/null; p v )",
        "{ IFS= read -r -d é v; exec 0<&3; p v; } 3<<<zz",
    ] {
        check(
            &format!("{{ {stage} | cat; IFS= read -r r; p r; }} <<<'aébécd'\n"),
            b"v=<a>\nr=<$'\\251b\xc3\xa9cd'>\n",
        );
    }
    check(
        r#"{ { IFS= read -r -d é v; IFS= read -r -d é w; exec 0</dev/null; p v; p w; } | cat; IFS= read -r r; p r; } <<<'aébécd'
"#,
        b"v=<a>\nw=<$'\\251b'>\nr=<$'\\251cd'>\n",
    );
}

#[test]
fn a_child_that_reads_before_binding_fd0_to_a_herestring_hands_back_what_it_read() {
    check(
        r#"{ x=$(IFS= read -r -d é a; exec 0<<<'zéw'; IFS= read -r -d é b; printf '%s|%s' "$a" "$b"); IFS= read -r r; p x; p r; } <<<'aébécd'
"#,
        b"x=<a\\|z>\nr=<$'\\251b\xc3\xa9cd'>\n",
    );
    check(
        r#"{ x=$(IFS= read -r q; exec <<<é; read -r -d é a; cat >/dev/null; printf %s "$q"); IFS= read -r l; p x; p l; } <<<$'P1é\nP2'
"#,
        b"x=<P1\xc3\xa9>\nl=<P2>\n",
    );
    check(
        r#"{ ( IFS= read -r l; exec 0</dev/null; p l ); IFS= read -r m; p m; } <<<$'a\nb\nc'
"#,
        b"l=<a>\nm=<b>\n",
    );
    check(
        r#"{ ( IFS= read -r q; exec <<<é; read -r -d é a; cat >/dev/null; p q ); IFS= read -r l; p l; } <<<$'P1é\nP2'
"#,
        b"q=<P1\xc3\xa9>\nl=<P2>\n",
    );
}
