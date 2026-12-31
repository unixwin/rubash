sample() {
    printf '%s->%s' "$1" "$2" >&2
    printf 'end=%s\n' "$x"
    return "$(( $1 == $2 ))"
}
x=6
sample "$((x--))" "$((++x))"
