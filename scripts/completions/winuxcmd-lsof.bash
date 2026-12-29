# Opt in after loading bash-completion 2.18 and its lsof completion.
# WinuxCmd #2361: -E displays endpoints, +E also selects their peers.
# Keep the upstream completion and its argument-specific rules intact.
if ! declare -F _comp_cmd_lsof >/dev/null; then
    printf '%s\n' 'Load the bash-completion lsof function first.' >&2
    return 1
fi

_rubash_winuxcmd_lsof()
{
    local candidate item
    _comp_cmd_lsof "$@" || [[ $2 == +E || $2 == -E ]] || return
    case $2 in
        +|+E) candidate=+E ;;
        -|-E) candidate=-E ;;
        *) return 0 ;;
    esac
    # Only extend an option list. In particular, do not offer +E when
    # the previous option requested a PID, a filename or a field name.
    for item in "${COMPREPLY[@]}"; do
        [[ $item == "$candidate" ]] && return 0
    done
    for item in "${COMPREPLY[@]}"; do
        if [[ $item == "${candidate:0:1}M" ]]; then
            COMPREPLY+=("$candidate")
            return 0
        fi
    done
    case $2 in
        +E|-E)
            case $3 in
                -'?'|-h|+c|-c|-d|-F|-i|+r|-r|-s|-S|-T|-A|-k|-m|+m|-o|+d|+D|-D|-f|-g|-p|-u) return 0 ;;
            esac
            COMPREPLY+=("$candidate")
            ;;
    esac
}
complete -F _rubash_winuxcmd_lsof lsof
