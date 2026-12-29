# Run from the repository root with GNU Bash 5.3.20 and with rubash.
# pcomplete.c:1046 gen_shell_function_matches passes command, current word
# and previous word to the function and collects COMPREPLY.
suite=tests/fixtures/ecosuite/bash-completion/upstream
source "$suite/bash_completion" || exit 1
source "$suite/completions-core/lsof.bash" || exit 1
source scripts/completions/winuxcmd-lsof.bash || exit 1
[[ $(complete -p lsof) == *'_rubash_winuxcmd_lsof lsof' ]] || exit 1

check()
{
    local word=$1 prev=$2 want=$3 item count=0
    COMP_WORDS=(lsof)
    [[ $prev == lsof ]] || COMP_WORDS+=("$prev")
    COMP_CWORD=${#COMP_WORDS[@]}
    COMP_WORDS+=("$word")
    COMP_LINE="${COMP_WORDS[*]}"
    COMP_POINT=${#COMP_LINE}
    COMPREPLY=()
    _rubash_winuxcmd_lsof lsof "$word" "$prev"
    for item in "${COMPREPLY[@]}"; do
        [[ $item == "$want" ]] && ((count+=1))
    done
    if [[ $count != "$4" ]]; then
        printf 'Failed %s: expected %s occurrences of %s, got %s\n' "$COMP_LINE" "$4" "$want" "${COMPREPLY[*]}" >&2
        exit 1
    fi
}
check + lsof +E 1
check - lsof -E 1
check +E lsof +E 1
check -E lsof -E 1
check + lsof +M 1
check - lsof -M 1
check + -F +E 0
check -E -F -E 0
check +M lsof +E 0
printf '%s\n' 'lsof completion checks passed'
