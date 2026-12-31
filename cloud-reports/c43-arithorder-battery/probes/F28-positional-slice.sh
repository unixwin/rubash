trace() { printf '%s ' "$@"; printf 'end=%s\n' "$i"; }
dispatch() {
    local i=1
    trace "${@:i++:i}" "${@:i:1}"
}
dispatch 7 4 9 6
