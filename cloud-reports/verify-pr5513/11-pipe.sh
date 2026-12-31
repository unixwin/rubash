(
    trap 'declare -p BASH_TRAPSIG >&2' PIPE
    printf '%1048576s' x
) | :
printf 'writer=%s after=%s\n' "${PIPESTATUS[0]}" "${BASH_TRAPSIG-unset}"
