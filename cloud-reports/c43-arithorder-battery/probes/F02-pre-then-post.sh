take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=1
take "$((++i))" "$((i--))" "$((--i))"
