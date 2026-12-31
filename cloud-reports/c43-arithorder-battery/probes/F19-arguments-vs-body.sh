op() {
    n=$(( $1 * 10 + $2 ))
    printf '%s %s %s\n' "$n" "$i" "$((i++))"
}
i=2
op '++i' "$((i--))"
printf '%s\n' "$i"
