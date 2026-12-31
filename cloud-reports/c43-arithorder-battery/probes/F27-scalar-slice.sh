take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=1 word=tulip
take "${word:i++:i}" "$((i--))"
