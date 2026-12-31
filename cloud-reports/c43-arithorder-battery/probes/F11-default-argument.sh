take() {
    printf '<%s>' "$@"
    printf ' i=%s\n' "$i"
}
i=4
take "${x:=$((i--))}" "${x:=$((++i))}" "$((x+i++))"
