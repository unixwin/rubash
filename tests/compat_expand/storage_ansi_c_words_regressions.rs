//! Array storage spells a value holding control characters as `$'...'`, where
//! `\'` is data. Every reader of the storage string must take that span whole.
//! Expected output is GNU bash 5.3.20's for the same script.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr, "", "stderr of {script}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stdout of {script}"
    );
}

#[test]
fn indexed_value_keeps_later_elements() {
    check(
        r##"b=(x $'\ue000'); b[0]=$'t\tt\''; declare -p b"##,
        "declare -a b=([0]=$'t\\tt\\'' [1]=\"\u{e000}\")\n",
    );
    check(
        r##"b=(1 2 3); b[1]=$'x\ty\'z'; declare -p b; echo ${#b[@]}; printf '<%s>' "${b[@]}"; echo"##,
        "declare -a b=([0]=\"1\" [1]=$'x\\ty\\'z' [2]=\"3\")\n3\n<1><x\ty'z><3>\n",
    );
    check(
        r##"declare -a a; a=($'x\ty\'z' 'b c'); a[3]=q; declare -p a"##,
        "declare -a a=([0]=$'x\\ty\\'z' [1]=\"b c\" [3]=\"q\")\n",
    );
    check(
        r##"a=(1 2 3); a[0]=$'x\ty\'z'; read 'a[1]' <<< 'p q'; unset 'a[2]'; declare -p a; echo ${a[@]@Q}"##,
        "declare -a a=([0]=$'x\\ty\\'z' [1]=\"p q\")\n$'x\\ty\\'z' 'p q'\n",
    );
    check(
        r##"declare -a a; a=([0]=$'x\ty\'z' [1]="b c"); declare -p a; a+=(d); declare -p a"##,
        "declare -a a=([0]=$'x\\ty\\'z' [1]=\"b c\")\ndeclare -a a=([0]=$'x\\ty\\'z' [1]=\"b c\" [2]=\"d\")\n",
    );
    check(
        r##"a=(1 2 3); declare 'a[0]=x'$'\t'"'"; declare 'a[1]=p q'; declare -p a"##,
        "declare -a a=([0]=$'x\\t\\'' [1]=\"p q\" [2]=\"3\")\n",
    );
}

#[test]
fn indexed_quoted_reads_and_copy() {
    check(
        r##"f(){ local -a a=(1 2 3); a[0]=$'x\ty\'z'; a[1]='p q'; declare -p a; local -n r=a; r[2]=$'\t\''; declare -p a; }; f"##,
        "declare -a a=([0]=$'x\\ty\\'z' [1]=\"p q\" [2]=\"3\")\ndeclare -a a=([0]=$'x\\ty\\'z' [1]=\"p q\" [2]=$'\\t\\'')\n",
    );
    check(
        r##"a=(1 2 3); a[0]=$'x\ty\'z'; b=("${a[@]}"); declare -p b; printf '<%s>' "${a[@]}" "${!a[@]}"; echo ${#a[@]}"##,
        "declare -a b=([0]=$'x\\ty\\'z' [1]=\"2\" [2]=\"3\")\n<x\ty'z><2><3><0><1><2>3\n",
    );
}

#[test]
fn indexed_append_tokens() {
    check(
        r##"b=(1 2 3); b[0]+=$'\t\''; b+=([1]+=$'\x7f\'' [5]='a b'); declare -p b; echo ${#b[@]}"##,
        "declare -a b=([0]=$'1\\t\\'' [1]=$'2\\177\\'' [2]=\"3\" [5]=\"a b\")\n4\n",
    );
}

#[test]
fn quoted_expansion_of_such_a_value_stays_one_element() {
    check(
        r##"x=$'\t\'\' $\' w'; b=("$x" 2); declare -p b; b+=("$x"); declare -p b; declare -a c=("$x"); declare -p c"##,
        "declare -a b=([0]=$'\\t\\'\\' $\\' w' [1]=\"2\")\ndeclare -a b=([0]=$'\\t\\'\\' $\\' w' [1]=\"2\" [2]=$'\\t\\'\\' $\\' w')\ndeclare -a c=([0]=$'\\t\\'\\' $\\' w')\n",
    );
    check(
        r##"a=(1); a[1]=$'\001]=\' '; b=("${a[@]}"); declare -p b; echo ${#b[@]}"##,
        "declare -a b=([0]=\"1\" [1]=$'\\001]=\\' ')\n2\n",
    );
}

