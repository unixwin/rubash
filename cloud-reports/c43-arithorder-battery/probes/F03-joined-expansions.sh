take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=9
take "x$((i++)):$((++i))" "y$((i--)):$i"
