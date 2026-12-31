if [[ -n $BASHPID && -n $BASH_MONOSECONDS ]]; then
    printf 'both readable\n'
fi
if [[ ${!BASHP*} != BASHPID || ${!BASH_MONO*} != BASH_MONOSECONDS ]]; then
    printf 'missing from prefix lists\n' >&2
    exit 1
fi