#[test]
fn assoc_value_keeps_later_pairs() {
    check(
        r##"declare -A m=([a]=1 [b]=2); m[a]=$'x\ty\'z'; declare -p m; m+=([c]='c d'); declare -p m; echo ${#m[@]}"##,
        "declare -A m=([b]=\"2\" [a]=$'x\\ty\\'z' )\ndeclare -A m=([c]=\"c d\" [b]=\"2\" [a]=$'x\\ty\\'z' )\n3\n",
    );
    check(
        r##"declare -A m=([a]=1 [b]=2 [c]=3); m[a]=$'x\ty\'z'; read 'm[b]' <<< 'p q'; unset 'm[c]'; declare -p m; echo ${m[@]@Q}"##,
        "declare -A m=([b]=\"p q\" [a]=$'x\\ty\\'z' )\n'p q' $'x\\ty\\'z'\n",
    );
    check(
        r##"declare -i a=(1 2); declare -A m=([a]=1 [b]=2); m[a]=$'x\ty\'z'; declare 'm[b]=p q'; declare -p m"##,
        "declare -A m=([b]=\"p q\" [a]=$'x\\ty\\'z' )\n",
    );
    check(
        r##"declare -A m=([a]=1 [b]=2); m[a]=$'x\ty\'z'; b=("${m[@]}"); echo ${#b[@]} ${#m[@]}"##,
        "2 2\n",
    );
}

#[test]
fn assoc_append_tokens() {
    check(
        r##"declare -A m=([a]=1 [b]=2); m[a]+=$'x\n\'z'; m+=([b]+=$'\t\'' [c]='d e'); declare -p m; echo ${#m[@]}"##,
        "declare -A m=([c]=\"d e\" [b]=$'2\\t\\'' [a]=$'1x\\n\\'z' )\n3\n",
    );
    check(
        r##"declare -A m=([b]=1); k=$'k\001\''; m+=([$k]=$'\'\001' [c]='c d'); declare -p m; echo ${#m[@]}"##,
        "declare -A m=([c]=\"c d\" [b]=\"1\" [$'k\\001\\'']=$'\\'\\001' )\n3\n",
    );
}

#[test]
fn assoc_key_spelled_ansi_c() {
    check(
        r##"declare -A m; k="k'"$'\t'; m[$k]=v; m[b]='c d'; printf -v 'm[z]' %s q; declare -p m; echo ${#m[@]}"##,
        "declare -A m=([z]=\"q\" [$'k\\'\\t']=\"v\" [b]=\"c d\" )\n3\n",
    );
    check(
        r##"declare -A m; k="k' ]"$'\n'; m[$k]=v; m[b]='c d'; printf -v 'm[z]' %s q; declare -p m; echo ${#m[@]}; [[ -v m[b] ]]; echo $?; m[b]+=x; declare -p m"##,
        "declare -A m=([$'k\\' ]\\n']=\"v\" [z]=\"q\" [b]=\"c d\" )\n3\n0\ndeclare -A m=([$'k\\' ]\\n']=\"v\" [z]=\"q\" [b]=\"c dx\" )\n",
    );
    check(
        r##"declare -A m; k="a]' b"; m[$k]=v; printf -v 'm[z]' %s q; m[y]=2; declare -p m; echo ${#m[@]}"##,
        "declare -A m=([z]=\"q\" [y]=\"2\" [\"a]' b\"]=\"v\" )\n3\n",
    );
}

#[test]
fn test_v_reads_ansi_c_words() {
    check(
        r##"declare -A m=([a]=1 [b]=2 [c]=3); m[a]=$'x\ty\'z'; [[ -v m[b] ]]; echo $?; [[ -v m[c] ]]; echo $?; [[ -v m ]]; echo $?"##,
        "0\n0\n1\n",
    );
    check(
        r##"a=(1 2 3); a[0]=$'x\t\'z'; [[ -v a[2] ]]; echo $?; [[ -v a[1] ]]; echo $?"##,
        "0\n0\n",
    );
    check(
        r##"a=(1 2 3); a[0]=$'x\t\"z'; [[ -v a[2] ]]; echo $?; declare -p a"##,
        "0\ndeclare -a a=([0]=$'x\\t\"z' [1]=\"2\" [2]=\"3\")\n",
    );
    check(
        r##"declare -A m=([a]=1 [b]=2); m[a]=$'x\t\"z'; [[ -v m[b] ]]; echo $?"##,
        "0\n",
    );
}

