take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=0
take "$((i++ ? i++ : --i))" "$((++i ? i-- : ++i))"
