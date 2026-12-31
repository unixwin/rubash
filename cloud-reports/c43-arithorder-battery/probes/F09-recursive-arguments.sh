take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=3 twice='2*i++'
take "$((twice))" "$((--i + twice))" "$twice"