#[test]
fn printf_v_beside_ansi_c_words() {
    check(
        r##"a=(1 2 3); a[0]=$'x\n\'z'; printf -v 'a[1]' %s 'p q'; declare -p a"##,
        "declare -a a=([0]=$'x\\n\\'z' [1]=\"p q\" [2]=\"3\")\n",
    );
    check(
        r##"declare -A m=([a]=1 [b]=2); m[a]=$'x\ny\'z'; printf -v 'm[b]' %s 'p q'; declare -p m; echo ${#m[@]}"##,
        "declare -A m=([b]=\"p q\" [a]=$'x\\ny\\'z' )\n2\n",
    );
    check(
        r##"a=(1 2 3); a[1]=$'x\n\'z'; printf -v 'a[2]' %s 'p q'; declare -p a; echo ${#a[@]}"##,
        "declare -a a=([0]=\"1\" [1]=$'x\\n\\'z' [2]=\"p q\")\n3\n",
    );
}

#[test]
fn dollar_quote_as_data_is_unchanged() {
    check(
        r##"x="a\$'b"; a=("$x" 'c d' e$ "$'"); a[9]='q$'; declare -p a; declare -A m=([k]="a\$'b" [j]='e$'); m[l]="\$'"; declare -p m; echo ${#m[@]}"##,
        "declare -a a=([0]=\"a\\$'b\" [1]=\"c d\" [2]=\"e\\$\" [3]=\"\\$'\" [9]=\"q\\$\")\ndeclare -A m=([l]=\"\\$'\" [k]=\"a\\$'b\" [j]=\"e\\$\" )\n3\n",
    );
}

/// A compound word written in the source with spaces and `\'` inside `$'...'`
/// keeps its whole value through the declare-operand walk.
#[test]
fn source_compound_words_keep_their_value() {
    check(
        r##"declare -A m; m+=(['"']=$'x\ty\'z' ["]"]='x" [1]="y' [$'q\nq']+="$'"); declare -p m"##,
        "declare -A m=([\"\\\"\"]=$'x\\ty\\'z' [\"]\"]=\"x\\\" [1]=\\\"y\" [$'q\\nq']=\"\\$'\" )\n",
    );
    check(
        r##"declare -A m; m=(['"']=1 ["]"]='x" [1]="y' [$'q\nq']=2); declare -p m"##,
        "declare -A m=([\"\\\"\"]=\"1\" [\"]\"]=\"x\\\" [1]=\\\"y\" [$'q\\nq']=\"2\" )\n",
    );
    check(
        r##"declare -A m=([a]=$' \' =\'' [b]=c); declare -p m"##,
        "declare -A m=([b]=\"c\" [a]=\" ' ='\" )\n",
    );
    check(
        r##"declare -a a=([0]=$' \' =\'' [1]=b); declare -p a"##,
        "declare -a a=([0]=\" ' ='\" [1]=\"b\")\n",
    );
    check(
        r##"f(){ local -a a=($'x y\'z w' b); declare -p a; }; f; readonly -a r=($'x y\'z w' b); declare -p r"##,
        "declare -a a=([0]=\"x y'z w\" [1]=\"b\")\ndeclare -ar r=([0]=\"x y'z w\" [1]=\"b\")\n",
    );
}

