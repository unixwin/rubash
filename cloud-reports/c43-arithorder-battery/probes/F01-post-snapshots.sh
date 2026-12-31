take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=3
take "$i" "$((i++))" "$i" "$((i++))" "$i"
