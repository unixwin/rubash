take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=5
take "$((p=i--, i+=2))" "$((i-=p++, p))" "$p"
