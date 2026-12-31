take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=2 a=(7 3 8 4 2)
take "${a[@]:i--:i}" "$i"
