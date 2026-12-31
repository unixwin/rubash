capture() {
    local i=$(( $1 + $2 ))
    printf '%s %s %s\n' "$1" "$2" "$((i++))"
}
i=4
capture "$((i++))" "$((++i))"
printf 'outer=%s\n' "$i"
