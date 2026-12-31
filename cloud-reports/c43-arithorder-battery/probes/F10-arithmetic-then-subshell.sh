take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=3
take "$((i--))" "$(printf %s "$((i++)):$i")" "$((++i))"