/// `declare`, `local` and `readonly` expand the words of `=(...)` before the
/// storage tokenizer reads them; a decoded `'` must not close the word there.
#[test]
fn declare_compound_words_with_an_apostrophe() {
    check(
        r##"declare -a a=($'\t\'z' q); declare -p a"##,
        "declare -a a=([0]=$'\\t\\'z' [1]=\"q\")\n",
    );
    check(
        r##"declare -a a=($'x\'z' q $'*\''); declare -p a"##,
        "declare -a a=([0]=\"x'z\" [1]=\"q\" [2]=\"*'\")\n",
    );
    check(
        r##"declare -a a=([0]=$'x' [1]=$'\t\'z' [2]=q); declare -p a"##,
        "declare -a a=([0]=\"x\" [1]=$'\\t\\'z' [2]=\"q\")\n",
    );
    check(
        r##"declare -A m=([a]=$'\'' [b]=q [c]="e'f"); declare -p m"##,
        "declare -A m=([c]=\"e'f\" [b]=\"q\" [a]=\"'\" )\n",
    );
    check(
        r##"f(){ local -a a=($'\'' b); local -A m=([k]=$'\t\'' [j]=2); declare -p a m; }; f"##,
        "declare -a a=([0]=\"'\" [1]=\"b\")\ndeclare -A m=([k]=$'\\t\\'' [j]=\"2\" )\n",
    );
    check(
        r##"readonly -a r=($'\'\'' 'c d'); declare -p r"##,
        "declare -ar r=([0]=\"''\" [1]=\"c d\")\n",
    );
}

/// `eval "$(declare -p a)"` is the usual way to copy an array.
#[test]
fn declare_p_output_evaluates_back() {
    check(
        r##"a=(1 2 3); a[1]=$'\t\'z'; eval "$(declare -p a)"; declare -p a; echo ${#a[@]}"##,
        "declare -a a=([0]=\"1\" [1]=$'\\t\\'z' [2]=\"3\")\n3\n",
    );
    check(
        r##"w=$'\'\n\t'; a=(z "$w" b); eval "$(declare -p a)"; declare -p a"##,
        "declare -a a=([0]=\"z\" [1]=$'\\'\\n\\t' [2]=\"b\")\n",
    );
    check(
        r##"declare -A m=([a]=1 [b]=2); m[a]=$'\n\'"'; eval "$(declare -p m)"; declare -p m; echo ${#m[@]}"##,
        "declare -A m=([b]=\"2\" [a]=$'\\n\\'\"' )\n2\n",
    );
}

/// `printf -v` on an element re-renders the others.
#[test]
fn printf_v_keeps_neighbours_with_control_characters() {
    check(
        r##"k=$' =\001'; declare -A m=([a]=1); m[$k]=$'\'"'; printf -v "m[$k]" %s q; declare -p m; echo ${#m[@]}"##,
        "declare -A m=([a]=\"1\" [$' =\\001']=\"q\" )\n2\n",
    );
    check(
        r##"a=($'\001\t' 2); printf -v 'a[1]' %s x; declare -p a"##,
        "declare -a a=([0]=$'\\001\\t' [1]=\"x\")\n",
    );
}

/// A raw byte in an associative value or key prints as its octal escape, as
/// it does for indexed arrays, and the output evaluates back to that byte.
#[test]
fn assoc_raw_bytes_print_as_octal() {
    check(
        r##"declare -A m=([a]=1); m[b]=$'\n\xff'; printf -v 'm[c]' %s $'\xfe'; declare -p m"##,
        "declare -A m=([c]=$'\\376' [b]=$'\\n\\377' [a]=\"1\" )\n",
    );
    check(
        r##"declare -A m; k=$'x\xff'; m[$k]=1; declare -p m; eval "$(declare -p m)"; [[ -v m[$k] ]]; echo $?"##,
        "declare -A m=([$'x\\377']=\"1\" )\n0\n",
    );
    check(
        r##"declare -A m; m[b]=$'\t\xff'; eval "$(declare -p m)"; printf '%q\n' "${m[b]}""##,
        "$'\\t\\377'\n",
    );
}

/// A `"` behind a `\'` is data of the `$'..'` word, not an opening quote.
#[test]
fn both_quotes_in_an_ansi_c_word() {
    check(
        r##"a=($'\'"' "c d"); declare -p a"##,
        "declare -a a=([0]=\"'\\\"\" [1]=\"c d\")\n",
    );
    check(
        r##"declare -A m=([a]=$'x\'"y' [b]="c d"); declare -p m"##,
        "declare -A m=([b]=\"c d\" [a]=\"x'\\\"y\" )\n",
    );
}
