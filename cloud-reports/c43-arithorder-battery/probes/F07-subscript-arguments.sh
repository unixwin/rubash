take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=0 a=(9 8 7)
take "${a[i++]}" "$((a[i++]++))" "${a[--i]}"
