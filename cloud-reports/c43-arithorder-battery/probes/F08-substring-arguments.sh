take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=2 word=cobalt
take "${word:i++:2}" "${word: --i:++i}" "$i"
