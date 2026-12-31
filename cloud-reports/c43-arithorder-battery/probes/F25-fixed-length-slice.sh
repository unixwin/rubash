take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=1 a=(5 8 13 21 34)
take "${a[@]:i++:2}" "$((i--))"
